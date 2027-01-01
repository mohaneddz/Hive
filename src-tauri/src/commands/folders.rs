use crate::models::{Folder, FolderStats};
use crate::state::AppState;
use rusqlite::{params, OptionalExtension};
use tauri::{AppHandle, State};
use tauri_plugin_log::log;

#[tauri::command]
pub fn list_folders(state: State<'_, AppState>) -> Result<Vec<Folder>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, path, name, is_watched, added_at FROM folders ORDER BY added_at DESC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                path: r.get(1)?,
                name: r.get(2)?,
                is_watched: r.get::<_, i64>(3)? != 0,
                added_at: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_folders_with_stats(state: State<'_, AppState>) -> Result<Vec<FolderStats>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT id, path, name, is_watched, added_at FROM folders ORDER BY added_at DESC")
        .map_err(|e| e.to_string())?;
    let folders = stmt
        .query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                path: r.get(1)?,
                name: r.get(2)?,
                is_watched: r.get::<_, i64>(3)? != 0,
                added_at: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    folders
        .into_iter()
        .map(|folder| {
            let item_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM media_items WHERE folder_id = ?1 AND is_trashed = 0",
                    params![folder.id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            let cover_media_id: Option<String> = conn
                .query_row(
                    "SELECT id FROM media_items WHERE folder_id = ?1 AND is_trashed = 0
                     ORDER BY COALESCE(taken_at, created_at) DESC LIMIT 1",
                    params![folder.id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            Ok(FolderStats {
                folder,
                item_count,
                cover_media_id,
            })
        })
        .collect::<Result<Vec<_>, String>>()
}

/// Pauses or resumes live watching for one folder. Pausing keeps every indexed
/// photo in place — it only stops Hive from reacting to new files, which is what
/// you want for an archive drive or a folder you are reorganising by hand.
#[tauri::command]
pub fn set_folder_watched(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_id: String,
    watched: bool,
) -> Result<(), String> {
    let path: String = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE folders SET is_watched = ?1 WHERE id = ?2",
            params![watched as i64, folder_id],
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT path FROM folders WHERE id = ?1",
            params![folder_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?
    };

    if watched {
        state
            .watchers
            .watch(
                crate::commands::media::enricher(&app, &state),
                folder_id,
                std::path::PathBuf::from(path),
            )
            .map_err(|e| e.to_string())?;
    } else {
        state.watchers.unwatch(&folder_id);
    }

    Ok(())
}

#[tauri::command]
pub fn add_watched_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Folder, String> {
    let folder_path = std::path::Path::new(&path);
    if !folder_path.is_dir() {
        return Err("Selected path is not a directory".into());
    }
    let name = folder_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.clone());
    let id = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now().to_rfc3339();

    {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO folders (id, path, name, is_watched, added_at) VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT(path) DO NOTHING",
            params![id, path, name, now],
        )
        .map_err(|e| e.to_string())?;
    }

    let folder_id: String = {
        let conn = state.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row("SELECT id FROM folders WHERE path = ?1", params![path], |r| r.get(0))
            .map_err(|e| e.to_string())?
    };

    state
        .watchers
        .watch(
            crate::commands::media::enricher(&app, &state),
            folder_id.clone(),
            folder_path.to_path_buf(),
        )
        .map_err(|e| e.to_string())?;

    Ok(Folder {
        id: folder_id,
        path,
        name,
        is_watched: true,
        added_at: now,
    })
}

#[tauri::command]
pub fn remove_watched_folder(state: State<'_, AppState>, folder_id: String) -> Result<(), String> {
    state.watchers.unwatch(&folder_id);
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])
        .map_err(|e| e.to_string())?;
    drop(conn);

    let (db_path, app_data_dir) = (state.db_path.clone(), state.app_data_dir.clone());
    std::thread::spawn(move || {
        let cleaned = crate::db::open(&db_path)
            .map_err(anyhow::Error::from)
            .and_then(|conn| crate::maintenance::clean_leftovers(&conn, &app_data_dir));
        if let Err(error) = cleaned {
            log::error!("could not clean up after a removed folder: {error:#}");
        }
    });
    Ok(())
}
