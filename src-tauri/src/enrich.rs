//! Runs the downloaded AI models over photos they have not seen yet.
//!
//! What is left to do is read from the database, not from the last scan, so work that was cut
//! short by closing Hive continues at the next start.

use crate::ai::{self, model_manager, AiState};
use crate::{commands, db, jobs, scan};
use rusqlite::Connection;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_log::log;

const JOB_KIND: &str = "enrich_media";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);
/// A model that fails this often without a single success is broken, not unlucky.
const GIVE_UP_AFTER: usize = 5;

#[derive(Clone, Copy, Debug)]
enum Step {
    Embed,
    Text,
    Faces,
    Captions,
    Sensitive,
}

const STEPS: [Step; 5] = [Step::Embed, Step::Text, Step::Faces, Step::Captions, Step::Sensitive];

impl Step {
    fn is_downloaded(self, dir: &Path) -> bool {
        match self {
            Step::Embed => model_manager::clip_models_ready(dir),
            Step::Text => model_manager::ocr_models_ready(dir),
            Step::Faces => model_manager::face_models_ready(dir),
            Step::Captions => model_manager::caption_models_ready(dir),
            Step::Sensitive => model_manager::nsfw_models_ready(dir),
        }
    }

    fn is_missing_sql(self) -> &'static str {
        match self {
            Step::Embed => "NOT EXISTS (SELECT 1 FROM embeddings e WHERE e.media_id = m.id)",
            Step::Text => commands::ai::OCR_PENDING,
            Step::Faces => "m.face_scanned = 0",
            Step::Captions => "NOT EXISTS (SELECT 1 FROM captions c WHERE c.media_id = m.id)",
            Step::Sensitive => "m.nsfw_score IS NULL",
        }
    }

    /// Photos without dimensions could not be decoded, so no model can read them either.
    fn pending(self, conn: &Connection) -> rusqlite::Result<Vec<(String, PathBuf)>> {
        conn.prepare(&format!(
            "SELECT m.id, m.path FROM media_items m
             WHERE m.media_type = 'image' AND m.is_trashed = 0 AND m.width IS NOT NULL AND {}
             ORDER BY m.indexed_at DESC",
            self.is_missing_sql()
        ))?
        .query_map([], |row| Ok((row.get(0)?, PathBuf::from(row.get::<_, String>(1)?))))?
        .collect()
    }

    /// Returns whether the model had to be loaded, and so should be released afterwards.
    fn load(self, ai: &AiState, dir: &Path) -> anyhow::Result<bool> {
        fn fill<M>(slot: &Mutex<Option<M>>, load: impl FnOnce() -> anyhow::Result<M>) -> anyhow::Result<bool> {
            let mut slot = slot.lock().unwrap();
            if slot.is_some() {
                return Ok(false);
            }
            *slot = Some(load()?);
            Ok(true)
        }
        match self {
            Step::Embed => fill(&ai.clip, || ai::clip::ClipModel::load(&model_manager::clip_dir(dir))),
            Step::Text => fill(&ai.ocr, || ai::ocr::OcrModel::load(&model_manager::ocr_dir(dir))),
            Step::Faces => fill(&ai.face, || ai::face::FaceModel::load(&model_manager::face_dir(dir))),
            Step::Captions => {
                fill(&ai.caption, || ai::captioning::CaptionModel::load(&model_manager::caption_dir(dir)))
            }
            Step::Sensitive => fill(&ai.nsfw, || ai::nsfw::NsfwModel::load(&model_manager::nsfw_dir(dir))),
        }
    }

    fn release(self, ai: &AiState) {
        match self {
            Step::Embed => drop(ai.clip.lock().unwrap().take()),
            Step::Text => drop(ai.ocr.lock().unwrap().take()),
            Step::Faces => drop(ai.face.lock().unwrap().take()),
            Step::Captions => drop(ai.caption.lock().unwrap().take()),
            Step::Sensitive => drop(ai.nsfw.lock().unwrap().take()),
        }
    }
}

#[derive(Clone)]
pub struct Enricher {
    pub app: AppHandle,
    pub db_path: PathBuf,
    pub app_data_dir: PathBuf,
    pub cancelled_jobs: Arc<Mutex<HashSet<String>>>,
    pub ai: Arc<AiState>,
}

#[derive(Default)]
struct Queue {
    running: bool,
    again: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { running: false, again: false });

impl Enricher {
    /// Starts a run in the background. A request during a run is served by one more run after it.
    pub fn request(self) {
        {
            let mut queue = QUEUE.lock().unwrap();
            if queue.running {
                queue.again = true;
                return;
            }
            queue.running = true;
        }
        std::thread::spawn(move || {
            scan::yield_to_ui();
            loop {
                let finished = self.run().unwrap_or_else(|error| {
                    log::error!("AI enrichment stopped: {error:#}");
                    true
                });
                let mut queue = QUEUE.lock().unwrap();
                if !finished || !queue.again {
                    *queue = Queue::default();
                    break;
                }
                queue.again = false;
            }
        });
    }

    /// Returns false when the user cancelled.
    fn run(&self) -> anyhow::Result<bool> {
        let conn = db::open(&self.db_path)?;
        if !commands::preferences::background_ai(&conn) {
            return Ok(true);
        }
        let mut work = Vec::new();
        for step in STEPS {
            if step.is_downloaded(&self.app_data_dir) {
                let pending = step.pending(&conn)?;
                if !pending.is_empty() {
                    work.push((step, pending));
                }
            }
        }
        if work.is_empty() {
            return Ok(true);
        }

        let total: usize = work.iter().map(|(_, pending)| pending.len()).sum();
        let job_id = jobs::create_job(&conn, JOB_KIND)?;
        let report = |status: &str, done: usize| {
            jobs::emit_progress(&self.app, &conn, &job_id, JOB_KIND, status, done as i64, total as i64, None);
        };
        report("running", 0);

        let mut done = 0;
        for (step, pending) in work {
            let step_end = done + pending.len();
            // One model in memory at a time. One the user is already working with stays loaded.
            match step.load(&self.ai, &self.app_data_dir) {
                Ok(release) => {
                    let finished = self.run_step(&conn, step, &pending, &job_id, done, &report);
                    if release {
                        step.release(&self.ai);
                    }
                    if !finished {
                        report("cancelled", done);
                        return Ok(false);
                    }
                }
                Err(error) => log::error!("could not load the model for {step:?}: {error:#}"),
            }
            done = step_end;
        }
        report("completed", total);
        let _ = self.app.emit("media:changed", "");
        Ok(true)
    }

    fn run_step(
        &self,
        conn: &Connection,
        step: Step,
        pending: &[(String, PathBuf)],
        job_id: &str,
        done_before: usize,
        report: &dyn Fn(&str, usize),
    ) -> bool {
        let ai = &self.ai;
        let tag_vectors = match step {
            Step::Embed => commands::tagging::tag_vectors(ai),
            _ => Vec::new(),
        };
        let policy = commands::preferences::nsfw_policy(conn);
        let (mut failed, mut succeeded) = (0, 0);
        let mut last_report = Instant::now();

        for (index, (id, path)) in pending.iter().enumerate() {
            let cancelled = self.cancelled_jobs.lock().unwrap().remove(job_id);
            if cancelled || !commands::preferences::background_ai(conn) {
                return false;
            }
            ai.touch();
            let result = match step {
                Step::Embed => commands::ai::embed_image(ai, conn, id, path)
                    .and_then(|()| commands::tagging::auto_tag(conn, id, &tag_vectors)),
                Step::Text => commands::ai::read_text(ai, conn, id, path),
                Step::Faces => commands::faces::detect_faces(ai, &self.app_data_dir, conn, id, path),
                Step::Captions => commands::captions::write_caption(ai, conn, id, path),
                Step::Sensitive => commands::nsfw::score_image(ai, conn, &policy, id, path),
            };
            match result {
                Ok(()) => succeeded += 1,
                Err(error) => {
                    failed += 1;
                    if failed <= GIVE_UP_AFTER {
                        log::warn!("{step:?} failed for {}: {error:#}", path.display());
                    }
                    if succeeded == 0 && failed == GIVE_UP_AFTER {
                        break;
                    }
                }
            }
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                report("running", done_before + index + 1);
                last_report = Instant::now();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_a_step_has_not_seen_are_pending() {
        let conn = db::open(Path::new(":memory:")).unwrap();
        conn.execute_batch(
            "INSERT INTO folders (id, path, name, added_at) VALUES ('f', 'f', 'f', 'x');
             INSERT INTO media_items (id, folder_id, path, filename, hash, size, width, mime_type, media_type,
                created_at, modified_at, indexed_at, is_trashed)
             VALUES ('new', 'f', '1', '1', 'h', 1, 9, 'i', 'image', 'x', 'x', '2', 0),
                    ('done', 'f', '2', '2', 'h', 1, 9, 'i', 'image', 'x', 'x', '1', 0),
                    ('trashed', 'f', '3', '3', 'h', 1, 9, 'i', 'image', 'x', 'x', '1', 1),
                    ('unreadable', 'f', '4', '4', 'h', 1, NULL, 'i', 'image', 'x', 'x', '1', 0),
                    ('video', 'f', '5', '5', 'h', 1, 9, 'v', 'video', 'x', 'x', '1', 0),
                    ('old-text', 'f', '6', '6', 'h', 1, 9, 'i', 'image', 'x', 'x', '0', 0);
             UPDATE media_items SET face_scanned = 1, nsfw_score = 0.1, ocr_scanned = 1 WHERE id = 'done';
             INSERT INTO embeddings (media_id, model, dim, vector, created_at) VALUES ('done', 'm', 1, X'00', 'x');
             INSERT INTO captions (media_id, text, model, created_at) VALUES ('done', 't', 'm', 'x');
             INSERT INTO media_fts (media_id, filename, ocr_text) VALUES ('new', '1', ''), ('done', '2', ''), ('old-text', '6', 'menu');",
        )
        .unwrap();
        let ids = |step: Step| -> Vec<String> {
            step.pending(&conn).unwrap().into_iter().map(|(id, _)| id).collect()
        };
        for step in [Step::Embed, Step::Faces, Step::Captions, Step::Sensitive] {
            assert_eq!(ids(step), ["new", "old-text"], "{step:?}");
        }
        // Text found before Hive kept track of scanned photos still counts as scanned.
        assert_eq!(ids(Step::Text), ["new"]);
    }
}
