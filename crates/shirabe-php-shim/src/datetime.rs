use crate::{PhpMixed, display_to_bytes, intval, php_regex, php_str, preg_match, utf8_text};
use bstr::{BStr, BString};
use chrono::Datelike as _;

/// Parse the subset of the strtotime()/date_create() grammar that Composer actually emits.
///
/// Supported: ISO8601/RFC3339 (`2023-01-15T12:34:56Z`, `...+00:00`), `Y-m-d H:i:s`, `Y-m-d`,
/// and `@<unixtime>`. Inputs without an explicit offset are interpreted as UTC. Anything else
/// returns `None` rather than guessing, mirroring PHP returning `false` on unrecognized input.
#[expect(clippy::disallowed_types, reason = "chrono parses text")]
fn parse_to_fixed(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let s = s.trim_ascii();
    if s.is_empty() {
        return None;
    }

    // `@<unixtime>` (optionally with a fractional part) denotes a Unix timestamp in UTC.
    if let Some(rest) = s.strip_prefix('@') {
        let secs = if let Some((whole, _frac)) = rest.split_once('.') {
            whole.parse::<i64>().ok()?
        } else {
            rest.parse::<i64>().ok()?
        };
        let utc = chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)?;
        return Some(utc.fixed_offset());
    }

    // RFC3339 / ISO8601 with an explicit offset or trailing `Z`.
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt);
    }

    // `Y-m-d H:i:s` and `Y-m-d`, both interpreted as UTC.
    let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
        })?;
    let utc = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc);
    Some(utc.fixed_offset())
}

pub fn date_create<Tz: chrono::TimeZone>(
    s: impl AsRef<[u8]>,
) -> chrono::ParseResult<chrono::DateTime<Tz>>
where
    chrono::DateTime<Tz>: From<chrono::DateTime<chrono::FixedOffset>>,
{
    // Every format `parse_to_fixed` accepts is ASCII, so bytes that are not UTF-8 cannot parse.
    match utf8_text(s.as_ref()).and_then(parse_to_fixed) {
        Some(dt) => Ok(dt.into()),
        // PHP `date_create` returns `false` here; the closest faithful signal under chrono's
        // `ParseResult` is a parse error, produced by replaying a deliberately invalid parse.
        None => Err(chrono::DateTime::parse_from_rfc3339("").unwrap_err()),
    }
}

/// `DateTime::createFromFormat()` in UTC, over the three date formats RFC 9110 requires recipients
/// of an HTTP date to accept: `!*, d M Y H:i:s \G\M\T`, `!*, d-M-y H:i:s \G\M\T` and
/// `!* M j H:i:s Y`. The day name, which `*` skips, is not checked against the date.
pub fn date_create_from_http_date(s: impl AsRef<[u8]>) -> Option<chrono::DateTime<chrono::Utc>> {
    // Every accepted format is ASCII, so bytes that are not UTF-8 cannot parse.
    let s = utf8_text(s.as_ref())?;
    let naive = if let Some((_, date)) = s.split_once(", ") {
        chrono::NaiveDateTime::parse_from_str(date, "%d %b %Y %H:%M:%S GMT")
            .or_else(|_| chrono::NaiveDateTime::parse_from_str(date, "%d-%b-%y %H:%M:%S GMT"))
    } else {
        let (_, date) = s.split_once(' ')?;
        chrono::NaiveDateTime::parse_from_str(date.trim_ascii_start(), "%b %e %H:%M:%S %Y")
    };

    Some(naive.ok()?.and_utc())
}

/// PHP: `\DateTimeImmutable::createFromFormat('!Y-m-d', $date)`, in the timezone the result is
/// compared in.
pub fn date_create_from_ymd(date: impl AsRef<[u8]>) -> Option<chrono::NaiveDateTime> {
    let matches = preg_match(php_regex!(r"{^(\d{4})-(\d{1,2})-(\d{1,2})$}D"), &date)?;
    let part = |group| intval(&PhpMixed::string(matches.get(group).unwrap_or_default()));

    Some(date_with_overflow(part(1), part(2), part(3)).into())
}

/// PHP: `$date->modify("+$months months")`.
pub fn date_add_months(date: chrono::NaiveDateTime, months: i64) -> chrono::NaiveDateTime {
    date_with_overflow(
        date.year().into(),
        i64::from(date.month()) + months,
        date.day().into(),
    )
    .and_time(date.time())
}

/// The date PHP makes of a month or day out of range, which carries over: February 31st is March
/// 2nd or 3rd.
fn date_with_overflow(year: i64, month: i64, day: i64) -> chrono::NaiveDate {
    let months = year * 12 + month - 1;
    let first_of_month = chrono::NaiveDate::from_ymd_opt(
        months.div_euclid(12) as i32,
        months.rem_euclid(12) as u32 + 1,
        1,
    )
    .expect("a year of 4 digits is in range");
    first_of_month + chrono::Duration::days(day - 1)
}

/// PHP: \DATE_RFC3339 ("Y-m-d\TH:i:sP").
#[expect(clippy::disallowed_types, reason = "chrono takes a text format")]
pub const DATE_RFC3339: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// PHP: \DATE_RFC3339_EXTENDED, as the PHP format string.
pub const DATE_RFC3339_EXTENDED: &BStr = php_str(b"Y-m-d\\TH:i:s.vP");

/// PHP: \DATE_ATOM (equivalent to \DATE_RFC3339).
#[expect(clippy::disallowed_types, reason = "chrono takes a text format")]
pub const DATE_ATOM: &str = DATE_RFC3339;

/// Convert PHP-compatible date time format to strftime-compatible format.
/// Only the patterns Composer actually passes are supported; anything else panics.
#[expect(clippy::disallowed_types, reason = "chrono takes a text format")]
pub fn date_format_to_strftime(format: &[u8]) -> &'static str {
    match format {
        b"Y-m-d H:i:s" => "%Y-%m-%d %H:%M:%S",
        b"Y/m/d H:i:s" => "%Y/%m/%d %H:%M:%S",
        b"Y-m-d Hi" => "%Y-%m-%d %H%M",
        b"Y-m-d" => "%Y-%m-%d",
        b"D, d M Y H:i:s \\G\\M\\T" => "%a, %d %b %Y %H:%M:%S GMT",
        b"Ymd" => "%Y%m%d",
        b"Y-m-d\\TH:i:s.vP" => "%Y-%m-%dT%H:%M:%S%.3f%:z",
        other => panic!("Unsupported PHP date format: {:?}", BStr::new(other)),
    }
}

/// Subset of strtotime() covering what Composer passes: `now`, the absolute formats handled by
/// `parse_to_fixed`, and simple single-unit relative offsets such as `-8 days` / `+3 hours`.
///
/// Returns `None` for anything else, matching PHP `strtotime()` returning `false`, rather than
/// silently mis-handling an unsupported expression.
pub fn strtotime(time: impl AsRef<[u8]>) -> Option<i64> {
    // Every format this accepts is ASCII, so bytes that are not UTF-8 cannot parse.
    let trimmed = utf8_text(time.as_ref())?.trim_ascii();

    if trimmed.eq_ignore_ascii_case("now") {
        return Some(self::time());
    }

    if let Some(dt) = parse_to_fixed(trimmed) {
        return Some(dt.timestamp());
    }

    parse_relative(trimmed).map(|delta| self::time() + delta)
}

/// Parse a single-unit relative offset like `-8 days`, `+3hours`, `1 week`, returning the signed
/// number of seconds. Whitespace between the count and unit is optional, as PHP accepts both.
#[expect(clippy::disallowed_types, reason = "str::parse() takes text")]
fn parse_relative(s: &str) -> Option<i64> {
    let s = s.trim_ascii();
    let split = s
        .find(|c: char| c.is_ascii_alphabetic())
        .filter(|&i| i > 0)?;
    let (count_part, unit_part) = s.split_at(split);
    let count: i64 = count_part.trim_ascii().parse().ok()?;

    let unit = unit_part.trim_ascii().to_ascii_lowercase();
    let per_unit = match unit.as_str() {
        "sec" | "secs" | "second" | "seconds" => 1,
        "min" | "mins" | "minute" | "minutes" => 60,
        "hour" | "hours" => 60 * 60,
        "day" | "days" => 24 * 60 * 60,
        "week" | "weeks" => 7 * 24 * 60 * 60,
        _ => return None,
    };
    Some(count * per_unit)
}

pub fn time() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn microtime() -> f64 {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    duration.as_secs_f64()
}

/// PHP: `date()`, rendering in UTC.
pub fn date_utc(format: impl AsRef<[u8]>, timestamp: Option<i64>) -> BString {
    let timestamp = timestamp.unwrap_or_else(time);
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)
        .expect("date() timestamp out of range");
    display_to_bytes(dt.format(date_format_to_strftime(format.as_ref())))
}

/// PHP: `date()`, rendering in the system's local timezone.
pub fn date_local(format: impl AsRef<[u8]>, timestamp: Option<i64>) -> BString {
    let timestamp = timestamp.unwrap_or_else(time);
    let dt = chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)
        .expect("date() timestamp out of range");
    let tz = local_timezone();
    display_to_bytes(
        dt.with_timezone(&&tz)
            .format(date_format_to_strftime(format.as_ref())),
    )
}

/// PHP: `new \DateTimeImmutable()`, the current time in the system's local timezone.
pub fn date_time_immutable_now() -> chrono::DateTime<chrono::FixedOffset> {
    chrono::Utc::now()
        .with_timezone(&&local_timezone())
        .fixed_offset()
}

/// The zone `$TZ` names, or the one `/etc/localtime` describes. Falls back to UTC when no tz
/// database is readable, as PHP does when `date.timezone` is unset.
fn local_timezone() -> tzfile::Tz {
    #[cfg(unix)]
    {
        tzfile::Tz::local().unwrap_or_else(|_| tzfile::Tz::from(chrono::Utc))
    }
    #[cfg(not(unix))]
    {
        // TODO(windows): `tzfile::Tz::local()` is Unix-only.
        todo!()
    }
}
