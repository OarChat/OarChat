use anyhow::{Result as Res, anyhow, bail};
use async_trait::async_trait;
use axum::body::Bytes;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::{Method, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::fs;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

type HmacSha256 = Hmac<Sha256>;
pub type ByteStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send>>;
pub type UploadProgressCallback = std::sync::Arc<dyn Fn(usize) + Send + Sync>;
type Prog = Option<UploadProgressCallback>;
type OptPut = Option<PresignedPut>;
type KeySet = HashSet<String>;
type UtcDt = DateTime<Utc>;
type StrMap = BTreeMap<String, String>;
const EMPTY_SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

macro_rules! chk {
    ($($c:expr => $fmt:literal $(, $a:expr)*);+ $(;)?) => { $(if !($c) { bail!($fmt $(, $a)*); })+ };
}
macro_rules! fns {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! mfns {
    ($($(#[$m:meta])* $v:vis fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n(&$s $(, $a: $t)*) $(-> $r)? { $b })+
    };
}
macro_rules! amfns {
    ($($v:vis async fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) -> $r:ty => $b:expr;)+) => {
        $($v async fn $n(&$s $(, $a: $t)*) -> $r { $b })+
    };
}
macro_rules! storage_impl {
    ($ty:ty { $(async fn $an:ident(&$as:ident $(, $aa:ident : $at:ty)*) -> $ar:ty => $ab:expr;)+ } { $(fn $sn:ident(&$ss:ident $(, $sa:ident : $st:ty)*) -> $sr:ty => $sb:expr;)+ }) => {
        #[async_trait]
        impl Storage for $ty {
            $(async fn $an(&$as $(, $aa: $at)*) -> $ar { $ab })+
            $(fn $sn(&$ss $(, $sa: $st)*) -> $sr { $sb })+
        }
    };
}

fns! {
    fn is_valid_storage_key(k: &str) -> bool => !k.is_empty() && k.len() <= 128 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    fn head_size(size: u64) -> HeadObjectInfo => HeadObjectInfo { size, etag: None, checksum_sha256: None, content_encoding: None, content_type: None };
    fn once_stream(b: Vec<u8>) -> ByteStream => Box::pin(futures_util::stream::once(async move { Ok(Bytes::from(b)) }));
    fn resp_stream(r: Response) -> ByteStream => Box::pin(futures_util::TryStreamExt::map_err(r.bytes_stream(), std::io::Error::other));
    fn hex_sha256(b: &[u8]) -> String => hex::encode(Sha256::digest(b));
    fn ensure_ok(r: Response, op: &str) -> Res<Response> => if r.status().is_success() { Ok(r) } else { bail!("S3 {op} failed with status {}", r.status()) };
    pub fn sha256_hex_to_base64(hex_str: &str) -> Res<String> => hex::decode(hex_str.trim()).map_err(|_| anyhow!("invalid sha256 hex checksum")).and_then(|raw| if raw.len() == 32 { Ok(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw)) } else { bail!("sha256 checksum must decode to 32 bytes") });
    fn hmac_sha256(k: &[u8], d: &[u8]) -> Res<Vec<u8>> => HmacSha256::new_from_slice(k).map_err(|_| anyhow!("invalid HMAC key")).map(|mut m| { m.update(d); m.finalize().into_bytes().to_vec() });
    fn uri_encode(s: &str) -> String => s.bytes().fold(String::with_capacity(s.len()), |mut o, b| { if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { o.push(b as char); } else { o.push_str(&format!("%{b:02X}")); } o });
    pub fn is_active_web_content(mime: &str, filename: Option<&str>) -> bool => {
        let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let active_mime = base.is_empty()
            || matches!(
                base.as_str(),
                "text/html"
                    | "application/xhtml+xml"
                    | "image/svg+xml"
                    | "text/javascript"
                    | "application/javascript"
                    | "application/x-javascript"
                    | "text/ecmascript"
                    | "application/ecmascript"
                    | "text/xml"
                    | "application/xml"
                    | "text/xsl"
                    | "application/xslt+xml"
                    | "text/cache-manifest"
                    | "application/x-shockwave-flash"
                    | "message/rfc822"
                    | "multipart/related"
            )
            || base.ends_with("+xml");
        let active_ext = filename
            .map(|name| {
                name.chars()
                    .filter(|&c| {
                        !c.is_control()
                            && !matches!(
                                c,
                                '\u{00AD}'
                                    | '\u{034F}'
                                    | '\u{061C}'
                                    | '\u{115F}'..='\u{1160}'
                                    | '\u{17B4}'..='\u{17B5}'
                                    | '\u{180E}'
                                    | '\u{200B}'..='\u{200F}'
                                    | '\u{202A}'..='\u{202E}'
                                    | '\u{2060}'..='\u{206F}'
                                    | '\u{3164}'
                                    | '\u{FEFF}'
                                    | '\u{FFA0}'
                                    | '\u{FFF0}'..='\u{FFFF}'
                                    | '\u{E0000}'..='\u{E007F}'
                            )
                    })
                    .collect::<String>()
            })
            .and_then(|clean| {
                let trimmed = clean.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
                trimmed
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.trim().to_ascii_lowercase())
            })
            .is_some_and(|ext| {
                matches!(
                    ext.as_str(),
                    "html"
                        | "htm"
                        | "xhtml"
                        | "xht"
                        | "shtml"
                        | "mhtml"
                        | "mht"
                        | "svg"
                        | "svgz"
                        | "js"
                        | "mjs"
                        | "cjs"
                        | "xml"
                        | "xsl"
                        | "xslt"
                        | "swf"
                        | "hta"
                        | "eml"
                )
            });
        active_mime || active_ext
    };
    pub fn safe_storage_content_type(mime: &str, filename: Option<&str>) -> String => {
        if is_active_web_content(mime, filename) {
            return "application/octet-stream".into();
        }
        let base = mime.split(';').next().unwrap_or("").trim();
        if base.is_empty()
            || base.len() > 128
            || !base.contains('/')
            || !base.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b'"' | b'\\'))
        {
            return "application/octet-stream".into();
        }
        base.to_ascii_lowercase()
    };
    pub fn is_safe_inline_image_mime(mime: &str) -> bool => {
        let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        matches!(
            base.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif" | "image/avif"
        )
    };
    pub fn normalize_s3_target_key(endpoint: &str, bucket: &str) -> (String, String) => {
        let (ep, bkt) = (endpoint.trim().trim_end_matches('/'), bucket.trim());
        if !ep.is_empty() && !bkt.is_empty() && let Ok(mut u) = Url::parse(ep) && let Some(h) = u.host_str() {
            let hl = h.to_ascii_lowercase();
            if hl.ends_with(".myqcloud.com") {
                if let Some(s) = hl.strip_prefix(&format!("{}.", bkt.to_ascii_lowercase())).filter(|s| !s.is_empty() && !s.starts_with('.')) {
                    let _ = u.set_host(Some(s));
                }
                return (u.as_str().trim_end_matches('/').into(), bkt.into());
            }
        }
        (ep.into(), bkt.into())
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadObjectInfo {
    pub size: u64,
    pub etag: Option<String>,
    pub checksum_sha256: Option<String>,
    pub content_encoding: Option<String>,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresignedPut {
    pub url: String,
    pub headers: StrMap,
}

fn reader_stream<R: AsyncRead + Unpin + Send + 'static>(r: R, cb: Prog) -> ByteStream {
    Box::pin(futures_util::stream::try_unfold(
        (r, cb),
        |(mut r, cb)| async move {
            let mut buf = vec![0u8; 65536];
            match r.read(&mut buf).await? {
                0 => Ok::<_, std::io::Error>(None),
                n => {
                    if let Some(ref f) = cb {
                        f(n);
                    }
                    buf.truncate(n);
                    Ok(Some((Bytes::from(buf), (r, cb))))
                }
            }
        },
    ))
}

#[async_trait]
pub trait Storage: Send + Sync {
    async fn put(&self, k: &str, b: &[u8]) -> Res<()>;
    async fn put_bytes(&self, k: &str, b: Bytes) -> Res<()> {
        self.put(k, &b).await
    }
    async fn put_file(&self, k: &str, p: &Path, _s: u64, _h: &str) -> Res<()> {
        self.put(k, &fs::read(p).await?).await
    }
    async fn put_file_with_progress(&self, k: &str, p: &Path, s: u64, h: &str, c: Prog) -> Res<()> {
        if let Some(ref f) = c {
            f(0);
        }
        self.put_file(k, p, s, h).await
    }
    async fn get(&self, k: &str) -> Res<Vec<u8>>;
    async fn get_stream(&self, k: &str) -> Res<ByteStream> {
        Ok(once_stream(self.get(k).await?))
    }
    async fn get_range_stream(&self, k: &str, a: u64, b: u64) -> Res<ByteStream> {
        let data = self.get(k).await?;
        let len = data.len() as u64;
        chk! { a < len && b >= a => "byte range out of bounds"; }
        Ok(once_stream(
            data[a as usize..=b.min(len - 1) as usize].to_vec(),
        ))
    }
    async fn delete(&self, k: &str) -> Res<()>;
    async fn exists(&self, _k: &str) -> Res<bool> {
        Ok(false)
    }
    async fn head_object(&self, k: &str) -> Res<Option<HeadObjectInfo>> {
        Ok(self.get(k).await.ok().map(|b| head_size(b.len() as u64)))
    }
    mfns! {
        fn presign_put(&self, _k: &str, _s: u64, _c: &str, _h: &str, _e: u64) -> Res<OptPut> => Ok(None);
        fn presign_get(&self, _k: &str, _e: u64) -> Res<Option<String>> => Ok(None);
        fn presign_get_with_headers(&self, k: &str, e: u64, _response_disposition: Option<&str>, _response_content_type: Option<&str>) -> Res<Option<String>> => self.presign_get(k, e);
        fn backend_kind(&self) -> &'static str => "custom";
        fn target_label(&self) -> String => "custom".into();
        fn s3_location(&self) -> Option<(&str, &str)> => None;
    }
}

pub struct LocalStorage {
    root: PathBuf,
}

impl LocalStorage {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    mfns! {
        fn path_for(&self, k: &str) -> Res<PathBuf> => if is_valid_storage_key(k) { Ok(self.root.join(k)) } else { bail!("invalid storage key") };
    }
    amfns! {
        pub async fn cleanup_temp_files(&self, max_age: Duration) -> Res<usize> => self.sweep(max_age, true, None).await;
        pub async fn cleanup_unreferenced_objects(&self, r: &KeySet, a: Duration) -> Res<usize> => self.sweep(a, false, Some(r)).await;
    }

    async fn sweep(&self, age: Duration, tmp: bool, keep: Option<&KeySet>) -> Res<usize> {
        let mut dir = match fs::read_dir(&self.root).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let (mut rm, now) = (0, SystemTime::now());
        while let Some(ent) = dir.next_entry().await? {
            let p = ent.path();
            let Some(n) = p.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if (p.extension().and_then(|v| v.to_str()) == Some("tmp")) != tmp
                || keep.is_some_and(|s| s.contains(n))
            {
                continue;
            }
            if ent
                .metadata()
                .await
                .and_then(|m| m.modified())
                .is_ok_and(|m| now.duration_since(m).unwrap_or_default() >= age)
                && fs::remove_file(p).await.is_ok()
            {
                rm += 1;
            }
        }
        Ok(rm)
    }

    async fn write_atomic(&self, k: &str, mut rd: impl AsyncRead + Unpin, cb: &Prog) -> Res<()> {
        fs::create_dir_all(&self.root).await?;
        let (path, tmp) = (
            self.path_for(k)?,
            self.root
                .join(format!("{k}.{}.tmp", uuid::Uuid::new_v4().simple())),
        );
        let res: Res<()> = async {
            let (mut dst, mut buf) = (fs::File::create(&tmp).await?, vec![0u8; 65536]);
            loop {
                let n = rd.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                dst.write_all(&buf[..n]).await?;
                if let Some(f) = cb {
                    f(n);
                }
            }
            dst.flush().await?;
            dst.sync_all().await?;
            drop(dst);
            fs::rename(&tmp, &path).await.map_err(Into::into)
        }
        .await;
        if res.is_err() {
            let _ = fs::remove_file(&tmp).await;
        }
        res
    }
}

storage_impl!(LocalStorage {
    async fn put(&self, k: &str, b: &[u8]) -> Res<()> => self.write_atomic(k, b, &None).await;
    async fn get(&self, k: &str) -> Res<Vec<u8>> => fs::read(self.path_for(k)?).await.map_err(Into::into);
    async fn put_file(&self, k: &str, p: &Path, s: u64, h: &str) -> Res<()> => self.put_file_with_progress(k, p, s, h, None).await;
    async fn put_file_with_progress(&self, k: &str, p: &Path, _s: u64, _h: &str, c: Prog) -> Res<()> => {
        fs::create_dir_all(&self.root).await?;
        if fs::rename(p, &self.path_for(k)?).await.is_ok() {
            if let Some(ref f) = c { f(1); }
            return Ok(());
        }
        self.write_atomic(k, fs::File::open(p).await?, &c).await
    };
    async fn get_stream(&self, k: &str) -> Res<ByteStream> => fs::File::open(self.path_for(k)?).await.map(|f| reader_stream(f, None)).map_err(Into::into);
    async fn get_range_stream(&self, k: &str, a: u64, b: u64) -> Res<ByteStream> => {
        chk! { b >= a => "invalid byte range"; }
        let mut f = fs::File::open(self.path_for(k)?).await?;
        let len = f.metadata().await?.len();
        chk! { a < len => "byte range start {a} exceeds file length {len}"; }
        let cnt = (b.min(len - 1) - a).checked_add(1).ok_or_else(|| anyhow!("range overflow"))?;
        f.seek(std::io::SeekFrom::Start(a)).await?;
        Ok(reader_stream(f.take(cnt), None))
    };
    async fn delete(&self, k: &str) -> Res<()> => match fs::remove_file(self.path_for(k)?).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    };
    async fn exists(&self, k: &str) -> Res<bool> => Ok(self.head_object(k).await?.is_some());
    async fn head_object(&self, k: &str) -> Res<Option<HeadObjectInfo>> => match fs::metadata(self.path_for(k)?).await {
        Ok(m) => Ok(m.is_file().then(|| head_size(m.len()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    };
} {
    fn backend_kind(&self) -> &'static str => "local";
    fn target_label(&self) -> String => self.root.display().to_string();
});

#[derive(Clone)]
pub struct S3Config {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"[REDACTED]")
            .finish()
    }
}

pub struct S3Storage {
    client: reqwest::Client,
    endpoint: Url,
    raw_endpoint: String,
    bucket: String,
    region: String,
    access_key_id: String,
    secret_access_key: String,
    virtual_host: bool,
}

impl S3Storage {
    fn parse_and_prepare_config(
        cfg: S3Config,
    ) -> Res<(Url, String, String, String, String, String, bool)> {
        let (mut ep, bucket) = (
            Url::parse(cfg.endpoint.trim())?,
            cfg.bucket.trim().to_string(),
        );
        let hl = ep.host_str().unwrap_or_default().to_ascii_lowercase();
        let (ak, sk) = (
            cfg.access_key_id.trim().to_string(),
            cfg.secret_access_key.trim().to_string(),
        );
        chk! {
            matches!(ep.scheme(), "http" | "https") => "S3_ENDPOINT must use http or https";
            !hl.is_empty() => "S3_ENDPOINT must include a valid host";
            ep.username().is_empty() && ep.password().is_none() => "S3_ENDPOINT must not contain credentials";
            ep.query().is_none() && ep.fragment().is_none() => "S3_ENDPOINT must not contain a query or fragment";
            !bucket.is_empty() && !bucket.contains('/') => "S3_BUCKET must be non-empty";
            !ak.is_empty() && !sk.is_empty() => "S3 credentials are required";
        }
        let (raw_endpoint, _) = normalize_s3_target_key(&cfg.endpoint, &bucket);
        let virtual_host = if hl.starts_with(&format!("{}.", bucket.to_ascii_lowercase())) {
            true
        } else if hl.ends_with(".myqcloud.com") {
            let vh = format!("{bucket}.{hl}");
            ep.set_host(Some(&vh))
                .map_err(|_| anyhow!("invalid S3 host `{vh}`"))?;
            true
        } else {
            false
        };
        let r = cfg.region.trim();
        let region = if r.is_empty() { "auto" } else { r }.into();
        Ok((ep, raw_endpoint, bucket, region, ak, sk, virtual_host))
    }

    /// Operator opt-in (`S3_ALLOW_PRIVATE_ENDPOINT=true`) permitting self-hosted MinIO /
    /// internal VPC S3 endpoints on RFC 1918 / ULA / `.internal` addresses while STILL
    /// unconditionally blocking cloud metadata (`169.254.169.254`, `metadata.google.internal`).
    pub fn allow_private_endpoint_from_env() -> bool {
        std::env::var("S3_ALLOW_PRIVATE_ENDPOINT")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    }

    pub fn from_config(cfg: S3Config) -> Res<Self> {
        Self::from_config_for_env(cfg, "development")
    }

    /// Builds an `S3Storage` client with SSRF endpoint validation, disabled redirects/proxies
    /// (unless `S3_HTTPS_PROXY` is explicitly configured), and a connection-time
    /// `SsrfSafeDnsResolver` that validates every resolved IP on every connection attempt
    /// (eliminating DNS rebinding while handling CDN/cloud IP rotation).
    pub fn from_config_for_env(cfg: S3Config, app_env: &str) -> Res<Self> {
        let (ep, raw_endpoint, bucket, region, ak, sk, virtual_host) =
            Self::parse_and_prepare_config(cfg)?;
        let allow_private_lan = Self::allow_private_endpoint_from_env();
        let allow_loopback = !crate::config::is_deployed_env(app_env);
        crate::dynamic_config::validate_endpoint_ssrf_static_with_private_lan(
            ep.as_str(),
            "S3_ENDPOINT",
            app_env,
            true,
            allow_private_lan,
        )
        .map_err(|e| anyhow!("{}", e.message()))?;
        crate::net_guard::ensure_ssrf_safe_url_with_private_lan(
            &ep,
            allow_loopback,
            allow_private_lan,
        )
        .map_err(|e| anyhow!("S3_ENDPOINT rejected: {e}"))?;
        let d30 = Duration::from_secs(30);
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(std::sync::Arc::new(
                crate::net_guard::SsrfSafeDnsResolver::with_private_lan(
                    allow_loopback,
                    allow_private_lan,
                ),
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .tcp_keepalive(Some(d30))
            .pool_idle_timeout(Some(d30))
            .no_gzip()
            .no_brotli()
            .no_deflate();
        if let Some(proxy_url) = std::env::var("S3_HTTPS_PROXY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            builder = builder.proxy(
                reqwest::Proxy::all(&proxy_url)
                    .map_err(|e| anyhow!("invalid S3_HTTPS_PROXY: {e}"))?,
            );
        } else {
            builder = builder.no_proxy();
        }
        let client = builder.build()?;
        Ok(Self {
            client,
            endpoint: ep,
            raw_endpoint,
            bucket,
            region,
            access_key_id: ak,
            secret_access_key: sk,
            virtual_host,
        })
    }

    /// Builds an `S3Storage` instance after resolving DNS, rejecting SSRF-forbidden IP
    /// addresses (private, link-local/cloud metadata, NAT64, 6to4, Teredo, etc.),
    /// disabling redirects/proxies, pinning resolved addresses, and enforcing a
    /// connection-time `SsrfSafeDnsResolver`.
    pub async fn from_config_ssrf_safe(
        cfg: S3Config,
        require_https: bool,
        allow_loopback: bool,
    ) -> Res<Self> {
        let (ep, raw_endpoint, bucket, region, ak, sk, virtual_host) =
            Self::parse_and_prepare_config(cfg)?;
        let allow_private_lan = Self::allow_private_endpoint_from_env();
        if require_https && !allow_private_lan {
            chk! { ep.scheme() == "https" => "S3_ENDPOINT must use https in production"; }
        }
        let (host, addrs) = crate::net_guard::resolve_ssrf_safe_addrs_with_private_lan(
            &ep,
            allow_loopback,
            allow_private_lan,
        )
        .await?;
        let d30 = Duration::from_secs(30);
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(std::sync::Arc::new(
                crate::net_guard::SsrfSafeDnsResolver::with_private_lan(
                    allow_loopback,
                    allow_private_lan,
                ),
            ))
            .resolve_to_addrs(&host, &addrs)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .tcp_keepalive(Some(d30))
            .pool_idle_timeout(Some(d30))
            .no_gzip()
            .no_brotli()
            .no_deflate();
        if let Some(proxy_url) = std::env::var("S3_HTTPS_PROXY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            builder = builder.proxy(
                reqwest::Proxy::all(&proxy_url)
                    .map_err(|e| anyhow!("invalid S3_HTTPS_PROXY: {e}"))?,
            );
        } else {
            builder = builder.no_proxy();
        }
        let client = builder.build()?;
        Ok(Self {
            client,
            endpoint: ep,
            raw_endpoint,
            bucket,
            region,
            access_key_id: ak,
            secret_access_key: sk,
            virtual_host,
        })
    }

    mfns! {
        fn host_header(&self) -> String => self.endpoint.port().map_or_else(|| self.endpoint.host_str().unwrap_or_default().into(), |p| format!("{}:{p}", self.endpoint.host_str().unwrap_or_default()));
        #[allow(dead_code)]
        fn sign_headers(&self, m: &str, u: &str, h: &str, t: UtcDt) -> Res<(String, String)> => self.sign_headers_with_extra(m, u, h, &[], t);
        pub fn presign_url(&self, m: &str, k: &str, exp: u64, now: UtcDt) -> Res<String> => self.presign_q_with_params(m, k, "host", &format!("host:{}\n", self.host_header()), &[], exp, now);
        pub fn presign_get_url(&self, k: &str, exp: u64, response_disposition: Option<&str>, response_content_type: Option<&str>, now: UtcDt) -> Res<String> => {
            let mut extra: Vec<(&str, &str)> = Vec::with_capacity(2);
            let disp = response_disposition.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("attachment");
            extra.push(("response-content-disposition", disp));
            if let Some(ct) = response_content_type.map(str::trim).filter(|s| !s.is_empty()) {
                extra.push(("response-content-type", ct));
            }
            self.presign_q_with_params("GET", k, "host", &format!("host:{}\n", self.host_header()), &extra, exp, now)
        };
        fn object_url_and_canonical_uri(&self, k: &str) -> Res<(Url, String)> => {
            chk! { is_valid_storage_key(k) => "invalid storage key"; }
            let (bp, ek) = (self.endpoint.path().trim_end_matches('/'), uri_encode(k));
            let uri = if self.virtual_host { format!("{bp}/{ek}") } else { format!("{bp}/{}/{ek}", uri_encode(&self.bucket)) };
            let mut url = self.endpoint.clone();
            url.set_path(&uri);
            url.set_query(None);
            Ok((url, uri))
        };
        fn sign_creq(&self, now: UtcDt, creq: &str) -> Res<(String, String, String)> => {
            let (amz, ds) = (now.format("%Y%m%dT%H%M%SZ").to_string(), now.format("%Y%m%d").to_string());
            let scope = format!("{ds}/{}/s3/aws4_request", self.region);
            let sts = format!("AWS4-HMAC-SHA256\n{amz}\n{scope}\n{}", hex_sha256(creq.as_bytes()));
            let k = [self.region.as_bytes(), b"s3", b"aws4_request"].into_iter().try_fold(hmac_sha256(format!("AWS4{}", self.secret_access_key).as_bytes(), ds.as_bytes())?, |acc, p| hmac_sha256(&acc, p))?;
            Ok((amz, scope, hex::encode(hmac_sha256(&k, sts.as_bytes())?)))
        };
        fn sign_headers_with_extra(&self, m: &str, uri: &str, hash: &str, extra: &[(&str, &str)], now: UtcDt) -> Res<(String, String)> => {
            let mut hdrs = StrMap::from([("host".into(), self.host_header()), ("x-amz-content-sha256".into(), hash.into()), ("x-amz-date".into(), now.format("%Y%m%dT%H%M%SZ").to_string())]);
            for (k, v) in extra { hdrs.insert(k.trim().to_ascii_lowercase(), v.trim().into()); }
            let ch: String = hdrs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
            let sh = hdrs.keys().map(String::as_str).collect::<Vec<_>>().join(";");
            let (amz, scope, sig) = self.sign_creq(now, &format!("{m}\n{uri}\n\n{ch}\n{sh}\n{hash}"))?;
            Ok((amz, format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={sh}, Signature={sig}", self.access_key_id)))
        };
        #[allow(clippy::too_many_arguments)]
        fn presign_q_with_params(&self, m: &str, k: &str, sh: &str, ch: &str, extra_query: &[(&str, &str)], exp: u64, now: UtcDt) -> Res<String> => {
            let (mut url, uri) = self.object_url_and_canonical_uri(k)?;
            let (amz, exp_s, cred) = (now.format("%Y%m%dT%H%M%SZ").to_string(), exp.clamp(1, 604_800).to_string(), format!("{}/{}/{}/s3/aws4_request", self.access_key_id, now.format("%Y%m%d"), self.region));
            let mut params: Vec<(String, String)> = [
                ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
                ("X-Amz-Credential", &cred),
                ("X-Amz-Date", &amz),
                ("X-Amz-Expires", &exp_s),
                ("X-Amz-SignedHeaders", sh),
            ]
            .into_iter()
            .chain(extra_query.iter().copied())
            .map(|(a, b)| (uri_encode(a), uri_encode(b)))
            .collect();
            params.sort();
            let cq = params
                .iter()
                .map(|(a, b)| format!("{a}={b}"))
                .collect::<Vec<_>>()
                .join("&");
            let (_, _, sig) = self.sign_creq(now, &format!("{m}\n{uri}\n{cq}\n{ch}\n{sh}\nUNSIGNED-PAYLOAD"))?;
            url.set_query(Some(&format!("{cq}&X-Amz-Signature={sig}")));
            Ok(url.into())
        };
        pub fn presign_put_url(&self, k: &str, len: u64, ct: &str, sha: &str, exp: u64, now: UtcDt) -> Res<PresignedPut> => {
            let b64 = sha256_hex_to_base64(sha)?;
            let safe_ct = safe_storage_content_type(ct, None);
            let url = self.presign_q_with_params(
                "PUT",
                k,
                "content-length;content-type;host;x-amz-checksum-sha256",
                &format!(
                    "content-length:{len}\ncontent-type:{safe_ct}\nhost:{}\nx-amz-checksum-sha256:{b64}\n",
                    self.host_header()
                ),
                &[],
                exp,
                now,
            )?;
            let headers = StrMap::from([
                ("content-type".into(), safe_ct),
                ("x-amz-checksum-sha256".into(), b64),
            ]);
            Ok(PresignedPut { url, headers })
        };
        fn req(&self, m: Method, k: &str, h: &str, ex: &[(&str, &str)]) -> Res<reqwest::RequestBuilder> => {
            let (url, uri) = self.object_url_and_canonical_uri(k)?;
            let (amz, auth) = self.sign_headers_with_extra(m.as_str(), &uri, h, ex, Utc::now())?;
            Ok([("x-amz-content-sha256", h), ("x-amz-date", &amz), ("authorization", &auth)].iter().chain(ex).fold(self.client.request(m, url), |r, &(a, b)| r.header(a, b)))
        };
    }
    amfns! {
        async fn send(&self, m: Method, k: &str, ex: &[(&str, &str)]) -> Res<Response> => self.req(m, k, EMPTY_SHA, ex)?.send().await.map_err(Into::into);
    }
}

const MAX_S3_BUFFERED_GET_BYTES: usize = 512 * 1024 * 1024;
const S3_PUT_STREAM_THRESHOLD_BYTES: usize = 256 * 1024;

async fn read_s3_response_bounded(resp: Response, max_bytes: usize) -> Res<Vec<u8>> {
    use futures_util::StreamExt as _;
    if let Some(cl) = resp.content_length()
        && cl > max_bytes as u64
    {
        bail!("S3 GET Content-Length {cl} exceeds cap of {max_bytes} bytes");
    }
    let init_cap = resp
        .content_length()
        .and_then(|cl| usize::try_from(cl).ok())
        .unwrap_or(0)
        .min(max_bytes);
    let mut out = Vec::new();
    out.try_reserve_exact(init_cap)
        .map_err(|e| anyhow!("S3 GET buffer allocation failed: {e}"))?;
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        if out.len().saturating_add(chunk.len()) > max_bytes {
            bail!("S3 GET response exceeded cap of {max_bytes} bytes");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

storage_impl!(S3Storage {
    async fn put(&self, k: &str, b: &[u8]) -> Res<()> => {
        let hash = hex_sha256(b);
        if b.len() <= S3_PUT_STREAM_THRESHOLD_BYTES {
            return ensure_ok(
                self.req(Method::PUT, k, &hash, &[])?
                    .body(Bytes::copy_from_slice(b))
                    .send()
                    .await?,
                "PUT",
            )
            .map(|_| ());
        }
        let total_len = b.len() as u64;
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
        let body_stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        let req = self
            .req(Method::PUT, k, &hash, &[])?
            .timeout(Duration::from_secs(60u64.saturating_add(total_len / (128 * 1024))))
            .header("content-length", total_len)
            .body(reqwest::Body::wrap_stream(body_stream));
        let send_fut = async move {
            for chunk in b.chunks(65536) {
                if tx.send(Ok(Bytes::copy_from_slice(chunk))).await.is_err() {
                    break;
                }
            }
            drop(tx);
        };
        let req_fut = req.send();
        tokio::pin!(send_fut);
        tokio::pin!(req_fut);
        let mut send_done = false;
        let resp_res = loop {
            tokio::select! {
                res = &mut req_fut => break res,
                () = &mut send_fut, if !send_done => { send_done = true; }
            }
        };
        ensure_ok(resp_res?, "PUT").map(|_| ())
    };
    async fn put_bytes(&self, k: &str, b: Bytes) -> Res<()> => {
        let hash = hex_sha256(&b);
        let total_len = b.len() as u64;
        ensure_ok(
            self.req(Method::PUT, k, &hash, &[])?
                .timeout(Duration::from_secs(60u64.saturating_add(total_len / (128 * 1024))))
                .header("content-length", total_len)
                .body(reqwest::Body::from(b))
                .send()
                .await?,
            "PUT",
        )
        .map(|_| ())
    };
    async fn put_file(&self, k: &str, p: &Path, s: u64, h: &str) -> Res<()> => self.put_file_with_progress(k, p, s, h, None).await;
    async fn put_file_with_progress(&self, k: &str, p: &Path, s: u64, h: &str, c: Prog) -> Res<()> => {
        let body = reqwest::Body::wrap_stream(reader_stream(fs::File::open(p).await?, c));
        ensure_ok(self.req(Method::PUT, k, h, &[])?.timeout(Duration::from_secs(60u64.saturating_add(s / (128 * 1024)))).header("content-length", s).body(body).send().await?, "PUT").map(|_| ())
    };
    async fn get(&self, k: &str) -> Res<Vec<u8>> => {
        let resp = ensure_ok(self.send(Method::GET, k, &[]).await?, "GET")?;
        read_s3_response_bounded(resp, MAX_S3_BUFFERED_GET_BYTES).await
    };
    async fn get_stream(&self, k: &str) -> Res<ByteStream> => Ok(resp_stream(ensure_ok(self.req(Method::GET, k, EMPTY_SHA, &[])?.timeout(Duration::from_secs(3600)).send().await?, "GET")?));
    async fn get_range_stream(&self, k: &str, a: u64, b: u64) -> Res<ByteStream> => {
        chk! { b >= a => "invalid byte range"; }
        let r = self.req(Method::GET, k, EMPTY_SHA, &[])?.timeout(Duration::from_secs(3600)).header("range", format!("bytes={a}-{b}")).send().await?;
        chk! { r.status() == StatusCode::PARTIAL_CONTENT => "S3 ranged GET expected 206, got {}", r.status(); }
        Ok(resp_stream(r))
    };
    async fn delete(&self, k: &str) -> Res<()> => {
        let s = self.send(Method::DELETE, k, &[]).await?.status();
        chk! { s == StatusCode::NOT_FOUND || s.is_success() => "S3 DELETE failed with status {s}"; }
        Ok(())
    };
    async fn exists(&self, k: &str) -> Res<bool> => {
        let r = self.send(Method::HEAD, k, &[]).await?;
        if r.status() == StatusCode::NOT_FOUND { Ok(false) } else { ensure_ok(r, "HEAD").map(|_| true) }
    };
    async fn head_object(&self, k: &str) -> Res<Option<HeadObjectInfo>> => {
        let mut r = self.send(Method::HEAD, k, &[("x-amz-checksum-mode", "ENABLED")]).await?;
        if matches!(r.status(), StatusCode::BAD_REQUEST | StatusCode::NOT_IMPLEMENTED) {
            r = self.send(Method::HEAD, k, &[]).await?;
        }
        if r.status() == StatusCode::NOT_FOUND { return Ok(None); }
        let r = ensure_ok(r, "HEAD")?;
        let hdr = |n: &str| r.headers().get(n).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let size = hdr("content-length").and_then(|v| v.parse().ok()).ok_or_else(|| anyhow!("missing content-length"))?;
        Ok(Some(HeadObjectInfo { size, etag: hdr("etag"), checksum_sha256: hdr("x-amz-checksum-sha256"), content_encoding: hdr("content-encoding"), content_type: hdr("content-type") }))
    };
} {
    fn presign_put(&self, k: &str, s: u64, c: &str, h: &str, e: u64) -> Res<OptPut> => self.presign_put_url(k, s, c, h, e, Utc::now()).map(Some);
    fn presign_get(&self, k: &str, e: u64) -> Res<Option<String>> => self.presign_get_url(k, e, Some("attachment"), Some("application/octet-stream"), Utc::now()).map(Some);
    fn presign_get_with_headers(&self, k: &str, e: u64, response_disposition: Option<&str>, response_content_type: Option<&str>) -> Res<Option<String>> => self.presign_get_url(k, e, response_disposition, response_content_type, Utc::now()).map(Some);
    fn backend_kind(&self) -> &'static str => "s3";
    fn target_label(&self) -> String => format!("{} / {}", self.endpoint, self.bucket);
    fn s3_location(&self) -> Option<(&str, &str)> => Some((&self.raw_endpoint, &self.bucket));
});

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::Bytes,
        extract::{Path, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::put,
    };
    use std::collections::HashMap;
    use std::path::Path as StdPath;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[test]
    fn rejects_path_traversal_keys() {
        let storage = LocalStorage::new(StdPath::new("/tmp").to_path_buf());
        assert!(storage.path_for("../secret").is_err());
        assert!(storage.path_for("nested/../secret").is_err());
    }

    #[tokio::test]
    async fn removes_unreferenced_objects() {
        let directory = tempfile::tempdir().unwrap();
        let storage = LocalStorage::new(directory.path().to_path_buf());
        let referenced = directory.path().join("referenced");
        let orphan = directory.path().join("orphan");
        tokio::fs::write(&referenced, b"keep").await.unwrap();
        tokio::fs::write(&orphan, b"drop").await.unwrap();
        let mut keys = std::collections::HashSet::new();
        keys.insert("referenced".to_string());

        let removed = storage
            .cleanup_unreferenced_objects(&keys, std::time::Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(referenced.exists());
        assert!(!orphan.exists());
    }

    #[tokio::test]
    async fn removes_stale_temporary_files() {
        let directory = tempfile::tempdir().unwrap();
        let storage = LocalStorage::new(directory.path().to_path_buf());
        let temporary = directory.path().join("upload.tmp");
        tokio::fs::write(&temporary, b"partial").await.unwrap();

        let removed = storage
            .cleanup_temp_files(std::time::Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert!(!temporary.exists());
    }

    /// Mimics strict SigV4 verification (AWS S3 / R2 / MinIO / RustFS):
    /// rejects requests missing a valid SigV4 header or query signature,
    /// unsorted `SignedHeaders`, or ANY `x-amz-*` request header omitted from
    /// `SignedHeaders` / `X-Amz-SignedHeaders`.
    fn verify_strict_sigv4_headers(
        headers: &HeaderMap,
        query: Option<&HashMap<String, String>>,
    ) -> bool {
        let signed_list_str = if let Some(auth) = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.starts_with("AWS4-HMAC-SHA256 Credential=test-key/"))
        {
            let Some(after_signed) = auth.split("SignedHeaders=").nth(1) else {
                return false;
            };
            let Some((signed_headers, rest)) = after_signed.split_once(", Signature=") else {
                return false;
            };
            if rest.len() != 64 || !rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            signed_headers
        } else if let Some(q) = query
            && q.get("X-Amz-Algorithm").map(String::as_str) == Some("AWS4-HMAC-SHA256")
            && q.get("X-Amz-Signature")
                .is_some_and(|sig| sig.len() == 64 && sig.bytes().all(|b| b.is_ascii_hexdigit()))
            && let Some(signed_headers) = q.get("X-Amz-SignedHeaders").map(String::as_str)
        {
            signed_headers
        } else {
            return false;
        };

        let signed: Vec<&str> = signed_list_str.split(';').collect();
        if signed.is_empty() || !signed.contains(&"host") {
            return false;
        }
        // Canonical SignedHeaders must be strictly sorted ascending and lowercase.
        if signed
            .iter()
            .any(|h| h.is_empty() || h.bytes().any(|b| b.is_ascii_uppercase()))
            || signed.windows(2).any(|w| w[0] >= w[1])
        {
            return false;
        }
        // Every signed header (besides host, which may be carried by HTTP/2 authority)
        // must be present on the request.
        for name in &signed {
            if *name != "host" && !headers.contains_key(*name) {
                return false;
            }
        }
        // Every `x-amz-*` header sent on the wire MUST be signed.
        for name in headers.keys() {
            let lower = name.as_str();
            if lower.starts_with("x-amz-") && !signed.contains(&lower) {
                return false;
            }
        }
        true
    }

    #[tokio::test]
    async fn s3_storage_signs_requests_and_roundtrips_objects() {
        type StoreMap = Arc<Mutex<HashMap<String, Vec<u8>>>>;
        let state: StoreMap = Arc::new(Mutex::new(HashMap::new()));

        async fn put_obj(
            State(store): State<StoreMap>,
            Path((bucket, key)): Path<(String, String)>,
            axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
            headers: HeaderMap,
            body: Bytes,
        ) -> StatusCode {
            if !verify_strict_sigv4_headers(&headers, Some(&query)) {
                return StatusCode::FORBIDDEN;
            }
            if query.contains_key("X-Amz-Algorithm")
                && (query.get("X-Amz-SignedHeaders").map(String::as_str)
                    != Some("content-length;content-type;host;x-amz-checksum-sha256")
                    || !headers.contains_key("content-type")
                    || !headers.contains_key("x-amz-checksum-sha256"))
            {
                return StatusCode::FORBIDDEN;
            }
            store
                .lock()
                .await
                .insert(format!("{bucket}/{key}"), body.to_vec());
            StatusCode::OK
        }

        async fn get_obj(
            State(store): State<StoreMap>,
            Path((bucket, key)): Path<(String, String)>,
            headers: HeaderMap,
        ) -> Result<Vec<u8>, StatusCode> {
            if !verify_strict_sigv4_headers(&headers, None) {
                return Err(StatusCode::FORBIDDEN);
            }
            store
                .lock()
                .await
                .get(&format!("{bucket}/{key}"))
                .cloned()
                .ok_or(StatusCode::NOT_FOUND)
        }

        async fn head_obj(
            State(store): State<StoreMap>,
            Path((bucket, key)): Path<(String, String)>,
            headers: HeaderMap,
        ) -> axum::response::Response {
            use axum::response::IntoResponse as _;
            if !verify_strict_sigv4_headers(&headers, None) {
                return StatusCode::FORBIDDEN.into_response();
            }
            match store.lock().await.get(&format!("{bucket}/{key}")) {
                Some(bytes) => {
                    let mut resp = (
                        StatusCode::OK,
                        [
                            (axum::http::header::CONTENT_LENGTH, bytes.len().to_string()),
                            (axum::http::header::ETAG, "\"etag-mock\"".to_string()),
                        ],
                    )
                        .into_response();
                    if headers
                        .get("x-amz-checksum-mode")
                        .and_then(|v| v.to_str().ok())
                        == Some("ENABLED")
                    {
                        let b64 = sha256_hex_to_base64(&hex_sha256(bytes)).unwrap();
                        resp.headers_mut().insert(
                            axum::http::header::HeaderName::from_static("x-amz-checksum-sha256"),
                            axum::http::HeaderValue::from_str(&b64).unwrap(),
                        );
                    }
                    resp
                }
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }

        async fn del_obj(
            State(store): State<StoreMap>,
            Path((bucket, key)): Path<(String, String)>,
            headers: HeaderMap,
        ) -> StatusCode {
            if !verify_strict_sigv4_headers(&headers, None) {
                return StatusCode::FORBIDDEN;
            }
            store.lock().await.remove(&format!("{bucket}/{key}"));
            StatusCode::NO_CONTENT
        }

        let router = Router::new()
            .route(
                "/{bucket}/{key}",
                put(put_obj).get(get_obj).head(head_obj).delete(del_obj),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let s3 = S3Storage::from_config(S3Config {
            endpoint: format!("http://{addr}"),
            bucket: "oarchat-assets".to_string(),
            region: "auto".to_string(),
            access_key_id: "test-key".to_string(),
            secret_access_key: "test-secret".to_string(),
        })
        .unwrap();

        // Verify `sign_headers_with_extra` emits alphabetically sorted SignedHeaders.
        let (_, head_auth) = s3
            .sign_headers_with_extra(
                "HEAD",
                "/oarchat-assets/file-1",
                &hex_sha256(&[]),
                &[("x-amz-checksum-mode", "ENABLED")],
                Utc::now(),
            )
            .unwrap();
        assert!(
            head_auth
                .contains("SignedHeaders=host;x-amz-checksum-mode;x-amz-content-sha256;x-amz-date"),
            "HEAD authorization must include x-amz-checksum-mode in sorted SignedHeaders: {head_auth}"
        );

        assert!(!s3.exists("file-1").await.unwrap());
        assert_eq!(s3.head_object("file-1").await.unwrap(), None);
        s3.put("file-1", b"r2-payload").await.unwrap();
        assert!(s3.exists("file-1").await.unwrap());
        let head = s3.head_object("file-1").await.unwrap().unwrap();
        assert_eq!(head.size, 10);
        assert_eq!(head.etag.as_deref(), Some("\"etag-mock\""));
        assert_eq!(
            head.checksum_sha256.as_deref(),
            Some(
                sha256_hex_to_base64(&hex_sha256(b"r2-payload"))
                    .unwrap()
                    .as_str()
            )
        );
        assert_eq!(s3.get("file-1").await.unwrap(), b"r2-payload");

        // Regression guard: sending an unsigned `x-amz-*` header must fail 403 on strict SigV4.
        let empty_hash = hex_sha256(&[]);
        let (raw_url, raw_uri) = s3.object_url_and_canonical_uri("file-1").unwrap();
        let (unsigned_date, unsigned_auth) = s3
            .sign_headers("HEAD", &raw_uri, &empty_hash, Utc::now())
            .unwrap();
        let unsigned_resp = reqwest::Client::new()
            .head(raw_url)
            .header("x-amz-content-sha256", &empty_hash)
            .header("x-amz-date", &unsigned_date)
            .header("x-amz-checksum-mode", "ENABLED")
            .header("authorization", &unsigned_auth)
            .send()
            .await
            .unwrap();
        assert_eq!(
            unsigned_resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "strict mock S3 must reject unsigned x-amz-* headers"
        );

        s3.delete("file-1").await.unwrap();
        assert!(!s3.exists("file-1").await.unwrap());

        let presigned = s3.presign_url("PUT", "file-1", 900, Utc::now()).unwrap();
        assert!(presigned.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(presigned.contains("X-Amz-Signature="));

        let direct_checksum = hex_sha256(b"direct-bytes");
        let direct_checksum_b64 = sha256_hex_to_base64(&direct_checksum).unwrap();
        let direct = s3
            .presign_put("file-2", 12, "image/png", &direct_checksum, 900)
            .unwrap()
            .expect("S3Storage supports presigned direct PUT");
        assert!(direct.url.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(direct.url.contains(
            "X-Amz-SignedHeaders=content-length%3Bcontent-type%3Bhost%3Bx-amz-checksum-sha256"
        ));
        assert!(direct.url.contains("X-Amz-Signature="));
        assert_eq!(
            direct.headers.get("content-type").map(String::as_str),
            Some("image/png")
        );
        assert_eq!(
            direct
                .headers
                .get("x-amz-checksum-sha256")
                .map(String::as_str),
            Some(direct_checksum_b64.as_str())
        );

        // Execute a real direct PUT to the mock S3 using the presigned URL (no Authorization header!).
        let direct_resp = reqwest::Client::new()
            .put(&direct.url)
            .header(reqwest::header::CONTENT_LENGTH, 12)
            .header(reqwest::header::CONTENT_TYPE, "image/png")
            .header("x-amz-checksum-sha256", &direct_checksum_b64)
            .body(b"direct-bytes".to_vec())
            .send()
            .await
            .unwrap();
        assert!(direct_resp.status().is_success());
        let direct_head = s3.head_object("file-2").await.unwrap().unwrap();
        assert_eq!(direct_head.size, 12);
        assert_eq!(
            direct_head.checksum_sha256.as_deref(),
            Some(direct_checksum_b64.as_str())
        );
        assert_eq!(s3.get("file-2").await.unwrap(), b"direct-bytes");
        server.abort();
    }

    #[tokio::test]
    async fn s3_storage_disables_transparent_decompression_and_reports_content_encoding() {
        // Minimal valid gzip-encoded payload for "boom-decompressed-bytes"
        // (RFC 1952 header + stored deflate block for 4 bytes "boom" + CRC32 + ISIZE).
        let raw_gzip: Vec<u8> = vec![
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0x01, 0x04, 0x00, 0xfb,
            0xff, b'b', b'o', b'o', b'm', 0x2b, 0xb2, 0x5c, 0x61, 0x04, 0x00, 0x00, 0x00,
        ];
        let payload_for_get = raw_gzip.clone();
        let payload_len = raw_gzip.len();

        let router = Router::new().route(
            "/{bucket}/{key}",
            axum::routing::get(move |headers: HeaderMap| {
                let bytes = payload_for_get.clone();
                async move {
                    // S3Storage must not advertise gzip/br/deflate Accept-Encoding.
                    assert!(
                        headers.get(axum::http::header::ACCEPT_ENCODING).is_none(),
                        "S3Storage GET must not request transparent compression"
                    );
                    (
                        StatusCode::OK,
                        [
                            (axum::http::header::CONTENT_ENCODING, "gzip".to_string()),
                            (axum::http::header::CONTENT_LENGTH, bytes.len().to_string()),
                        ],
                        bytes,
                    )
                }
            })
            .head(move || async move {
                (
                    StatusCode::OK,
                    [
                        (axum::http::header::CONTENT_ENCODING, "gzip".to_string()),
                        (axum::http::header::CONTENT_LENGTH, payload_len.to_string()),
                    ],
                )
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let s3 = S3Storage::from_config(S3Config {
            endpoint: format!("http://{addr}"),
            bucket: "oarchat-assets".to_string(),
            region: "auto".to_string(),
            access_key_id: "test-key".to_string(),
            secret_access_key: "test-secret".to_string(),
        })
        .unwrap();

        let head = s3.head_object("gzipped").await.unwrap().unwrap();
        assert_eq!(head.size, raw_gzip.len() as u64);
        assert_eq!(head.content_encoding.as_deref(), Some("gzip"));
        // GET must return raw compressed bytes 1:1 without transparent decompression.
        let fetched = s3.get("gzipped").await.unwrap();
        assert_eq!(fetched, raw_gzip);
        server.abort();
    }

    #[tokio::test]
    async fn local_storage_get_range_stream_slices_exact_inclusive_bounds() {
        use futures_util::TryStreamExt as _;
        let dir = std::env::temp_dir().join(format!("oarchat-range-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let storage = LocalStorage::new(dir.clone());
        storage
            .put("sample-video", b"0123456789abcdef")
            .await
            .unwrap();

        let stream = storage
            .get_range_stream("sample-video", 4, 11)
            .await
            .unwrap();
        let chunks: Vec<axum::body::Bytes> = stream.try_collect().await.unwrap();
        let merged: Vec<u8> = chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(merged, b"456789ab");

        // Clamps end_inclusive to file length - 1 without overflowing u64.
        let tail_stream = storage
            .get_range_stream("sample-video", 12, u64::MAX)
            .await
            .unwrap();
        let tail_chunks: Vec<axum::body::Bytes> = tail_stream.try_collect().await.unwrap();
        let tail: Vec<u8> = tail_chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(tail, b"cdef");

        // Rejects start >= len and inverted ranges.
        assert!(
            storage
                .get_range_stream("sample-video", 16, 20)
                .await
                .is_err()
        );
        assert!(
            storage
                .get_range_stream("sample-video", 8, 4)
                .await
                .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn s3_storage_get_range_stream_requires_206_partial_content() {
        use futures_util::TryStreamExt as _;
        let payload: &'static [u8] = b"0123456789abcdef";

        let router = Router::new().route(
            "/{bucket}/{key}",
            axum::routing::get(
                move |axum::extract::Path((_bucket, key)): axum::extract::Path<(
                    String,
                    String,
                )>,
                      headers: HeaderMap| async move {
                    if key == "ignores-range" {
                        // Upstream ignores Range header and returns full 200 OK.
                        return (StatusCode::OK, payload.to_vec()).into_response();
                    }
                    let range = headers
                        .get(axum::http::header::RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("bytes="));
                    if let Some((s, e)) = range.and_then(|v| v.split_once('-'))
                        && let (Ok(start), Ok(end)) = (s.parse::<usize>(), e.parse::<usize>())
                        && start <= end
                        && end < payload.len()
                    {
                        let slice = payload[start..=end].to_vec();
                        return (
                            StatusCode::PARTIAL_CONTENT,
                            [(
                                axum::http::header::CONTENT_RANGE,
                                format!("bytes {start}-{end}/{}", payload.len()),
                            )],
                            slice,
                        )
                            .into_response();
                    }
                    StatusCode::RANGE_NOT_SATISFIABLE.into_response()
                },
            ),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        let s3 = S3Storage::from_config(S3Config {
            endpoint: format!("http://{addr}"),
            bucket: "oarchat-assets".to_string(),
            region: "auto".to_string(),
            access_key_id: "test-key".to_string(),
            secret_access_key: "test-secret".to_string(),
        })
        .unwrap();

        let stream = s3.get_range_stream("video-mp4", 4, 11).await.unwrap();
        let chunks: Vec<axum::body::Bytes> = stream.try_collect().await.unwrap();
        let merged: Vec<u8> = chunks.into_iter().flat_map(|c| c.to_vec()).collect();
        assert_eq!(merged, b"456789ab");

        // Must reject 200 OK instead of misaligning a 206 byte range.
        let err = s3
            .get_range_stream("ignores-range", 4, 11)
            .await
            .err()
            .expect("200 OK must be rejected by get_range_stream");
        assert!(err.to_string().contains("206"));
        server.abort();
    }

    #[test]
    fn s3_storage_supports_virtual_host_style_for_tencent_cos() {
        let checksum = hex_sha256(b"hello-cos");
        // Form 1: bare regional endpoint auto-prepends `<bucket>.` for Tencent COS.
        let cos_regional = S3Storage::from_config(S3Config {
            endpoint: "https://cos.ap-guangzhou.myqcloud.com".to_string(),
            bucket: "oarchat-1250000000".to_string(),
            region: "ap-guangzhou".to_string(),
            access_key_id: "AKIDTEST".to_string(),
            secret_access_key: "secret-key".to_string(),
        })
        .unwrap();
        let (url1, uri1) = cos_regional
            .object_url_and_canonical_uri("obj-123")
            .unwrap();
        assert_eq!(
            url1.as_str(),
            "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/obj-123"
        );
        assert_eq!(uri1, "/obj-123");
        assert_eq!(
            cos_regional.host_header(),
            "oarchat-1250000000.cos.ap-guangzhou.myqcloud.com"
        );
        assert_eq!(
            cos_regional.s3_location(),
            Some((
                "https://cos.ap-guangzhou.myqcloud.com",
                "oarchat-1250000000"
            ))
        );

        // Form 2: endpoint already containing `<bucket>.` does not duplicate bucket.
        let cos_bucket_host = S3Storage::from_config(S3Config {
            endpoint: "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com".to_string(),
            bucket: "oarchat-1250000000".to_string(),
            region: "ap-guangzhou".to_string(),
            access_key_id: "AKIDTEST".to_string(),
            secret_access_key: "secret-key".to_string(),
        })
        .unwrap();
        let (url2, uri2) = cos_bucket_host
            .object_url_and_canonical_uri("obj-123")
            .unwrap();
        assert_eq!(
            url2.as_str(),
            "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/obj-123"
        );
        assert_eq!(uri2, "/obj-123");
        // Both regional and virtual-hosted COS endpoints canonicalize to the
        // same s3_location / target key so changing env var formatting never
        // breaks lookup of existing COS objects or cross-region checks.
        assert_eq!(cos_bucket_host.s3_location(), cos_regional.s3_location());
        assert_eq!(
            normalize_s3_target_key(
                "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/",
                "oarchat-1250000000",
            ),
            normalize_s3_target_key(
                "https://cos.ap-guangzhou.myqcloud.com",
                "oarchat-1250000000",
            )
        );

        let put = cos_bucket_host
            .presign_put("obj-123", 9, "image/png", &checksum, 900)
            .unwrap()
            .expect("COS presign_put");
        assert!(
            put.url
                .starts_with("https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/obj-123?")
        );
        assert!(put.url.contains("ap-guangzhou%2Fs3%2Faws4_request"));

        let get = cos_bucket_host
            .presign_get("obj-123", 1800)
            .unwrap()
            .expect("COS presign_get");
        assert!(
            get.starts_with("https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com/obj-123?")
        );
        assert!(get.contains("X-Amz-Expires=1800"));
        assert!(get.contains("response-content-disposition=attachment"));
        assert!(get.contains("response-content-type=application%2Foctet-stream"));
        assert!(get.contains("X-Amz-Signature="));

        // Active web content MIME types MUST be downgraded to application/octet-stream in signed PUT.
        for active_mime in [
            "text/html",
            "text/html; charset=utf-8",
            "image/svg+xml",
            "application/javascript",
            "application/xhtml+xml",
        ] {
            let safe_put = cos_bucket_host
                .presign_put("obj-active", 9, active_mime, &checksum, 900)
                .unwrap()
                .expect("presign_put");
            assert_eq!(
                safe_put.headers.get("content-type").map(String::as_str),
                Some("application/octet-stream"),
                "{active_mime} must be neutralized to application/octet-stream"
            );
            assert!(safe_put.url.contains(
                "X-Amz-SignedHeaders=content-length%3Bcontent-type%3Bhost%3Bx-amz-checksum-sha256"
            ));
        }
        assert!(is_active_web_content("text/plain", Some("phish.html")));
        assert!(is_active_web_content(
            "application/octet-stream",
            Some("vector.svg")
        ));
        assert!(!is_active_web_content("image/png", Some("photo.png")));
        assert!(is_safe_inline_image_mime("image/png"));
        assert!(!is_safe_inline_image_mime("image/svg+xml"));
    }

    #[test]
    fn s3_from_config_for_env_rejects_ssrf_and_non_https_in_production() {
        let mk_cfg = |ep: &str| S3Config {
            endpoint: ep.into(),
            bucket: "test-bucket".into(),
            region: "auto".into(),
            access_key_id: "AKIA_TEST".into(),
            secret_access_key: "secret-test".into(),
        };
        for blocked_everywhere in [
            "http://169.254.169.254",
            "http://10.0.0.1:9000",
            "http://[64:ff9b::169.254.169.254]",
            "http://metadata.google.internal",
        ] {
            assert!(
                S3Storage::from_config_for_env(mk_cfg(blocked_everywhere), "development").is_err(),
                "development active S3 builder must reject {blocked_everywhere}"
            );
            assert!(
                S3Storage::from_config_for_env(mk_cfg(blocked_everywhere), "production").is_err(),
                "production active S3 builder must reject {blocked_everywhere}"
            );
        }
        assert!(
            S3Storage::from_config_for_env(mk_cfg("http://127.0.0.1:9000"), "production").is_err(),
            "production active S3 builder must reject loopback"
        );
        assert!(
            S3Storage::from_config_for_env(mk_cfg("http://r2.example.com"), "production").is_err(),
            "production active S3 builder must require https"
        );
        assert!(
            S3Storage::from_config_for_env(mk_cfg("https://r2.example.com"), "production").is_ok(),
            "production active S3 builder accepts valid https public host"
        );
    }

    #[tokio::test]
    async fn s3_head_object_retries_without_checksum_mode_on_400_and_501() {
        for reject_status in [StatusCode::BAD_REQUEST, StatusCode::NOT_IMPLEMENTED] {
            let head_attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let attempts_c = head_attempts.clone();
            let app = Router::new().route(
                "/{bucket}/{key}",
                axum::routing::head(move |headers: HeaderMap| {
                    let attempts_c = attempts_c.clone();
                    async move {
                        attempts_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if headers.contains_key("x-amz-checksum-mode") {
                            return reject_status.into_response();
                        }
                        (
                            StatusCode::OK,
                            [
                                (axum::http::header::CONTENT_LENGTH, "12345"),
                                (axum::http::header::CONTENT_TYPE, "binary/octet-stream"),
                                (axum::http::header::ETAG, "\"etag-fallback\""),
                            ],
                        )
                            .into_response()
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let s3 = S3Storage::from_config(S3Config {
                endpoint: format!("http://{addr}"),
                bucket: "test-bucket".into(),
                region: "us-east-1".into(),
                access_key_id: "test-key".into(),
                secret_access_key: "test-secret".into(),
            })
            .unwrap();

            let info = s3
                .head_object("video-clip-mp4")
                .await
                .expect("head_object should retry without x-amz-checksum-mode")
                .expect("object should exist");
            assert_eq!(info.size, 12345);
            assert_eq!(info.content_type.as_deref(), Some("binary/octet-stream"));
            assert_eq!(info.etag.as_deref(), Some("\"etag-fallback\""));
            assert_eq!(
                head_attempts.load(std::sync::atomic::Ordering::SeqCst),
                2,
                "should retry once without x-amz-checksum-mode for status {reject_status}"
            );
            server.abort();
        }
    }

    #[test]
    fn is_active_web_content_trims_trailing_dots_and_whitespace() {
        for tricky in [
            "payload.html.",
            "payload.htm. . ",
            "payload.svg...",
            "payload.svg   ",
            "payload.js.",
            "payload.xhtml. ",
        ] {
            assert!(
                is_active_web_content("image/png", Some(tricky)),
                "expected active web content detection for `{tricky}`"
            );
            assert_eq!(
                safe_storage_content_type("image/png", Some(tricky)),
                "application/octet-stream"
            );
        }
        assert!(!is_active_web_content("image/png", Some("photo.png.")));
        assert_eq!(
            safe_storage_content_type("image/png", Some("photo.png.")),
            "image/png"
        );
    }
}
