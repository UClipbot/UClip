pub mod messages;

use std::{env, io, sync::OnceLock};

use clap::error::{ContextKind, ErrorKind};
use uclip_core::{AppError, ErrorCode, SyncRecordField, SyncRemoteProgress, SyncRole};

use messages::Message;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Locale {
    English,
    SimplifiedChinese,
}

impl Locale {
    fn from_tag(language: &str) -> Self {
        let primary = language.split(['-', '_', '.', '@']).next();
        if primary.is_some_and(|value| value.eq_ignore_ascii_case("zh")) {
            Self::SimplifiedChinese
        } else {
            Self::English
        }
    }
}

fn current() -> Locale {
    static LOCALE: OnceLock<Locale> = OnceLock::new();
    *LOCALE.get_or_init(|| match env::var("UCLIP_LANG").as_deref() {
        Ok("en") => Locale::English,
        Ok("zh-CN") => Locale::SimplifiedChinese,
        _ => ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|key| env::var(key).ok())
            .find(|value| !value.is_empty())
            .map_or_else(system_locale, |value| Locale::from_tag(&value)),
    })
}

#[cfg(target_os = "macos")]
fn system_locale() -> Locale {
    use objc2_foundation::NSLocale;

    NSLocale::preferredLanguages()
        .firstObject()
        .map_or(Locale::English, |language| {
            Locale::from_tag(&language.to_string())
        })
}

#[cfg(target_os = "windows")]
fn system_locale() -> Locale {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;

    // The low ten bits of a Windows language ID identify the primary language.
    // GetUserDefaultUILanguage takes no pointers and has no caller preconditions.
    if unsafe { GetUserDefaultUILanguage() } & 0x03ff == 0x04 {
        Locale::SimplifiedChinese
    } else {
        Locale::English
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_locale() -> Locale {
    Locale::English
}

pub fn page_summary(page: u32, pages: u32, total: u32) -> String {
    match current() {
        Locale::SimplifiedChinese => format!("第 {page}/{pages} 页 · 共 {total} 条"),
        Locale::English => {
            let unit = if total == 1 { "item" } else { "items" };
            format!("Page {page}/{pages} · {total} {unit}")
        }
    }
}

pub fn text((english, chinese): Message) -> &'static str {
    match current() {
        Locale::English => english,
        Locale::SimplifiedChinese => chinese,
    }
}

pub fn notice(message: Message) {
    eprintln!("uclip: {}", text(message));
}

pub(crate) fn error_name(code: ErrorCode) -> String {
    match serde_json::to_value(code) {
        Ok(serde_json::Value::String(name)) => name,
        _ => "unavailable".into(),
    }
}

pub fn app_error(error: &AppError) {
    let name = error_name(error.code);
    match current() {
        Locale::English => eprintln!("uclip: {name}"),
        Locale::SimplifiedChinese => {
            let message = match error.code {
                ErrorCode::NotFound => messages::DATA_NOT_FOUND,
                ErrorCode::Unavailable => messages::SERVICE_UNAVAILABLE,
                _ => &error.message,
            };
            eprintln!("uclip: {name}: {message}");
        }
    }
}

pub fn sync_status(role: SyncRole, peers: u32, lan: Option<ErrorCode>, remote: Option<ErrorCode>) {
    if current() == Locale::English {
        eprintln!("uclip: LAN {role:?}, peers {peers}, LAN error {lan:?}, remote error {remote:?}");
        return;
    }

    use messages::{
        SYNC_CLIENT, SYNC_DISCOVERING, SYNC_HOST, SYNC_LAN_ERROR_LABEL, SYNC_NO_ERROR, SYNC_OFF,
        SYNC_PEERS_LABEL, SYNC_REMOTE_ERROR_LABEL, SYNC_ROLE_LABEL,
    };

    let role = match role {
        SyncRole::Off => SYNC_OFF,
        SyncRole::Discovering => SYNC_DISCOVERING,
        SyncRole::Host => SYNC_HOST,
        SyncRole::Client => SYNC_CLIENT,
    };
    let lan = lan.map_or_else(|| SYNC_NO_ERROR.into(), error_name);
    let remote = remote.map_or_else(|| SYNC_NO_ERROR.into(), error_name);
    eprintln!("uclip: {SYNC_ROLE_LABEL}: {role}, {SYNC_PEERS_LABEL}: {peers}, {SYNC_LAN_ERROR_LABEL}: {lan}, {SYNC_REMOTE_ERROR_LABEL}: {remote}");
}

pub fn sync_remote_progress(progress: SyncRemoteProgress) {
    use messages::*;
    use SyncRemoteProgress::*;

    let (message, processed, total) = match progress {
        Queued => return notice(SYNC_REMOTE_QUEUED),
        Connecting => return notice(SYNC_REMOTE_CONNECTING),
        Checking => return notice(SYNC_REMOTE_CHECKING),
        Downloading { processed, total } => (SYNC_REMOTE_DOWNLOADING, processed, total),
        Uploading { processed, total } => (SYNC_REMOTE_UPLOADING, processed, total),
        Finalizing => return notice(SYNC_REMOTE_FINALIZING),
    };
    eprintln!("uclip: {} {processed}/{total}", text(message));
}

pub fn sync_remote_complete(records: u32) {
    match current() {
        Locale::English => eprintln!("uclip: remote sync complete ({records} records in sync)"),
        Locale::SimplifiedChinese => eprintln!("uclip: 远端同步完成（已同步记录共 {records} 条）"),
    }
}

fn sync_record_field_name(field: SyncRecordField) -> &'static str {
    match field {
        SyncRecordField::Labels => "labels",
        SyncRecordField::SourceHost => "source_host",
        SyncRecordField::SourceApp => "source_app",
        SyncRecordField::Note => "note",
        SyncRecordField::Collection => "collection",
        SyncRecordField::CapturedAt => "captured_at",
        SyncRecordField::Sequence => "sequence",
        SyncRecordField::Name => "name",
        SyncRecordField::Text => "text",
        SyncRecordField::Image => "image",
        SyncRecordField::Files => "files",
        SyncRecordField::Body => "body",
    }
}

fn sync_record_field_reason(field: SyncRecordField) -> Message {
    match field {
        SyncRecordField::Labels => (
            "must be valid label JSON with a title string and tags string array",
            "必须是包含 title 字符串与 tags 字符串数组的有效标签 JSON",
        ),
        SyncRecordField::SourceHost => ("invalid host name", "主机名不合法"),
        SyncRecordField::SourceApp => (
            "source app name is empty, too long, or contains control characters",
            "来源应用名称为空、超长或包含控制字符",
        ),
        SyncRecordField::Note => (
            "note is too long, unnormalized, or contains invalid characters",
            "备注超长、未规范化或包含无效字符",
        ),
        SyncRecordField::Collection => (
            "collection ID is not a canonical UUID",
            "所属分类标识不是规范的 UUID",
        ),
        SyncRecordField::CapturedAt => ("invalid capture timestamp", "采集时间无效"),
        SyncRecordField::Sequence => ("sequence number is out of range", "顺序号超出有效范围"),
        SyncRecordField::Name => (
            "collection name is empty, too long, untrimmed, or contains control characters",
            "分类名称为空、超长、含首尾空白或控制字符",
        ),
        SyncRecordField::Text => (
            "text is empty, exceeds the size limit, or has unexpected binary data",
            "文本为空、超出大小限制或包含意外二进制数据",
        ),
        SyncRecordField::Image => (
            "image dimensions, pixel limit, or data length is invalid",
            "图片尺寸、像素上限或图像数据长度不匹配",
        ),
        SyncRecordField::Files => (
            "file reference paths, limits, or transfer ticket are invalid",
            "文件引用路径列表、大小或传输凭据无效",
        ),
        SyncRecordField::Body => (
            "record type, deletion state, and body structure do not match",
            "记录类型、删除标记与正文结构不匹配",
        ),
    }
}

pub fn sync_remote_partial(records: u32, partial: &uclip_core::SyncPartial) {
    let locale = current();
    match locale {
        Locale::English => eprintln!(
            "uclip: remote sync partially complete ({records} confirmed, {} skipped)",
            partial.skipped
        ),
        Locale::SimplifiedChinese => eprintln!(
            "uclip: 远端同步部分成功（已确认 {records} 条记录，跳过 {} 条）",
            partial.skipped
        ),
    }
    for issue in &partial.issues {
        let field = sync_record_field_name(issue.field);
        let reason = text(sync_record_field_reason(issue.field));
        eprintln!("  {} · {field} · {reason}", issue.id);
    }
    if !partial.issues.is_empty() && u64::from(partial.skipped) > partial.issues.len() as u64 {
        match locale {
            Locale::English => eprintln!(
                "  showing {} sample issues out of {} skipped",
                partial.issues.len(),
                partial.skipped
            ),
            Locale::SimplifiedChinese => eprintln!(
                "  仅展示 {} 条示例，共跳过 {} 条记录",
                partial.issues.len(),
                partial.skipped
            ),
        }
    }
}

fn localize_help(help: &str) -> String {
    // Clap generates these labels after the command's localized descriptions are set.
    messages::CLAP_HELP_TEXT
        .iter()
        .fold(help.to_owned(), |help, (english, chinese)| {
            help.replace(english, chinese)
        })
}

pub fn print_parse_error(error: &clap::Error) -> io::Result<()> {
    use messages::*;

    if current() == Locale::English || error.kind() == ErrorKind::DisplayVersion {
        return error.print();
    }

    let kind = error.kind();
    if matches!(
        kind,
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        use io::Write;
        let help = localize_help(&error.render().to_string());
        return if error.use_stderr() {
            io::stderr().lock().write_all(help.as_bytes())
        } else {
            io::stdout().lock().write_all(help.as_bytes())
        };
    }

    let message = match kind {
        ErrorKind::UnknownArgument => ARG_UNKNOWN,
        ErrorKind::InvalidSubcommand => SUBCOMMAND_UNKNOWN,
        ErrorKind::ArgumentConflict => ARG_CONFLICT,
        ErrorKind::MissingRequiredArgument => ARG_REQUIRED,
        ErrorKind::MissingSubcommand => SUBCOMMAND_REQUIRED,
        ErrorKind::TooFewValues | ErrorKind::TooManyValues | ErrorKind::WrongNumberOfValues => {
            ARG_COUNT
        }
        ErrorKind::NoEquals => ARG_EQUALS,
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => ARG_VALUE,
        _ => ARG_INVALID,
    };
    // Show declared options and accepted values without echoing rejected user input.
    use io::Write;
    let mut output = io::stderr().lock();
    write!(output, "{ERROR_LABEL}: {message}")?;
    if let Some(argument) = match kind {
        ErrorKind::UnknownArgument
        | ErrorKind::InvalidSubcommand
        | ErrorKind::MissingSubcommand => None,
        _ => error.get(ContextKind::InvalidArg),
    } {
        write!(output, ": {argument}")?;
    }
    writeln!(output)?;
    for context in [ContextKind::PriorArg, ContextKind::ValidValue] {
        if let Some(detail) = error.get(context) {
            writeln!(output, "  {detail}")?;
        }
    }
    if let Some(usage) = error.get(ContextKind::Usage) {
        writeln!(output, "\n{}", localize_help(&usage.to_string()))?;
    }
    writeln!(output, "\n{ARG_ERROR_HINT}")
}
