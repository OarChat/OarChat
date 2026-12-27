use axum::http::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const WEB_SOURCE_FINGERPRINT_KEY: &str = "__source_fingerprint__";

const WEB_CLIENT_CSP_PROD: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data: https:; media-src 'self' blob: data: https:; font-src 'self' data:; connect-src 'self' wss: https:; worker-src 'self' blob:; frame-ancestors 'none'; base-uri 'self'; object-src 'none'";
const WEB_CLIENT_CSP_DEV: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data: http: https:; media-src 'self' blob: data: http: https:; font-src 'self' data:; connect-src 'self' ws: wss: http: https:; worker-src 'self' blob:; frame-ancestors 'none'; base-uri 'self'; object-src 'none'";

#[derive(Debug, Clone)]
struct ValidatedAsset {
    mime: &'static str,
    path: PathBuf,
    br_path: Option<PathBuf>,
    immutable: bool,
}

#[derive(Debug)]
pub struct WebClientBundle {
    root_dir: PathBuf,
    index_html: Arc<String>,
    assets: HashMap<String, ValidatedAsset>,
}

fn mime_for(rel: &str) -> &'static str {
    match rel.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("") {
        "wasm" => "application/wasm",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn is_immutable_asset(rel: &str) -> bool {
    !matches!(
        rel,
        "index.html" | "manifest.webmanifest" | "manifest.json" | "favicon.ico" | "robots.txt"
    ) && !rel.ends_with(".webmanifest")
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn collect_regular_files(
    base: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, PathBuf>,
) -> anyhow::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            anyhow::bail!(
                "refusing symlink inside web client bundle: {}",
                path.display()
            );
        }
        if meta.is_dir() {
            collect_regular_files(base, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, path);
        }
    }
    Ok(())
}

fn set_static_headers(resp: &mut Response, pairs: &[(&'static str, &'static str)]) {
    let headers = resp.headers_mut();
    for &(name, value) in pairs {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
}

/// Parses an RFC 9110 §12.4.2 quality value (`qvalue`) scaled by 1000 (`0..=1000`).
/// `qvalue = ( "0" [ "." 0*3DIGIT ] ) / ( "1" [ "." 0*3("0") ] )`
fn parse_rfc9110_qvalue(raw: &str) -> Option<u16> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    match int_part {
        "0" => match frac_part {
            None | Some("") => Some(0),
            Some(f) if f.len() <= 3 && f.bytes().all(|b| b.is_ascii_digit()) => {
                let mut val: u16 = 0;
                let mut scale: u16 = 100;
                for b in f.bytes() {
                    val += u16::from(b - b'0') * scale;
                    scale /= 10;
                }
                Some(val)
            }
            _ => None,
        },
        "1" => match frac_part {
            None | Some("") => Some(1000),
            Some(f) if f.len() <= 3 && f.bytes().all(|b| b == b'0') => Some(1000),
            _ => None,
        },
        _ => None,
    }
}

/// Returns `true` only when `Accept-Encoding` explicitly accepts Brotli (`br`)
/// with a positive RFC 9110 quality weight (`q > 0`) and does not reject it (`q=0`).
pub(crate) fn accepts_brotli(headers: &HeaderMap) -> bool {
    let mut accepted = false;
    for header_val in headers.get_all(ACCEPT_ENCODING) {
        let Ok(raw) = header_val.to_str() else {
            continue;
        };
        for part in raw.split(',') {
            let mut segments = part.split(';');
            let Some(coding) = segments.next().map(str::trim) else {
                continue;
            };
            if !coding.eq_ignore_ascii_case("br") {
                continue;
            }
            let mut weight: Option<u16> = Some(1000);
            for param in segments {
                let trimmed = param.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Some((k, v)) = trimmed.split_once('=') else {
                    weight = None;
                    break;
                };
                if k.trim().eq_ignore_ascii_case("q") {
                    weight = parse_rfc9110_qvalue(v);
                }
            }
            match weight {
                Some(0) => return false,
                Some(_) => accepted = true,
                None => {}
            }
        }
    }
    accepted
}

impl WebClientBundle {
    pub fn discover_and_load(configured_dir: Option<&Path>) -> Option<Arc<Self>> {
        Self::discover_and_load_for_env(configured_dir, "production")
    }

    pub fn discover_and_load_for_env(
        configured_dir: Option<&Path>,
        app_env: &str,
    ) -> Option<Arc<Self>> {
        if let Some(explicit) = configured_dir {
            match Self::load_from_dir_for_env(explicit, app_env) {
                Ok(bundle) => {
                    tracing::info!(
                        dir = %bundle.root_dir.display(),
                        assets = bundle.assets.len(),
                        "loaded Pure Rust NSH Web Client bundle from WEB_CLIENT_DIR"
                    );
                    return Some(Arc::new(bundle));
                }
                Err(error) => {
                    tracing::warn!(
                        dir = %explicit.display(),
                        %error,
                        "WEB_CLIENT_DIR configured but failed to load; falling back to token landing page"
                    );
                    return None;
                }
            }
        }
        for candidate in [
            Path::new("/app/web_client_dist"),
            Path::new("backend/assets/web_client_dist"),
            Path::new("assets/web_client_dist"),
        ] {
            if candidate.join("index.html").is_file() {
                match Self::load_from_dir_for_env(candidate, app_env) {
                    Ok(bundle) => {
                        tracing::info!(
                            dir = %bundle.root_dir.display(),
                            assets = bundle.assets.len(),
                            "loaded Pure Rust NSH Web Client bundle"
                        );
                        return Some(Arc::new(bundle));
                    }
                    Err(error) => {
                        tracing::warn!(
                            dir = %candidate.display(),
                            %error,
                            "found web client directory but integrity check failed; skipping"
                        );
                    }
                }
            }
        }
        None
    }

    pub fn load_from_dir(dir: &Path) -> anyhow::Result<Self> {
        Self::load_from_dir_with_manifest_policy(dir, true)
    }

    pub fn load_from_dir_for_env(dir: &Path, app_env: &str) -> anyhow::Result<Self> {
        // Fail closed unless running in explicit local development mode.
        let require_manifest = app_env != "development";
        Self::load_from_dir_with_manifest_policy(dir, require_manifest)
    }

    fn load_from_dir_with_manifest_policy(
        dir: &Path,
        require_manifest: bool,
    ) -> anyhow::Result<Self> {
        let canonical_root = fs::canonicalize(dir)?;
        let index_path = canonical_root.join("index.html");
        anyhow::ensure!(
            index_path.is_file(),
            "missing index.html in {}",
            canonical_root.display()
        );
        let mut files = BTreeMap::new();
        collect_regular_files(&canonical_root, &canonical_root, &mut files)?;

        let manifest_path = canonical_root.join("manifest.json");
        let manifest_present = files.remove("manifest.json").is_some();
        if manifest_present {
            let raw = fs::read_to_string(&manifest_path)?;
            let mut expected: BTreeMap<String, String> = serde_json::from_str(&raw)?;
            expected.remove(WEB_SOURCE_FINGERPRINT_KEY);
            anyhow::ensure!(
                expected.contains_key("index.html"),
                "web client manifest.json missing index.html entry"
            );
            let mut actual = BTreeMap::new();
            for (rel, path) in &files {
                actual.insert(rel.clone(), hex_bytes(&Sha256::digest(fs::read(path)?)));
            }
            anyhow::ensure!(
                expected == actual,
                "web client bundle failed manifest.json SHA-256 verification"
            );
        } else if require_manifest {
            anyhow::bail!(
                "missing manifest.json in web client bundle {}",
                canonical_root.display()
            );
        } else {
            tracing::warn!(
                dir = %canonical_root.display(),
                "loading web client bundle without manifest.json in local development mode"
            );
        }

        let index_html = fs::read_to_string(&index_path)?;
        let mut assets = HashMap::new();
        for (rel, path) in &files {
            if rel == "index.html" || rel.ends_with(".br") || rel.ends_with(".gz") {
                continue;
            }
            let br_path = files.get(&format!("{rel}.br")).cloned();
            assets.insert(
                rel.clone(),
                ValidatedAsset {
                    mime: mime_for(rel),
                    path: path.clone(),
                    br_path,
                    immutable: is_immutable_asset(rel),
                },
            );
        }

        Ok(Self {
            root_dir: canonical_root,
            index_html: Arc::new(index_html),
            assets,
        })
    }

    pub fn asset_count(&self) -> usize {
        self.assets.len()
    }

    pub fn serve_index(&self, is_deployed_env: bool) -> Response {
        let csp = if is_deployed_env {
            WEB_CLIENT_CSP_PROD
        } else {
            WEB_CLIENT_CSP_DEV
        };
        let mut resp = (
            [
                (CONTENT_TYPE, "text/html; charset=utf-8"),
                (CACHE_CONTROL, "no-store"),
                (CONTENT_SECURITY_POLICY, csp),
            ],
            self.index_html.as_str().to_owned(),
        )
            .into_response();
        set_static_headers(
            &mut resp,
            &[
                ("x-frame-options", "DENY"),
                ("x-content-type-options", "nosniff"),
                ("referrer-policy", "no-referrer"),
                ("x-robots-tag", "noindex, nofollow"),
            ],
        );
        resp
    }

    pub async fn serve_asset(&self, raw_path: &str, headers: &HeaderMap) -> Response {
        let trimmed = raw_path.trim_start_matches('/');
        let Some(entry) = self.assets.get(trimmed) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let accepts_br = accepts_brotli(headers);
        let (target_path, is_br) = match (accepts_br, entry.br_path.as_ref()) {
            (true, Some(br)) => (br, true),
            _ => (&entry.path, false),
        };
        let Ok(bytes) = tokio::fs::read(target_path).await else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let cc = if entry.immutable {
            "public, max-age=31536000, immutable"
        } else {
            "public, max-age=300"
        };
        let mut resp = ([(CONTENT_TYPE, entry.mime), (CACHE_CONTROL, cc)], bytes).into_response();
        set_static_headers(
            &mut resp,
            &[
                ("x-content-type-options", "nosniff"),
                ("x-frame-options", "DENY"),
                ("referrer-policy", "no-referrer"),
                ("vary", "Accept-Encoding"),
            ],
        );
        if is_br {
            resp.headers_mut()
                .insert(CONTENT_ENCODING, HeaderValue::from_static("br"));
        }
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn web_client_bundle_serves_index_brotli_and_rejects_traversal() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let html = r#"<!doctype html><script type="application/json" id="nsh-app">{"rust":true,"base":"/assets/app/"}</script>"#;
        let wasm = b"\0asm\x01\0\0\0";
        let wasm_br = b"fake-brotli-wasm";
        let manifest_wm = br#"{"name":"OarChat"}"#;
        fs::write(dir.join("index.html"), html).unwrap();
        fs::write(dir.join("nsh.deadbeef.wasm"), wasm).unwrap();
        fs::write(dir.join("nsh.deadbeef.wasm.br"), wasm_br).unwrap();
        fs::write(dir.join("manifest.webmanifest"), manifest_wm).unwrap();

        let mut manifest = BTreeMap::new();
        for (name, data) in [
            ("index.html", html.as_bytes()),
            ("nsh.deadbeef.wasm", wasm.as_slice()),
            ("nsh.deadbeef.wasm.br", wasm_br.as_slice()),
            ("manifest.webmanifest", manifest_wm.as_slice()),
        ] {
            manifest.insert(name.to_string(), hex_bytes(&Sha256::digest(data)));
        }
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let bundle = WebClientBundle::load_from_dir(dir).expect("load valid bundle");
        assert_eq!(bundle.asset_count(), 2);

        let idx = bundle.serve_index(true);
        assert_eq!(idx.status(), StatusCode::OK);
        let csp = idx
            .headers()
            .get(CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(csp.contains("connect-src 'self' wss: https:"));
        assert!(csp.contains("media-src 'self' blob: data: https:"));
        assert_eq!(
            idx.headers().get("x-robots-tag").unwrap(),
            "noindex, nofollow"
        );

        let mut br_hdrs = HeaderMap::new();
        br_hdrs.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
        let wasm_resp = bundle.serve_asset("nsh.deadbeef.wasm", &br_hdrs).await;
        assert_eq!(wasm_resp.status(), StatusCode::OK);
        assert_eq!(
            wasm_resp.headers().get(CONTENT_TYPE).unwrap(),
            "application/wasm"
        );
        assert_eq!(wasm_resp.headers().get(CONTENT_ENCODING).unwrap(), "br");
        assert!(
            wasm_resp
                .headers()
                .get(CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("immutable")
        );

        let wm_resp = bundle
            .serve_asset("manifest.webmanifest", &HeaderMap::new())
            .await;
        assert_eq!(wm_resp.status(), StatusCode::OK);
        assert!(
            !wm_resp
                .headers()
                .get(CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("immutable")
        );

        let trav = bundle.serve_asset("../index.html", &HeaderMap::new()).await;
        assert_eq!(trav.status(), StatusCode::NOT_FOUND);
        let mf = bundle.serve_asset("manifest.json", &HeaderMap::new()).await;
        assert_eq!(mf.status(), StatusCode::NOT_FOUND);

        // RFC 9110 §12.5.3: explicit `br;q=0` rejection must receive raw uncompressed bytes.
        for rejected in [
            "br;q=0",
            "br; q=0.0",
            "br;q=0.000",
            "gzip, br;q=0, *;q=1",
            "brotli",
            "br2",
            "br;q=1.5",
            "br;q=invalid",
        ] {
            let mut hdrs = HeaderMap::new();
            hdrs.insert(ACCEPT_ENCODING, HeaderValue::from_static(rejected));
            let resp = bundle.serve_asset("nsh.deadbeef.wasm", &hdrs).await;
            assert_eq!(resp.status(), StatusCode::OK, "header={rejected}");
            assert!(
                resp.headers().get(CONTENT_ENCODING).is_none(),
                "Accept-Encoding: {rejected} must not serve Content-Encoding: br"
            );
            let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
            assert_eq!(body.as_ref(), wasm, "header={rejected}");
        }

        // Positive RFC 9110 q-values and case-insensitive `BR` must serve Brotli.
        for accepted in ["BR", "gzip, br;q=0.5", "br; q=0.001", "br;q=1.000"] {
            let mut hdrs = HeaderMap::new();
            hdrs.insert(ACCEPT_ENCODING, HeaderValue::from_static(accepted));
            let resp = bundle.serve_asset("nsh.deadbeef.wasm", &hdrs).await;
            assert_eq!(resp.status(), StatusCode::OK, "header={accepted}");
            assert_eq!(
                resp.headers().get(CONTENT_ENCODING).unwrap(),
                "br",
                "Accept-Encoding: {accepted} should serve Content-Encoding: br"
            );
        }

        // Multiple Accept-Encoding header lines: explicit `br;q=0` overrides earlier `br`.
        let mut multi_hdrs = HeaderMap::new();
        multi_hdrs.append(ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
        multi_hdrs.append(ACCEPT_ENCODING, HeaderValue::from_static("br;q=0"));
        assert!(!accepts_brotli(&multi_hdrs));
    }

    #[test]
    fn web_client_bundle_rejects_tampered_manifest() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        fs::write(dir.join("index.html"), "<html>ok</html>").unwrap();
        let mut manifest = BTreeMap::new();
        manifest.insert("index.html".to_string(), "00".repeat(32));
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        assert!(WebClientBundle::load_from_dir(dir).is_err());
    }

    #[test]
    fn web_client_bundle_fails_closed_when_manifest_missing_outside_dev() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        fs::write(dir.join("index.html"), "<html>unverified</html>").unwrap();

        assert!(WebClientBundle::load_from_dir(dir).is_err());
        assert!(WebClientBundle::load_from_dir_for_env(dir, "production").is_err());
        assert!(WebClientBundle::load_from_dir_for_env(dir, "staging").is_err());
        assert!(WebClientBundle::load_from_dir_for_env(dir, "test").is_err());
        assert!(WebClientBundle::load_from_dir_for_env(dir, "").is_err());
        assert!(WebClientBundle::load_from_dir_for_env(dir, "development").is_ok());
    }

    #[tokio::test]
    async fn real_web_client_dist_loads_and_serves_nsh_assets_when_present() {
        let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/web_client_dist");
        if !dist.join("index.html").is_file() {
            return;
        }
        let bundle =
            WebClientBundle::load_from_dir(&dist).expect("real web_client_dist must verify");
        assert!(bundle.asset_count() > 5);

        let idx = bundle.serve_index(true);
        assert_eq!(idx.status(), StatusCode::OK);
        let body = axum::body::to_bytes(idx.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read index html");
        let html = std::str::from_utf8(&body).expect("utf-8 html");
        assert!(
            html.contains(r#""rust":true"#) && html.contains("/assets/app/"),
            "web_client index.html must boot the Pure Rust NSH WASM bundle from /assets/app/"
        );
        let wasm_rel = html
            .split(r#""wasm":"/assets/app/"#)
            .nth(1)
            .and_then(|s| s.split('"').next())
            .expect("wasm entry in nsh-app json");
        let mut br_hdrs = HeaderMap::new();
        br_hdrs.insert(ACCEPT_ENCODING, HeaderValue::from_static("br"));
        let wasm_resp = bundle.serve_asset(wasm_rel, &br_hdrs).await;
        assert_eq!(wasm_resp.status(), StatusCode::OK);
        assert_eq!(
            wasm_resp.headers().get(CONTENT_TYPE).unwrap(),
            "application/wasm"
        );
        assert_eq!(wasm_resp.headers().get(CONTENT_ENCODING).unwrap(), "br");
    }

    #[test]
    fn dockerfile_and_dockerignore_include_all_web_client_fingerprint_sources() {
        let dockerfile = include_str!("../Dockerfile");
        let web_verify_pos = dockerfile
            .find("web-verify")
            .expect("Dockerfile must run xtask web-verify");
        for required_copy in [
            "COPY apps/Cargo.toml ./apps/Cargo.toml",
            "COPY apps/Cargo.lock ./apps/Cargo.lock",
            "COPY apps/crates/oarchat-theme ./apps/crates/oarchat-theme",
            "COPY apps/crates/oarchat-i18n ./apps/crates/oarchat-i18n",
            "COPY apps/crates/oarchat-markdown ./apps/crates/oarchat-markdown",
            "COPY apps/crates/oarchat-core ./apps/crates/oarchat-core",
            "COPY apps/crates/oarchat-ui ./apps/crates/oarchat-ui",
            "COPY apps/crates/oarchat-views ./apps/crates/oarchat-views",
            "COPY apps/oarchat ./apps/oarchat",
        ] {
            let pos = dockerfile.find(required_copy).unwrap_or_else(|| {
                panic!(
                    "Dockerfile must include `{required_copy}` for web-verify source fingerprint"
                )
            });
            assert!(
                pos < web_verify_pos,
                "Dockerfile must run `{required_copy}` before `web-verify`"
            );
        }
        let analytics_verify_pos = dockerfile
            .find("analytics-sdk-verify")
            .expect("Dockerfile must run xtask analytics-sdk-verify");
        let notices_copy = "COPY Cargo.toml Cargo.lock THIRD_PARTY_NOTICES ./";
        let notices_pos = dockerfile
            .find(notices_copy)
            .expect("Dockerfile must copy THIRD_PARTY_NOTICES for analytics-sdk-verify");
        assert!(
            notices_pos < analytics_verify_pos,
            "Dockerfile must copy THIRD_PARTY_NOTICES before analytics-sdk-verify"
        );
        assert!(
            dockerfile.contains(
                "COPY --from=builder /usr/src/oarchat/THIRD_PARTY_NOTICES /app/THIRD_PARTY_NOTICES"
            ),
            "runtime image must include THIRD_PARTY_NOTICES for MIT attribution compliance"
        );
        let dockerignore = include_str!("../../.dockerignore");
        for line in [
            "!THIRD_PARTY_NOTICES",
            "!apps/Cargo.toml",
            "!apps/Cargo.lock",
            "!apps/crates/",
            "!apps/crates/**",
            "!apps/oarchat/",
            "!apps/oarchat/**",
        ] {
            assert!(
                dockerignore.lines().any(|l| l.trim() == line),
                "root .dockerignore must allowlist {line} for Docker build verification"
            );
        }
    }
}
