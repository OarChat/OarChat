//! Pure Rust Desktop Auto-Updater built on `nsh-updater` + `nsh_core::runtime::prompt_for_update`
//! targeting GitHub Releases (`OarChat/OarChat`) with Quiet Precision v5.0 UI.
//!
//! Architecture & UX principles:
//! - Background quiet check 15s after startup + every 4 hours (never pops startup modal,
//!   never inserts a shifting chat header banner).
//! - Default auto-download & `install_on_quit()` staging: downloads signed `zstd` delta
//!   patches in the background and surfaces a calm ceramic card at the bottom of the
//!   236pt channel sidebar (plus a subtle dot in the 56pt icon rail when dismissed).
//! - Explicit manual entry points: macOS/desktop app menu (`OarChat ▸ Check for Updates…`),
//!   Command Palette (`⌘K`), and `Settings → Advanced / About`.
//! - All disk I/O, manifest verification, and Markdown parsing execute off the Engine thread.

use crate::state::{
    ActiveOverlay as Ov, ClientStore, DesktopUpdateChannel, DesktopUpdateInfo, DesktopUpdateState,
};
use crate::{with_icon_btn_feedback_store, with_row_press_feedback_touch};
use nsh_core::prelude::*;
use oarchat_markdown::{InlineNode, MarkdownBlock, inline_nodes_to_plain_text};
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as BVar, OarChatDialogIconTone, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_action_button, oarchat_button, oarchat_rich_dialog_reactive,
    oarchat_switch, oarchat_tooltip, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};

pub const GITHUB_REPO: &str = "OarChat/OarChat";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/OarChat/OarChat/releases";
pub const GITHUB_LATEST_MANIFEST_URL: &str =
    "https://github.com/OarChat/OarChat/releases/latest/download/latest.json";
pub const DEFAULT_APP_VERSION: &str = "1.0.0";

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const STARTUP_QUIET_CHECK_DELAY_SECS: u64 = 15;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const PERIODIC_QUIET_CHECK_SECS: u64 = 4 * 60 * 60;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const UPDATE_MANIFEST_FETCH_TIMEOUT_SECS: u64 = 15;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const UPDATE_NOTES_FETCH_TIMEOUT_SECS: u64 = 8;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const UPDATE_PROMPT_TIMEOUT_SECS: u64 = 20;

/// Returns `true` on native desktop targets that support self-updating (`macos`, `windows`, `linux`).
#[inline]
pub const fn is_desktop_updater_target() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))
}

/// Returns `true` when compiled for desktop AND running under a desktop OS environment
/// (excludes mobile/web targets and headless iOS/Android simulated environments).
#[inline]
pub fn is_desktop_updater_active() -> bool {
    is_desktop_updater_target() && nsh_core::prelude::os().is_desktop()
}

/// Human-readable platform tag shown in the release notes trust strip (e.g. `macOS arm64`).
pub fn desktop_platform_label() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os} {arch}")
}

/// Initial app version reported by NSH `app_info()` (from `nsh.json`), falling back to `1.0.0`.
pub fn initial_app_version() -> String {
    app_info()
        .and_then(|info| info.version)
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_APP_VERSION.to_string())
}

/// Formats byte counts cleanly for progress bars and package badges (`4.2 MB`, `860 KB`, `1.2 GB`).
pub fn format_update_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Computes download percentage in `0..=100` when total byte size is known.
pub fn download_percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|&t| t > 0)?;
    let pct = ((received as f64 / total as f64) * 100.0).round() as u64;
    Some(pct.min(100) as u8)
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
mod engine {
    use super::*;
    use crate::state::SettingsSection;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_core::runtime::{
        UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter,
    };
    use oarchat_markdown::ParsedMessageContent;
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    async fn run_off_engine<T: Send + 'static>(
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        blocking(f).await.ok()
    }

    /// Spawns an updater async task detached from any transient view/button `Owner`
    /// (via `crate::live_api::spawn_app`), so reactive re-renders triggered by setting
    /// `DesktopUpdateState::{Checking, Downloading, Installing}` or closing Settings /
    /// Command Palette / Dialog never prematurely cancel an in-flight check, download,
    /// install, or preference write.
    pub(super) fn spawn_updater_task(future: impl std::future::Future<Output = ()> + 'static) {
        crate::live_api::spawn_app(future);
    }

    struct WithTimeout<F, D> {
        fut: std::pin::Pin<Box<F>>,
        deadline: std::pin::Pin<Box<D>>,
    }

    impl<F, D> std::future::Future for WithTimeout<F, D>
    where
        F: std::future::Future,
        D: std::future::Future<Output = ()>,
    {
        type Output = Result<F::Output, ()>;

        fn poll(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Self::Output> {
            if let std::task::Poll::Ready(val) = self.fut.as_mut().poll(cx) {
                return std::task::Poll::Ready(Ok(val));
            }
            if self.deadline.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(Err(()));
            }
            std::task::Poll::Pending
        }
    }

    pub(super) async fn with_timeout<F: std::future::Future>(
        dur: Duration,
        fut: F,
    ) -> Result<F::Output, ()> {
        WithTimeout {
            fut: Box::pin(fut),
            deadline: Box::pin(timer(dur)),
        }
        .await
    }

    const PREFS_FILENAME: &str = "oarchat-updater.json";

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct UpdaterPrefs {
        #[serde(default = "default_auto_download")]
        pub auto_download: bool,
        #[serde(default = "default_channel")]
        pub channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub skipped_version: Option<String>,
    }

    fn default_auto_download() -> bool {
        true
    }
    fn default_channel() -> String {
        "stable".to_string()
    }

    impl Default for UpdaterPrefs {
        fn default() -> Self {
            Self {
                auto_download: true,
                channel: default_channel(),
                skipped_version: None,
            }
        }
    }

    impl UpdaterPrefs {
        pub(super) fn path(dir: &Path) -> PathBuf {
            dir.join("updates").join(PREFS_FILENAME)
        }

        pub(super) fn load_from(dir: Option<&Path>) -> Self {
            dir.and_then(|d| std::fs::read(Self::path(d)).ok())
                .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
                .unwrap_or_default()
        }

        pub(super) fn save_to(&self, dir: Option<&Path>) {
            let Some(dir) = dir else { return };
            let _io_guard = PREFS_FILE_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let path = Self::path(dir);
            let tmp_seq = PREFS_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp_path = dir.join(format!(
                "updater_prefs.json.tmp.{}.{tmp_seq}",
                std::process::id()
            ));
            let res = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| {
                    serde_json::to_vec_pretty(self)
                        .map_err(std::io::Error::other)
                        .and_then(|bytes| {
                            use std::io::Write as _;
                            let mut f = std::fs::File::create(&tmp_path)?;
                            f.write_all(&bytes)?;
                            f.sync_all()?;
                            drop(f);
                            std::fs::rename(&tmp_path, &path)
                        })
                });
            if res.is_err() {
                let _ = std::fs::remove_file(&tmp_path);
            }
        }
    }

    static PREFS_FILE_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static PREFS_TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[derive(Default)]
    pub(super) struct PrefsWriteQueue {
        state: std::sync::Mutex<(Option<(PathBuf, UpdaterPrefs)>, bool)>,
    }

    impl PrefsWriteQueue {
        pub(super) const fn new() -> Self {
            Self {
                state: std::sync::Mutex::new((None, false)),
            }
        }
        /// Enqueues the latest preference snapshot, coalescing any superseded
        /// pending write. Returns `true` if the caller should spawn a single
        /// serialized drain loop (`drain_blocking`).
        pub(super) fn enqueue(&self, dir: PathBuf, prefs: UpdaterPrefs) -> bool {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.0 = Some((dir, prefs));
            if g.1 {
                false
            } else {
                g.1 = true;
                true
            }
        }
        /// Drains all enqueued preference snapshots sequentially on a background
        /// thread so rapid toggles always persist atomically in order and end
        /// with the newest value on disk.
        pub(super) fn drain_blocking(&self) {
            loop {
                let next = {
                    let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    match g.0.take() {
                        Some(item) => item,
                        None => {
                            g.1 = false;
                            return;
                        }
                    }
                };
                next.1.save_to(Some(&next.0));
            }
        }
    }

    static PREFS_WRITE_QUEUE: PrefsWriteQueue = PrefsWriteQueue::new();

    pub(super) fn is_download_or_install_active(state: &DesktopUpdateState) -> bool {
        matches!(
            state,
            DesktopUpdateState::Downloading { .. }
                | DesktopUpdateState::Installing(_)
                | DesktopUpdateState::ReadyToRestart(_)
        )
    }

    #[derive(Debug, Clone)]
    pub(super) struct PackagedConfigMeta {
        config: nsh_updater::Config,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct ActiveCheckContext {
        pub seq: u64,
        pub manual: bool,
        pub channel: DesktopUpdateChannel,
        pub presented: bool,
        pub superseded: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct PendingCheck {
        pub manual: bool,
        pub channel: DesktopUpdateChannel,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum CheckDecision {
        Ignore,
        OpenDialogOnly,
        MergedIntoInFlight {
            set_checking_state: bool,
        },
        QueuedBehindSuperseded {
            set_checking_state: bool,
        },
        StartNew {
            seq: u64,
            channel: DesktopUpdateChannel,
        },
    }

    #[derive(Default, Clone, Debug)]
    pub(super) struct CheckCoordinator {
        next_seq: u64,
        pub in_flight: Option<ActiveCheckContext>,
        pub pending: Option<PendingCheck>,
    }

    impl CheckCoordinator {
        pub(super) fn request_check(
            &mut self,
            cur_state: &DesktopUpdateState,
            manual: bool,
            channel: DesktopUpdateChannel,
        ) -> CheckDecision {
            // Never start any check over an active download/install or staged ReadyToRestart update.
            if is_download_or_install_active(cur_state) {
                return if manual {
                    CheckDecision::OpenDialogOnly
                } else {
                    CheckDecision::Ignore
                };
            }

            if let Some(active) = self.in_flight.as_mut() {
                if !manual {
                    return CheckDecision::Ignore;
                }
                if active.channel == channel && !active.superseded {
                    let was_manual = active.manual;
                    active.manual = true;
                    return CheckDecision::MergedIntoInFlight {
                        set_checking_state: !was_manual
                            && !matches!(cur_state, DesktopUpdateState::Checking),
                    };
                }
                active.superseded = true;
                self.pending = Some(PendingCheck {
                    manual: true,
                    channel,
                });
                return CheckDecision::QueuedBehindSuperseded {
                    set_checking_state: !matches!(cur_state, DesktopUpdateState::Checking),
                };
            }

            if !manual && cur_state.is_busy() {
                return CheckDecision::Ignore;
            }

            self.next_seq = self.next_seq.wrapping_add(1);
            let seq = self.next_seq;
            self.in_flight = Some(ActiveCheckContext {
                seq,
                manual,
                channel,
                presented: false,
                superseded: false,
            });
            CheckDecision::StartNew { seq, channel }
        }

        /// Invalidates any concurrent in-flight or queued check when a download or
        /// install starts so no late presenter callback or manifest check can
        /// overwrite `Downloading` / `Installing` / `ReadyToRestart` or trigger a
        /// duplicate download.
        pub(super) fn on_download_started(&mut self) {
            if let Some(active) = self.in_flight.as_mut() {
                active.superseded = true;
            }
            self.pending = None;
        }

        pub(super) fn on_presenter_called(
            &mut self,
            cur_state: &DesktopUpdateState,
        ) -> Option<(u64, bool, DesktopUpdateChannel)> {
            if is_download_or_install_active(cur_state) {
                self.on_download_started();
                return None;
            }
            let active = self.in_flight.as_mut()?;
            if active.superseded {
                return None;
            }
            active.presented = true;
            Some((active.seq, active.manual, active.channel))
        }

        #[cfg(test)]
        pub(super) fn should_run_manual_fallback(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<DesktopUpdateChannel> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            if active.seq == seq && !active.superseded && !active.presented && active.manual {
                Some(active.channel)
            } else {
                None
            }
        }

        pub(super) fn can_commit_manifest_result(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<bool> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            (active.seq == seq && !active.superseded && !active.presented).then_some(active.manual)
        }

        pub(super) fn should_run_readonly_manifest_check(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<DesktopUpdateChannel> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            (active.seq == seq && !active.superseded && !active.presented).then_some(active.channel)
        }

        pub(super) fn on_channel_changed(&mut self, new_channel: DesktopUpdateChannel) {
            if let Some(active) = self.in_flight.as_mut()
                && active.channel != new_channel
            {
                active.superseded = true;
                if active.manual {
                    self.pending = Some(PendingCheck {
                        manual: true,
                        channel: new_channel,
                    });
                }
            } else if let Some(pending) = self.pending.as_mut() {
                pending.channel = new_channel;
            }
        }

        /// Marks the check with `seq` complete, returning `(was_superseded, next_pending)`.
        pub(super) fn finish_check(&mut self, seq: u64) -> (bool, Option<PendingCheck>) {
            let Some(active) = self.in_flight.as_ref() else {
                return (false, None);
            };
            if active.seq != seq {
                return (false, None);
            }
            let was_superseded = active.superseded;
            self.in_flight = None;
            (was_superseded, self.pending.take())
        }
    }

    #[derive(Debug, Clone)]
    struct PrefetchedReleaseMeta {
        version: String,
        is_delta: bool,
        download_size: Option<u64>,
        parsed_notes: Option<Arc<ParsedMessageContent>>,
        url: Option<String>,
    }

    #[derive(Default, Clone)]
    pub(super) struct UpdaterRuntime {
        pub(super) prompt: Option<UpdatePrompt>,
        pub(super) packaged: Option<PackagedConfigMeta>,
        pub(super) packaged_loaded: bool,
        pub(super) coordinator: CheckCoordinator,
        prefetched_meta: Option<PrefetchedReleaseMeta>,
        wired: bool,
    }

    /// Fail-closed policy: in-app auto-download, self-install, and restart are
    /// permitted ONLY when BOTH the install location is writable (`prompt_can_install`)
    /// AND the packaged `nsh-updater.json` pins a valid trusted Ed25519 `publicKey`
    /// (`signed_configured`), guaranteeing that NSH verified `latest.json.sig`.
    /// Without a configured trusted public key, the client degrades safely to opening
    /// the GitHub Releases page and never downloads or self-installs unsigned packages.
    pub(super) fn can_self_install_verified(
        prompt_can_install: bool,
        signed_configured: bool,
    ) -> bool {
        prompt_can_install && signed_configured
    }

    /// Only clients with a pinned trusted Ed25519 `publicKey` may enter NSH's
    /// native `prompt_for_update` flow; unsigned clients stay strictly on our
    /// read-only GitHub Releases manifest check and never invoke NSH's built-in
    /// download or default OS alert prompt.
    pub(super) fn should_invoke_nsh_prompt(signed_configured: bool, still_active: bool) -> bool {
        signed_configured && still_active
    }

    pub(super) fn is_trusted_github_release_url(url: &str) -> bool {
        url == GITHUB_RELEASES_URL
            || url.starts_with("https://github.com/OarChat/OarChat/releases/")
    }

    pub(super) fn safe_fallback_url(explicit: Option<&str>, signed_configured: bool) -> String {
        if signed_configured && let Some(u) = explicit.filter(|u| is_trusted_github_release_url(u))
        {
            return u.to_string();
        }
        GITHUB_RELEASES_URL.to_string()
    }

    fn is_packaged_signing_configured(packaged: Option<&PackagedConfigMeta>) -> bool {
        packaged.is_some_and(|p| {
            p.config
                .public_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
        })
    }

    fn runtime_signing_configured() -> bool {
        global::<UpdaterRuntime>()
            .with_untracked(|rt| is_packaged_signing_configured(rt.packaged.as_ref()))
    }

    fn apply_packaged_config(store: ClientStore, packaged: Option<PackagedConfigMeta>) {
        let signed = is_packaged_signing_configured(packaged.as_ref());
        batch(|| {
            if let Some(ref meta) = packaged {
                store.desktop_app_version.set(meta.config.version.clone());
                store
                    .desktop_update_beta_available
                    .set(meta.config.channels.contains_key("beta"));
            }
            store.desktop_update_signed_configured.set(signed);
        });
        global::<UpdaterRuntime>().update(|rt| {
            rt.packaged = packaged;
            rt.packaged_loaded = true;
        });
    }

    async fn ensure_packaged_config_loaded(store: ClientStore) {
        let loaded = global::<UpdaterRuntime>().with_untracked(|rt| rt.packaged_loaded);
        if loaded {
            return;
        }
        if let Some(packaged) = run_off_engine(read_packaged_config).await {
            apply_packaged_config(store, packaged);
        }
    }

    fn packaged_config_path() -> Option<PathBuf> {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .or_else(|_| std::env::current_exe())
            .ok()?;
        let parent = exe.parent()?;
        let root = if cfg!(target_os = "macos") {
            let bundle = parent.parent()?.parent()?;
            bundle.extension().filter(|e| *e == "app")?;
            bundle
        } else {
            parent
        };
        let nsh_dir = if cfg!(target_os = "macos") {
            root.join("Contents/Resources/nsh")
        } else {
            root.join("nsh")
        };
        Some(nsh_dir.join("assets").join(nsh_updater::CONFIG_ASSET))
    }

    fn read_packaged_config() -> Option<PackagedConfigMeta> {
        let path = packaged_config_path()?;
        let bytes = std::fs::read(path).ok()?;
        let config = nsh_updater::Config::parse(&bytes).ok()?;
        // Clean up any post-update leftovers (notably on Windows) off the Engine thread
        // even when subsequent checks find the app already up-to-date.
        if let Some(inst) = nsh_updater::install::Installation::current(&config.id, &bytes) {
            inst.remove_leftovers();
        }
        Some(PackagedConfigMeta { config })
    }

    fn fallback_github_config(current_version: String) -> nsh_updater::Config {
        let mut cfg = nsh_updater::Config::default();
        cfg.id = "com.omachat.omachatApp".to_string();
        cfg.version = current_version;
        cfg.name = Some("OarChat".to_string());
        cfg.github = Some(GITHUB_REPO.to_string());
        cfg
    }

    fn effective_config_for_channel(
        store: ClientStore,
        ch: DesktopUpdateChannel,
    ) -> nsh_updater::Config {
        let base = global::<UpdaterRuntime>().with_untracked(|rt| {
            rt.packaged
                .as_ref()
                .map(|p| p.config.clone())
                .unwrap_or_else(|| {
                    fallback_github_config(store.desktop_app_version.get_untracked())
                })
        });
        if ch == DesktopUpdateChannel::Beta {
            base.channel("beta").unwrap_or(base)
        } else {
            base
        }
    }

    fn current_prefs(store: ClientStore) -> UpdaterPrefs {
        UpdaterPrefs {
            auto_download: store.desktop_update_auto_download.get_untracked(),
            channel: store
                .desktop_update_channel
                .get_untracked()
                .as_str()
                .to_string(),
            skipped_version: store.desktop_update_skipped_version.get_untracked(),
        }
    }

    pub(super) fn persist_prefs_async(store: ClientStore) {
        let Some(dir) = data_dir() else { return };
        let prefs = current_prefs(store);
        if PREFS_WRITE_QUEUE.enqueue(dir, prefs) {
            spawn_updater_task(async move {
                let _ = run_off_engine(|| PREFS_WRITE_QUEUE.drain_blocking()).await;
            });
        }
    }

    async fn parse_notes_off_engine(notes: Option<String>) -> Option<Arc<ParsedMessageContent>> {
        let raw = notes.filter(|s| !s.trim().is_empty())?;
        run_off_engine(move || Arc::new(oarchat_markdown::parse_message(&raw))).await
    }

    fn is_on_settings_about(store: ClientStore) -> bool {
        store.settings_open.get_untracked()
            && store.settings_section.get_untracked() == SettingsSection::About
    }

    fn update_info_parsed_notes(
        store: ClientStore,
        version: String,
        parsed: Arc<ParsedMessageContent>,
    ) {
        store.desktop_update_state.update(|st| {
            let matches = |info: &mut DesktopUpdateInfo| {
                if info.version == version {
                    info.parsed_notes = Some(parsed.clone());
                }
            };
            match st {
                DesktopUpdateState::Available(i)
                | DesktopUpdateState::Downloading { info: i, .. }
                | DesktopUpdateState::ReadyToRestart(i)
                | DesktopUpdateState::Installing(i)
                | DesktopUpdateState::Skipped(i) => matches(i),
                DesktopUpdateState::Failed { info: Some(i), .. } => matches(i),
                _ => {}
            }
        });
    }

    fn enrich_info_from_manifest(
        store: ClientStore,
        version: String,
        is_delta: bool,
        download_size: Option<u64>,
        fallback_url: Option<String>,
    ) {
        store.desktop_update_state.update(|st| {
            let apply = |info: &mut DesktopUpdateInfo| {
                if info.version == version {
                    info.is_delta = is_delta;
                    if download_size.is_some() {
                        info.download_size = download_size;
                    }
                    if let Some(ref u) = fallback_url
                        && info.url == GITHUB_RELEASES_URL
                    {
                        info.url = u.clone();
                    }
                }
            };
            match st {
                DesktopUpdateState::Available(i)
                | DesktopUpdateState::Downloading { info: i, .. }
                | DesktopUpdateState::ReadyToRestart(i)
                | DesktopUpdateState::Installing(i)
                | DesktopUpdateState::Skipped(i) => apply(i),
                DesktopUpdateState::Failed { info: Some(i), .. } => apply(i),
                _ => {}
            }
        });
    }

    async fn fetch_url_bytes(
        url: &str,
        timeout: Duration,
        timeout_msg: &str,
    ) -> Result<(u16, Vec<u8>), String> {
        let req = fetch(HttpRequest {
            method: "GET".to_string(),
            url: url.to_string(),
            headers: vec![("User-Agent".to_string(), "OarChat-Desktop".to_string())],
            body: HttpBody::Empty,
            follow_redirects: true,
            cache: HttpCache::NoStore,
        });
        let resp = match with_timeout(timeout, req).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => return Err(e),
            Err(()) => return Err(timeout_msg.to_string()),
        };
        Ok((resp.status(), resp.body))
    }

    enum ManifestOutcome {
        UpToDate,
        Available(Box<nsh_updater::Available>),
        Error(String),
    }

    async fn inspect_manifest_via_fetch(
        config: nsh_updater::Config,
        locale_tag: String,
        timeout_msg: String,
    ) -> ManifestOutcome {
        let manifest_url = config.manifest_url();
        if manifest_url.is_empty() {
            return ManifestOutcome::UpToDate;
        }
        let manifest_timeout = Duration::from_secs(UPDATE_MANIFEST_FETCH_TIMEOUT_SECS);
        let (status, manifest_bytes) =
            match fetch_url_bytes(&manifest_url, manifest_timeout, &timeout_msg).await {
                Ok(v) => v,
                Err(e) => return ManifestOutcome::Error(e),
            };
        if status == 404 {
            // No published GitHub Release carrying `latest.json` yet.
            return ManifestOutcome::UpToDate;
        }
        if !(200..300).contains(&status) {
            return ManifestOutcome::Error(format!("HTTP {status}"));
        }
        let sig_bytes = if let Some(sig_url) = config.signature_url() {
            match fetch_url_bytes(&sig_url, manifest_timeout, &timeout_msg).await {
                Ok((st, bytes)) if (200..300).contains(&st) => Some(bytes),
                Ok((st, _)) => return ManifestOutcome::Error(format!("signature HTTP {st}")),
                Err(e) => return ManifestOutcome::Error(e),
            }
        } else {
            None
        };
        let signed_cfg = config.public_key.is_some();
        let platform = nsh_updater::platform();
        let checked = run_off_engine(move || {
            config
                .check(&manifest_bytes, sig_bytes.as_deref(), &platform)
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|| Err("background task cancelled".to_string()));
        let mut avail = match checked {
            Ok(Some(a)) => a,
            Ok(None) => return ManifestOutcome::UpToDate,
            Err(e) => return ManifestOutcome::Error(e),
        };
        let notes_timeout = Duration::from_secs(UPDATE_NOTES_FETCH_TIMEOUT_SECS);
        if let Some(notes_file) =
            nsh_updater::notes_for(&avail.localized_notes, &locale_tag).cloned()
            && (signed_cfg || is_trusted_github_release_url(&notes_file.url))
            && let Ok((st, bytes)) =
                fetch_url_bytes(&notes_file.url, notes_timeout, &timeout_msg).await
            && (200..300).contains(&st)
            && let Some(Ok(localized)) = run_off_engine(move || {
                nsh_updater::open_notes(&notes_file, bytes).map_err(|e| e.to_string())
            })
            .await
        {
            avail.notes = Some(localized);
        }
        ManifestOutcome::Available(Box::new(avail))
    }

    fn spawn_manifest_metadata_enrichment(
        store: ClientStore,
        version: String,
        channel: DesktopUpdateChannel,
        signed: bool,
    ) {
        let cfg = effective_config_for_channel(store, channel);
        let loc = store.locale.get_untracked().code().to_string();
        let timeout_msg = store.tr("updaterErrorTimeout");
        spawn_updater_task(async move {
            if let ManifestOutcome::Available(avail) =
                inspect_manifest_via_fetch(cfg, loc, timeout_msg).await
                && avail.version == version
            {
                let is_delta = avail.delta.is_some();
                let size = avail.delta.as_ref().map(|d| d.size).or(avail.size);
                let url = if signed && is_trusted_github_release_url(&avail.url) {
                    Some(avail.url)
                } else {
                    None
                };
                enrich_info_from_manifest(store, version, is_delta, size, url);
            }
        });
    }

    pub(super) fn run_prompt_download(
        store: ClientStore,
        prompt: UpdatePrompt,
        info: DesktopUpdateInfo,
    ) {
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
        let ver = info.version.clone();
        let fallback_url = info.url.clone();
        batch(|| {
            store.desktop_update_sidebar_dismissed.set(false);
            store
                .desktop_update_state
                .set(DesktopUpdateState::Downloading {
                    info: info.clone(),
                    received: 0,
                    total: info.download_size,
                });
        });
        let dl_fut = prompt.download(move |received, total| {
            store.desktop_update_state.update(|st| {
                if let DesktopUpdateState::Downloading {
                    info: cur,
                    received: r,
                    total: t,
                } = st
                    && cur.version == ver
                {
                    *r = received;
                    if let Some(tot) = total {
                        *t = Some(tot);
                        cur.download_size = Some(tot);
                    }
                }
            });
        });
        let ver_done = info.version.clone();
        spawn_updater_task(async move {
            match dl_fut.await {
                Ok(()) => match prompt.install_on_quit().await {
                    Ok(()) => {
                        let latest_info = store
                            .desktop_update_state
                            .get_untracked()
                            .info()
                            .filter(|i| i.version == ver_done)
                            .cloned()
                            .unwrap_or(info);
                        batch(|| {
                            store.desktop_update_sidebar_dismissed.set(false);
                            store
                                .desktop_update_state
                                .set(DesktopUpdateState::ReadyToRestart(latest_info));
                        });
                    }
                    Err(err) => {
                        let latest_info = store
                            .desktop_update_state
                            .get_untracked()
                            .info()
                            .cloned()
                            .unwrap_or(info);
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(latest_info),
                            message: err,
                            fallback_url,
                        });
                    }
                },
                Err(err) => {
                    let latest_info = store
                        .desktop_update_state
                        .get_untracked()
                        .info()
                        .cloned()
                        .unwrap_or(info);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(latest_info),
                        message: err,
                        fallback_url,
                    });
                }
            }
        });
    }

    pub(super) struct UpdatePromptPayload<'a> {
        pub current_version: &'a str,
        pub version: &'a str,
        pub notes: Option<&'a str>,
        pub can_install: bool,
    }

    /// Core presenter callback invoked by `set_update_presenter`.
    /// Always returns `true` (consumed) — including for superseded/stale checks —
    /// so NSH 0.10.1 (`runtime/updater/prompt.rs`) NEVER falls back to opening its
    /// unlocalized default OS alert dialog (`ask_in_alert`) for an obsolete channel.
    pub(super) fn present_update_payload(
        store: ClientStore,
        payload: UpdatePromptPayload<'_>,
        raw_prompt: Option<&UpdatePrompt>,
    ) -> bool {
        let cur_state = store.desktop_update_state.get_untracked();
        let mut active_ctx = None;
        global::<UpdaterRuntime>().update(|rt| {
            active_ctx = rt.coordinator.on_presenter_called(&cur_state);
        });
        let Some((_seq, is_manual, check_channel)) = active_ctx else {
            // Superseded or stale check (e.g. channel switched or download started mid-flight):
            // return `true` (consumed without UI) so NSH never pops its fallback alert.
            return true;
        };
        let signed = runtime_signing_configured();
        let verified_installable = can_self_install_verified(payload.can_install, signed);
        let mut prefetched = None;
        global::<UpdaterRuntime>().update(|rt| {
            rt.prompt = if verified_installable {
                raw_prompt.cloned()
            } else {
                None
            };
            if rt
                .prefetched_meta
                .as_ref()
                .is_some_and(|m| m.version == payload.version)
            {
                prefetched = rt.prefetched_meta.take();
            }
        });
        let cur_ver = if payload.current_version.trim().is_empty() {
            store.desktop_app_version.get_untracked()
        } else {
            payload.current_version.to_string()
        };
        let (prefetched_notes, prefetched_delta, prefetched_size, prefetched_url) = match prefetched
        {
            Some(meta) => (
                meta.parsed_notes,
                meta.is_delta,
                meta.download_size,
                meta.url,
            ),
            None => (None, false, None, None),
        };
        let has_prefetched = prefetched_url.is_some() || prefetched_size.is_some();
        let info = DesktopUpdateInfo {
            version: payload.version.to_string(),
            current_version: cur_ver,
            notes: payload.notes.map(ToOwned::to_owned),
            parsed_notes: prefetched_notes,
            url: prefetched_url.unwrap_or_else(|| GITHUB_RELEASES_URL.to_string()),
            can_install: verified_installable,
            is_signed: signed,
            is_delta: prefetched_delta,
            download_size: prefetched_size,
            platform_label: desktop_platform_label(),
        };
        if info.parsed_notes.is_none() && info.notes.is_some() {
            let ver = info.version.clone();
            let raw_notes = info.notes.clone();
            spawn_updater_task(async move {
                if let Some(parsed) = parse_notes_off_engine(raw_notes).await {
                    update_info_parsed_notes(store, ver, parsed);
                }
            });
        }
        if !has_prefetched {
            spawn_manifest_metadata_enrichment(store, info.version.clone(), check_channel, signed);
        }

        let skipped = store.desktop_update_skipped_version.get_untracked();
        if !is_manual && skipped.as_deref() == Some(info.version.as_str()) {
            store
                .desktop_update_state
                .set(DesktopUpdateState::Skipped(info));
            return true;
        }

        let auto_dl = store.desktop_update_auto_download.get_untracked();
        if auto_dl
            && verified_installable
            && let Some(prompt) = raw_prompt
        {
            run_prompt_download(store, prompt.clone(), info);
            if is_manual {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            }
        } else {
            batch(|| {
                store.desktop_update_sidebar_dismissed.set(false);
                store
                    .desktop_update_state
                    .set(DesktopUpdateState::Available(info));
                if is_manual {
                    store.overlay.set(Some(Ov::DesktopUpdateDialog));
                }
            });
        }
        true
    }

    pub(super) fn wire(store: ClientStore) {
        let already_wired = global::<UpdaterRuntime>().with_untracked(|rt| rt.wired);
        if already_wired {
            return;
        }
        global::<UpdaterRuntime>().update(|rt| rt.wired = true);

        // 1. Install our Quiet Precision presenter so `prompt_for_update` never opens
        //    the unlocalized default Sparkle window or native English OS alerts.
        set_update_presenter(move |prompt: &UpdatePrompt| {
            present_update_payload(
                store,
                UpdatePromptPayload {
                    current_version: &prompt.current_version,
                    version: &prompt.version,
                    notes: prompt.notes.as_deref(),
                    can_install: prompt.can_install,
                },
                Some(prompt),
            )
        });

        // 2. Hydrate persisted preferences & packaged `nsh-updater.json` off the UI thread.
        let dir = data_dir();
        spawn_updater_task(async move {
            let loaded = run_off_engine(move || {
                let prefs = UpdaterPrefs::load_from(dir.as_deref());
                let packaged = read_packaged_config();
                (prefs, packaged)
            })
            .await;
            if let Some((prefs, packaged)) = loaded {
                batch(|| {
                    store.desktop_update_auto_download.set(prefs.auto_download);
                    store
                        .desktop_update_channel
                        .set(DesktopUpdateChannel::from_name(&prefs.channel));
                    store
                        .desktop_update_skipped_version
                        .set(prefs.skipped_version);
                });
                apply_packaged_config(store, packaged);
            }
        });

        // 3. Schedule silent startup check (+15s) and periodic 4h checks (never during screenshot runs).
        if std::env::var_os("OARCHAT_SCREENSHOT_SCENARIO").is_none() {
            spawn_updater_task(async move {
                timer(Duration::from_secs(STARTUP_QUIET_CHECK_DELAY_SECS)).await;
                check(store, false);
                loop {
                    timer(Duration::from_secs(PERIODIC_QUIET_CHECK_SECS)).await;
                    check(store, false);
                }
            });
        }
    }

    pub(super) fn on_channel_changed(channel: DesktopUpdateChannel) {
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_channel_changed(channel));
    }

    pub(super) fn check(store: ClientStore, manual: bool) {
        let ch = store.desktop_update_channel.get_untracked();
        check_on_channel(store, manual, ch);
    }

    fn check_on_channel(store: ClientStore, manual: bool, ch: DesktopUpdateChannel) {
        let cur_state = store.desktop_update_state.get_untracked();
        let mut decision = CheckDecision::Ignore;
        global::<UpdaterRuntime>().update(|rt| {
            decision = rt.coordinator.request_check(&cur_state, manual, ch);
        });

        match decision {
            CheckDecision::Ignore => {}
            CheckDecision::OpenDialogOnly => {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            }
            CheckDecision::MergedIntoInFlight { set_checking_state }
            | CheckDecision::QueuedBehindSuperseded { set_checking_state } => {
                if set_checking_state {
                    store.desktop_update_state.set(DesktopUpdateState::Checking);
                }
            }
            CheckDecision::StartNew { seq, channel } => {
                store.desktop_update_check_seq.set(seq);
                if manual {
                    store.desktop_update_state.set(DesktopUpdateState::Checking);
                }
                spawn_serialized_check(store, seq, channel);
            }
        }
    }

    async fn run_check_body(store: ClientStore, seq: u64, locale_tag: String) {
        // Ensure packaged `nsh-updater.json` (and its pinned `publicKey`) is loaded
        // before verifying the manifest or invoking NSH's native update prompt.
        ensure_packaged_config_loaded(store).await;

        let cur_state = store.desktop_update_state.get_untracked();
        let Some(active_channel) = global::<UpdaterRuntime>().with_untracked(|rt| {
            rt.coordinator
                .should_run_readonly_manifest_check(seq, &cur_state)
        }) else {
            return;
        };

        // 1. Fetch & cryptographically verify `latest.json` (+ `latest.json.sig` when
        //    `publicKey` is pinned) ONCE with a bounded timeout.
        //    - UpToDate: finishes in a single network pass (no redundant second fetch).
        //    - Error / Timeout: surfaces cleanly within `UPDATE_MANIFEST_FETCH_TIMEOUT_SECS`.
        //    - Available: invokes NSH `prompt_for_update` only on signed builds when a
        //      newer release actually exists to stage/install.
        let cfg = effective_config_for_channel(store, active_channel);
        let current_version = cfg.version.clone();
        let signed_configured = runtime_signing_configured();
        let signed = cfg.public_key.is_some();
        let timeout_msg = store.tr("updaterErrorTimeout");
        let outcome = inspect_manifest_via_fetch(cfg, locale_tag.clone(), timeout_msg).await;

        let cur_state = store.desktop_update_state.get_untracked();
        let Some(is_manual) = global::<UpdaterRuntime>()
            .with_untracked(|rt| rt.coordinator.can_commit_manifest_result(seq, &cur_state))
        else {
            return;
        };

        match outcome {
            ManifestOutcome::UpToDate => {
                if is_manual {
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::UpToDate {
                            current_version: current_version.clone(),
                        });
                    if !is_on_settings_about(store) {
                        store.show_toast(
                            store.tr_args("updaterToastUpToDate", &[("version", &current_version)]),
                            OpsToastTone::Info,
                        );
                    }
                }
            }
            ManifestOutcome::Error(err) => {
                if is_manual {
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: None,
                        message: err.clone(),
                        fallback_url: GITHUB_RELEASES_URL.to_string(),
                    });
                    if !is_on_settings_about(store) {
                        store.show_toast(
                            store.tr_args("updaterToastCheckFailed", &[("error", &err)]),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
            ManifestOutcome::Available(avail) => {
                let parsed_notes = parse_notes_off_engine(avail.notes.clone()).await;
                let is_delta = avail.delta.is_some();
                let download_size = avail.delta.as_ref().map(|d| d.size).or(avail.size);
                let safe_url = safe_fallback_url(Some(&avail.url), signed);

                let cur_state_now = store.desktop_update_state.get_untracked();
                let still_active = !is_download_or_install_active(&cur_state_now)
                    && global::<UpdaterRuntime>().with_untracked(|rt| {
                        rt.coordinator
                            .in_flight
                            .as_ref()
                            .is_some_and(|a| a.seq == seq && !a.superseded && !a.presented)
                    });

                if should_invoke_nsh_prompt(signed_configured, still_active) {
                    global::<UpdaterRuntime>().update(|rt| {
                        rt.prefetched_meta = Some(PrefetchedReleaseMeta {
                            version: avail.version.clone(),
                            is_delta,
                            download_size,
                            parsed_notes: parsed_notes.clone(),
                            url: Some(safe_url.clone()),
                        });
                    });
                    let beta_avail = store.desktop_update_beta_available.get_untracked();
                    let mut opts = UpdatePromptOptions::default()
                        .quiet(true)
                        .locale(locale_tag);
                    if active_channel == DesktopUpdateChannel::Beta && beta_avail {
                        opts = opts.channel("beta");
                    }
                    let _ = with_timeout(
                        Duration::from_secs(UPDATE_PROMPT_TIMEOUT_SECS),
                        prompt_for_update(opts),
                    )
                    .await;
                    global::<UpdaterRuntime>().update(|rt| {
                        rt.prefetched_meta = None;
                    });
                }

                // Commit the verified read-only `Available` result when unsigned or if
                // `prompt_for_update` timed out / did not invoke the presenter.
                let cur_state_after = store.desktop_update_state.get_untracked();
                let still_manual = global::<UpdaterRuntime>().with_untracked(|rt| {
                    rt.coordinator
                        .can_commit_manifest_result(seq, &cur_state_after)
                });
                if let Some(is_manual_now) = still_manual {
                    let info = DesktopUpdateInfo {
                        version: avail.version,
                        current_version,
                        notes: avail.notes,
                        parsed_notes,
                        url: safe_url,
                        can_install: false,
                        is_signed: signed,
                        is_delta,
                        download_size,
                        platform_label: desktop_platform_label(),
                    };
                    let skipped = store.desktop_update_skipped_version.get_untracked();
                    if !is_manual_now && skipped.as_deref() == Some(info.version.as_str()) {
                        store
                            .desktop_update_state
                            .set(DesktopUpdateState::Skipped(info));
                    } else {
                        batch(|| {
                            store.desktop_update_sidebar_dismissed.set(false);
                            store
                                .desktop_update_state
                                .set(DesktopUpdateState::Available(info));
                            if is_manual_now {
                                store.overlay.set(Some(Ov::DesktopUpdateDialog));
                            }
                        });
                    }
                }
            }
        }
    }

    fn spawn_serialized_check(store: ClientStore, seq: u64, _channel: DesktopUpdateChannel) {
        let locale_tag = store.locale.get_untracked().code().to_string();
        spawn_updater_task(async move {
            run_check_body(store, seq, locale_tag).await;

            let mut finished = (false, None);
            global::<UpdaterRuntime>().update(|rt| {
                finished = rt.coordinator.finish_check(seq);
            });
            let (_was_superseded, next_pending) = finished;
            let cur_state = store.desktop_update_state.get_untracked();
            if let Some(pending) = next_pending
                && !is_download_or_install_active(&cur_state)
            {
                check_on_channel(store, pending.manual, pending.channel);
            } else if matches!(cur_state, DesktopUpdateState::Checking) {
                // Guarantee a completed check can never strand the UI in `Checking`.
                store.desktop_update_state.set(DesktopUpdateState::Idle);
            }
        });
    }

    pub(super) fn start_download(store: ClientStore) {
        let cur_state = store.desktop_update_state.get_untracked();
        if is_download_or_install_active(&cur_state) {
            return;
        }
        let Some(info) = cur_state.info().cloned() else {
            check(store, true);
            return;
        };
        let signed = runtime_signing_configured();
        let prompt = global::<UpdaterRuntime>().with_untracked(|rt| rt.prompt.clone());
        match prompt {
            Some(prompt)
                if info.is_signed
                    && info.can_install
                    && can_self_install_verified(prompt.can_install, signed)
                    && prompt.version == info.version =>
            {
                global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
                run_prompt_download(store, prompt, info);
            }
            _ => open_fallback_url(store, Some(&info.url)),
        }
    }

    pub(super) fn install_and_restart(store: ClientStore) {
        let cur_state = store.desktop_update_state.get_untracked();
        if matches!(cur_state, DesktopUpdateState::Installing(_)) {
            return;
        }
        let Some(info) = cur_state.info().cloned() else {
            return;
        };
        let signed = runtime_signing_configured();
        let prompt = global::<UpdaterRuntime>().with_untracked(|rt| rt.prompt.clone());
        let Some(prompt) = prompt.filter(|p| {
            info.is_signed
                && info.can_install
                && can_self_install_verified(p.can_install, signed)
                && p.version == info.version
        }) else {
            open_fallback_url(store, Some(&info.url));
            return;
        };
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
        let fallback_url = safe_fallback_url(Some(&info.url), signed);
        store
            .desktop_update_state
            .set(DesktopUpdateState::Installing(info.clone()));
        store.persist_boot_snapshot();
        spawn_updater_task(async move {
            crate::local_cache::flush_for_app_restart_async().await;
            if let Err(err) = prompt.install_and_restart().await {
                store.desktop_update_state.set(DesktopUpdateState::Failed {
                    info: Some(info),
                    message: err.clone(),
                    fallback_url,
                });
                store.show_toast(
                    store.tr_args("updaterToastInstallFailed", &[("error", &err)]),
                    OpsToastTone::Error,
                );
            }
        });
    }

    pub(super) fn open_fallback_url(store: ClientStore, explicit: Option<&str>) {
        let signed = runtime_signing_configured();
        let url = safe_fallback_url(explicit, signed);
        store.show_toast(store.tr("updaterToastOpeningGithub"), OpsToastTone::Info);
        spawn_updater_task(async move {
            let _ = open_url(url).await;
        });
    }

    #[cfg(test)]
    pub(super) fn test_prefs_roundtrip(dir: &Path) -> UpdaterPrefs {
        let prefs = UpdaterPrefs {
            auto_download: false,
            channel: "beta".to_string(),
            skipped_version: Some("1.1.0".to_string()),
        };
        prefs.save_to(Some(dir));
        UpdaterPrefs::load_from(Some(dir))
    }
}

/// Initializes the desktop auto-updater runtime (presenter, persisted prefs, quiet schedule).
pub fn wire_desktop_updater(store: ClientStore) {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::wire(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Triggers an update check (`manual = true` surfaces UpToDate / Error / Dialog feedback).
pub fn check_for_updates(store: ClientStore, manual: bool) {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::check(store, manual);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = (store, manual);
}

/// Starts downloading the currently available update (or opens GitHub Releases if read-only/dev).
pub fn start_update_download(store: ClientStore) {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::start_download(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Installs the staged update and restarts the app into the new version.
pub fn install_and_restart_update(store: ClientStore) {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::install_and_restart(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Keeps the staged update for quit-time installation and closes the modal.
pub fn defer_install_on_quit(store: ClientStore) {
    store.persist_boot_snapshot();
    crate::local_cache::checkpoint_wal_background();
    store.close_overlay();
    store.show_toast(store.tr("updaterToastInstallOnQuit"), OpsToastTone::Info);
}

/// Marks the currently offered version as skipped for future quiet checks.
pub fn skip_current_update(store: ClientStore) {
    let Some(info) = store.desktop_update_state.get_untracked().info().cloned() else {
        store.close_overlay();
        return;
    };
    let ver = info.version.clone();
    batch(|| {
        store.desktop_update_skipped_version.set(Some(ver.clone()));
        store
            .desktop_update_state
            .set(DesktopUpdateState::Skipped(info));
        store.close_overlay();
    });
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::persist_prefs_async(store);
    store.show_toast(
        store.tr_args("updaterToastSkipped", &[("version", &ver)]),
        OpsToastTone::Info,
    );
}

/// Opens the update's GitHub Releases download page in the system browser.
pub fn open_github_releases_fallback(store: ClientStore) {
    let url = match store.desktop_update_state.get_untracked() {
        DesktopUpdateState::Failed { fallback_url, .. } => Some(fallback_url),
        other => other.info().map(|i| i.url.clone()),
    };
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::open_fallback_url(store, url.as_deref());
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (store, url);
    }
}

/// Updates the auto-download-on-quit toggle (quiet inline state, no toast per Toast Restraint).
pub fn set_auto_download_pref(store: ClientStore, enabled: bool) {
    store.desktop_update_auto_download.set(enabled);
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::persist_prefs_async(store);
}

/// Switches the active release channel (`Stable` / `Beta`) quietly without toast noise.
pub fn set_update_channel_pref(store: ClientStore, channel: DesktopUpdateChannel) {
    if store.desktop_update_channel.get_untracked() == channel {
        return;
    }
    batch(|| {
        store.desktop_update_channel.set(channel);
        if matches!(
            store.desktop_update_state.get_untracked(),
            DesktopUpdateState::UpToDate { .. } | DesktopUpdateState::Skipped(_)
        ) {
            store.desktop_update_state.set(DesktopUpdateState::Idle);
        }
    });
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        engine::on_channel_changed(channel);
        engine::persist_prefs_async(store);
    }
}

/// Reactive application menu label (`OarChat ▸ Check for Updates…` / `Restart to Update vX.Y.Z…`).
pub fn desktop_updater_menu_label(store: ClientStore) -> String {
    match store.desktop_update_state.get() {
        DesktopUpdateState::ReadyToRestart(info) => {
            store.tr_args("updaterMenuRestart", &[("version", &info.version)])
        }
        DesktopUpdateState::Available(info) => {
            store.tr_args("updaterMenuAvailable", &[("version", &info.version)])
        }
        _ => store.tr("updaterMenuCheck"),
    }
}

/// Handles clicking the `OarChat ▸ Check for Updates…` desktop application menu item.
pub fn handle_desktop_updater_menu_select(store: ClientStore) {
    match store.desktop_update_state.get_untracked() {
        DesktopUpdateState::Available(_)
        | DesktopUpdateState::Downloading { .. }
        | DesktopUpdateState::ReadyToRestart(_) => {
            store.overlay.set(Some(Ov::DesktopUpdateDialog));
        }
        _ => check_for_updates(store, true),
    }
}

// ============================================================================
// Quiet Precision v5.0 Desktop Updater UI Components
// ============================================================================

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}
fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}
fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s).text_size(px(sz)).text_color(c)
}

fn progress_bar_track(pct: u8) -> View {
    let clamped = pct.min(100) as f32;
    view()
        .w_full()
        .h(px(4.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden()
        .child(
            view()
                .h_full()
                .w(percentage(clamped))
                .rounded(px(R::FULL))
                .bg(P::brand_surface()),
        )
}

fn status_pill(id: &str, label: String, tone: StatusPillTone) -> View {
    let (bg, border, fg) = match tone {
        StatusPillTone::Neutral => (P::subtle(), P::line(), P::ink2()),
        StatusPillTone::Green => (P::green_soft(), P::green_border(), P::green()),
        StatusPillTone::Accent => (P::accent_soft(), P::accent_border(), P::accent()),
        StatusPillTone::Error => (P::red_soft(), P::danger_border(), P::red()),
    };
    view()
        .test_id(id)
        .h(px(20.0))
        .px(px(7.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .justify_center()
        .child(tm(label, 11.0, fg).tabular_nums())
}

#[derive(Clone, Copy)]
enum StatusPillTone {
    Neutral,
    Green,
    Accent,
    Error,
}

/// Subtle 34×34 update button in the 56pt desktop Icon Rail (visible whenever an update
/// is available, downloading, ready, or failed — remains reachable after sidebar dismissal).
pub fn desktop_updater_rail_button(store: ClientStore) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().child(dynamic(move || {
        let st = store.desktop_update_state.get();
        if !st.shows_rail_indicator() {
            return view();
        }
        let (icon_fg, dot_bg) = match st {
            DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
                (P::green(), P::green_dot())
            }
            DesktopUpdateState::Failed { .. } => (P::red(), P::red()),
            _ => (P::accent(), P::accent()),
        };
        let b = ui_pressable("rail-update-trigger", move || {
            store.overlay.set(Some(Ov::DesktopUpdateDialog));
        })
        .window_drag(false)
        .relative()
        .w(px(34.0))
        .h(px(34.0))
        .rounded(px(R::SM))
        .items_center()
        .justify_center();
        let b = with_icon_btn_feedback_store(b, store)
            .tooltip(oarchat_tooltip(move || {
                SharedString::from(store.tr("updaterRailTooltip"))
            }))
            .child(tide_icon(I::ArrowUp, 16.0, icon_fg))
            .child(
                view()
                    .test_id("rail-update-dot")
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(dot_bg)
                    .border_1()
                    .border_color(P::canvas()),
            );
        view()
            .flex_col()
            .items_center()
            .child(b)
            .child(view().h(px(4.0)))
    }))
}

/// Quiet ceramic update notice card mounted above the bottom user footer of the 236pt
/// desktop channel sidebar (`workspace_channel_sidebar`). Zero chat-feed layout shift.
pub fn desktop_updater_sidebar_card(store: ClientStore, lpad: f32, rpad: f32) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().w_full().child(dynamic(move || {
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        if store.desktop_update_sidebar_dismissed.get() || !st.shows_sidebar_card() {
            return view();
        }
        let vp = store.viewport.get_untracked();
        let sidebar_pri_var = if store.overlay.get().is_some()
            || store.inline_editing_message_id.get().is_some()
            || store.right_panel.get() == crate::state::RightPanel::ChannelSettings
        {
            BVar::Secondary
        } else {
            BVar::Primary
        };
        let (dot_color, title_txt, sub_txt, prog_pct, actions_row) = match st {
            DesktopUpdateState::ReadyToRestart(info) => {
                let pri = oarchat_action_button(
                    "sidebar-update-primary-btn",
                    None,
                    store.t("updaterActionRestart"),
                    sidebar_pri_var,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || install_and_restart_update(store),
                )
                .flex_1()
                .min_h(px(28.0))
                .px(px(10.0));
                let det = oarchat_action_button(
                    "sidebar-update-details-btn",
                    None,
                    store.t("updaterActionDetails"),
                    BVar::Soft,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
                )
                .min_h(px(28.0))
                .px(px(10.0));
                (
                    P::green_dot(),
                    store.tr_args("updaterCardReadyTitle", &[("version", &info.version)]),
                    store.tr("updaterCardReadySub"),
                    None,
                    Some(ui_row(6.0).w_full().child(pri).child(det)),
                )
            }
            DesktopUpdateState::Installing(info) => (
                P::green_dot(),
                store.tr_args("updaterCardReadyTitle", &[("version", &info.version)]),
                store.tr("updaterActionInstalling"),
                Some(100u8),
                None,
            ),
            DesktopUpdateState::Available(info) => {
                let sub = match info.download_size {
                    Some(sz) => store.tr_args(
                        "updaterCardAvailableSizeSub",
                        &[("size", &format_update_bytes(sz))],
                    ),
                    None => store.tr("updaterCardAvailableSub"),
                };
                let pri_lbl = if info.can_install {
                    "updaterActionDownload"
                } else {
                    "updaterActionOpenGithub"
                };
                let pri = oarchat_action_button(
                    "sidebar-update-primary-btn",
                    None,
                    store.t(pri_lbl),
                    sidebar_pri_var,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || start_update_download(store),
                )
                .flex_1()
                .min_h(px(28.0))
                .px(px(10.0));
                let det = oarchat_action_button(
                    "sidebar-update-details-btn",
                    None,
                    store.t("updaterActionNotes"),
                    BVar::Soft,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
                )
                .min_h(px(28.0))
                .px(px(10.0));
                (
                    P::accent(),
                    store.tr_args("updaterCardAvailableTitle", &[("version", &info.version)]),
                    sub,
                    None,
                    Some(ui_row(6.0).w_full().child(pri).child(det)),
                )
            }
            DesktopUpdateState::Downloading {
                info,
                received,
                total,
            } => {
                let pct = download_percent(received, total);
                let recv_str = format_update_bytes(received);
                let sub = match (total, pct) {
                    (Some(tot), Some(p)) => store.tr_args(
                        "updaterCardDownloadingPctSub",
                        &[
                            ("received", &recv_str),
                            ("total", &format_update_bytes(tot)),
                            ("pct", &p.to_string()),
                        ],
                    ),
                    _ => {
                        store.tr_args("updaterCardDownloadingBytesSub", &[("received", &recv_str)])
                    }
                };
                (
                    P::accent(),
                    store.tr_args("updaterCardDownloadingTitle", &[("version", &info.version)]),
                    sub,
                    Some(pct.unwrap_or(18)),
                    None,
                )
            }
            DesktopUpdateState::Failed { .. } => {
                let retry = oarchat_action_button(
                    "sidebar-update-primary-btn",
                    None,
                    store.t("updaterActionRetry"),
                    BVar::Secondary,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || check_for_updates(store, true),
                )
                .flex_1()
                .min_h(px(28.0))
                .px(px(10.0));
                let gh = oarchat_action_button(
                    "sidebar-update-details-btn",
                    None,
                    store.t("updaterActionOpenGithub"),
                    BVar::Soft,
                    ViewportProfile {
                        is_touch: false,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || open_github_releases_fallback(store),
                )
                .min_h(px(28.0))
                .px(px(10.0));
                (
                    P::red(),
                    store.tr("updaterCardErrorTitle"),
                    store.tr("updaterCardErrorSub"),
                    None,
                    Some(ui_row(6.0).w_full().child(retry).child(gh)),
                )
            }
            _ => return view(),
        };

        let dismiss_btn = ui_pressable("sidebar-update-dismiss-btn", move || {
            store.desktop_update_sidebar_dismissed.set(true);
        })
        .flex_shrink_0()
        .w(px(20.0))
        .h(px(20.0))
        .rounded(px(5.0))
        .items_center()
        .justify_center()
        .hover(|s| s.bg(P::subtle()))
        .tooltip(oarchat_tooltip(move || {
            SharedString::from(store.tr("updaterCardDismissTooltip"))
        }))
        .child(tide_icon(I::Close, 11.5, P::ink3()));

        let header = ui_row(6.0)
            .w_full()
            .items_start()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_row(6.0)
                            .items_center()
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .rounded(px(R::FULL))
                                    .bg(dot_color),
                            )
                            .child(tsb(title_txt, 12.5, P::ink()).truncate().tabular_nums()),
                    )
                    .child(
                        tc(sub_txt, 11.0, P::ink3())
                            .line_height(px(15.0))
                            .tabular_nums(),
                    ),
            )
            .child(dismiss_btn);

        let mut card = ui_col(8.0)
            .test_id("sidebar-update-card")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .shadow_2xs()
            .child(header);
        if let Some(pct) = prog_pct {
            card = card.child(progress_bar_track(pct));
        }
        if let Some(acts) = actions_row {
            card = card.child(acts);
        }

        view()
            .w_full()
            .pl(px(lpad))
            .pr(px(rpad))
            .pb(px(8.0))
            .child(card)
    }))
}

/// Status dot shown next to `Settings → Advanced / About` in the desktop settings sidebar.
pub fn desktop_updater_nav_dot(store: ClientStore) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().child(dynamic(move || {
        let st = store.desktop_update_state.get();
        if !st.shows_settings_dot() {
            return view();
        }
        let color = if matches!(st, DesktopUpdateState::ReadyToRestart(_)) {
            P::green_dot()
        } else {
            P::accent()
        };
        view()
            .test_id("settings-about-update-dot")
            .flex_shrink_0()
            .w(px(7.0))
            .h(px(7.0))
            .rounded(px(R::FULL))
            .bg(color)
    }))
}

fn render_inline_text(inlines: &[InlineNode], sz: f32, color: AdaptiveColor) -> Text {
    let mut root = text("")
        .text_size(px(sz))
        .text_color(color)
        .line_height(px(20.0));
    for node in inlines {
        match node {
            InlineNode::Text(s) => root = root.child(text(s.clone())),
            InlineNode::Code(code) => {
                root = root.child(
                    text(format!(" {code} "))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(P::ink()),
                );
            }
            InlineNode::Strong(inner) => {
                root = root.child(
                    text(inline_nodes_to_plain_text(inner))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::ink()),
                );
            }
            InlineNode::Emphasis(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)).italic());
            }
            InlineNode::Strikethrough(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)).line_through());
            }
            InlineNode::Link { label, url } => {
                let txt = inline_nodes_to_plain_text(label);
                let shown = if txt.is_empty() { url.clone() } else { txt };
                root = root.child(text(shown).text_color(P::accent()));
            }
            InlineNode::Math(m) => root = root.child(text(m.clone())),
            InlineNode::Spoiler(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)));
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => {
                root = root.child(text("\n"));
            }
        }
    }
    root
}

fn render_markdown_blocks(blocks: &[MarkdownBlock]) -> View {
    let mut col = ui_col(8.0).w_full();
    for block in blocks {
        match block {
            MarkdownBlock::Heading { level, inlines } => {
                let sz = if *level <= 2 { 13.5 } else { 12.5 };
                col = col.child(
                    tsb(inline_nodes_to_plain_text(inlines), sz, P::ink())
                        .line_height(px(19.0))
                        .pt(px(2.0)),
                );
            }
            MarkdownBlock::Paragraph(inlines) => {
                col = col.child(render_inline_text(inlines, 13.0, P::ink2()));
            }
            MarkdownBlock::List {
                ordered_start,
                items,
            } => {
                let mut list_col = ui_col(4.0).w_full();
                for (idx, item) in items.iter().enumerate() {
                    let bullet = match ordered_start {
                        Some(start) => format!("{}.", start + idx as u64),
                        None => "•".to_string(),
                    };
                    let mut item_body = ui_col(4.0).flex_1().min_w(px(0.0));
                    for sub in &item.blocks {
                        match sub {
                            MarkdownBlock::Paragraph(inlines) => {
                                item_body =
                                    item_body.child(render_inline_text(inlines, 12.5, P::ink2()));
                            }
                            other => {
                                item_body = item_body
                                    .child(render_markdown_blocks(std::slice::from_ref(other)));
                            }
                        }
                    }
                    list_col = list_col.child(
                        ui_row(7.0)
                            .w_full()
                            .items_start()
                            .child(tm(bullet, 12.5, P::ink3()).line_height(px(20.0)))
                            .child(item_body),
                    );
                }
                col = col.child(list_col);
            }
            MarkdownBlock::CodeCard { code, .. } => {
                col = col.child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .bg(P::code_surface())
                        .border_1()
                        .border_color(P::line())
                        .child(tc(code.clone(), 12.0, P::ink()).line_height(px(17.0))),
                );
            }
            MarkdownBlock::BlockQuote(inner) => {
                col = col.child(
                    view()
                        .w_full()
                        .pl(px(10.0))
                        .border_l_1()
                        .border_color(P::quote_accent_bar())
                        .child(render_markdown_blocks(inner)),
                );
            }
            MarkdownBlock::ThematicBreak => {
                col = col.child(view().w_full().py(px(2.0)).child(ui_divider()));
            }
            MarkdownBlock::Callout { blocks: inner, .. }
            | MarkdownBlock::Details { blocks: inner, .. } => {
                col = col.child(render_markdown_blocks(inner));
            }
            MarkdownBlock::MathBlock(m) => {
                col = col.child(tc(m.clone(), 12.5, P::ink2()));
            }
            MarkdownBlock::Table(_) => {}
        }
    }
    col
}

fn render_release_notes_box(store: ClientStore, info: Option<&DesktopUpdateInfo>) -> View {
    let inner = match info {
        Some(i) if i.parsed_notes.is_some() => {
            let parsed = i.parsed_notes.as_ref().unwrap();
            render_markdown_blocks(&parsed.blocks)
        }
        Some(i) if i.notes.as_deref().is_some_and(|n| !n.trim().is_empty()) => {
            // Plain line fallback before async background parse lands (never runs pulldown-cmark on UI thread).
            let raw = i.notes.as_deref().unwrap_or_default();
            let mut col = ui_col(4.0).w_full();
            for line in raw.lines() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                if let Some(h) = t
                    .strip_prefix("### ")
                    .or_else(|| t.strip_prefix("## "))
                    .or_else(|| t.strip_prefix("# "))
                {
                    col = col.child(tsb(h.to_string(), 13.0, P::ink()).line_height(px(19.0)));
                } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    col = col.child(
                        ui_row(7.0)
                            .w_full()
                            .items_start()
                            .child(tm("•", 12.5, P::ink3()).line_height(px(19.0)))
                            .child(
                                tc(b.to_string(), 12.5, P::ink2())
                                    .line_height(px(19.0))
                                    .flex_1(),
                            ),
                    );
                } else {
                    col = col.child(tc(t.to_string(), 12.5, P::ink2()).line_height(px(19.0)));
                }
            }
            col
        }
        _ => view()
            .w_full()
            .child(tc(store.tr("updaterDialogNotesEmpty"), 12.5, P::ink3()).line_height(px(19.0))),
    };

    view().w_full().child(
        scroll()
            .test_id("desktop-update-notes-scroll")
            .w_full()
            .max_h(px(210.0))
            .bounces(false)
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(view().w_full().p(px(12.0)).child(inner)),
    )
}

/// Centered `OarChatDialog` showing release notes, Ed25519/GitHub trust badges,
/// live progress / error box, auto-update toggle, and single primary CTA.
pub fn desktop_updater_dialog_view(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let initial_icon = match store.desktop_update_state.get_untracked() {
        DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
            (I::ArrowUp, OarChatDialogIconTone::Accent)
        }
        DesktopUpdateState::Downloading { .. } => (I::Download, OarChatDialogIconTone::Accent),
        DesktopUpdateState::Failed { .. } => (I::AlertCircle, OarChatDialogIconTone::Destructive),
        _ => (I::ArrowUp, OarChatDialogIconTone::Neutral),
    };

    let title_txt = move || {
        let st = store.desktop_update_state.get();
        let next_ver = st
            .info()
            .map(|i| i.version.clone())
            .unwrap_or_else(|| store.desktop_app_version.get());
        SharedString::from(match &st {
            DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
                store.tr_args("updaterDialogReadyTitle", &[("version", &next_ver)])
            }
            DesktopUpdateState::Downloading { .. } => {
                store.tr_args("updaterDialogDownloadingTitle", &[("version", &next_ver)])
            }
            DesktopUpdateState::Failed { .. } => store.tr("updaterDialogErrorTitle"),
            _ => store.tr_args("updaterDialogAvailableTitle", &[("version", &next_ver)]),
        })
    };

    let sub_el = tc(
        move || {
            let st = store.desktop_update_state.get();
            let info = st.info();
            let cur_ver = info
                .map(|i| i.current_version.clone())
                .unwrap_or_else(|| store.desktop_app_version.get());
            let next_ver = info
                .map(|i| i.version.clone())
                .unwrap_or_else(|| cur_ver.clone());
            store.tr_args(
                "updaterDialogVersionDiff",
                &[("current", &cur_ver), ("next", &next_ver)],
            )
        },
        12.5,
        P::ink3(),
    )
    .tabular_nums()
    .into_element();

    let info_memo = computed(move || store.desktop_update_state.with(|st| st.info().cloned()));

    // Trust & package metadata strip (only updates when release metadata changes, not on download ticks)
    let badges = dynamic(move || {
        let info = info_memo.get();
        let mut row = ui_row(6.0).w_full().flex_wrap().child(status_pill(
            "updater-badge-source",
            store.tr("updaterDialogSourceGithub"),
            StatusPillTone::Neutral,
        ));
        if info.as_ref().is_some_and(|i| i.is_signed) {
            row = row.child(status_pill(
                "updater-badge-signed",
                store.tr("updaterDialogSignedBadge"),
                StatusPillTone::Green,
            ));
        }
        if let Some(ref i) = info {
            if let Some(sz) = i.download_size {
                let sz_s = format_update_bytes(sz);
                let lbl = if i.is_delta {
                    store.tr_args("updaterDialogDeltaBadge", &[("size", &sz_s)])
                } else {
                    store.tr_args("updaterDialogArchiveSizeBadge", &[("size", &sz_s)])
                };
                row = row.child(status_pill(
                    "updater-badge-size",
                    lbl,
                    if i.is_delta {
                        StatusPillTone::Accent
                    } else {
                        StatusPillTone::Neutral
                    },
                ));
            }
            if !i.platform_label.is_empty() {
                row = row.child(status_pill(
                    "updater-badge-platform",
                    i.platform_label.clone(),
                    StatusPillTone::Neutral,
                ));
            }
        }
        row
    });

    // Inline download progress or error box
    let status_slot = dynamic(move || {
        let st = store.desktop_update_state.get();
        match st {
            DesktopUpdateState::Downloading {
                received, total, ..
            } => {
                let pct = download_percent(received, total);
                let pct_lbl = pct
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| format_update_bytes(received));
                view().w_full().pt(px(12.0)).child(
                    ui_col(8.0)
                        .test_id("desktop-update-dialog-progress")
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .justify_between()
                                .child(tm(
                                    store.tr("updaterDialogDownloadingStatus"),
                                    12.5,
                                    P::ink(),
                                ))
                                .child(tm(pct_lbl, 12.0, P::ink2()).tabular_nums()),
                        )
                        .child(progress_bar_track(pct.unwrap_or(20))),
                )
            }
            DesktopUpdateState::Failed { message, .. } => view().w_full().pt(px(12.0)).child(
                ui_row(8.0)
                    .test_id("desktop-update-dialog-error")
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::red_soft())
                    .border_1()
                    .border_color(P::danger_border())
                    .items_start()
                    .child(tide_icon(I::AlertCircle, 15.0, P::red()))
                    .child(tc(message, 12.5, P::red()).line_height(px(18.0)).flex_1()),
            ),
            _ => view(),
        }
    });

    let notes_slot = dynamic(move || {
        let info = info_memo.get();
        render_release_notes_box(store, info.as_ref())
    });

    // Auto-download checkbox row (fine-grained reactive, never remounts dialog!)
    let check_box = view()
        .flex_shrink_0()
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(4.0))
        .border_1()
        .bg(move || {
            if store.desktop_update_auto_download.get() {
                P::brand_surface()
            } else {
                P::surface()
            }
        })
        .border_color(move || {
            if store.desktop_update_auto_download.get() {
                P::brand_surface()
            } else {
                P::line_strong()
            }
        })
        .items_center()
        .justify_center()
        .child(when(
            move || store.desktop_update_auto_download.get(),
            move || tide_icon(I::Check, 11.0, P::on_brand()),
        ));
    let auto_row = ui_pressable("desktop-update-auto-checkbox", move || {
        set_auto_download_pref(store, !store.desktop_update_auto_download.get_untracked());
    })
    .w_full()
    .py(px(4.0))
    .flex_row()
    .items_center()
    .gap(px(8.0))
    .child(check_box)
    .child(tc(store.tr("updaterDialogAutoCheck"), 12.5, P::ink2()).flex_1());

    let body = ui_col(0.0)
        .w_full()
        .child(badges)
        .child(status_slot)
        .child(view().w_full().pt(px(12.0)).child(notes_slot))
        .child(view().w_full().pt(px(12.0)).child(auto_row));

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum UpdaterFooterKind {
        Available(bool),
        Downloading,
        ReadyToRestart,
        Installing,
        Failed,
    }
    let footer_kind = computed(move || {
        store.desktop_update_state.with(|st| match st {
            DesktopUpdateState::ReadyToRestart(_) => UpdaterFooterKind::ReadyToRestart,
            DesktopUpdateState::Installing(_) => UpdaterFooterKind::Installing,
            DesktopUpdateState::Downloading { .. } => UpdaterFooterKind::Downloading,
            DesktopUpdateState::Failed { .. } => UpdaterFooterKind::Failed,
            DesktopUpdateState::Available(info) => UpdaterFooterKind::Available(info.can_install),
            other => UpdaterFooterKind::Available(other.info().is_some_and(|i| i.can_install)),
        })
    });
    let show_skip = computed(move || {
        store
            .desktop_update_state
            .with(|st| matches!(st, DesktopUpdateState::Available(_)))
    });

    // Footer leading (Skip This Version only when Available)
    let compact = vp.is_compact_overlay();
    let footer_leading = (!compact).then(|| {
        dynamic(move || {
            if !show_skip.get() {
                return view();
            }
            oarchat_button(
                "desktop-update-skip-btn",
                store.t("updaterDialogSkipVersion"),
                BVar::Ghost,
                vp,
                move || skip_current_update(store),
            )
        })
        .into_element()
    });

    // Footer actions (strictly at most ONE Primary CTA!)
    let footer_actions = dynamic(move || {
        let kind = footer_kind.get();
        let acts = match kind {
            UpdaterFooterKind::ReadyToRestart => {
                let later = oarchat_button(
                    "desktop-update-secondary-btn",
                    store.t("updaterDialogInstallOnQuit"),
                    BVar::Secondary,
                    vp,
                    move || defer_install_on_quit(store),
                );
                let pri = oarchat_button(
                    "desktop-update-primary-btn",
                    store.t("updaterActionRestart"),
                    BVar::Primary,
                    vp,
                    move || install_and_restart_update(store),
                );
                ui_row(8.0).child(later).child(pri)
            }
            UpdaterFooterKind::Installing => {
                let busy = oarchat_action_button(
                    "desktop-update-primary-btn",
                    None,
                    store.t("updaterActionInstalling"),
                    BVar::Primary,
                    vp,
                    false,
                    false,
                    false,
                    || {},
                );
                ui_row(8.0).child(busy)
            }
            UpdaterFooterKind::Downloading => {
                let hide = oarchat_button(
                    "desktop-update-secondary-btn",
                    store.t("updaterDialogContinueBackground"),
                    BVar::Secondary,
                    vp,
                    move || store.close_overlay(),
                );
                ui_row(8.0).child(hide)
            }
            UpdaterFooterKind::Failed => {
                let gh = oarchat_button(
                    "desktop-update-secondary-btn",
                    store.t("updaterActionOpenGithub"),
                    BVar::Secondary,
                    vp,
                    move || open_github_releases_fallback(store),
                );
                let retry = oarchat_button(
                    "desktop-update-primary-btn",
                    store.t("updaterActionRetry"),
                    BVar::Primary,
                    vp,
                    move || check_for_updates(store, true),
                );
                ui_row(8.0).child(gh).child(retry)
            }
            UpdaterFooterKind::Available(can_install) => {
                let later = oarchat_button(
                    "desktop-update-secondary-btn",
                    store.t("updaterDialogRemindLater"),
                    BVar::Secondary,
                    vp,
                    move || store.close_overlay(),
                );
                let pri_key = if can_install {
                    "updaterActionDownloadInstall"
                } else {
                    "updaterActionOpenGithub"
                };
                let pri = oarchat_button(
                    "desktop-update-primary-btn",
                    store.t(pri_key),
                    BVar::Primary,
                    vp,
                    move || start_update_download(store),
                );
                ui_row(8.0).child(later).child(pri)
            }
        };
        if compact && show_skip.get() {
            let skip = oarchat_button(
                "desktop-update-skip-btn",
                store.t("updaterDialogSkipVersion"),
                BVar::Ghost,
                vp,
                move || skip_current_update(store),
            );
            ui_col(10.0).w_full().child(skip).child(acts)
        } else {
            acts
        }
    });

    let can_close = move || {
        !matches!(
            store.desktop_update_state.get(),
            DesktopUpdateState::Installing(_)
        )
    };
    oarchat_rich_dialog_reactive(
        "dialog-desktop-update",
        Some(initial_icon),
        title_txt,
        Some(sub_el),
        488.0,
        vp,
        can_close,
        move || store.close_overlay(),
        body,
        footer_leading,
        footer_actions,
    )
}

/// Settings → Advanced / About "Software Updates" card (desktop targets only).
pub fn desktop_updater_settings_card(store: ClientStore, narrow_row: bool, compact: bool) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().w_full().child(dynamic(move || {
        let vp = store.viewport.get_untracked();
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        let cur_ver = store.desktop_app_version.get();
        let beta_avail = store.desktop_update_beta_available.get();
        let channel = store.desktop_update_channel.get();

        let title_sz = if narrow_row { 15.0 } else { 13.5 };
        let desc_sz = if narrow_row { 13.0 } else { 11.5 };
        let desc_lh = if narrow_row { 19.0 } else { 18.0 };

        let (pill_label, pill_tone, desc_text, show_notes_btn, pri_spec, progress_meta) = match &st
        {
            DesktopUpdateState::Idle => (
                None,
                StatusPillTone::Neutral,
                store.tr("updaterSettingsDescIdle"),
                false,
                Some((
                    store.tr("updaterSettingsCheckBtn"),
                    BVar::Secondary,
                    true,
                    0u8,
                )),
                None,
            ),
            DesktopUpdateState::Checking => (
                Some(store.tr("updaterSettingsStatusChecking")),
                StatusPillTone::Neutral,
                store.tr("updaterSettingsDescChecking"),
                false,
                Some((
                    store.tr("updaterSettingsCheckingBtn"),
                    BVar::Secondary,
                    false,
                    0u8,
                )),
                None,
            ),
            DesktopUpdateState::UpToDate { .. } => (
                Some(store.tr("updaterSettingsStatusUpToDate")),
                StatusPillTone::Green,
                store.tr("updaterSettingsDescUpToDate"),
                false,
                Some((
                    store.tr("updaterSettingsCheckBtn"),
                    BVar::Secondary,
                    true,
                    0u8,
                )),
                None,
            ),
            DesktopUpdateState::Available(info) => (
                Some(store.tr_args(
                    "updaterSettingsStatusAvailable",
                    &[("version", &info.version)],
                )),
                StatusPillTone::Accent,
                store.tr_args(
                    "updaterSettingsDescAvailable",
                    &[("version", &info.version)],
                ),
                true,
                Some((
                    store.tr(if info.can_install {
                        "updaterActionDownloadInstall"
                    } else {
                        "updaterActionOpenGithub"
                    }),
                    BVar::Primary,
                    true,
                    1u8,
                )),
                None,
            ),
            DesktopUpdateState::Downloading {
                info,
                received,
                total,
            } => {
                let pct = download_percent(*received, *total);
                let pill = match pct {
                    Some(p) => store.tr_args(
                        "updaterSettingsStatusDownloading",
                        &[("pct", &p.to_string())],
                    ),
                    None => store.tr("updaterSettingsStatusDownloadingPlain"),
                };
                let bytes_lbl = match (total, pct) {
                    (Some(tot), Some(p)) => format!(
                        "{} / {} · {}%",
                        format_update_bytes(*received),
                        format_update_bytes(*tot),
                        p
                    ),
                    _ => format_update_bytes(*received),
                };
                let prog_lbl = store.tr_args(
                    "updaterSettingsProgressLabel",
                    &[("current", &info.current_version), ("next", &info.version)],
                );
                (
                    Some(pill),
                    StatusPillTone::Accent,
                    store.tr("updaterSettingsDescDownloading"),
                    false,
                    None,
                    Some((prog_lbl, bytes_lbl, pct.unwrap_or(20))),
                )
            }
            DesktopUpdateState::ReadyToRestart(info) => (
                Some(store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)])),
                StatusPillTone::Green,
                store.tr_args("updaterSettingsDescReady", &[("version", &info.version)]),
                true,
                Some((store.tr("updaterActionRestart"), BVar::Primary, true, 2u8)),
                None,
            ),
            DesktopUpdateState::Installing(info) => (
                Some(store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)])),
                StatusPillTone::Green,
                store.tr("updaterActionInstalling"),
                false,
                Some((
                    store.tr("updaterActionInstalling"),
                    BVar::Primary,
                    false,
                    2u8,
                )),
                None,
            ),
            DesktopUpdateState::Skipped(info) => (
                Some(store.tr_args(
                    "updaterSettingsStatusSkipped",
                    &[("version", &info.version)],
                )),
                StatusPillTone::Neutral,
                store.tr_args("updaterSettingsDescSkipped", &[("version", &info.version)]),
                true,
                Some((
                    if info.can_install {
                        store.tr_args(
                            "updaterSettingsInstallSkippedBtn",
                            &[("version", &info.version)],
                        )
                    } else {
                        store.tr("updaterActionOpenGithub")
                    },
                    BVar::Secondary,
                    true,
                    1u8,
                )),
                None,
            ),
            DesktopUpdateState::Failed { message, .. } => (
                Some(store.tr("updaterSettingsStatusError")),
                StatusPillTone::Error,
                store.tr_args("updaterSettingsDescError", &[("error", message)]),
                false,
                Some((store.tr("updaterActionRetry"), BVar::Secondary, true, 0u8)),
                None,
            ),
        };

        let mut title_row = ui_row(8.0)
            .items_center()
            .flex_wrap()
            .child(tm(store.tr("updaterSettingsAppName"), title_sz, P::ink()).line_height(px(22.0)))
            .child(status_pill(
                "about-update-current-version-pill",
                format!("v{cur_ver}"),
                StatusPillTone::Neutral,
            ));
        if let Some(pl) = pill_label {
            title_row = title_row.child(status_pill("about-update-status-pill", pl, pill_tone));
        }

        let info_col = ui_col(3.0)
            .flex_1()
            .min_w(px(0.0))
            .child(title_row)
            .child(tc(desc_text, desc_sz, P::ink3()).line_height(px(desc_lh)));

        let mut actions = ui_row(8.0).flex_shrink_0().items_center();
        if matches!(st, DesktopUpdateState::Failed { .. }) {
            actions = actions.child(oarchat_action_button(
                "about-update-github-btn",
                None,
                store.t("updaterActionOpenGithub"),
                BVar::Secondary,
                vp,
                true,
                false,
                false,
                move || open_github_releases_fallback(store),
            ));
        } else if show_notes_btn {
            actions = actions.child(oarchat_action_button(
                "about-update-notes-btn",
                None,
                store.t("updaterSettingsViewNotesBtn"),
                BVar::Secondary,
                vp,
                true,
                false,
                false,
                move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
            ));
        }
        if let Some((lbl, var, enabled, action_kind)) = pri_spec {
            actions = actions.child(dynamic(move || {
                let eff_var = if var == BVar::Primary && store.overlay.get().is_some() {
                    BVar::Secondary
                } else {
                    var
                };
                oarchat_action_button(
                    "about-update-primary-btn",
                    None,
                    lbl.clone(),
                    eff_var,
                    vp,
                    enabled,
                    compact,
                    false,
                    move || match action_kind {
                        1 => start_update_download(store),
                        2 => install_and_restart_update(store),
                        _ => check_for_updates(store, true),
                    },
                )
            }));
        }

        let top_row = if compact {
            ui_col(12.0)
                .test_id("about-update-status-row")
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .child(info_col)
                .child(actions)
        } else {
            ui_row(12.0)
                .test_id("about-update-status-row")
                .w_full()
                .min_h(px(64.0))
                .px(px(16.0))
                .py(px(12.0))
                .items_center()
                .justify_between()
                .child(info_col)
                .child(actions)
        };

        // Row 2: Auto-download & install on quit switch
        let auto_row = ui_row(12.0)
            .test_id("about-update-auto-row")
            .w_full()
            .min_h(px(58.0))
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tm(store.tr("updaterSettingsAutoTitle"), title_sz, P::ink())
                            .line_height(px(22.0)),
                    )
                    .child(
                        tc(store.tr("updaterSettingsAutoDesc"), desc_sz, P::ink3())
                            .line_height(px(desc_lh)),
                    ),
            )
            .child(oarchat_switch(
                "about-update-auto-switch",
                store.desktop_update_auto_download,
                move |next| set_auto_download_pref(store, next),
            ));

        let mut card = view()
            .test_id("about-software-updates-card")
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_col()
            .child(top_row);

        if let Some((prog_lbl, bytes_lbl, pct)) = progress_meta {
            card = card.child(
                ui_col(6.0)
                    .test_id("about-update-progress-strip")
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .bg(P::subtle())
                    .border_t_1()
                    .border_color(P::line())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(tc(prog_lbl, 12.0, P::ink2()))
                            .child(tm(bytes_lbl, 11.5, P::ink3()).tabular_nums()),
                    )
                    .child(progress_bar_track(pct)),
            );
        }

        card = card
            .child(view().w_full().pl(px(16.0)).child(ui_divider()))
            .child(auto_row);

        // Optional Row 3: Stable / Beta channel segmented control (shown whenever beta channel is declared)
        if beta_avail {
            let seg_btn = |tid: &'static str, ch: DesktopUpdateChannel, lbl_key: &'static str| {
                let active = channel == ch;
                let b = ui_pressable(tid, move || set_update_channel_pref(store, ch))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(R::XS))
                    .bg(if active {
                        P::surface()
                    } else {
                        P::transparent()
                    })
                    .items_center()
                    .justify_center()
                    .child(tm(
                        store.tr(lbl_key),
                        12.0,
                        if active { P::ink() } else { P::ink3() },
                    ));
                if active {
                    b.border_1().border_color(P::line()).shadow_2xs()
                } else {
                    with_row_press_feedback_touch(b, vp.is_touch)
                }
            };
            let seg = ui_row(2.0)
                .p(px(2.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(seg_btn(
                    "about-update-channel-stable",
                    DesktopUpdateChannel::Stable,
                    "updaterSettingsChannelStable",
                ))
                .child(seg_btn(
                    "about-update-channel-beta",
                    DesktopUpdateChannel::Beta,
                    "updaterSettingsChannelBeta",
                ));
            let ch_row = ui_row(12.0)
                .test_id("about-update-channel-row")
                .w_full()
                .min_h(px(58.0))
                .px(px(16.0))
                .py(px(12.0))
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            tm(store.tr("updaterSettingsChannelTitle"), title_sz, P::ink())
                                .line_height(px(22.0)),
                        )
                        .child(
                            tc(store.tr("updaterSettingsChannelDesc"), desc_sz, P::ink3())
                                .line_height(px(desc_lh)),
                        ),
                )
                .child(seg);
            card = card
                .child(view().w_full().pl(px(16.0)).child(ui_divider()))
                .child(ch_row);
        }

        ui_col(8.0)
            .w_full()
            .child(tsb(
                store.tr("updaterSettingsSectionTitle"),
                T::CAPTION,
                P::ink3(),
            ))
            .child(card)
    }))
}

#[cfg(all(
    test,
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )
))]
mod tests {
    use super::*;

    #[test]
    fn formats_update_sizes_and_percentages_cleanly() {
        assert_eq!(format_update_bytes(512), "512 B");
        assert_eq!(format_update_bytes(850_000), "850 KB");
        assert_eq!(format_update_bytes(4_200_000), "4.2 MB");
        assert_eq!(format_update_bytes(1_250_000_000), "1.25 GB");
        assert_eq!(download_percent(2_100_000, Some(4_200_000)), Some(50));
        assert_eq!(download_percent(5_000_000, Some(4_200_000)), Some(100));
        assert_eq!(download_percent(100, Some(0)), None);
        assert_eq!(download_percent(100, None), None);
    }

    #[test]
    fn github_updater_config_resolves_oarchat_manifest() {
        let mut cfg = nsh_updater::Config::default();
        cfg.id = "com.omachat.omachatApp".to_string();
        cfg.version = "1.0.0".to_string();
        cfg.github = Some(GITHUB_REPO.to_string());
        cfg.validate().expect("valid GitHub updater config");
        assert_eq!(cfg.manifest_url(), GITHUB_LATEST_MANIFEST_URL);

        let platform = nsh_updater::platform();
        let manifest = serde_json::to_vec(&serde_json::json!({
            "id": "com.omachat.omachatApp",
            "version": "1.1.0",
            "notes": "### Highlights\n- Desktop self-updater",
            "platforms": {
                platform.clone(): {
                    "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v1.1.0/OarChat-1.1.0-{platform}.tar.gz"),
                    "sha256": "deadbeef",
                    "size": 12_345_678,
                    "deltas": [{
                        "from": "1.0.0",
                        "base": "aaaa",
                        "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v1.1.0/OarChat-1.1.0-{platform}.from-1.0.0.patch"),
                        "sha256": "bbbb",
                        "size": 4_200_000,
                        "result": "cccc"
                    }]
                }
            }
        }))
        .unwrap();

        let available = cfg
            .check(&manifest, None, &platform)
            .expect("manifest check succeeds")
            .expect("newer version offered");
        assert_eq!(available.version, "1.1.0");
        assert_eq!(available.size, Some(12_345_678));
        assert_eq!(available.delta.as_ref().map(|d| d.size), Some(4_200_000));

        // Same version returns None (up to date)
        cfg.version = "1.1.0".to_string();
        assert!(cfg.check(&manifest, None, &platform).unwrap().is_none());
    }

    #[test]
    fn updater_prefs_persist_and_reload_from_data_dir() {
        let dir = std::env::temp_dir().join(format!("oarchat-updater-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let reloaded = engine::test_prefs_roundtrip(&dir);
        assert!(!reloaded.auto_download);
        assert_eq!(reloaded.channel, "beta");
        assert_eq!(reloaded.skipped_version.as_deref(), Some("1.1.0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_install_fails_closed_without_trusted_public_key() {
        assert!(!engine::can_self_install_verified(true, false));
        assert!(!engine::can_self_install_verified(false, true));
        assert!(!engine::can_self_install_verified(false, false));
        assert!(engine::can_self_install_verified(true, true));

        // Unsigned builds always fall back to the official GitHub Releases page, never arbitrary URLs.
        assert_eq!(
            engine::safe_fallback_url(
                Some("https://github.com/OarChat/OarChat/releases/download/v1.1.0/app.dmg"),
                false
            ),
            GITHUB_RELEASES_URL
        );
        assert_eq!(
            engine::safe_fallback_url(Some("https://evil.example/payload.dmg"), true),
            GITHUB_RELEASES_URL
        );
        assert_eq!(
            engine::safe_fallback_url(
                Some("https://github.com/OarChat/OarChat/releases/tag/v1.1.0"),
                true
            ),
            "https://github.com/OarChat/OarChat/releases/tag/v1.1.0"
        );
    }

    #[test]
    fn check_coordinator_serializes_silent_manual_channel_switch_and_ready_to_restart() {
        let mut coord = engine::CheckCoordinator::default();
        let idle = DesktopUpdateState::Idle;

        // 1. Silent check starts and blocks a second overlapping silent check.
        let d1 = coord.request_check(&idle, false, DesktopUpdateChannel::Stable);
        let seq1 = match d1 {
            engine::CheckDecision::StartNew { seq, channel } => {
                assert_eq!(channel, DesktopUpdateChannel::Stable);
                seq
            }
            other => panic!("expected StartNew, got {other:?}"),
        };
        assert_eq!(
            coord.request_check(&idle, false, DesktopUpdateChannel::Stable),
            engine::CheckDecision::Ignore
        );

        // 2. Manual check on the SAME channel merges into the in-flight silent check.
        assert_eq!(
            coord.request_check(&idle, true, DesktopUpdateChannel::Stable),
            engine::CheckDecision::MergedIntoInFlight {
                set_checking_state: true,
            }
        );
        // If presenter does not fire, manual fallback now runs on Stable.
        assert_eq!(
            coord.should_run_manual_fallback(seq1, &idle),
            Some(DesktopUpdateChannel::Stable)
        );
        // If presenter DOES fire, it observes the merged manual intent.
        assert_eq!(
            coord.on_presenter_called(&idle),
            Some((seq1, true, DesktopUpdateChannel::Stable))
        );
        assert_eq!(coord.should_run_manual_fallback(seq1, &idle), None);
        assert_eq!(coord.finish_check(seq1), (false, None));

        // 3. Silent check on Stable followed by manual check on Beta supersedes Stable & queues Beta.
        let seq2 = match coord.request_check(&idle, false, DesktopUpdateChannel::Stable) {
            engine::CheckDecision::StartNew { seq, .. } => seq,
            other => panic!("expected StartNew, got {other:?}"),
        };
        assert_eq!(
            coord.request_check(&idle, true, DesktopUpdateChannel::Beta),
            engine::CheckDecision::QueuedBehindSuperseded {
                set_checking_state: true,
            }
        );
        // Late presenter callback from the superseded Stable check is ignored.
        assert_eq!(coord.on_presenter_called(&idle), None);
        assert_eq!(coord.can_commit_manifest_result(seq2, &idle), None);
        assert_eq!(coord.should_run_readonly_manifest_check(seq2, &idle), None);
        // Unsigned clients must NEVER enter NSH's built-in prompt/download path.
        assert!(!engine::should_invoke_nsh_prompt(false, true));
        assert!(!engine::should_invoke_nsh_prompt(true, false));
        assert!(engine::should_invoke_nsh_prompt(true, true));
        // Finishing seq2 drains the queued Beta manual check.
        assert_eq!(
            coord.finish_check(seq2),
            (
                true,
                Some(engine::PendingCheck {
                    manual: true,
                    channel: DesktopUpdateChannel::Beta,
                })
            )
        );

        // 4. ReadyToRestart blocks silent checks and only opens the dialog for manual checks.
        let ready = DesktopUpdateState::ReadyToRestart(DesktopUpdateInfo {
            version: "1.2.0".into(),
            current_version: "1.0.0".into(),
            notes: None,
            parsed_notes: None,
            url: GITHUB_RELEASES_URL.into(),
            can_install: true,
            is_signed: true,
            is_delta: false,
            download_size: None,
            platform_label: "macOS arm64".into(),
        });
        assert_eq!(
            coord.request_check(&ready, false, DesktopUpdateChannel::Stable),
            engine::CheckDecision::Ignore
        );
        assert_eq!(
            coord.request_check(&ready, true, DesktopUpdateChannel::Stable),
            engine::CheckDecision::OpenDialogOnly
        );
    }

    #[test]
    fn presenter_callback_returns_consumed_true_when_superseded_and_unsigned_never_self_installs() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn PresenterCallbackContractFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_update_auto_download.set(true);
            store.desktop_update_state.set(DesktopUpdateState::Idle);
            store.overlay.set(None);

            // 1. Start a Stable check, then switch channel to Beta (superseding Stable).
            //    When the stale Stable presenter callback fires, it MUST return `true`
            //    (consumed with no UI) so NSH's `prompt_for_update` does NOT open `ask_in_alert`,
            //    and MUST NOT mutate UI state or store a prompt handle.
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                rt.prompt = None;
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    false,
                    DesktopUpdateChannel::Stable,
                );
                rt.coordinator
                    .on_channel_changed(DesktopUpdateChannel::Beta);
            });

            let consumed_superseded = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.1.0-stale",
                    notes: Some("stale channel release"),
                    can_install: true,
                },
                None,
            );
            assert!(
                consumed_superseded,
                "superseded presenter MUST return true (consumed) so NSH never pops default alert"
            );
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                DesktopUpdateState::Idle,
                "superseded presenter must not mutate desktop_update_state"
            );
            assert_eq!(store.overlay.get_untracked(), None);

            // 2. Active unsigned manual check (missing publicKey):
            //    Presenter returns `true`, sets `can_install = false`, `is_signed = false`,
            //    `url = GITHUB_RELEASES_URL`, never auto-downloads even with auto_download = true.
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    true,
                    DesktopUpdateChannel::Stable,
                );
            });
            let consumed_unsigned = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.2.0",
                    notes: Some("unsigned release"),
                    can_install: true,
                },
                None,
            );
            assert!(consumed_unsigned);
            match store.desktop_update_state.get_untracked() {
                DesktopUpdateState::Available(info) => {
                    assert_eq!(info.version, "1.2.0");
                    assert!(
                        !info.can_install,
                        "unsigned build must disallow self-install"
                    );
                    assert!(!info.is_signed);
                    assert_eq!(info.url, GITHUB_RELEASES_URL);
                }
                other => panic!("expected Available (read-only), got {other:?}"),
            }
            assert_eq!(store.overlay.get_untracked(), Some(Ov::DesktopUpdateDialog));

            view().child(text("presenter-contract-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<PresenterCallbackContractFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start PresenterCallbackContractFixture");
        app.wait_for("text:presenter-contract-ok")
            .expect("presenter callback contract regression passed");
    }

    #[test]
    fn download_start_invalidates_concurrent_silent_check_and_blocks_late_presenter_or_manifest() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn DownloadInvalidatesSilentCheckFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_update_auto_download.set(true);
            let avail_info = DesktopUpdateInfo {
                version: "1.2.0".into(),
                current_version: "1.0.0".into(),
                notes: Some("Release 1.2.0".into()),
                parsed_notes: None,
                url: GITHUB_RELEASES_URL.into(),
                can_install: true,
                is_signed: true,
                is_delta: false,
                download_size: Some(4_096),
                platform_label: "macOS arm64".into(),
            };
            store
                .desktop_update_state
                .set(DesktopUpdateState::Available(avail_info.clone()));

            // 1. Background periodic silent check begins while `Available(1.2.0)` is displayed.
            let mut silent_seq = 0;
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                if let engine::CheckDecision::StartNew { seq, .. } = rt.coordinator.request_check(
                    &DesktopUpdateState::Available(avail_info.clone()),
                    false,
                    DesktopUpdateChannel::Stable,
                ) {
                    silent_seq = seq;
                }
            });
            assert!(silent_seq > 0);

            // 2. User starts downloading 1.2.0 -> coordinator invalidates concurrent silent check.
            let downloading_state = DesktopUpdateState::Downloading {
                info: avail_info.clone(),
                received: 1_024,
                total: Some(4_096),
            };
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator.on_download_started();
            });
            store.desktop_update_state.set(downloading_state.clone());

            // 3. Late presenter callback AND late manifest result from silent check MUST NOT
            //    overwrite `Downloading` (nor kick off a second download) and presenter MUST
            //    return `true` (consumed) so NSH never pops a fallback OS dialog.
            let consumed = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.3.0-late",
                    notes: Some("late silent check"),
                    can_install: true,
                },
                None,
            );
            assert!(consumed);
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                downloading_state,
                "late presenter must not overwrite active Downloading state"
            );
            global::<engine::UpdaterRuntime>().with_untracked(|rt| {
                assert_eq!(
                    rt.coordinator
                        .can_commit_manifest_result(silent_seq, &downloading_state),
                    None
                );
                assert_eq!(
                    rt.coordinator
                        .should_run_readonly_manifest_check(silent_seq, &downloading_state),
                    None
                );
            });

            // 4. Even if a silent check were somehow still marked non-superseded when state
            //    is ReadyToRestart, late presenter MUST reject and leave ReadyToRestart intact.
            let ready_state = DesktopUpdateState::ReadyToRestart(avail_info);
            store.desktop_update_state.set(ready_state.clone());
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    false,
                    DesktopUpdateChannel::Stable,
                );
            });
            assert!(engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.4.0-late",
                    notes: None,
                    can_install: true,
                },
                None,
            ));
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                ready_state,
                "late presenter must never overwrite ReadyToRestart"
            );

            view().child(text("download-invalidates-silent-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DownloadInvalidatesSilentCheckFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start DownloadInvalidatesSilentCheckFixture");
        app.wait_for("text:download-invalidates-silent-ok")
            .expect("download-start silent-check invalidation regression passed");
    }

    #[test]
    fn concurrent_prefs_writes_are_serialized_atomic_and_preserve_latest_value() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let dir = std::env::temp_dir().join(format!(
            "oarchat-updater-prefs-concurrent-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let queue = Arc::new(engine::PrefsWriteQueue::new());
        let done = Arc::new(AtomicBool::new(false));
        let reader_dir = dir.clone();
        let reader_done = done.clone();
        let reader_handle = std::thread::spawn(move || {
            let path = reader_dir.join("updater_prefs.json");
            while !reader_done.load(Ordering::Acquire) {
                if let Ok(bytes) = std::fs::read(&path) {
                    assert!(
                        serde_json::from_slice::<engine::UpdaterPrefs>(&bytes).is_ok(),
                        "atomic prefs write must never expose truncated or corrupted JSON: {:?}",
                        String::from_utf8_lossy(&bytes)
                    );
                }
            }
        });

        let mut handles = Vec::new();
        for i in 0..40u32 {
            let q = queue.clone();
            let d = dir.clone();
            let prefs = engine::UpdaterPrefs {
                auto_download: i % 2 == 0,
                channel: if i % 3 == 0 {
                    "beta".to_string()
                } else {
                    "stable".to_string()
                },
                skipped_version: Some(format!("1.0.{i}")),
            };
            if q.enqueue(d, prefs) {
                handles.push(std::thread::spawn(move || q.drain_blocking()));
            }
        }
        // Final deterministic write representing the latest user preference toggle.
        let latest = engine::UpdaterPrefs {
            auto_download: false,
            channel: "beta".to_string(),
            skipped_version: Some("9.9.9-final".to_string()),
        };
        if queue.enqueue(dir.clone(), latest.clone()) {
            handles.push(std::thread::spawn({
                let q = queue.clone();
                move || q.drain_blocking()
            }));
        }
        for h in handles {
            h.join().expect("prefs writer thread");
        }
        done.store(true, Ordering::Release);
        reader_handle.join().expect("prefs reader thread");

        let on_disk = engine::UpdaterPrefs::load_from(Some(&dir));
        assert_eq!(
            on_disk.auto_download, latest.auto_download,
            "latest auto_download preference must win"
        );
        assert_eq!(
            on_disk.channel, latest.channel,
            "latest channel preference must win"
        );
        assert_eq!(
            on_disk.skipped_version, latest.skipped_version,
            "latest skipped_version preference must win"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_card_manual_check_survives_owner_disposal_and_never_sticks_in_checking() {
        use nsh_engine::{EngineConfig, FetchEvent, FetchEvents, FetchTask, HttpHead, Network};
        use nsh_testing::{Headless, windowed_root};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        struct NoopFetchTask;
        impl FetchTask for NoopFetchTask {
            fn send(&mut self, _: Vec<u8>) {}
            fn finish(&mut self) {}
            fn pause(&mut self, _: bool) {}
            fn cancel(self: Box<Self>) {}
        }

        enum MockResponse {
            OkJson(Vec<u8>),
            Fail(&'static str),
        }

        struct MockUpdaterNetwork {
            response: Arc<Mutex<MockResponse>>,
            hits: Arc<AtomicUsize>,
        }

        impl Network for MockUpdaterNetwork {
            fn fetch(
                &self,
                request: nsh_core::platform::HttpRequest,
                mut events: FetchEvents,
            ) -> Box<dyn FetchTask> {
                self.hits.fetch_add(1, Ordering::SeqCst);
                let reply = match &*self.response.lock().unwrap() {
                    MockResponse::OkJson(bytes) => Ok(bytes.clone()),
                    MockResponse::Fail(msg) => Err((*msg).to_string()),
                };
                let url = request.url;
                // Deliver asynchronously after the reactive flush so the settings card's
                // `dynamic` re-render disposes the clicked button's `Owner` while the
                // HTTP request is in flight (the exact trigger that previously cancelled
                // the updater task and permanently stranded the UI in `Checking`).
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(20));
                    match reply {
                        Ok(body) => {
                            events(FetchEvent::Head(HttpHead {
                                status: 200,
                                status_text: "OK".into(),
                                redirected: false,
                                url,
                                headers: vec![("content-type".into(), "application/json".into())],
                            }));
                            events(FetchEvent::Data(body));
                            events(FetchEvent::End);
                        }
                        Err(err) => {
                            events(FetchEvent::Failed(err));
                        }
                    }
                });
                Box::new(NoopFetchTask)
            }
        }

        let platform = nsh_updater::platform();
        let make_manifest = |ver: &str| {
            serde_json::to_vec(&serde_json::json!({
                "id": "com.omachat.omachatApp",
                "version": ver,
                "notes": format!("### Release {ver}\n- Fix stuck update check"),
                "platforms": {
                    platform.clone(): {
                        "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v{ver}/OarChat-{ver}-{platform}.tar.gz"),
                        "sha256": "deadbeef",
                        "size": 12_345_678
                    }
                }
            }))
            .unwrap()
        };

        let response = Arc::new(Mutex::new(MockResponse::OkJson(make_manifest("1.0.1"))));
        let hits = Arc::new(AtomicUsize::new(0));

        #[component]
        fn SettingsCardManualCheckFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_app_version.set("1.0.1".into());
            store.desktop_update_state.set(DesktopUpdateState::Idle);
            store.overlay.set(None);
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                rt.prompt = None;
            });

            // Mount inside a `dynamic` that reads `desktop_update_state` (mirroring
            // `settings_about`), so clicking `about-update-primary-btn` immediately
            // disposes the button's `Owner` on the transition `Idle -> Checking`.
            let card = dynamic(move || {
                let _ = store.desktop_update_state.get();
                desktop_updater_settings_card(store, false, false)
            });
            let state_probe = dynamic(move || {
                let tag = match store.desktop_update_state.get() {
                    DesktopUpdateState::Idle => "state:idle".to_string(),
                    DesktopUpdateState::Checking => "state:checking".to_string(),
                    DesktopUpdateState::UpToDate { current_version } => {
                        format!("state:up_to_date:{current_version}")
                    }
                    DesktopUpdateState::Available(info) => {
                        format!(
                            "state:available:{}:overlay={}",
                            info.version,
                            matches!(store.overlay.get(), Some(Ov::DesktopUpdateDialog))
                        )
                    }
                    DesktopUpdateState::Failed { message, .. } => {
                        format!("state:failed:{message}")
                    }
                    other => format!("state:other:{other:?}"),
                };
                text(tag)
            });

            view()
                .w(px(760.0))
                .flex_col()
                .gap(px(8.0))
                .child(card)
                .child(state_probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<SettingsCardManualCheckFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(800.0), Points(480.0));
        cfg.network = Some(Arc::new(MockUpdaterNetwork {
            response: response.clone(),
            hits: hits.clone(),
        }));
        let mut app = Headless::start(cfg).expect("start SettingsCardManualCheckFixture");
        app.wait_for("text:state:idle").expect("initial idle state");

        // 1. Click "Check for updates" when server returns v1.0.1 (already up to date).
        //    Must survive Owner disposal and resolve to UpToDate in a single HTTP request.
        app.press("id:about-update-primary-btn")
            .expect("click Check for updates");
        app.wait_for("text:state:up_to_date:1.0.1")
            .expect("manual check must complete as UpToDate instead of hanging in Checking");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "up-to-date check must complete in a single manifest fetch"
        );

        // 2. Simulate network failure on retry: must transition cleanly to Failed and
        //    keep Retry unlocked (not stuck in Checking).
        *response.lock().unwrap() = MockResponse::Fail("simulated offline");
        app.press("id:about-update-primary-btn")
            .expect("click Check for updates again");
        app.wait_for("text:state:failed:simulated offline")
            .expect("failed check must surface error and unlock retry");
        app.wait_for("id:about-update-github-btn")
            .expect("GitHub fallback button shown on error");

        // 3. Click Retry when server advertises v1.2.0: must resolve cleanly to Available
        //    and open the DesktopUpdateDialog.
        *response.lock().unwrap() = MockResponse::OkJson(make_manifest("1.2.0"));
        app.press("id:about-update-primary-btn")
            .expect("click Retry");
        app.wait_for("text:state:available:1.2.0:overlay=true")
            .expect("retry must complete as Available and open release dialog");
    }

    #[test]
    fn with_timeout_aborts_stalled_future_and_resolves_ready_future() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use std::time::Duration;

        #[component]
        fn TimeoutFixture() -> impl IntoElement {
            let status = signal("running".to_string());
            engine::spawn_updater_task(async move {
                let immediate = engine::with_timeout(Duration::from_secs(5), async { 42u32 }).await;
                assert_eq!(immediate, Ok(42));

                let stalled =
                    engine::with_timeout(Duration::from_millis(30), std::future::pending::<u32>())
                        .await;
                assert_eq!(stalled, Err(()));

                status.set("timeout-ok".to_string());
            });
            view().child(text(move || status.get()))
        }

        let mut cfg = EngineConfig::new(windowed_root::<TimeoutFixture>());
        cfg.viewport = Size::new(Points(320.0), Points(120.0));
        let mut app = Headless::start(cfg).expect("start TimeoutFixture");
        app.wait_for("text:timeout-ok")
            .expect("with_timeout must resolve ready futures and time out stalled ones");
    }
}
