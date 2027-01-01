use crate::models::{ExifData, MediaItem};
use crate::{capture_date, image_decode, thumbnails, video};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::UNIX_EPOCH;

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "avif", "heic", "heif",
];
const VIDEO_EXTS: &[&str] = &["mp4", "mov", "avi", "mkv", "webm"];

pub fn is_supported_media(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    if IMAGE_EXTS.contains(&ext.as_str()) || image_decode::RAW_EXTENSIONS.contains(&ext.as_str()) {
        Some("image")
    } else if VIDEO_EXTS.contains(&ext.as_str()) {
        Some("video")
    } else {
        None
    }
}

pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn read_exif(path: &Path) -> (Option<ExifData>, Option<String>) {
    let Some(file) = File::open(path).ok() else { return (None, None) };
    let mut bufreader = BufReader::new(file);
    let Some(exif) = exif::Reader::new()
        .read_from_container(&mut bufreader)
        .ok() else { return (None, None) };

    let get_str = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().to_string())
    };
    let get_f64 = |tag: exif::Tag| -> Option<f64> {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match &f.value {
                exif::Value::Rational(v) if !v.is_empty() => Some(v[0].to_f64()),
                exif::Value::SRational(v) if !v.is_empty() => Some(v[0].to_f64()),
                _ => f.value.get_uint(0).map(|u| u as f64),
            })
    };
    let get_i64 = |tag: exif::Tag| -> Option<i64> {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
            .map(|u| u as i64)
    };

    let taken_at = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| exif.get_field(exif::Tag::DateTime, exif::In::PRIMARY))
        .map(|field| field.display_value().to_string().replacen(':', "-", 2));

    (Some(ExifData {
        camera_make: get_str(exif::Tag::Make),
        camera_model: get_str(exif::Tag::Model),
        lens: get_str(exif::Tag::LensModel),
        iso: get_i64(exif::Tag::PhotographicSensitivity),
        f_number: get_f64(exif::Tag::FNumber),
        exposure_time: get_str(exif::Tag::ExposureTime),
        focal_length: get_f64(exif::Tag::FocalLength),
        gps_lat: gps_coord(&exif, exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef),
        gps_lon: gps_coord(&exif, exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef),
    }), taken_at)
}

fn gps_coord(exif: &exif::Exif, tag: exif::Tag, ref_tag: exif::Tag) -> Option<f64> {
    let field = exif.get_field(tag, exif::In::PRIMARY)?;
    let vals = match &field.value {
        exif::Value::Rational(v) if v.len() == 3 => v,
        _ => return None,
    };
    let deg = vals[0].to_f64() + vals[1].to_f64() / 60.0 + vals[2].to_f64() / 3600.0;
    let sign = exif
        .get_field(ref_tag, exif::In::PRIMARY)
        .map(|f| f.display_value().to_string())
        .map(|s| if s.starts_with('S') || s.starts_with('W') { -1.0 } else { 1.0 })
        .unwrap_or(1.0);
    Some(deg * sign)
}

/// What the database already holds for a path, read before any file work starts.
#[derive(Clone)]
pub struct KnownFile {
    pub id: String,
    hash: String,
    size: i64,
    mtime_ns: Option<i64>,
    missing_dimensions: bool,
}

pub fn known_file(conn: &Connection, path: &Path) -> rusqlite::Result<Option<KnownFile>> {
    conn.prepare_cached(
        "SELECT id, hash, size, mtime_ns, width IS NULL FROM media_items WHERE path = ?1",
    )?
    .query_row(params![path.to_string_lossy()], |r| {
        Ok(KnownFile {
            id: r.get(0)?,
            hash: r.get(1)?,
            size: r.get(2)?,
            mtime_ns: r.get(3)?,
            missing_dimensions: r.get(4)?,
        })
    })
    .optional()
}

/// The result of reading a file, before anything is written to the database.
pub enum Analysis {
    /// Unsupported, or size and mtime match the index.
    Unchanged,
    /// Same content, but the recorded size or mtime is stale.
    Touched { size: i64, mtime_ns: Option<i64> },
    Changed(Box<MediaFacts>),
}

pub struct MediaFacts {
    pub hash: String,
    pub media_type: &'static str,
    /// The decoded image at thumbnail size.
    pub preview: Option<image::DynamicImage>,
    size: i64,
    mtime_ns: Option<i64>,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
    phash: Option<String>,
    mime_type: String,
    exif: Option<ExifData>,
    taken_at: Option<String>,
    created_at: String,
    modified_at: String,
}

/// Index a single file: hash, extract metadata, insert/update the DB row.
/// Returns None if the file is unsupported or already indexed with the same hash.
#[cfg(test)]
pub fn index_file(
    conn: &Connection,
    folder_id: &str,
    path: &Path,
    force_hash: bool,
) -> anyhow::Result<Option<MediaItem>> {
    let known = known_file(conn, path)?;
    store(conn, folder_id, path, analyze(path, known.as_ref(), force_hash, None)?)
}

pub fn index_edited_file(
    conn: &Connection,
    folder_id: &str,
    path: &Path,
    original: &MediaItem,
) -> anyhow::Result<Option<MediaItem>> {
    let known = known_file(conn, path)?;
    store(conn, folder_id, path, analyze(path, known.as_ref(), true, Some(original))?)
}

/// Reads, hashes and decodes one file. Touches no database, so it is safe to run in parallel.
/// `force_hash` is for watcher events, where a tool may have preserved size and mtime.
pub fn analyze(
    path: &Path,
    known: Option<&KnownFile>,
    force_hash: bool,
    edited_from: Option<&MediaItem>,
) -> anyhow::Result<Analysis> {
    let Some(media_type) = is_supported_media(path) else { return Ok(Analysis::Unchanged) };

    let metadata = std::fs::metadata(path)?;
    let size = metadata.len() as i64;
    let mtime_ns = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_nanos()).ok());
    let retry_decode = image_decode::requires_extended_decoder(path)
        && known.is_some_and(|file| file.missing_dimensions);
    // Videos indexed before Hive read their metadata, or while ffprobe was not installed.
    let retry_probe = media_type == "video"
        && known.is_some_and(|file| file.missing_dimensions)
        && video::probe_available();
    let same_stat = mtime_ns.is_some()
        && known.is_some_and(|file| file.size == size && file.mtime_ns == mtime_ns);
    if !force_hash && !retry_decode && !retry_probe && same_stat {
        return Ok(Analysis::Unchanged);
    }

    let hash = match known {
        Some(file) if retry_probe && same_stat && !force_hash => file.hash.clone(),
        _ => hash_file(path)?,
    };
    let same_file = known.is_some_and(|file| file.hash == hash);
    let decoded = if media_type == "image" && (!same_file || retry_decode) {
        image_decode::open_scaled(path, thumbnails::SIZE_MD.1).ok()
    } else {
        None
    };
    let clip = if media_type == "video" && (!same_file || retry_probe) { video::probe(path) } else { None };
    if same_file && decoded.is_none() && clip.is_none() {
        return Ok(Analysis::Touched { size, mtime_ns });
    }

    let (width, height) = match (&decoded, &clip) {
        (Some(scaled), _) => (Some(scaled.width as i64), Some(scaled.height as i64)),
        (None, Some(clip)) => (Some(clip.width), Some(clip.height)),
        (None, None) => (None, None),
    };
    let duration_ms = clip.as_ref().and_then(|clip| clip.duration_ms);
    let preview = decoded.map(|scaled| scaled.image);
    // The hash only keeps an 8x8 gradient, so a small copy gives the same answer for much less work.
    let phash = preview.as_ref().map(|image| {
        let small = image_decode::fit_within(image, thumbnails::SIZE_SM.1);
        image_hasher::HasherConfig::new().to_hasher().hash_image(&small).to_base64()
    });

    let mime_type = mime_guess::from_path(path).first_or_octet_stream().to_string();
    let (exif, taken_at) = match edited_from {
        Some(original) => (original.exif.clone(), original.taken_at.clone()),
        None if media_type == "image" => read_exif(path),
        None => (None, clip.and_then(|clip| clip.taken_at)),
    };
    // Apps and converters often strip metadata but keep the date in the name.
    let taken_at = taken_at.or_else(|| {
        path.file_name().and_then(|name| capture_date::from_filename(&name.to_string_lossy()))
    });

    let timestamp = |time: std::io::Result<std::time::SystemTime>| {
        time.map(DateTime::<Utc>::from).unwrap_or_else(|_| Utc::now()).to_rfc3339()
    };
    Ok(Analysis::Changed(Box::new(MediaFacts {
        hash,
        media_type,
        preview,
        size,
        mtime_ns,
        width,
        height,
        duration_ms,
        phash,
        mime_type,
        exif,
        taken_at,
        created_at: timestamp(metadata.created()),
        modified_at: timestamp(metadata.modified()),
    })))
}

/// Writes an analysis to the database. Returns the item when its content is new or changed.
pub fn store(
    conn: &Connection,
    folder_id: &str,
    path: &Path,
    analysis: Analysis,
) -> anyhow::Result<Option<MediaItem>> {
    let facts = match analysis {
        Analysis::Unchanged => return Ok(None),
        Analysis::Touched { size, mtime_ns } => {
            conn.prepare_cached("UPDATE media_items SET size = ?1, mtime_ns = ?2 WHERE path = ?3")?
                .execute(params![size, mtime_ns, path.to_string_lossy()])?;
            return Ok(None);
        }
        Analysis::Changed(facts) => *facts,
    };
    let MediaFacts {
        hash, media_type, size, mtime_ns, width, height, duration_ms, phash, mime_type, exif, taken_at,
        created_at, modified_at, ..
    } = facts;

    let previous_hash: Option<String> = conn
        .prepare_cached("SELECT hash FROM media_items WHERE path = ?1")?
        .query_row(params![path.to_string_lossy()], |row| row.get(0))
        .optional()?;
    let indexed_at = Utc::now().to_rfc3339();
    let id = uuid::Uuid::new_v4().to_string();
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    let transaction = conn.is_autocommit().then(|| conn.unchecked_transaction()).transpose()?;
    conn.prepare_cached(
        "INSERT INTO media_items
            (id, folder_id, path, filename, hash, size, width, height, duration_ms,
             mime_type, media_type, taken_at, created_at, modified_at, indexed_at,
             is_favorite, is_trashed, phash, mtime_ns)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?17,?9,?10,?11,?12,?13,?14,0,0,?15,?16)
         ON CONFLICT(path) DO UPDATE SET
            hash=excluded.hash, size=excluded.size, width=excluded.width,
            height=excluded.height, duration_ms=excluded.duration_ms, mime_type=excluded.mime_type,
            media_type=excluded.media_type, taken_at=excluded.taken_at,
            modified_at=excluded.modified_at, indexed_at=CASE WHEN hash = excluded.hash THEN indexed_at ELSE excluded.indexed_at END,
            phash=excluded.phash, mtime_ns=excluded.mtime_ns",
    )?
    .execute(
        params![
            id,
            folder_id,
            path.to_string_lossy(),
            filename,
            hash,
            size,
            width,
            height,
            mime_type,
            media_type,
            taken_at,
            created_at,
            modified_at,
            indexed_at,
            phash,
            mtime_ns,
            duration_ms,
        ],
    )?;

    let media_id: String = conn
        .prepare_cached("SELECT id FROM media_items WHERE path = ?1")?
        .query_row(params![path.to_string_lossy()], |r| r.get(0))?;
    let is_new = media_id == id;

    if let Some(exif) = &exif {
        conn.prepare_cached(
            "INSERT INTO exif_data
                (media_id, camera_make, camera_model, lens, iso, f_number,
                 exposure_time, focal_length, gps_lat, gps_lon)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(media_id) DO UPDATE SET
                camera_make=excluded.camera_make, camera_model=excluded.camera_model,
                lens=excluded.lens, iso=excluded.iso, f_number=excluded.f_number,
                exposure_time=excluded.exposure_time, focal_length=excluded.focal_length,
                gps_lat=excluded.gps_lat, gps_lon=excluded.gps_lon",
        )?
        .execute(
            params![
                media_id,
                exif.camera_make,
                exif.camera_model,
                exif.lens,
                exif.iso,
                exif.f_number,
                exif.exposure_time,
                exif.focal_length,
                exif.gps_lat,
                exif.gps_lon,
            ],
        )?;
    } else if !is_new {
        // A replacement file without EXIF must not keep the old camera or GPS data.
        conn.execute("DELETE FROM exif_data WHERE media_id = ?1", params![media_id])?;
    }

    upsert_fts(conn, &media_id, &filename, exif.as_ref(), is_new)?;
    if previous_hash.is_some_and(|previous| previous != hash) {
        forget_ai_results(conn, &media_id)?;
    }
    if let Some(transaction) = transaction {
        transaction.commit()?;
    }

    Ok(Some(MediaItem {
        id: media_id,
        folder_id: folder_id.to_string(),
        path: path.to_string_lossy().to_string(),
        filename,
        hash,
        size,
        width,
        height,
        duration_ms,
        mime_type,
        media_type: media_type.to_string(),
        taken_at,
        created_at,
        modified_at,
        indexed_at,
        is_favorite: false,
        is_trashed: false,
        trashed_at: None,
        is_hidden: false,
        is_archived: false,
        last_viewed_at: None,
        title: None,
        description: None,
        taken_at_override: None,
        edited_at: None,
        nsfw_score: None,
        exif,
        thumbnail_path: None,
    }))
}

/// What the models saw was the old content. Faces stay, because they carry names and corrections
/// the user made by hand.
fn forget_ai_results(conn: &Connection, media_id: &str) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM embeddings WHERE media_id = ?1",
        "DELETE FROM captions WHERE media_id = ?1",
        "DELETE FROM tags WHERE media_id = ?1 AND source = 'auto'",
        "UPDATE media_fts SET ocr_text = '' WHERE media_id = ?1",
        "UPDATE media_items SET ocr_scanned = 0, blur_score = NULL, aesthetic_score = NULL, nsfw_score = NULL
          WHERE id = ?1",
    ] {
        conn.execute(sql, params![media_id])?;
    }
    Ok(())
}

fn upsert_fts(
    conn: &Connection,
    media_id: &str,
    filename: &str,
    exif: Option<&ExifData>,
    is_new: bool,
) -> rusqlite::Result<()> {
    // `media_id` is not indexed in the FTS table, so both of these scan all of it. Doing that
    // for every new file would make a first scan slower with each photo added.
    let mut existing_ocr = String::new();
    if !is_new {
        existing_ocr = conn
            .query_row(
                "SELECT ocr_text FROM media_fts WHERE media_id = ?1",
                params![media_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        conn.execute("DELETE FROM media_fts WHERE media_id = ?1", params![media_id])?;
    }
    conn.prepare_cached(
        "INSERT INTO media_fts (media_id, filename, camera_make, camera_model, ocr_text)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(
        params![
            media_id,
            filename,
            exif.and_then(|e| e.camera_make.clone()),
            exif.and_then(|e| e.camera_model.clone()),
            existing_ocr,
        ],
    )?;
    Ok(())
}

/// Replace the OCR text indexed for a media item.
pub fn update_fts_ocr_text(conn: &Connection, media_id: &str, ocr_text: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE media_fts SET ocr_text = ?2 WHERE media_id = ?1",
        params![media_id, ocr_text],
    )?;
    Ok(())
}

pub fn walk_folder(root: &Path) -> impl Iterator<Item = std::path::PathBuf> + '_ {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .filter(|p| is_supported_media(p).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_scan_skips_unchanged_metadata_but_watcher_checks_content() {
        let dir = std::env::temp_dir().join(format!("hive_index_fixture_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("fixture.db");
        let image_path = dir.join("fixture.bmp");
        let conn = crate::db::open(&db_path).unwrap();
        conn.execute("INSERT INTO folders (id, path, name, added_at) VALUES ('folder', ?1, 'Fixture', '2026-01-01')", params![dir.to_string_lossy()]).unwrap();
        image::RgbImage::from_pixel(16, 16, image::Rgb([12, 34, 56])).save(&image_path).unwrap();
        let first = index_file(&conn, "folder", &image_path, false).unwrap().unwrap();
        conn.execute("INSERT INTO exif_data (media_id, camera_make) VALUES (?1, 'Old camera')", params![first.id]).unwrap();
        let modified = std::fs::metadata(&image_path).unwrap().modified().unwrap();
        assert!(index_file(&conn, "folder", &image_path, false).unwrap().is_none());
        image::RgbImage::from_pixel(16, 16, image::Rgb([56, 34, 12])).save(&image_path).unwrap();
        std::fs::File::options().write(true).open(&image_path).unwrap().set_modified(modified).unwrap();
        assert!(index_file(&conn, "folder", &image_path, false).unwrap().is_none());
        let changed = index_file(&conn, "folder", &image_path, true).unwrap().unwrap();
        assert_ne!(first.hash, changed.hash);
        let stale_exif: i64 = conn.query_row("SELECT COUNT(*) FROM exif_data WHERE media_id = ?1", params![first.id], |row| row.get(0)).unwrap();
        assert_eq!(stale_exif, 0);

        conn.execute("INSERT INTO exif_data (media_id, camera_make, gps_lon) VALUES (?1, 'Test camera', -12.5)", params![changed.id]).unwrap();
        conn.execute("UPDATE media_items SET taken_at = '2026-01-02' WHERE id = ?1", params![changed.id]).unwrap();
        let original = crate::commands::media::row_to_media_item(&conn, &changed.id).unwrap();
        let copy = dir.join("edited.png");
        std::fs::copy(&image_path, &copy).unwrap();
        let edited = index_edited_file(&conn, "folder", &copy, &original).unwrap().unwrap();
        let saved = crate::commands::media::row_to_media_item(&conn, &edited.id).unwrap();
        assert_eq!(saved.taken_at.as_deref(), Some("2026-01-02"));
        assert_eq!(saved.exif.unwrap().gps_lon, Some(-12.5));
        let make: String = conn.query_row("SELECT camera_make FROM media_fts WHERE media_id = ?1", params![saved.id], |row| row.get(0)).unwrap();
        assert_eq!(make, "Test camera");
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replaced_content_is_analysed_again_but_keeps_manual_work() {
        let dir = std::env::temp_dir().join(format!("hive_reanalyse_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("IMG_20240627_231346.png");
        let conn = crate::db::open(&dir.join("fixture.db")).unwrap();
        conn.execute("INSERT INTO folders (id, path, name, added_at) VALUES ('f', 'f', 'f', 'x')", []).unwrap();
        image::RgbImage::from_pixel(16, 16, image::Rgb([12, 34, 56])).save(&path).unwrap();
        let item = index_file(&conn, "f", &path, false).unwrap().unwrap();
        assert_eq!(item.taken_at.as_deref(), Some("2024-06-27 23:13:46"));
        conn.execute_batch(&format!(
            "INSERT INTO embeddings (media_id, model, dim, vector, created_at) VALUES ('{0}', 'm', 1, X'00', 'x');
             INSERT INTO captions (media_id, text, model, created_at) VALUES ('{0}', 't', 'm', 'x');
             INSERT INTO tags (id, media_id, tag, confidence, source, created_at)
             VALUES ('1', '{0}', 'cat', 1, 'auto', 'x'), ('2', '{0}', 'mine', 1, 'manual', 'x');
             UPDATE media_items SET ocr_scanned = 1, nsfw_score = 0.9;",
            item.id
        ))
        .unwrap();
        image::RgbImage::from_pixel(16, 16, image::Rgb([56, 34, 12])).save(&path).unwrap();
        assert_eq!(index_file(&conn, "f", &path, true).unwrap().unwrap().id, item.id);
        let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM embeddings") + count("SELECT COUNT(*) FROM captions"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM tags WHERE tag = 'mine'"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM tags"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM media_items WHERE ocr_scanned = 0 AND nsfw_score IS NULL"), 1);
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs ffmpeg and ffprobe: `cargo test -- --ignored indexing::tests`.
    #[test]
    #[ignore]
    fn videos_indexed_without_metadata_get_it_on_the_next_scan() {
        let dir = std::env::temp_dir().join(format!("hive_video_meta_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("RDT_20231120_150100.mp4");
        let made = thumbnails::ffmpeg_command()
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=2:size=320x240:rate=10"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        let conn = crate::db::open(&dir.join("fixture.db")).unwrap();
        conn.execute("INSERT INTO folders (id, path, name, added_at) VALUES ('f', 'f', 'f', 'x')", []).unwrap();
        let item = index_file(&conn, "f", &path, false).unwrap().unwrap();
        assert_eq!((item.width, item.height, item.duration_ms), (Some(320), Some(240), Some(2000)));
        assert_eq!(item.taken_at.as_deref(), Some("2023-11-20 15:01:00"));

        conn.execute("UPDATE media_items SET width = NULL, height = NULL, duration_ms = NULL, indexed_at = 'before'", []).unwrap();
        assert_eq!(index_file(&conn, "f", &path, false).unwrap().unwrap().duration_ms, Some(2000));
        let indexed_at: String = conn.query_row("SELECT indexed_at FROM media_items", [], |row| row.get(0)).unwrap();
        assert_eq!(indexed_at, "before", "an old video must not show up as recently added");
        assert!(index_file(&conn, "f", &path, false).unwrap().is_none());
        drop(conn);
        let _ = std::fs::remove_dir_all(dir);
    }
}
