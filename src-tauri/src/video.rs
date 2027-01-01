//! Duration, dimensions and capture date of a video, read with the system `ffprobe`.

use crate::thumbnails::tool_command;
use chrono::{DateTime, Datelike, Local};
use serde_json::Value;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, PartialEq)]
pub struct VideoFacts {
    pub width: i64,
    pub height: i64,
    pub duration_ms: Option<i64>,
    pub taken_at: Option<String>,
}

pub fn probe_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        tool_command("ffprobe").arg("-version").output().is_ok_and(|output| output.status.success())
    })
}

/// `None` when ffprobe is missing or finds no video stream.
pub fn probe(path: &Path) -> Option<VideoFacts> {
    if !probe_available() {
        return None;
    }
    let output = tool_command("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-select_streams", "v:0", "-show_entries"])
        .arg("format=duration:format_tags:stream=width,height:stream_tags=rotate:stream_side_data=rotation")
        .arg(path)
        .output()
        .ok()?;
    parse(&serde_json::from_slice(&output.stdout).ok()?)
}

fn parse(report: &Value) -> Option<VideoFacts> {
    let stream = &report["streams"][0];
    let (mut width, mut height) = (stream["width"].as_i64()?, stream["height"].as_i64()?);

    // Phones store portrait video as landscape plus a rotation. Older files keep it in a tag.
    let rotation = stream["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|data| data["rotation"].as_f64()))
        .or_else(|| stream["tags"]["rotate"].as_str()?.parse().ok())
        .unwrap_or(0.0);
    if (rotation.abs() as i64) % 180 == 90 {
        std::mem::swap(&mut width, &mut height);
    }

    let duration_ms = report["format"]["duration"]
        .as_str()
        .and_then(|seconds| seconds.parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .map(|seconds| (seconds * 1000.0).round() as i64);

    let tags = &report["format"]["tags"];
    let taken_at = local_date(&tags["com.apple.quicktime.creationdate"], false)
        .or_else(|| local_date(&tags["creation_time"], true));
    Some(VideoFacts { width, height, duration_ms, taken_at })
}

/// Photos store the wall clock time at the place they were taken, so videos do the same. Apple's
/// tag carries that time with its offset; `creation_time` is UTC and is moved to this computer's
/// zone. Encoders that do not know the date write 1904 or 1970.
fn local_date(tag: &Value, utc: bool) -> Option<String> {
    let text = tag.as_str()?;
    let date = DateTime::parse_from_rfc3339(text)
        .or_else(|_| DateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%z"))
        .ok()?;
    let wall_clock = if utc { date.with_timezone(&Local).naive_local() } else { date.naive_local() };
    (wall_clock.year() >= 1990).then(|| wall_clock.format("%Y-%m-%d %H:%M:%S").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rotated_phone_video_is_reported_upright() {
        let facts = parse(&json!({
            "streams": [{ "width": 1920, "height": 1080, "side_data_list": [{ "rotation": -90 }] }],
            "format": { "duration": "11.366341", "tags": {
                "creation_time": "2021-05-01T10:00:00.000000Z",
                "com.apple.quicktime.creationdate": "2021-05-01T12:00:00+0200"
            } }
        }))
        .unwrap();
        assert_eq!(facts, VideoFacts {
            width: 1080,
            height: 1920,
            duration_ms: Some(11366),
            taken_at: Some("2021-05-01 12:00:00".into()),
        });
    }

    #[test]
    fn missing_or_placeholder_values_are_left_empty() {
        let facts = parse(&json!({
            "streams": [{ "width": 640, "height": 480, "tags": { "rotate": "180" } }],
            "format": { "tags": { "creation_time": "1904-01-01T00:00:00.000000Z" } }
        }))
        .unwrap();
        assert_eq!(facts, VideoFacts { width: 640, height: 480, duration_ms: None, taken_at: None });
        assert_eq!(parse(&json!({ "streams": [], "format": {} })), None);
    }
}
