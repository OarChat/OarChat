use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

pub const K_MAX_JUMBO_EMOJI_COUNT: usize = 6;
const K_MAX_U16: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumboEmojiMetrics {
    pub count: usize,
    pub trimmed_text: String,
}

impl JumboEmojiMetrics {
    pub fn font_size_multiplier(&self) -> f32 {
        match self.count {
            1 => 40.0 / 14.0,
            2 | 3 => 32.0 / 14.0,
            _ => 26.0 / 14.0,
        }
    }
    pub fn resolve_font_size(&self, base_font_size: f32, scale: f32) -> f32 {
        base_font_size
            .max(((base_font_size * self.font_size_multiplier() * scale) * 2.0).round() / 2.0)
    }
}

fn keycap(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '#' | '*')
}

macro_rules! ranges { ($($a:literal : $b:literal),* $(,)?) => { &[$(($a, $b)),*] }; }
const RANGES: &[(u32, u32)] = ranges!(
    0x00A9:0x00A9, 0x00AE:0x00AE, 0x203C:0x203C, 0x2049:0x2049, 0x2122:0x2122, 0x2139:0x2139,
    0x2194:0x2199, 0x21A9:0x21AA, 0x231A:0x231B, 0x2328:0x2328, 0x23CF:0x23CF, 0x23E9:0x23F3,
    0x23F8:0x23FA, 0x24C2:0x24C2, 0x25AA:0x25AB, 0x25B6:0x25B6, 0x25C0:0x25C0, 0x25FB:0x25FE,
    0x2600:0x27BF, 0x2934:0x2935, 0x2B05:0x2B07, 0x2B1B:0x2B1C, 0x2B50:0x2B50, 0x2B55:0x2B55,
    0x3030:0x3030, 0x303D:0x303D, 0x3297:0x3297, 0x3299:0x3299, 0x1F000:0x1FAFF,
);

fn is_emoji_cluster(g: &str) -> bool {
    let Some(c) = g.chars().next() else {
        return false;
    };
    if keycap(c) {
        return g.contains('\u{20E3}');
    }
    let cp = c as u32;
    RANGES.iter().any(|&(a, b)| (a..=b).contains(&cp))
}

pub fn analyze_jumbo_emoji(text: &str, max_count: usize) -> Option<JumboEmojiMetrics> {
    let t = text.trim();
    if t.is_empty() || max_count == 0 || t.len() > K_MAX_U16 * 4 {
        return None;
    }
    let first = t.chars().next()?;
    let cp = first as u32;
    if (cp < 0x00A9 && !keycap(first)) || (0x3400..=0xD7FF).contains(&cp) {
        return None;
    }
    if t.len() > K_MAX_U16 && t.encode_utf16().count() > K_MAX_U16 {
        return None;
    }
    let mut count = 0usize;
    for g in t
        .graphemes(true)
        .filter(|g| !g.chars().all(char::is_whitespace))
    {
        count += 1;
        if count > max_count || !is_emoji_cluster(g) {
            return None;
        }
    }
    (count > 0).then(|| JumboEmojiMetrics {
        count,
        trimmed_text: t.to_string(),
    })
}
