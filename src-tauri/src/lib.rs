mod ai;
mod capture_date;
mod commands;
mod db;
mod duplicates;
mod enrich;
mod image_decode;
mod indexing;
mod jobs;
mod maintenance;
mod models;
mod scan;
mod state;
mod thumbnails;
mod video;
mod watcher;

use state::AppState;
use tauri::Manager;
use tauri_plugin_log::log;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(
            tauri_plugin_log::Builder::default()
                // Default everything to Info; Trace/Debug from the whole
                // dependency tree is what was flooding the console.
                .level(tauri_plugin_log::log::LevelFilter::Info)
                // The `notify` watcher logs one Trace line per filesystem
                // event. Since it watches a dir that holds the log file, its
                // own events retrigger it — a self-feeding spam loop.
                .level_for("notify", tauri_plugin_log::log::LevelFilter::Warn)
                // ONNX Runtime dumps a wall of INFO lines (graph fusions,
                // arena reservations, etc.) every time a model loads.
                .level_for("ort", tauri_plugin_log::log::LevelFilter::Warn)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data_dir)?;
            let thumbnails_dir = thumbnails::thumbnail_dir(&app_data_dir);
            std::fs::create_dir_all(&thumbnails_dir)?;
            app.asset_protocol_scope().allow_directory(&thumbnails_dir, false)?;
            let db_path = app_data_dir.join("hive.db");

            // A restore staged during the previous session can only be applied
            // here, before anything opens the database.
            // A failed restore leaves the current library in place, so Hive still opens.
            if let Err(error) = commands::backup::take_pending_restore(&app_data_dir, &db_path) {
                log::error!("could not apply the staged restore: {error}");
            }

            let conn = db::open(&db_path)?;

            // Trim the thumbnail cache to whatever ceiling the user set, before
            // anything starts adding to it again.
            let _ = commands::preferences::enforce_cache_limit(&conn, &app_data_dir);

            let existing_folders: Vec<(String, String)> = {
                let mut stmt = conn.prepare(
                    "SELECT id, path FROM folders WHERE is_watched = 1",
                )?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };

            let ai_state = std::sync::Arc::new(ai::AiState::default());

            // Reclaim inactive inference sessions after ten quiet minutes. A
            // running command holds its model lock, so the reaper cannot tear a
            // session down while inference is in progress.
            let idle_ai = ai_state.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                let _ = idle_ai.unload_if_idle(10 * 60);
            });

            // Models are loaded on first use instead of all at startup. This
            // keeps an ordinary browsing session light even when every optional
            // model has been downloaded.

            app.manage(AppState {
                db_path,
                app_data_dir,
                conn: std::sync::Mutex::new(conn),
                watchers: watcher::WatcherRegistry::default(),
                cancelled_jobs: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
                ai: ai_state,
            });

            let state = app.state::<AppState>();
            for (folder_id, folder_path) in existing_folders {
                let enricher = commands::media::enricher(app.handle(), &state);
                let _ = state.watchers.watch(enricher, folder_id, std::path::PathBuf::from(folder_path));
            }

            // Files can change while Hive is closed, and a scan may have been cut short.
            commands::media::scan_watched_folders(app.handle(), &state);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::folders::list_folders,
            commands::folders::list_folders_with_stats,
            commands::folders::add_watched_folder,
            commands::folders::remove_watched_folder,
            commands::media::scan_folder,
            commands::media::cancel_job,
            commands::media::search_media,
            commands::search::search_library,
            commands::search::list_search_cameras,
            commands::media::get_media_page,
            commands::media::get_media_detail,
            commands::media::read_media_bytes,
            commands::media::get_viewable_media_path,
            commands::media::get_thumbnail_path,
            commands::media::set_favorite,
            commands::media::set_trashed,
            commands::media::delete_media_permanently,
            commands::media::get_places,
            commands::media::get_library_stats,
            commands::media::backfill_thumbnails,
            commands::ai::get_ai_status,
            commands::ai::unload_ai_models,
            commands::ai::download_ai_models,
            commands::ai::semantic_search,
            commands::ai::backfill_embeddings,
            commands::ai::download_ocr_models,
            commands::ai::backfill_ocr,
            commands::duplicates::scan_duplicates,
            commands::duplicates::get_duplicate_groups,
            commands::duplicates::dismiss_duplicate_group,
            commands::faces::download_face_models,
            commands::faces::backfill_faces,
            commands::faces::list_people,
            commands::faces::rename_person,
            commands::faces::merge_people,
            commands::faces::reassign_person_media,
            commands::faces::get_person_media,
            commands::faces::read_face_crop_bytes,
            commands::media::set_hidden,
            commands::media::set_archived,
            commands::media::touch_last_viewed,
            commands::media::empty_trash,
            commands::media::get_on_this_day,
            commands::folders::set_folder_watched,
            commands::albums::list_albums,
            commands::albums::get_album,
            commands::albums::create_album,
            commands::albums::update_album,
            commands::albums::delete_album,
            commands::albums::set_album_cover,
            commands::albums::add_media_to_album,
            commands::albums::remove_media_from_album,
            commands::albums::list_albums_for_media,
            commands::places::list_places,
            commands::places::list_media_at_place,
            commands::explorer::list_drives,
            commands::explorer::list_directory,
            commands::explorer::parent_directory,
            commands::editor::apply_edits,
            commands::editor::update_media_metadata,
            commands::batch::preview_batch_rename,
            commands::batch::batch_rename,
            commands::batch::compress_images,
            commands::batch::convert_images,
            commands::batch::compress_videos,
            commands::batch::video_tools_available,
            commands::backup::backup_library,
            commands::backup::inspect_backup,
            commands::backup::restore_library,
            commands::backup::cancel_pending_restore,
            commands::backup::has_pending_restore,
            commands::utilities::scan_library_health,
            commands::utilities::remove_missing_entries,
            commands::utilities::get_storage_stats,
            commands::utilities::clear_thumbnail_cache,
            commands::utilities::export_media,
            commands::organize::get_timeline,
            commands::organize::list_media_in_bucket,
            commands::organize::detect_events,
            commands::organize::detect_trips,
            commands::quality::scan_blur,
            commands::geocode::get_geocoding_enabled,
            commands::geocode::set_geocoding_enabled,
            commands::geocode::get_cached_place_names,
            commands::geocode::lookup_place_names,
            commands::preferences::get_cache_limit_mb,
            commands::preferences::set_cache_limit_mb,
            commands::preferences::apply_cache_limit,
            commands::preferences::get_background_ai,
            commands::preferences::set_background_ai,
            commands::preferences::get_nsfw_policy,
            commands::preferences::set_nsfw_policy,
            commands::preferences::get_shortcut_overrides,
            commands::preferences::set_shortcut_overrides,
            commands::chat::download_llm_model,
            commands::chat::gallery_chat,
            commands::tagging::get_tags,
            commands::tagging::add_manual_tag,
            commands::tagging::remove_tag,
            commands::tagging::list_all_tags,
            commands::tagging::list_media_by_tag,
            commands::tagging::list_media_by_tag_page,
            commands::tagging::backfill_tags,
            commands::best_photo::select_best_photo,
            commands::smart_albums::create_smart_album,
            commands::smart_albums::update_smart_album,
            commands::smart_albums::list_smart_albums,
            commands::smart_albums::get_smart_album_media,
            commands::smart_albums::delete_smart_album,
            commands::smart_albums::set_smart_album_cover,
            commands::smart_albums::suggest_smart_albums,
            commands::aesthetic::backfill_aesthetic,
            commands::aesthetic::get_aesthetic_ranking,
            commands::nsfw::download_nsfw_model,
            commands::nsfw::backfill_nsfw,
            commands::captions::download_caption_model,
            commands::captions::backfill_captions,
            commands::captions::get_caption,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Hive");
}
