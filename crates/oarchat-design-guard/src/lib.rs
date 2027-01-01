use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

const CLIENT_SCAN_ROOTS: &[&str] = &[
    "apps/oarchat/src",
    "apps/oarchat/ext/oarchat-nshm/src",
    "apps/crates/oarchat-views/src",
    "apps/crates/oarchat-ui/src",
    "apps/crates/oarchat-core/src",
    "apps/crates/oarchat-markdown/src",
];

pub fn walk_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if !matches!(
                e.file_name().to_string_lossy().as_ref(),
                "target" | ".nsh" | "node_modules" | "dist"
            ) {
                walk_rust_files(&p, out);
            }
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

pub fn strip_rust_comments(src: &str) -> String {
    let (b, mut out, mut i) = (src.as_bytes(), String::with_capacity(src.len()), 0);
    let next_ch = |i: &mut usize| {
        let ch = src[*i..].chars().next().unwrap();
        *i += ch.len_utf8();
        ch
    };
    while i < b.len() {
        if let Some((plen, hashes)) = match_raw_string_start(b, i) {
            out.push_str(&src[i..i + plen]);
            i += plen;
            while i < b.len() {
                if raw_string_end(b, i, hashes) {
                    out.push_str(&src[i..i + 1 + hashes]);
                    i += 1 + hashes;
                    break;
                }
                out.push(next_ch(&mut i));
            }
        } else if let Some(len) = match_char_or_byte_literal(src, i) {
            out.push_str(&src[i..i + len]);
            i += len;
        } else if b[i] == b'"' {
            out.push('"');
            i += 1;
            let mut esc = false;
            while i < b.len() {
                let ch = next_ch(&mut i);
                out.push(ch);
                if !esc && ch == '"' {
                    break;
                }
                esc = !esc && ch == '\\';
            }
        } else if b[i..].starts_with(b"//") {
            i += b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .unwrap_or(b.len() - i);
        } else if b[i..].starts_with(b"/*") {
            i += 2;
            let mut depth = 1usize;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else if next_ch(&mut i) == '\n' {
                    out.push('\n');
                }
            }
        } else {
            out.push(next_ch(&mut i));
        }
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn raw_string_end(b: &[u8], i: usize, hashes: usize) -> bool {
    b[i] == b'"'
        && b.get(i + 1..i + 1 + hashes)
            .is_some_and(|s| s.iter().all(|&c| c == b'#'))
}

fn match_raw_string_start(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if i > 0 && is_ident_byte(b[i - 1]) {
        return None;
    }
    let mut j = i + match (b[i], b.get(i + 1)) {
        (b'b' | b'c', Some(b'r')) => 2,
        (b'r', _) => 1,
        _ => return None,
    };
    let h0 = j;
    while b.get(j) == Some(&b'#') {
        j += 1;
    }
    (b.get(j) == Some(&b'"')).then(|| (j + 1 - i, j - h0))
}

fn match_char_or_byte_literal(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    let q = if b[i] == b'\'' {
        i
    } else if b[i] == b'b' && (i == 0 || !is_ident_byte(b[i - 1])) && b.get(i + 1) == Some(&b'\'') {
        i + 1
    } else {
        return None;
    };
    let mut j = q + 1;
    if b.get(j).copied().unwrap_or(b'\n') == b'\n' {
        return None;
    }
    if b[j] == b'\\' {
        j += 1;
        match *b.get(j)? {
            b'x' => j += 3,
            b'u' if b.get(j + 1) == Some(&b'{') => {
                let end = b[j + 2..].iter().position(|&c| c == b'}' || c == b'\n')? + j + 2;
                (b[end] == b'}').then_some(())?;
                j = end + 1;
            }
            _ => j += src[j..].chars().next()?.len_utf8(),
        }
    } else {
        j += src[j..].chars().next().filter(|&c| c != '\'')?.len_utf8();
    }
    (b.get(j) == Some(&b'\'')).then(|| j + 1 - i)
}

fn subtable_dep_crate(section: &str) -> Option<&str> {
    ["dependencies.", "dev-dependencies.", "build-dependencies."]
        .into_iter()
        .find_map(|m| {
            let rest = section
                .strip_prefix(m)
                .or_else(|| section.split_once(&format!(".{m}")).map(|x| x.1))?;
            let k = rest.trim().trim_matches(['"', '\'']);
            (!k.is_empty() && !k.contains('.')).then_some(k)
        })
}

fn extract_package_rename(s: &str) -> Option<String> {
    let val = s
        .get(s.find("package")? + 7..)?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let q = val.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let pkg = val[1..].split_once(q)?.0.trim();
    (!pkg.is_empty()).then(|| pkg.to_string())
}

fn parse_manifest_package_and_deps(content: &str) -> (Option<String>, BTreeSet<String>) {
    let (mut pkg_name, mut deps, mut section, mut depth) =
        (None, BTreeSet::new(), String::new(), 0i32);
    fn unq(s: &str) -> &str {
        s.trim().trim_matches(['"', '\''])
    }
    let step = |s: &str, d: i32| {
        s.chars().fold(d, |a, c| {
            if c == '{' {
                a + 1
            } else if c == '}' {
                (a - 1).max(0)
            } else {
                a
            }
        })
    };
    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if depth == 0 && line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            deps.extend(subtable_dep_crate(&section).map(str::to_string));
        } else if section == "package" && depth == 0 && line.starts_with("name") {
            if let Some((_, rhs)) = line.split_once('=')
                && !unq(rhs).is_empty()
            {
                pkg_name = Some(unq(rhs).to_string());
            }
        } else if subtable_dep_crate(&section).is_some() {
            deps.extend(extract_package_rename(line));
        } else if ["dependencies", "dev-dependencies", "build-dependencies"]
            .iter()
            .any(|s| section == *s || section.ends_with(&format!(".{s}")))
        {
            if depth > 0 {
                deps.extend(extract_package_rename(line));
                depth = step(line, depth);
            } else if let Some((lhs, rhs)) = line.split_once('=') {
                if !unq(lhs).is_empty() {
                    deps.insert(unq(lhs).to_string());
                }
                deps.extend(extract_package_rename(rhs));
                depth = step(rhs, depth);
            }
        }
    }
    (pkg_name, deps)
}

fn rel_slash(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn skip_rust_literal(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    if let Some((plen, hashes)) = match_raw_string_start(b, i) {
        let mut j = i + plen;
        while j < b.len() {
            if raw_string_end(b, j, hashes) {
                return Some(j + 1 + hashes);
            }
            j += src[j..].chars().next().map_or(1, char::len_utf8);
        }
        return Some(b.len());
    }
    if let Some(len) = match_char_or_byte_literal(src, i) {
        return Some(i + len);
    }
    if b[i] == b'"' {
        let mut j = i + 1;
        let mut esc = false;
        while j < b.len() {
            let ch = src[j..].chars().next().unwrap();
            j += ch.len_utf8();
            if !esc && ch == '"' {
                break;
            }
            esc = !esc && ch == '\\';
        }
        return Some(j);
    }
    None
}

fn skip_bracket_group(src: &str, open_bracket: usize) -> Option<usize> {
    let b = src.as_bytes();
    if b.get(open_bracket) != Some(&b'[') {
        return None;
    }
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    while i < b.len() && depth > 0 {
        if let Some(next) = skip_rust_literal(src, i) {
            i = next;
            continue;
        }
        match b[i] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then_some(i)
}

fn is_cfg_test_attribute_inner(inner: &str) -> bool {
    let compact: String = inner.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact == "cfg(test)" {
        return true;
    }
    let Some(rest) = compact
        .strip_prefix("cfg(all(")
        .and_then(|s| s.strip_suffix("))"))
    else {
        return false;
    };
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                if &rest[start..idx] == "test" {
                    return true;
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    &rest[start..] == "test"
}

fn read_ident(src: &str, i: usize) -> Option<(&str, usize)> {
    let b = src.as_bytes();
    if i >= b.len() || !(b[i].is_ascii_alphabetic() || b[i] == b'_') {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && is_ident_byte(b[j]) {
        j += 1;
    }
    Some((&src[i..j], j))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemTermination {
    BraceOrSemi,
    SemiOnly,
    Other,
}

fn classify_attached_item(src: &str, mut i: usize) -> ItemTermination {
    let b = src.as_bytes();
    let mut saw_const = false;
    loop {
        i = skip_ws(b, i);
        let Some((kw, next)) = read_ident(src, i) else {
            return if saw_const {
                ItemTermination::SemiOnly
            } else {
                ItemTermination::Other
            };
        };
        match kw {
            "pub" => {
                i = skip_ws(b, next);
                if b.get(i) == Some(&b'(') {
                    let mut depth = 1usize;
                    i += 1;
                    while i < b.len() && depth > 0 {
                        match b[i] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                }
            }
            "unsafe" | "async" | "default" => {
                i = next;
            }
            "extern" => {
                i = skip_ws(b, next);
                if read_ident(src, i).is_some_and(|(w, _)| w == "crate") {
                    return ItemTermination::SemiOnly;
                }
                if let Some(after_abi) = skip_rust_literal(src, i) {
                    i = after_abi;
                }
                // `extern "C" { ... }` block
                if b.get(skip_ws(b, i)) == Some(&b'{') {
                    return ItemTermination::BraceOrSemi;
                }
            }
            "const" => {
                saw_const = true;
                i = next;
            }
            "fn" | "struct" | "enum" | "union" | "trait" | "impl" | "mod" | "macro_rules" => {
                return ItemTermination::BraceOrSemi;
            }
            "use" | "type" | "static" | "let" => {
                return ItemTermination::SemiOnly;
            }
            _ => {
                return if saw_const {
                    ItemTermination::SemiOnly
                } else {
                    ItemTermination::Other
                };
            }
        }
    }
}

fn find_cfg_test_item_end(src: &str, after_first_attr: usize) -> usize {
    let b = src.as_bytes();
    let mut i = after_first_attr;
    // Skip any additional outer attributes attached to the same item.
    loop {
        let j = skip_ws(b, i);
        if b.get(j) == Some(&b'#')
            && b.get(j + 1) == Some(&b'[')
            && let Some(end) = skip_bracket_group(src, j + 1)
        {
            i = end;
            continue;
        }
        i = j;
        break;
    }

    let kind = classify_attached_item(src, i);
    let (mut paren, mut bracket, mut brace) = (0usize, 0usize, 0usize);
    let mut saw_assign = false;
    while i < b.len() {
        if let Some(next) = skip_rust_literal(src, i) {
            i = next;
            continue;
        }
        let ch = b[i];
        let at_top = paren == 0 && bracket == 0 && brace == 0;
        match ch {
            b'(' => paren += 1,
            b')' => {
                if paren == 0 {
                    return i;
                }
                paren -= 1;
            }
            b'[' => bracket += 1,
            b']' => {
                if bracket == 0 {
                    return i;
                }
                bracket -= 1;
            }
            b'{' => brace += 1,
            b'}' => {
                if brace == 0 {
                    return i;
                }
                brace -= 1;
                if paren == 0 && bracket == 0 && brace == 0 {
                    match kind {
                        ItemTermination::BraceOrSemi => return i + 1,
                        ItemTermination::Other if !saw_assign => {
                            let next = skip_ws(b, i + 1);
                            if b.get(next) == Some(&b';') || b.get(next) == Some(&b',') {
                                return next + 1;
                            }
                            return i + 1;
                        }
                        _ => {}
                    }
                }
            }
            b'=' if at_top => {
                let prev = i.checked_sub(1).and_then(|p| b.get(p).copied());
                let next = b.get(i + 1).copied();
                if next != Some(b'>')
                    && next != Some(b'=')
                    && !matches!(prev, Some(b'!' | b'<' | b'>' | b'='))
                {
                    saw_assign = true;
                }
            }
            b';' if at_top => return i + 1,
            b',' if at_top && kind == ItemTermination::Other => return i + 1,
            _ => {}
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    b.len()
}

/// Removes `#[cfg(test)]` / `#[cfg(all(test, ...))]` items (and only those items,
/// never truncating subsequent production code in the same file), replacing
/// removed bytes with equal newline counts so reported line numbers remain exact.
pub fn strip_cfg_test_items(code: &str) -> String {
    let b = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0usize;
    while i < b.len() {
        if let Some(next) = skip_rust_literal(code, i) {
            out.push_str(&code[i..next]);
            i = next;
            continue;
        }
        if b[i] == b'#'
            && b.get(i + 1) == Some(&b'[')
            && let Some(attr_end) = skip_bracket_group(code, i + 1)
            && is_cfg_test_attribute_inner(&code[i + 2..attr_end - 1])
        {
            let item_end = find_cfg_test_item_end(code, attr_end);
            for &byte in &b[i..item_end] {
                if byte == b'\n' {
                    out.push('\n');
                }
            }
            i = item_end;
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scan_prod_sources<'a>(
    repo_root: &Path,
    dirs: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for d in dirs
        .into_iter()
        .map(|d| repo_root.join(d))
        .filter(|p| p.exists())
    {
        walk_rust_files(&d, &mut files);
    }
    files
        .into_iter()
        .filter_map(|f| {
            let code = strip_rust_comments(&fs::read_to_string(&f).ok()?);
            let prod = strip_cfg_test_items(&code);
            Some((rel_slash(&f, repo_root), prod))
        })
        .collect()
}

pub fn check_cargo_isolation(repo_root: &Path) -> Vec<String> {
    let (mut violations, apps_dir) = (Vec::new(), repo_root.join("apps"));
    if !apps_dir.exists() {
        return violations;
    }
    let mut manifests = Vec::new();
    for d in [apps_dir, repo_root.join("crates")] {
        if d.exists() {
            collect_cargo_tomls(&d, &mut manifests);
        }
    }
    let (mut graph, mut manifest_of) =
        (BTreeMap::<String, BTreeSet<String>>::new(), BTreeMap::new());
    for manifest in &manifests {
        let rel = rel_slash(manifest, repo_root);
        let Ok(content) = fs::read_to_string(manifest) else {
            continue;
        };
        let (pkg_name, deps) = parse_manifest_package_and_deps(&content);
        if rel.starts_with("apps/") {
            for dep in deps.iter().filter(|d| d.contains("gpui")) {
                violations.push(format!("{rel}: forbidden GPUI dependency `{dep}` (use official NSH native targets only)"));
            }
            for (i, raw) in content.lines().enumerate() {
                let l = raw.split('#').next().unwrap_or("").trim();
                if l.starts_with("gpui")
                    || l.contains("nsh-platform-gpui")
                    || l.contains("\"gpui\"")
                {
                    violations.push(format!("{rel}:{}: forbidden GPUI dependency (use official NSH native targets only)", i + 1));
                }
            }
        }
        if let Some(pkg) = pkg_name {
            graph.entry(pkg.clone()).or_default().extend(deps);
            manifest_of.insert(pkg, rel);
        }
    }
    let clients = ["oarchat", "oarchat-core", "oarchat-views", "oarchat-nshm"];
    let ops = ["oarchat-ops-console", "ops_console"];
    for (srcs, dsts, msg) in [
        (&ops[..], &clients[..], "ops console reaches client crate"),
        (&clients[..], &ops[..], "client crate reaches ops console"),
    ] {
        for &src in srcs.iter().filter(|s| graph.contains_key(**s)) {
            let mut paths = BTreeMap::from([(src.to_string(), vec![src.to_string()])]);
            let mut q = VecDeque::from([src.to_string()]);
            while let Some(cur) = q.pop_front() {
                let cur_path = paths[&cur].clone();
                for next in graph.get(&cur).into_iter().flatten() {
                    if !paths.contains_key(next) {
                        let mut p = cur_path.clone();
                        p.push(next.clone());
                        paths.insert(next.clone(), p);
                        q.push_back(next.clone());
                    }
                }
            }
            for &dst in dsts {
                if let Some(chain) = paths.get(dst) {
                    let loc = manifest_of.get(src).map_or(src, String::as_str);
                    violations.push(format!(
                        "{loc}: transitive dependency violation — {msg} via {}",
                        chain.join(" -> ")
                    ));
                }
            }
        }
    }
    violations
}

pub fn check_pure_rust_purity(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for dir in ["apps/oarchat", "apps/ops_console", "apps/crates"]
        .into_iter()
        .map(|s| repo_root.join(s))
    {
        if dir.exists() {
            scan_forbidden_extensions(&dir, repo_root, &mut violations);
        }
    }
    violations
}

pub fn check_no_hardcoded_colors(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let roots = CLIENT_SCAN_ROOTS
        .iter()
        .copied()
        .chain(["apps/ops_console/src", "crates/xtask/src"]);
    for (rel, code) in scan_prod_sources(repo_root, roots) {
        let mut hex: BTreeSet<usize> = find_hardcoded_hex_color_lines(&code).into_iter().collect();
        for (idx, line) in code.lines().enumerate() {
            let ln = idx + 1;
            if ["0x2563EB", "#2563EB", "#2563eb"]
                .iter()
                .any(|p| line.contains(p))
                || hex.remove(&ln)
                || contains_rgba_or_rgb_hex_call(line)
            {
                hex.insert(ln);
            }
        }
        for ln in hex {
            violations.push(format!("{rel}:{ln}: hardcoded color literal forbidden outside oarchat-theme (use TidePalette tokens)"));
        }
    }
    violations
}

pub fn check_i18n_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for (rel, code) in scan_prod_sources(repo_root, CLIENT_SCAN_ROOTS.iter().copied()) {
        let allow_cjk = rel.ends_with("/state.rs") || rel.ends_with("/avatar.rs");
        for (idx, line) in code.lines().enumerate() {
            let t = line.trim();
            if [
                "if is_zh",
                "if is_zh()",
                "if zh ",
                "if locale == Locale::Zh",
            ]
            .iter()
            .any(|p| t.contains(p))
                || contains_inline_locale_match(t)
            {
                violations.push(format!(
                    "{rel}:{}: inline locale branch forbidden (use oarchat-i18n)",
                    idx + 1
                ));
            }
            if !allow_cjk && line.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
                violations.push(format!(
                    "{rel}:{}: raw CJK literal forbidden in UI code (move to oarchat-i18n)",
                    idx + 1
                ));
            }
        }
    }
    violations
}

pub fn check_scroll_bounces_opt_out(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let roots = CLIENT_SCAN_ROOTS
        .iter()
        .copied()
        .chain(["apps/ops_console/src"]);
    for (rel, code) in scan_prod_sources(repo_root, roots) {
        violations.extend(find_scroll_bounces_violations(&rel, &code));
    }
    violations
}

pub fn check_scroll_axis_and_ergonomics_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let roots = [
        "apps/oarchat/src",
        "apps/crates/oarchat-views/src",
        "apps/crates/oarchat-ui/src",
    ];
    for (rel, code) in scan_prod_sources(repo_root, roots) {
        if rel == "apps/crates/oarchat-ui/src/scroll.rs" {
            continue;
        }
        violations.extend(find_scroll_axis_ergonomics_violations(&rel, &code));
    }
    violations
}

const SYNTHETIC_HOST_USERNAMES: &[&str] = &[
    "alice",
    "bob",
    "builder",
    "codespace",
    "demo",
    "example",
    "oarchat",
    "runner",
    "test",
    "ubuntu",
    "user",
    "vscode",
];

fn find_non_synthetic_host_paths(rel: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        for (prefix, sep) in [("/Users/", '/'), ("/home/", '/'), ("C:\\Users\\", '\\')] {
            let mut rest = line;
            while let Some(pos) = rest.find(prefix) {
                let after = &rest[pos + prefix.len()..];
                let user_len = after
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                    .count();
                if user_len > 0 {
                    let user = &after[..user_len];
                    let followed_by_sep = after.as_bytes().get(user_len) == Some(&(sep as u8));
                    let synthetic = SYNTHETIC_HOST_USERNAMES
                        .iter()
                        .any(|ok| ok.eq_ignore_ascii_case(user));
                    if followed_by_sep && !synthetic {
                        out.push(format!(
                            "{rel}:{}: non-synthetic host user path `{prefix}{user}` forbidden in open-source repository",
                            idx + 1
                        ));
                    }
                }
                rest = &rest[pos + prefix.len()..];
            }
        }
    }
    out
}

fn walk_repo_text_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name();
        let name_str = name.to_string_lossy();
        if p.is_dir() {
            if !matches!(
                name_str.as_ref(),
                ".git"
                    | "target"
                    | ".nsh"
                    | "node_modules"
                    | "dist"
                    | ".astro"
                    | ".wrangler"
                    | ".data"
                    | ".zcode"
                    | "__pycache__"
            ) {
                walk_repo_text_files(&p, out);
            }
        } else if !matches!(
            name_str.as_ref(),
            "Cargo.lock" | "package-lock.json" | ".env" | ".DS_Store"
        ) && p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
            matches!(
                ext,
                "rs" | "toml"
                    | "json"
                    | "md"
                    | "yml"
                    | "yaml"
                    | "sh"
                    | "ps1"
                    | "py"
                    | "ts"
                    | "js"
                    | "mjs"
                    | "astro"
                    | "css"
                    | "html"
                    | "sql"
                    | "svg"
            )
        }) {
            out.push(p);
        }
    }
}

pub fn check_opensource_privacy_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let scan_dirs = [
        "apps",
        "backend",
        "crates",
        "docs",
        "scripts",
        "deploy",
        "infra",
        "contracts",
        ".github",
    ];
    let mut files = Vec::new();
    for dir in scan_dirs
        .into_iter()
        .map(|d| repo_root.join(d))
        .filter(|p| p.is_dir())
    {
        walk_repo_text_files(&dir, &mut files);
    }
    for f in files {
        if let Ok(text) = fs::read_to_string(&f) {
            let rel = rel_slash(&f, repo_root);
            violations.extend(find_non_synthetic_host_paths(&rel, &text));
        }
    }
    for (dist_rel, rebuild_cmd) in [
        ("backend/assets/ops_console_dist", "make ops-build"),
        ("backend/assets/web_client_dist", "make web-build"),
    ] {
        let dist_dir = repo_root.join(dist_rel);
        if dist_dir.is_dir() {
            let mut stack = vec![dist_dir];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = fs::read_dir(dir) else {
                    continue;
                };
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().and_then(|s| s.to_str()) == Some("wasm")
                        && let Ok(bytes) = fs::read(&p)
                    {
                        let rel = rel_slash(&p, repo_root);
                        for needle in [
                            b"/Users/".as_slice(),
                            b"/home/".as_slice(),
                            b"C:\\Users\\".as_slice(),
                        ] {
                            if bytes.windows(needle.len()).any(|w| w == needle) {
                                violations.push(format!(
                                    "{rel}: embedded host path `{}` found in WASM artifact (rebuild via `{rebuild_cmd}`)",
                                    String::from_utf8_lossy(needle)
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    violations
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_string_or_char(code: &str, i: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    let c = *bytes.get(i)?;
    if let Some((plen, hashes)) = match_raw_string_start(bytes, i) {
        let mut j = i + plen;
        while j < bytes.len() {
            if raw_string_end(bytes, j, hashes) {
                return Some(j + 1 + hashes);
            }
            j += 1;
        }
        return Some(bytes.len());
    }
    if let Some(len) = match_char_or_byte_literal(code, i) {
        return Some(i + len);
    }
    if c == b'"' {
        let mut j = i + 1;
        let mut esc = false;
        while j < bytes.len() {
            let b = bytes[j];
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                return Some(j + 1);
            }
            j += 1;
        }
        return Some(bytes.len());
    }
    None
}

fn skip_balanced_group(code: &str, open_idx: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    let (open, close) = match *bytes.get(open_idx)? {
        b'(' => (b'(', b')'),
        b'{' => (b'{', b'}'),
        b'[' => (b'[', b']'),
        _ => return None,
    };
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < bytes.len() {
        if let Some(next) = skip_string_or_char(code, i) {
            i = next;
            continue;
        }
        let b = bytes[i];
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

#[derive(Default, Clone, Copy)]
struct ScrollMethodFlags {
    bounces_opt_out: bool,
    horizontal: bool,
    oarchat_vertical: bool,
    oarchat_horizontal: bool,
}

impl ScrollMethodFlags {
    fn merge(&mut self, other: Self) {
        self.bounces_opt_out |= other.bounces_opt_out;
        self.horizontal |= other.horizontal;
        self.oarchat_vertical |= other.oarchat_vertical;
        self.oarchat_horizontal |= other.oarchat_horizontal;
    }

    fn record_method(&mut self, method: &str, args_inner: &str) {
        if (method == "bounces" && args_inner == "false") || method == "on_refresh" {
            self.bounces_opt_out = true;
        }
        if method == "horizontal" && args_inner.is_empty() {
            self.horizontal = true;
        }
        if method == "oarchat_vertical_scroll" {
            self.oarchat_vertical = true;
        }
        if method == "oarchat_horizontal_scroll" {
            self.oarchat_horizontal = true;
        }
    }
}

fn scan_method_chain_flags(code: &str, start: usize) -> (ScrollMethodFlags, usize) {
    let bytes = code.as_bytes();
    let mut i = start;
    let mut flags = ScrollMethodFlags::default();
    loop {
        let dot = skip_ws(bytes, i);
        if bytes.get(dot) != Some(&b'.') {
            break;
        }
        let m_start = skip_ws(bytes, dot + 1);
        let mut m_end = m_start;
        while m_end < bytes.len() && is_ident_byte(bytes[m_end]) {
            m_end += 1;
        }
        if m_end == m_start {
            break;
        }
        let method = &code[m_start..m_end];
        let mut after_method = skip_ws(bytes, m_end);
        // Skip optional turbofish `::<...>` before `(`.
        if bytes.get(after_method..after_method + 3) == Some(b"::<") {
            let mut depth = 0usize;
            let mut k = after_method + 2;
            while k < bytes.len() {
                if bytes[k] == b'<' {
                    depth += 1;
                } else if bytes[k] == b'>' {
                    depth -= 1;
                    if depth == 0 {
                        after_method = skip_ws(bytes, k + 1);
                        break;
                    }
                }
                k += 1;
            }
        }
        if bytes.get(after_method) == Some(&b'(') {
            let Some(after_args) = skip_balanced_group(code, after_method) else {
                break;
            };
            let args_inner = code[after_method + 1..after_args - 1].trim();
            flags.record_method(method, args_inner);
            i = after_args;
        } else {
            i = m_end;
        }
    }
    (flags, i)
}

/// If the expression starting at `call_idx` is directly assigned via
/// `let [mut] <ident> [: Type] = scroll(...)` or `<ident> = scroll(...)`,
/// returns `<ident>`.
fn bound_ident_before(code: &str, call_idx: usize) -> Option<&str> {
    let prefix = code[..call_idx].trim_end();
    let before_eq = prefix.strip_suffix('=')?;
    if before_eq.ends_with(['=', '!', '<', '>']) {
        return None;
    }
    let stmt_start = before_eq.rfind([';', '{', '}']).map_or(0, |pos| pos + 1);
    let stmt = before_eq[stmt_start..].trim();
    if let Some(after_let) = stmt
        .strip_prefix("let")
        .filter(|rest| rest.starts_with(char::is_whitespace))
    {
        let after_let = after_let.trim_start();
        let after_mut = after_let
            .strip_prefix("mut")
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .map(str::trim_start)
            .unwrap_or(after_let);
        let ident_len = after_mut.bytes().take_while(|&b| is_ident_byte(b)).count();
        let ident = &after_mut[..ident_len];
        if ident.is_empty()
            || !ident
                .as_bytes()
                .first()
                .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_')
        {
            return None;
        }
        let rest = after_mut[ident_len..].trim_start();
        if rest.is_empty() || (rest.starts_with(':') && !rest.starts_with("::")) {
            return Some(ident);
        }
        return None;
    }
    if !stmt.is_empty()
        && stmt
            .as_bytes()
            .first()
            .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_')
        && stmt.bytes().all(is_ident_byte)
    {
        return Some(stmt);
    }
    None
}

/// Collects top-level `st!(<expr>; m1, m2(...), ...)` method flags for an expression.
fn st_macro_flags(code: &str, expr_start: usize, after_expr: usize) -> ScrollMethodFlags {
    let mut flags = ScrollMethodFlags::default();
    let bytes = code.as_bytes();
    let before = code[..expr_start].trim_end();
    if !before.ends_with('(') {
        return flags;
    }
    let open_paren = before.len() - 1;
    let before_paren = before[..open_paren].trim_end();
    if !before_paren.ends_with("st!")
        || before_paren
            .as_bytes()
            .get(before_paren.len().saturating_sub(4))
            .is_some_and(|&b| is_ident_byte(b))
    {
        return flags;
    }
    let semi = skip_ws(bytes, after_expr);
    if bytes.get(semi) != Some(&b';') {
        return flags;
    }
    let Some(close_end) = skip_balanced_group(code, open_paren) else {
        return flags;
    };
    let limit = close_end.saturating_sub(1);
    let mut k = semi + 1;
    while k < limit {
        k = skip_ws(bytes, k);
        if k >= limit {
            break;
        }
        let m_start = k;
        while k < limit && is_ident_byte(bytes[k]) {
            k += 1;
        }
        let method = &code[m_start..k];
        k = skip_ws(bytes, k);
        if k < limit && bytes[k] == b'(' {
            let Some(after_args) = skip_balanced_group(code, k) else {
                break;
            };
            let args_inner = code[k + 1..after_args - 1].trim();
            flags.record_method(method, args_inner);
            k = after_args;
        } else {
            flags.record_method(method, "");
        }
        while k < limit {
            if let Some(next) = skip_string_or_char(code, k) {
                k = next;
                continue;
            }
            if matches!(bytes[k], b'(' | b'{' | b'[') {
                let Some(next) = skip_balanced_group(code, k) else {
                    return flags;
                };
                k = next;
                continue;
            }
            if bytes[k] == b',' {
                k += 1;
                break;
            }
            k += 1;
        }
    }
    flags
}

/// Collects method flags across subsequent statements in the same enclosing brace
/// block for a direct chain rooted at `<ident>.` or `st!(<ident>; ...)`.
fn bound_ident_flags_in_block(code: &str, start: usize, ident: &str) -> ScrollMethodFlags {
    let mut flags = ScrollMethodFlags::default();
    let bytes = code.as_bytes();
    let mut i = start;
    let mut brace_depth = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_string_or_char(code, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'{' => {
                brace_depth += 1;
                i += 1;
                continue;
            }
            b'}' => {
                if brace_depth == 0 {
                    return flags;
                }
                brace_depth -= 1;
                i += 1;
                continue;
            }
            _ => {}
        }
        if brace_depth == 0 && is_ident_byte(bytes[i]) {
            let tok_start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let tok = &code[tok_start..i];
            let preceded_by_dot = tok_start > 0
                && code[..tok_start]
                    .trim_end()
                    .as_bytes()
                    .last()
                    .is_some_and(|&b| b == b'.');
            if tok == ident && !preceded_by_dot {
                let after = skip_ws(bytes, i);
                if bytes.get(after) == Some(&b'.') {
                    let (chain_f, end) = scan_method_chain_flags(code, after);
                    flags.merge(chain_f);
                    flags.merge(st_macro_flags(code, tok_start, end));
                    i = end;
                    continue;
                }
                flags.merge(st_macro_flags(code, tok_start, i));
                // Check if `let [mut] <ident> = <rhs>` or `<ident> = <rhs>` shadows `<ident>`
                // with an unrelated expression.
                if bytes.get(after) == Some(&b'=') && bytes.get(after + 1) != Some(&b'=') {
                    let rhs = skip_ws(bytes, after + 1);
                    let rhs_starts_with_ident = code[rhs..].starts_with(ident)
                        && code
                            .as_bytes()
                            .get(rhs + ident.len())
                            .is_none_or(|&b| !is_ident_byte(b));
                    let rhs_st_wraps_ident = code[rhs..].strip_prefix("st!(").is_some_and(|rest| {
                        let rest = rest.trim_start();
                        rest.starts_with(ident)
                            && rest
                                .as_bytes()
                                .get(ident.len())
                                .is_none_or(|&b| !is_ident_byte(b))
                    });
                    if !rhs_starts_with_ident && !rhs_st_wraps_ident {
                        return flags;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    flags
}

fn collect_scroll_or_list_flags(
    code: &str,
    tok_start: usize,
    after_call: usize,
) -> ScrollMethodFlags {
    let (mut flags, chain_end) = scan_method_chain_flags(code, after_call);
    flags.merge(st_macro_flags(code, tok_start, chain_end));
    if let Some(id) = bound_ident_before(code, tok_start) {
        flags.merge(bound_ident_flags_in_block(code, chain_end, id));
    }
    flags
}

fn find_scroll_bounces_violations(rel: &str, code: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let bytes = code.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_string_or_char(code, i) {
            i = next;
            continue;
        }
        if is_ident_byte(bytes[i]) {
            let tok_start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let tok = &code[tok_start..i];
            if matches!(tok, "scroll" | "list") && bytes.get(i) == Some(&b'(') {
                let is_method_or_fn = (tok_start > 0 && bytes[tok_start - 1] == b'.') || {
                    let before = code[..tok_start].trim_end();
                    before.ends_with("fn")
                        && before
                            .as_bytes()
                            .get(before.len().saturating_sub(3))
                            .is_none_or(|&b| !is_ident_byte(b))
                };
                if is_method_or_fn {
                    continue;
                }
                let Some(after_call) = skip_balanced_group(code, i) else {
                    continue;
                };
                let flags = collect_scroll_or_list_flags(code, tok_start, after_call);
                if !flags.bounces_opt_out {
                    let ln = code[..tok_start].bytes().filter(|&b| b == b'\n').count() + 1;
                    let kind = if tok == "scroll" {
                        "scroll()"
                    } else {
                        "list()"
                    };
                    violations.push(format!(
                        "{rel}:{ln}: {kind} must set `.bounces(false)` (unless using pull-to-refresh `on_refresh`) so iOS UIScrollView does not rubber-band non-overflowing screens"
                    ));
                }
            }
            continue;
        }
        i += 1;
    }
    violations
}

fn find_scroll_axis_ergonomics_violations(rel: &str, code: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let bytes = code.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_string_or_char(code, i) {
            i = next;
            continue;
        }
        if is_ident_byte(bytes[i]) {
            let tok_start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let tok = &code[tok_start..i];
            if tok == "scroll" && bytes.get(i) == Some(&b'(') {
                let is_method_or_fn = (tok_start > 0 && bytes[tok_start - 1] == b'.') || {
                    let before = code[..tok_start].trim_end();
                    before.ends_with("fn")
                        && before
                            .as_bytes()
                            .get(before.len().saturating_sub(3))
                            .is_none_or(|&b| !is_ident_byte(b))
                };
                if is_method_or_fn {
                    continue;
                }
                let Some(after_call) = skip_balanced_group(code, i) else {
                    continue;
                };
                let flags = collect_scroll_or_list_flags(code, tok_start, after_call);
                let ln = code[..tok_start].bytes().filter(|&b| b == b'\n').count() + 1;
                if flags.oarchat_horizontal && !flags.horizontal {
                    violations.push(format!(
                        "{rel}:{ln}: `scroll()` calls `.oarchat_horizontal_scroll()` without `.horizontal()` (NSH defaults to vertical scrolling and ignores horizontal pan/wheel)"
                    ));
                } else if flags.horizontal && !flags.oarchat_horizontal {
                    violations.push(format!(
                        "{rel}:{ln}: `scroll().horizontal()` must chain `.oarchat_horizontal_scroll()` so desktop wheel conversion, smooth wheel, and `scrolls_to_top(false)` stay uniform"
                    ));
                } else if !flags.oarchat_vertical && !flags.oarchat_horizontal {
                    violations.push(format!(
                        "{rel}:{ln}: `scroll()` must chain `.oarchat_vertical_scroll(...)` or `.oarchat_horizontal_scroll()` for consistent desktop wheel and iOS scrollsToTop behavior"
                    ));
                }
            }
            continue;
        }
        i += 1;
    }
    violations
}

fn contains_inline_locale_match(line: &str) -> bool {
    line.find("match ").is_some_and(|i| {
        line[i + 6..]
            .split('{')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("locale")
    })
}

fn contains_rgba_or_rgb_hex_call(line: &str) -> bool {
    ["rgba(0x", "rgb(0x", "rgba( 0x", "rgb( 0x"]
        .iter()
        .any(|p| line.contains(p))
        || ["rgba(", "rgb("].iter().any(|p| {
            line.find(p).is_some_and(|i| {
                line[i + p.len()..]
                    .trim_start()
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_digit)
            })
        })
}

fn find_hardcoded_hex_color_lines(code: &str) -> Vec<usize> {
    enum Mode {
        Normal,
        Str(bool),
        Raw(usize),
    }
    let (b, mut mode, mut line, mut out, mut i) =
        (code.as_bytes(), Mode::Normal, 1usize, Vec::new(), 0);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
        }
        match mode {
            Mode::Normal => {
                if let Some((plen, hashes)) = match_raw_string_start(b, i) {
                    mode = Mode::Raw(hashes);
                    i += plen;
                    continue;
                } else if let Some(len) = match_char_or_byte_literal(code, i) {
                    i += len;
                    continue;
                } else if c == b'"' {
                    mode = Mode::Str(false);
                }
            }
            Mode::Str(true) => mode = Mode::Str(false),
            Mode::Str(false) if c == b'\\' => mode = Mode::Str(true),
            Mode::Str(false) if c == b'"' => mode = Mode::Normal,
            Mode::Raw(hashes) if raw_string_end(b, i, hashes) => {
                mode = Mode::Normal;
                i += 1 + hashes;
                continue;
            }
            Mode::Str(false) | Mode::Raw(_)
                if c == b'#' && (i == 0 || !is_ident_byte(b[i - 1])) =>
            {
                let len = b[i + 1..]
                    .iter()
                    .take_while(|x| x.is_ascii_hexdigit())
                    .count();
                if matches!(len, 3 | 4 | 6 | 8)
                    && b.get(i + 1 + len).is_none_or(|&nx| !is_ident_byte(nx))
                    && out.last() != Some(&line)
                {
                    out.push(line);
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

#[cfg(test)]
fn contains_hex_color_literal(line: &str) -> bool {
    !find_hardcoded_hex_color_lines(line).is_empty()
}

fn scan_forbidden_extensions(dir: &Path, repo_root: &Path, violations: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if matches!(name_str.as_ref(), "target" | ".nsh" | "dist") {
                continue;
            }
            scan_forbidden_extensions(&path, repo_root, violations);
        } else if let Some(ext) = path.extension().and_then(|s| s.to_str())
            && matches!(ext, "tsx" | "jsx" | "ts" | "js" | "mjs" | "cjs")
        {
            let rel = path
                .strip_prefix(repo_root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            violations.push(format!(
                "{rel}: forbidden JS/TS/TSX source in 100% Pure Rust NSH crate"
            ));
        }
    }
}

fn collect_cargo_tomls(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if matches!(
                name_str.as_ref(),
                "target" | ".nsh" | "node_modules" | "dist"
            ) {
                continue;
            }
            collect_cargo_tomls(&path, out);
        } else if name_str == "Cargo.toml" {
            out.push(path);
        }
    }
}

const LOCKED_MIGRATION_COUNT: usize = 88;
const LOCKED_MIGRATIONS_FNV1A64: u64 = 0xfbf2_ece4_ebbc_a612;

fn fnv1a64_step(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn check_protocol_wasm_and_server_isolation(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let manifest_path = repo_root.join("crates/oarchat-protocol/Cargo.toml");
    let Ok(raw) = fs::read_to_string(&manifest_path) else {
        return vec!["crates/oarchat-protocol/Cargo.toml: missing manifest".into()];
    };
    let (_, deps) = parse_manifest_package_and_deps(&raw);
    for forbidden in [
        "axum",
        "tokio",
        "sqlx",
        "hyper",
        "tower",
        "tower-http",
        "reqwest",
        "rusqlite",
        "nsh",
        "nsh-core",
        "nsh-base",
    ] {
        if deps.contains(forbidden) {
            violations.push(format!(
                "crates/oarchat-protocol/Cargo.toml: forbidden server/runtime dependency `{forbidden}` (must stay wasm32-clean DTO crate)"
            ));
        }
    }
    let compact: String = raw
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    if !compact.contains("target_arch = \"wasm32\"")
        || !compact.contains("\"wasmbind\"")
        || !compact.contains("\"js\"")
    {
        violations.push(
            "crates/oarchat-protocol/Cargo.toml: must preserve wasm32 `chrono/wasmbind` and `uuid/js` target dependencies".into(),
        );
    }
    violations
}

pub fn check_sql_migrations_dir(
    mig_dir: &Path,
    locked_count: usize,
    expected_locked_fnv: u64,
) -> Vec<String> {
    let mut violations = Vec::new();
    let Ok(entries) = fs::read_dir(mig_dir) else {
        return vec![format!(
            "{}: missing migrations directory",
            mig_dir.display()
        )];
    };
    let mut sql_files: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("sql"))
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_string();
            Some((name, p))
        })
        .collect();
    sql_files.sort_by(|a, b| a.0.cmp(&b.0));

    if sql_files.len() < locked_count {
        violations.push(format!(
            "backend/migrations: expected at least {locked_count} committed SQL migrations, found {}",
            sql_files.len()
        ));
    }

    let mut agg = 0xcbf2_9ce4_8422_2325u64;
    for (idx, (name, path)) in sql_files.iter().enumerate() {
        let expected_num = idx + 1;
        let expected_prefix = format!("{expected_num:04}_");
        if !name.starts_with(&expected_prefix) {
            violations.push(format!(
                "backend/migrations/{name}: expected sequential prefix {:04}_ (never delete, reorder, or duplicate migration numbers)",
                expected_num
            ));
        }
        if expected_num <= locked_count
            && let Ok(bytes) = fs::read(path)
        {
            let mut norm = Vec::with_capacity(bytes.len());
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    norm.push(b'\n');
                    i += 2;
                } else {
                    norm.push(bytes[i]);
                    i += 1;
                }
            }
            let mut fh = 0xcbf2_9ce4_8422_2325u64;
            fh = fnv1a64_step(fh, name.as_bytes());
            fh = fnv1a64_step(fh, &[0u8]);
            fh = fnv1a64_step(fh, &norm);
            agg = fnv1a64_step(agg, &fh.to_le_bytes());
        }
    }

    if locked_count > 0 && sql_files.len() >= locked_count && agg != expected_locked_fnv {
        violations.push(format!(
            "backend/migrations: committed SQL migration checksum mismatch (expected 0x{expected_locked_fnv:016x}, got 0x{agg:016x}) — never edit committed migrations; append a new sequential migration instead"
        ));
    }
    violations
}

pub fn check_immutable_sql_migrations(repo_root: &Path) -> Vec<String> {
    check_sql_migrations_dir(
        &repo_root.join("backend/migrations"),
        LOCKED_MIGRATION_COUNT,
        LOCKED_MIGRATIONS_FNV1A64,
    )
}

fn is_strict_snake_case(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_lowercase()
        && !s.contains("__")
        && !s.ends_with('_')
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

fn find_backend_prod_code_violations(rel: &str, code: &str) -> Vec<String> {
    let mut violations = Vec::new();
    for (idx, line) in code.lines().enumerate() {
        let ln = idx + 1;
        if line.contains("reqwest::Client::new(") || line.contains("reqwest::get(") {
            violations.push(format!(
                "{rel}:{ln}: raw `reqwest::Client::new()` / `reqwest::get()` forbidden in production backend code (use `reqwest::Client::builder()` with redirect/SSRF guard via `backend/src/net_guard.rs`)"
            ));
        }
        for ctor in [
            "ApiError::bad_request(",
            "ApiError::conflict(",
            "ApiError::forbidden(",
            "ApiError::unauthorized(",
            "ApiError::gone(",
            "ApiError::service_unavailable(",
        ] {
            let mut rest = line;
            while let Some(pos) = rest.find(ctor) {
                let after = rest[pos + ctor.len()..].trim_start();
                if let Some(stripped) = after.strip_prefix('"')
                    && let Some((code_lit, _)) = stripped.split_once('"')
                    && !is_strict_snake_case(code_lit)
                {
                    violations.push(format!(
                        "{rel}:{ln}: ApiError code `{code_lit}` must be strict snake_case"
                    ));
                }
                rest = &rest[pos + ctor.len()..];
            }
        }
    }
    violations
}

fn has_raw_password_cli_flag(line: &str) -> bool {
    let mut rest = line;
    while let Some(pos) = rest.find("--password") {
        let after = &rest[pos + "--password".len()..];
        let next = after.as_bytes().first().copied();
        if matches!(next, None | Some(b' ' | b'\t' | b'=')) {
            return true;
        }
        rest = after;
    }
    false
}

fn find_create_admin_password_arg_violations(rel: &str, text: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        if !line.contains("--create-admin") {
            continue;
        }
        let mut cursor = idx;
        while cursor < lines.len() && cursor <= idx + 8 {
            let cur = lines[cursor];
            let trimmed = cur.trim();
            if cursor > idx && (trimmed.is_empty() || trimmed.starts_with("```")) {
                break;
            }
            if has_raw_password_cli_flag(cur) {
                violations.push(format!(
                    "{rel}:{}: `--create-admin` snippet must not pass `--password` on the command line (use `--password-stdin` or `ADMIN_BOOTSTRAP_PASSWORD`)",
                    cursor + 1
                ));
                break;
            }
            if cursor > idx && !lines[cursor - 1].trim_end().ends_with('\\') {
                break;
            }
            cursor += 1;
        }
    }
    violations
}

fn find_ci_guards_filter_violations(ci_yml: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let mut in_guards = false;
    let mut guards_indent = 0usize;
    let mut saw_guards = false;
    let mut saw_apps_glob = false;
    for (idx, line) in ci_yml.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if !in_guards {
            if trimmed == "guards:" {
                in_guards = true;
                saw_guards = true;
                guards_indent = indent;
            }
            continue;
        }
        if indent <= guards_indent {
            break;
        }
        if trimmed.contains("!apps/site/**") {
            violations.push(format!(
                ".github/workflows/ci.yml:{}: `guards` paths-filter must never exclude `!apps/site/**` (design-guard inspects site files)",
                idx + 1
            ));
        }
        if trimmed.contains("'apps/**'")
            || trimmed.contains("\"apps/**\"")
            || trimmed == "- apps/**"
        {
            saw_apps_glob = true;
        }
    }
    if !saw_guards || !saw_apps_glob {
        violations.push(
            ".github/workflows/ci.yml: `guards` paths-filter must exist and include `apps/**`"
                .into(),
        );
    }
    violations
}

pub fn check_deploy_and_ci_security_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let mut files = Vec::new();
    for dir in ["deploy", "apps/site", "docs"]
        .into_iter()
        .map(|d| repo_root.join(d))
        .filter(|p| p.is_dir())
    {
        walk_repo_text_files(&dir, &mut files);
    }
    for f in files {
        if let Ok(text) = fs::read_to_string(&f) {
            let rel = rel_slash(&f, repo_root);
            violations.extend(find_create_admin_password_arg_violations(&rel, &text));
        }
    }
    let ci_path = repo_root.join(".github/workflows/ci.yml");
    match fs::read_to_string(&ci_path) {
        Ok(ci_yml) => violations.extend(find_ci_guards_filter_violations(&ci_yml)),
        Err(_) => violations.push(".github/workflows/ci.yml: missing CI workflow".into()),
    }
    violations
}

pub fn check_backend_security_and_error_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for (rel, code) in
        scan_prod_sources(repo_root, ["backend/src", "crates/oarchat-push-relay/src"])
    {
        if rel == "backend/src/integration_tests.rs" {
            continue;
        }
        violations.extend(find_backend_prod_code_violations(&rel, &code));
    }

    // Verify every `/ops/v1/*` route in `backend/src/ops_web.rs` enforces `require_operator`
    // (except the 3 pre-auth bootstrap/login endpoints).
    let ops_path = repo_root.join("backend/src/ops_web.rs");
    if let Ok(ops_raw) = fs::read_to_string(&ops_path) {
        let ops_prod = strip_cfg_test_items(&strip_rust_comments(&ops_raw));
        let public_ops_routes = [
            "/ops/v1/auth/bootstrap-status",
            "/ops/v1/auth/setup-dev",
            "/ops/v1/auth/login",
        ];
        let mut search = ops_prod.as_str();
        while let Some(q_pos) = search.find("\"/ops/v1/") {
            let after_q = &search[q_pos + 1..];
            if let Some(end_q) = after_q.find('"') {
                let route_path = &after_q[..end_q];
                let tail = after_q[end_q + 1..].trim_start();
                if let Some(arrow_rest) = tail.strip_prefix("=>") {
                    // Extract the full handler chain for this route (up to the next `,`, `;`, or `}`)
                    // so chained `.post(...)` / `.patch(...)` / `.delete(...)` handlers are audited too.
                    let chain_end = arrow_rest
                        .find(|c| matches!(c, ',' | ';' | '}'))
                        .unwrap_or(arrow_rest.len());
                    let mut chain = arrow_rest[..chain_end].trim();
                    while !chain.is_empty() {
                        chain = chain.trim_start_matches(|c: char| c.is_whitespace() || c == '.');
                        let mut matched_verb = false;
                        for verb in ["get(", "post(", "put(", "patch(", "delete("] {
                            if let Some(inner) = chain.strip_prefix(verb)
                                && let Some(close_p) = inner.find(')')
                            {
                                matched_verb = true;
                                let handler = inner[..close_p].trim();
                                if !public_ops_routes.contains(&route_path) {
                                    let guarded_by_macro =
                                        ["ops_ep!", "ops_auth_ep!"].iter().any(|m| {
                                            let mut s = ops_prod.as_str();
                                            while let Some(mp) = s.find(m) {
                                                let body = s[mp + m.len()..].trim_start();
                                                let body = body
                                                    .strip_prefix('{')
                                                    .or_else(|| body.strip_prefix('('))
                                                    .unwrap_or("")
                                                    .trim_start();
                                                if body.starts_with(handler)
                                                    && body
                                                        .as_bytes()
                                                        .get(handler.len())
                                                        .is_some_and(|b| {
                                                            b.is_ascii_whitespace() || *b == b'('
                                                        })
                                                {
                                                    return true;
                                                }
                                                s = &s[mp + m.len()..];
                                            }
                                            false
                                        });
                                    let guarded_by_fn = !guarded_by_macro && {
                                        let needle = format!("async fn {handler}");
                                        ops_prod.find(&needle).is_some_and(|fp| {
                                            let mut snippet_end = (fp + 480).min(ops_prod.len());
                                            while snippet_end > fp
                                                && !ops_prod.is_char_boundary(snippet_end)
                                            {
                                                snippet_end -= 1;
                                            }
                                            ops_prod[fp..snippet_end].contains("require_operator(")
                                        })
                                    };
                                    if !guarded_by_macro && !guarded_by_fn {
                                        violations.push(format!(
                                            "backend/src/ops_web.rs: route `{route_path}` -> `{handler}` missing `require_operator` guard"
                                        ));
                                    }
                                }
                                chain = &inner[close_p + 1..];
                                break;
                            }
                        }
                        if !matched_verb {
                            // Skip intermediate non-verb method calls such as `.layer(...)`
                            // or `.route_layer(...)` so chained verbs after them are still audited.
                            let ident_len = chain
                                .bytes()
                                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                                .count();
                            if ident_len > 0 && chain.as_bytes().get(ident_len) == Some(&b'(') {
                                let mut depth = 0usize;
                                let mut in_str = false;
                                let mut escape = false;
                                let mut end_idx = None;
                                for (idx, b) in chain.bytes().enumerate().skip(ident_len) {
                                    if in_str {
                                        if escape {
                                            escape = false;
                                        } else if b == b'\\' {
                                            escape = true;
                                        } else if b == b'"' {
                                            in_str = false;
                                        }
                                        continue;
                                    }
                                    match b {
                                        b'"' => in_str = true,
                                        b'(' => depth += 1,
                                        b')' => {
                                            depth -= 1;
                                            if depth == 0 {
                                                end_idx = Some(idx);
                                                break;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                if let Some(close_p) = end_idx {
                                    chain = &chain[close_p + 1..];
                                    continue;
                                }
                            }
                            break;
                        }
                    }
                }
            }
            search = &search[q_pos + 9..];
        }
    }

    // Verify Zero-Peek opt-in `export_dm_consent` defaults strictly to false / `'true'::jsonb`.
    if let Ok(exports_src) = fs::read_to_string(repo_root.join("backend/src/exports.rs"))
        && !exports_src.contains("export_dm_consent') = 'true'::jsonb")
    {
        violations.push(
            "backend/src/exports.rs: missing strict opt-in `export_dm_consent = 'true'::jsonb` SQL guard".into(),
        );
    }
    if let Ok(prefs_src) = fs::read_to_string(repo_root.join("backend/src/preferences.rs"))
        && !prefs_src.contains("pub fn export_dm_consent(")
    {
        violations
            .push("backend/src/preferences.rs: missing `export_dm_consent` opt-in accessor".into());
    }

    violations
}

fn find_oarchat_ui_primitive_hygiene_violations(rel: &str, code: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let is_controls = rel == "apps/crates/oarchat-ui/src/controls.rs";
    let is_dialog = rel == "apps/crates/oarchat-ui/src/dialog.rs";

    if !is_controls {
        for (idx, line) in code.lines().enumerate() {
            let ln = idx + 1;
            if line.contains("ui_divider(") {
                violations.push(format!(
                    "{rel}:{ln}: `ui_divider()` forbidden inside `oarchat-ui` primitives outside `controls.rs` (build section hierarchy via `4px` inner / `16-24px` outer proximity spacing)"
                ));
            }
            if line.contains("DangerSoft =>") {
                violations.push(format!(
                    "{rel}:{ln}: custom `OarChatButtonVariant` palette match forbidden outside `controls.rs` (reuse `oarchat_button` or `oarchat_action_button`)"
                ));
            }
        }
    }

    if !is_dialog {
        let mounts_modal = [
            "oarchat_confirm_dialog(",
            "oarchat_dialog(",
            "oarchat_dialog_dismissible(",
            "oarchat_rich_dialog(",
            "oarchat_rich_dialog_reactive(",
        ]
        .iter()
        .any(|m| code.contains(m));
        if mounts_modal && !code.contains("overlay(") {
            violations.push(format!(
                "{rel}: `oarchat-ui` component invokes a centered modal dialog without `overlay()` portal (inline mounting clips the `.inset_0()` backdrop scrim)"
            ));
        }
    }

    violations
}

pub fn check_ui_list_and_typography_hygiene(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    let roots = CLIENT_SCAN_ROOTS
        .iter()
        .copied()
        .chain(["apps/ops_console/src"]);
    for (rel, code) in scan_prod_sources(repo_root, roots) {
        if rel.starts_with("apps/crates/oarchat-ui/src/") {
            violations.extend(find_oarchat_ui_primitive_hygiene_violations(&rel, &code));
        }
        for (idx, line) in code.lines().enumerate() {
            if line.contains(".inverted(true)") || line.contains("inverted: true") {
                violations.push(format!(
                    "{rel}:{}: `inverted: true` / `.inverted(true)` forbidden on NSH lists (use forward virtualized `list` + `.follow_end(...)`)",
                    idx + 1
                ));
            }
        }
    }

    // Enforce NBSP (`\u{00A0}`) in `format_bytes` so units never orphan across line wraps.
    let fmt_path = repo_root.join("apps/crates/oarchat-i18n/src/formatters.rs");
    if let Ok(fmt_src) = fs::read_to_string(&fmt_path) {
        let prod = strip_cfg_test_items(&strip_rust_comments(&fmt_src));
        for bad_unit in ["} B\"", "} KB\"", "} MB\"", "} GB\"", "} TB\""] {
            if prod.contains(bad_unit) {
                violations.push(format!(
                    "apps/crates/oarchat-i18n/src/formatters.rs: ASCII space before byte unit `{bad_unit}` forbidden (use `\\u{{00A0}}` NBSP)"
                ));
            }
        }
        if !prod.contains("\\u{00A0}MB") {
            violations.push(
                "apps/crates/oarchat-i18n/src/formatters.rs: `format_bytes` must join values and units with `\\u{00A0}`".into(),
            );
        }
    }

    // Enforce Zero-Framework Astro SSG (`astro` sole dependency) & web typography invariants.
    let site_pkg_path = repo_root.join("apps/site/package.json");
    if let Ok(pkg_raw) = fs::read_to_string(&site_pkg_path) {
        for forbidden_fw in [
            "\"react\"",
            "\"react-dom\"",
            "\"vue\"",
            "\"svelte\"",
            "\"solid-js\"",
            "\"preact\"",
            "\"@astrojs/react\"",
            "\"@astrojs/vue\"",
            "\"@astrojs/svelte\"",
        ] {
            if pkg_raw.contains(forbidden_fw) {
                violations.push(format!(
                    "apps/site/package.json: forbidden UI framework {forbidden_fw} (keep `astro` as the sole zero-framework SSG dependency)"
                ));
            }
        }
        if !pkg_raw.contains("\"astro\"") {
            violations.push("apps/site/package.json: missing `astro` dependency".into());
        }
    }

    let site_src_dir = repo_root.join("apps/site/src");
    if site_src_dir.is_dir() {
        let mut site_files = Vec::new();
        walk_repo_text_files(&site_src_dir, &mut site_files);
        for f in site_files {
            if let Ok(txt) = fs::read_to_string(&f) {
                let rel = rel_slash(&f, repo_root);
                for (idx, line) in txt.lines().enumerate() {
                    let lower = line.to_ascii_lowercase();
                    if lower.contains("text-align: justify") || lower.contains("text-align:justify")
                    {
                        violations.push(format!(
                            "{rel}:{}: `text-align: justify` forbidden in responsive web prose",
                            idx + 1
                        ));
                    }
                }
            }
        }
    }

    let css_path = repo_root.join("apps/site/src/styles/quiet-precision.css");
    if let Ok(css) = fs::read_to_string(&css_path) {
        for token in [
            "'Inter Fallback'",
            "size-adjust:",
            "ascent-override:",
            "descent-override:",
            "--measure-prose: 65ch",
            "--measure-cjk: 40ic",
            "text-autospace: normal",
            "text-wrap: balance",
            "text-wrap: pretty",
            "0.88em",
        ] {
            if !css.contains(token) {
                violations.push(format!(
                    "apps/site/src/styles/quiet-precision.css: missing required typography token/rule `{token}`"
                ));
            }
        }
    }

    for kind in ["verify", "reset", "invite", "oauth", "magic-link", "sso"] {
        let page = repo_root.join(format!("apps/site/src/pages/{kind}.astro"));
        match fs::read_to_string(&page) {
            Ok(src) if src.contains("<AuthHandoffView") => {}
            _ => violations.push(format!(
                "apps/site/src/pages/{kind}.astro: must delegate exclusively to `<AuthHandoffView` (noindex, tracker-free)"
            )),
        }
    }

    violations
}

fn decode_base64_standard_len(s: &str) -> Option<usize> {
    let bytes = s.trim().as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut pad = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'=' {
            if idx < bytes.len() - 2 || (idx == bytes.len() - 2 && bytes[bytes.len() - 1] != b'=') {
                return None;
            }
            pad += 1;
        } else if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
            return None;
        }
    }
    Some((bytes.len() / 4) * 3 - pad)
}

fn read_png_ihdr_dimensions(path: &Path) -> Option<(u32, u32)> {
    let b = fs::read(path).ok()?;
    if b.len() < 24 || &b[0..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
    let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
    Some((w, h))
}

fn extract_json_string_field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let after = json[pos + needle.len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    let inner = after.strip_prefix('"')?;
    Some(inner.split_once('"')?.0)
}

pub fn check_release_packaging_and_artwork_invariants(repo_root: &Path) -> Vec<String> {
    let mut violations = Vec::new();

    // 1. `apps/oarchat/nsh.json` version, app ID, 32-byte Ed25519 updater key, minSize >= 520x520, zero app-sandbox.
    let nsh_json_path = repo_root.join("apps/oarchat/nsh.json");
    let mut current_version = None;
    if let Ok(nsh_raw) = fs::read_to_string(&nsh_json_path) {
        if extract_json_string_field(&nsh_raw, "id") != Some("com.omachat.omachatApp") {
            violations
                .push("apps/oarchat/nsh.json: `id` must remain `com.omachat.omachatApp`".into());
        }
        current_version = extract_json_string_field(&nsh_raw, "version").map(str::to_string);
        match extract_json_string_field(&nsh_raw, "publicKey").and_then(decode_base64_standard_len)
        {
            Some(32) => {}
            other => violations.push(format!(
                "apps/oarchat/nsh.json: `updater.publicKey` must decode to 32-byte Ed25519 key (got {other:?})"
            )),
        }
        if !nsh_raw.contains("\"minSize\": { \"width\": 520, \"height\": 520 }") {
            violations.push(
                "apps/oarchat/nsh.json: `window.minSize` must remain `{ \"width\": 520, \"height\": 520 }`".into(),
            );
        }
        if nsh_raw.contains("com.apple.security.app-sandbox") {
            violations.push(
                "apps/oarchat/nsh.json: macOS Developer ID builds must never enable `com.apple.security.app-sandbox`".into(),
            );
        }
    } else {
        violations.push("apps/oarchat/nsh.json: missing manifest".into());
    }

    // 2. Bilingual release notes (`docs/releases/vX.Y.Z.md` <-> `docs/releases/vX.Y.Z.zh-CN.md`).
    let rel_dir = repo_root.join("docs/releases");
    if let Ok(entries) = fs::read_dir(&rel_dir) {
        let mut en_tags = BTreeSet::new();
        let mut zh_tags = BTreeSet::new();
        for e in entries.flatten() {
            let p = e.path();
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if let Some(tag) = name.strip_suffix(".zh-CN.md") {
                if fs::metadata(&p).map_or(0, |m| m.len()) < 40 {
                    violations.push(format!(
                        "docs/releases/{name}: release note is empty/too thin"
                    ));
                }
                zh_tags.insert(tag.to_string());
            } else if let Some(tag) = name.strip_suffix(".md") {
                if fs::metadata(&p).map_or(0, |m| m.len()) < 40 {
                    violations.push(format!(
                        "docs/releases/{name}: release note is empty/too thin"
                    ));
                }
                en_tags.insert(tag.to_string());
            }
        }
        for tag in en_tags.difference(&zh_tags) {
            violations.push(format!(
                "docs/releases/{tag}.md: missing paired Simplified Chinese `docs/releases/{tag}.zh-CN.md`"
            ));
        }
        for tag in zh_tags.difference(&en_tags) {
            violations.push(format!(
                "docs/releases/{tag}.zh-CN.md: missing paired English `docs/releases/{tag}.md`"
            ));
        }
        if let Some(ver) = current_version {
            let vtag = format!("v{ver}");
            if !en_tags.contains(&vtag) || !zh_tags.contains(&vtag) {
                violations.push(format!(
                    "apps/oarchat/nsh.json version `{ver}` missing bilingual release notes `docs/releases/{vtag}.md` + `.zh-CN.md`"
                ));
            }
        }
    }

    // 3. Platform IDs, Play AAB `REQUEST_INSTALL_PACKAGES` stripping, and CI macOS non-sandbox check.
    if let Ok(mk) = fs::read_to_string(repo_root.join("Makefile"))
        && (!mk.contains("--id com.oarchat.app") || !mk.contains("--id com.omachat.omachat_app"))
    {
        violations.push(
            "Makefile: must preserve iOS `com.oarchat.app` and Android `com.omachat.omachat_app` package IDs".into(),
        );
    }
    if let Ok(android_sh) = fs::read_to_string(repo_root.join("scripts/android/package_android.sh"))
        && (!android_sh.contains("fmt == \"aab\"")
            || !android_sh.contains("android.permission.REQUEST_INSTALL_PACKAGES"))
    {
        violations.push(
            "scripts/android/package_android.sh: must strip `android.permission.REQUEST_INSTALL_PACKAGES` for `--format aab`".into(),
        );
    }
    if let Ok(rel_wf) = fs::read_to_string(repo_root.join(".github/workflows/release-desktop.yml"))
        && !rel_wf.contains("com.apple.security.app-sandbox")
    {
        violations.push(
            ".github/workflows/release-desktop.yml: must retain `com.apple.security.app-sandbox` rejection check".into(),
        );
    }

    // 4. Installer Retina PNG dimensions & site dual-theme illustration symmetry.
    for (rel, exp_wh) in [
        (
            "apps/oarchat/assets/installer/macos/dmg-background.png",
            (660, 440),
        ),
        (
            "apps/oarchat/assets/installer/macos/dmg-background@2x.png",
            (1320, 880),
        ),
        (
            "apps/oarchat/assets/installer/windows/wizard-side-light.png",
            (328, 628),
        ),
        (
            "apps/oarchat/assets/installer/windows/wizard-side-dark.png",
            (328, 628),
        ),
        (
            "apps/oarchat/assets/installer/windows/wizard-small-light.png",
            (110, 110),
        ),
        (
            "apps/oarchat/assets/installer/windows/wizard-small-dark.png",
            (110, 110),
        ),
    ] {
        match read_png_ihdr_dimensions(&repo_root.join(rel)) {
            Some(wh) if wh == exp_wh => {}
            other => violations.push(format!(
                "{rel}: expected PNG dimensions {}x{}, got {other:?}",
                exp_wh.0, exp_wh.1
            )),
        }
    }

    let illus_dir = repo_root.join("apps/site/public/illustrations");
    if let Ok(entries) = fs::read_dir(&illus_dir) {
        let mut light = BTreeSet::new();
        let mut dark = BTreeSet::new();
        for e in entries.flatten() {
            if let Some(name) = e.file_name().to_str() {
                if let Some(stem) = name.strip_suffix("-light.webp") {
                    light.insert(stem.to_string());
                } else if let Some(stem) = name.strip_suffix("-dark.webp") {
                    dark.insert(stem.to_string());
                }
            }
        }
        if light.is_empty() || light != dark {
            violations.push(format!(
                "apps/site/public/illustrations: every editorial illustration must have symmetrical `*-light.webp` and `*-dark.webp` assets (light={light:?}, dark={dark:?})"
            ));
        }
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .to_path_buf()
    }

    #[test]
    fn enforces_zero_gpui_and_transitive_ops_console_cargo_isolation() {
        let violations = check_cargo_isolation(&repo_root());
        assert!(
            violations.is_empty(),
            "Cargo isolation violations:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn strip_comments_handles_utf8_unclosed_block_char_byte_and_raw_strings() {
        let unclosed = "let a = 1; /* 未闭合中文注释";
        assert_eq!(strip_rust_comments(unclosed), "let a = 1; ");

        let quotes = r####"
let q = '"';
let bq = b'"';
let u = "https://example.com/#112233"; // trailing comment
let raw = r#"contains " and // not a comment"#;
let braw = br#"bytes // not a comment"#;
"####;
        let stripped = strip_rust_comments(quotes);
        assert!(stripped.contains(r#""https://example.com/#112233""#));
        assert!(!stripped.contains("trailing comment"));
        assert!(stripped.contains("// not a comment"));
    }

    #[test]
    fn manifest_parser_catches_subtables_multiline_inline_and_gpui() {
        let toml = r#"
[package]
name = "sample"

[dependencies.gpui]
version = "0.1"

[target.'cfg(unix)'.dependencies.oarchat-core]
path = "../core"

[dependencies]
alias = {
    version = "1",
    package = "oarchat-views"
}
"#;
        let (pkg, deps) = parse_manifest_package_and_deps(toml);
        assert_eq!(pkg.as_deref(), Some("sample"));
        assert!(deps.contains("gpui"));
        assert!(deps.contains("oarchat-core"));
        assert!(deps.contains("oarchat-views"));
        assert!(!deps.contains("version"));
    }

    #[test]
    fn hex_color_and_inline_locale_match_guards_work() {
        assert!(contains_hex_color_literal(r##"let s = "color: #fff;";"##));
        assert!(contains_hex_color_literal(
            r##"let s = "fill=\"#1a2b3c80\"";"##
        ));
        assert!(!contains_hex_color_literal(
            r##"let p = "NewPassword#2026";"##
        ));
        let multiline_raw = "let q = '\"';\nlet css = r#\"\nbody {\n  color: #123456;\n}\n\"#;\n";
        assert_eq!(find_hardcoded_hex_color_lines(multiline_raw), vec![4]);
        let lifetime_and_char = "fn f<'a>(c: char) -> bool { c == '\"' && b'\"' == 34 }\n";
        assert!(find_hardcoded_hex_color_lines(lifetime_and_char).is_empty());
        let backslash_and_quote =
            "let ok = matches!(c, '\\\\' | '\"') && b'\\\\' == 92;\nlet bad = \"#123456\";\n";
        assert_eq!(find_hardcoded_hex_color_lines(backslash_and_quote), vec![2]);
        assert!(contains_inline_locale_match("match store.locale.get() {"));
        assert!(contains_inline_locale_match("match cur_locale {"));
        assert!(!contains_inline_locale_match("match section {"));
    }

    #[test]
    fn strip_cfg_test_items_preserves_subsequent_prod_code_and_line_numbers() {
        let src = r##"fn prod_before() -> &'static str { "ok" }
#[cfg(test)]
#[allow(dead_code)]
fn test_helper() -> &'static str {
    let color = "#123456";
    "中文测试"
}
fn prod_after() -> &'static str {
    #[cfg(not(test))]
    let keep = "#abcdef";
    #[cfg(test)]
    let drop_me = "#654321";
    let literal = "#[cfg(test)]";
    keep
}
#[cfg(all(test, not(target_arch = "wasm32")))]
mod unit_tests {
    const BAD: &str = "#000000";
}
fn prod_tail() -> &'static str { "#112233" }
"##;
        let stripped = strip_cfg_test_items(src);
        assert_eq!(stripped.lines().count(), src.lines().count());
        assert!(!stripped.contains("#123456"));
        assert!(!stripped.contains("中文测试"));
        assert!(!stripped.contains("#654321"));
        assert!(!stripped.contains("#000000"));
        assert!(stripped.contains("#abcdef"));
        assert!(stripped.contains(r##""#[cfg(test)]""##));
        assert!(stripped.contains("#112233"));
        assert_eq!(find_hardcoded_hex_color_lines(&stripped), vec![10, 20]);
    }

    #[test]
    fn enforces_pure_rust_source_purity() {
        let violations = check_pure_rust_purity(&repo_root());
        assert!(
            violations.is_empty(),
            "Pure Rust purity violations:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn enforces_zero_hardcoded_colors_including_rgba_outside_oarchat_theme() {
        let violations = check_no_hardcoded_colors(&repo_root());
        assert!(
            violations.is_empty(),
            "Hardcoded color violations:\n{}",
            violations.join("\n")
        );
        assert!(contains_rgba_or_rgb_hex_call("bg(rgba(0x111214, 0.45))"));
        assert!(contains_rgba_or_rgb_hex_call("rgb(0x2B5B84)"));
        assert!(!contains_rgba_or_rgb_hex_call(
            "TideAdaptivePalette::backdrop()"
        ));
    }

    #[test]
    fn enforces_i18n_hygiene_zero_inline_locale_branches_and_zero_raw_cjk() {
        let violations = check_i18n_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "i18n hygiene violations:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn enforces_scroll_and_list_disable_unwanted_ios_always_bounce() {
        let violations = check_scroll_bounces_opt_out(&repo_root());
        assert!(
            violations.is_empty(),
            "Scroll/List bounce violations:\n{}",
            violations.join("\n")
        );

        // Regression: adjacent `scroll()` / `list()` must NOT borrow `.bounces(false)` from a sibling
        let adjacent = r#"
fn view_pair() {
    let a = scroll().size_full().child(view());
    let b = scroll().size_full().bounces(false).child(view());
}
"#;
        let adj_v = find_scroll_bounces_violations("test.rs", adjacent);
        assert_eq!(
            adj_v.len(),
            1,
            "first adjacent scroll() missing bounces(false) must be flagged: {adj_v:?}"
        );
        assert!(adj_v[0].contains(":3:"));

        // Regression: outer `scroll()` must NOT borrow `.bounces(false)` from a nested child `scroll()`
        let nested = r#"
fn nested_scroll() {
    scroll().size_full().child(scroll().horizontal().bounces(false).child(view()));
}
"#;
        let nest_v = find_scroll_bounces_violations("test.rs", nested);
        assert_eq!(
            nest_v.len(),
            1,
            "outer scroll() missing bounces(false) must be flagged despite inner child opt-out: {nest_v:?}"
        );

        // Valid multi-statement local builder chain (even with prior `:` / `::`) must pass,
        // while unbound sibling, shadowed binding, and nested `st!` opt-out still fail.
        let multi = r#"
use std::sync::Arc;
fn multi_stmt(items: Arc<Vec<usize>>) {
    let lst = list(items.len(), |pos| view());
    let lst = lst.key_at(|i| i);
    let _x = lst.size_full().bounces(false);
    let bad = list(5, |pos| view());
    let ok = scroll().bounces(false).child(view());
    let ok_st = st!(scroll(); flex_1, bounces(false), child(view()));
    let bad_st = st!(scroll(); flex_1, child(st!(scroll(); bounces(false))));
    let shadowed = scroll();
    let shadowed = other_view();
    let _y = shadowed.bounces(false);
}
"#;
        let multi_v = find_scroll_bounces_violations("test.rs", multi);
        assert_eq!(
            multi_v.len(),
            3,
            "expected violations on `bad`, `bad_st`, and `shadowed`: {multi_v:?}"
        );
        assert!(multi_v[0].contains(":7:"));
        assert!(multi_v[1].contains(":10:"));
        assert!(multi_v[2].contains(":11:"));
    }

    #[test]
    fn enforces_scroll_axis_and_ergonomics_hygiene() {
        let violations = check_scroll_axis_and_ergonomics_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "Scroll axis & ergonomics violations:\n{}",
            violations.join("\n")
        );

        let sample = r#"
fn scroll_cases() {
    let ok_v = scroll().bounces(false).oarchat_vertical_scroll(false).child(view());
    let ok_h = scroll().horizontal().bounces(false).oarchat_horizontal_scroll().child(view());
    let bad_missing_axis = scroll().bounces(false).oarchat_horizontal_scroll().child(view());
    let bad_missing_ext = scroll().horizontal().bounces(false).child(view());
    let bad_bare = scroll().bounces(false).child(view());
}
"#;
        let sv = find_scroll_axis_ergonomics_violations("sample.rs", sample);
        assert_eq!(
            sv.len(),
            3,
            "expected 3 scroll axis/ergonomics violations: {sv:?}"
        );
        assert!(sv[0].contains(":5:") && sv[0].contains("without `.horizontal()`"));
        assert!(
            sv[1].contains(":6:") && sv[1].contains("must chain `.oarchat_horizontal_scroll()`")
        );
        assert!(
            sv[2].contains(":7:") && sv[2].contains("must chain `.oarchat_vertical_scroll(...)`")
        );
    }

    #[test]
    fn enforces_opensource_privacy_hygiene() {
        let violations = check_opensource_privacy_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "Open-source privacy hygiene violations:\n{}",
            violations.join("\n")
        );
        assert!(
            find_non_synthetic_host_paths("demo.rs", r#"let p = "/Users/alice/Downloads/a.mp4";"#)
                .is_empty()
        );
        let bad_sample = format!(
            "let p = \"{}{}/Documents/secret.txt\";",
            "/Users/", "devperson"
        );
        let bad = find_non_synthetic_host_paths("demo.rs", &bad_sample);
        assert_eq!(bad.len(), 1);
        assert!(bad[0].contains("non-synthetic host user path"));
    }

    #[test]
    fn enforces_protocol_wasm_cleanliness_and_server_isolation() {
        let violations = check_protocol_wasm_and_server_isolation(&repo_root());
        assert!(
            violations.is_empty(),
            "oarchat-protocol isolation violations:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn enforces_immutable_sequential_sql_migrations() {
        let violations = check_immutable_sql_migrations(&repo_root());
        assert!(
            violations.is_empty(),
            "SQL migration immutability/sequence violations:\n{}",
            violations.join("\n")
        );

        let tmp =
            std::env::temp_dir().join(format!("oarchat_guard_mig_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        for (n, body) in [
            ("0001_init.sql", "CREATE TABLE t1 (id INT);\n"),
            ("0003_gap.sql", "CREATE TABLE t3 (id INT);\n"),
        ] {
            fs::write(tmp.join(n), body).unwrap();
        }
        let gap_v = check_sql_migrations_dir(&tmp, 0, 0);
        assert!(
            gap_v
                .iter()
                .any(|v| v.contains("expected sequential prefix 0002")),
            "expected gap violation, got {gap_v:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn enforces_backend_ssrf_client_snake_case_errors_ops_auth_and_dm_consent() {
        let violations = check_backend_security_and_error_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "Backend security & error-code hygiene violations:\n{}",
            violations.join("\n")
        );
        assert!(
            !find_backend_prod_code_violations(
                "backend/src/demo.rs",
                r#"let c = reqwest::Client::new(); let e = ApiError::bad_request("BadCode", "msg");"#
            )
            .is_empty()
        );
        assert_eq!(
            find_backend_prod_code_violations(
                "backend/src/demo.rs",
                r#"let c = reqwest::Client::new(); let e = ApiError::bad_request("BadCode", "msg");"#
            )
            .len(),
            2
        );
        assert_eq!(
            find_backend_prod_code_violations(
                "crates/oarchat-push-relay/src/demo.rs",
                r#"let c = reqwest::Client::new(); let _ = reqwest::get("https://example.com");"#
            )
            .len(),
            1
        );
    }

    #[test]
    fn enforces_deploy_create_admin_no_password_arg_and_ci_guards_site_coverage() {
        let violations = check_deploy_and_ci_security_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "Deploy & CI security hygiene violations:\n{}",
            violations.join("\n")
        );

        let bad_multiline = "oarchat-server --create-admin \\\n  --email ops@example.com \\\n  --password \"secret\" \\\n  --role owner\n";
        assert_eq!(
            find_create_admin_password_arg_violations("deploy/demo.md", bad_multiline).len(),
            1
        );
        let bad_inline = "oarchat-server --create-admin --email ops@example.com --password=secret";
        assert_eq!(
            find_create_admin_password_arg_violations("docs/demo.md", bad_inline).len(),
            1
        );
        let good_stdin = "printf '%s\\n' 'secret' | oarchat-server --create-admin \\\n  --email ops@example.com \\\n  --password-stdin \\\n  --role owner\n";
        assert!(find_create_admin_password_arg_violations("deploy/demo.md", good_stdin).is_empty());

        let bad_ci = "          filters: |\n            guards:\n              - 'apps/**'\n              - '!apps/site/**'\n            apps:\n              - 'apps/**'\n";
        assert_eq!(find_ci_guards_filter_violations(bad_ci).len(), 1);
        let good_ci = "          filters: |\n            guards:\n              - 'apps/**'\n            apps:\n              - 'apps/**'\n              - '!apps/site/**'\n";
        assert!(find_ci_guards_filter_violations(good_ci).is_empty());
    }

    #[test]
    fn enforces_ui_list_nbsp_zero_framework_site_and_typography_hygiene() {
        let violations = check_ui_list_and_typography_hygiene(&repo_root());
        assert!(
            violations.is_empty(),
            "UI list, NBSP, zero-framework site & typography violations:\n{}",
            violations.join("\n")
        );

        let ui_sample = r#"
fn bad_inspector() -> View {
    let sep = ui_divider();
    let _palette = match var {
        OarChatButtonVariant::DangerSoft => 1,
        _ => 0,
    };
    view().child(sep).child(oarchat_confirm_dialog("dlg", "t", "b", "c", "ok", true, p, || {}, || {}))
}
"#;
        let ui_v = find_oarchat_ui_primitive_hygiene_violations(
            "apps/crates/oarchat-ui/src/settings_row.rs",
            ui_sample,
        );
        assert_eq!(
            ui_v.len(),
            3,
            "expected divider, button-variant duplication, and unportaled confirm-dialog violations: {ui_v:?}"
        );
    }

    #[test]
    fn enforces_release_packaging_bilingual_notes_and_artwork_invariants() {
        let violations = check_release_packaging_and_artwork_invariants(&repo_root());
        assert!(
            violations.is_empty(),
            "Release packaging & artwork violations:\n{}",
            violations.join("\n")
        );
    }
}
