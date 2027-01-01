use crate::ai::AiState;
use crate::{db, indexing, scan};
use notify::event::ModifyKind;
use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_log::log;

pub const EVENT_MEDIA_CHANGED: &str = "media:changed";

/// Copying one file raises several events while it is still being written, and copying a folder
/// raises thousands. Waiting for a short quiet spell turns either into one batch.
const QUIET_PERIOD: Duration = Duration::from_millis(400);
const MAX_WAIT: Duration = Duration::from_secs(3);

/// A changed path, and whether it was created, renamed or removed rather than just written to.
type Change = (PathBuf, bool);

/// Blocks for the next burst of changes. `None` means the folder is no longer watched.
fn next_batch(receiver: &Receiver<Change>) -> Option<HashMap<PathBuf, bool>> {
    let mut changes = HashMap::from([receiver.recv().ok()?]);
    let started = Instant::now();
    while started.elapsed() < MAX_WAIT {
        match receiver.recv_timeout(QUIET_PERIOD) {
            Ok((path, structural)) => {
                *changes.entry(path).or_default() |= structural;
            }
            Err(_) => break,
        }
    }
    Some(changes)
}

/// Splits a burst into files to index and paths that no longer exist. Moving or renaming a
/// folder only raises events for the folder itself, so its contents are looked up here.
fn sort_changes(changes: HashMap<PathBuf, bool>) -> (Vec<PathBuf>, HashSet<PathBuf>) {
    let mut files = HashSet::new();
    let mut gone = HashSet::new();
    for (path, structural) in changes {
        if path.is_file() {
            if indexing::is_supported_media(&path).is_some() {
                files.insert(path);
            }
        } else if structural {
            if path.is_dir() {
                files.extend(indexing::walk_folder(&path));
            } else {
                gone.insert(path);
            }
        }
    }
    (files.into_iter().collect(), gone)
}

fn index_batch(
    app: &AppHandle,
    db_path: &Path,
    app_data_dir: &Path,
    folder_id: &str,
    root: &Path,
    changes: HashMap<PathBuf, bool>,
    ai: &AiState,
) {
    let (paths, gone) = sort_changes(changes);
    if !gone.is_empty() {
        // Before indexing, so a renamed file is recognised instead of added a second time.
        let removed = |path: &Path| path.ancestors().any(|ancestor| gone.contains(ancestor));
        match scan::sync_missing(db_path, folder_id, root, &paths, removed) {
            Ok(true) => {
                let _ = app.emit(EVENT_MEDIA_CHANGED, folder_id);
            }
            Ok(false) => {}
            Err(error) => log::error!("could not remove missing files in folder {folder_id}: {error:#}"),
        }
    }

    let result = scan::index_paths(db_path, app_data_dir, folder_id, &paths, true, || false, |progress| {
        if progress.changed {
            let _ = app.emit(EVENT_MEDIA_CHANGED, folder_id);
        }
    });
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            log::error!("could not index changes in folder {folder_id}: {error:#}");
            return;
        }
    };

    // AI enrichment happens after the change event fires, same reasoning as
    // scan_folder: thumbnails should show up immediately, not wait on CLIP/OCR.
    let ai_ready = ai.clip.lock().unwrap().is_some() || ai.ocr.lock().unwrap().is_some();
    if !ai_ready || outcome.indexed.is_empty() {
        return;
    }
    let Ok(conn) = db::open(db_path) else { return };
    for (media_id, path) in &outcome.indexed {
        crate::commands::ai::try_embed_image(ai, &conn, media_id, path);
        crate::commands::ai::try_extract_ocr_text(ai, &conn, media_id, path);
        // Must follow embedding: tagging compares the image's CLIP
        // vector against the tag vocabulary, so the vector has to exist.
        crate::commands::tagging::try_auto_tag(ai, &conn, media_id);
    }
    let _ = app.emit(EVENT_MEDIA_CHANGED, folder_id);
}

pub struct WatcherRegistry {
    watchers: Mutex<HashMap<String, notify::RecommendedWatcher>>,
}

impl Default for WatcherRegistry {
    fn default() -> Self {
        Self {
            watchers: Mutex::new(HashMap::new()),
        }
    }
}

impl WatcherRegistry {
    pub fn watch(
        &self,
        app: AppHandle,
        db_path: PathBuf,
        app_data_dir: PathBuf,
        folder_id: String,
        folder_path: PathBuf,
        ai: Arc<AiState>,
    ) -> anyhow::Result<()> {
        let (sender, receiver) = channel::<Change>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            let structural = match event.kind {
                EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => true,
                EventKind::Modify(_) => false,
                _ => return,
            };
            for path in event.paths {
                if structural || indexing::is_supported_media(&path).is_some() {
                    let _ = sender.send((path, structural));
                }
            }
        })?;

        // Ends by itself once the watcher, and the sender inside it, is dropped.
        let fid = folder_id.clone();
        let root = folder_path.clone();
        std::thread::spawn(move || {
            while let Some(changes) = next_batch(&receiver) {
                index_batch(&app, &db_path, &app_data_dir, &fid, &root, changes, &ai);
            }
        });

        watcher.watch(&folder_path, RecursiveMode::Recursive)?;
        self.watchers.lock().unwrap().insert(folder_id, watcher);
        Ok(())
    }

    pub fn unwatch(&self, folder_id: &str) {
        self.watchers.lock().unwrap().remove(folder_id);
    }
}
