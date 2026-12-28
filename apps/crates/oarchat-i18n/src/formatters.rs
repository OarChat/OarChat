use crate::Locale;
use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use std::cell::RefCell;

pub fn format_chat_time(dt: DateTime<Utc>) -> String {
    let (mb, half) = (
        dt.timestamp().div_euclid(60),
        Utc::now().timestamp().div_euclid(30),
    );
    thread_local! {
        static OFF: RefCell<(i64, i32)> = const { RefCell::new((i64::MIN, 0)) };
        static CACHE: RefCell<[(i64, i32, [u8; 5]); 64]> = const { RefCell::new([(i64::MIN, 0, *b"00:00"); 64]) };
    }
    let off = OFF.with(|c| {
        let mut g = c.borrow_mut();
        if g.0 != half {
            *g = (half, Local::now().offset().local_minus_utc());
        }
        g.1
    });
    let slot = (mb.unsigned_abs() as usize) & 63;
    CACHE.with(|c| {
        let mut a = c.borrow_mut();
        if a[slot].0 != mb || a[slot].1 != off {
            let l = dt.with_timezone(&Local);
            let (h, m) = (l.hour() as u8, l.minute() as u8);
            a[slot] = (
                mb,
                off,
                [
                    b'0' + h / 10,
                    b'0' + h % 10,
                    b':',
                    b'0' + m / 10,
                    b'0' + m % 10,
                ],
            );
        }
        std::str::from_utf8(&a[slot].2)
            .unwrap_or("00:00")
            .to_string()
    })
}

pub fn format_date_divider_local(loc: Locale, dt: DateTime<Utc>, now: DateTime<Local>) -> String {
    let l = dt.with_timezone(&Local);
    match (
        loc,
        (now.date_naive() - l.date_naive()).num_days(),
        l.year() == now.year(),
    ) {
        (Locale::ZhCn, 0, _) => "今天".into(),
        (Locale::ZhCn, 1, _) => "昨天".into(),
        (Locale::ZhCn, _, true) => format!("{}月{}日", l.month(), l.day()),
        (Locale::ZhCn, _, false) => format!("{}年{}月{}日", l.year(), l.month(), l.day()),
        (Locale::En, 0, _) => "Today".into(),
        (Locale::En, 1, _) => "Yesterday".into(),
        (Locale::En, _, true) => l.format("%b %-d").to_string(),
        (Locale::En, _, false) => l.format("%b %-d, %Y").to_string(),
    }
}

macro_rules! def_fmts {
    ($($f:ident : $zh:literal, $en:literal);+ $(;)?) => {
        pub fn format_date_divider(loc: Locale, dt: DateTime<Utc>, now: DateTime<Utc>) -> String { format_date_divider_local(loc, dt, now.with_timezone(&Local)) }
        pub fn format_bytes(bytes: u64) -> String {
            const KB: f64 = 1024.0;
            const MB: f64 = 1024.0 * 1024.0;
            const GB: f64 = 1024.0 * 1024.0 * 1024.0;
            const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
            if bytes < 1024 {
                return format!("{bytes}\u{00A0}B");
            }
            let b = bytes as f64;
            let kb_rounded = (b / KB).round();
            if kb_rounded < 1024.0 {
                return format!("{kb_rounded:.0}\u{00A0}KB");
            }
            let mb_tenths = (b / MB * 10.0).round();
            if mb_tenths < 10240.0 {
                return format!("{:.1}\u{00A0}MB", mb_tenths / 10.0);
            }
            let gb_hundredths = (b / GB * 100.0).round();
            if gb_hundredths < 102400.0 {
                return format!("{:.2}\u{00A0}GB", gb_hundredths / 100.0);
            }
            format!("{:.2}\u{00A0}TB", b / TB)
        }
        $(pub fn $f(loc: Locale, dt: DateTime<Utc>) -> String { dt.with_timezone(&Local).format([$zh, $en][(loc == Locale::En) as usize]).to_string() })+
    };
}
def_fmts!(
    format_local_datetime: "%Y-%m-%d %H:%M", "%b %-d, %Y %H:%M";
    format_local_short_datetime: "%-m/%-d %H:%M", "%b %-d %H:%M";
    format_local_date: "%Y年%-m月%-d日", "%b %-d, %Y";
);

/// Context-aware timestamp formatter for global search / command palette message hits.
///
/// Designed for mixed-date history lists so every hit immediately conveys both date and time
/// in `tabular-nums`:
/// - Today: `今天 13:42` / `Today 13:42`
/// - Yesterday: `昨天 19:20` / `Yesterday 19:20`
/// - Same calendar year: `12月18日 16:04` (desktop zh-CN) / `12/18 16:04` (mobile zh-CN) / `Dec 18 16:04` (en)
/// - Prior year: `2025-12-18 16:04` (desktop zh-CN) / `2025-12-18` (mobile zh-CN) / `Dec 18, 2025 16:04` (desktop en) / `Dec 18, 2025` (mobile en)
pub fn format_search_timestamp(
    loc: Locale,
    dt: DateTime<Utc>,
    now: DateTime<Utc>,
    compact: bool,
) -> String {
    let local_dt = dt.with_timezone(&Local);
    let local_now = now.with_timezone(&Local);
    let diff = (local_now.date_naive() - local_dt.date_naive()).num_days();
    let same_year = local_dt.year() == local_now.year();
    let hhmm = format!("{:02}:{:02}", local_dt.hour(), local_dt.minute());
    match (loc, diff, same_year, compact) {
        (Locale::ZhCn, 0, _, _) => format!("今天 {hhmm}"),
        (Locale::ZhCn, 1, _, _) => format!("昨天 {hhmm}"),
        (Locale::ZhCn, _, true, false) => {
            format!("{}月{}日 {hhmm}", local_dt.month(), local_dt.day())
        }
        (Locale::ZhCn, _, true, true) => {
            format!("{}/{} {hhmm}", local_dt.month(), local_dt.day())
        }
        (Locale::ZhCn, _, false, false) => local_dt.format("%Y-%m-%d %H:%M").to_string(),
        (Locale::ZhCn, _, false, true) => local_dt.format("%Y-%m-%d").to_string(),
        (Locale::En, 0, _, _) => format!("Today {hhmm}"),
        (Locale::En, 1, _, _) => format!("Yesterday {hhmm}"),
        (Locale::En, _, true, _) => local_dt.format("%b %-d %H:%M").to_string(),
        (Locale::En, _, false, false) => local_dt.format("%b %-d, %Y %H:%M").to_string(),
        (Locale::En, _, false, true) => local_dt.format("%b %-d, %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn formats_search_timestamps_for_today_yesterday_same_year_and_prior_year() {
        let now = Utc::now();
        let today_zh = format_search_timestamp(Locale::ZhCn, now, now, false);
        let today_en = format_search_timestamp(Locale::En, now, now, false);
        assert!(today_zh.starts_with("今天 "), "got {today_zh}");
        assert!(today_en.starts_with("Today "), "got {today_en}");

        let yest = now - Duration::days(1);
        let yest_zh = format_search_timestamp(Locale::ZhCn, yest, now, false);
        let yest_en = format_search_timestamp(Locale::En, yest, now, false);
        assert!(yest_zh.starts_with("昨天 "), "got {yest_zh}");
        assert!(yest_en.starts_with("Yesterday "), "got {yest_en}");

        // Prior year (400 days ago is guaranteed prior year regardless of current calendar date)
        let old = now - Duration::days(400);
        let old_year = old.with_timezone(&Local).year().to_string();
        let old_zh_desk = format_search_timestamp(Locale::ZhCn, old, now, false);
        let old_zh_mob = format_search_timestamp(Locale::ZhCn, old, now, true);
        let old_en_desk = format_search_timestamp(Locale::En, old, now, false);
        let old_en_mob = format_search_timestamp(Locale::En, old, now, true);
        assert!(
            old_zh_desk.starts_with(&old_year) && old_zh_desk.contains(':'),
            "got {old_zh_desk}"
        );
        assert!(
            old_zh_mob.starts_with(&old_year) && !old_zh_mob.contains(':'),
            "got {old_zh_mob}"
        );
        assert!(
            old_en_desk.contains(&old_year) && old_en_desk.contains(':'),
            "got {old_en_desk}"
        );
        assert!(
            old_en_mob.contains(&old_year) && !old_en_mob.contains(':'),
            "got {old_en_mob}"
        );
        // Zero CJK in English outputs
        for s in [today_en, yest_en, old_en_desk, old_en_mob] {
            assert!(
                !s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
                "English search timestamp leaked CJK: {s}"
            );
        }
    }

    #[test]
    fn format_bytes_handles_rounding_carry_and_terabytes() {
        assert_eq!(format_bytes(0), "0\u{00A0}B");
        assert_eq!(format_bytes(1023), "1023\u{00A0}B");
        assert_eq!(format_bytes(1024), "1\u{00A0}KB");
        // 1_048_575 would previously round to "1024 KB"
        assert_eq!(format_bytes(1_048_575), "1.0\u{00A0}MB");
        assert_eq!(format_bytes(1_048_576), "1.0\u{00A0}MB");
        // 1_073_741_823 would previously round to "1024.0 MB"
        assert_eq!(format_bytes(1_073_741_823), "1.00\u{00A0}GB");
        assert_eq!(format_bytes(1_073_741_824), "1.00\u{00A0}GB");
        // Terabyte boundary & carry-over
        assert_eq!(format_bytes(1_099_511_627_775), "1.00\u{00A0}TB");
        assert_eq!(format_bytes(1_099_511_627_776), "1.00\u{00A0}TB");
        assert_eq!(format_bytes(2_748_779_069_440), "2.50\u{00A0}TB");
    }
}
