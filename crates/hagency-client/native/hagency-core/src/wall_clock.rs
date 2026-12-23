//! Host timers use UTC instants for persistence and local calendar fields for recurrence.
use chrono::{DateTime, Datelike, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

pub fn at(input: &str, zone: Option<&str>) -> Option<(i64, String)> {
    if let Ok(at) = DateTime::parse_from_rfc3339(input) {
        let name = if let Some(z) = zone {
            let tz: Tz = z.parse().ok()?;
            if at.with_timezone(&tz).naive_local() != at.naive_local() {
                return None;
            }
            z.to_owned()
        } else {
            at.offset().to_string()
        };
        return Some((at.timestamp(), name));
    }
    let zone = zone?;
    let tz: Tz = zone.parse().ok()?;
    let local = NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(input, "%Y-%m-%dT%H:%M"))
        .ok()?;
    Some((
        tz.from_local_datetime(&local).single()?.timestamp(),
        zone.into(),
    ))
}

fn field(input: &str, min: usize, max: usize, names: &[&str]) -> Option<Vec<bool>> {
    let n = |s: &str| {
        s.parse::<usize>()
            .ok()
            .or_else(|| {
                names
                    .iter()
                    .position(|v| s.eq_ignore_ascii_case(v))
                    .map(|i| i + min)
            })
            .filter(|v| (min..=max).contains(v))
    };
    let mut values = vec![false; max + 1];
    for part in input.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<usize>().ok().filter(|v| *v > 0)?),
            None => (part, 1),
        };
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (n(a)?, n(b)?)
        } else {
            (n(range)?, if part.contains('/') { max } else { n(range)? })
        };
        if start > end {
            return None;
        }
        for i in (start..=end).step_by(step) {
            values[i] = true;
        }
    }
    Some(values)
}

/// Strictly after now. Skip missing DST instants and consider both instants in a fold.
pub fn next_cron(expression: &str, zone: &str, now: i64) -> Option<i64> {
    let tz: Tz = zone.parse().ok()?;
    let fields: Vec<_> = expression.split_whitespace().collect();
    let [m, h, d, mo, w] = fields.as_slice() else {
        return None;
    };
    let minute = field(m, 0, 59, &[])?;
    let hour = field(h, 0, 23, &[])?;
    let day = field(d, 1, 31, &[])?;
    let month = field(
        mo,
        1,
        12,
        &[
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ],
    )?;
    let mut week = field(w, 0, 7, &["sun", "mon", "tue", "wed", "thu", "fri", "sat"])?;
    week[0] |= week[7];
    let mut date = DateTime::<Utc>::from_timestamp(now, 0)?
        .with_timezone(&tz)
        .date_naive();
    for _ in 0..366 * 9 {
        let dom = day[date.day() as usize];
        let dow = week[date.weekday().num_days_from_sunday() as usize];
        let matches = if d.starts_with('*') || w.starts_with('*') {
            dom && dow
        } else {
            dom || dow
        };
        if month[date.month() as usize] && matches {
            let mut next = None;
            for (h, _) in hour.iter().enumerate().filter(|(_, v)| **v) {
                for (m, _) in minute.iter().enumerate().filter(|(_, v)| **v) {
                    let local = tz.from_local_datetime(&date.and_hms_opt(h as u32, m as u32, 0)?);
                    for time in [local.earliest(), local.latest()].into_iter().flatten() {
                        let t = time.timestamp();
                        if t > now && next.is_none_or(|n| t < n) {
                            next = Some(t)
                        }
                    }
                }
            }
            if next.is_some() {
                return next;
            }
        }
        date = date.succ_opt()?;
    }
    None
}
