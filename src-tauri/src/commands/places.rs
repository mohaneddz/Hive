use crate::commands::media::row_to_media_item;
use crate::models::{MediaItem, PlaceGroup};
use crate::state::AppState;
use rusqlite::{params, Connection};
use std::collections::HashMap;
use tauri::State;

/// How many decimals of latitude/longitude two photos must share to land in the
/// same pin. 1 decimal is roughly a city, 2 a neighbourhood, 3 a street.
const DEFAULT_PRECISION: i64 = 1;

/// Same rule as `media::scope_predicate("library")`, written with the `m.` alias
/// these joined queries need.
const LIVE_MEDIA: &str = "m.is_trashed = 0 AND m.is_hidden = 0 AND m.is_archived = 0";

/// Clusters every geotagged photo onto a grid and returns one pin per cell.
/// Coordinates come back averaged, so a pin sits in the middle of its group
/// rather than on the corner of the grid cell.
#[tauri::command(async)]
pub fn list_places(
    state: State<'_, AppState>,
    precision: Option<i64>,
) -> Result<Vec<PlaceGroup>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    places(&conn, precision.unwrap_or(DEFAULT_PRECISION).clamp(0, 4))
}

fn places(conn: &Connection, precision: i64) -> Result<Vec<PlaceGroup>, String> {
    let live = LIVE_MEDIA;

    let mut stmt = conn
        .prepare(&format!(
            "SELECT ROUND(e.gps_lat, ?1) AS cell_lat,
                    ROUND(e.gps_lon, ?1) AS cell_lon,
                    COUNT(*),
                    AVG(e.gps_lat),
                    AVG(e.gps_lon),
                    MIN(COALESCE(m.taken_at, m.created_at)),
                    MAX(COALESCE(m.taken_at, m.created_at))
             FROM exif_data e
             JOIN media_items m ON m.id = e.media_id
             WHERE {live} AND e.gps_lat IS NOT NULL AND e.gps_lon IS NOT NULL
             GROUP BY cell_lat, cell_lon
             ORDER BY COUNT(*) DESC"
        ))
        .map_err(|e| e.to_string())?;

    let raw: Vec<(f64, f64, i64, f64, f64, Option<String>, Option<String>)> = stmt
        .query_map(params![precision], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    // The cover is the newest photo of each pin. SQLite fills `m.id` from the row that holds the
    // maximum, but only when MAX is the sole aggregate, hence the second pass. One query per pin
    // would scan every geotagged photo again for each of them.
    let mut covers: HashMap<(u64, u64), String> = conn
        .prepare(&format!(
            "SELECT ROUND(e.gps_lat, ?1) AS cell_lat, ROUND(e.gps_lon, ?1) AS cell_lon, m.id,
                    MAX(COALESCE(m.taken_at, m.created_at))
             FROM exif_data e
             JOIN media_items m ON m.id = e.media_id
             WHERE {live} AND e.gps_lat IS NOT NULL AND e.gps_lon IS NOT NULL
             GROUP BY cell_lat, cell_lon"
        ))
        .map_err(|e| e.to_string())?
        .query_map(params![precision], |r| Ok((cell_key(r.get(0)?, r.get(1)?), r.get(2)?)))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| e.to_string())?;

    let mut places = Vec::with_capacity(raw.len());
    for (cell_lat, cell_lon, count, lat, lon, earliest, latest) in raw {
        let Some(cover_media_id) = covers.remove(&cell_key(cell_lat, cell_lon)) else { continue };

        places.push(PlaceGroup {
            id: format!("{cell_lat}_{cell_lon}"),
            lat,
            lon,
            count,
            cover_media_id,
            earliest,
            latest,
        });
    }

    Ok(places)
}

/// Lets a grid cell be a map key. Adding zero turns -0.0 into 0.0, which are the same cell.
fn cell_key(lat: f64, lon: f64) -> (u64, u64) {
    ((lat + 0.0).to_bits(), (lon + 0.0).to_bits())
}

/// Every photo belonging to one pin, newest first.
#[tauri::command]
pub fn list_media_at_place(
    state: State<'_, AppState>,
    lat: f64,
    lon: f64,
    precision: Option<i64>,
    limit: i64,
) -> Result<Vec<MediaItem>, String> {
    let conn = state.conn.lock().map_err(|e| e.to_string())?;
    let precision = precision.unwrap_or(DEFAULT_PRECISION).clamp(0, 4);
    let live = LIVE_MEDIA;

    let mut stmt = conn
        .prepare(&format!(
            "SELECT m.id FROM media_items m
             JOIN exif_data e ON e.media_id = m.id
             WHERE {live}
               AND ROUND(e.gps_lat, ?1) = ROUND(?2, ?1)
               AND ROUND(e.gps_lon, ?1) = ROUND(?3, ?1)
             ORDER BY COALESCE(m.taken_at, m.created_at) DESC LIMIT ?4"
        ))
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = stmt
        .query_map(params![precision, lat, lon, limit], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|id| id.ok())
        .collect();

    ids.iter()
        .map(|id| row_to_media_item(&conn, id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_pin_counts_its_photos_and_shows_the_newest() {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        conn.execute("INSERT INTO folders (id, path, name, added_at) VALUES ('f', 'f', 'f', 'x')", []).unwrap();
        for (id, taken, lat, lon, hidden) in [
            ("algiers-old", "2024-01-01 10:00:00", 36.71, 3.11, 0),
            ("algiers-new", "2025-01-01 10:00:00", 36.72, 3.12, 0),
            ("algiers-hidden", "2026-01-01 10:00:00", 36.72, 3.12, 1),
            ("zero-old", "2024-01-01 10:00:00", -0.01, 0.01, 0),
            ("zero-new", "2024-02-01 10:00:00", 0.01, -0.01, 0),
        ] {
            conn.execute(
                "INSERT INTO media_items (id, folder_id, path, filename, hash, size, mime_type, media_type,
                    taken_at, created_at, modified_at, indexed_at, is_hidden)
                 VALUES (?1, 'f', ?1, ?1, 'h', 1, 'image/jpeg', 'image', ?2, ?2, ?2, ?2, ?3)",
                params![id, taken, hidden],
            )
            .unwrap();
            conn.execute("INSERT INTO exif_data (media_id, gps_lat, gps_lon) VALUES (?1, ?2, ?3)", params![id, lat, lon]).unwrap();
        }
        let mut found: Vec<_> = places(&conn, 1).unwrap().into_iter().map(|place| (place.cover_media_id, place.count)).collect();
        found.sort();
        assert_eq!(found, [("algiers-new".to_string(), 2), ("zero-new".to_string(), 2)]);
    }
}
