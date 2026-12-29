use jiff::{Span, Timestamp, ToSpan, civil::DateTime, tz::TimeZone};

/// A time as this machine shows it, or in UTC; one not understood as it came
pub fn shown(text: &str, utc: bool) -> String {
    let Ok(time) = text.parse::<Timestamp>() else {
        return text.to_owned();
    };
    let zone = if utc {
        TimeZone::UTC
    } else {
        TimeZone::system()
    };
    time.to_zoned_datetime(zone)
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// `30s`, `10m`, `2h`, `1d`
pub fn span(text: &str) -> Option<Span> {
    let text = text.trim();
    let unit = text.chars().last()?;
    let count: i64 = text[..text.len() - unit.len_utf8()].trim().parse().ok()?;
    if !(1..=100_000).contains(&count) {
        return None;
    }
    match unit {
        's' => Some(count.seconds()),
        'm' => Some(count.minutes()),
        'h' => Some(count.hours()),
        /* A timestamp knows no days */
        'd' => Some((count * 24).hours()),
        _ => None,
    }
}

/// A span's whole length
pub fn seconds(span: &Span) -> i64 {
    span.get_hours() as i64 * 3600 + span.get_minutes() * 60 + span.get_seconds()
}

/// A span back from now, or a time: one with no zone is this machine's
pub fn since(text: &str, now: Timestamp) -> Option<Timestamp> {
    if let Some(span) = span(text) {
        return now.checked_sub(span).ok();
    }
    if let Ok(time) = text.parse::<Timestamp>() {
        return Some(time);
    }
    let local = text.parse::<DateTime>().ok()?;
    Some(
        local
            .to_zoned_datetime(TimeZone::system())
            .ok()?
            .timestamp(),
    )
}

/// Of one moment, whatever zone each is told in: a host tells its own, which
/// may change meanwhile
pub fn is_same(one: &str, other: &str) -> bool {
    match (one.parse::<Timestamp>(), other.parse::<Timestamp>()) {
        (Ok(one), Ok(other)) => one == other,
        _ => one == other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_span_or_a_time() {
        let now: Timestamp = "2026-12-27T10:00:00Z".parse().unwrap();
        let at = |t: &str| since(t, now).map(|t| t.to_string());
        assert_eq!(at("10m").as_deref(), Some("2026-12-27T09:50:00Z"));
        assert_eq!(at("1d").as_deref(), Some("2026-12-26T10:00:00Z"));
        assert_eq!(
            at("2026-12-02T10:00:00+03:00").as_deref(),
            Some("2026-12-02T07:00:00Z")
        );
        assert!(at("2026-12-02T10:00").is_some());
        for wrong in ["", "10", "m", "-5m", "0s", "ten", "5ç"] {
            assert_eq!(at(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn shows_what_it_does_not_understand_as_it_is() {
        assert_eq!(shown("soon", true), "soon");
        assert_eq!(
            shown("2026-12-27T10:00:00.123Z", true),
            "2026-12-27 10:00:00"
        );
    }

    #[test]
    fn knows_a_moment_in_another_zone() {
        assert!(is_same(
            "2026-12-28T10:00:00.120+03:00",
            "2026-12-28T07:00:00.120Z"
        ));
        assert!(!is_same(
            "2026-12-28T10:00:00.120Z",
            "2026-12-28T10:00:00.121Z"
        ));
        assert!(is_same("", "") && !is_same("", "2026-12-28T07:00:00Z"));
    }
}
