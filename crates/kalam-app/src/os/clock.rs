//! Wall clock and the user's time zone.
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};

const TICKS_PER_SEC: i64 = 10_000_000;
/// Seconds between 1601, where Windows starts counting, and 1970.
const WINDOWS_TO_UNIX: i64 = 11_644_473_600;

/// Unix seconds.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |time| time.as_secs_f64())
}

/// Seconds east of Greenwich at that moment, daylight saving time included. Shape of `kalam_core::data::days::UtcOffset`.
pub fn utc_offset(ts: i64) -> i32 {
    local_seconds(ts).map_or(0, |local| (local - ts) as i32)
}

fn local_seconds(ts: i64) -> Option<i64> {
    let ticks = ts.checked_add(WINDOWS_TO_UNIX)?.checked_mul(TICKS_PER_SEC)?;
    let ticks = u64::try_from(ticks).ok()?;
    let utc = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc_parts, mut local_parts, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default(), FILETIME::default());
    // SAFETY: plain structures on the stack.
    unsafe {
        FileTimeToSystemTime(&utc, &mut utc_parts).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc_parts, &mut local_parts).ok()?;
        SystemTimeToFileTime(&local_parts, &mut local).ok()?;
    }
    let ticks = (i64::from(local.dwHighDateTime) << 32) | i64::from(local.dwLowDateTime);
    Some(ticks / TICKS_PER_SEC - WINDOWS_TO_UNIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_is_a_real_one() {
        for ts in [0, 1_766_448_000, 1_782_000_000] {
            let offset = utc_offset(ts);
            assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
            assert_eq!(offset % 900, 0);
        }
        assert_eq!(utc_offset(i64::MAX), 0);
    }
}
