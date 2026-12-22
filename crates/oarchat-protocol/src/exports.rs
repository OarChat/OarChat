use chrono::{DateTime, Utc};
use uuid::Uuid;

dto! {
    struct ExportJobDto [PartialEq] {
        id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        requested_by: Uuid,
        requester_name: String,
        /// `workspace_migration` | `workspace_public` | `channel` | `personal`
        scope: String,
        /// `oar_tar_gz` | `zip_html_jsonl` | `markdown` | `html` | `jsonl` | `json`
        format: String,
        /// `queued` | `running` | `ready` | `failed` | `canceled` | `expired`
        status: String,
        progress_pct: i32,
        progress_detail: String,
        encrypted: bool,
        include_attachments: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_days: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_file_bytes: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_bytes: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
        message_count: i64,
        channel_count: i64,
        file_count: i64,
        consented_dm_users: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completed_at: Option<DateTime<Utc>>,
    }

    struct WorkspaceExportConsentSummaryDto [PartialEq, Eq, Default] {
        consented_members: i64,
        total_active_members: i64,
        self_consented: bool,
    }

    struct SiemTokenDto [PartialEq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        token_prefix: String,
        created_by: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        creator_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_used_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revoked_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    }

    struct CreateSiemTokenRequest [Default] {
        name: String,
    }

    struct CreatedSiemTokenDto [PartialEq] {
        token: String,
        item: SiemTokenDto,
    }

    struct WorkspaceExportsResponse [PartialEq] {
        jobs: Vec<ExportJobDto>,
        consent: WorkspaceExportConsentSummaryDto,
        siem_tokens: Vec<SiemTokenDto>,
        can_workspace_migration: bool,
        can_manage_siem: bool,
    }

    struct PersonalExportsResponse [PartialEq] {
        jobs: Vec<ExportJobDto>,
        self_consented: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_allowed_at: Option<DateTime<Utc>>,
    }

    struct CreateWorkspaceExportRequest {
        /// `workspace_migration` | `workspace_public`
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_days: Option<i32>,
        #[serde(default = "default_true")]
        include_attachments: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_file_bytes: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase: Option<String>,
    }

    struct CreateChannelExportRequest {
        /// `markdown` | `html` | `jsonl`
        format: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_days: Option<i32>,
        #[serde(default = "default_true")]
        include_attachments: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_file_bytes: Option<i64>,
    }

    struct CreatePersonalExportRequest {
        /// `zip_html_jsonl` | `markdown` | `json`
        format: String,
        #[serde(default = "default_true")]
        include_messages: bool,
        #[serde(default = "default_true")]
        include_attachments: bool,
        #[serde(default = "default_true")]
        include_profile: bool,
    }

    struct ExportDownloadUrlResponse [PartialEq] {
        job_id: Uuid,
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct_url: Option<String>,
        fallback_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    }

    struct ExportConsentRemindResponse [PartialEq, Eq] {
        reminded_count: i64,
    }
}

const fn default_true() -> bool {
    true
}

impl Default for CreateWorkspaceExportRequest {
    fn default() -> Self {
        Self {
            scope: String::new(),
            format: None,
            range_days: None,
            include_attachments: true,
            max_file_bytes: None,
            passphrase: None,
        }
    }
}

impl Default for CreateChannelExportRequest {
    fn default() -> Self {
        Self {
            format: String::new(),
            range_days: None,
            include_attachments: true,
            max_file_bytes: None,
        }
    }
}

impl Default for CreatePersonalExportRequest {
    fn default() -> Self {
        Self {
            format: String::new(),
            include_messages: true,
            include_attachments: true,
            include_profile: true,
        }
    }
}
