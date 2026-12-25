use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParsedOarChatLink {
    Invite {
        code: String,
        server_origin: Option<String>,
    },
    VerifyEmail {
        token: String,
        server_origin: Option<String>,
    },
    ResetPassword {
        token: String,
        server_origin: Option<String>,
    },
    OAuthCallback {
        code: String,
        state: String,
        server_origin: Option<String>,
    },
    OAuthError {
        error: String,
        state: Option<String>,
        server_origin: Option<String>,
    },
    MagicLink {
        token: String,
        server_origin: Option<String>,
    },
    SsoCallback {
        code: String,
        state: String,
        server_origin: Option<String>,
    },
    SsoError {
        error: String,
        state: Option<String>,
        server_origin: Option<String>,
    },
    Register {
        plan: Option<String>,
        server_origin: Option<String>,
    },
    OpenBilling {
        plan: Option<String>,
        checkout: Option<String>,
        server_origin: Option<String>,
    },
}

macro_rules! lp_fns {
    ($($vis:vis fn $n:ident $(<$lt:lifetime>)? ($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($vis fn $n $(<$lt>)? ($($a)*) -> $r { $b })* };
}

#[inline]
fn is_unsafe_unicode_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{FFFD}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E01EF}'
        )
}

lp_fns! {
    fn ci_pfx<'a>(s: &'a str, p: &str) -> Option<&'a str> => s.get(..p.len())?.eq_ignore_ascii_case(p).then(|| &s[p.len()..]);
    fn split_http(s: &str) -> Option<(&'static str, &str)> => ci_pfx(s, "https://").map(|r| ("https://", r)).or_else(|| ci_pfx(s, "http://").map(|r| ("http://", r)));
    fn valid_port(p: &str) -> bool => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0);
    fn valid_inv(c: &str) -> bool => (1..=128).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    fn safe_par(v: &str) -> bool => !v.is_empty() && v.len() <= 2048 && !v.contains("..") && !v.chars().any(|c| is_unsafe_unicode_char(c) || c.is_whitespace() || "/\\?#".contains(c));
    fn param(raw: Option<&str>, key: &str) -> Option<String> => raw?.split('&').find_map(|p| {
        let (k, v) = p.split_once('=')?;
        (k == key && !v.trim().is_empty()).then(|| pct(v.trim(), true))
    });
    pub fn parse_oarchat_link(raw: &str) -> Option<ParsedOarChatLink> => {
        let t = raw.trim();
        if t.chars().any(is_unsafe_unicode_char) {
            return None;
        }
        if let Some(r) = ci_pfx(t, "oarchat://") { return parse_route(r, None, true); }
        if let Some(r) = t.strip_prefix("/#/").or_else(|| t.strip_prefix("#/")) {
            return parse_route(r, None, false);
        }
        if let Some((sc, after)) = split_http(t) {
            let ae = after.find(['/', '?', '#']).unwrap_or(after.len());
            let (auth, rest) = (&after[..ae], after[ae..].strip_prefix('/').unwrap_or(&after[ae..]));
            return (valid_auth(auth) && !rest.is_empty()).then(|| parse_route(rest, Some(format!("{sc}{auth}")), true)).flatten();
        }
        ((8..=64).contains(&t.len()) && valid_inv(t)).then(|| ParsedOarChatLink::Invite { code: t.into(), server_origin: None })
    };
}

fn valid_auth(a: &str) -> bool {
    if a.is_empty()
        || a.chars()
            .any(|c| is_unsafe_unicode_char(c) || c.is_whitespace() || "@\\/?#".contains(c))
    {
        return false;
    }
    if let Some(r) = a.strip_prefix('[') {
        let Some((ip, rest)) = r.split_once(']') else {
            return false;
        };
        return !ip.is_empty()
            && ip
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && (rest.is_empty() || rest.strip_prefix(':').is_some_and(valid_port));
    }
    let (h, p) = a.split_once(':').map_or((a, None), |(h, p)| (h, Some(p)));
    p.is_none_or(valid_port)
        && !h.is_empty()
        && !h.starts_with('.')
        && !h.ends_with('.')
        && !h.contains("..")
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

fn parse_route(rest: &str, origin: Option<String>, unwrap: bool) -> Option<ParsedOarChatLink> {
    let (pre, hash) = rest
        .split_once('#')
        .map_or((rest, None), |(l, r)| (l, Some(r)));
    let (path, q) = pre
        .split_once('?')
        .map_or((pre, None), |(l, r)| (l, Some(r)));
    let segs: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let get = |k| param(hash, k).or_else(|| param(q, k));
    let srv = |o: Option<String>| {
        o.or_else(|| {
            let s = get("server")?;
            let (sc, a) = split_http(s.trim().trim_end_matches('/'))?;
            valid_auth(a).then(|| format!("{sc}{a}"))
        })
    };

    if segs.is_empty() {
        if let Some(code) = param(q, "invite").filter(|c| valid_inv(c)) {
            return Some(ParsedOarChatLink::Invite {
                code,
                server_origin: srv(origin),
            });
        }
        let ht = hash.filter(|_| unwrap)?.trim_start_matches('/');
        return (!ht.is_empty())
            .then(|| parse_route(ht, origin, false))
            .flatten();
    }
    let (server_origin, seg1) = (srv(origin), || segs.get(1).map(|s| pct(s, false)));
    match segs[0].to_ascii_lowercase().as_str() {
        "invite" => get("code")
            .or_else(|| param(hash, "token"))
            .or_else(seg1)
            .filter(|c| valid_inv(c))
            .map(|code| ParsedOarChatLink::Invite {
                code,
                server_origin,
            }),
        k @ ("verify" | "reset") => {
            get("token")
                .or_else(seg1)
                .filter(|t| safe_par(t))
                .map(|token| {
                    if k == "verify" {
                        ParsedOarChatLink::VerifyEmail {
                            token,
                            server_origin,
                        }
                    } else {
                        ParsedOarChatLink::ResetPassword {
                            token,
                            server_origin,
                        }
                    }
                })
        }
        "oauth" => {
            if let (Some(code), Some(state)) =
                (get("handoff").or_else(|| get("code")), get("state"))
            {
                return (safe_par(&code) && safe_par(&state)).then_some(
                    ParsedOarChatLink::OAuthCallback {
                        code,
                        state,
                        server_origin,
                    },
                );
            }
            let error = get("error")?;
            safe_par(&error).then_some(ParsedOarChatLink::OAuthError {
                error,
                state: get("state").filter(|s| safe_par(s)),
                server_origin,
            })
        }
        "magic-link" | "magic_link" => {
            get("token")
                .or_else(seg1)
                .filter(|t| safe_par(t))
                .map(|token| ParsedOarChatLink::MagicLink {
                    token,
                    server_origin,
                })
        }
        "sso" => {
            if let (Some(code), Some(state)) =
                (get("handoff").or_else(|| get("code")), get("state"))
            {
                return (safe_par(&code) && safe_par(&state)).then_some(
                    ParsedOarChatLink::SsoCallback {
                        code,
                        state,
                        server_origin,
                    },
                );
            }
            let error = get("error")?;
            safe_par(&error).then_some(ParsedOarChatLink::SsoError {
                error,
                state: get("state").filter(|s| safe_par(s)),
                server_origin,
            })
        }
        "register" | "signup" | "create-workspace" => Some(ParsedOarChatLink::Register {
            plan: get("plan").filter(|p| safe_par(p)),
            server_origin,
        }),
        "settings"
            if segs
                .get(1)
                .is_some_and(|s| s.eq_ignore_ascii_case("billing")) =>
        {
            Some(ParsedOarChatLink::OpenBilling {
                plan: get("plan").or_else(|| get("addon")).filter(|p| safe_par(p)),
                checkout: get("checkout").filter(|c| safe_par(c)),
                server_origin,
            })
        }
        "billing" => Some(ParsedOarChatLink::OpenBilling {
            plan: get("plan").or_else(|| get("addon")).filter(|p| safe_par(p)),
            checkout: get("checkout").filter(|c| safe_par(c)),
            server_origin,
        }),
        _ => None,
    }
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn pct(s: &str, plus: bool) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0usize);
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(hi), Some(lo)) = (hex_val(b[i + 1]), hex_val(b[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(if plus && b[i] == b'+' { b' ' } else { b[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_scheme_and_full_https_hash_handoff_urls() {
        assert_eq!(
            parse_oarchat_link("oarchat://invite/abc12345"),
            Some(ParsedOarChatLink::Invite {
                code: "abc12345".into(),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/verify/#token=ver_998877"),
            Some(ParsedOarChatLink::VerifyEmail {
                token: "ver_998877".into(),
                server_origin: Some("https://oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/reset/#token=rst_112233"),
            Some(ParsedOarChatLink::ResetPassword {
                token: "rst_112233".into(),
                server_origin: Some("https://oarchat.com".into()),
            })
        );
        // Backend-emitted hash-route URLs (R2-B3)
        assert_eq!(
            parse_oarchat_link("https://chat.example.com/#/reset?token=rst_hash_42"),
            Some(ParsedOarChatLink::ResetPassword {
                token: "rst_hash_42".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://chat.example.com/#/verify?token=ver_hash_77"),
            Some(ParsedOarChatLink::VerifyEmail {
                token: "ver_hash_77".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://chat.example.com/#/invite/INVITE99"),
            Some(ParsedOarChatLink::Invite {
                code: "INVITE99".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://chat.example.com/#/oauth?handoff=hf_secret_1&state=00000000-0000-0000-0000-000000000001&provider=github"
            ),
            Some(ParsedOarChatLink::OAuthCallback {
                code: "hf_secret_1".into(),
                state: "00000000-0000-0000-0000-000000000001".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/oauth/#code=oc_1&state=st_2"),
            Some(ParsedOarChatLink::OAuthCallback {
                code: "oc_1".into(),
                state: "st_2".into(),
                server_origin: Some("https://oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("oarchat://invite/ABCD1234#server=https%3A%2F%2Fchat.example.com"),
            Some(ParsedOarChatLink::Invite {
                code: "ABCD1234".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "oarchat://reset#token=rst_srv&server=https%3A%2F%2Fapi.oarchat.com"
            ),
            Some(ParsedOarChatLink::ResetPassword {
                token: "rst_srv".into(),
                server_origin: Some("https://api.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/?invite=QINVITE88"),
            Some(ParsedOarChatLink::Invite {
                code: "QINVITE88".into(),
                server_origin: Some("https://oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("INVITE_CODE_99"),
            Some(ParsedOarChatLink::Invite {
                code: "INVITE_CODE_99".into(),
                server_origin: None,
            })
        );
    }

    #[test]
    fn guards_against_deep_hash_recursion_malformed_origins_and_unsafe_params() {
        let deep_hashes = format!("https://oarchat.com/{}", "#".repeat(25_000));
        assert_eq!(parse_oarchat_link(&deep_hashes), None);

        assert_eq!(
            parse_oarchat_link("https://chat.example.com#/reset?token=rst_no_slash"),
            Some(ParsedOarChatLink::ResetPassword {
                token: "rst_no_slash".into(),
                server_origin: Some("https://chat.example.com".into()),
            })
        );

        // Reject userinfo in authority and traversal/special characters in params
        assert_eq!(
            parse_oarchat_link("https://api.oarchat.com:443@evil.example/invite/#code=ABCD1234"),
            None
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/invite/#code=../../admin"),
            None
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/reset/#token=bad/token"),
            None
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/oauth/#code=ok&state=bad%0astate"),
            None
        );
    }

    #[test]
    fn parses_magic_link_and_sso_callback_links() {
        assert_eq!(
            parse_oarchat_link("https://chat.acme.io/magic-link/#token=gml_secret123"),
            Some(ParsedOarChatLink::MagicLink {
                token: "gml_secret123".into(),
                server_origin: Some("https://chat.acme.io".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "oarchat://magic-link#token=gml_native_456&server=https%3A%2F%2Fapi.oarchat.com"
            ),
            Some(ParsedOarChatLink::MagicLink {
                token: "gml_native_456".into(),
                server_origin: Some("https://api.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://chat.acme.io/magic-link/gml_legacy_path"),
            Some(ParsedOarChatLink::MagicLink {
                token: "gml_legacy_path".into(),
                server_origin: Some("https://chat.acme.io".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "oarchat://sso#handoff=ho_sso_789&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoCallback {
                code: "ho_sso_789".into(),
                state: "01950000-0000-7000-8000-000000000001".into(),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://chat.acme.io/sso#handoff=ho_sso_789&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoCallback {
                code: "ho_sso_789".into(),
                state: "01950000-0000-7000-8000-000000000001".into(),
                server_origin: Some("https://chat.acme.io".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://chat.acme.io/#/sso?handoff=ho_sso_789&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoCallback {
                code: "ho_sso_789".into(),
                state: "01950000-0000-7000-8000-000000000001".into(),
                server_origin: Some("https://chat.acme.io".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "/#/sso?handoff=ho_sso_789&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoCallback {
                code: "ho_sso_789".into(),
                state: "01950000-0000-7000-8000-000000000001".into(),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("https://chat.acme.io/magic-link/#token=../../bad"),
            None
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/register"),
            Some(ParsedOarChatLink::Register {
                plan: None,
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/register?plan=team"),
            Some(ParsedOarChatLink::Register {
                plan: Some("team".into()),
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("oarchat://register?plan=business"),
            Some(ParsedOarChatLink::Register {
                plan: Some("business".into()),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/register?plan=../../evil"),
            Some(ParsedOarChatLink::Register {
                plan: None,
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/settings/billing"),
            Some(ParsedOarChatLink::OpenBilling {
                plan: None,
                checkout: None,
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/settings/billing?checkout=success"),
            Some(ParsedOarChatLink::OpenBilling {
                plan: None,
                checkout: Some("success".into()),
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://app.oarchat.com/#/settings/billing?addon=storage-100gb"),
            Some(ParsedOarChatLink::OpenBilling {
                plan: Some("storage-100gb".into()),
                checkout: None,
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://app.oarchat.com/#/oauth?error=oauth_exchange_failed&state=01950000-0000-7000-8000-000000000001&provider=google"
            ),
            Some(ParsedOarChatLink::OAuthError {
                error: "oauth_exchange_failed".into(),
                state: Some("01950000-0000-7000-8000-000000000001".into()),
                server_origin: Some("https://app.oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("oarchat://oauth#error=access_denied&state=state_42"),
            Some(ParsedOarChatLink::OAuthError {
                error: "access_denied".into(),
                state: Some("state_42".into()),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("/#/oauth?error=oauth_exchange_failed"),
            Some(ParsedOarChatLink::OAuthError {
                error: "oauth_exchange_failed".into(),
                state: None,
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("oarchat://oauth#error=../../bad&state=state_42"),
            None
        );
        assert_eq!(
            parse_oarchat_link(
                "oarchat://sso#error=sso_exchange_failed&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoError {
                error: "sso_exchange_failed".into(),
                state: Some("01950000-0000-7000-8000-000000000001".into()),
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://app.example/#/sso?error=sso_exchange_failed&state=01950000-0000-7000-8000-000000000001"
            ),
            Some(ParsedOarChatLink::SsoError {
                error: "sso_exchange_failed".into(),
                state: Some("01950000-0000-7000-8000-000000000001".into()),
                server_origin: Some("https://app.example".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("/#/sso?error=access_denied"),
            Some(ParsedOarChatLink::SsoError {
                error: "access_denied".into(),
                state: None,
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link("oarchat://sso#error=../../bad&state=state_42"),
            None
        );
        assert_eq!(
            parse_oarchat_link("https://app.example/#/sso?error=bad%0aerr&state=state_42"),
            None
        );
        assert_eq!(
            parse_oarchat_link("oarchat://sso#error=sso_exchange_failed&state=../../unsafe_state"),
            Some(ParsedOarChatLink::SsoError {
                error: "sso_exchange_failed".into(),
                state: None,
                server_origin: None,
            })
        );
        assert_eq!(
            parse_oarchat_link(
                "https://app.example/#/sso?error=sso_exchange_failed&state=bad%0astate"
            ),
            Some(ParsedOarChatLink::SsoError {
                error: "sso_exchange_failed".into(),
                state: None,
                server_origin: Some("https://app.example".into()),
            })
        );
    }

    #[test]
    fn rejects_unicode_controls_bidi_zero_width_fffd_and_invalid_utf8_percent_escapes() {
        for bad in [
            // C0 & C1 controls (raw and percent-encoded)
            "https://oarchat.com/reset/#token=bad\u{0085}tok",
            "https://oarchat.com/reset/#token=bad%C2%85tok",
            "https://oarchat.com/reset/#token=bad\u{009B}tok",
            "https://oarchat.com/reset/#token=bad%C2%9Btok",
            "https://oarchat.com/oauth/#code=ok&state=bad%00state",
            // Unicode Bidi control chars (raw and percent-encoded)
            "https://oarchat.com/reset/#token=bad\u{202E}tok",
            "https://oarchat.com/reset/#token=bad%E2%80%AEtok",
            "https://oarchat.com/reset/#token=bad\u{202A}tok",
            "https://oarchat.com/reset/#token=bad\u{2066}tok",
            "https://oarchat.com/reset/#token=bad%E2%81%A6tok",
            "https://oarchat.com/reset/#token=bad\u{2069}tok",
            "https://oarchat.com/reset/#token=bad\u{200E}tok",
            "https://oarchat.com/reset/#token=bad\u{200F}tok",
            "https://oarchat.com/reset/#token=bad\u{061C}tok",
            // Zero-width chars, BOM, and invisible format characters (X-335edc961c)
            "https://oarchat.com/reset/#token=bad\u{200B}tok",
            "https://oarchat.com/reset/#token=bad\u{FEFF}tok",
            "https://oarchat.com/reset/#token=bad\u{00AD}tok",
            "https://oarchat.com/reset/#token=bad%C2%ADtok",
            "https://oarchat.com/reset/#token=bad\u{180E}tok",
            "https://oarchat.com/reset/#token=bad%E1%A0%8Etok",
            "https://oarchat.com/reset/#token=bad\u{2060}tok",
            "https://oarchat.com/reset/#token=bad%E2%81%A0tok",
            "https://oarchat.com/magic-link/#token=tok\u{2062}x",
            "https://oarchat.com/oauth/#error=err%E2%81%AAx",
            "https://oarchat.com/reset/#token=bad\u{E0001}tok",
            // Replacement char U+FFFD (raw, percent-encoded, and invalid UTF-8 bytes)
            "https://oarchat.com/reset/#token=bad\u{FFFD}tok",
            "https://oarchat.com/reset/#token=bad%EF%BF%BDtok",
            "https://oarchat.com/reset/#token=bad%FFtok",
            "https://oarchat.com/reset/#token=bad%C0%AFtok",
            // Fail-closed: bad hash param must NOT fall back to query param
            "https://oarchat.com/reset?token=good_tok#token=bad%FFtok",
            // Raw Bidi/control in host/origin
            "https://oarchat\u{202E}.com/reset/#token=good_tok",
        ] {
            assert_eq!(
                parse_oarchat_link(bad),
                None,
                "must reject unsafe link: {bad:?}"
            );
        }

        // `%+a` must NOT be decoded by `u8::from_str_radix("+a", 16)` as `\n`.
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/reset/#token=tok%25ok"),
            Some(ParsedOarChatLink::ResetPassword {
                token: "tok%ok".into(),
                server_origin: Some("https://oarchat.com".into()),
            })
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/reset/#token=tok%+a"),
            None,
            "`+` in query/hash form-encoding becomes space, which safe_par rejects"
        );
        assert_eq!(
            parse_oarchat_link("https://oarchat.com/reset/tok%+a"),
            Some(ParsedOarChatLink::ResetPassword {
                token: "tok%+a".into(),
                server_origin: Some("https://oarchat.com".into()),
            }),
            "path segment `%+a` stays literal `%+a` instead of decoding to newline"
        );
    }
}
