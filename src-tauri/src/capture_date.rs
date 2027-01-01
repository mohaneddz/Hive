//! Reads a capture date out of a filename, for files whose own metadata was stripped.

use chrono::{Datelike, NaiveDate};

/// Phones and apps name files `IMG_20240627_231346.jpg`, `2024-07-30-160412805.mp4` or
/// `IMG-20240627-WA0012.jpg`. Returns `YYYY-MM-DD HH:MM:SS`, the format EXIF dates are stored
/// in, with midnight when the name has no time.
pub fn from_filename(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    (0..bytes.len())
        .filter(|&start| start == 0 || !bytes[start - 1].is_ascii_digit())
        .find_map(|start| date_at(bytes, start))
}

fn number(bytes: &[u8], start: usize, digits: usize) -> Option<u32> {
    let part = bytes.get(start..start + digits)?;
    part.iter().all(u8::is_ascii_digit).then(|| {
        part.iter().fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
    })
}

fn is_digit(bytes: &[u8], index: usize) -> bool {
    bytes.get(index).is_some_and(u8::is_ascii_digit)
}

fn skip(bytes: &[u8], index: usize, allowed: &[u8]) -> usize {
    index + usize::from(bytes.get(index).is_some_and(|byte| allowed.contains(byte)))
}

fn date_at(bytes: &[u8], start: usize) -> Option<String> {
    let year = number(bytes, start, 4)?;
    let month_at = skip(bytes, start + 4, b"-_.");
    let day_at = skip(bytes, month_at + 2, b"-_.");
    // Both separators or neither, so that `2024_0630` style counters are not read as dates.
    if (month_at > start + 4) != (day_at > month_at + 2) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year as i32, number(bytes, month_at, 2)?, number(bytes, day_at, 2)?)?;
    let today = chrono::Local::now().date_naive();
    if date.year() < 1990 || date > today + chrono::Days::new(1) {
        return None;
    }

    let end = day_at + 2;
    let time = if is_digit(bytes, end) {
        // `20240627231346`. Any other longer run of digits is an id that looks like a date.
        if is_digit(bytes, end + 6) {
            return None;
        }
        Some(time_at(bytes, end)?)
    } else {
        time_at(bytes, skip(bytes, end, b"-_ .T"))
    };
    let (hour, minute, second) = time.unwrap_or((0, 0, 0));
    Some(format!("{date} {hour:02}:{minute:02}:{second:02}"))
}

fn time_at(bytes: &[u8], start: usize) -> Option<(u32, u32, u32)> {
    let minute_at = skip(bytes, start + 2, b"-_.");
    let second_at = skip(bytes, minute_at + 2, b"-_.");
    let time = (number(bytes, start, 2)?, number(bytes, minute_at, 2)?, number(bytes, second_at, 2)?);
    (time.0 < 24 && time.1 < 60 && time.2 < 60).then_some(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_names_phones_and_apps_use() {
        for (name, expected) in [
            ("IMG_20240627_231346_compressed.webp", "2024-06-27 23:13:46"),
            ("RDT_20231120_150100_compressed.mp4", "2023-11-20 15:01:00"),
            ("2024-07-30-160412805_compressed.mp4", "2024-07-30 16:04:12"),
            ("2024-08-14_08-28-57_672.webp", "2024-08-14 08:28:57"),
            ("20240627231346.jpg", "2024-06-27 23:13:46"),
            ("IMG-20240627-WA0012.jpg", "2024-06-27 00:00:00"),
            ("Screenshot 2024-06-27.png", "2024-06-27 00:00:00"),
        ] {
            assert_eq!(from_filename(name).as_deref(), Some(expected), "{name}");
        }
    }

    #[test]
    fn ignores_numbers_that_only_resemble_dates() {
        for name in [
            "1722636518308_110850.webp",
            "451215844_461390960045175_4669183450942346057.webp",
            "received_1078073892903762.mp4",
            "202406271.jpg",
            "20241345_120000.jpg",
            "20990101_120000.jpg",
            "IMG_2024.jpg",
            "عقوبة.mp4",
        ] {
            assert_eq!(from_filename(name), None, "{name}");
        }
    }
}
