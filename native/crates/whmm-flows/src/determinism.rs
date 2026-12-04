//! Randomness and time as the request injects them (the harness's `FlowDeterminism`): every `Math.random()` of a run
//! draws from one mulberry32 stream, and `Date.now()` / `new Date()` are one pinned instant. Without a request value
//! (a real manual run) the stream is seeded from the clock and the instant is the real one.
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

/// The request's `deterministic` block.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeterminismSpec {
    /// `Date.now()` and `new Date()` during the run, UTC (`2026-12-04T10:05:33.000Z`).
    pub now_iso: String,
    /// mulberry32 seed.
    pub random_seed: f64,
    /// The process timezone (`new Date()` formatting with date-fns is local time).
    pub time_zone: String,
}

/// `Math.random()` pinned to mulberry32 (`seededRandom` in `test/helpers/codecGoldens.ts`).
#[derive(Clone, Debug)]
pub struct Rng {
    state: i32,
}

/// ECMAScript `ToInt32`.
pub fn to_int32(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    (value.trunc().rem_euclid(4_294_967_296.0) as u64) as u32 as i32
}

impl Rng {
    pub fn new(seed: f64) -> Self {
        Self { state: to_int32(seed) }
    }

    /// The next `Math.random()` value in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let seed = self.state;
        let mut t = (seed ^ ((seed as u32) >> 15) as i32).wrapping_mul(1 | seed);
        t = t.wrapping_add((t ^ ((t as u32) >> 7) as i32).wrapping_mul(61 | t)) ^ t;
        f64::from((t ^ ((t as u32) >> 14) as i32) as u32) / 4_294_967_296.0
    }
}

/// The pinned (or real) wall clock of a run: milliseconds since the epoch, UTC, plus the timezone name.
#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    pub now_ms: i64,
    pub time_zone: String,
    /// `-new Date(now).getTimezoneOffset()`: local time minus UTC, in minutes, at the run's "now". A run only ever
    /// formats its own "now", so one fixed offset is exact (there is no time zone database).
    pub utc_offset_minutes: i32,
}

impl Clock {
    pub fn system() -> Self {
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        Self { now_ms, time_zone: "UTC".into(), utc_offset_minutes: 0 }
    }

    /// `new Date()` in local time: `(year, month, day, hour, minute, second, millisecond)`.
    pub fn local_fields(&self) -> (i64, i64, i64, i64, i64, i64, i64) {
        civil_from_ms(self.now_ms + i64::from(self.utc_offset_minutes) * 60_000)
    }

    /// `new Date().toISOString()`.
    pub fn iso_string(&self) -> String {
        let (year, month, day, hour, minute, second, millis) = civil_from_ms(self.now_ms);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
    }
}

/// `Date.parse` of the ISO form `YYYY-MM-DDTHH:MM:SS[.mmm]Z` (what the harness injects).
pub fn parse_iso_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = text.get(range)?;
        if slice.is_empty() || !slice.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        slice.parse().ok()
    };
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let mut millis = 0;
    let mut end = 19;
    if bytes[19] == b'.' {
        let digits = text[20..].bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let fraction = format!("{:0<3}", &text[20..20 + digits.min(3)]);
        millis = fraction.parse::<i64>().ok()?;
        end = 20 + digits;
    }
    if &text[end..] != "Z" || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_ms(ms: i64) -> (i64, i64, i64, i64, i64, i64, i64) {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000)
}

/// Both sources of one run, built from the request.
#[derive(Clone, Debug)]
pub struct Determinism {
    pub clock: Clock,
    pub rng: Rng,
}

impl Determinism {
    pub fn from_spec(spec: Option<&DeterminismSpec>, utc_offset_minutes: i32) -> Result<Self, String> {
        match spec {
            Some(spec) => {
                let now_ms = parse_iso_ms(&spec.now_iso).ok_or_else(|| format!("deterministic.nowIso is not an ISO date: {}", spec.now_iso))?;
                Ok(Self { clock: Clock { now_ms, time_zone: spec.time_zone.clone(), utc_offset_minutes }, rng: Rng::new(spec.random_seed) })
            }
            None => {
                let clock = Clock { utc_offset_minutes, ..Clock::system() };
                let seed = (clock.now_ms as f64) + f64::from(std::process::id());
                Ok(Self { rng: Rng::new(seed), clock })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mulberry32_matches_the_typescript_stream() {
        // `seededRandom(0x5eed)` evaluated in Node: first five values.
        let mut rng = Rng::new(f64::from(0x5eed));
        let expected = EXPECTED_SEED_5EED;
        for value in expected {
            assert_eq!(rng.next_f64(), value);
        }
    }

    #[test]
    fn to_int32_wraps_like_javascript() {
        assert_eq!(to_int32(4_294_967_296.0), 0);
        assert_eq!(to_int32(2_147_483_648.0), i32::MIN);
        assert_eq!(to_int32(-1.0), -1);
        assert_eq!(to_int32(f64::NAN), 0);
        assert_eq!(to_int32(3.7), 3);
        assert_eq!(to_int32(-3.7), -3);
    }

    #[test]
    fn iso_round_trip() {
        let ms = parse_iso_ms("2026-12-04T10:05:33.000Z").unwrap();
        assert_eq!(ms, 1_796_378_733_000);
        assert_eq!(Clock { now_ms: ms, time_zone: "UTC".into(), utc_offset_minutes: 0 }.iso_string(), "2026-12-04T10:05:33.000Z");
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_ms("2024-02-29T23:59:59.123Z"), Some(1_709_251_199_123));
        assert_eq!(Clock { now_ms: 1_709_251_199_123, time_zone: "UTC".into(), utc_offset_minutes: 0 }.iso_string(), "2024-02-29T23:59:59.123Z");
        assert_eq!(parse_iso_ms("nope"), None);
    }

    #[test]
    fn local_fields_apply_the_fixed_offset() {
        let ms = parse_iso_ms("2026-12-04T23:30:00.000Z").unwrap();
        let clock = Clock { now_ms: ms, time_zone: "Europe/Berlin".into(), utc_offset_minutes: 60 };
        assert_eq!(clock.local_fields(), (2026, 12, 5, 0, 30, 0, 0));
        let west = Clock { utc_offset_minutes: -330, ..clock };
        assert_eq!(west.local_fields(), (2026, 12, 4, 18, 0, 0, 0));
    }

    #[test]
    fn without_a_spec_the_clock_is_real() {
        let determinism = Determinism::from_spec(None, 0).unwrap();
        assert!(determinism.clock.now_ms > 1_700_000_000_000);
    }

    const EXPECTED_SEED_5EED: [f64; 5] =
        [0.7100320369936526, 0.286336648510769, 0.9519026265479624, 0.10175976227037609, 0.3784139291383326];
}
