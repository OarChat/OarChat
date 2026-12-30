use chrono::{DateTime, Utc};
use uuid::Uuid;

dto! {
    /// Server-controlled Beacon monitoring card embedded inside `messages.body["monitor_card"]`.
    /// Follows the exact P0-1 anti-forgery & Guest redaction boundary established by Pulse.
    struct MonitorCardDto [PartialEq] {
        #[serde(default)]
        redacted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<String>,
        /// `"alert"` | `"snapshot"` | `"fleet_summary"`
        card_kind: String,
        /// `"crit"` | `"warn"` | `"info"` | `"ok"`
        #[serde(default)]
        severity: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<String>,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ram_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disk_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        net_in_mbps: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        online_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warn_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offline_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        incident_id: Option<String>,
        /// Deep-link target tab: `"fleet"` | `"node"` | `"alerts"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_tab: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generated_at: Option<DateTime<Utc>>,
    }

    struct MonitorDiskPartitionDto [PartialEq] {
        mount: String,
        fs: String,
        used_gb: f64,
        total_gb: f64,
        pct: f64,
    }

    struct MonitorContainerDto [PartialEq] {
        #[serde(default)]
        container_id: String,
        name: String,
        image: String,
        /// `"running"` | `"stopped"` | `"exited"` | `"restarting"` | `"oomkilled"` | `"unreachable"`
        status: String,
        cpu_pct: f64,
        mem_used_mb: f64,
        mem_limit_mb: f64,
        net_in_mbps: f64,
        net_out_mbps: f64,
        uptime_text: String,
        #[serde(default)]
        restart_count: u32,
    }

    struct MonitorProcessDto [PartialEq] {
        pid: u32,
        user: String,
        command: String,
        cpu_pct: f64,
        mem_pct: f64,
        rss_mb: f64,
        state: String,
    }

    struct MonitorProbeDto [PartialEq] {
        id: String,
        name: String,
        target: String,
        /// `"https"` | `"http"` | `"tcp"`
        probe_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latency_ms: Option<f64>,
        uptime_pct: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ssl_days_left: Option<i32>,
        /// `"pending"` | `"ok"` | `"warn"` | `"down"`
        status: String,
        /// Up to 24 availability slots (`0` = down, `1` = ok, `2` = warn); empty while pending.
        #[serde(default)]
        bars: Vec<u8>,
    }

    struct MonitorNodeSummaryDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        name: String,
        region: String,
        /// `"prod"` | `"db"` | `"edge"` | `"other"`
        group_key: String,
        group_label: String,
        ip_addr: String,
        os_name: String,
        cpu_model: String,
        vcpu_count: u32,
        ram_total_gb: f64,
        disk_total_gb: f64,
        /// `"online"` | `"warn"` | `"offline"` | `"pending"`
        status: String,
        cpu_pct: f64,
        ram_pct: f64,
        ram_used_gb: f64,
        swap_pct: f64,
        disk_pct: f64,
        disk_used_gb: f64,
        net_in_mbps: f64,
        net_out_mbps: f64,
        disk_read_mbps: f64,
        disk_write_mbps: f64,
        load_1: f64,
        load_5: f64,
        load_15: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        temp_c: Option<f64>,
        uptime_secs: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latency_ms: Option<f64>,
        container_count: u32,
        agent_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alert_channel_id: Option<Uuid>,
        #[serde(default)]
        alert_channel_redacted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        muted_until: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_seen_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        /// Recent CPU % points for compact fleet sparklines.
        #[serde(default)]
        spark_cpu: Vec<f64>,
    }

    struct MonitorFleetOverviewResponse [PartialEq] {
        nodes: Vec<MonitorNodeSummaryDto>,
        online_count: u32,
        warn_count: u32,
        offline_count: u32,
        total_count: u32,
        avg_cpu_pct: f64,
        avg_ram_pct: f64,
        max_disk_pct: f64,
        total_ram_gb: f64,
        used_ram_gb: f64,
        total_net_in_mbps: f64,
        total_net_out_mbps: f64,
        total_containers: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avg_latency_ms: Option<f64>,
        active_incident_count: u32,
        ingest_base_url: String,
        synced_at: DateTime<Utc>,
    }

    struct MonitorMetricPointDto [PartialEq] {
        ts: DateTime<Utc>,
        label: String,
        cpu_pct: f64,
        load_1: f64,
        ram_pct: f64,
        swap_pct: f64,
        net_in_mbps: f64,
        net_out_mbps: f64,
        disk_read_mbps: f64,
        disk_write_mbps: f64,
    }

    struct MonitorNodeDetailResponse [PartialEq] {
        node: MonitorNodeSummaryDto,
        period: String,
        series: Vec<MonitorMetricPointDto>,
        partitions: Vec<MonitorDiskPartitionDto>,
        containers: Vec<MonitorContainerDto>,
        processes: Vec<MonitorProcessDto>,
        probes: Vec<MonitorProbeDto>,
    }

    struct MonitorIncidentDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        node_id: String,
        node_name: String,
        region: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule_id: Option<String>,
        /// `"crit"` | `"warn"` | `"info"`
        severity: String,
        /// `"open"` | `"acked"` | `"muted"` | `"resolved"`
        status: String,
        title: String,
        detail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acked_by: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acked_by_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acked_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        muted_until: Option<DateTime<Utc>>,
        triggered_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_at: Option<DateTime<Utc>>,
    }

    struct MonitorAlertRuleDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        name: String,
        /// `"offline"` | `"cpu"` | `"ram"` | `"disk"` | `"container_restart"` | `"ssl_expiry"` | `"probe_down"`
        metric_kind: String,
        threshold: f64,
        duration_secs: i32,
        /// `"crit"` | `"warn"` | `"info"`
        severity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        #[serde(default)]
        channel_redacted: bool,
        enabled: bool,
        cooldown_secs: i32,
    }

    struct MonitorAlertsResponse [PartialEq] {
        incidents: Vec<MonitorIncidentDto>,
        rules: Vec<MonitorAlertRuleDto>,
    }

    struct CreateMonitorNodeRequest [PartialEq] {
        name: String,
        #[serde(default)]
        region: String,
        /// `"prod"` | `"db"` | `"edge"` | `"other"`
        #[serde(default)]
        group_key: String,
        #[serde(default)]
        alert_channel_id: Option<Uuid>,
    }

    struct CreateMonitorNodeResponse [PartialEq] {
        node: MonitorNodeSummaryDto,
        /// Shown once upon node creation or token rotation.
        agent_token: String,
        ingest_base_url: String,
    }

    struct UpdateMonitorNodeRequest [PartialEq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_key: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::deserialize_double_option"
        )]
        alert_channel_id: Option<Option<Uuid>>,
        /// Positive minutes to mute alerts on this node, or `Some(0)` to unmute immediately.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mute_minutes: Option<i64>,
    }

    struct RotateMonitorNodeTokenResponse [PartialEq] {
        node_id: String,
        agent_token: String,
        ingest_base_url: String,
    }

    struct CreateMonitorProbeRequest [PartialEq] {
        name: String,
        target: String,
        /// `"https"` | `"http"` | `"tcp"`
        #[serde(default)]
        probe_kind: String,
    }

    struct CreateMonitorAlertRuleRequest [PartialEq] {
        name: String,
        metric_kind: String,
        threshold: f64,
        #[serde(default)]
        duration_secs: i32,
        #[serde(default)]
        severity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cooldown_secs: Option<i32>,
    }

    struct UpdateMonitorAlertRuleRequest [PartialEq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_secs: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        severity: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::deserialize_double_option"
        )]
        channel_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cooldown_secs: Option<i32>,
    }

    struct MonitorIncidentActionRequest [PartialEq] {
        /// `"ack"` | `"unack"` | `"mute"` | `"unmute"` | `"resolve"`
        action: String,
        #[serde(default)]
        mute_minutes: Option<i64>,
    }

    struct BatchAckMonitorIncidentsRequest [PartialEq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<String>,
    }

    struct BatchAckMonitorIncidentsResponse [PartialEq] {
        acked_count: u32,
        active_incident_count: u32,
    }

    struct ShareMonitorCardRequest [PartialEq] {
        channel_id: Uuid,
        #[serde(default)]
        node_id: Option<String>,
        /// `"snapshot"` | `"alert"` | `"fleet_summary"`
        #[serde(default)]
        card_kind: Option<String>,
        #[serde(default)]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
    }

    /// Outbound telemetry payload pushed by `oarchat-agent` on its configured interval.
    struct MonitorAgentIngestRequest [PartialEq] {
        #[serde(default)]
        agent_version: String,
        /// Agent reporting interval in seconds (`5..=300`), used by the server to scale offline grace.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_interval_secs: Option<u32>,
        #[serde(default)]
        hostname: Option<String>,
        #[serde(default)]
        os_name: Option<String>,
        #[serde(default)]
        ip_addr: Option<String>,
        #[serde(default)]
        cpu_model: Option<String>,
        #[serde(default)]
        vcpu_count: Option<u32>,
        #[serde(default)]
        ram_total_gb: Option<f64>,
        #[serde(default)]
        disk_total_gb: Option<f64>,
        cpu_pct: f64,
        ram_pct: f64,
        ram_used_gb: f64,
        #[serde(default)]
        swap_pct: f64,
        disk_pct: f64,
        disk_used_gb: f64,
        #[serde(default)]
        net_in_mbps: f64,
        #[serde(default)]
        net_out_mbps: f64,
        #[serde(default)]
        disk_read_mbps: f64,
        #[serde(default)]
        disk_write_mbps: f64,
        #[serde(default)]
        load_1: f64,
        #[serde(default)]
        load_5: f64,
        #[serde(default)]
        load_15: f64,
        #[serde(default)]
        temp_c: Option<f64>,
        #[serde(default)]
        uptime_secs: u64,
        #[serde(default)]
        latency_ms: Option<f64>,
        #[serde(default)]
        partitions: Vec<MonitorDiskPartitionDto>,
        #[serde(default)]
        containers: Vec<MonitorContainerDto>,
        #[serde(default)]
        processes: Vec<MonitorProcessDto>,
    }

    struct MonitorAgentIngestResponse [PartialEq] {
        ok: bool,
        node_id: String,
        server_time: DateTime<Utc>,
        next_interval_secs: u32,
    }
}

impl MonitorCardDto {
    /// Strict stripped placeholder returned to external Guests so no server metrics,
    /// hostnames, IP addresses, or outage details ever leak over HTTP, WS, or exports.
    pub fn redacted_placeholder() -> Self {
        Self {
            redacted: true,
            node_id: None,
            node_name: None,
            region: None,
            card_kind: "redacted".to_string(),
            severity: "ok".to_string(),
            title: String::new(),
            badge: None,
            summary: String::new(),
            cpu_pct: None,
            ram_pct: None,
            disk_pct: None,
            net_in_mbps: None,
            online_count: None,
            warn_count: None,
            offline_count: None,
            total_count: None,
            group_key: None,
            container_count: None,
            incident_id: None,
            target_tab: None,
            generated_at: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_node_double_option_roundtrip_preserves_omitted_vs_null_vs_value() {
        let omitted = UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: None,
            mute_minutes: Some(60),
        };
        let json_omitted = serde_json::to_value(&omitted).unwrap();
        assert!(json_omitted.get("alert_channel_id").is_none());
        let decoded_omitted: UpdateMonitorNodeRequest =
            serde_json::from_value(json_omitted).unwrap();
        assert_eq!(decoded_omitted.alert_channel_id, None);
        assert_eq!(decoded_omitted.mute_minutes, Some(60));

        let cleared = UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: Some(None),
            mute_minutes: None,
        };
        let json_cleared = serde_json::to_value(&cleared).unwrap();
        assert_eq!(
            json_cleared.get("alert_channel_id"),
            Some(&serde_json::Value::Null)
        );
        let decoded_cleared: UpdateMonitorNodeRequest =
            serde_json::from_value(json_cleared).unwrap();
        assert_eq!(decoded_cleared.alert_channel_id, Some(None));

        let ch_id = Uuid::new_v4();
        let bound = UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: Some(Some(ch_id)),
            mute_minutes: None,
        };
        let decoded_bound: UpdateMonitorNodeRequest =
            serde_json::from_value(serde_json::to_value(&bound).unwrap()).unwrap();
        assert_eq!(decoded_bound.alert_channel_id, Some(Some(ch_id)));
    }

    #[test]
    fn update_rule_double_option_roundtrip_preserves_omitted_vs_null_vs_value() {
        let toggle = UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: None,
            enabled: Some(false),
            cooldown_secs: None,
        };
        let json_toggle = serde_json::to_value(&toggle).unwrap();
        assert!(json_toggle.get("channel_id").is_none());
        let decoded_toggle: UpdateMonitorAlertRuleRequest =
            serde_json::from_value(json_toggle).unwrap();
        assert_eq!(decoded_toggle.channel_id, None);
        assert_eq!(decoded_toggle.enabled, Some(false));

        let cleared = UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: Some(None),
            enabled: None,
            cooldown_secs: None,
        };
        let json_cleared = serde_json::to_value(&cleared).unwrap();
        assert_eq!(
            json_cleared.get("channel_id"),
            Some(&serde_json::Value::Null)
        );
        let decoded_cleared: UpdateMonitorAlertRuleRequest =
            serde_json::from_value(json_cleared).unwrap();
        assert_eq!(decoded_cleared.channel_id, Some(None));

        let ch_id = Uuid::new_v4();
        let bound = UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: Some(Some(ch_id)),
            enabled: None,
            cooldown_secs: Some(600),
        };
        let decoded_bound: UpdateMonitorAlertRuleRequest =
            serde_json::from_value(serde_json::to_value(&bound).unwrap()).unwrap();
        assert_eq!(decoded_bound.channel_id, Some(Some(ch_id)));
        assert_eq!(decoded_bound.cooldown_secs, Some(600));
    }
}
