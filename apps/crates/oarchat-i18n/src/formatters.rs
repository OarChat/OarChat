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
            let b = bytes as f64;
            if b >= 1073741824.0 { format!("{:.2} GB", b / 1073741824.0) } else if b >= 1048576.0 { format!("{:.1} MB", b / 1048576.0) } else if b >= 1024.0 { format!("{:.0} KB", b / 1024.0) } else { format!("{bytes} B") }
        }
        $(pub fn $f(loc: Locale, dt: DateTime<Utc>) -> String { dt.with_timezone(&Local).format([$zh, $en][(loc == Locale::En) as usize]).to_string() })+
    };
}
def_fmts!(
    format_local_datetime: "%Y-%m-%d %H:%M", "%b %-d, %Y %H:%M";
    format_local_short_datetime: "%-m/%-d %H:%M", "%b %-d %H:%M";
    format_local_date: "%Y年%-m月%-d日", "%b %-d, %Y";
);
