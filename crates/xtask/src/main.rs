use anyhow::{Context, Result, bail, ensure};
use image::GenericImageView;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

const OPS_SOURCE_FINGERPRINT_KEY: &str = "__source_fingerprint__";
const REQUIRED_NSH_BASELINES: &[(&str, u32, u32, Option<f64>)] = &[
    ("auth_login.png", 1440, 900, Some(0.88)),
    ("workspace_light.png", 1440, 900, Some(0.80)),
    ("workspace_dark.png", 1440, 900, Some(0.80)),
    ("mobile_hub_light.png", 390, 844, Some(0.84)),
    ("mobile_chat_dark.png", 390, 844, Some(0.60)),
    ("workspace_narrow_320.png", 320, 640, Some(0.55)),
    ("settings_account.png", 1440, 900, Some(0.88)),
    ("settings_audit.png", 1440, 900, Some(0.80)),
    ("settings_audit_narrow.png", 390, 844, Some(0.62)),
    ("settings_narrow.png", 390, 844, Some(0.80)),
    ("ops_console_overview.png", 1280, 800, None),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir_or = |def: &str| {
        args.get(1)
            .map_or_else(|| repo_root().join(def), PathBuf::from)
    };
    match args.first().map(String::as_str) {
        Some("site-build") => {
            let out = dir_or("apps/site/dist");
            run_site_build(&out)?;
            verify_seo(&out)
        }
        Some("verify-seo") => verify_seo(&dir_or("apps/site/dist")),
        Some("ops-manifest") => generate_ops_manifest(&dir_or("backend/assets/ops_console_dist")),
        Some("ops-verify") => verify_ops_manifest(&dir_or("backend/assets/ops_console_dist")),
        Some("web-manifest") => generate_web_manifest(&dir_or("backend/assets/web_client_dist")),
        Some("web-verify") => verify_web_manifest(&dir_or("backend/assets/web_client_dist")),
        Some("analytics-sdk-manifest") => {
            generate_analytics_sdk_manifest(&dir_or("backend/assets/analytics_sdk"))
        }
        Some("analytics-sdk-verify") => {
            verify_analytics_sdk_manifest(&dir_or("backend/assets/analytics_sdk"))
        }
        Some("visual-check") => {
            let mut skip_tests = false;
            let mut compare_dir: Option<&Path> = None;
            for arg in args.iter().skip(1) {
                if arg == "--skip-tests" {
                    skip_tests = true;
                } else if compare_dir.is_none() {
                    compare_dir = Some(Path::new(arg));
                }
            }
            run_visual_check(compare_dir, skip_tests)
        }
        _ => {
            eprintln!(
                "Usage: cargo run -p xtask -- <site-build [dist]|verify-seo [dist]|ops-manifest [dist]|ops-verify [dist]|web-manifest [dist]|web-verify [dist]|analytics-sdk-manifest [dir]|analytics-sdk-verify [dir]|visual-check [--skip-tests] [compare_dir]>"
            );
            std::process::exit(2);
        }
    }
}

fn run_cmd(prog: &str, cmd_args: &str, cwd: &Path, label: &str) -> Result<()> {
    let st = std::process::Command::new(prog)
        .args(cmd_args.split_whitespace())
        .current_dir(cwd)
        .status()
        .with_context(|| format!("failed to run {label}"))?;
    ensure!(st.success(), "{label} failed with status {st}");
    Ok(())
}

fn normalize_path_for_compare(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    resolve_components_with_symlinks(&abs, 0)
}

fn resolve_components_with_symlinks(path: &Path, depth: usize) -> Result<PathBuf> {
    use std::path::Component;
    ensure!(
        depth <= 40,
        "Too many levels of symbolic links while resolving {}",
        path.display()
    );
    let mut resolved = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => resolved.push(p.as_os_str()),
            Component::RootDir => resolved.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // Existing prefixes (including symlinks) were already canonicalized before
                // reaching `..`, preserving real OS symlink + parent-dir semantics.
                if matches!(
                    resolved.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    resolved.pop();
                } else if !resolved.has_root() {
                    resolved.push(comp.as_os_str());
                }
                if resolved.exists() {
                    resolved = fs::canonicalize(&resolved).with_context(|| {
                        format!("failed to canonicalize {}", resolved.display())
                    })?;
                }
            }
            Component::Normal(part) => {
                resolved.push(part);
                if let Ok(meta) = fs::symlink_metadata(&resolved) {
                    if meta.file_type().is_symlink() {
                        if resolved.exists() {
                            resolved = fs::canonicalize(&resolved).with_context(|| {
                                format!("failed to canonicalize {}", resolved.display())
                            })?;
                        } else {
                            let target = fs::read_link(&resolved).with_context(|| {
                                format!("failed to read symlink {}", resolved.display())
                            })?;
                            let joined = if target.is_absolute() {
                                target
                            } else {
                                resolved
                                    .parent()
                                    .map_or_else(|| target.clone(), |p| p.join(&target))
                            };
                            resolved = resolve_components_with_symlinks(&joined, depth + 1)?;
                        }
                    } else {
                        resolved = fs::canonicalize(&resolved).with_context(|| {
                            format!("failed to canonicalize {}", resolved.display())
                        })?;
                    }
                }
            }
        }
    }
    Ok(resolved)
}

fn validate_non_overlapping_copy(src: &Path, dst: &Path) -> Result<()> {
    let src_norm = normalize_path_for_compare(src)?;
    let dst_norm = normalize_path_for_compare(dst)?;
    ensure!(
        src_norm != dst_norm
            && !dst_norm.starts_with(&src_norm)
            && !src_norm.starts_with(&dst_norm),
        "Refusing to copy between overlapping directories (source {} and destination {} cannot be identical, ancestor, or descendant)",
        src_norm.display(),
        dst_norm.display()
    );
    Ok(())
}

fn validate_site_build_output_dir(def_dist: &Path, dist_dir: &Path) -> Result<bool> {
    let def_norm = normalize_path_for_compare(def_dist)?;
    let dst_norm = normalize_path_for_compare(dist_dir)?;
    if def_norm == dst_norm {
        return Ok(false);
    }
    ensure!(
        !dst_norm.starts_with(&def_norm) && !def_norm.starts_with(&dst_norm),
        "Refusing custom site-build output directory {} that overlaps default build directory {} (cannot be ancestor or descendant)",
        dst_norm.display(),
        def_norm.display()
    );
    Ok(true)
}

fn validate_safe_clean_dir(dist_dir: &Path) -> Result<()> {
    let root = normalize_path_for_compare(&repo_root())?;
    let c = normalize_path_for_compare(dist_dir)?;
    ensure!(
        c.parent().is_some(),
        "Refusing to remove filesystem root: {}",
        c.display()
    );
    ensure!(
        c != root && !root.starts_with(&c),
        "Refusing to clean workspace root or ancestor directory: {}",
        c.display()
    );
    ensure!(
        !c.join(".git").exists() && !c.join("Cargo.toml").exists(),
        "Refusing to clean directory containing .git or Cargo.toml: {}",
        c.display()
    );
    Ok(())
}

pub fn run_site_build(dist_dir: &Path) -> Result<()> {
    let site_dir = repo_root().join("apps/site");
    let def_dist = site_dir.join("dist");
    validate_site_build_output_dir(&def_dist, dist_dir)?;
    ensure!(
        site_dir.join("package.json").is_file(),
        "Missing Astro site package.json at {}",
        site_dir.display()
    );
    if !site_dir.join("node_modules").is_dir() {
        run_cmd("npm", "ci", &site_dir, "`npm ci` in apps/site")?;
    }
    run_cmd(
        "npm",
        "run build",
        &site_dir,
        "`npm run build` in apps/site",
    )?;
    if validate_site_build_output_dir(&def_dist, dist_dir)? {
        if dist_dir.exists() {
            validate_safe_clean_dir(dist_dir)?;
            fs::remove_dir_all(dist_dir)
                .with_context(|| format!("failed to clean {}", dist_dir.display()))?;
        }
        copy_dir_recursive(&def_dist, dist_dir)?;
    }
    Ok(())
}

pub fn verify_seo(dist_dir: &Path) -> Result<()> {
    let mut errors = Vec::new();
    let req = [
        ("sitemap.xml", 200u64),
        ("robots.txt", 80),
        ("llms.txt", 400),
        ("llms-full.txt", 3000),
        ("compare/slack.md", 1200),
        ("compare/mattermost.md", 1200),
        ("docs/index.md", 1500),
    ];
    for (rel, min_b) in req {
        match fs::metadata(dist_dir.join(rel)) {
            Ok(m) if m.len() >= min_b => {}
            Ok(m) => errors.push(format!(
                "SEO/AEO artifact too thin: {rel} ({} bytes < {min_b} required)",
                m.len()
            )),
            Err(_) => errors.push(format!("Missing SEO/AEO artifact: {rel}")),
        }
    }
    if let Ok(sm) = fs::read_to_string(dist_dir.join("sitemap.xml")) {
        if sm.contains("/zh/") || sm.contains(r#"hreflang="zh-Hans""#) {
            errors.push("sitemap.xml must be pure English-only without /zh/ or zh-Hans".into());
        }
        if !sm.contains("<loc>https://") {
            errors.push("sitemap.xml missing canonical <loc> entries".into());
        }
    }
    if let Ok(rb) = fs::read_to_string(dist_dir.join("robots.txt"))
        && (!rb.contains("Disallow: /oauth/") || !rb.contains("OAI-SearchBot"))
    {
        errors.push("robots.txt missing /oauth/ disallow or AI search bot rules".into());
    }
    let (mut files, mut seen_titles, mut public_count) = (Vec::new(), HashMap::new(), 0usize);
    walk_files(dist_dir, &[], &mut files);
    for file in files
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("html"))
    {
        let rel = rel_slash(&file, dist_dir);
        for ext in ["br", "gz"] {
            if PathBuf::from(format!("{}.{ext}", file.display())).exists() {
                errors.push(format!("{rel}.{ext}: forbidden precompressed HTML sibling would hijack SEO prerendered {rel}"));
            }
        }
        let html = fs::read_to_string(&file).with_context(|| format!("read {rel}"))?;
        if rel == "404.html" {
            if !html.contains(r#"content="noindex, nofollow""#) {
                errors.push("404.html: error page must have noindex, nofollow".into());
            }
            continue;
        }
        let first = rel.split('/').next().unwrap_or("");
        if first == "zh" {
            errors.push(format!(
                "{rel}: unexpected /zh/ HTML output (site is English-only with edge 301 redirect)"
            ));
            continue;
        }
        if ["verify", "reset", "invite", "oauth", "magic-link", "sso"].contains(&first) {
            if !html.contains(r#"content="noindex, nofollow""#) {
                errors.push(format!(
                    "{rel}: auth handoff page must have noindex, nofollow"
                ));
            }
            for (bad_marker, label) in [
                ("googletagmanager.com", "GA4 script"),
                (r#"id="oarchat-consent-banner""#, "cookie consent banner"),
                ("data-consent-mode=", "consent mode attribute"),
                ("/_pulse/f.js", "Pulse analytics script"),
                ("data-consent-free=", "Pulse tracker tag"),
                ("data-oarchat-key=", "Live Support widget script"),
            ] {
                if html.contains(bad_marker) {
                    errors.push(format!(
                        "{rel}: noindex auth handoff route must not embed {label} ({bad_marker})"
                    ));
                }
            }
            continue;
        }
        public_count += 1;
        match extract_tag_inner(&html, "<title>", "</title>") {
            None => errors.push(format!("{rel}: missing <title>")),
            Some(t) if seen_titles.contains_key(t.trim()) => {
                errors.push(format!(
                    "{rel}: duplicate <title> with {}",
                    seen_titles[t.trim()]
                ));
            }
            Some(t) => {
                seen_titles.insert(t.trim().to_string(), rel.clone());
            }
        }
        if !has_meta_description(&html, 30) {
            errors.push(format!("{rel}: missing or too short meta description"));
        }
        if !html.contains(r#"rel="canonical" href="https://"#) {
            errors.push(format!("{rel}: missing canonical link"));
        }
        if ["en", "x-default"]
            .iter()
            .any(|l| !html.contains(&format!(r#"hreflang="{l}""#)))
        {
            errors.push(format!("{rel}: missing English hreflang links"));
        }
        if html.contains(r#"hreflang="zh-Hans""#) || html.contains("/zh/") {
            errors.push(format!(
                "{rel}: pure English page must not emit zh-Hans or /zh/ links"
            ));
        }
        if !html.contains("application/ld+json") {
            errors.push(format!("{rel}: missing JSON-LD structured data"));
        }
        let h1 = count_opening_tags(&html, "h1");
        if h1 != 1 {
            errors.push(format!("{rel}: expected exactly 1 <h1>, found {h1}"));
        }
    }
    if public_count < 27 {
        errors.push(format!(
            "Expected at least 27 English public HTML pages, found {public_count}"
        ));
    }
    ensure!(
        errors.is_empty(),
        "SEO/AEO build gate FAILED:\n  - {}",
        errors.join("\n  - ")
    );
    println!(
        "SEO/AEO build gate PASSED ({public_count} English public pages + {} rich machine endpoints verified).",
        req.len()
    );
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct ImageDiffMetrics {
    pub ssim: f64,
    pub mean_rgb_delta: f64,
    pub luminance_stddev_a: f64,
    pub luminance_stddev_b: f64,
}

fn pixel_lum(p: &image::Rgb<u8>) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

fn image_luminance_stddev(img: &image::DynamicImage) -> f64 {
    let rgb = img.to_rgb8();
    let n = (rgb.width() as usize * rgb.height() as usize) as f64;
    if n == 0.0 {
        return 0.0;
    }
    let (s, sq) = rgb.pixels().fold((0.0, 0.0), |(s, sq), p| {
        let y = pixel_lum(p);
        (s + y, sq + y * y)
    });
    (sq / n - (s / n).powi(2)).max(0.0).sqrt()
}

pub fn compute_ssim_and_delta(
    img_a: &image::DynamicImage,
    img_b: &image::DynamicImage,
) -> ImageDiffMetrics {
    let (w, h) = img_a.dimensions();
    let a = img_a.to_rgb8();
    let b = if img_b.dimensions() == (w, h) {
        img_b.to_rgb8()
    } else {
        img_b
            .resize_exact(w, h, image::imageops::FilterType::Triangle)
            .to_rgb8()
    };
    let (c1, c2, wu) = (
        (0.01f64 * 255.0).powi(2),
        (0.03f64 * 255.0).powi(2),
        w as usize,
    );
    let mut delta_sum = 0.0;
    let (mut lum_a, mut lum_b) = (
        Vec::with_capacity(wu * h as usize),
        Vec::with_capacity(wu * h as usize),
    );
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        delta_sum += (0..3)
            .map(|c| (f64::from(pa[c]) - f64::from(pb[c])).abs())
            .sum::<f64>();
        lum_a.push(pixel_lum(pa));
        lum_b.push(pixel_lum(pb));
    }
    let (mut ssim_sum, mut blocks) = (0.0, 0u64);
    for by in (0..h).step_by(8) {
        for bx in (0..w).step_by(8) {
            let (bw, bh) = ((w - bx).min(8), (h - by).min(8));
            let n = f64::from(bw * bh);
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for dy in 0..bh {
                for dx in 0..bw {
                    let i = (by + dy) as usize * wu + (bx + dx) as usize;
                    ma += lum_a[i];
                    mb += lum_b[i];
                }
            }
            let (ma, mb) = (ma / n, mb / n);
            for dy in 0..bh {
                for dx in 0..bw {
                    let i = (by + dy) as usize * wu + (bx + dx) as usize;
                    let (da, db) = (lum_a[i] - ma, lum_b[i] - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            ssim_sum += ((2.0 * ma * mb + c1) * (2.0 * (cov / n) + c2))
                / ((ma * ma + mb * mb + c1) * (va / n + vb / n + c2));
            blocks += 1;
        }
    }
    ImageDiffMetrics {
        ssim: if blocks > 0 {
            ssim_sum / blocks as f64
        } else {
            1.0
        },
        mean_rgb_delta: delta_sum / (3.0 * f64::from(w) * f64::from(h)).max(1.0),
        luminance_stddev_a: image_luminance_stddev(img_a),
        luminance_stddev_b: image_luminance_stddev(img_b),
    }
}

const REQUIRED_GOLDEN_SCENARIOS: &[&str] = &[
    "auth_login.png",
    "density_comparison.png",
    "interaction_codeblock_hover.png",
    "interaction_command_palette.png",
    "interaction_hover_channel.png",
    "interaction_hover_idle.png",
    "interaction_hover_message.png",
    "interaction_message_menu.png",
    "mobile_chat_dark.png",
    "mobile_hub_light.png",
    "pane_mentions.png",
    "panel_members.png",
    "panel_thread.png",
    "settings_account.png",
    "settings_appearance.png",
    "settings_appearance_130.png",
    "settings_audit.png",
    "settings_audit_narrow.png",
    "settings_dark.png",
    "settings_invites.png",
    "settings_members.png",
    "settings_messages.png",
    "settings_narrow.png",
    "settings_notifications.png",
    "settings_notifications_exceptions.png",
    "settings_shell_account.png",
    "settings_workspace.png",
    "workspace_channel_menu.png",
    "workspace_compact.png",
    "workspace_cozy.png",
    "workspace_dark.png",
    "workspace_empty.png",
    "workspace_light.png",
    "workspace_light_130.png",
    "workspace_long_channel.png",
    "workspace_narrow.png",
    "workspace_narrow_320.png",
    "workspace_wide.png",
];

fn run_visual_check(compare_dir: Option<&Path>, skip_tests: bool) -> Result<()> {
    let root = repo_root();
    let (b_dir, nsh_dir) = (
        root.join("tests/visual_baselines/flutter_goldens"),
        root.join("tests/visual_baselines/nsh"),
    );
    let mut png_count = 0usize;
    for &golden_name in REQUIRED_GOLDEN_SCENARIOS {
        let p = b_dir.join(golden_name);
        ensure!(
            p.is_file(),
            "Missing required golden scenario PNG: {}",
            p.display()
        );
        let (w, h) = image::open(&p)
            .with_context(|| format!("failed to decode golden {}", p.display()))?
            .dimensions();
        ensure!(
            w >= 100 && h >= 100,
            "Corrupt golden PNG dimensions {w}x{h}: {}",
            p.display()
        );
        png_count += 1;
    }
    ensure!(
        png_count >= REQUIRED_GOLDEN_SCENARIOS.len(),
        "Expected >= {} archived visual baseline PNGs in {}, found {png_count}",
        REQUIRED_GOLDEN_SCENARIOS.len(),
        b_dir.display()
    );

    let lib_lines =
        fs::read_to_string(root.join("apps/oarchat/src/lib.rs")).map_or(0, |s| s.lines().count());
    let shared = count_rs_lines(&root.join("apps/crates"))
        + count_rs_lines(&root.join("crates/oarchat-protocol"))
        + lib_lines;
    let total = shared
        + count_rs_lines(&root.join("apps/oarchat/src/shells"))
        + count_rs_lines(&root.join("apps/oarchat/ext"));
    let ratio = if total == 0 {
        0.0
    } else {
        (shared as f64) / (total as f64) * 100.0
    };
    ensure!(
        ratio >= 92.0,
        "Desktop + mobile shared code ratio {ratio:.2}% is below required 92.0% threshold"
    );
    ensure!(
        nsh_dir.exists(),
        "Missing NSH same-platform visual baselines directory: {}",
        nsh_dir.display()
    );

    println!(
        "| Screen | NSH PNG Size | Luminance σ | Cross-Engine SSIM vs Flutter Golden | Min Floor | Mean RGB Δ |\n| --- | --- | --- | --- | --- | --- |"
    );
    for &(name, min_w, min_h, min_ssim) in REQUIRED_NSH_BASELINES {
        let nsh_path = nsh_dir.join(name);
        ensure!(
            nsh_path.is_file(),
            "Missing required NSH visual baseline capture: {}",
            nsh_path.display()
        );
        let nsh_img = image::open(&nsh_path)
            .with_context(|| format!("failed to decode NSH capture {}", nsh_path.display()))?;
        let (w, h) = nsh_img.dimensions();
        ensure!(
            w >= min_w && h >= min_h,
            "NSH capture {name} resolution {w}x{h} below required minimum {min_w}x{min_h}"
        );
        let std_dev = image_luminance_stddev(&nsh_img);
        ensure!(
            std_dev >= 4.0,
            "NSH capture {name} appears blank/solid (luminance stddev = {std_dev:.2} < 4.0)"
        );
        let (ssim_s, floor_s, delta_s) = if let Some(floor) = min_ssim {
            let gpath = b_dir.join(name);
            let d = compute_ssim_and_delta(
                &nsh_img,
                &image::open(&gpath)
                    .with_context(|| format!("failed to decode golden {}", gpath.display()))?,
            );
            ensure!(
                d.ssim >= floor,
                "Visual SSIM floor FAILED on {name}: cross-engine SSIM {:.4} < calibrated floor {floor:.2} (mean RGB Δ {:.2})",
                d.ssim,
                d.mean_rgb_delta
            );
            (
                format!("{:.4}", d.ssim),
                format!(">= {floor:.2}"),
                format!("{:.2}", d.mean_rgb_delta),
            )
        } else {
            ("n/a (web)".into(), "n/a".into(), "n/a".into())
        };
        println!("| {name} | {w}x{h} | {std_dev:.2} | {ssim_s} | {floor_s} | {delta_s} |");

        if let Some(cmp_dir) = compare_dir {
            let cpath = cmp_dir.join(name);
            ensure!(
                cpath.is_file(),
                "Missing candidate capture for regression diff: {}",
                cpath.display()
            );
            let cand = image::open(&cpath)?;
            ensure!(
                cand.dimensions() == (w, h),
                "Visual regression dimension mismatch on {name}: baseline {w}x{h} vs candidate {}x{}",
                cand.dimensions().0,
                cand.dimensions().1
            );
            let reg = compute_ssim_and_delta(&nsh_img, &cand);
            ensure!(
                reg.ssim >= 0.95,
                "Visual regression detected on {name}: same-platform SSIM {:.4} < 0.95 (mean RGB Δ {:.2})",
                reg.ssim,
                reg.mean_rgb_delta
            );
        }
    }

    if !skip_tests {
        run_cmd(
            "cargo",
            "test --manifest-path apps/Cargo.toml -p oarchat -p oarchat-views -p oarchat-ui",
            &root,
            "headless parity suite",
        )?;
    }
    println!(
        "visual-check PASSED ({png_count} archived goldens + {} NSH pixel baselines verified, {ratio:.2}% shared desktop+mobile code{}).",
        REQUIRED_NSH_BASELINES.len(),
        if skip_tests {
            ", headless parity suite deferred"
        } else {
            ", <=0.5pt geometry + IME + EN zero-CJK parity suite green"
        }
    );
    Ok(())
}

fn count_rs_lines(dir: &Path) -> usize {
    let mut files = Vec::new();
    walk_files(dir, &["target", ".nsh", "dist"], &mut files);
    files
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("rs"))
        .map(|p| fs::read_to_string(p).map_or(0, |s| s.lines().count()))
        .sum()
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn compute_source_fingerprint(
    root: &Path,
    label: &str,
    tracked_files: &[&str],
    src_dirs: &[(&str, Option<&str>)],
) -> Result<String> {
    let mut tracked = BTreeMap::new();
    for rel in tracked_files {
        let p = root.join(rel);
        ensure!(
            p.is_file(),
            "Cannot compute {label} source fingerprint: missing {}",
            p.display()
        );
        tracked.insert((*rel).to_string(), fs::read(&p)?);
    }
    for &(rel_dir, ext_filter) in src_dirs {
        let src_dir = root.join(rel_dir);
        ensure!(
            src_dir.is_dir(),
            "Missing tracked {label} source directory: {}",
            src_dir.display()
        );
        let mut files = Vec::new();
        walk_files(&src_dir, &[], &mut files);
        for path in files.into_iter().filter(|p| {
            let not_hidden = p
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| !n.starts_with('.'));
            let ext_ok =
                ext_filter.is_none_or(|ext| p.extension().and_then(|s| s.to_str()) == Some(ext));
            not_hidden && ext_ok
        }) {
            tracked.insert(rel_slash(&path, root), fs::read(&path)?);
        }
    }
    let mut hasher = Sha256::new();
    for (rel, bytes) in tracked {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update(&bytes);
        hasher.update([0u8]);
    }
    Ok(hex_bytes(&hasher.finalize()))
}

fn compute_ops_source_fingerprint(root: &Path) -> Result<String> {
    compute_source_fingerprint(
        root,
        "ops_console",
        &[
            "apps/Cargo.lock",
            "apps/ops_console/Cargo.toml",
            "apps/ops_console/nsh.json",
            "apps/crates/oarchat-theme/Cargo.toml",
            "apps/crates/oarchat-ui/Cargo.toml",
            "crates/oarchat-protocol/Cargo.toml",
            "crates/oarchat-protocol/src/lib.rs",
            "crates/oarchat-protocol/src/ops.rs",
        ],
        &[
            ("apps/ops_console/src", Some("rs")),
            ("apps/ops_console/assets", None),
            ("apps/crates/oarchat-theme/src", Some("rs")),
            ("apps/crates/oarchat-ui/src", Some("rs")),
            ("apps/crates/oarchat-ui/assets", None),
        ],
    )
}

fn compute_web_source_fingerprint(root: &Path) -> Result<String> {
    compute_source_fingerprint(
        root,
        "web_client",
        &[
            "apps/Cargo.toml",
            "apps/Cargo.lock",
            "apps/oarchat/Cargo.toml",
            "apps/oarchat/nsh.json",
            "apps/oarchat/ext/oarchat-nshm/Cargo.toml",
            "apps/crates/oarchat-theme/Cargo.toml",
            "apps/crates/oarchat-i18n/Cargo.toml",
            "apps/crates/oarchat-markdown/Cargo.toml",
            "apps/crates/oarchat-core/Cargo.toml",
            "apps/crates/oarchat-ui/Cargo.toml",
            "apps/crates/oarchat-views/Cargo.toml",
            "crates/oarchat-protocol/Cargo.toml",
        ],
        &[
            ("apps/oarchat/src", Some("rs")),
            ("apps/oarchat/assets/brand", None),
            ("apps/oarchat/assets/fonts", None),
            ("apps/oarchat/assets/ui", None),
            ("apps/oarchat/ext/oarchat-nshm/src", Some("rs")),
            ("apps/crates/oarchat-theme/src", Some("rs")),
            ("apps/crates/oarchat-i18n/src", Some("rs")),
            ("apps/crates/oarchat-i18n/locales", Some("json")),
            ("apps/crates/oarchat-markdown/src", Some("rs")),
            ("apps/crates/oarchat-core/src", Some("rs")),
            ("apps/crates/oarchat-ui/src", Some("rs")),
            ("apps/crates/oarchat-ui/assets", None),
            ("apps/crates/oarchat-views/src", Some("rs")),
            ("crates/oarchat-protocol/src", Some("rs")),
        ],
    )
}

fn generate_ops_manifest(dist_dir: &Path) -> Result<()> {
    ensure!(
        dist_dir.exists(),
        "ops dist directory not found: {}",
        dist_dir.display()
    );
    let mut files = hash_dist_files(dist_dir)?;
    files.insert(
        OPS_SOURCE_FINGERPRINT_KEY.into(),
        compute_ops_source_fingerprint(&repo_root())?,
    );
    let mf = dist_dir.join("manifest.json");
    fs::write(&mf, format!("{}\n", serde_json::to_string_pretty(&files)?))?;
    println!(
        "Wrote ops_console manifest ({} assets + source fingerprint) to {}",
        files.len() - 1,
        mf.display()
    );
    Ok(())
}

fn verify_ops_manifest(dist_dir: &Path) -> Result<()> {
    let mf = dist_dir.join("manifest.json");
    ensure!(
        mf.is_file(),
        "ops_console manifest missing: {} (run `make ops-build`)",
        mf.display()
    );
    let mut expected: BTreeMap<String, String> = serde_json::from_str(&fs::read_to_string(&mf)?)?;
    ensure!(
        !expected.is_empty() && expected.contains_key("index.html"),
        "ops_console manifest is empty or missing index.html"
    );
    let Some(expected_fp) = expected.remove(OPS_SOURCE_FINGERPRINT_KEY) else {
        bail!(
            "ops_console manifest missing `{OPS_SOURCE_FINGERPRINT_KEY}` (re-run `make ops-build`)"
        );
    };
    let actual_fp = compute_ops_source_fingerprint(&repo_root())?;
    ensure!(
        expected_fp == actual_fp,
        "ops_console_dist is STALE relative to apps/ops_console or oarchat-protocol/src/ops.rs (manifest={expected_fp}, current={actual_fp}) — re-run `make ops-build`"
    );
    let actual = hash_dist_files(dist_dir)?;
    ensure!(
        expected == actual,
        "ops_console_dist does not match manifest.json (stale or modified assets — re-run `make ops-build`)"
    );
    verify_wasm_no_host_paths(dist_dir, "ops_console", "make ops-build")?;
    println!(
        "ops-verify PASSED ({} embedded ops_console assets + source fingerprint verified).",
        actual.len()
    );
    Ok(())
}

fn generate_analytics_sdk_manifest(sdk_dir: &Path) -> Result<()> {
    ensure!(
        sdk_dir.is_dir(),
        "analytics_sdk directory not found: {}",
        sdk_dir.display()
    );
    let fjs = sdk_dir.join("f.js");
    ensure!(
        fjs.is_file(),
        "analytics_sdk missing f.js at {}",
        fjs.display()
    );
    let files = hash_dist_files(sdk_dir)?;
    let mf = sdk_dir.join("manifest.json");
    fs::write(&mf, format!("{}\n", serde_json::to_string_pretty(&files)?))?;
    println!(
        "Wrote analytics_sdk manifest ({} assets) to {}",
        files.len(),
        mf.display()
    );
    Ok(())
}

fn verify_analytics_sdk_manifest(sdk_dir: &Path) -> Result<()> {
    let mf = sdk_dir.join("manifest.json");
    ensure!(
        mf.is_file(),
        "analytics_sdk manifest missing: {} (run `cargo run -p xtask -- analytics-sdk-manifest`)",
        mf.display()
    );
    let expected: BTreeMap<String, String> = serde_json::from_str(&fs::read_to_string(&mf)?)?;
    ensure!(
        expected.contains_key("f.js"),
        "analytics_sdk manifest missing required f.js digest"
    );
    let actual = hash_dist_files(sdk_dir)?;
    ensure!(
        expected == actual,
        "analytics_sdk assets do not match manifest.json (modified or stale — run `cargo run -p xtask -- analytics-sdk-manifest`)"
    );
    let notices = repo_root().join("THIRD_PARTY_NOTICES");
    ensure!(
        notices.is_file(),
        "Missing root THIRD_PARTY_NOTICES preserving pvuv.ai MIT attribution"
    );
    let notices_txt = fs::read_to_string(&notices)?;
    ensure!(
        notices_txt.contains("pvuv.ai") && notices_txt.contains("MIT License"),
        "THIRD_PARTY_NOTICES must preserve pvuv.ai MIT copyright and license text"
    );
    println!(
        "analytics-sdk-verify PASSED ({} analytics SDK asset(s) + THIRD_PARTY_NOTICES verified).",
        actual.len()
    );
    Ok(())
}

fn generate_web_manifest(dist_dir: &Path) -> Result<()> {
    ensure!(
        dist_dir.exists(),
        "web_client dist directory not found: {}",
        dist_dir.display()
    );
    let mut files = hash_dist_files(dist_dir)?;
    ensure!(
        files.contains_key("index.html"),
        "web_client dist missing index.html: {}",
        dist_dir.display()
    );
    files.insert(
        OPS_SOURCE_FINGERPRINT_KEY.into(),
        compute_web_source_fingerprint(&repo_root())?,
    );
    let mf = dist_dir.join("manifest.json");
    fs::write(&mf, format!("{}\n", serde_json::to_string_pretty(&files)?))?;
    println!(
        "Wrote web_client manifest ({} assets + source fingerprint) to {}",
        files.len() - 1,
        mf.display()
    );
    Ok(())
}

fn verify_web_manifest(dist_dir: &Path) -> Result<()> {
    let mf = dist_dir.join("manifest.json");
    ensure!(
        mf.is_file(),
        "web_client manifest missing: {} (run `make web-build`)",
        mf.display()
    );
    let mut expected: BTreeMap<String, String> = serde_json::from_str(&fs::read_to_string(&mf)?)?;
    ensure!(
        !expected.is_empty() && expected.contains_key("index.html"),
        "web_client manifest is empty or missing index.html"
    );
    let Some(expected_fp) = expected.remove(OPS_SOURCE_FINGERPRINT_KEY) else {
        bail!(
            "web_client manifest missing `{OPS_SOURCE_FINGERPRINT_KEY}` (re-run `make web-build`)"
        );
    };
    let actual_fp = compute_web_source_fingerprint(&repo_root())?;
    ensure!(
        expected_fp == actual_fp,
        "web_client_dist is STALE relative to apps/oarchat, apps/crates/*, or crates/oarchat-protocol (manifest={expected_fp}, current={actual_fp}) — re-run `make web-build`"
    );
    let actual = hash_dist_files(dist_dir)?;
    ensure!(
        expected == actual,
        "web_client_dist does not match manifest.json (stale or modified assets — re-run `make web-build`)"
    );
    verify_wasm_no_host_paths(dist_dir, "web_client", "make web-build")?;
    println!(
        "web-verify PASSED ({} web_client assets + source fingerprint verified).",
        actual.len()
    );
    Ok(())
}

fn verify_wasm_no_host_paths(dist_dir: &Path, label: &str, rebuild_cmd: &str) -> Result<()> {
    let mut paths = Vec::new();
    walk_files(dist_dir, &[], &mut paths);
    for p in paths
        .into_iter()
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wasm"))
    {
        let bytes = fs::read(&p).with_context(|| format!("read {}", p.display()))?;
        for needle in [
            b"/Users/".as_slice(),
            b"/home/".as_slice(),
            b"C:\\Users\\".as_slice(),
        ] {
            ensure!(
                !bytes.windows(needle.len()).any(|w| w == needle),
                "{label} WASM artifact `{}` embeds host user path `{}` — rebuild via `{rebuild_cmd}` with --remap-path-prefix",
                rel_slash(&p, dist_dir),
                String::from_utf8_lossy(needle)
            );
        }
    }
    Ok(())
}

fn hash_dist_files(dist_dir: &Path) -> Result<BTreeMap<String, String>> {
    let (mut paths, mut out) = (Vec::new(), BTreeMap::new());
    walk_files(dist_dir, &[], &mut paths);
    for p in paths
        .into_iter()
        .filter(|p| p.file_name().and_then(|s| s.to_str()) != Some("manifest.json"))
    {
        out.insert(
            rel_slash(&p, dist_dir),
            hex_bytes(&Sha256::digest(fs::read(&p)?)),
        );
    }
    Ok(out)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    validate_non_overlapping_copy(src, dst)?;
    copy_dir_recursive_inner(src, dst)
}

fn copy_dir_recursive_inner(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let (path, target) = (entry.path(), dst.join(entry.file_name()));
        if path.is_dir() {
            copy_dir_recursive_inner(&path, &target)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn walk_files(dir: &Path, skip: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if !skip.contains(&e.file_name().to_string_lossy().as_ref()) {
                walk_files(&p, skip, out);
            }
        } else {
            out.push(p);
        }
    }
}

fn rel_slash(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn extract_tag_inner<'a>(html: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let s = html.find(open)? + open.len();
    Some(&html[s..s + html[s..].find(close)?])
}

fn has_meta_description(html: &str, min_len: usize) -> bool {
    extract_tag_inner(html, r#"<meta name="description" content=""#, "\"")
        .is_some_and(|s| s.chars().count() >= min_len)
}

fn count_opening_tags(html: &str, tag: &str) -> usize {
    let (lower, needle, mut count, mut idx) = (html.to_ascii_lowercase(), format!("<{tag}"), 0, 0);
    while let Some(rel) = lower[idx..].find(&needle) {
        idx += rel + needle.len();
        if lower[idx..]
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c.is_ascii_whitespace())
        {
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_seo_checks_required_artifacts_and_rejects_stale_br() {
        let tmp =
            std::env::temp_dir().join(format!("oarchat_xtask_seo_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("compare")).expect("mkdir compare");
        fs::create_dir_all(tmp.join("docs")).expect("mkdir docs");

        fs::write(
            tmp.join("sitemap.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>https://oarchat.com/</loc><lastmod>2026-12-24</lastmod></url><url><loc>https://oarchat.com/pricing/</loc><lastmod>2026-12-24</lastmod></url><url><loc>https://oarchat.com/download/</loc><lastmod>2026-12-24</lastmod></url></urlset>"#,
        )
        .expect("write sitemap");
        fs::write(
            tmp.join("robots.txt"),
            "User-agent: *\nAllow: /\nDisallow: /oauth/\nUser-agent: OAI-SearchBot\nAllow: /\nSitemap: https://oarchat.com/sitemap.xml\n",
        )
        .expect("write robots");
        fs::write(tmp.join("llms.txt"), "# OarChat\n".repeat(60)).expect("write llms");
        fs::write(tmp.join("llms-full.txt"), "# OarChat Full\n".repeat(300))
            .expect("write llms-full");
        fs::write(tmp.join("compare/slack.md"), "# Slack\n".repeat(200)).expect("write slack.md");
        fs::write(
            tmp.join("compare/mattermost.md"),
            "# Mattermost\n".repeat(200),
        )
        .expect("write mattermost.md");
        fs::write(tmp.join("docs/index.md"), "# Docs\n".repeat(300)).expect("write docs.md");

        for i in 0..27 {
            let dir = if i == 0 {
                tmp.clone()
            } else {
                let d = tmp.join(format!("page-{i}"));
                fs::create_dir_all(&d).expect("mkdir page");
                d
            };
            fs::write(
                dir.join("index.html"),
                format!(
                    r#"<!doctype html><html><head><title>OarChat Page {i}</title><meta name="description" content="OarChat Pure Rust local-first team chat documentation page {i}"><link rel="canonical" href="https://oarchat.com/page-{i}/"><link rel="alternate" hreflang="en" href="https://oarchat.com/page-{i}/"><link rel="alternate" hreflang="x-default" href="https://oarchat.com/page-{i}/"><script type="application/ld+json">{{}}</script></head><body><h1>Page {i}</h1></body></html>"#
                ),
            )
            .expect("write html");
        }
        for auth_dir in ["verify", "reset", "invite", "oauth", "magic-link", "sso"] {
            let d = tmp.join(auth_dir);
            fs::create_dir_all(&d).expect("mkdir auth");
            fs::write(
                d.join("index.html"),
                r#"<!doctype html><html><head><meta name="robots" content="noindex, nofollow"><title>Auth</title></head><body><h1>Auth</h1></body></html>"#,
            )
            .expect("write auth html");
        }

        verify_seo(&tmp).expect("verify-seo should pass all 27+ English pages and rich endpoints");
        fs::write(
            tmp.join("sso/index.html"),
            r#"<!doctype html><html><head><meta name="robots" content="noindex, nofollow"></head><body><script src="/_pulse/f.js"></script></body></html>"#,
        )
        .expect("write tracker on auth page");
        assert!(
            verify_seo(&tmp).is_err(),
            "verify_seo must reject analytics/tracker scripts on noindex auth handoff pages"
        );
        fs::write(
            tmp.join("sso/index.html"),
            r#"<!doctype html><html><head><meta name="robots" content="noindex, nofollow"><title>Auth</title></head><body><h1>Auth</h1></body></html>"#,
        )
        .expect("restore clean auth html");
        fs::write(tmp.join("index.html.br"), b"stale-unhydrated-shell").expect("write stale br");
        assert!(
            verify_seo(&tmp).is_err(),
            "verify_seo must fail when stale index.html.br exists alongside SEO index.html"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ops_manifest_rejects_stale_source_fingerprint() {
        let tmp =
            std::env::temp_dir().join(format!("oarchat_xtask_ops_fp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("mkdir");
        fs::write(tmp.join("index.html"), "<html></html>").expect("write index");
        generate_ops_manifest(&tmp).expect("generate ops manifest");
        verify_ops_manifest(&tmp).expect("fresh manifest verifies cleanly");
        // Tamper source fingerprint to simulate editing apps/ops_console/src without rebuilding
        let mf_path = tmp.join("manifest.json");
        let mut map: BTreeMap<String, String> =
            serde_json::from_str(&fs::read_to_string(&mf_path).unwrap()).unwrap();
        map.insert(
            OPS_SOURCE_FINGERPRINT_KEY.to_string(),
            "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        );
        fs::write(&mf_path, serde_json::to_string_pretty(&map).unwrap()).unwrap();
        assert!(
            verify_ops_manifest(&tmp).is_err(),
            "ops-verify must fail when source fingerprint does not match current ops_console sources"
        );
        // Embedded host paths in .wasm artifacts must be rejected even if manifest matches.
        fs::write(tmp.join("sample.wasm"), b"\0asm/Users/alice/.cargo/src").expect("write wasm");
        generate_ops_manifest(&tmp).expect("regenerate ops manifest");
        assert!(
            verify_ops_manifest(&tmp).is_err(),
            "ops-verify must reject .wasm binaries embedding host /Users/ paths"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn web_manifest_rejects_missing_or_stale_source_fingerprint() {
        let tmp =
            std::env::temp_dir().join(format!("oarchat_xtask_web_fp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("mkdir");
        fs::write(tmp.join("index.html"), "<html></html>").expect("write index");
        generate_web_manifest(&tmp).expect("generate web manifest");
        verify_web_manifest(&tmp).expect("fresh web manifest verifies cleanly");

        let mf_path = tmp.join("manifest.json");
        let mut map: BTreeMap<String, String> =
            serde_json::from_str(&fs::read_to_string(&mf_path).unwrap()).unwrap();
        // Missing source fingerprint must fail (old un-fingerprinted manifests cannot pass).
        map.remove(OPS_SOURCE_FINGERPRINT_KEY);
        fs::write(&mf_path, serde_json::to_string_pretty(&map).unwrap()).unwrap();
        assert!(
            verify_web_manifest(&tmp).is_err(),
            "web-verify must fail when source fingerprint key is missing"
        );

        // Stale source fingerprint must fail (simulating edited apps/oarchat without `make web-build`).
        map.insert(
            OPS_SOURCE_FINGERPRINT_KEY.to_string(),
            "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        );
        fs::write(&mf_path, serde_json::to_string_pretty(&map).unwrap()).unwrap();
        assert!(
            verify_web_manifest(&tmp).is_err(),
            "web-verify must fail when source fingerprint does not match current web client sources"
        );

        // Embedded host paths in .wasm artifacts must be rejected even if manifest matches.
        fs::write(tmp.join("sample.wasm"), b"\0asm/Users/alice/.cargo/src").expect("write wasm");
        generate_web_manifest(&tmp).expect("regenerate web manifest");
        assert!(
            verify_web_manifest(&tmp).is_err(),
            "web-verify must reject .wasm binaries embedding host /Users/ paths"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ssim_diff_distinguishes_identical_and_corrupted_images() {
        let mut a = image::RgbImage::new(32, 32);
        let mut b = image::RgbImage::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let v = ((x * 8) % 255) as u8;
                a.put_pixel(x, y, image::Rgb([v, (y * 8) as u8, 128]));
                b.put_pixel(x, y, image::Rgb([255 - v, 255 - (y * 8) as u8, 127]));
            }
        }
        let da = image::DynamicImage::ImageRgb8(a.clone());
        let db = image::DynamicImage::ImageRgb8(b);
        let same = compute_ssim_and_delta(&da, &da);
        assert!((same.ssim - 1.0).abs() < 1e-6);
        assert!(same.mean_rgb_delta < 1e-6);
        let diff = compute_ssim_and_delta(&da, &db);
        assert!(
            diff.ssim < 0.2,
            "inverted image should have low SSIM, got {}",
            diff.ssim
        );
        assert!(diff.mean_rgb_delta > 40.0);
    }

    #[test]
    fn site_build_and_copy_reject_overlapping_ancestor_and_descendant_dirs() {
        let tmp = std::env::temp_dir().join(format!(
            "oarchat_xtask_copy_overlap_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let src = tmp.join("site").join("dist");
        fs::create_dir_all(src.join("assets")).expect("mkdir src");
        fs::write(src.join("index.html"), "<html>ok</html>").expect("write index");
        fs::write(src.join("assets/app.css"), "body{}").expect("write css");

        // Exact same dir is allowed as in-place build (no copy), but rejected by copy_dir_recursive.
        assert!(!validate_site_build_output_dir(&src, &src).unwrap());
        assert!(copy_dir_recursive(&src, &src).is_err());

        // Non-existent and existing descendants of src must be rejected before creating anything.
        let nested = src.join("nested").join("out");
        assert!(validate_site_build_output_dir(&src, &nested).is_err());
        assert!(copy_dir_recursive(&src, &nested).is_err());
        assert!(!nested.exists());
        assert!(validate_site_build_output_dir(&src, &src.join("assets")).is_err());
        assert!(copy_dir_recursive(&src, &src.join("assets")).is_err());
        assert!(validate_site_build_output_dir(&src, &src.join("foo/../bar")).is_err());

        // Ancestor of src (e.g., apps/site) must also be rejected.
        let ancestor = tmp.join("site");
        assert!(validate_site_build_output_dir(&src, &ancestor).is_err());
        assert!(copy_dir_recursive(&src, &ancestor).is_err());

        // Symlink pointing into src (directly or via `..` traversal) must be rejected
        // even when the leaf directory does not exist yet.
        #[cfg(unix)]
        {
            let link = tmp.join("dist-link");
            std::os::unix::fs::symlink(&src, &link).expect("create symlink");
            let via_link = link.join("nested-via-symlink");
            assert!(validate_site_build_output_dir(&src, &via_link).is_err());
            assert!(copy_dir_recursive(&src, &via_link).is_err());
            assert!(!src.join("nested-via-symlink").exists());

            // Exact reproduced bypass: link -> site/dist/assets, link/../new -> site/dist/new.
            let assets_link = tmp.join("assets-link");
            std::os::unix::fs::symlink(src.join("assets"), &assets_link)
                .expect("create assets symlink");
            let parent_into_dist = assets_link.join("..").join("new");
            assert!(
                validate_site_build_output_dir(&src, &parent_into_dist).is_err(),
                "link/../new pointing into dist must be rejected"
            );
            assert!(copy_dir_recursive(&src, &parent_into_dist).is_err());
            assert!(!src.join("new").exists());

            // link/../.. resolves to `site` (ancestor of `site/dist`) -> must be rejected.
            let parent_to_ancestor = assets_link.join("..").join("..");
            assert!(validate_site_build_output_dir(&src, &parent_to_ancestor).is_err());
            assert!(copy_dir_recursive(&src, &parent_to_ancestor).is_err());

            // Dangling symlink into dist + `../new-dangling` -> still resolves inside dist -> rejected.
            let dangling_link = tmp.join("dangling-link");
            std::os::unix::fs::symlink(src.join("does-not-exist"), &dangling_link)
                .expect("create dangling symlink");
            let via_dangling = dangling_link.join("..").join("new-dangling");
            assert!(validate_site_build_output_dir(&src, &via_dangling).is_err());
            assert!(copy_dir_recursive(&src, &via_dangling).is_err());

            // link/../../outside escapes to `site/outside` (disjoint from `site/dist`) -> allowed.
            let outside_via_link = assets_link.join("..").join("..").join("outside");
            assert!(validate_site_build_output_dir(&src, &outside_via_link).unwrap());
        }

        // Disjoint output directory succeeds and copies all files cleanly.
        let disjoint = tmp.join("custom-dist");
        assert!(validate_site_build_output_dir(&src, &disjoint).unwrap());
        copy_dir_recursive(&src, &disjoint).expect("disjoint copy should succeed");
        assert_eq!(
            fs::read_to_string(disjoint.join("index.html")).unwrap(),
            "<html>ok</html>"
        );
        assert_eq!(
            fs::read_to_string(disjoint.join("assets/app.css")).unwrap(),
            "body{}"
        );
        let _ = fs::remove_dir_all(&tmp);
    }
}
