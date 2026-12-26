use chrono::{DateTime, FixedOffset, Utc};

const COLOR_TIDE_SLATE: &str = "#2B5B84";
const COLOR_EMERALD: &str = "#1F7A4C";
const SANS: &str = "-apple-system,BlinkMacSystemFont,'PingFang SC','Hiragino Sans GB','Microsoft YaHei','Inter','Segoe UI',Roboto,Helvetica,Arial,sans-serif";
const MONO: &str =
    "ui-monospace,SFMono-Regular,'SF Mono',Menlo,Monaco,Consolas,'Liberation Mono',monospace";
const FT_SEC: &str = "OarChat 安全团队自动发送 · 请勿直接回复";
const FT_SYS: &str = "OarChat 系统自动发送 · 请勿直接回复";
const FT_SYS_EN: &str = "Sent automatically by OarChat · Please do not reply directly";
const OTP_SPECS: [&str; 4] = [
    "&#128274;|确认修改登录密码|目标账号|如非本人操作，请立即忽略此邮件，并在设置中检查登录设备。|安全验证|1",
    "&#9993;|验证你的注册邮箱|注册邮箱|如非本人注册，请安全忽略此邮件，无需任何操作。|账号注册|0",
    "&#128273;|重置你的登录密码|目标账号|未申请重置？可安全忽略此邮件，你的现有密码不会被修改。|密码找回|1",
    "&#9993;|验证你的邮箱地址|验证邮箱|如非本人操作，请安全忽略此邮件，无需任何操作。|账号验证|0",
];
const LINK_SPECS: [&str; 3] = [
    "&#9993;||验证你的邮箱地址|验证我的邮箱|验证邮箱|链接时效||账号验证|0",
    "&#128273;||重置你的登录密码|设置新密码|目标账号|链接时效|未申请重置？可安全忽略此邮件，你的现有密码不会被修改。|密码找回|1",
    "&#128737;|工单已核验|恢复你的账号访问|立即恢复账号|救援邮箱|有效期限|此链接仅通过官方工单人工核验后触发，请核对发件域名并切勿转发。|官方支持|1",
];

macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:ident : $t:ty),*) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p: $t),*) -> $r { $b })+
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedMail {
    pub text: String,
    pub html: String,
}

fn ft_of(sec: &str) -> &'static str {
    if sec == "1" { FT_SEC } else { FT_SYS }
}
fn opt_s(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fwd! {
    pub fn escape_html(s: &str) -> String => { let mut o = String::with_capacity(s.len() + 16); for c in s.chars() { match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '"' => o.push_str("&quot;"), '\'' => o.push_str("&#39;"), _ => o.push(c) } } o };
    fn safe_href(raw: &str) -> String => { let t = raw.trim(); if t.starts_with("https://") || t.starts_with("http://") { escape_html(t) } else { "https://oarchat.com".into() } };
    fn br_html(raw: &str) -> String => escape_html(raw.trim()).replace('\n', "<br>");
    fn head(title: &str, intro: &str, mb: u8) -> String => format!("<h1 style=\"margin:0 0 10px 0;font-family:{SANS};font-size:21px;font-weight:700;line-height:28px;color:#141413;letter-spacing:-0.02em;\">{title}</h1><p style=\"margin:0 0 {mb}px 0;font-family:{SANS};font-size:14.5px;line-height:22px;color:#4A4A46;\">{intro}</p>");
    fn callout(msg: &str) -> String => format!("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 14px 0;background-color:#F8F7F4;border-left:3px solid #C8C4BA;border-radius:0 8px 8px 0;\"><tr><td style=\"padding:10px 14px;font-family:{SANS};font-size:12.5px;line-height:19px;color:#4A4A46;\">{}</td></tr></table>", escape_html(msg));
    fn fallback(url: &str) -> String => format!("<p style=\"margin:8px 0 0 0;font-family:{SANS};font-size:12px;line-height:18px;color:#8A8882;word-break:break-all;\">如果按钮无法点击，请复制以下链接到浏览器打开：<br><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\" style=\"color:{COLOR_TIDE_SLATE};text-decoration:underline;\">{}</a></p>", safe_href(url), escape_html(url.trim()));
    fn fallback_en(url: &str) -> String => format!("<p style=\"margin:8px 0 0 0;font-family:{SANS};font-size:12px;line-height:18px;color:#8A8882;word-break:break-all;\">If the button does not work, copy and open this link in your browser:<br><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\" style=\"color:{COLOR_TIDE_SLATE};text-decoration:underline;\">{}</a></p>", safe_href(url), escape_html(url.trim()));
    pub fn render_password_change_otp(n: &str, em: &str, c: &str, ttl: i64, txt: String) -> RenderedMail => otp_mail(0, &intro_or(&txt, c, &format!("{}，你正在修改 OarChat 登录密码。请在应用内输入以下 6 位验证码完成身份核验：", escape_html(n))), c, ttl, em, &format!("你的 OarChat 修改密码验证码为 {c}，{ttl} 分钟内单次有效。"), txt);
    pub fn render_register_otp(em: &str, c: &str, ttl: i64) -> RenderedMail => otp_mail(1, "你正在使用此邮箱创建 OarChat 账户。请在应用内输入以下 6 位验证码完成验证：", c, ttl, em, &format!("你的 OarChat 注册邮箱验证码为 {c}，{ttl} 分钟内单次有效。"), format!("欢迎注册 OarChat！你的 6 位注册邮箱验证码为：{c}（{ttl} 分钟内单次有效，请勿转发给他人）。"));
    pub fn render_password_reset_otp(em: &str, c: &str, ttl: i64, txt: String) -> RenderedMail => otp_mail(2, &intro_or(&txt, c, "我们收到了你的密码重置请求。请在 OarChat 应用内输入以下 6 位邮箱验证码完成身份核验："), c, ttl, em, &format!("你的 OarChat 密码重置验证码为 {c}，{ttl} 分钟内单次有效。"), txt);
    pub fn render_verify_email_otp(n: &str, em: &str, c: &str, ttl: i64, txt: String) -> RenderedMail => otp_mail(3, &intro_or(&txt, c, &format!("你好 {}，请在 OarChat 应用内输入以下 6 位邮箱验证码，完成后即可启用修改密码与安全找回功能：", escape_html(n))), c, ttl, em, &format!("你的 OarChat 邮箱验证码为 {c}，{ttl} 分钟内单次有效。"), txt);
    pub fn render_verify_email(n: &str, em: &str, url: &str, ttl_h: i64, txt: String) -> RenderedMail => link_mail(0, &intro_or(&txt, url, &format!("你好 {}，完成邮箱验证即可启用修改密码验证与账号安全找回功能。", escape_html(n))), url, em, &format!("{ttl_h} 小时内有效"), &format!("点击链接验证你的 OarChat 邮箱（{ttl_h} 小时内有效）。"), txt);
    pub fn render_password_reset(em: &str, url: &str, ttl: i64, txt: String) -> RenderedMail => link_mail(1, &intro_or(&txt, url, "我们收到了你的密码重置请求。点击下方按钮即可设置新密码："), url, em, &format!("{ttl} 分钟 · 单次有效"), &format!("点击下方单次链接重置你的 OarChat 登录密码（{ttl} 分钟内有效）。"), txt);
    pub fn render_official_recovery(em: &str, url: &str, ttl: i64, txt: String) -> RenderedMail => link_mail(2, &intro_or(&txt, url, "OarChat 官方支持团队已核验你的身份工单，请通过下方单次链接重置密码并恢复访问："), url, em, &format!("{ttl} 分钟 · 单次使用"), &format!("OarChat 官方支持团队已核验你的工单，请在 {ttl} 分钟内恢复账号访问。"), txt);
}

fn intro_or(text: &str, needle: &str, def: &str) -> String {
    let (n, mut kept) = (needle.trim(), Vec::new());
    for l in text.lines() {
        let t = l.trim();
        if t.is_empty() || (!n.is_empty() && t == n) {
            continue;
        }
        let c = if !n.is_empty() && t.contains(n) {
            t.replace(n, "")
                .trim()
                .trim_end_matches([':', '：'])
                .trim()
                .to_string()
        } else {
            t.to_string()
        };
        if !c.is_empty() {
            kept.push(c);
        }
    }
    if kept.is_empty() {
        def.into()
    } else {
        br_html(&kept.join("\n"))
    }
}

fn monogram(name: &str) -> String {
    let t = name.trim();
    if t.is_empty() {
        return "O".into();
    }
    let w: Vec<&str> = t.split_whitespace().collect();
    if w.len() >= 2
        && let (Some(a), Some(b)) = (w[0].chars().next(), w[1].chars().next())
        && a.is_ascii_alphanumeric()
        && b.is_ascii_alphanumeric()
    {
        return format!("{}{}", a.to_ascii_uppercase(), b.to_ascii_uppercase());
    }
    let mut cs = t.chars();
    let a = cs.next().unwrap();
    if !a.is_ascii_alphanumeric() {
        return a.to_string();
    }
    let ua = a.to_ascii_uppercase();
    cs.next().filter(|c| c.is_ascii_alphanumeric()).map_or_else(
        || ua.to_string(),
        |b| format!("{ua}{}", b.to_ascii_uppercase()),
    )
}

fn shell(text: String, acc: &str, cat: &str, pre: &str, ft: &str, inner: &str) -> RenderedMail {
    shell_lang(text, acc, cat, pre, ft, inner, "zh-CN")
}

fn shell_lang(
    text: String,
    acc: &str,
    cat: &str,
    pre: &str,
    ft: &str,
    inner: &str,
    lang: &str,
) -> RenderedMail {
    let (pre, cat, ft, lang) = (
        escape_html(pre),
        escape_html(cat),
        escape_html(ft),
        escape_html(lang),
    );
    let html = format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"UTF-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1.0\"><meta name=\"color-scheme\" content=\"light\"><meta name=\"supported-color-schemes\" content=\"light\"><title>OarChat</title></head><body style=\"margin:0;padding:0;background-color:#EBE8E1;font-family:{SANS};-webkit-font-smoothing:antialiased;\"><div style=\"display:none;max-height:0;overflow:hidden;opacity:0;mso-hide:all;font-size:1px;line-height:1px;color:#EBE8E1;\">{pre}</div><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background-color:#EBE8E1;padding:32px 16px;\"><tr><td align=\"center\"><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:540px;background-color:#FFFFFF;border:1px solid #E4E1D9;border-radius:16px;overflow:hidden;box-shadow:0 10px 28px rgba(20,20,19,0.06);\"><tr><td style=\"height:3px;line-height:3px;font-size:0;background-color:{acc};\">&nbsp;</td></tr><tr><td style=\"padding:20px 28px 18px 28px;border-bottom:1px solid #EEEDE8;\"><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td align=\"left\" valign=\"middle\"><table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td width=\"28\" height=\"28\" align=\"center\" valign=\"middle\" style=\"width:28px;height:28px;border-radius:8px;background-color:{COLOR_TIDE_SLATE};color:#FFFFFF;font-family:{SANS};font-size:14px;font-weight:700;letter-spacing:-0.02em;line-height:28px;\">O</td><td style=\"padding-left:10px;font-family:{SANS};font-size:16px;font-weight:700;color:#141413;letter-spacing:-0.02em;\">OarChat</td></tr></table></td><td align=\"right\" valign=\"middle\" style=\"font-family:{SANS};font-size:12px;font-weight:500;color:#8A8882;\">{cat}</td></tr></table></td></tr><tr><td style=\"padding:28px 28px 24px 28px;\">{inner}</td></tr><tr><td style=\"background-color:#F9F8F5;border-top:1px solid #EEEDE8;padding:14px 28px;text-align:center;font-family:{SANS};font-size:12px;line-height:18px;color:#8A8882;\">{ft}</td></tr></table></td></tr></table></body></html>"
    );
    RenderedMail { text, html }
}

fn badge(sym: &str, em: bool, pill: Option<&str>) -> String {
    let (bg, fg) = if em {
        ("#ECF6F0", COLOR_EMERALD)
    } else {
        ("#EDF3F8", COLOR_TIDE_SLATE)
    };
    let p = pill.map(|l| format!("<td style=\"padding-left:10px;\" valign=\"middle\"><span style=\"display:inline-block;padding:4px 10px;border-radius:999px;background-color:#EDF3F8;color:{COLOR_TIDE_SLATE};font-family:{SANS};font-size:12px;font-weight:600;line-height:16px;\">{}</span></td>", escape_html(l))).unwrap_or_default();
    format!(
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 18px 0;\"><tr><td width=\"44\" height=\"44\" align=\"center\" valign=\"middle\" style=\"width:44px;height:44px;border-radius:12px;background-color:{bg};color:{fg};font-family:{SANS};font-size:19px;font-weight:700;line-height:44px;\">{sym}</td>{p}</tr></table>"
    )
}
fn btn(lbl: &str, href: &str, danger: bool) -> String {
    let (l, h) = (escape_html(lbl), safe_href(href));
    let s = if danger {
        "20px 0 6px 0|background-color:#FFFFFF;border:1px solid #D8D4CA;|padding:12px 18px;font-size:14px;color:#B43B32;"
    } else {
        "20px 0 18px 0|background-color:#2B5B84;|padding:13px 20px;font-size:15px;color:#FFFFFF;"
    };
    let mut p = s.split('|');
    let (m, td, a) = (p.next().unwrap(), p.next().unwrap(), p.next().unwrap());
    format!(
        "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:{m};\"><tr><td align=\"center\" style=\"border-radius:10px;{td}\"><a href=\"{h}\" target=\"_blank\" rel=\"noopener noreferrer\" style=\"display:block;{a}font-family:{SANS};font-weight:600;line-height:20px;text-decoration:none;border-radius:10px;\">{l}</a></td></tr></table>"
    )
}
fn kv(rows: &[(&str, &str)]) -> String {
    let body: String = rows.iter().enumerate().map(|(i, (k, v))| {
        let b = if i + 1 < rows.len() { "border-bottom:1px solid #EEEDE8;" } else { "" };
        format!("<tr><td style=\"padding:10px 14px;{b}font-family:{SANS};font-size:13px;color:#8A8882;white-space:nowrap;\">{}</td><td align=\"right\" style=\"padding:10px 14px;{b}font-family:{SANS};font-size:13px;font-weight:500;color:#141413;word-break:break-all;\">{}</td></tr>", escape_html(k), escape_html(v))
    }).collect();
    format!(
        "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 16px 0;background-color:#F8F7F4;border:1px solid #EAE7DF;border-radius:10px;overflow:hidden;\">{body}</table>"
    )
}

fn otp_mail(
    i: usize,
    intro: &str,
    code: &str,
    ttl: i64,
    em: &str,
    pre: &str,
    txt: String,
) -> RenderedMail {
    let p: Vec<&str> = OTP_SPECS[i].split('|').collect();
    let ds: Vec<char> = code.trim().chars().collect();
    let tiles: String = ds.iter().enumerate().map(|(j, d)| {
        let gap = if j == 2 { "padding-right:14px;" } else if j + 1 < ds.len() { "padding-right:6px;" } else { "" };
        format!("<td style=\"{gap}\"><div style=\"width:42px;height:52px;line-height:52px;text-align:center;background-color:#FFFFFF;border:1px solid #D5DFE9;border-radius:10px;font-family:{MONO};font-size:24px;font-weight:700;color:#141413;box-shadow:0 1px 2px rgba(20,20,19,0.04);\">{}</div></td>", escape_html(&d.to_string()))
    }).collect();
    let (b, h) = (badge(p[0], false, None), head(p[1], intro, 20));
    let (k, w) = (
        kv(&[(p[2], em.trim()), ("错误保护", "连续错误 5 次自动失效")]),
        callout(p[3]),
    );
    let inner = format!(
        "{b}{h}<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 14px 0;background-color:#F3F6FA;border:1px solid #D8E2EC;border-radius:12px;\"><tr><td align=\"center\" style=\"padding:20px 12px;\"><table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr>{tiles}</tr></table></td></tr></table><p style=\"margin:0 0 18px 0;font-family:{SANS};font-size:12.5px;line-height:18px;color:#8A8882;\">{ttl} 分钟内有效 · 单次使用 · 切勿转发给任何人</p>{k}{w}"
    );
    shell(txt, COLOR_TIDE_SLATE, p[4], pre, ft_of(p[5]), &inner)
}

fn link_mail(
    i: usize,
    intro: &str,
    url: &str,
    em: &str,
    ttl_s: &str,
    pre: &str,
    txt: String,
) -> RenderedMail {
    let p: Vec<&str> = LINK_SPECS[i].split('|').collect();
    let (b, h, c) = (
        badge(p[0], false, opt_s(p[1])),
        head(p[2], intro, 4),
        btn(p[3], url, false),
    );
    let (k, w, f) = (
        kv(&[(p[4], em.trim()), (p[5], ttl_s)]),
        opt_s(p[6]).map(callout).unwrap_or_default(),
        fallback(url),
    );
    shell(
        txt,
        COLOR_TIDE_SLATE,
        p[7],
        pre,
        ft_of(p[8]),
        &format!("{b}{h}{c}{k}{w}{f}"),
    )
}

pub fn render_workspace_invite(
    wn: &str,
    inv: &str,
    rzh: &str,
    note: Option<&str>,
    url: &str,
    c: &str,
    txt: String,
) -> RenderedMail {
    let (mg, ws, iv, rl) = (
        escape_html(&monogram(wn)),
        escape_html(wn),
        escape_html(inv),
        escape_html(rzh),
    );
    let cl: String = c
        .chars()
        .filter(|x| !x.is_whitespace() && *x != '-' && *x != '·')
        .collect();
    let disp = if (8..=16).contains(&cl.len()) && cl.is_ascii() {
        cl.as_bytes()
            .chunks(4)
            .map(|b| String::from_utf8_lossy(b).into_owned())
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        c.trim().to_string()
    };
    let nh = note.map(str::trim).filter(|s| !s.is_empty()).map(|n| format!("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 4px 0;background-color:#F8F7F4;border-left:3px solid {COLOR_TIDE_SLATE};border-radius:0 8px 8px 0;\"><tr><td style=\"padding:11px 14px;font-family:{SANS};font-size:13.5px;line-height:20px;color:#4A4A46;\">「{}」</td></tr></table>", br_html(n))).unwrap_or_default();
    let (cta, dc, fb) = (
        btn("接受邀请并加入", url, false),
        escape_html(&disp),
        fallback(url),
    );
    let inner = format!(
        "<h1 style=\"margin:0 0 16px 0;font-family:{SANS};font-size:21px;font-weight:700;line-height:28px;color:#141413;letter-spacing:-0.02em;\">邀请你加入工作区</h1><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 14px 0;background-color:#F8F7F4;border:1px solid #EAE7DF;border-radius:12px;\"><tr><td style=\"padding:14px 16px;\"><table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td width=\"42\" valign=\"middle\"><div style=\"width:42px;height:42px;line-height:42px;text-align:center;border-radius:10px;background-color:{COLOR_TIDE_SLATE};color:#FFFFFF;font-family:{SANS};font-size:15px;font-weight:700;letter-spacing:0.02em;\">{mg}</div></td><td valign=\"middle\" style=\"padding-left:12px;\"><div style=\"font-family:{SANS};font-size:15.5px;font-weight:700;line-height:21px;color:#141413;\">{ws}</div><div style=\"font-family:{SANS};font-size:13px;line-height:19px;color:#8A8882;margin-top:2px;\">{rl}身份 · 由 {iv} 邀请</div></td></tr></table></td></tr></table>{nh}{cta}<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 12px 0;background-color:#F3F6FA;border:1px solid #D8E2EC;border-radius:10px;\"><tr><td style=\"padding:11px 14px;font-family:{SANS};font-size:13px;color:#8A8882;\">邀请码</td><td align=\"right\" style=\"padding:11px 14px;font-family:{MONO};font-size:14px;font-weight:700;color:#141413;letter-spacing:0.06em;\">{dc}</td></tr></table>{fb}"
    );
    shell(
        txt,
        COLOR_TIDE_SLATE,
        "团队邀请",
        &format!("{inv} 邀请你以「{rzh}」身份加入工作区「{wn}」。"),
        FT_SYS,
        &inner,
    )
}

pub fn render_password_changed_notice(
    n: &str,
    em: &str,
    ts: DateTime<Utc>,
    mth: &str,
    dev: &str,
    url: &str,
) -> RenderedMail {
    let t_s = format!(
        "{} (UTC+8)",
        ts.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
            .format("%Y-%m-%d %H:%M")
    );
    let txt = format!(
        "你好 {n}，你的 OarChat 账号（{em}）登录密码已成功修改，其他设备的登录会话已自动退出。\n\n修改时间：{t_s}\n验证方式：{mth}\n操作来源：{dev}\n\n如非本人操作，请立即打开以下链接重置密码并检查登录设备：\n{url}"
    );
    let h = head(
        "你的登录密码已修改",
        &format!(
            "{}，你的 OarChat 账号密码已成功更新，其他设备的登录会话已自动退出。",
            escape_html(n)
        ),
        18,
    );
    let k = kv(&[
        ("受影响账号", em.trim()),
        ("修改时间", &t_s),
        ("验证方式", mth),
        ("操作来源", dev),
    ]);
    let inner = format!(
        "{}{h}{k}{}",
        badge("&#10003;", true, None),
        btn("非本人操作？立即重置密码", url, true)
    );
    shell(
        txt,
        COLOR_EMERALD,
        "安全提醒",
        &format!("你的 OarChat 账号密码已于 {mth} 更新，其他设备会话已自动退出。"),
        FT_SEC,
        &inner,
    )
}

pub fn render_mail_probe(kind: &str, tr: &str, from: &str, op_n: &str, op_e: &str) -> RenderedMail {
    let op = format!("{op_n} ({op_e})");
    let txt = format!(
        "你好，这是一封由 OarChat 官方网页管理后台触发的 [{kind}] 通道连通性测试邮件。\n当前发件通道：{tr}\n发件人：{from}\n触发操作员：{op}"
    );
    let h = head(
        "邮件通道连通性测试成功",
        "这是一封由 OarChat 官方网页管理后台触发的发信探测邮件，如果你正常收到本邮件，说明当前通道与 HTML 模板投递链路运行正常。",
        18,
    );
    let inner = format!(
        "{}{h}{}",
        badge("&#9881;", false, Some("运维探测")),
        kv(&[
            ("测试场景", kind),
            ("发信通道", tr),
            ("发件人", from),
            ("触发操作员", &op)
        ])
    );
    shell(
        txt,
        COLOR_TIDE_SLATE,
        "通道自检",
        &format!("OarChat 官方后台 [{kind}] 邮件通道连通性测试（{tr}）。"),
        "OarChat 官方运维控制台自动发送",
        &inner,
    )
}

fn fmt_utc8(ts: DateTime<Utc>) -> String {
    format!(
        "{} (UTC+8)",
        ts.with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
            .format("%Y-%m-%d %H:%M")
    )
}

pub fn render_billing_grace_period(
    ws_name: &str,
    grace_ends_at: DateTime<Utc>,
    billing_url: &str,
) -> RenderedMail {
    let deadline = fmt_utc8(grace_ends_at);
    let txt = format!(
        "你好，工作区「{ws_name}」的订阅续费扣款失败。\n\n我们已为你保留 7 天可写宽限期（截至 {deadline}），期间工作区成员仍可正常发送消息与上传文件。为避免到期后进入只读冻结状态，请尽快在账单门户更新支付方式：\n{billing_url}"
    );
    let h = head(
        "订阅续费失败 · 7 天可写宽限期",
        &format!(
            "工作区「{}」的最新一期订阅扣款未能完成。宽限期内所有成员仍可正常协作，请于截止时间前更新支付方式。",
            escape_html(ws_name)
        ),
        16,
    );
    let inner = format!(
        "{}{h}{}{}{}{}",
        badge("!", false, Some("账单提醒")),
        btn("更新支付方式", billing_url, false),
        kv(&[
            ("工作区", ws_name),
            ("当前状态", "7 天可写宽限期"),
            ("宽限截止", &deadline),
        ]),
        callout(
            "宽限期结束后若仍未完成补缴，工作区将自动转为只读冻结状态（历史消息与全量数据导出仍可正常访问）。"
        ),
        fallback(billing_url),
    );
    shell(
        txt,
        "#C27803",
        "账单通知",
        &format!("工作区「{ws_name}」续费扣款失败，7 天可写宽限期截至 {deadline}。"),
        FT_SYS,
        &inner,
    )
}

pub fn render_billing_frozen_notice(
    ws_name: &str,
    reason: &str,
    billing_url: &str,
    export_url: &str,
    cleanup_days: i64,
) -> RenderedMail {
    let reason_zh = match reason {
        "grace_expired" => "续费宽限期已结束且尚未补缴",
        "refund" => "订阅已全额退款或撤销",
        _ => "14 天免费试用期已结束",
    };
    let txt = format!(
        "你好，工作区「{ws_name}」因{reason_zh}，现已进入只读冻结状态。\n\n• 成员仍可正常登录、浏览与搜索历史消息，并随时发起全量数据导出：{export_url}\n• 管理员可随时升级或恢复订阅以立即解除冻结：{billing_url}\n• 冻结满 {cleanup_days} 天未恢复的工作区将自动清理对象存储附件（清理前 7 天会再次发送预警邮件）。"
    );
    let h = head(
        "工作区已进入只读冻结状态",
        &format!(
            "工作区「{}」因{}，已暂停写入操作。历史消息查阅与一键全量导出均不受影响。",
            escape_html(ws_name),
            escape_html(reason_zh)
        ),
        16,
    );
    let inner = format!(
        "{}{h}{}{}{}{}",
        badge("&#128274;", false, Some("只读冻结")),
        btn("升级套餐恢复写入", billing_url, false),
        kv(&[
            ("工作区", ws_name),
            ("触发原因", reason_zh),
            (
                "附件保留",
                &format!("冻结后 {cleanup_days} 天（前 7 天邮件预警）")
            ),
        ]),
        callout("你也可以随时前往工作区「数据导出」一键下载全部历史消息与附件归档。"),
        fallback(billing_url),
    );
    shell(
        txt,
        COLOR_TIDE_SLATE,
        "账单通知",
        &format!("工作区「{ws_name}」已进入只读冻结状态，可浏览历史或升级恢复写入。"),
        FT_SYS,
        &inner,
    )
}

pub fn render_billing_cleanup_warning(
    ws_name: &str,
    purge_at: DateTime<Utc>,
    billing_url: &str,
    export_url: &str,
) -> RenderedMail {
    let purge_str = fmt_utc8(purge_at);
    let txt = format!(
        "【重要提醒】工作区「{ws_name}」已连续处于只读冻结状态超过 83 天。\n\n我们计划于 {purge_str} 自动清理该工作区的对象存储文件附件。如需保留文件，请在清理前：\n1. 升级套餐恢复工作区：{billing_url}\n2. 或立即导出工作区全量数据：{export_url}"
    );
    let h = head(
        "工作区附件将于 7 天后自动清理",
        &format!(
            "工作区「{}」已处于只读冻结状态满 83 天。为释放长期闲置存储，系统将于预计时间清理该工作区的对象存储附件。",
            escape_html(ws_name)
        ),
        16,
    );
    let inner = format!(
        "{}{h}{}{}{}{}",
        badge("!", false, Some("清理预警")),
        btn("立即升级以保留附件", billing_url, false),
        kv(&[
            ("工作区", ws_name),
            ("当前状态", "只读冻结（已满 83 天）"),
            ("预计清理时间", &purge_str),
        ]),
        callout(&format!(
            "若暂不续订，请尽快打开 {export_url} 导出工作区全量数据归档。"
        )),
        fallback(billing_url),
    );
    shell(
        txt,
        "#B43B32",
        "存储清理预警",
        &format!("【重要】工作区「{ws_name}」附件将于 {purge_str} 自动清理，请及时导出或续费。"),
        FT_SYS,
        &inner,
    )
}

pub fn render_push_relay_quota_exceeded(
    instance_id: &str,
    year_month: &str,
    used: i64,
    limit: i64,
    reset_at: Option<DateTime<Utc>>,
    ops_license_url: &str,
) -> RenderedMail {
    let reset_str = reset_at
        .map(fmt_utc8)
        .unwrap_or_else(|| "下个 UTC 自然月 1 日 00:00".to_string());
    let txt = format!(
        "你好，自托管实例「{instance_id}」在 {year_month} 的官方 ID-Only 推送中继免费额度已用尽（{used} / {limit} 次）。\n\n• 该限制仅影响官方 iOS/Android 推送中继配额，不会阻断成员登录、前台收发消息、浏览器 VAPID Web Push 或 Android UnifiedPush（ntfy）。\n• 免费配额将于 {reset_str} 自动重置。\n• 如需提升至 500,000 次/月商业公平配额，可在工作区账单页获取推送扩容包（{ops_license_url}），并在独立端口的 Ops Console -> 商业授权页面或 OARCHAT_LICENSE_KEY 环境变量导入 .oar-license。"
    );
    let h = head(
        "官方 ID-Only 推送中继本月免费额度已满",
        &format!(
            "自托管实例「{}」在 {} 的免费中继配额已达上限（{} / {} 次）。应用登录、收发消息、浏览器 VAPID Web Push 与 Android UnifiedPush 均不受影响。",
            escape_html(instance_id),
            escape_html(year_month),
            used,
            limit
        ),
        16,
    );
    let inner = format!(
        "{}{h}{}{}{}{}",
        badge("!", false, Some("推送中继额度")),
        btn("前往 Web 管理后台查看授权", ops_license_url, false),
        kv(&[
            ("实例标识", instance_id),
            ("统计月份 (UTC)", year_month),
            ("已用 / 上限", &format!("{used} / {limit} 次")),
            ("自动重置时间", &reset_str),
        ]),
        callout("每月仅发送一次额度耗尽提醒，绝不在移动端弹窗干扰用户或阻断任何前台功能。"),
        fallback(ops_license_url),
    );
    shell(
        txt,
        "#C27803",
        "推送中继通知",
        &format!(
            "自托管实例「{instance_id}」{year_month} 推送中继额度已达 {used}/{limit}，将于 {reset_str} 重置。"
        ),
        FT_SYS,
        &inner,
    )
}

pub fn render_guest_magic_link(
    workspace_name: &str,
    channel_names: &[String],
    magic_url: &str,
    expires_at: DateTime<Utc>,
    hide_branding: bool,
) -> RenderedMail {
    let raw_url = {
        let t = magic_url.trim();
        if t.starts_with("https://") || t.starts_with("http://") {
            t
        } else {
            "https://oarchat.com"
        }
    };
    let ch_list = if channel_names.is_empty() {
        "指定频道".to_string()
    } else {
        channel_names
            .iter()
            .map(|c| format!("#{c}"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let exp_str = fmt_utc8(expires_at);
    let txt = format!(
        "你收到来自「{workspace_name}」的外部访客免密登录链接。\n\n• 授权频道：{ch_list}\n• 有效期至：{exp_str}（一次性有效）\n\n点击以下链接立即进入：\n{raw_url}"
    );
    let h = head(
        &format!("进入「{}」协作频道", escape_html(workspace_name)),
        &format!(
            "你已被邀请以外部访客身份访问 {}。无需注册密码，点击下方一次性免密链接即可直接进入。",
            escape_html(&ch_list)
        ),
        16,
    );
    // Note: `btn()` and `fallback()` each escape the raw URL once via `safe_href`/`escape_html`;
    // passing a pre-escaped URL here would cause double-escaping (`&amp;amp;`).
    let inner = format!(
        "{}{h}{}{}{}{}",
        badge("→", false, Some("外部访客免密直达")),
        btn("免密进入工作区", raw_url, false),
        kv(&[
            ("工作区", workspace_name),
            ("授权频道", &ch_list),
            ("链接过期时间", &exp_str),
        ]),
        callout("此免密链接仅限一次性使用；如链接已失效，可在登录页输入当前邮箱重新获取。"),
        fallback(raw_url),
    );
    if hide_branding {
        let html = format!(
            "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title></head><body style=\"margin:0;padding:24px;background:#F7F8FA;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;color:#111827;\"><div style=\"max-width:560px;margin:0 auto;background:#FFFFFF;border:1px solid #E5E7EB;border-radius:14px;padding:28px;\">{inner}<p style=\"margin:24px 0 0;font-size:12px;color:#6B7280;\">{}</p></div></body></html>",
            escape_html(workspace_name),
            escape_html(workspace_name),
        );
        return RenderedMail { text: txt, html };
    }
    shell(
        txt,
        "#2F6FED",
        "外部访客邀请",
        &format!("「{workspace_name}」邀请你免密访问 {ch_list}。"),
        FT_SYS,
        &inner,
    )
}

pub fn render_license_issued(
    tier_label: &str,
    order_id: &str,
    expires_at: DateTime<Utc>,
    license_blob: &str,
    ops_license_url: &str,
) -> RenderedMail {
    let exp_str = fmt_utc8(expires_at);
    let txt = format!(
        "你的 OarChat 授权密钥（{tier_label}）已签发。\n\n• 订单号：{order_id}\n• 有效期至：{exp_str}\n\n请复制下方完整 .oar-license 密钥并粘贴到你自托管实例独立端口的 Ops Console -> 商业授权页面，或配置为 OARCHAT_LICENSE_KEY 环境变量：\n\n{license_blob}\n\n账单与授权记录：{ops_license_url}"
    );
    let h = head(
        &format!("{} .oar-license 密钥已签发", escape_html(tier_label)),
        "请复制下方离线 Ed25519 签名授权密钥，并粘贴到你自托管实例的 Ops Console（或配置 OARCHAT_LICENSE_KEY / OARCHAT_LICENSE_FILE）立即生效。",
        16,
    );
    let blob_html = format!(
        "<pre style=\"margin:0 0 16px 0;padding:12px 14px;background-color:#F7F6F3;border:1px solid #E4E1D9;border-radius:8px;font-family:{MONO};font-size:11.5px;line-height:17px;color:#141413;word-break:break-all;white-space:pre-wrap;\">{}</pre>",
        escape_html(license_blob)
    );
    let inner = format!(
        "{}{h}{}{blob_html}{}{}",
        badge("★", true, Some("离线签名授权")),
        kv(&[
            ("授权级别", tier_label),
            ("订单编号", order_id),
            ("有效期至", &exp_str),
        ]),
        callout(
            "此密钥采用 Ed25519 本地离线验签，到期后享 14 天宽限期，之后平滑回落至永久免费 AGPLv3 社区版，永不锁定或删除数据。"
        ),
        fallback(ops_license_url),
    );
    shell(
        txt,
        COLOR_EMERALD,
        "商业授权签发",
        &format!("你的 OarChat {tier_label} .oar-license 密钥已签发（有效期至 {exp_str}）。"),
        FT_SYS,
        &inner,
    )
}

/// Strictly validates an email CTA URL (HTTP/HTTPS only, no whitespace/control chars,
/// no embedded userinfo credentials, and valid host).
pub fn validate_mail_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?.trim();
    if host.is_empty() {
        return None;
    }
    Some(parsed.to_string())
}

pub fn render_support_offline_reply(
    brand_name: &str,
    visitor_name: &str,
    agent_name: &str,
    reply_body: &str,
    page_url: &str,
    locale: &str,
) -> RenderedMail {
    let is_zh = locale.trim().is_empty() || locale.trim().to_ascii_lowercase().starts_with("zh");
    let brand = if brand_name.trim().is_empty() {
        if is_zh {
            "OarChat 在线客服"
        } else {
            "OarChat Live Support"
        }
    } else {
        brand_name.trim()
    };
    let vname = if visitor_name.trim().is_empty() {
        if is_zh { "您好" } else { "there" }
    } else {
        visitor_name.trim()
    };
    let aname = if agent_name.trim().is_empty() {
        if is_zh { "在线客服" } else { "Support" }
    } else {
        agent_name.trim()
    };
    let safe_url = validate_mail_http_url(page_url);
    let txt = match (is_zh, safe_url.as_deref()) {
        (true, Some(u)) => format!(
            "{vname}，{brand} 的客服 {aname} 回复了您的咨询：\n\n{reply_body}\n\n返回页面继续对话：{u}"
        ),
        (true, None) => format!(
            "{vname}，{brand} 的客服 {aname} 回复了您的咨询：\n\n{reply_body}\n\n如需继续沟通，请返回官网打开在线客服窗口。"
        ),
        (false, Some(u)) => format!(
            "Hi {vname}, {aname} from {brand} replied to your conversation:\n\n{reply_body}\n\nContinue the conversation: {u}"
        ),
        (false, None) => format!(
            "Hi {vname}, {aname} from {brand} replied to your conversation:\n\n{reply_body}\n\nReturn to our website and open the Live Support widget to continue chatting."
        ),
    };
    let h = if is_zh {
        head(
            &format!("{} 有新回复", escape_html(brand)),
            &format!(
                "{}，客服 {} 回复了您刚才的在线咨询：",
                escape_html(vname),
                escape_html(aname)
            ),
            14,
        )
    } else {
        head(
            &format!("New reply from {}", escape_html(brand)),
            &format!(
                "Hi {}, {} replied to your live support inquiry:",
                escape_html(vname),
                escape_html(aname)
            ),
            14,
        )
    };
    let reply_box = format!(
        "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:0 0 16px 0;background-color:#FAF9F6;border:1px solid #E4E1D9;border-radius:10px;\"><tr><td style=\"padding:14px 16px;font-family:{SANS};font-size:14px;line-height:22px;color:#141413;\">{}</td></tr></table>",
        br_html(reply_body)
    );
    let action_block = match safe_url.as_deref() {
        Some(u) if is_zh => format!("{}{}", btn("返回页面继续对话", u, false), fallback(u)),
        Some(u) => format!(
            "{}{}",
            btn("Continue conversation", u, false),
            fallback_en(u)
        ),
        None => String::new(),
    };
    let badge_lbl = if is_zh {
        "在线客服回复"
    } else {
        "Live Support Reply"
    };
    let preview = if is_zh {
        format!("{brand} 客服 {aname} 回复了您的咨询。")
    } else {
        format!("{aname} from {brand} replied to your inquiry.")
    };
    let inner = format!(
        "{}{h}{reply_box}{action_block}",
        badge("&#128172;", false, Some(badge_lbl)),
    );
    let footer = if is_zh { FT_SYS } else { FT_SYS_EN };
    let lang = if is_zh { "zh-CN" } else { "en" };
    shell_lang(txt, COLOR_TIDE_SLATE, brand, &preview, footer, &inner, lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_and_blocks_javascript_urls() {
        let rendered = render_verify_email(
            "<b>Alice</b>",
            "alice@example.com",
            "javascript:alert(1)",
            24,
            "你好 <b>Alice</b>，请验证邮箱：\njavascript:alert(1)".to_string(),
        );
        assert!(rendered.html.contains("&lt;b&gt;Alice&lt;/b&gt;"));
        assert!(!rendered.html.contains("<b>Alice</b>"));
        assert!(!rendered.html.contains("href=\"javascript:"));
        assert!(rendered.html.contains("href=\"https://oarchat.com\""));
    }

    #[test]
    fn password_change_otp_renders_six_ceramic_tiles_and_preserves_text() {
        let rendered = render_password_change_otp(
            "苏眠",
            "sumian@example.com",
            "482916",
            10,
            "你好 苏眠，验证码：\n482916".to_string(),
        );
        assert_eq!(rendered.text, "你好 苏眠，验证码：\n482916");
        assert!(rendered.html.contains("确认修改登录密码"));
        assert!(rendered.html.contains("#2B5B84"));
        assert!(rendered.html.contains(">4</div>"));
        assert!(rendered.html.contains(">8</div>"));
        assert!(rendered.html.contains(">2</div>"));
        assert!(rendered.html.contains(">9</div>"));
        assert!(rendered.html.contains(">1</div>"));
        assert!(rendered.html.contains(">6</div>"));
    }

    #[test]
    fn register_otp_renders_six_ceramic_tiles_and_escapes_email() {
        let rendered = render_register_otp("lin+<b>1</b>@acme.studio", "739205", 10);
        assert!(rendered.text.contains("739205"));
        assert!(rendered.html.contains("验证你的注册邮箱"));
        assert!(rendered.html.contains("&lt;b&gt;1&lt;/b&gt;"));
        for d in ['7', '3', '9', '2', '0', '5'] {
            assert!(rendered.html.contains(&format!(">{d}</div>")));
        }
    }

    #[test]
    fn password_reset_and_verify_email_otps_render_six_ceramic_tiles() {
        let reset = render_password_reset_otp(
            "alice@acme.io",
            "591428",
            15,
            "你正在重置 OarChat 登录密码。验证码：\n591428".to_string(),
        );
        assert!(reset.text.contains("591428"));
        assert!(reset.html.contains("重置你的登录密码"));
        assert!(reset.html.contains("密码找回"));
        for d in ['5', '9', '1', '4', '2', '8'] {
            assert!(reset.html.contains(&format!(">{d}</div>")));
        }

        let verify = render_verify_email_otp(
            "Alice",
            "alice@acme.io",
            "830619",
            15,
            "你好 Alice，验证码：\n830619".to_string(),
        );
        assert!(verify.text.contains("830619"));
        assert!(verify.html.contains("验证你的邮箱地址"));
        assert!(verify.html.contains("账号验证"));
        for d in ['8', '3', '0', '6', '1', '9'] {
            assert!(verify.html.contains(&format!(">{d}</div>")));
        }
    }

    #[test]
    fn workspace_invite_renders_monogram_note_and_grouped_code() {
        let rendered = render_workspace_invite(
            "Acme Studio",
            "林一",
            "成员",
            Some("欢迎 <script>加入</script>"),
            "https://oarchat.com/#/invite/K8P29X4M",
            "K8P29X4M",
            "invite text".to_string(),
        );
        assert!(rendered.html.contains(">AS</div>"));
        assert!(rendered.html.contains("K8P2 · 9X4M"));
        assert!(rendered.html.contains("&lt;script&gt;加入&lt;/script&gt;"));
        assert!(!rendered.html.contains("<script>加入"));
    }

    #[test]
    fn password_changed_notice_uses_emerald_accent_and_receipt() {
        let rendered = render_password_changed_notice(
            "苏眠",
            "sumian@example.com",
            Utc::now(),
            "邮箱验证码修改",
            "iPhone · iOS",
            "https://oarchat.com/#/forgot",
        );
        assert!(rendered.html.contains(COLOR_EMERALD));
        assert!(rendered.html.contains("你的登录密码已修改"));
        assert!(rendered.html.contains("邮箱验证码修改"));
        assert!(rendered.html.contains("iPhone · iOS"));
        assert!(rendered.text.contains("https://oarchat.com/#/forgot"));
    }

    #[test]
    fn inline_url_is_stripped_from_html_intro_while_kept_in_text_and_cta() {
        let url = "https://oarchat.com/#/verify?token=abc123";
        let rendered = render_verify_email(
            "Alice",
            "alice@example.com",
            url,
            24,
            format!("Verify your OarChat email: {url}"),
        );
        assert!(rendered.text.contains(url));
        // Intro paragraph strips the inline URL so it doesn't show verbatim above the button.
        assert!(rendered.html.contains(">Verify your OarChat email</p>"));
        // CTA and fallback link still carry the real URL.
        assert!(rendered.html.contains(&format!("href=\"{url}\"")));
    }

    #[test]
    fn guest_magic_link_does_not_double_escape_url_ampersands() {
        let url = "https://chat.example.com/magic-link/#token=gml_abc&lang=en";
        let rendered = render_guest_magic_link(
            "Acme",
            &["partner-room".to_string()],
            url,
            Utc::now() + chrono::Duration::hours(24),
            false,
        );
        assert!(rendered.html.contains("token=gml_abc&amp;lang=en"));
        assert!(
            !rendered.html.contains("&amp;amp;"),
            "magic_url must never be double HTML-escaped"
        );
        assert!(rendered.text.contains(url));
    }
}
