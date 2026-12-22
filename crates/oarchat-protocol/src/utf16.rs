use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Utf16Offset(pub u32);

impl Utf16Offset {
    pub const ZERO: Self = Self(0);
    pub const fn as_u32(self) -> u32 {
        self.0
    }
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

pub fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

pub fn utf8_byte_to_utf16_offset(text: &str, byte_index: usize) -> Option<Utf16Offset> {
    text.get(..byte_index).map(|s| Utf16Offset(utf16_len(s)))
}

pub fn utf16_offset_to_utf8_byte(text: &str, offset: Utf16Offset) -> Option<usize> {
    let (target, mut seen) = (offset.as_usize(), 0usize);
    for (byte_idx, ch) in text.char_indices() {
        if seen == target {
            return Some(byte_idx);
        }
        seen += ch.len_utf16();
        if seen > target {
            return None;
        }
    }
    (seen == target).then_some(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_ascii_cjk_emoji_and_zwj_sequences() {
        let samples = [
            "",
            "hello @alice",
            "你好 @苏眠 明天开会",
            "🔥 @alice 🚀",
            "团队 👨‍👩‍👧‍👦 @lin-yi 确认一下",
            "@a😀@b中文@c",
        ];

        for text in samples {
            for (byte_idx, _) in text.char_indices() {
                let utf16 = utf8_byte_to_utf16_offset(text, byte_idx)
                    .expect("char boundary must convert to UTF-16");
                let back = utf16_offset_to_utf8_byte(text, utf16)
                    .expect("UTF-16 offset must roundtrip to exact byte index");
                assert_eq!(back, byte_idx, "mismatch on {text:?} at byte {byte_idx}");
            }
            let end_utf16 = utf8_byte_to_utf16_offset(text, text.len()).unwrap();
            assert_eq!(end_utf16.as_u32(), utf16_len(text));
            assert_eq!(utf16_offset_to_utf8_byte(text, end_utf16), Some(text.len()));
        }
    }

    #[test]
    fn rejects_surrogate_pair_midpoint_and_non_char_boundary() {
        let text = "🔥@alice";
        // '🔥' is 4 UTF-8 bytes and 2 UTF-16 code units.
        assert_eq!(utf8_byte_to_utf16_offset(text, 1), None);
        assert_eq!(utf8_byte_to_utf16_offset(text, 4), Some(Utf16Offset(2)));
        assert_eq!(utf16_offset_to_utf8_byte(text, Utf16Offset(1)), None);
        assert_eq!(utf16_offset_to_utf8_byte(text, Utf16Offset(2)), Some(4));
        assert_eq!(utf16_offset_to_utf8_byte(text, Utf16Offset(99)), None);
    }
}
