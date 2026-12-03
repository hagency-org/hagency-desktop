//! This device's time zone, named one way across native confirmation windows,
//! so a time reads alike everywhere: 「11 月 1 日 08:00（北京时间）」.

/// IANA names of China's one time zone, said 「北京时间」 while at UTC+8.
const BEIJING: [&str; 5] = ["Asia/Shanghai", "Asia/Chongqing", "Asia/Chungking", "Asia/Harbin", "PRC"];

/// The zone's name: `TZ` when set (as chrono's local clock reads it), else the system's.
fn zone_name() -> Option<String> {
    std::env::var("TZ")
        .ok()
        .map(|tz| tz.trim_start_matches(':').trim().to_owned())
        .filter(|tz| !tz.is_empty())
        .or_else(|| iana_time_zone::get_timezone().ok())
}
/// "UTC", "UTC+8", "UTC-5", "UTC+5:30" for an offset in minutes east of UTC.
fn utc_offset(minutes: i32) -> String {
    if minutes == 0 {
        return "UTC".into();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let (hours, rest) = (minutes.unsigned_abs() / 60, minutes.unsigned_abs() % 60);
    if rest == 0 { format!("UTC{sign}{hours}") } else { format!("UTC{sign}{hours}:{rest:02}") }
}
/// The (English, Chinese) label of a zone at an offset: Beijing time for
/// China's zone at UTC+8, otherwise the offset, which reads the same in both.
pub(crate) fn label_for(zone: Option<&str>, offset_minutes: i32) -> (String, String) {
    if offset_minutes == 480 && zone.is_some_and(|zone| BEIJING.contains(&zone)) {
        return ("Beijing time".into(), "北京时间".into());
    }
    let offset = utc_offset(offset_minutes);
    (offset.clone(), offset)
}
/// Minutes east of UTC on this device's clock at `ms`, or now.
pub(crate) fn offset_minutes(ms: Option<u64>) -> i32 {
    use chrono::TimeZone;
    let at = ms
        .and_then(|ms| i64::try_from(ms).ok())
        .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
        .unwrap_or_else(chrono::Local::now);
    at.offset().local_minus_utc() / 60
}
/// The zone's label at `ms` (or now) in the owner's language.
pub(crate) fn label(ms: Option<u64>) -> String {
    let (en, zh) = label_for(zone_name().as_deref(), offset_minutes(ms));
    if crate::i18n::language() == crate::i18n::Language::Chinese { zh } else { en }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn china_reads_as_beijing_time_and_everywhere_else_as_an_offset() {
        for zone in BEIJING {
            assert_eq!(label_for(Some(zone), 480), ("Beijing time".to_owned(), "北京时间".to_owned()));
        }
        // The same offset elsewhere, or China's name at another offset, is just the offset.
        assert_eq!(label_for(Some("Asia/Singapore"), 480), ("UTC+8".to_owned(), "UTC+8".to_owned()));
        assert_eq!(label_for(None, 480).1, "UTC+8");
        assert_eq!(label_for(Some("Asia/Shanghai"), 540).1, "UTC+9");
        assert_eq!(label_for(Some("UTC"), 0).0, "UTC");
        assert_eq!(label_for(Some("America/New_York"), -300).1, "UTC-5");
        assert_eq!(label_for(Some("Asia/Kolkata"), 330).0, "UTC+5:30");
        assert_eq!(label_for(Some("America/St_Johns"), -150).0, "UTC-2:30");
        assert_eq!(label_for(Some("Asia/Kathmandu"), 345).1, "UTC+5:45");
    }
}
