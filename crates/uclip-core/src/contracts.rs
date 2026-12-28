use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

pub const CONTRACT_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// Presentation preference; unsupported system languages fall back to English.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum Language {
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsSnapshot {
    pub theme: Theme,
    pub language: Language,
    pub show_search_by_default: bool,
    /// Decimal string: revisions must remain exact in JavaScript.
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSettings {
    pub theme: Theme,
    /// Omitted by older clients when changing only the theme.
    pub language: Option<Language>,
    pub show_search_by_default: Option<bool>,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Storage,
    UnsupportedSchema,
    ForeignDatabase,
    Conflict,
    InvalidInput,
    Busy,
    Unavailable,
    LimitExceeded,
    InvalidPattern,
    NotFound,
    Clipboard,
    MissingFile,
    Restricted,
    TargetLost,
    PasteUnconfirmed,
    ShortcutConflict,
    QueryTimeout,
    Excluded,
    DuplicateName,
    SyncConnection,
    SyncCertificate,
    SyncAuthentication,
    SyncData,
    SyncProxy,
    SyncRateLimited,
    SyncQuotaExceeded,
    SyncArchiveMissing,
    SyncConflict,
    SyncCredentialStore,
    SyncCliUnavailable,
    SyncCliProfileRequired,
    SyncRemoteTargetChanged,
    SyncManifestCleanup,
    FilePeerOffline,
}

/// Safe across IPC. Never expose SQLite errors, paths, or user content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
}

impl AppError {
    pub fn new(code: ErrorCode) -> Self {
        let message = match code {
            ErrorCode::Storage => "本地存储操作失败，请检查磁盘空间及目录权限。",
            ErrorCode::UnsupportedSchema => "数据由较新版本创建，请使用较新版本打开。",
            ErrorCode::ForeignDatabase => "目标文件不属于此应用，已停止打开。",
            ErrorCode::Conflict => "数据已发生变化，请刷新后重试。",
            ErrorCode::InvalidInput => "请求参数无效。",
            ErrorCode::Busy => "本地服务繁忙，请稍后重试。",
            ErrorCode::LimitExceeded => "内容或历史容量超出限制，未截断保存。",
            ErrorCode::InvalidPattern => "搜索或排除表达式无效；不支持回溯引用和环视。",
            ErrorCode::NotFound => "记录已不存在，请刷新。",
            ErrorCode::Clipboard => "系统剪贴板暂不可用，请重试。",
            ErrorCode::MissingFile => "部分文件或文件夹已失效，未写入剪贴板。",
            ErrorCode::Restricted => "当前平台或权限不支持此操作。",
            ErrorCode::TargetLost => "原应用目标已变化，未自动粘贴。",
            ErrorCode::PasteUnconfirmed => "无法确认粘贴结果，请先检查目标输入框，避免重复粘贴。",
            ErrorCode::ShortcutConflict => "快捷键重复、被占用或属于系统保留组合，原设置保持不变。",
            ErrorCode::Excluded => "内容命中排除规则，未保存。",
            ErrorCode::DuplicateName => "分类名称已存在，请使用其他名称。",
            ErrorCode::QueryTimeout => "搜索超时，请缩小范围或简化表达式。",
            ErrorCode::SyncCertificate => "WebDAV 证书验证失败，请检查证书、有效期和服务器地址。",
            ErrorCode::SyncConnection => "无法连接同步设备或存储服务。",
            ErrorCode::SyncAuthentication => "同步认证失败，请检查配对码、令牌或服务凭据。",
            ErrorCode::SyncData => "同步数据不完整或无法读取。",
            ErrorCode::SyncProxy => "无法通过配置的代理连接云盘服务，请检查代理地址与状态。",
            ErrorCode::SyncRateLimited => "云盘请求频率受限，稍后会自动重试。",
            ErrorCode::SyncQuotaExceeded => "云盘存储空间不足，请清理空间后重试。",
            ErrorCode::SyncArchiveMissing => {
                "原有云盘归档缺失或存储目标已变化，本地历史已保留，请恢复或重新连接。"
            }
            ErrorCode::SyncConflict => "云盘存在同名但内容不一致的对象或同代清单，已中止本轮同步。",
            ErrorCode::SyncCredentialStore => {
                "无法访问系统凭据存储，请解锁钥匙串或在无桌面环境显式注入令牌。"
            }
            ErrorCode::SyncCliUnavailable => {
                "未找到可用的官方 gwscli 或版本不受支持，请安装并登录后重试。"
            }
            ErrorCode::SyncCliProfileRequired => {
                "请运行 gwscli auth login drive \"people get_user_profile\"，授予 Drive 和账号资料权限后重试。"
            }
            ErrorCode::SyncRemoteTargetChanged => "Google Drive 账号或目录已变化，请重新测试连接。",
            ErrorCode::SyncManifestCleanup => {
                "无法清理旧的 Google Drive 同步清单。请检查 gwscli 移入回收站的权限和审批策略。"
            }
            ErrorCode::FilePeerOffline => "文件来源设备不在线。",
            ErrorCode::Unavailable => "本地服务不可用，请重启应用。",
        };
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        let code = match error {
            rusqlite::Error::SqliteFailure(ref inner, Some(ref message))
                if inner.code == rusqlite::ErrorCode::ConstraintViolation
                    && message == "uclip_replica_clock_limit" =>
            {
                ErrorCode::LimitExceeded
            }
            rusqlite::Error::SqliteFailure(ref inner, _)
                if matches!(
                    inner.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) =>
            {
                ErrorCode::Busy
            }
            _ => ErrorCode::Storage,
        };
        Self::new(code)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Available,
    Unverified,
    Restricted,
    PermissionRequired,
    NotImplemented,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapability {
    pub id: String,
    pub state: CapabilityState,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PlatformReport {
    pub os: String,
    pub session_hint: String,
    pub capabilities: Vec<PlatformCapability>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapSnapshot {
    pub contract_version: u32,
    pub app_version: String,
    pub data_profile: String,
    pub schema_version: u32,
    pub settings: SettingsSnapshot,
    pub platform: PlatformReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text,
    Image,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortTextFilter {
    pub enabled: bool,
    pub min_chars: u32,
    pub min_word_chars: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapturePolicy {
    pub enabled: bool,
    pub short_text_filter: ShortTextFilter,
    pub exclude_pattern: String,
    pub max_items: u32,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateCapturePolicy {
    pub enabled: bool,
    /// Omitted or null when only toggling capture or updating older preferences.
    pub short_text_filter: Option<ShortTextFilter>,
    pub exclude_pattern: String,
    pub max_items: u32,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryQuery {
    pub query: String,
    pub regex: bool,
    pub kind: Option<ClipKind>,
    #[serde(default)]
    pub pinned_only: bool,
    pub collection_id: Option<String>,
    pub offset: u32,
    pub expected_revision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[ts(optional = nullable)]
    pub custom_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    #[ts(optional)]
    pub tags: Option<Vec<String>>,

    pub source_host: Option<String>,
    pub manual: bool,
    pub source_app: Option<String>,
    pub note: Option<String>,
    pub pinned: bool,
    pub collection_id: Option<String>,
    pub id: String,
    pub kind: ClipKind,
    pub preview: String,
    pub captured_at: String,
    pub last_used_at: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_count: u32,
    pub revision: String,
    /// Context around a search match in the content or note.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub match_preview: Option<String>,
    /// UTF-16 offsets into match_preview when present, otherwise into preview.
    pub match_ranges: Vec<(u32, u32)>,
    /// One-based position in the same scope before applying the search term.
    pub original_position: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub items: Vec<HistoryItem>,
    pub total: u32,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipDetail {
    pub id: String,
    pub text: String,
    pub image_data_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClipVersion {
    pub id: String,
    pub expected_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum EditableContent {
    Text(String),
    Files(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditClip {
    pub clip: ClipVersion,
    pub content: EditableContent,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateClipNote {
    pub id: String,
    pub expected_revision: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipNoteSnapshot {
    pub id: String,
    pub revision: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardStatus {
    pub policy: CapturePolicy,
    pub history_revision: String,
    pub available: bool,
    pub error: Option<AppError>,
    pub paste_available: bool,
    pub paste_target: bool,
    pub shortcut_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CopyResult {
    pub copied: bool,
    pub usage_saved: bool,
    pub paste_requested: bool,
    pub warning: Option<AppError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeClipDeletion {
    pub id: String,
    pub expected_revision: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipDeletionSnapshot {
    pub id: String,
    pub revision: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipDeletionBatch {
    pub completed: Vec<ClipDeletionSnapshot>,
    pub failure: Option<AppError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum PurgeTrash {
    Selected(PurgeSelectedTrash),
    All(EmptyTrash),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PurgeSelectedTrash {
    pub expected_revision: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmptyTrash {
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeClipPin {
    pub id: String,
    pub expected_revision: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipPinSnapshot {
    pub id: String,
    pub revision: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeduplicatePinned {
    /// Revision of the whole history, including pinned items outside the visible page.
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DeduplicationSnapshot {
    pub removed: u32,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionItem {
    pub id: String,
    pub name: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionsSnapshot {
    pub items: Vec<CollectionItem>,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCounts {
    pub counts: BTreeMap<String, u32>,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateCollection {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameCollection {
    pub id: String,
    pub name: String,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteCollection {
    pub id: String,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Move,
    Copy,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferClip {
    pub id: String,
    pub expected_revision: String,
    pub collection_id: Option<String>,
    pub mode: TransferMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TransferClips {
    pub clips: Vec<ClipVersion>,
    pub collection_id: Option<String>,
    pub mode: TransferMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipTransferBatch {
    pub completed: Vec<ClipTransferSnapshot>,
    pub failure: Option<AppError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClipTransferSnapshot {
    pub id: String,
    pub revision: String,
    pub collection_id: Option<String>,
    pub mode: TransferMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopPreferences {
    pub close_to_tray: bool,
    pub auto_hide: bool,
    pub native_titlebar: bool,
    pub shortcut: String,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateDesktopPreferences {
    pub close_to_tray: bool,
    pub auto_hide: bool,
    pub native_titlebar: bool,
    pub shortcut: String,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct DesktopStatus {
    pub assigned_shortcut: Option<String>,
    pub keyboard: crate::KeyboardSnapshot,
    pub preferences: DesktopPreferences,
    pub tray_available: bool,
    pub shortcut_available: bool,
    pub autostart_enabled: Option<bool>,
    pub hardware_acceleration: Option<HardwareAcceleration>,
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HardwareAcceleration {
    pub enabled: bool,
    pub enabled_at_startup: bool,
}

pub const QUICK_PASTE_MIN_ITEMS: u32 = 3;
pub const QUICK_PASTE_MAX_ITEMS: u32 = 9;
pub const QUICK_PASTE_DEFAULT_ITEMS: u32 = 5;
pub const MAX_CLIP_NOTE_CHARS: usize = 500;
pub const MAX_CLIP_NOTE_BYTES: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPastePreferences {
    pub shortcut: Option<String>,
    pub include_pinned: bool,
    pub item_count: u32,
    pub revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateQuickPastePreferences {
    pub shortcut: Option<String>,
    pub include_pinned: bool,
    pub item_count: u32,
    pub expected_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteSettings {
    pub assigned_shortcut: Option<String>,
    pub preferences: QuickPastePreferences,
    pub available: bool,
    pub error: Option<AppError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteMatch {
    pub field: QuickPasteMatchField,
    pub preview: String,
    /// UTF-16 offsets into the displayed preview.
    pub ranges: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QuickPasteMatchField {
    Content,
    Note,
    Host,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteItem {
    pub manual: bool,
    pub pinned: bool,
    pub source_host: Option<String>,
    pub source_app: Option<String>,
    pub captured_at: String,
    pub kind: ClipKind,
    pub text: String,
    /// Bounded excerpt around a search hit. The slot still refers to the original payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub search_match: Option<QuickPasteMatch>,
    pub file_count: Option<u32>,
    pub thumbnail: Option<String>,
    pub original_position: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteOpen {
    pub clip: ClipVersion,
    pub intent: QuickPasteIntent,
    pub position: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum QuickPasteIntent {
    Edit,
    Detail,
    Ai,
    Actions,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteSnapshot {
    pub ai_enabled: bool,
    pub token: String,
    pub items: Vec<QuickPasteItem>,
    pub loading: bool,
    pub copy_only: bool,
    pub feedback_only: bool,
    pub final_key: Option<String>,
    pub main_shortcut: String,
    pub main_code: String,
    pub quick_code: String,
    pub main_modifiers: u8,
    pub quick_modifiers: u8,
    pub vi_mode: bool,
    pub error: Option<AppError>,
    pub result: Option<CopyResult>,
}

/// Logical coordinates relative to the local history WebView.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PreviewAnchor {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Presentation metadata only. The preview reads content through the core detail use case.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HoverPreviewRequest {
    pub token: String,
    pub id: String,
    pub kind: ClipKind,
    pub source: String,
    #[serde(default)]
    pub note: Option<String>,
    pub saved_at: String,
    pub size: Option<String>,
    pub anchor: PreviewAnchor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SyncRole {
    Off,
    Discovering,
    Host,
    Client,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SyncRemoteInput {
    Webdav {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        trusted_certificate_pem: Option<String>,
        url: String,
        username: String,
        password: String,
    },
    Sftp {
        host: String,
        port: u16,
        directory: String,
        username: String,
        password: String,
        host_key: String,
    },
    GoogleDrive {
        #[serde(default)]
        access_token: Option<String>,
        #[serde(default)]
        proxy_url: Option<String>,
    },
    GoogleDriveGwscli {
        folder_path: String,
        #[serde(default)]
        proxy_url: Option<String>,
        #[serde(default)]
        #[ts(optional = nullable)]
        tested_target: Option<SyncGwsTarget>,
    },
    OneDrive {
        #[serde(default)]
        access_token: Option<String>,
        #[serde(default)]
        proxy_url: Option<String>,
    },
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncGwsTarget {
    pub account_id: String,
    pub folder_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SyncRemoteSettings {
    Webdav {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        trusted_certificate_pem: Option<String>,
        url: String,
        username: String,
    },
    Sftp {
        host: String,
        port: u16,
        directory: String,
        username: String,
        host_key: String,
    },
    GoogleDrive {
        account_id: String,
        account_label: Option<String>,
        proxy_url: Option<String>,
        token_injected: bool,
    },
    GoogleDriveGwscli {
        account_id: String,
        account_label: Option<String>,
        folder_path: String,
        folder_id: Option<String>,
        proxy_url: Option<String>,
    },
    OneDrive {
        drive_id: String,
        app_root_id: String,
        account_label: Option<String>,
        proxy_url: Option<String>,
        token_injected: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SyncArchiveState {
    Empty,
    Existing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncRemoteTestResult {
    pub remote: SyncRemoteSettings,
    pub archive_state: SyncArchiveState,
    pub manifest_count: u32,
    pub record_count: u32,
    pub replacing_target: bool,
    pub same_target: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum SyncRemoteProgress {
    Queued,
    Connecting,
    Checking,
    Downloading { processed: u32, total: u32 },
    Uploading { processed: u32, total: u32 },
    Finalizing,
}

#[derive(Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncCapacity {
    #[ts(type = "number")]
    pub used_bytes: i64,
    #[ts(type = "number")]
    pub limit_bytes: i64,
}

/// Only schema fields are exposed. Never include clipboard contents in sync diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SyncRecordField {
    Labels,
    SourceHost,
    SourceApp,
    Note,
    Collection,
    CapturedAt,
    Sequence,
    Name,
    Text,
    Image,
    Files,
    Body,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SyncRecordIssue {
    pub id: String,
    pub field: SyncRecordField,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SyncPartial {
    pub skipped: u32,
    /// A bounded sample of rejected records, newest version per ID.
    pub issues: Vec<SyncRecordIssue>,
}

#[derive(Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub paired: bool,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub pairing_active: bool,
    #[serde(default)]
    pub history_backup_folder: Option<String>,
    pub lan_enabled: bool,
    pub role: SyncRole,
    pub peers: u32,
    pub lan_last_sync: Option<String>,
    pub lan_error: Option<AppError>,
    pub remote: Option<SyncRemoteSettings>,
    pub remote_syncing: bool,
    pub remote_progress: Option<SyncRemoteProgress>,
    pub remote_last_sync: Option<String>,
    pub remote_synced_records: Option<u32>,
    #[serde(default)]
    pub remote_partial: Option<SyncPartial>,
    pub local_only_records: Option<u32>,
    pub capacity: Option<SyncCapacity>,
    pub remote_error: Option<AppError>,
    #[serde(default)]
    pub remote_cleanup_warning: Option<AppError>,
}

#[derive(Clone, Copy, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SyncJoinMode {
    Merge,
    Replace,
    NewRecords,
}

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncJoinPreview {
    pub id: String,
    pub group_id: String,
    pub remote: Option<SyncRemoteSettings>,
    pub verified_on_lan: bool,
}

#[derive(Deserialize, TS)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum UpdateSync {
    Create,
    CreateFromNow,
    Join { code: String },
    JoinFromNow { code: String },
    FinishJoin { id: String, mode: SyncJoinMode },
    SwitchGroup { id: String, mode: SyncJoinMode },
    CancelJoin { id: String },
    StopPairing,
    Lan { enabled: bool },
    Remote { remote: Option<SyncRemoteInput> },
    SyncRemoteNow,
}

pub const MAX_REMOTE_FILE_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileRole {
    Unavailable,
    Source,
    Receiver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileStatus {
    pub role: RemoteFileRole,
    pub uploaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileUploadState {
    Uploaded,
    AlreadyUploaded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileUploadResult {
    pub state: RemoteFileUploadState,
    pub file_count: u32,
    #[ts(type = "number")]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileDownloadResult {
    pub cancelled: bool,
    pub file_count: u32,
    #[ts(type = "number")]
    pub total_bytes: u64,
}
