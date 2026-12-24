pub mod api_error_text;
pub mod emoji_catalog;
pub mod formatters;
pub mod pinyin;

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
    pub const fn name_key(self) -> &'static str {
        ["chinese", "english"][(self as usize) & 1]
    }
    /// Parses a BCP 47 or POSIX locale tag into a supported OarChat locale.
    /// Returns `None` for languages other than Chinese (`zh*`) and English (`en*`).
    pub fn from_supported_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .split(['-', '_'])
            .next()
            .unwrap_or("");
        if primary.eq_ignore_ascii_case("zh") {
            Some(Self::ZhCn)
        } else if primary.eq_ignore_ascii_case("en") {
            Some(Self::En)
        } else {
            None
        }
    }
    /// Maps a single locale tag to an OarChat [`Locale`]: Chinese tags (`zh*`)
    /// resolve to [`Locale::ZhCn`], and all other tags (`en*`, `ja`, `de`, `fr`,
    /// `ko`, `C`, `POSIX`, empty, etc.) fall back to [`Locale::En`].
    pub fn from_tag(tag: &str) -> Self {
        match Self::from_supported_tag(tag) {
            Some(Self::ZhCn) => Self::ZhCn,
            _ => Self::En,
        }
    }
    /// Resolves an ordered list of preferred OS language tags (most preferred
    /// first) to the first supported OarChat locale, falling back to
    /// [`Locale::En`] when none match.
    pub fn resolve_preferred<'a>(tags: impl IntoIterator<Item = &'a str>) -> Self {
        for tag in tags {
            if let Some(loc) = Self::from_supported_tag(tag) {
                return loc;
            }
        }
        Self::En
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
        assert_eq!(zh.len(), 3086, "expected 3,086 symmetrical zh-CN keys");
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
            t_plural(Locale::En, "notebookE2eeChannelBadge", 1, &[]),
            "E2EE · 1 key"
        );
        assert_eq!(
            t_plural(Locale::En, "notebookE2eeChannelBadge", 3, &[]),
            "E2EE · 3 keys"
        );
        assert!(
            t_plural(Locale::En, "notebookFolderDeleteBody", 1, &[])
                .contains("Its 1 encrypted note stays")
        );
        assert!(
            t_plural(Locale::En, "notebookFolderDeleteBody", 4, &[])
                .contains("Its 4 encrypted notes stay")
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
        assert_eq!(
            t_plural(Locale::En, "wsMenuMembersCount", 1, &[]),
            "1 member"
        );
        assert_eq!(
            t_plural(Locale::En, "wsMenuMembersCount", 3, &[]),
            "3 members"
        );
        assert_eq!(
            t_plural(
                Locale::En,
                "trayStatusUnreadWithMentions",
                1,
                &[("unread", "2"), ("mentions", "1")]
            ),
            "2 unread · 1 @mention"
        );
        assert_eq!(
            t_plural(
                Locale::En,
                "trayTooltipUnreadWithMentions",
                1,
                &[("unread", "2"), ("mentions", "1")]
            ),
            "OarChat — 2 unread (1 @mention)"
        );
        assert_eq!(
            t_plural(
                Locale::En,
                "trayTooltipUnreadWithMentions",
                3,
                &[("unread", "5"), ("mentions", "3")]
            ),
            "OarChat — 5 unread (3 @mentions)"
        );
    }

    #[test]
    fn resolves_chinese_tags_to_zh_and_all_other_languages_to_en() {
        for zh_tag in [
            "zh",
            "zh-CN",
            "zh-Hans",
            "zh-Hans-CN",
            "zh_TW.UTF-8",
            "ZH-HK",
        ] {
            assert_eq!(Locale::from_tag(zh_tag), Locale::ZhCn, "tag={zh_tag}");
            assert_eq!(Locale::from_supported_tag(zh_tag), Some(Locale::ZhCn));
        }
        for en_tag in ["en", "en-US", "en_GB.UTF-8", "EN"] {
            assert_eq!(Locale::from_tag(en_tag), Locale::En, "tag={en_tag}");
            assert_eq!(Locale::from_supported_tag(en_tag), Some(Locale::En));
        }
        for other in [
            "ja-JP", "de-DE", "fr-FR", "ko-KR", "es-ES", "C", "C.UTF-8", "POSIX", "",
        ] {
            assert_eq!(Locale::from_tag(other), Locale::En, "tag={other}");
            assert_eq!(Locale::from_supported_tag(other), None, "tag={other}");
        }
        assert_eq!(
            Locale::resolve_preferred(["ja-JP", "zh-Hans-CN", "en-US"]),
            Locale::ZhCn
        );
        assert_eq!(
            Locale::resolve_preferred(["ja-JP", "en-US", "zh-Hans-CN"]),
            Locale::En
        );
        assert_eq!(Locale::resolve_preferred(["de-DE", "fr-FR"]), Locale::En);
        assert_eq!(Locale::resolve_preferred(["zh-Hant-TW"]), Locale::ZhCn);
        assert_eq!(
            Locale::resolve_preferred(std::iter::empty::<&str>()),
            Locale::En
        );
    }

    #[test]
    fn auth_api_error_codes_localize_cleanly_in_zh_and_en() {
        for code in [
            "email_taken",
            "email_not_registered",
            "mail_delivery_failed",
            "email_delivery_failed",
            "oauth_email_not_verified",
            "sso_enforced",
            "email_domain_blocked",
            "email_domain_not_allowed",
            "registration_disabled",
            "password_too_weak",
            "magic_link_guest_not_found",
            "mail_queue_full",
        ] {
            let zh = api_error_text::api_error_text(Locale::ZhCn, code, Some("原始中文提示"));
            let en = api_error_text::api_error_text(Locale::En, code, Some("原始中文提示"));
            assert!(!zh.is_empty(), "empty zh error text for {code}");
            assert_ne!(
                en, "Request failed. Please try again.",
                "en error text for {code} must not fall back to generic error"
            );
        }
        assert!(
            api_error_text::api_error_text(Locale::ZhCn, "email_taken", None).contains("已注册")
        );
        assert!(
            api_error_text::api_error_text(Locale::En, "email_taken", None)
                .to_ascii_lowercase()
                .contains("already registered")
        );
        assert!(
            api_error_text::api_error_text(Locale::ZhCn, "email_not_registered", None)
                .contains("尚未注册")
        );
        assert!(
            api_error_text::api_error_text(Locale::En, "email_not_registered", None)
                .to_ascii_lowercase()
                .contains("not registered")
        );
    }

    #[test]
    fn file_upload_api_error_codes_localize_cleanly_in_zh_and_en() {
        for code in [
            "file_name_length",
            "file_extension_blocked",
            "file_type_unsupported",
            "invalid_file_purpose",
            "storage_quota_exceeded",
            "too_many_pending_uploads",
            "upload_spool_full",
            "service_unavailable",
            "upload_timeout",
            "upload_expired",
            "upload_in_progress",
            "upload_lease_lost",
            "upload_interrupted",
            "upload_incomplete",
            "file_size_mismatch",
            "checksum_invalid",
            "invalid_upload_metadata",
            "avatar_type_unsupported",
            "avatar_too_large",
            "avatar_not_uploaded",
            "upload_hash_failed",
            "file_already_uploaded",
            "untrusted_origin",
            "untrusted_redirect",
            "download_empty",
            "download_failed",
        ] {
            let zh = api_error_text::api_error_text(Locale::ZhCn, code, Some("原始中文提示"));
            let en = api_error_text::api_error_text(Locale::En, code, Some("原始中文提示"));
            assert!(!zh.is_empty(), "empty zh error text for {code}");
            assert_ne!(
                zh, "原始中文提示",
                "zh error text for {code} should use localized table entry"
            );
            assert_ne!(
                en, "Request failed. Please try again.",
                "en error text for {code} must not fall back to generic error"
            );
            assert!(
                !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
                "en error text for {code} must not contain CJK: {en}"
            );
        }
    }
}
