//! South African public holidays, including the Easter-based ones.
//!
//! Pure date arithmetic with no time-zone or locale dependency, so the
//! shell's Calendar can mark every public holiday, not just fixed dates.

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard
/// Hinnant's `days_from_civil`).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    (year, month, day)
}

/// Day of the week, 0 = Sunday ... 6 = Saturday.
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    // 1970-01-01 was a Thursday (4).
    (days_from_civil(year, month, day) + 4).rem_euclid(7) as u32
}

/// Number of days in a month (1-12) of the given year.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    (days_from_civil(next_year, next_month, 1) - days_from_civil(year, month, 1)) as u32
}

/// Western (Gregorian) Easter Sunday as (month, day), using the
/// anonymous Gregorian algorithm (Meeus/Jones/Butcher).
pub fn easter_sunday(year: i32) -> (u32, u32) {
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = (h + l - 7 * m + 114) % 31 + 1;
    (month as u32, day as u32)
}

fn offset_date(year: i32, month: u32, day: u32, offset: i64) -> (i32, u32, u32) {
    civil_from_days(days_from_civil(year, month, day) + offset)
}

/// The holiday that falls on this exact date, ignoring the Sunday rule.
fn holiday_on(year: i32, month: u32, day: u32) -> Option<&'static str> {
    let fixed = match (month, day) {
        (1, 1) => Some("New Year's Day"),
        (3, 21) => Some("Human Rights Day"),
        (4, 27) => Some("Freedom Day"),
        (5, 1) => Some("Workers' Day"),
        (6, 16) => Some("Youth Day"),
        (8, 9) => Some("National Women's Day"),
        (9, 24) => Some("Heritage Day"),
        (12, 16) => Some("Day of Reconciliation"),
        (12, 25) => Some("Christmas Day"),
        (12, 26) => Some("Day of Goodwill"),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    let (easter_month, easter_day) = easter_sunday(year);
    let (_, gf_month, gf_day) = offset_date(year, easter_month, easter_day, -2);
    if (month, day) == (gf_month, gf_day) {
        return Some("Good Friday");
    }
    let (_, fd_month, fd_day) = offset_date(year, easter_month, easter_day, 1);
    if (month, day) == (fd_month, fd_day) {
        return Some("Family Day");
    }
    None
}

/// South African public holiday on this date, if any.
///
/// Covers the ten fixed-date holidays, Good Friday and Family Day (the
/// Friday before and Monday after Easter Sunday), and the Public
/// Holidays Act rule that a holiday falling on a Sunday is observed on
/// the following Monday. The Monday is only added when it is not itself
/// already a holiday; once-off holidays proclaimed by government (for
/// example election days) are not known here.
pub fn sa_public_holiday(year: i32, month: u32, day: u32) -> Option<String> {
    if let Some(name) = holiday_on(year, month, day) {
        return Some(name.to_string());
    }
    if weekday(year, month, day) == 1 {
        let (sy, sm, sd) = offset_date(year, month, day, -1);
        if let Some(name) = holiday_on(sy, sm, sd) {
            return Some(format!("{name} (observed)"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easter_matches_known_dates() {
        assert_eq!(easter_sunday(2000), (4, 23));
        assert_eq!(easter_sunday(2008), (3, 23));
        assert_eq!(easter_sunday(2019), (4, 21));
        assert_eq!(easter_sunday(2024), (3, 31));
        assert_eq!(easter_sunday(2025), (4, 20));
        assert_eq!(easter_sunday(2026), (4, 5));
        assert_eq!(easter_sunday(2027), (3, 28));
        assert_eq!(easter_sunday(2038), (4, 25));
    }

    #[test]
    fn civil_round_trip() {
        for days in (-800_000..800_000i64).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(1970, 1, 1), 4);
        assert_eq!(weekday(2026, 1, 1), 4);
        assert_eq!(weekday(2026, 8, 9), 0);
        assert_eq!(weekday(2024, 2, 29), 4);
    }

    #[test]
    fn easter_holidays_2026() {
        assert_eq!(
            sa_public_holiday(2026, 4, 3).as_deref(),
            Some("Good Friday")
        );
        assert_eq!(sa_public_holiday(2026, 4, 6).as_deref(), Some("Family Day"));
        assert_eq!(sa_public_holiday(2026, 4, 5), None);
    }

    #[test]
    fn good_friday_can_fall_in_march() {
        // Easter 2024 was 31 March: Good Friday 29 March, Family Day 1 April.
        assert_eq!(
            sa_public_holiday(2024, 3, 29).as_deref(),
            Some("Good Friday")
        );
        assert_eq!(sa_public_holiday(2024, 4, 1).as_deref(), Some("Family Day"));
    }

    #[test]
    fn sunday_holiday_is_observed_on_monday() {
        // National Women's Day 2026 is a Sunday.
        assert_eq!(
            sa_public_holiday(2026, 8, 10).as_deref(),
            Some("National Women's Day (observed)")
        );
        assert_eq!(sa_public_holiday(2026, 8, 11), None);
    }

    #[test]
    fn observed_rule_does_not_double_up() {
        // Christmas 2022 was a Sunday; Monday 26th is Day of Goodwill
        // in its own right and keeps that name.
        assert_eq!(
            sa_public_holiday(2022, 12, 26).as_deref(),
            Some("Day of Goodwill")
        );
    }

    #[test]
    fn month_lengths() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2026, 4), 30);
    }

    #[test]
    fn ordinary_day() {
        assert_eq!(sa_public_holiday(2026, 7, 15), None);
    }
}
