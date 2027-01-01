// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! One JSON line per request on stdout, and to any `[[log_sink]]` (see
//! [`crate::logship`]). Keys, query strings and bodies are never logged, so
//! secrets and personal data in URLs stay out of logs.

use serde::Serialize;
use std::io::Write;

#[derive(Debug, Serialize)]
pub struct AccessLog<'a> {
    pub ts: String,
    pub request_id: &'a str,
    pub client_ip: Option<String>,
    pub method: &'a str,
    /// Path only; the query string is dropped on purpose.
    pub path: &'a str,
    pub route: Option<&'a str>,
    pub upstream: Option<&'a str>,
    pub consumer: Option<&'a str>,
    pub status: u16,
    pub duration_ms: f64,
    /// Why the gateway answered itself, if it did.
    pub outcome: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The gRPC status of a gRPC answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpc_status: Option<u32>,
}

/// Writes one request's entry: to stdout when `stdout` is set, and to the
/// log sinks (`[[log_sink]]`) that take a request on `route`. The entry is
/// built and turned into JSON only when one of them wants it, and only
/// once for all of them.
pub fn emit<'a>(
    stdout: bool,
    sinks: &crate::logship::Sinks,
    route: Option<usize>,
    entry: impl FnOnce() -> AccessLog<'a>,
) {
    let ship = sinks.wanted(route);
    if !stdout && ship == 0 {
        return;
    }
    let Ok(mut line) = serde_json::to_vec(&entry()) else {
        return;
    };
    if stdout {
        line.push(b'\n');
        let _ = std::io::stdout().lock().write_all(&line);
        line.pop();
    }
    if ship != 0 {
        sinks.send(ship, bytes::Bytes::from(line));
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// RFC 3339 UTC timestamp with milliseconds, without a date crate.
pub fn now_rfc3339() -> String {
    format_unix_millis(now_ms() as i64)
}

pub fn format_unix_millis(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

/// An email `Date:` header value, in UTC: `Thu, 31 Dec 2026 10:42:00 +0000`.
pub fn format_rfc2822(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{}, {d} {} {y:04} {:02}:{:02}:{:02} +0000",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(m - 1) as usize],
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant's method).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_timestamps() {
        assert_eq!(format_rfc2822(0), "Thu, 1 Jan 1970 00:00:00 +0000");
        assert_eq!(
            format_rfc2822(1_798_713_720),
            "Thu, 31 Dec 2026 10:42:00 +0000"
        );
        assert_eq!(format_unix_millis(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_unix_millis(1_798_416_000_123),
            "2026-12-28T00:00:00.123Z"
        );
        assert_eq!(
            format_unix_millis(951_782_400_000),
            "2000-02-29T00:00:00.000Z"
        );
    }
}
