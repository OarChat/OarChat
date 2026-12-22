use crate::Locale;
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::{HashMap, hash_map::Entry};
use std::sync::OnceLock;

const EMOJI_CATALOG_JSON: &str = include_str!("../locales/emoji_catalog.json");
type RawRow = (String, String, String, String, bool);

macro_rules! def_emoji_cats {
    ($r0:ident = $i0:literal : $id0:literal / $k0:literal; $($v:ident = $idx:literal : $field:ident / $id:literal / $key:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum EmojiCategory { $r0 = $i0, $($v = $idx,)* }
        pub const ALL_EMOJI_CATEGORIES: [EmojiCategory; 9] = [EmojiCategory::$r0, $(EmojiCategory::$v,)*];
        pub const SKIN_TONES: [&str; 6] = ["", "\u{1F3FB}", "\u{1F3FC}", "\u{1F3FD}", "\u{1F3FE}", "\u{1F3FF}"];
        const CAT_IDS: [&str; 9] = [$id0, $($id,)*];
        const CAT_KEYS: [&str; 9] = [$k0, $($key,)*];
        impl EmojiCategory {
            pub const fn from_index(i: usize) -> Self { if i < 9 { ALL_EMOJI_CATEGORIES[i] } else { Self::Recent } }
            pub const fn index(self) -> usize { self as usize }
            pub const fn id(self) -> &'static str { CAT_IDS[self as usize] }
            pub const fn label_key(self, rec: bool) -> &'static str {
                if matches!(self, Self::Recent) && rec { "emojiCategoryFrequent" } else { CAT_KEYS[self as usize] }
            }
        }
        #[derive(Deserialize)]
        struct RawCatalog { $($field: Vec<RawRow>,)* }
        impl RawCatalog {
            fn into_groups(self) -> [(EmojiCategory, Vec<RawRow>); 8] { [$((EmojiCategory::$v, self.$field),)*] }
        }
    };
}

def_emoji_cats!(
    Recent = 0 : "recent" / "emojiCategorySuggested";
    Smileys = 1 : smileys / "smileys" / "emojiCategorySmileys", Animals = 2 : animals / "animals" / "emojiCategoryAnimals",
    Foods = 3 : foods / "foods" / "emojiCategoryFoods", Activities = 4 : activities / "activities" / "emojiCategoryActivities",
    Travel = 5 : travel / "travel" / "emojiCategoryTravel", Objects = 6 : objects / "objects" / "emojiCategoryObjects",
    Symbols = 7 : symbols / "symbols" / "emojiCategorySymbols", Flags = 8 : flags / "flags" / "emojiCategoryFlags",
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmojiEntry {
    pub glyph: String,
    pub category: EmojiCategory,
    pub zh_label: String,
    pub en_label: String,
    pub search_blob: String,
    pub has_skin_tone: bool,
}

macro_rules! ec_fns {
    ($(impl $ty:ident { $($vis:vis fn $mn:ident $(<$lt:lifetime>)? ($($ma:tt)*) -> $mr:ty => $mb:expr;)+ })* fns { $($fv:vis fn $fn_n:ident $(<$flt:lifetime>)? ($($fa:tt)*) -> $fr:ty => $fb:expr;)+ }) => {
        $(impl $ty { $($vis fn $mn $(<$lt>)? ($($ma)*) -> $mr { $mb })+ })*
        $($fv fn $fn_n $(<$flt>)? ($($fa)*) -> $fr { $fb })+
    };
}

ec_fns!(
    impl EmojiEntry {
        pub fn label(&self, loc: Locale) -> &str => if loc == Locale::ZhCn && !self.zh_label.is_empty() { &self.zh_label } else { &self.en_label };
        pub fn with_skin_tone(&self, tone: &str) -> String => self.with_skin_tone_cow(tone).into_owned();
        pub fn with_skin_tone_cow<'a>(&'a self, tone: &str) -> Cow<'a, str> => if !self.has_skin_tone || tone.is_empty() { Cow::Borrowed(&self.glyph) } else { Cow::Owned(apply_skin_tone_to_glyph(&self.glyph, tone)) };
    }
    impl EmojiCatalogData {
        pub fn entries_for(&self, cat: EmojiCategory) -> &[EmojiEntry] => { let (s, e) = self.ranges[cat.index()]; &self.all[s..e] };
        pub fn lookup(&self, g: &str) -> Option<&EmojiEntry> => self.all.get(*self.by_key.get(norm_key(g).as_ref())?);
        pub fn apply_tone_for_glyph(&self, g: &str, tone: &str) -> String => if tone.is_empty() { g.into() } else { self.lookup(g).map_or_else(|| g.into(), |e| e.with_skin_tone(tone)) };
        pub fn total_count(&self) -> usize => self.all.len();
        pub fn search(&self, q: &str) -> Vec<&EmojiEntry> => {
            let q = q.trim().to_lowercase();
            let toks: Vec<&str> = q.split_whitespace().collect();
            if toks.is_empty() { Vec::new() } else { self.all.iter().filter(|e| toks.iter().all(|t| e.search_blob.contains(t) || e.glyph.contains(t))).collect() }
        };
    }
    fns {
        fn is_tone(c: char) -> bool => ('\u{1F3FB}'..='\u{1F3FF}').contains(&c);
        pub fn strip_skin_tone_modifiers(g: &str) -> String => g.trim().chars().filter(|&c| !is_tone(c)).collect();
        fn norm_key(glyph: &str) -> Cow<'_, str> => {
            let (t, s) = (glyph.trim(), |c: char| is_tone(c) || c == '\u{FE0F}');
            if t.chars().any(s) { Cow::Owned(t.chars().filter(|&c| !s(c)).collect()) } else { Cow::Borrowed(t) }
        };
        pub fn apply_skin_tone_to_glyph(g: &str, tone: &str) -> String => if tone.is_empty() { g.to_string() } else { format!("{}{tone}", strip_skin_tone_modifiers(g).trim_end_matches('\u{FE0F}')) };
        fn mk_entry(g: String, c: EmojiCategory, zh: String, en: String, kw: String, st: bool) -> EmojiEntry => EmojiEntry { search_blob: format!("{zh} {en} {kw}").to_lowercase(), glyph: g, category: c, zh_label: zh, en_label: en, has_skin_tone: st };
    }
);

pub struct EmojiCatalogData {
    all: Vec<EmojiEntry>,
    ranges: [(usize, usize); 9],
    by_key: HashMap<String, usize>,
}

pub fn emoji_catalog() -> &'static EmojiCatalogData {
    static INST: OnceLock<EmojiCatalogData> = OnceLock::new();
    INST.get_or_init(|| {
        let raw: RawCatalog =
            serde_json::from_str(EMOJI_CATALOG_JSON).expect("valid emoji_catalog.json");
        let (mut all, mut ranges, mut by_key) = (
            Vec::with_capacity(384),
            [(0, 0); 9],
            HashMap::with_capacity(384),
        );
        for (cat, rows) in raw.into_groups() {
            let s = all.len();
            for (g, zh, en, kw, st) in rows {
                if let Entry::Vacant(e) = by_key.entry(norm_key(&g).into_owned()) {
                    e.insert(all.len());
                    all.push(mk_entry(g, cat, zh, en, kw, st));
                }
            }
            ranges[cat.index()] = (s, all.len());
        }
        EmojiCatalogData {
            all,
            ranges,
            by_key,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_catalog_loads_all_categories_and_supports_bilingual_search_and_skin_tones() {
        let cat = emoji_catalog();
        assert!(cat.total_count() >= 300);
        for c in &ALL_EMOJI_CATEGORIES[1..] {
            assert!(
                !cat.entries_for(*c).is_empty(),
                "category {:?} should not be empty",
                c
            );
        }

        // English & Chinese search both find rocket
        let en_hits = cat.search("rocket");
        assert!(en_hits.iter().any(|e| e.glyph == "🚀"));
        let zh_hits = cat.search("火箭");
        assert!(zh_hits.iter().any(|e| e.glyph == "🚀"));

        // Skin tone application & canonical lookup
        let thumbs = cat.lookup("👍").expect("thumbs up exists");
        assert!(thumbs.has_skin_tone);
        let toned = thumbs.with_skin_tone("\u{1F3FD}");
        assert_eq!(toned, "👍🏽");
        assert_eq!(cat.lookup(&toned).unwrap().glyph, "👍");

        // Non-skin-tone emoji stays unchanged
        let rocket = cat.lookup("🚀").expect("rocket exists");
        assert!(!rocket.has_skin_tone);
        assert_eq!(rocket.with_skin_tone("\u{1F3FD}"), "🚀");
    }
}
