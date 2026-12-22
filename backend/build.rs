use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

const OPS_SOURCE_FINGERPRINT_KEY: &str = "__source_fingerprint__";
const STUB: &str = "pub type EmbeddedOpsAsset = (&'static str, &'static [u8], Option<&'static [u8]>);\npub const OPS_CONSOLE_EMBEDDED: bool = false;\npub const OPS_CONSOLE_INDEX_HTML: &str = \"\";\npub fn lookup_ops_console_asset(_rel: &str) -> Option<EmbeddedOpsAsset> { None }\n";

fn mime_for(r: &str) -> &'static str {
    match r.rsplit_once('.').map(|(_, e)| e).unwrap_or("") {
        "wasm" => "application/wasm",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn rel_slash(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn compute_ops_source_fingerprint(root: &Path) -> Result<String, String> {
    let mut tracked = BTreeMap::new();
    let tracked_files = [
        "apps/Cargo.lock",
        "apps/ops_console/Cargo.toml",
        "apps/ops_console/nsh.json",
        "apps/crates/oarchat-theme/Cargo.toml",
        "apps/crates/oarchat-ui/Cargo.toml",
        "crates/oarchat-protocol/Cargo.toml",
        "crates/oarchat-protocol/src/lib.rs",
        "crates/oarchat-protocol/src/ops.rs",
    ];
    for rel in tracked_files {
        let p = root.join(rel);
        println!("cargo:rerun-if-changed={}", p.display());
        if !p.is_file() {
            return Err(format!(
                "Cannot compute ops_console source fingerprint: missing {}",
                p.display()
            ));
        }
        let bytes = fs::read(&p).map_err(|e| format!("Failed reading {}: {e}", p.display()))?;
        tracked.insert(rel.to_string(), bytes);
    }
    let src_dirs: [(&str, Option<&str>); 5] = [
        ("apps/ops_console/src", Some("rs")),
        ("apps/ops_console/assets", None),
        ("apps/crates/oarchat-theme/src", Some("rs")),
        ("apps/crates/oarchat-ui/src", Some("rs")),
        ("apps/crates/oarchat-ui/assets", None),
    ];
    for (rel_dir, ext_filter) in src_dirs {
        let src_dir = root.join(rel_dir);
        println!("cargo:rerun-if-changed={}", src_dir.display());
        if !src_dir.is_dir() {
            return Err(format!(
                "Missing tracked ops_console source directory: {}",
                src_dir.display()
            ));
        }
        let mut files = BTreeMap::new();
        collect(&src_dir, &src_dir, &mut files);
        for (_, path) in files.into_iter().filter(|(_, p)| {
            let not_hidden = p
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| !n.starts_with('.'));
            let ext_ok =
                ext_filter.is_none_or(|ext| p.extension().and_then(|s| s.to_str()) == Some(ext));
            not_hidden && ext_ok
        }) {
            let bytes =
                fs::read(&path).map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
            tracked.insert(rel_slash(&path, root), bytes);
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

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest_dir.join("assets/ops_console_dist");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("ops_console_embedded.rs");
    let require_dist = env::var_os("CARGO_FEATURE_REQUIRE_OPS_DIST").is_some();
    println!("cargo:rerun-if-changed=assets/ops_console_dist");
    let idx = dist.join("index.html");
    let manifest_path = dist.join("manifest.json");
    if !idx.exists() || !manifest_path.exists() {
        if require_dist {
            panic!(
                "Feature `require-ops-dist` is enabled but {} or {} is missing. Run `make ops-build` first.",
                idx.display(),
                manifest_path.display()
            );
        }
        fs::write(&out, STUB).unwrap();
        return;
    }

    println!("cargo:rerun-if-changed={}", manifest_path.display());
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", manifest_path.display()));
    let mut expected: BTreeMap<String, String> = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|e| panic!("Invalid JSON in {}: {e}", manifest_path.display()));
    let expected_fp = expected.remove(OPS_SOURCE_FINGERPRINT_KEY);

    let mut files = BTreeMap::new();
    collect(&dist, &dist, &mut files);
    files.remove("manifest.json");

    if require_dist {
        let Some(fp) = expected_fp.as_deref() else {
            panic!(
                "ops_console manifest {} missing `{OPS_SOURCE_FINGERPRINT_KEY}` — run `make ops-build`",
                manifest_path.display()
            );
        };
        let repo_root = manifest_dir
            .parent()
            .expect("backend/ must live under repository root");
        let actual_fp = compute_ops_source_fingerprint(repo_root)
            .unwrap_or_else(|e| panic!("ops_console fingerprint check failed: {e}"));
        if fp != actual_fp {
            panic!(
                "ops_console_dist is STALE relative to ops_console sources (manifest={fp}, current={actual_fp}) — run `make ops-build`"
            );
        }
    }

    // Verify exact 1:1 asset set and SHA-256 digests against manifest.json.
    if !expected.contains_key("index.html") {
        panic!(
            "ops_console manifest {} is missing required `index.html` entry — run `make ops-build`",
            manifest_path.display()
        );
    }
    let mut actual_hashes = BTreeMap::new();
    for (rel, path) in &files {
        let bytes = fs::read(path)
            .unwrap_or_else(|e| panic!("Failed to read ops asset {}: {e}", path.display()));
        actual_hashes.insert(rel.clone(), hex_bytes(&Sha256::digest(&bytes)));
    }
    if expected != actual_hashes {
        let mut diffs = Vec::new();
        for (rel, exp_hash) in &expected {
            match actual_hashes.get(rel) {
                None => diffs.push(format!("missing asset `{rel}`")),
                Some(act_hash) if act_hash != exp_hash => {
                    diffs.push(format!("sha256 mismatch for `{rel}`"))
                }
                _ => {}
            }
        }
        for rel in actual_hashes.keys() {
            if !expected.contains_key(rel) {
                diffs.push(format!("unmanifested asset `{rel}`"));
            }
        }
        panic!(
            "ops_console_dist failed manifest.json SHA-256 verification ({}) — run `make ops-build`",
            diffs.join(", ")
        );
    }

    let mut code = format!(
        "pub type EmbeddedOpsAsset = (&'static str, &'static [u8], Option<&'static [u8]>);\npub const OPS_CONSOLE_EMBEDDED: bool = true;\npub const OPS_CONSOLE_INDEX_HTML: &str = include_str!({:?});\npub fn lookup_ops_console_asset(rel: &str) -> Option<EmbeddedOpsAsset> {{\n    match rel {{\n",
        idx.to_string_lossy()
    );
    for rel in expected.keys() {
        if rel != "index.html" && !rel.ends_with(".br") {
            let p = &files[rel];
            let br_key = format!("{rel}.br");
            let br = if expected.contains_key(&br_key) {
                format!(
                    "Some(include_bytes!({:?}))",
                    files[&br_key].to_string_lossy()
                )
            } else {
                "None".into()
            };
            code.push_str(&format!(
                "        {rel:?} => Some(({:?}, include_bytes!({:?}), {br})),\n",
                mime_for(rel),
                p.to_string_lossy()
            ));
        }
    }
    code.push_str("        _ => None,\n    }\n}\n");
    fs::write(&out, code).unwrap();
}

fn collect(base: &Path, dir: &Path, out: &mut BTreeMap<String, PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        {
            let p = e.path();
            println!("cargo:rerun-if-changed={}", p.display());
            if p.is_dir() {
                collect(base, &p, out);
            } else if let Ok(r) = p.strip_prefix(base) {
                out.insert(r.to_string_lossy().replace('\\', "/"), p);
            }
        }
    }
}
