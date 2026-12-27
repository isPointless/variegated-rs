//! Small sums with dates: the time set by hand, and when the machine next switches on.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use variegated_controller_types::{ManualTime, NextStart};

/// Where to look for a weekday when the machine has no idea of the date. Only the weekday has to
/// be right: that is all a schedule looks at.
fn some_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, 1).unwrap_or_default()
}

/// The date and time meant by a weekday, hour and minute: the nearest such day to the date the
/// machine has, so that correcting the clock by an hour doesn't move it a week.
pub fn from_manual(known: Option<NaiveDate>, time: ManualTime) -> Option<NaiveDateTime> {
    let base = known.unwrap_or_else(some_date);
    let ahead = (time.weekday.num_days_from_monday() + 7 - base.weekday().num_days_from_monday()) % 7;
    let days = if ahead > 3 { ahead as i64 - 7 } else { ahead as i64 };
    let clock = NaiveTime::from_hms_opt(time.hour as u32, time.minute as u32, 0)?;
    Some(base.checked_add_signed(Duration::days(days))?.and_time(clock))
}

/// A planned start the way the display says it.
pub fn next_start(now: NaiveDateTime, at: NaiveDateTime) -> NextStart {
    NextStart {
        weekday: at.weekday(),
        hour: at.hour() as u8,
        minute: at.minute() as u8,
        beyond_a_day: at - now > Duration::hours(24),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Weekday;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    #[test]
    fn a_day_set_by_hand_is_the_nearest_one() {
        // 27 December 2026 is a Sunday.
        let set = |weekday| {
            from_manual(Some(date(27)), ManualTime { weekday, hour: 15, minute: 7 }).unwrap()
        };
        assert_eq!(set(Weekday::Sun), date(27).and_hms_opt(15, 7, 0).unwrap());
        assert_eq!(set(Weekday::Mon).date(), date(28));
        assert_eq!(set(Weekday::Sat).date(), date(26));
        assert_eq!(set(Weekday::Wed).date(), date(30));
        assert_eq!(set(Weekday::Thu).date(), date(24));
    }

    #[test]
    fn without_a_date_the_weekday_is_still_right() {
        for weekday in [Weekday::Mon, Weekday::Fri, Weekday::Sun] {
            let set = from_manual(None, ManualTime { weekday, hour: 0, minute: 0 }).unwrap();
            assert_eq!(set.weekday(), weekday);
        }
        assert_eq!(from_manual(None, ManualTime { weekday: Weekday::Mon, hour: 24, minute: 0 }), None);
    }

    #[test]
    fn a_start_within_a_day_needs_no_weekday() {
        let now = date(27).and_hms_opt(15, 7, 0).unwrap();
        assert!(!next_start(now, date(28).and_hms_opt(6, 30, 0).unwrap()).beyond_a_day);
        let later = next_start(now, date(29).and_hms_opt(6, 30, 0).unwrap());
        assert!(later.beyond_a_day);
        assert_eq!((later.weekday, later.hour, later.minute), (Weekday::Tue, 6, 30));
    }
}
