//! The indexing pipeline shared by folder scans and the file watcher.
//!
//! Worker threads read, hash, decode and write thumbnails. The calling thread owns the only
//! database connection and commits their results in batches.

use crate::indexing::{self, Analysis, KnownFile};
use crate::{db, thumbnails};
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How often finished files are committed and progress is reported.
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);
/// Each worker can hold one full-size decoded image, so this also bounds memory use.
const MAX_WORKERS: usize = 12;

type ThumbnailFiles = Vec<(&'static str, PathBuf)>;
type Finished = (usize, anyhow::Result<(Analysis, ThumbnailFiles)>);

pub struct Progress<'a> {
    pub processed: usize,
    /// Whether this batch added or changed any item.
    pub changed: bool,
    pub last_path: &'a Path,
}

#[derive(Default)]
pub struct Outcome {
    pub processed: usize,
    pub indexed: Vec<(String, PathBuf)>,
    pub first_error: Option<String>,
}

/// Decoding gains little from hyperthreads, and saturating the CPU freezes the window for seconds.
/// On a 16-thread laptop, 6 workers finished as fast as 14 without a single stall.
fn worker_count(files: usize) -> usize {
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
    (threads * 3 / 8).clamp(2, MAX_WORKERS).min(files)
}

/// Lets the window and its web view win whenever they compete with a scan for a core.
pub fn yield_to_ui() {
    #[cfg(windows)]
    // SAFETY: both calls only affect the current thread and take no pointers from us.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

fn process(
    app_data_dir: &Path,
    path: &Path,
    known: Option<&KnownFile>,
    force_hash: bool,
) -> anyhow::Result<(Analysis, ThumbnailFiles)> {
    let mut analysis = indexing::analyze(path, known, force_hash, None)?;
    let mut files = Vec::new();
    if let Analysis::Changed(facts) = &mut analysis {
        let preview = match facts.preview.take() {
            None if facts.media_type == "video" => thumbnails::video_frame(path).unwrap_or(None),
            preview => preview,
        };
        if let Some(preview) = preview {
            let id = known.map_or_else(|| uuid::Uuid::new_v4().to_string(), |file| file.id.clone());
            // A missing thumbnail is regenerated on view, so it must not fail the file.
            files = thumbnails::write_files(app_data_dir, &id, &facts.hash, &preview).unwrap_or_default();
        }
    }
    Ok((analysis, files))
}

fn commit(
    conn: &mut Connection,
    app_data_dir: &Path,
    folder_id: &str,
    paths: &[PathBuf],
    batch: &mut Vec<Finished>,
    outcome: &mut Outcome,
) -> anyhow::Result<bool> {
    let indexed_before = outcome.indexed.len();
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (index, result) in batch.drain(..) {
        let path = &paths[index];
        let stored = result.and_then(|(analysis, files)| {
            let Some(item) = indexing::store(&transaction, folder_id, path, analysis)? else {
                return Ok(());
            };
            thumbnails::record_files(&transaction, app_data_dir, &item.id, &files)?;
            outcome.indexed.push((item.id, path.clone()));
            Ok(())
        });
        if let Err(error) = stored {
            outcome.first_error.get_or_insert_with(|| format!("{}: {error:#}", path.display()));
        }
        outcome.processed += 1;
    }
    transaction.commit()?;
    Ok(outcome.indexed.len() > indexed_before)
}

/// Indexes `paths`, calling `on_progress` after each committed batch. Stops early, keeping
/// what was already committed, once `cancelled` returns true.
pub fn index_paths(
    db_path: &Path,
    app_data_dir: &Path,
    folder_id: &str,
    paths: &[PathBuf],
    force_hash: bool,
    cancelled: impl Fn() -> bool,
    mut on_progress: impl FnMut(Progress),
) -> anyhow::Result<Outcome> {
    let mut outcome = Outcome::default();
    if paths.is_empty() {
        return Ok(outcome);
    }
    let mut conn = db::open(db_path)?;
    let known = paths
        .iter()
        .map(|path| indexing::known_file(&conn, path))
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let workers = worker_count(paths.len());
    let (sender, receiver) = sync_channel::<Finished>(workers * 4);

    std::thread::scope(|scope| -> anyhow::Result<()> {
        // Owned by this closure: an early return drops it, which unblocks waiting workers.
        let receiver = receiver;
        for _ in 0..workers {
            let sender = sender.clone();
            let (next, stop, known) = (&next, &stop, &known);
            scope.spawn(move || {
                yield_to_ui();
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(index) else { break };
                    let result = process(app_data_dir, path, known[index].as_ref(), force_hash);
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);

        let mut batch: Vec<Finished> = Vec::new();
        let mut last_flush = Instant::now();
        loop {
            let finished = match receiver.recv_timeout(FLUSH_INTERVAL) {
                Ok(result) => {
                    batch.push(result);
                    false
                }
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => true,
            };
            if !finished && last_flush.elapsed() < FLUSH_INTERVAL {
                continue;
            }
            if let Some(&(last, _)) = batch.last() {
                let changed = commit(&mut conn, app_data_dir, folder_id, paths, &mut batch, &mut outcome)
                    .inspect_err(|_| stop.store(true, Ordering::Relaxed))?;
                on_progress(Progress { processed: outcome.processed, changed, last_path: &paths[last] });
            }
            if finished {
                return Ok(());
            }
            if cancelled() {
                stop.store(true, Ordering::Relaxed);
            }
            last_flush = Instant::now();
        }
    })?;
    Ok(outcome)
}

struct MissingItem {
    id: String,
    path: PathBuf,
    size: i64,
    hash: String,
}

/// Brings the index in line with files that disappeared from disk. Only entries for which
/// `suspect` is true are checked. An entry whose content turns up at one of the `present` paths
/// was moved or renamed and keeps its albums, favorites and edits; the rest are removed.
/// Returns whether anything changed.
pub fn sync_missing(
    db_path: &Path,
    folder_id: &str,
    root: &Path,
    present: &[PathBuf],
    suspect: impl Fn(&Path) -> bool,
) -> anyhow::Result<bool> {
    let mut conn = db::open(db_path)?;
    let mut missing: Vec<MissingItem> = conn
        .prepare("SELECT id, path, size, hash FROM media_items WHERE folder_id = ?1")?
        .query_map([folder_id], |row| {
            Ok(MissingItem {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                size: row.get(2)?,
                hash: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let indexed = missing.len();
    missing.retain(|item| suspect(&item.path) && matches!(item.path.try_exists(), Ok(false)));
    if missing.is_empty() {
        return Ok(false);
    }
    // An unplugged drive or unmounted share looks like every file was deleted at once.
    let all_gone = missing.len() == indexed && indexing::walk_folder(root).next().is_none();
    if !root.is_dir() || (all_gone && indexed > 1) {
        return Ok(false);
    }

    let mut moves: Vec<(String, PathBuf)> = Vec::new();
    for path in present {
        let Ok(size) = path.metadata().map(|metadata| metadata.len() as i64) else { continue };
        if !missing.iter().any(|item| item.size == size) || indexing::known_file(&conn, path)?.is_some() {
            continue;
        }
        let Ok(hash) = indexing::hash_file(path) else { continue };
        if let Some(index) = missing.iter().position(|item| item.size == size && item.hash == hash) {
            moves.push((missing.swap_remove(index).id, path.clone()));
        }
    }

    let removed = serde_json::to_string(&missing.iter().map(|item| &item.id).collect::<Vec<_>>())?;
    let moved = serde_json::to_string(&moves.iter().map(|(id, _)| id).collect::<Vec<_>>())?;
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (id, path) in &moves {
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        transaction
            .prepare_cached("UPDATE OR IGNORE media_items SET path = ?1, filename = ?2 WHERE id = ?3")?
            .execute((path.to_string_lossy(), filename, id))?;
    }
    // One statement each: the FTS table has no index on `media_id`, so every query scans it.
    transaction.execute(
        "UPDATE media_fts SET filename = (SELECT filename FROM media_items WHERE id = media_id)
         WHERE media_id IN (SELECT value FROM json_each(?1))",
        [&moved],
    )?;
    let files: Vec<String> = transaction
        .prepare(
            "SELECT path FROM thumbnails WHERE media_id IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT crop_path FROM faces
              WHERE crop_path IS NOT NULL AND media_id IN (SELECT value FROM json_each(?1))",
        )?
        .query_map([&removed], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for table in ["media_fts WHERE media_id", "media_items WHERE id"] {
        transaction.execute(
            &format!("DELETE FROM {table} IN (SELECT value FROM json_each(?1))"),
            [&removed],
        )?;
    }
    transaction.commit()?;
    for file in files {
        let _ = std::fs::remove_file(file);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(count: u8) -> (PathBuf, PathBuf, Vec<PathBuf>) {
        let dir = std::env::temp_dir().join(format!("hive_scan_fixture_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("fixture.db");
        db::open(&db_path)
            .unwrap()
            .execute(
                "INSERT INTO folders (id, path, name, added_at) VALUES ('folder', ?1, 'Fixture', '2026-01-01')",
                [dir.to_string_lossy()],
            )
            .unwrap();
        let paths = (0..count)
            .map(|shade| {
                let path = dir.join(format!("{shade}.png"));
                image::RgbImage::from_pixel(1000, 500, image::Rgb([shade, 0, 0])).save(&path).unwrap();
                path
            })
            .collect();
        (dir, db_path, paths)
    }

    fn count(db_path: &Path, table: &str) -> i64 {
        db::open(db_path)
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn indexes_every_file_once_and_survives_a_broken_one() {
        let (dir, db_path, mut paths) = fixture(40);
        paths.push(dir.join("vanished.png"));
        let run = |force| index_paths(&db_path, &dir, "folder", &paths, force, || false, |_| {}).unwrap();

        let first = run(false);
        assert_eq!((first.processed, first.indexed.len()), (41, 40));
        assert!(first.first_error.unwrap().contains("vanished.png"));
        assert_eq!(count(&db_path, "media_items"), 40);
        assert_eq!(count(&db_path, "media_fts"), 40);
        assert_eq!(count(&db_path, "thumbnails"), 80);

        assert!(run(false).indexed.is_empty());
        assert!(run(true).indexed.is_empty(), "identical content is not a change");

        image::RgbImage::from_pixel(600, 600, image::Rgb([0, 200, 0])).save(&paths[0]).unwrap();
        assert_eq!(run(true).indexed.len(), 1);
        assert_eq!(count(&db_path, "media_fts"), 40);
        let thumbnails = std::fs::read_dir(thumbnails::thumbnail_dir(&dir)).unwrap().count();
        assert_eq!(thumbnails, 80, "replaced thumbnails are removed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn renamed_files_keep_their_entry_and_deleted_ones_leave() {
        let (dir, db_path, paths) = fixture(4);
        index_paths(&db_path, &dir, "folder", &paths, false, || false, |_| {}).unwrap();
        let conn = db::open(&db_path).unwrap();
        let id_of = |name: &str| -> Option<String> {
            conn.query_row(
                "SELECT m.id FROM media_items m JOIN media_fts f ON f.media_id = m.id AND f.filename = m.filename
                 WHERE m.filename = ?1", [name], |row| row.get(0)).ok()
        };
        let before = id_of("0.png").unwrap();
        let renamed = dir.join("sub").join("holiday.png");
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::rename(&paths[0], &renamed).unwrap();
        std::fs::remove_file(&paths[1]).unwrap();

        assert!(sync_missing(&db_path, "folder", &dir, &[renamed.clone()], |_| true).unwrap());
        assert_eq!(id_of("holiday.png"), Some(before));
        assert_eq!(id_of("1.png"), None);
        assert_eq!(count(&db_path, "media_items"), 3);
        assert_eq!(count(&db_path, "media_fts"), 3);
        assert_eq!(count(&db_path, "thumbnails"), 6);
        assert_eq!(std::fs::read_dir(thumbnails::thumbnail_dir(&dir)).unwrap().count(), 6);
        assert!(!sync_missing(&db_path, "folder", &dir, &[], |_| true).unwrap());

        // Everything vanishing at once means the drive went away, not that the library is empty.
        for path in [&paths[2], &paths[3], &renamed] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir_all(thumbnails::thumbnail_dir(&dir)).unwrap();
        assert!(!sync_missing(&db_path, "folder", &dir, &[], |_| true).unwrap());
        assert_eq!(count(&db_path, "media_items"), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancelling_keeps_finished_work_consistent() {
        let (dir, db_path, paths) = fixture(30);
        let outcome = index_paths(&db_path, &dir, "folder", &paths, false, || true, |_| {}).unwrap();
        assert_eq!(count(&db_path, "media_items"), outcome.indexed.len() as i64);
        assert_eq!(outcome.processed, outcome.indexed.len());
        let _ = std::fs::remove_dir_all(dir);
    }
}
