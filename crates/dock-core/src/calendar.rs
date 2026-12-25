#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarMonth {
    pub year: u16,
    pub month: u8,
    pub today: u8,
    /// `0 = Monday .. 6 = Sunday`.
    pub first_weekday_mon0: u8,
    pub days_in_month: u8,
    pub cells: [Option<u8>; 42],
}

impl CalendarMonth {
    pub fn from_date(year: u16, month: u8, day: u8) -> Self {
        let clamped_month = month.clamp(1, 12);
        let days = days_in_month(year, clamped_month);
        let first_mon0 = weekday_mon0(year, clamped_month, 1);
        let mut cells = [None; 42];
        for d in 1..=days {
            let idx = first_mon0 as usize + (d - 1) as usize;
            if idx < 42 {
                cells[idx] = Some(d);
            }
        }
        Self {
            year,
            month: clamped_month,
            today: day.clamp(1, days),
            first_weekday_mon0: first_mon0,
            days_in_month: days,
            cells,
        }
    }
}

pub const fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

pub const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm returning `0 = Monday .. 6 = Sunday`.
pub fn weekday_mon0(year: u16, month: u8, day: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year as i32;
    let m = month.clamp(1, 12) as i32;
    let d = day.clamp(1, 31) as i32;
    if m < 3 {
        y -= 1;
    }
    let sun0 = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
    ((sun0 + 6) % 7) as u8
}

pub fn weekday_zh_full(year: u16, month: u8, day: u8) -> &'static str {
    match weekday_mon0(year, month, day) {
        0 => "星期一",
        1 => "星期二",
        2 => "星期三",
        3 => "星期四",
        4 => "星期五",
        5 => "星期六",
        _ => "星期日",
    }
}

pub fn weekday_zh_short(year: u16, month: u8, day: u8) -> &'static str {
    match weekday_mon0(year, month, day) {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_and_non_leap_february() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
    }

    #[test]
    fn known_weekday_dec_25_2026_is_friday() {
        assert_eq!(weekday_mon0(2026, 12, 25), 4);
        assert_eq!(weekday_zh_full(2026, 12, 25), "星期五");
        assert_eq!(weekday_zh_short(2026, 12, 25), "周五");
    }

    #[test]
    fn calendar_grid_places_days_accurately() {
        // 2026-12-01 is Tuesday (mon0 = 1)
        let cal = CalendarMonth::from_date(2026, 12, 25);
        assert_eq!(cal.first_weekday_mon0, 1);
        assert_eq!(cal.days_in_month, 31);
        assert_eq!(cal.cells[0], None);
        assert_eq!(cal.cells[1], Some(1));
        assert_eq!(cal.cells[31], Some(31));
        assert_eq!(cal.cells[32], None);
        assert_eq!(cal.today, 25);
    }
}
