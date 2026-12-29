//! Reactive client state for OarChat Beacon native server monitoring (100% Pure Rust NSH).

use chrono::{Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    MonitorAlertRuleDto, MonitorContainerDto, MonitorDiskPartitionDto,
    MonitorFleetOverviewResponse, MonitorIncidentDto, MonitorMetricPointDto,
    MonitorNodeDetailResponse, MonitorNodeSummaryDto, MonitorProbeDto, MonitorProcessDto,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorSection {
    Fleet,
    NodeDetail,
    Alerts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorFleetViewMode {
    Cards,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorGroupFilter {
    All,
    Abnormal,
    Prod,
    Db,
    Edge,
    General,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorSortOrder {
    Status,
    Cpu,
    Ram,
    Disk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorNodeSubTab {
    Metrics,
    Docker,
    Processes,
    Probes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MonitorInstallPlatform {
    Linux,
    Docker,
    Macos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorModal {
    None,
    AddNode,
    EditNode {
        node_id: String,
    },
    ShareChannel {
        node_id: Option<String>,
    },
    AddProbe {
        node_id: String,
    },
    ConfirmDeleteProbe {
        node_id: String,
        probe_id: String,
        probe_name: String,
    },
    EditRule {
        rule_id: Option<String>,
    },
    ConfirmDeleteRule {
        rule_id: String,
        rule_name: String,
    },
    ConfirmDeleteNode {
        node_id: String,
        node_name: String,
    },
    ConfirmRotateToken {
        node_id: String,
        node_name: String,
    },
    MobileNodeSheet {
        node_id: String,
    },
}

#[derive(Clone, Copy)]
pub struct MonitorClientState {
    pub overview: Signal<Option<MonitorFleetOverviewResponse>>,
    pub node_detail: Signal<Option<MonitorNodeDetailResponse>>,
    pub incidents: Signal<Vec<MonitorIncidentDto>>,
    pub rules: Signal<Vec<MonitorAlertRuleDto>>,
    pub active_node_id: Signal<Option<String>>,
    pub section: Signal<MonitorSection>,
    pub fleet_view_mode: Signal<MonitorFleetViewMode>,
    pub group_filter: Signal<MonitorGroupFilter>,
    pub alert_filter: Signal<String>,
    pub sort_order: Signal<MonitorSortOrder>,
    pub search_query: Signal<String>,
    pub period: Signal<String>,
    pub node_sub_tab: Signal<MonitorNodeSubTab>,
    pub chart_hover_idx: Signal<Option<usize>>,
    pub docker_abnormal_only: Signal<bool>,
    pub proc_sort_by_mem: Signal<bool>,
    pub alerts_sub_tab: Signal<String>,
    pub alert_node_filter: Signal<Option<(String, String)>>,
    pub mobile_specs_expanded: Signal<bool>,
    pub auto_period_hint: Signal<bool>,
    /// Drives native Level-4 `MobileRoute::BeaconNode` push screen on iOS/Android.
    pub mobile_node_open: Signal<bool>,
    pub loading: Signal<bool>,
    pub detail_loading: Signal<bool>,
    pub detail_error: Signal<Option<String>>,
    pub alerts_loading: Signal<bool>,
    pub alerts_error: Signal<Option<String>>,
    pub alerts_loaded: Signal<bool>,
    pub busy: Signal<bool>,
    pub error_msg: Signal<Option<String>>,
    pub more_menu_open: Signal<bool>,
    pub host_menu_open: Signal<bool>,
    pub modal: Signal<MonitorModal>,
    // Monotonic async generation guards & live sync state
    pub hydrated_workspace_id: Signal<Option<Uuid>>,
    pub last_synced_ms: Signal<i64>,
    pub poller_seq: Signal<u64>,
    pub poller_active_seq: Signal<Option<u64>>,
    pub hydrate_seq: Signal<u64>,
    pub detail_seq: Signal<u64>,
    pub alerts_seq: Signal<u64>,
    pub rotate_token_seq: Signal<u64>,
    pub create_node_seq: Signal<u64>,
    pub(crate) busy_seq: Signal<u64>,
    guest_scrubbed_seqs: Signal<[u64; 7]>,
    // Add-node modal form signals
    pub add_name: Signal<String>,
    pub add_region: Signal<String>,
    pub add_group_key: Signal<String>,
    pub add_alert_channel_id: Signal<Option<Uuid>>,
    pub add_platform: Signal<MonitorInstallPlatform>,
    pub token_modal_is_rotation: Signal<bool>,
    pub created_token_once: Signal<Option<(String, String, String)>>, // (node_name, token, base_url)
    // Edit-node modal form signals
    pub edit_name: Signal<String>,
    pub edit_region: Signal<String>,
    pub edit_group_key: Signal<String>,
    pub edit_alert_channel_id: Signal<Option<Uuid>>,
    pub edit_alert_channel_initial: Signal<Option<Uuid>>,
    pub edit_alert_channel_redacted: Signal<bool>,
    pub edit_alert_channel_touched: Signal<bool>,
    // Share-card modal signals
    pub share_channel_id: Signal<Option<Uuid>>,
    pub share_note: Signal<String>,
    // Add-probe modal signals
    pub probe_name: Signal<String>,
    pub probe_target: Signal<String>,
    pub probe_kind: Signal<String>,
    // Add/Edit alert rule modal signals
    pub rule_name: Signal<String>,
    pub rule_metric_kind: Signal<String>,
    pub rule_threshold: Signal<String>,
    pub rule_duration_secs: Signal<String>,
    pub rule_cooldown_secs: Signal<String>,
    pub rule_severity: Signal<String>,
    pub rule_channel_id: Signal<Option<Uuid>>,
    pub rule_channel_initial: Signal<Option<Uuid>>,
    pub rule_channel_redacted: Signal<bool>,
    pub rule_channel_touched: Signal<bool>,
}

impl Default for MonitorClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl MonitorClientState {
    pub fn new() -> Self {
        Self {
            overview: signal(None),
            node_detail: signal(None),
            incidents: signal(Vec::new()),
            rules: signal(Vec::new()),
            active_node_id: signal(None),
            section: signal(MonitorSection::Fleet),
            fleet_view_mode: signal(MonitorFleetViewMode::Cards),
            group_filter: signal(MonitorGroupFilter::All),
            alert_filter: signal("all".to_string()),
            sort_order: signal(MonitorSortOrder::Status),
            search_query: signal(String::new()),
            period: signal("1h".to_string()),
            node_sub_tab: signal(MonitorNodeSubTab::Metrics),
            chart_hover_idx: signal(None),
            docker_abnormal_only: signal(false),
            proc_sort_by_mem: signal(false),
            alerts_sub_tab: signal("all".to_string()),
            alert_node_filter: signal(None),
            mobile_specs_expanded: signal(false),
            auto_period_hint: signal(false),
            mobile_node_open: signal(false),
            loading: signal(false),
            detail_loading: signal(false),
            detail_error: signal(None),
            alerts_loading: signal(false),
            alerts_error: signal(None),
            alerts_loaded: signal(false),
            busy: signal(false),
            error_msg: signal(None),
            more_menu_open: signal(false),
            host_menu_open: signal(false),
            modal: signal(MonitorModal::None),
            hydrated_workspace_id: signal(None),
            last_synced_ms: signal(0),
            poller_seq: signal(0),
            poller_active_seq: signal(None),
            hydrate_seq: signal(0),
            detail_seq: signal(0),
            alerts_seq: signal(0),
            rotate_token_seq: signal(0),
            create_node_seq: signal(0),
            busy_seq: signal(0),
            guest_scrubbed_seqs: signal([0; 7]),
            add_name: signal(String::new()),
            add_region: signal(String::new()),
            add_group_key: signal("prod".to_string()),
            add_alert_channel_id: signal(None),
            add_platform: signal(MonitorInstallPlatform::Linux),
            token_modal_is_rotation: signal(false),
            created_token_once: signal(None),
            edit_name: signal(String::new()),
            edit_region: signal(String::new()),
            edit_group_key: signal("prod".to_string()),
            edit_alert_channel_id: signal(None),
            edit_alert_channel_initial: signal(None),
            edit_alert_channel_redacted: signal(false),
            edit_alert_channel_touched: signal(false),
            share_channel_id: signal(None),
            share_note: signal(String::new()),
            probe_name: signal(String::new()),
            probe_target: signal(String::new()),
            probe_kind: signal("https".to_string()),
            rule_name: signal(String::new()),
            rule_metric_kind: signal("cpu".to_string()),
            rule_threshold: signal("85".to_string()),
            rule_duration_secs: signal("300".to_string()),
            rule_cooldown_secs: signal("900".to_string()),
            rule_severity: signal("warn".to_string()),
            rule_channel_id: signal(None),
            rule_channel_initial: signal(None),
            rule_channel_redacted: signal(false),
            rule_channel_touched: signal(false),
        }
    }

    fn seq_snapshot_untracked(self) -> [u64; 7] {
        [
            self.hydrate_seq.get_untracked(),
            self.detail_seq.get_untracked(),
            self.alerts_seq.get_untracked(),
            self.rotate_token_seq.get_untracked(),
            self.create_node_seq.get_untracked(),
            self.busy_seq.get_untracked(),
            self.poller_seq.get_untracked(),
        ]
    }

    pub fn dismiss_popovers(self) {
        self.more_menu_open.set(false);
        self.host_menu_open.set(false);
    }

    pub fn close_modal(self) {
        batch(|| {
            self.modal.set(MonitorModal::None);
            self.created_token_once.set(None);
            self.token_modal_is_rotation.set(false);
            self.create_node_seq.update(|n| *n = n.wrapping_add(1));
        });
    }

    pub fn open_add_node_modal(self) {
        if self.modal.get_untracked() == MonitorModal::AddNode
            && self.created_token_once.with_untracked(Option::is_some)
        {
            return;
        }
        batch(|| {
            self.dismiss_popovers();
            self.created_token_once.set(None);
            self.token_modal_is_rotation.set(false);
            self.create_node_seq.update(|n| *n = n.wrapping_add(1));
            self.add_name.set(String::new());
            self.add_region.set(String::new());
            self.add_group_key.set("prod".to_string());
            self.add_alert_channel_id.set(None);
            self.add_platform.set(MonitorInstallPlatform::Linux);
            self.modal.set(MonitorModal::AddNode);
        });
    }

    pub fn open_edit_node_modal(self, node: &MonitorNodeSummaryDto) {
        let nid = node.id.clone();
        let name = node.name.clone();
        let region = node.region.clone();
        let group_key = if matches!(node.group_key.as_str(), "prod" | "db" | "edge" | "other") {
            node.group_key.clone()
        } else {
            "other".to_string()
        };
        let alert_ch = node.alert_channel_id;
        let alert_ch_redacted = node.alert_channel_redacted;
        batch(|| {
            self.dismiss_popovers();
            self.edit_name.set(name);
            self.edit_region.set(region);
            self.edit_group_key.set(group_key);
            self.edit_alert_channel_id.set(alert_ch);
            self.edit_alert_channel_initial.set(alert_ch);
            self.edit_alert_channel_redacted.set(alert_ch_redacted);
            self.edit_alert_channel_touched.set(false);
            self.modal.set(MonitorModal::EditNode { node_id: nid });
        });
    }

    pub fn open_add_rule_modal(self) {
        batch(|| {
            self.dismiss_popovers();
            self.rule_name.set(String::new());
            self.rule_metric_kind.set("cpu".to_string());
            self.rule_threshold.set("85".to_string());
            self.rule_duration_secs.set("300".to_string());
            self.rule_cooldown_secs.set("900".to_string());
            self.rule_severity.set("warn".to_string());
            self.rule_channel_id.set(None);
            self.rule_channel_initial.set(None);
            self.rule_channel_redacted.set(false);
            self.rule_channel_touched.set(false);
            self.modal.set(MonitorModal::EditRule { rule_id: None });
        });
    }

    pub fn open_edit_rule_modal(self, rule: &MonitorAlertRuleDto) {
        let rid = rule.id.clone();
        let name = rule.name.clone();
        let kind = rule.metric_kind.clone();
        let th = rule.threshold.to_string();
        let dur = rule.duration_secs.to_string();
        let cd = rule.cooldown_secs.to_string();
        let sev = rule.severity.clone();
        let ch = rule.channel_id;
        let ch_redacted = rule.channel_redacted;
        batch(|| {
            self.dismiss_popovers();
            self.rule_name.set(name);
            self.rule_metric_kind.set(kind);
            self.rule_threshold.set(th);
            self.rule_duration_secs.set(dur);
            self.rule_cooldown_secs.set(cd);
            self.rule_severity.set(sev);
            self.rule_channel_id.set(ch);
            self.rule_channel_initial.set(ch);
            self.rule_channel_redacted.set(ch_redacted);
            self.rule_channel_touched.set(false);
            self.modal
                .set(MonitorModal::EditRule { rule_id: Some(rid) });
        });
    }

    /// Closes open modals/popovers/mobile Level-4 screen, clears cached host/process/alert
    /// telemetry and hydration markers, clears loading/busy flags, invalidates in-flight requests
    /// via sequence bumps, and scrubs one-time agent tokens when the current user is downgraded
    /// to an external Guest (idempotent; converges without loops).
    pub fn clear_for_guest_downgrade(self) {
        let cur_seqs = self.seq_snapshot_untracked();
        let has_unscrubbed_seqs = cur_seqs != self.guest_scrubbed_seqs.get_untracked();
        let needs_clear = self.modal.get_untracked() != MonitorModal::None
            || self.created_token_once.get_untracked().is_some()
            || self.overview.with_untracked(Option::is_some)
            || self.node_detail.with_untracked(Option::is_some)
            || self.incidents.with_untracked(|v| !v.is_empty())
            || self.rules.with_untracked(|v| !v.is_empty())
            || self.active_node_id.get_untracked().is_some()
            || self.alert_node_filter.with_untracked(Option::is_some)
            || self.hydrated_workspace_id.get_untracked().is_some()
            || self.last_synced_ms.get_untracked() != 0
            || self.poller_active_seq.get_untracked().is_some()
            || self.alerts_loaded.get_untracked()
            || self.error_msg.get_untracked().is_some()
            || self.detail_error.get_untracked().is_some()
            || self.alerts_error.get_untracked().is_some()
            || self.mobile_node_open.get_untracked()
            || self.more_menu_open.get_untracked()
            || self.host_menu_open.get_untracked()
            || self.busy.get_untracked()
            || self.loading.get_untracked()
            || self.detail_loading.get_untracked()
            || self.alerts_loading.get_untracked()
            || !self.add_name.get_untracked().is_empty()
            || !self.edit_name.get_untracked().is_empty()
            || self.edit_alert_channel_id.get_untracked().is_some()
            || self.edit_alert_channel_initial.get_untracked().is_some()
            || self.edit_alert_channel_redacted.get_untracked()
            || self.edit_alert_channel_touched.get_untracked()
            || !self.probe_target.get_untracked().is_empty()
            || !self.rule_name.get_untracked().is_empty()
            || self.rule_channel_id.get_untracked().is_some()
            || self.rule_channel_initial.get_untracked().is_some()
            || self.rule_channel_redacted.get_untracked()
            || self.rule_channel_touched.get_untracked()
            || !self.share_note.get_untracked().is_empty()
            || has_unscrubbed_seqs;
        if !needs_clear {
            return;
        }
        batch(|| {
            if self.modal.get_untracked() != MonitorModal::None {
                self.modal.set(MonitorModal::None);
            }
            if self.created_token_once.get_untracked().is_some() {
                self.created_token_once.set(None);
            }
            if self.overview.with_untracked(Option::is_some) {
                self.overview.set(None);
            }
            if self.node_detail.with_untracked(Option::is_some) {
                self.node_detail.set(None);
            }
            if self.incidents.with_untracked(|v| !v.is_empty()) {
                self.incidents.set(Vec::new());
            }
            if self.rules.with_untracked(|v| !v.is_empty()) {
                self.rules.set(Vec::new());
            }
            if self.active_node_id.get_untracked().is_some() {
                self.active_node_id.set(None);
            }
            if self.alert_node_filter.with_untracked(Option::is_some) {
                self.alert_node_filter.set(None);
            }
            if self.auto_period_hint.get_untracked() {
                self.auto_period_hint.set(false);
            }
            if self.docker_abnormal_only.get_untracked() {
                self.docker_abnormal_only.set(false);
            }
            if self.proc_sort_by_mem.get_untracked() {
                self.proc_sort_by_mem.set(false);
            }
            if self.mobile_specs_expanded.get_untracked() {
                self.mobile_specs_expanded.set(false);
            }
            if self.alerts_sub_tab.with_untracked(|s| s != "all") {
                self.alerts_sub_tab.set("all".to_string());
            }
            if self.hydrated_workspace_id.get_untracked().is_some() {
                self.hydrated_workspace_id.set(None);
            }
            if self.last_synced_ms.get_untracked() != 0 {
                self.last_synced_ms.set(0);
            }
            if self.poller_active_seq.get_untracked().is_some() {
                self.poller_active_seq.set(None);
            }
            if self.alerts_loaded.get_untracked() {
                self.alerts_loaded.set(false);
            }
            if self.error_msg.get_untracked().is_some() {
                self.error_msg.set(None);
            }
            if self.detail_error.get_untracked().is_some() {
                self.detail_error.set(None);
            }
            if self.alerts_error.get_untracked().is_some() {
                self.alerts_error.set(None);
            }
            if self.mobile_node_open.get_untracked() {
                self.mobile_node_open.set(false);
            }
            if self.more_menu_open.get_untracked() {
                self.more_menu_open.set(false);
            }
            if self.host_menu_open.get_untracked() {
                self.host_menu_open.set(false);
            }
            if self.busy.get_untracked() {
                self.busy.set(false);
            }
            if self.loading.get_untracked() {
                self.loading.set(false);
            }
            if self.detail_loading.get_untracked() {
                self.detail_loading.set(false);
            }
            if self.alerts_loading.get_untracked() {
                self.alerts_loading.set(false);
            }
            if !self.add_name.get_untracked().is_empty() {
                self.add_name.set(String::new());
            }
            if !self.add_region.get_untracked().is_empty() {
                self.add_region.set(String::new());
            }
            if !self.edit_name.get_untracked().is_empty() {
                self.edit_name.set(String::new());
            }
            if !self.edit_region.get_untracked().is_empty() {
                self.edit_region.set(String::new());
            }
            if self.edit_alert_channel_id.get_untracked().is_some() {
                self.edit_alert_channel_id.set(None);
            }
            if self.edit_alert_channel_initial.get_untracked().is_some() {
                self.edit_alert_channel_initial.set(None);
            }
            if self.edit_alert_channel_redacted.get_untracked() {
                self.edit_alert_channel_redacted.set(false);
            }
            if self.edit_alert_channel_touched.get_untracked() {
                self.edit_alert_channel_touched.set(false);
            }
            if !self.probe_name.get_untracked().is_empty() {
                self.probe_name.set(String::new());
            }
            if !self.probe_target.get_untracked().is_empty() {
                self.probe_target.set(String::new());
            }
            if !self.rule_name.get_untracked().is_empty() {
                self.rule_name.set(String::new());
            }
            if self.rule_channel_id.get_untracked().is_some() {
                self.rule_channel_id.set(None);
            }
            if self.rule_channel_initial.get_untracked().is_some() {
                self.rule_channel_initial.set(None);
            }
            if self.rule_channel_redacted.get_untracked() {
                self.rule_channel_redacted.set(false);
            }
            if self.rule_channel_touched.get_untracked() {
                self.rule_channel_touched.set(false);
            }
            if !self.share_note.get_untracked().is_empty() {
                self.share_note.set(String::new());
            }
            self.hydrate_seq.update(|n| *n = n.wrapping_add(1));
            self.detail_seq.update(|n| *n = n.wrapping_add(1));
            self.alerts_seq.update(|n| *n = n.wrapping_add(1));
            self.rotate_token_seq.update(|n| *n = n.wrapping_add(1));
            self.create_node_seq.update(|n| *n = n.wrapping_add(1));
            self.busy_seq.update(|n| *n = n.wrapping_add(1));
            self.poller_seq.update(|n| *n = n.wrapping_add(1));
            self.guest_scrubbed_seqs.set(self.seq_snapshot_untracked());
        });
    }

    pub fn reset(self) {
        batch(|| {
            self.overview.set(None);
            self.node_detail.set(None);
            self.incidents.set(Vec::new());
            self.rules.set(Vec::new());
            self.active_node_id.set(None);
            self.section.set(MonitorSection::Fleet);
            self.group_filter.set(MonitorGroupFilter::All);
            self.alert_filter.set("all".to_string());
            self.sort_order.set(MonitorSortOrder::Status);
            self.search_query.set(String::new());
            self.period.set("1h".to_string());
            self.node_sub_tab.set(MonitorNodeSubTab::Metrics);
            self.chart_hover_idx.set(None);
            self.docker_abnormal_only.set(false);
            self.proc_sort_by_mem.set(false);
            self.alerts_sub_tab.set("all".to_string());
            self.alert_node_filter.set(None);
            self.mobile_specs_expanded.set(false);
            self.auto_period_hint.set(false);
            self.mobile_node_open.set(false);
            self.loading.set(false);
            self.detail_loading.set(false);
            self.detail_error.set(None);
            self.alerts_loading.set(false);
            self.alerts_error.set(None);
            self.alerts_loaded.set(false);
            self.busy.set(false);
            self.error_msg.set(None);
            self.more_menu_open.set(false);
            self.host_menu_open.set(false);
            self.modal.set(MonitorModal::None);
            self.hydrated_workspace_id.set(None);
            self.last_synced_ms.set(0);
            self.poller_active_seq.set(None);
            self.add_name.set(String::new());
            self.add_region.set(String::new());
            self.add_group_key.set("prod".to_string());
            self.add_alert_channel_id.set(None);
            self.add_platform.set(MonitorInstallPlatform::Linux);
            self.token_modal_is_rotation.set(false);
            self.created_token_once.set(None);
            self.edit_name.set(String::new());
            self.edit_region.set(String::new());
            self.edit_group_key.set("prod".to_string());
            self.edit_alert_channel_id.set(None);
            self.edit_alert_channel_initial.set(None);
            self.edit_alert_channel_redacted.set(false);
            self.edit_alert_channel_touched.set(false);
            self.share_channel_id.set(None);
            self.share_note.set(String::new());
            self.probe_name.set(String::new());
            self.probe_target.set(String::new());
            self.probe_kind.set("https".to_string());
            self.rule_name.set(String::new());
            self.rule_metric_kind.set("cpu".to_string());
            self.rule_threshold.set("85".to_string());
            self.rule_duration_secs.set("300".to_string());
            self.rule_cooldown_secs.set("900".to_string());
            self.rule_severity.set("warn".to_string());
            self.rule_channel_id.set(None);
            self.rule_channel_initial.set(None);
            self.rule_channel_redacted.set(false);
            self.rule_channel_touched.set(false);
            self.hydrate_seq.update(|n| *n = n.wrapping_add(1));
            self.detail_seq.update(|n| *n = n.wrapping_add(1));
            self.alerts_seq.update(|n| *n = n.wrapping_add(1));
            self.rotate_token_seq.update(|n| *n = n.wrapping_add(1));
            self.create_node_seq.update(|n| *n = n.wrapping_add(1));
            self.busy_seq.update(|n| *n = n.wrapping_add(1));
            self.poller_seq.update(|n| *n = n.wrapping_add(1));
            self.guest_scrubbed_seqs.set(self.seq_snapshot_untracked());
        });
    }

    pub fn active_incident_count(self) -> u32 {
        if self.alerts_loaded.get() {
            return self
                .incidents
                .with(|list| list.iter().filter(|i| i.status == "open").count() as u32);
        }
        let loaded_open = self
            .incidents
            .with(|list| list.iter().filter(|i| i.status == "open").count() as u32);
        if loaded_open > 0 {
            loaded_open
        } else {
            self.overview
                .with(|ov| ov.as_ref().map_or(0, |o| o.active_incident_count))
        }
    }

    pub fn active_node(self) -> Option<MonitorNodeSummaryDto> {
        let target = self.active_node_id.get();
        self.overview.with(|ov| {
            let ov = ov.as_ref()?;
            if let Some(ref id) = target {
                ov.nodes
                    .iter()
                    .find(|n| &n.id == id)
                    .cloned()
                    .or_else(|| ov.nodes.first().cloned())
            } else {
                ov.nodes.first().cloned()
            }
        })
    }

    /// Seeds deterministic, mathematically coherent fixture data for offline / sandbox preview
    /// (zero CJK literals so English and Chinese modes stay 100% pure).
    pub fn seed_demo_data(self, workspace_id: Uuid) {
        let now = Utc::now();
        let nodes = vec![
            MonitorNodeSummaryDto {
                id: "node-prod-edge-eu-02".to_string(),
                workspace_id,
                name: "prod-edge-eu-02".to_string(),
                region: "Frankfurt · EU".to_string(),
                group_key: "edge".to_string(),
                group_label: "Edge".to_string(),
                ip_addr: "185.214.68.42".to_string(),
                os_name: "Debian 12".to_string(),
                cpu_model: "AMD EPYC 7763".to_string(),
                vcpu_count: 4,
                ram_total_gb: 8.0,
                disk_total_gb: 80.0,
                status: "offline".to_string(),
                cpu_pct: 0.0,
                ram_pct: 0.0,
                ram_used_gb: 0.0,
                swap_pct: 0.0,
                disk_pct: 41.0,
                disk_used_gb: 33.0,
                net_in_mbps: 0.0,
                net_out_mbps: 0.0,
                disk_read_mbps: 0.0,
                disk_write_mbps: 0.0,
                load_1: 0.0,
                load_5: 0.0,
                load_15: 0.0,
                temp_c: None,
                uptime_secs: 0,
                latency_ms: None,
                container_count: 3,
                agent_version: "v0.1.0".to_string(),
                alert_channel_id: None,
                alert_channel_redacted: false,
                muted_until: None,
                last_seen_at: Some(now - Duration::minutes(4)),
                created_at: now - Duration::days(30),
                spark_cpu: vec![
                    24.0, 28.0, 26.0, 31.0, 29.0, 34.0, 27.0, 18.0, 0.0, 0.0, 0.0, 0.0,
                ],
            },
            MonitorNodeSummaryDto {
                id: "node-prod-db-tokyo-01".to_string(),
                workspace_id,
                name: "prod-db-tokyo-01".to_string(),
                region: "Tokyo · AP-NE1".to_string(),
                group_key: "db".to_string(),
                group_label: "Database".to_string(),
                ip_addr: "10.24.0.12".to_string(),
                os_name: "Ubuntu 24.04 LTS".to_string(),
                cpu_model: "AMD EPYC 9354P".to_string(),
                vcpu_count: 16,
                ram_total_gb: 64.0,
                disk_total_gb: 1000.0,
                status: "warn".to_string(),
                cpu_pct: 78.0,
                ram_pct: 76.0,
                ram_used_gb: 48.6,
                swap_pct: 7.4,
                disk_pct: 86.0,
                disk_used_gb: 860.0,
                net_in_mbps: 142.0,
                net_out_mbps: 98.0,
                disk_read_mbps: 196.4,
                disk_write_mbps: 152.4,
                load_1: 6.84,
                load_5: 5.92,
                load_15: 5.10,
                temp_c: Some(61.0),
                uptime_secs: 68 * 86400 + 14 * 3600,
                latency_ms: Some(9.4),
                container_count: 6,
                agent_version: "v0.1.0".to_string(),
                alert_channel_id: None,
                alert_channel_redacted: false,
                muted_until: None,
                last_seen_at: Some(now - Duration::seconds(4)),
                created_at: now - Duration::days(68),
                spark_cpu: vec![
                    52.0, 58.0, 61.0, 66.0, 72.0, 69.0, 75.0, 82.0, 79.0, 84.0, 81.0, 78.0,
                ],
            },
            MonitorNodeSummaryDto {
                id: "node-prod-api-sg-01".to_string(),
                workspace_id,
                name: "prod-api-sg-01".to_string(),
                region: "Singapore · AP-SE1".to_string(),
                group_key: "prod".to_string(),
                group_label: "Production".to_string(),
                ip_addr: "10.18.1.20".to_string(),
                os_name: "Ubuntu 24.04 LTS".to_string(),
                cpu_model: "AWS Graviton4".to_string(),
                vcpu_count: 8,
                ram_total_gb: 32.0,
                disk_total_gb: 200.0,
                status: "online".to_string(),
                cpu_pct: 36.0,
                ram_pct: 52.0,
                ram_used_gb: 16.6,
                swap_pct: 1.0,
                disk_pct: 44.0,
                disk_used_gb: 88.0,
                net_in_mbps: 92.0,
                net_out_mbps: 78.0,
                disk_read_mbps: 21.0,
                disk_write_mbps: 16.0,
                load_1: 1.82,
                load_5: 1.65,
                load_15: 1.54,
                temp_c: Some(48.0),
                uptime_secs: 42 * 86400 + 9 * 3600,
                latency_ms: Some(14.2),
                container_count: 9,
                agent_version: "v0.1.0".to_string(),
                alert_channel_id: None,
                alert_channel_redacted: false,
                muted_until: None,
                last_seen_at: Some(now - Duration::seconds(3)),
                created_at: now - Duration::days(42),
                spark_cpu: vec![
                    30.0, 32.0, 35.0, 33.0, 38.0, 41.0, 37.0, 39.0, 34.0, 36.0, 38.0, 36.0,
                ],
            },
            MonitorNodeSummaryDto {
                id: "node-prod-worker-us-01".to_string(),
                workspace_id,
                name: "prod-worker-us-01".to_string(),
                region: "Silicon Valley · US-W1".to_string(),
                group_key: "prod".to_string(),
                group_label: "Production".to_string(),
                ip_addr: "10.42.2.15".to_string(),
                os_name: "Ubuntu 24.04 LTS".to_string(),
                cpu_model: "Intel Xeon 8488C".to_string(),
                vcpu_count: 8,
                ram_total_gb: 32.0,
                disk_total_gb: 400.0,
                status: "online".to_string(),
                cpu_pct: 44.0,
                ram_pct: 61.0,
                ram_used_gb: 19.5,
                swap_pct: 2.0,
                disk_pct: 58.0,
                disk_used_gb: 232.0,
                net_in_mbps: 54.0,
                net_out_mbps: 32.0,
                disk_read_mbps: 46.0,
                disk_write_mbps: 38.0,
                load_1: 2.94,
                load_5: 2.60,
                load_15: 2.38,
                temp_c: Some(53.0),
                uptime_secs: 29 * 86400 + 3 * 3600,
                latency_ms: Some(31.5),
                container_count: 7,
                agent_version: "v0.1.0".to_string(),
                alert_channel_id: None,
                alert_channel_redacted: false,
                muted_until: None,
                last_seen_at: Some(now - Duration::seconds(2)),
                created_at: now - Duration::days(29),
                spark_cpu: vec![
                    36.0, 42.0, 48.0, 44.0, 51.0, 46.0, 42.0, 45.0, 49.0, 47.0, 43.0, 44.0,
                ],
            },
        ];

        let overview = MonitorFleetOverviewResponse {
            online_count: 3,
            warn_count: 1,
            offline_count: 1,
            total_count: 4,
            avg_cpu_pct: 52.7,
            avg_ram_pct: 63.0,
            max_disk_pct: 86.0,
            total_ram_gb: 136.0,
            used_ram_gb: 84.7,
            total_net_in_mbps: 288.0,
            total_net_out_mbps: 208.0,
            total_containers: 22,
            avg_latency_ms: Some(18.4),
            active_incident_count: 2,
            ingest_base_url: "https://chat.oarchat.dev".to_string(),
            synced_at: now,
            nodes: nodes.clone(),
        };

        let incidents = vec![
            MonitorIncidentDto {
                id: "inc-demo-offline".to_string(),
                workspace_id,
                node_id: "node-prod-edge-eu-02".to_string(),
                node_name: "prod-edge-eu-02".to_string(),
                region: "Frankfurt · EU".to_string(),
                rule_id: Some("mrule-offline".to_string()),
                severity: "crit".to_string(),
                status: "open".to_string(),
                title: "Node heartbeat offline (> 60s)".to_string(),
                detail: "Last telemetry received 4m ago; drained from EU edge pool.".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                acked_by: None,
                acked_by_name: None,
                acked_at: None,
                muted_until: None,
                triggered_at: now - Duration::minutes(4),
                resolved_at: None,
            },
            MonitorIncidentDto {
                id: "inc-demo-disk".to_string(),
                workspace_id,
                node_id: "node-prod-db-tokyo-01".to_string(),
                node_name: "prod-db-tokyo-01".to_string(),
                region: "Tokyo · AP-NE1".to_string(),
                rule_id: Some("mrule-disk".to_string()),
                severity: "warn".to_string(),
                status: "open".to_string(),
                title: "Disk /var/lib/postgresql usage reached 86%".to_string(),
                detail: "860 / 1000 GB used; exceeded 85% threshold for 12 minutes.".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                acked_by: None,
                acked_by_name: None,
                acked_at: None,
                muted_until: None,
                triggered_at: now - Duration::minutes(12),
                resolved_at: None,
            },
        ];

        let rules = vec![
            MonitorAlertRuleDto {
                id: "mrule-offline".to_string(),
                workspace_id,
                name: "Node Heartbeat Offline".to_string(),
                metric_kind: "offline".to_string(),
                threshold: 60.0,
                duration_secs: 60,
                severity: "crit".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                channel_redacted: false,
                enabled: true,
                cooldown_secs: 900,
            },
            MonitorAlertRuleDto {
                id: "mrule-cpu".to_string(),
                workspace_id,
                name: "Sustained High CPU".to_string(),
                metric_kind: "cpu".to_string(),
                threshold: 85.0,
                duration_secs: 300,
                severity: "warn".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                channel_redacted: false,
                enabled: true,
                cooldown_secs: 900,
            },
            MonitorAlertRuleDto {
                id: "mrule-ram".to_string(),
                workspace_id,
                name: "High Memory Usage".to_string(),
                metric_kind: "ram".to_string(),
                threshold: 90.0,
                duration_secs: 300,
                severity: "crit".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                channel_redacted: false,
                enabled: true,
                cooldown_secs: 900,
            },
            MonitorAlertRuleDto {
                id: "mrule-disk".to_string(),
                workspace_id,
                name: "Low Disk Space".to_string(),
                metric_kind: "disk".to_string(),
                threshold: 85.0,
                duration_secs: 60,
                severity: "warn".to_string(),
                channel_id: None,
                channel_name: Some("ops-alerts".to_string()),
                channel_redacted: false,
                enabled: true,
                cooldown_secs: 900,
            },
        ];

        let cur_id = self.active_node_id.get_untracked();
        let default_node = cur_id
            .and_then(|id| nodes.iter().find(|n| n.id == id).cloned())
            .unwrap_or_else(|| nodes[1].clone());
        let period = self.period.get_untracked();
        let detail = build_demo_node_detail(&default_node, &period);

        batch(|| {
            self.overview.set(Some(overview));
            self.incidents.set(incidents);
            self.rules.set(rules);
            self.active_node_id.set(Some(default_node.id));
            self.node_detail.set(Some(detail));
            self.hydrated_workspace_id.set(Some(workspace_id));
            self.last_synced_ms.set(now.timestamp_millis());
            self.loading.set(false);
            self.detail_loading.set(false);
            self.detail_error.set(None);
            self.alerts_loading.set(false);
            self.alerts_error.set(None);
            self.alerts_loaded.set(true);
            self.error_msg.set(None);
        });
    }
}

pub fn build_demo_node_detail(
    node: &MonitorNodeSummaryDto,
    period: &str,
) -> MonitorNodeDetailResponse {
    let now = Utc::now();
    let step_mins: i64 = match period {
        "6h" => 30,
        "24h" => 120,
        "7d" => 14 * 60,
        "30d" => 60 * 60,
        _ => 5,
    };
    let series: Vec<MonitorMetricPointDto> = (0..12)
        .map(|i| {
            let ts = now - Duration::minutes(step_mins * (11 - i as i64));
            let base = node.spark_cpu.get(i).copied().unwrap_or(node.cpu_pct);
            let ram = (node.ram_pct - 4.0 + (i as f64 * 0.35)).clamp(0.0, 100.0);
            let scale = 0.8 + (i as f64 * 0.02);
            let label = match period {
                "7d" | "30d" => ts.format("%m-%d %H:%M").to_string(),
                _ => ts.format("%H:%M").to_string(),
            };
            MonitorMetricPointDto {
                ts,
                label,
                cpu_pct: base,
                load_1: (node.load_1 * (0.75 + i as f64 * 0.025) * 100.0).round() / 100.0,
                ram_pct: (ram * 10.0).round() / 10.0,
                swap_pct: node.swap_pct,
                net_in_mbps: (node.net_in_mbps * scale * 10.0).round() / 10.0,
                net_out_mbps: (node.net_out_mbps * scale * 10.0).round() / 10.0,
                disk_read_mbps: (node.disk_read_mbps * scale * 10.0).round() / 10.0,
                disk_write_mbps: (node.disk_write_mbps * scale * 10.0).round() / 10.0,
            }
        })
        .collect();

    let partitions = if node.group_key == "db" {
        vec![
            MonitorDiskPartitionDto {
                mount: "/".to_string(),
                fs: "ext4".to_string(),
                used_gb: 28.0,
                total_gb: 100.0,
                pct: 28.0,
            },
            MonitorDiskPartitionDto {
                mount: "/var/lib/postgresql".to_string(),
                fs: "xfs (NVMe)".to_string(),
                used_gb: 860.0,
                total_gb: 1000.0,
                pct: 86.0,
            },
            MonitorDiskPartitionDto {
                mount: "/mnt/wal-archive".to_string(),
                fs: "ext4".to_string(),
                used_gb: 142.0,
                total_gb: 400.0,
                pct: 36.0,
            },
        ]
    } else {
        vec![MonitorDiskPartitionDto {
            mount: "/".to_string(),
            fs: "ext4".to_string(),
            used_gb: node.disk_used_gb,
            total_gb: node.disk_total_gb.max(1.0),
            pct: node.disk_pct,
        }]
    };

    let is_off = node.status == "offline";
    let containers = vec![
        MonitorContainerDto {
            container_id: "c9a41e20".to_string(),
            name: if node.group_key == "db" {
                "postgres-16-primary".to_string()
            } else {
                "oarchat-server".to_string()
            },
            image: if node.group_key == "db" {
                "postgres:16.4-alpine".to_string()
            } else {
                "oarchat/server:1.0.6".to_string()
            },
            status: if is_off { "unreachable" } else { "running" }.to_string(),
            cpu_pct: if is_off {
                0.0
            } else {
                (node.cpu_pct * 0.72 * 10.0).round() / 10.0
            },
            mem_used_mb: if is_off {
                0.0
            } else {
                (node.ram_used_gb * 680.0).round()
            },
            mem_limit_mb: (node.ram_total_gb * 768.0).round(),
            net_in_mbps: if is_off { 0.0 } else { node.net_in_mbps },
            net_out_mbps: if is_off { 0.0 } else { node.net_out_mbps },
            uptime_text: if is_off {
                String::new()
            } else {
                "42d".to_string()
            },
            restart_count: 0,
        },
        MonitorContainerDto {
            container_id: "a1b89f02".to_string(),
            name: "caddy-ingress".to_string(),
            image: "caddy:2.8-alpine".to_string(),
            status: if is_off { "unreachable" } else { "running" }.to_string(),
            cpu_pct: if is_off { 0.0 } else { 2.4 },
            mem_used_mb: if is_off { 0.0 } else { 310.0 },
            mem_limit_mb: 1024.0,
            net_in_mbps: if is_off { 0.0 } else { 18.0 },
            net_out_mbps: if is_off { 0.0 } else { 14.0 },
            uptime_text: if is_off {
                String::new()
            } else {
                "42d".to_string()
            },
            restart_count: 0,
        },
    ];

    let processes = if is_off {
        Vec::new()
    } else {
        vec![
            MonitorProcessDto {
                pid: 1842,
                user: if node.group_key == "db" {
                    "postgres"
                } else {
                    "oarchat"
                }
                .to_string(),
                command: if node.group_key == "db" {
                    "postgres: walwriter + logical replication".to_string()
                } else {
                    "oarchat-server --workers 8 --ws-fanout".to_string()
                },
                cpu_pct: (node.cpu_pct * 0.55 * 10.0).round() / 10.0,
                mem_pct: (node.ram_pct * 0.45 * 10.0).round() / 10.0,
                rss_mb: (node.ram_used_gb * 450.0).round(),
                state: "R".to_string(),
            },
            MonitorProcessDto {
                pid: 904,
                user: "oarchat".to_string(),
                command: "/usr/local/bin/oarchat-agent --interval 10s".to_string(),
                cpu_pct: 0.2,
                mem_pct: 0.01,
                rss_mb: 7.4,
                state: "S".to_string(),
            },
        ]
    };

    let probes = vec![MonitorProbeDto {
        id: format!("probe-{}", node.id),
        name: "HTTPS Health Probe".to_string(),
        target: format!("https://{}.oarchat.dev/healthz", node.name),
        probe_kind: "https".to_string(),
        latency_ms: node.latency_ms,
        uptime_pct: if is_off { 99.42 } else { 99.99 },
        ssl_days_left: Some(62),
        status: if is_off { "down" } else { "ok" }.to_string(),
        bars: if is_off {
            let mut b = vec![1u8; 22];
            b.extend([0, 0]);
            b
        } else {
            vec![1u8; 24]
        },
    }];

    MonitorNodeDetailResponse {
        node: node.clone(),
        period: period.to_string(),
        series,
        partitions,
        containers,
        processes,
        probes,
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn monitor_state_create_node_seq_and_guest_downgrade_idempotency() {
        #[component]
        fn MonitorStateInvariantsFixture() -> impl IntoElement {
            let mon = MonitorClientState::new();

            // Verify create_node_seq increments on open_add_node_modal, close_modal, and reset
            let s0 = mon.create_node_seq.get_untracked();
            mon.open_add_node_modal();
            let s1 = mon.create_node_seq.get_untracked();
            assert!(s1 > s0, "open_add_node_modal must bump create_node_seq");
            mon.close_modal();
            let s2 = mon.create_node_seq.get_untracked();
            assert!(s2 > s1, "close_modal must bump create_node_seq");
            mon.reset();
            let s3 = mon.create_node_seq.get_untracked();
            assert!(s3 > s2, "reset must bump create_node_seq");

            // Dirty every loading/busy/modal/secret flag and verify clear_for_guest_downgrade
            mon.busy.set(true);
            mon.loading.set(true);
            mon.detail_loading.set(true);
            mon.alerts_loading.set(true);
            mon.mobile_node_open.set(true);
            mon.more_menu_open.set(true);
            mon.host_menu_open.set(true);
            mon.modal.set(MonitorModal::AddNode);
            mon.created_token_once.set(Some((
                "node-a".to_string(),
                "ocm_live_secret".to_string(),
                "https://chat.oarchat.dev".to_string(),
            )));

            let before = (
                mon.hydrate_seq.get_untracked(),
                mon.detail_seq.get_untracked(),
                mon.alerts_seq.get_untracked(),
                mon.rotate_token_seq.get_untracked(),
                mon.create_node_seq.get_untracked(),
            );

            mon.clear_for_guest_downgrade();

            assert!(!mon.busy.get_untracked());
            assert!(!mon.loading.get_untracked());
            assert!(!mon.detail_loading.get_untracked());
            assert!(!mon.alerts_loading.get_untracked());
            assert!(!mon.mobile_node_open.get_untracked());
            assert!(!mon.more_menu_open.get_untracked());
            assert!(!mon.host_menu_open.get_untracked());
            assert_eq!(mon.modal.get_untracked(), MonitorModal::None);
            assert_eq!(mon.created_token_once.get_untracked(), None);

            let after_first = (
                mon.hydrate_seq.get_untracked(),
                mon.detail_seq.get_untracked(),
                mon.alerts_seq.get_untracked(),
                mon.rotate_token_seq.get_untracked(),
                mon.create_node_seq.get_untracked(),
            );
            assert_ne!(after_first.0, before.0);
            assert_ne!(after_first.1, before.1);
            assert_ne!(after_first.2, before.2);
            assert_ne!(after_first.3, before.3);
            assert_ne!(after_first.4, before.4);

            // Second call must be a pure idempotent no-op (no extra seq churn)
            mon.clear_for_guest_downgrade();
            let after_second = (
                mon.hydrate_seq.get_untracked(),
                mon.detail_seq.get_untracked(),
                mon.alerts_seq.get_untracked(),
                mon.rotate_token_seq.get_untracked(),
                mon.create_node_seq.get_untracked(),
            );
            assert_eq!(after_second, after_first);

            // Calling inside a reactive dynamic reading modal/busy/loading must converge without loops
            mon.busy.set(true);
            mon.modal.set(MonitorModal::AddNode);
            let renders = Arc::new(AtomicUsize::new(0));
            let renders_c = Arc::clone(&renders);
            view().child(dynamic(move || {
                let count = renders_c.fetch_add(1, Ordering::AcqRel) + 1;
                let _ = (mon.modal.get(), mon.busy.get(), mon.loading.get());
                mon.clear_for_guest_downgrade();
                assert!(
                    count <= 3,
                    "clear_for_guest_downgrade must converge without reactive loop (count={count})"
                );
                text("monitor-state-ok")
            }))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MonitorStateInvariantsFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start MonitorStateInvariantsFixture");
        app.wait_for("text:monitor-state-ok")
            .expect("monitor state invariants passed");
    }
}
