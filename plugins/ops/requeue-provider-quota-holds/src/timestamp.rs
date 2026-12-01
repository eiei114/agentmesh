//! The controller's timestamp wire format.
//!
//! `lane_health.parse` accepts the whole of Python's
//! `datetime.fromisoformat`. The requeue decision only ever compares
//! timestamps that carry an offset, because `stamp` drops a naive value, so
//! this adapter reads the offset-bearing RFC 3339 spelling Multica writes and
//! answers `None` for everything else. That difference is documented in
//! `testdata/README.md`: a spelling Python reads but RFC 3339 does not is
//! outside the wire format this port answers.

use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Parse an offset-bearing RFC 3339 timestamp, or `None` where Python's
/// `lane_health.parse` would answer a naive or unparsable value.
///
/// Python keeps microseconds and drops finer digits, so a parsed nanosecond
/// value is truncated here.
pub(crate) fn parse(raw: &str) -> Option<OffsetDateTime> {
    let stamp = OffsetDateTime::parse(raw, &Rfc3339).ok()?;
    stamp.replace_nanosecond(stamp.microsecond() * 1_000).ok()
}

/// Render a stamp the way Python's `datetime.isoformat` does for an aware
/// value: `YYYY-MM-DDTHH:MM:SS[.ffffff]±HH:MM[:SS]`.
pub(crate) fn isoformat(stamp: OffsetDateTime) -> String {
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        stamp.year(),
        u8::from(stamp.month()),
        stamp.day(),
        stamp.hour(),
        stamp.minute(),
        stamp.second()
    );
    let micros = stamp.microsecond();
    if micros != 0 {
        text.push_str(&format!(".{micros:06}"));
    }
    let seconds = stamp.offset().whole_seconds();
    text.push(if seconds < 0 { '-' } else { '+' });
    let magnitude = seconds.abs();
    text.push_str(&format!(
        "{:02}:{:02}",
        magnitude / 3600,
        magnitude / 60 % 60
    ));
    if magnitude % 60 != 0 {
        text.push_str(&format!(":{:02}", magnitude % 60));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_wire_format() {
        assert_eq!(
            parse("2026-12-01T03:47:27Z"),
            parse("2026-12-01T03:47:27+00:00")
        );
        assert_eq!(
            parse("2026-12-01T12:47:27+09:00")
                .unwrap()
                .offset()
                .whole_hours(),
            9
        );
    }

    #[test]
    fn drops_naive_and_unparsable_values() {
        for text in [
            "2026-12-01T03:47:27",
            "2026-12-01",
            "2026-W49",
            "None",
            "",
            "2026-12-01T03:47:27Z ",
            "2026-02-30T03:47:27Z",
            "20261201T034727Z",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn truncates_fractions_to_microseconds() {
        assert_eq!(
            parse("2026-12-01T03:47:27.123456789Z"),
            parse("2026-12-01T03:47:27.123456Z")
        );
        assert_eq!(
            parse("2026-12-01T03:47:27.5Z"),
            parse("2026-12-01T03:47:27.500000Z")
        );
    }

    #[test]
    fn renders_python_isoformat() {
        assert_eq!(
            isoformat(parse("2026-12-01T03:47:27Z").unwrap()),
            "2026-12-01T03:47:27+00:00"
        );
        assert_eq!(
            isoformat(parse("2026-12-01T03:47:27.5Z").unwrap()),
            "2026-12-01T03:47:27.500000+00:00"
        );
        assert_eq!(
            isoformat(parse("2026-12-01T12:47:27+09:00").unwrap()),
            "2026-12-01T12:47:27+09:00"
        );
        assert_eq!(
            isoformat(parse("2026-12-01T03:47:27-05:30").unwrap()),
            "2026-12-01T03:47:27-05:30"
        );
    }
}
