pub mod api_error_text;
pub mod emoji_catalog;
pub mod formatters;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

const ZH_JSON: &str = include_str!("../locales/zh-CN.json");
const EN_JSON: &str = include_str!("../locales/en.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Locale {
    #[default]
    ZhCn,
    En,
}

impl Locale {
    pub const fn code(self) -> &'static str {
        ["zh-CN", "en"][(self as usize) & 1]
    }
    pub fn from_tag(tag: &str) -> Self {
        [Self::ZhCn, Self::En][tag.trim().to_ascii_lowercase().starts_with("en") as usize]
    }
}

fn catalog(locale: Locale) -> &'static HashMap<String, String> {
    static ZH: OnceLock<HashMap<String, String>> = OnceLock::new();
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    match locale {
        Locale::ZhCn => ZH.get_or_init(|| serde_json::from_str(ZH_JSON).expect("valid zh-CN.json")),
        Locale::En => EN.get_or_init(|| serde_json::from_str(EN_JSON).expect("valid en.json")),
    }
}

fn lookup(loc: Locale, key: &str) -> Option<&'static str> {
    catalog(loc)
        .get(key)
        .or_else(|| catalog(Locale::En).get(key))
        .map(String::as_str)
}
pub fn t(locale: Locale, key: &str) -> &str {
    lookup(locale, key).unwrap_or(key)
}
pub fn t_static(locale: Locale, key: &'static str) -> &'static str {
    lookup(locale, key).unwrap_or(key)
}

fn sub_args(tpl: &str, args: &[(&str, &str)], cs: Option<&str>, out: &mut String) {
    let (b, mut cur, mut i) = (tpl.as_bytes(), 0usize, 0usize);
    while i < b.len() {
        if b[i] == b'{' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'}' && b[j] != b'{' {
                j += 1;
            }
            if j < b.len() && b[j] == b'}' {
                let ph = &tpl[i + 1..j];
                let rep = if ph == "count" && cs.is_some() {
                    cs
                } else {
                    args.iter().find(|(n, _)| *n == ph).map(|(_, v)| *v)
                };
                if let Some(val) = rep {
                    out.push_str(&tpl[cur..i]);
                    out.push_str(val);
                    (i, cur) = (j + 1, j + 1);
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&tpl[cur..]);
}

pub fn t_args(locale: Locale, key: &str, args: &[(&str, &str)]) -> String {
    let tpl = t(locale, key);
    if args.is_empty() || !tpl.contains('{') {
        return tpl.to_string();
    }
    let mut out = String::with_capacity(tpl.len() + 32);
    sub_args(tpl, args, None, &mut out);
    out
}

pub fn t_plural(locale: Locale, key: &str, count: i64, extra: &[(&str, &str)]) -> String {
    let (raw, cs) = (t(locale, key), count.to_string());
    let mut out = String::with_capacity(raw.len() + 32);
    if let Some((s, body, e)) = find_plural(raw)
        && let Some(br) = pick_plural(body, count, &cs)
    {
        for p in [&raw[..s], br, &raw[e..]] {
            sub_args(p, extra, Some(&cs), &mut out);
        }
    } else {
        sub_args(raw, extra, Some(&cs), &mut out);
    }
    out
}

fn find_plural(raw: &str) -> Option<(usize, &str, usize)> {
    let mp = raw.find(", plural,")?;
    let (start, mut depth) = (raw[..mp].rfind('{')?, 0i32);
    for (off, &b) in raw.as_bytes()[start..].iter().enumerate() {
        depth += i32::from(b == b'{') - i32::from(b == b'}');
        if b == b'}' && depth == 0 {
            let (bs, end) = (mp + 9, start + off);
            return (bs <= end).then(|| (start, raw[bs..end].trim(), end + 1));
        }
    }
    None
}

fn pick_plural<'a>(body: &'a str, count: i64, cs: &str) -> Option<&'a str> {
    let (b, mut i, mut one, mut other) = (body.as_bytes(), 0usize, None, None);
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let ks = i;
        while i < b.len() && b[i] != b'{' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = body[ks..i].trim();
        while i < b.len() && b[i] != b'{' {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        i += 1;
        let (vs, mut d) = (i, 1i32);
        while i < b.len() && d > 0 {
            d += i32::from(b[i] == b'{') - i32::from(b[i] == b'}');
            i += usize::from(d > 0);
        }
        let val = &body[vs..i];
        i += usize::from(i < b.len() && b[i] == b'}');
        if key.strip_prefix('=') == Some(cs) {
            return Some(val);
        }
        if count == 1 && key == "one" && one.is_none() {
            one = Some(val);
        } else if key == "other" && other.is_none() {
            other = Some(val);
        }
    }
    one.or(other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_unique_map(raw: &str, name: &str) -> HashMap<String, String> {
        struct UniqueMapVisitor<'a>(&'a str);
        impl<'de> serde::de::Visitor<'de> for UniqueMapVisitor<'_> {
            type Value = HashMap<String, String>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "JSON object with unique string keys in {}", self.0)
            }
            fn visit_map<M>(self, mut access: M) -> Result<Self::Value, M::Error>
            where
                M: serde::de::MapAccess<'de>,
            {
                let mut map = HashMap::with_capacity(access.size_hint().unwrap_or(0));
                while let Some((k, v)) = access.next_entry::<String, String>()? {
                    if map.insert(k.clone(), v).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate JSON key `{k}` in {}",
                            self.0
                        )));
                    }
                }
                Ok(map)
            }
        }
        let mut de = serde_json::Deserializer::from_str(raw);
        serde::Deserializer::deserialize_map(&mut de, UniqueMapVisitor(name))
            .unwrap_or_else(|e| panic!("{name} failed duplicate-key validation: {e}"))
    }

    #[test]
    fn zh_and_en_catalogs_have_exact_symmetrical_key_parity() {
        let zh_unique = parse_unique_map(ZH_JSON, "zh-CN.json");
        let en_unique = parse_unique_map(EN_JSON, "en.json");
        let zh = catalog(Locale::ZhCn);
        let en = catalog(Locale::En);
        assert_eq!(zh_unique.len(), zh.len());
        assert_eq!(en_unique.len(), en.len());
        assert_eq!(zh.len(), 2592, "expected 2,592 symmetrical zh-CN keys");
        assert_eq!(
            zh.len(),
            en.len(),
            "zh and en catalogs must have exact parity"
        );
        for key in zh.keys() {
            assert!(en.contains_key(key), "missing key in en.json: {key}");
        }
        for key in en.keys() {
            assert!(zh.contains_key(key), "missing key in zh-CN.json: {key}");
        }
    }

    #[test]
    fn evaluates_icu_plural_rules_for_en_and_zh() {
        assert_eq!(t_plural(Locale::En, "replyCount", 0, &[]), "0 replies");
        assert_eq!(t_plural(Locale::En, "replyCount", 1, &[]), "1 reply");
        assert_eq!(t_plural(Locale::En, "replyCount", 5, &[]), "5 replies");
        assert_eq!(t_plural(Locale::ZhCn, "replyCount", 5, &[]), "5 条回复");

        assert_eq!(
            t_plural(Locale::En, "settingsWorkspaceOverviewMembers", 1, &[]),
            "1 member"
        );
        assert_eq!(
            t_plural(Locale::En, "settingsWorkspaceOverviewMembers", 12, &[]),
            "12 members"
        );
        assert_eq!(
            t_plural(Locale::ZhCn, "settingsWorkspaceOverviewMembers", 12, &[]),
            "12 位成员"
        );
        assert_eq!(
            t_plural(Locale::En, "composerUploadingSimple", 1, &[]),
            "Uploading 1 attachment…"
        );
        assert_eq!(
            t_plural(Locale::En, "composerUploadingSimple", 3, &[]),
            "Uploading 3 attachments…"
        );
        assert_eq!(
            t_plural(
                Locale::En,
                "composerUploadingSummary",
                2,
                &[("percent", "65")]
            ),
            "Uploading 2 attachments · 65%"
        );
        // `t_args` must also substitute `{count}` when provided via `args`
        assert_eq!(
            t_args(Locale::ZhCn, "nshRepliesArrow", &[("count", "3")]),
            "3 条回复 →"
        );
        assert_eq!(
            t_args(
                Locale::ZhCn,
                "nshThreadHeaderMeta",
                &[("channel", "design"), ("count", "4")]
            ),
            "#design · 4 条回复"
        );
    }
}
