//! Housekeeping that no foreign key does for us.

use crate::{capture_date, thumbnails};
use rusqlite::{params, Connection};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

/// Files and people younger than this may belong to a scan that has not committed yet.
const GRACE: Duration = Duration::from_secs(60 * 60);

/// Removes what deleted items leave behind: search rows, thumbnails, previews, face crops and
/// people without any face.
pub fn clean_leftovers(conn: &Connection, app_data_dir: &Path) -> anyhow::Result<()> {
    conn.execute("DELETE FROM media_fts WHERE media_id NOT IN (SELECT id FROM media_items)", [])?;
    let cutoff = chrono::Utc::now() - chrono::Duration::from_std(GRACE)?;
    conn.execute(
        "DELETE FROM people WHERE created_at < ?1
            AND id NOT IN (SELECT person_id FROM faces WHERE person_id IS NOT NULL)",
        params![cutoff.to_rfc3339()],
    )?;

    // Thumbnails are named `<media id>_<hash>_<size>.jpg`, face crops `<face id>.jpg`.
    remove_unowned(conn, &thumbnails::thumbnail_dir(app_data_dir), "SELECT id FROM media_items")?;
    remove_unowned(conn, &app_data_dir.join("face_crops"), "SELECT id FROM faces")?;
    Ok(())
}

fn remove_unowned(conn: &Connection, dir: &Path, owners_sql: &str) -> anyhow::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    let owners: HashSet<String> =
        conn.prepare(owners_sql)?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let owner = name.to_string_lossy();
        let owner = owner.split(['_', '.']).next().unwrap_or_default();
        // Anything not named after an id was not put here by Hive.
        if uuid::Uuid::parse_str(owner).is_err() || owners.contains(owner) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > GRACE));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Dates items indexed before Hive read dates from filenames. Returns whether any changed.
pub fn date_from_filenames(conn: &mut Connection) -> anyhow::Result<bool> {
    let undated: Vec<(String, String)> = conn
        .prepare("SELECT id, filename FROM media_items WHERE taken_at IS NULL")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let transaction = conn.transaction()?;
    let mut changed = false;
    for (id, filename) in undated {
        if let Some(date) = capture_date::from_filename(&filename) {
            transaction
                .prepare_cached("UPDATE media_items SET taken_at = ?1 WHERE id = ?2")?
                .execute(params![date, id])?;
            changed = true;
        }
    }
    transaction.commit()?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftovers_go_and_everything_in_use_stays() {
        let dir = std::env::temp_dir().join(format!("hive_leftovers_{}", uuid::Uuid::new_v4()));
        let (thumbs, crops) = (thumbnails::thumbnail_dir(&dir), dir.join("face_crops"));
        std::fs::create_dir_all(&thumbs).unwrap();
        std::fs::create_dir_all(&crops).unwrap();
        let mut conn = crate::db::open(&dir.join("hive.db")).unwrap();
        let id = || uuid::Uuid::new_v4().to_string();
        let (kept, gone, face, old_face, fresh) = (id(), id(), id(), id(), id());
        conn.execute_batch(&format!(
            "INSERT INTO folders (id, path, name, added_at) VALUES ('f', 'f', 'f', 'x');
             INSERT INTO media_items (id, folder_id, path, filename, hash, size, mime_type, media_type, created_at, modified_at, indexed_at)
             VALUES ('{kept}', 'f', 'p', 'IMG_20240627_231346.jpg', 'h', 1, 'image/jpeg', 'image', 'x', 'x', 'x');
             INSERT INTO media_fts (media_id, filename) VALUES ('{kept}', 'a'), ('{gone}', 'b');
             INSERT INTO people (id, name, created_at) VALUES ('p1', 'Used', '2020'), ('p2', 'Unused', '2020'), ('p3', 'New', '9999');
             INSERT INTO faces (id, media_id, person_id, x0, y0, x1, y1, embedding, created_at)
             VALUES ('{face}', '{kept}', 'p1', 0, 0, 1, 1, X'00', 'x');"
        ))
        .unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(7200);
        let write = |path: std::path::PathBuf, aged: bool| {
            let file = std::fs::File::create(&path).unwrap();
            if aged {
                file.set_modified(old).unwrap();
            }
            path
        };
        let stays = [
            write(thumbs.join(format!("{kept}_ab_sm.jpg")), true),
            write(thumbs.join(format!("{fresh}_ab_sm.jpg")), false),
            write(thumbs.join("notes.txt"), true),
            write(crops.join(format!("{face}.jpg")), true),
        ];
        let goes = [
            write(thumbs.join(format!("{gone}_ab_sm.jpg")), true),
            write(thumbs.join(format!("{gone}_ab_preview.jpg")), true),
            write(crops.join(format!("{old_face}.jpg")), true),
        ];

        clean_leftovers(&conn, &dir).unwrap();
        assert!(stays.iter().all(|path| path.exists()));
        assert!(goes.iter().all(|path| !path.exists()));
        let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM media_fts"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM people"), 2);

        assert!(date_from_filenames(&mut conn).unwrap());
        assert!(!date_from_filenames(&mut conn).unwrap());
        let date: String = conn.query_row("SELECT taken_at FROM media_items", [], |row| row.get(0)).unwrap();
        assert_eq!(date, "2024-06-27 23:13:46");
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }
}
