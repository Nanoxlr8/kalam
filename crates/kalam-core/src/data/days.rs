//! Calendar days as plain integers, in the user's time zone and in the one that resets Google's quota.
//! A "day" is the number of days since 1970-01-01.

const DAY: i64 = 86_400;

/// Seconds east of UTC at a given Unix time. The app asks Windows; tests use fixed rules.
pub type UtcOffset<'a> = &'a dyn Fn(i64) -> i32;

pub fn day_of(ts: i64, offset: UtcOffset) -> i64 {
    ts.saturating_add(i64::from(offset(ts))).div_euclid(DAY)
}

/// The first second of `day`. Correct on clock-change days, including Egypt's, where midnight itself is skipped or repeated.
pub fn start_of(day: i64, offset: UtcOffset) -> i64 {
    let utc_midnight = day * DAY;
    let guess = utc_midnight - i64::from(offset(utc_midnight));
    if day_of(guess, offset) == day && day_of(guess - 1, offset) == day - 1 {
        return guess;
    }
    // No place is more than 14 hours from UTC, so the boundary is in this range.
    let (mut before, mut after) = (utc_midnight - DAY, utc_midnight + DAY);
    while after - before > 1 {
        let middle = before + (after - before) / 2;
        if day_of(middle, offset) < day {
            before = middle;
        } else {
            after = middle;
        }
    }
    after
}

/// "2026-12-23"
pub fn label(day: i64) -> String {
    let (year, month, date) = civil(day);
    format!("{year:04}-{month:02}-{date:02}")
}

/// Start and end of the quota day that contains `now`: Google resets daily limits at midnight Pacific time.
pub fn pacific_day(now: i64) -> (i64, i64) {
    let day = day_of(now, &pacific_offset);
    (start_of(day, &pacific_offset), start_of(day + 1, &pacific_offset))
}

/// US rule since 2007: summer time from the second Sunday of March to the first Sunday of November, 2 am local.
fn pacific_offset(ts: i64) -> i32 {
    let (year, ..) = civil(ts.div_euclid(DAY));
    let summer = sunday_on_or_after(year, 3, 8) * DAY + 10 * 3600;
    let winter = sunday_on_or_after(year, 11, 1) * DAY + 9 * 3600;
    if (summer..winter).contains(&ts) {
        -7 * 3600
    } else {
        -8 * 3600
    }
}

fn sunday_on_or_after(year: i64, month: i64, date: i64) -> i64 {
    let day = from_civil(year, month, date);
    // 1970-01-04 (day 3) was a Sunday.
    day + (3 - day).rem_euclid(7)
}

/// Day number to (year, month, date), Gregorian. Counts years from March so that leap days come last.
fn civil(day: i64) -> (i64, i64, i64) {
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * of_year + 2) / 153;
    let date = of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, date)
}

fn from_civil(year: i64, month: i64, date: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + date - 1;
    era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + of_year - 719_468
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn utc(year: i64, month: i64, date: i64, hour: i64) -> i64 {
        from_civil(year, month, date) * DAY + hour * 3600
    }

    /// Cairo in 2026: summer time from Friday 24 April (midnight jumps to 1:00) to the end of Thursday 29 October
    /// (midnight falls back to 23:00).
    pub fn cairo(ts: i64) -> i32 {
        let summer = utc(2026, 4, 23, 22);
        let winter = utc(2026, 10, 29, 21);
        if (summer..winter).contains(&ts) {
            3 * 3600
        } else {
            2 * 3600
        }
    }

    #[test]
    fn dates_round_trip_over_four_centuries() {
        for day in (-10_000..150_000).step_by(7) {
            let (y, m, d) = civil(day);
            assert_eq!(from_civil(y, m, d), day);
        }
        assert_eq!(label(0), "1970-01-01");
        assert_eq!(label(from_civil(2028, 2, 29)), "2028-02-29");
        assert_eq!(label(from_civil(2026, 12, 23)), "2026-12-23");
    }

    #[test]
    fn local_days_follow_the_offset() {
        let day = from_civil(2026, 12, 23);
        // 22:00 UTC on the 22nd is already the 23rd in Cairo.
        assert_eq!(start_of(day, &cairo), utc(2026, 12, 22, 22));
        assert_eq!(day_of(utc(2026, 12, 22, 22), &cairo), day);
        assert_eq!(day_of(utc(2026, 12, 22, 22) - 1, &cairo), day - 1);
        for hours in -12..=14 {
            let fixed = move |_: i64| hours * 3600;
            assert_eq!(start_of(day, &fixed), day * DAY - i64::from(hours) * 3600);
        }
    }

    #[test]
    fn every_day_starts_where_the_last_one_ended_across_clock_changes() {
        let (first, last) = (from_civil(2026, 1, 1), from_civil(2026, 12, 31));
        let mut lengths = std::collections::BTreeMap::new();
        for day in first..last {
            let (start, end) = (start_of(day, &cairo), start_of(day + 1, &cairo));
            assert_eq!((day_of(start, &cairo), day_of(end - 1, &cairo)), (day, day), "{}", label(day));
            assert_eq!(day_of(start - 1, &cairo), day - 1);
            *lengths.entry(end - start).or_insert(0) += 1;
        }
        assert_eq!(lengths, [(23 * 3600, 1), (24 * 3600, 362), (25 * 3600, 1)].into());
    }

    #[test]
    fn quota_day_is_pacific_and_right_on_both_clock_change_days() {
        // Winter: midnight Pacific is 08:00 UTC.
        assert_eq!(pacific_day(utc(2026, 12, 23, 11)), (utc(2026, 12, 23, 8), utc(2026, 12, 24, 8)));
        assert_eq!(pacific_day(utc(2026, 12, 23, 7)), (utc(2026, 12, 22, 8), utc(2026, 12, 23, 8)));
        // Summer: 07:00 UTC.
        assert_eq!(pacific_day(utc(2026, 7, 1, 12)), (utc(2026, 7, 1, 7), utc(2026, 7, 2, 7)));
        // 8 March 2026 has 23 hours, 1 November 2026 has 25.
        for hour in [8, 9, 10, 23, 30] {
            assert_eq!(pacific_day(utc(2026, 3, 8, hour)), (utc(2026, 3, 8, 8), utc(2026, 3, 9, 7)), "hour {hour}");
        }
        for hour in [7, 8, 9, 23, 31] {
            assert_eq!(pacific_day(utc(2026, 11, 1, hour)), (utc(2026, 11, 1, 7), utc(2026, 11, 2, 8)), "hour {hour}");
        }
    }
}
