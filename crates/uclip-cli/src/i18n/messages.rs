pub type Message = (&'static str, &'static str);
pub const ABOUT: Message = (
    "UClip clipboard history and synchronization",
    "UClip 剪贴板历史和同步",
);
pub const LANGUAGE_OVERRIDE: Message = (
    "Set UCLIP_LANG to en, zh-CN, or system to choose the help and diagnostics language.",
    "将 UCLIP_LANG 设为 en、zh-CN 或 system，可选择帮助和诊断的语言。",
);
pub const REGEX: Message = (
    "Interpret the query as a regular expression.",
    "将搜索词视为正则表达式。",
);
pub const SYNC_REMOTE_LONG: Message = (
    concat!(
        "Read a synchronization configuration in JSON from stdin.\n\n",
        "WebDAV fields: kind (webdav), url (HTTPS), username, password, trustedCertificatePem (optional, one PEM certificate up to 8 KiB).\n",
        "SFTP fields: kind (sftp), host, port, directory (absolute), username, password, hostKey (SHA256 fingerprint).\n",
        "Google Drive fields: kind (google_drive), accessToken (optional if injected), proxyUrl (optional http://host:port; omit for direct).\n",
        "Google Drive (gwscli) fields: kind (google_drive_gwscli), folderPath (relative path in My Drive, e.g. UClip/Sync), proxyUrl (optional http://host:port; omit for direct).\n",
        "OneDrive fields: kind (one_drive), accessToken (optional if injected), proxyUrl (optional http://host:port; omit for direct).\n\n",
        "Cloud storage runs a connection and archive check before saving, stores API tokens in the system credential store, ",
        "and supports headless token injection via UCLIP_GOOGLE_DRIVE_TOKEN(_FILE), UCLIP_ONEDRIVE_TOKEN(_FILE), or UCLIP_SYNC_CLOUD_TOKEN(_FILE). ",
        "For google_drive_gwscli, sign in with gwscli auth login drive \"people get_user_profile\". ",
        "Use UCLIP_GWSCLI_BIN to override the official gwscli executable path. ",
        "To renew an expired API token, run 'uclip sync remote' again with a fresh token or update the injected token source.",
    ),
    concat!(
        "从标准输入读取 JSON 格式的同步配置。\n\n",
        "WebDAV 字段：kind（webdav）、url（HTTPS）、username、password、trustedCertificatePem（可选，单张 PEM 证书，最大 8 KiB）。\n",
        "SFTP 字段：kind（sftp）、host、port、directory（绝对路径）、username、password、hostKey（SHA256 指纹）。\n",
        "Google Drive 字段：kind（google_drive）、accessToken（已通过环境变量/文件注入时可省略）、proxyUrl（可选 http://host:port，省略为直连）。\n",
        "Google Drive (gwscli) 字段：kind（google_drive_gwscli）、folderPath（My Drive 相对路径，如 UClip/Sync）、proxyUrl（可选 http://host:port，省略为直连）。\n",
        "OneDrive 字段：kind（one_drive）、accessToken（已通过环境变量/文件注入时可省略）、proxyUrl（可选 http://host:port，省略为直连）。\n\n",
        "云盘配置会在提交前预检账号与归档，API 令牌写入系统凭据存储；无桌面环境可通过 ",
        "UCLIP_GOOGLE_DRIVE_TOKEN(_FILE)、UCLIP_ONEDRIVE_TOKEN(_FILE) 或 UCLIP_SYNC_CLOUD_TOKEN(_FILE) 显式注入。",
        "使用 google_drive_gwscli 前，请运行 gwscli auth login drive \"people get_user_profile\" 登录。",
        "可通过 UCLIP_GWSCLI_BIN 指定官方 gwscli 的可执行文件路径。",
        "API 令牌过期后重新执行 'uclip sync remote' 或更新注入来源即可续期。",
    ),
);
pub const CLIPBOARD_USAGE_FAILED: Message = (
    "clipboard written; usage could not be saved",
    "已写入剪贴板，但无法保存使用记录",
);
pub const RECORD_SAVED: Message = ("record saved", "记录已保存");
pub const SYNC_SETUP_REQUIRED: Message = (
    "configure a synchronization group first with 'uclip sync create' or 'uclip sync join'",
    "请先运行 'uclip sync create' 或 'uclip sync join' 配置同步组",
);
pub const SYNC_STARTED: Message = ("synchronization service started", "同步服务已启动");
pub const SYNC_REMOTE_QUEUED: Message = ("remote sync queued", "远端同步已排队");
pub const SYNC_REMOTE_CONNECTING: Message = ("connecting to remote storage", "正在连接远端存储");
pub const SYNC_REMOTE_CHECKING: Message = ("checking remote records", "正在检查远端记录");
pub const SYNC_REMOTE_DOWNLOADING: Message = ("downloading from remote storage", "正在从远端下载");
pub const SYNC_REMOTE_UPLOADING: Message = ("uploading to remote storage", "正在上传到远端");
pub const SYNC_REMOTE_FINALIZING: Message = ("finalizing remote sync", "正在完成远端同步");
pub const DATA_DIR: Message = (
    "Explicit UClip library directory (also supported via UCLIP_DATA_DIR).",
    "显式指定 UClip 数据库目录。也可使用 UCLIP_DATA_DIR。",
);
pub const DEV: Message = (
    "Use the library of npm run tauri:dev.",
    "使用 npm run tauri:dev 的数据库。",
);
pub const PORTABLE: Message = (
    "Use uclip-data beside this executable.",
    "使用可执行文件旁的 uclip-data。",
);
pub const GET: Message = (
    "Read a record by UUID or the newest record. Preview images in the terminal.",
    "按 UUID 读取记录，或读取最新记录。可在终端预览图片。",
);
pub const GET_IMAGES: Message = (
    "Images are written as PNG with --raw, in pipes, or when redirected. To override automatic preview detection in get and interactive, set UCLIP_IMAGE_PROTOCOL to kitty, iterm2, sixel, ansi, or plain.",
    "使用 --raw、管道或重定向时，图片输出为 PNG。get 和 interactive 默认自动选择预览方式。可将 UCLIP_IMAGE_PROTOCOL 设为 kitty、iterm2、sixel、ansi 或 plain。",
);
pub const LIST: Message = (
    "List active history in desktop order with positions and content modification times.",
    "按桌面版顺序列出活动历史，显示序号和内容修改时间。",
);
pub const SEARCH: Message = ("Search text in active history.", "在活动历史中搜索文本。");
pub const INTERACTIVE: Message = (
    "Browse, search, and copy from clipboard history in the terminal.",
    "在终端中浏览、搜索和复制剪贴板历史记录。",
);
pub const INTERACTIVE_KEYS: Message = (
    concat!(
        "uclip i browses and searches text, images, and files by default (--print-text lists text only).\n",
        "Start in Vi normal mode by default. Use --no-vi to type a search directly.\n",
        "j/k or ↑/↓ move/scroll, h/l, ←/→, or Ctrl+B/F page, Ctrl+U/D move half a page, gg/G or Home/End jump to ends.\n",
        "Results are numbered from 1. In Vi normal mode, NG or Ngg jumps to result N and Nj/Nk moves down/up N results. In preview, these keys move by line.\n",
        "/ starts a new search. i edits the query. Esc returns to the list and keeps the query.\n",
        "In search, Enter selects the match with Zsh integration or --print-text. Otherwise it returns to the list.\n",
        "v or Tab toggles preview, including images. yy or Enter copies, prints the UUID (--print-id), or prints text (--print-text).\n",
        "Esc cancels a pending count or g/y prefix, closes preview, clears the search, or quits when empty. q closes preview or quits.\n",
        "With --no-vi, type or paste directly in the list (←/→ move cursor, Ctrl+U clears, PgUp/PgDn page).\n",
        "Ctrl+R refreshes. Ctrl+C quits anytime. F1 opens scrollable key help (? also works in preview or Vi normal mode).\n",
        "Run source <(command uclip shell zsh) for Tab completion and editable text in the Zsh prompt. Images and files go to the clipboard. Use 'command uclip i' to copy text too."
    ),
    concat!(
        "uclip i 默认浏览和搜索文本、图片和文件（--print-text 仅限文本）。\n",
        "默认进入 Vi 普通模式。使用 --no-vi 可以直接输入搜索词。\n",
        "j/k 或 ↑/↓ 移动或滚动，h/l、←/→ 或 Ctrl+B/F 翻页，Ctrl+U/D 翻半页，gg/G 或 Home/End 跳到首尾。\n",
        "列表按当前结果从 1 开始连续编号。Vi 普通模式下，NG 或 Ngg 跳到第 N 条，Nj/Nk 下移或上移 N 条（全屏预览按行）。\n",
        "/ 开始新搜索，i 编辑当前搜索词。按 Esc 保留搜索词并返回列表。\n",
        "启用 Zsh 集成或使用 --print-text 时，Vi 搜索中按 Enter 直接选中并退出。其他情况下按 Enter 返回列表。\n",
        "v 或 Tab 切换预览，支持查看图片。yy 或 Enter 复制、输出 UUID（--print-id）或输出文本（--print-text）。\n",
        "Esc 依次取消数字前缀或等待中的 g/y、关闭预览、清空搜索词，搜索为空时退出。q 关闭预览或在列表中退出。\n",
        "使用 --no-vi 时在列表中直接输入或粘贴搜索词（←/→ 移动光标，Ctrl+U 清空，PgUp/PgDn 翻页）。\n",
        "Ctrl+R 刷新，Ctrl+C 随时退出，F1 在所有模式打开可滚动快捷键帮助（预览与 Vi 普通模式也支持 ?）。\n",
        "在 Zsh 中运行 source <(command uclip shell zsh) 启用 Tab 补全和文本回填。图片和文件复制到系统剪贴板。要复制文本，请运行 command uclip i。"
    ),
);
pub const INTERACTIVE_VI: Message = (
    "Use Vi normal mode (default).",
    "使用 Vi 普通模式（默认）。",
);
pub const INTERACTIVE_NO_VI: Message = (
    "Use direct search input instead of Vi normal mode.",
    "切换为直接输入搜索，关闭 Vi 普通模式。",
);
pub const VI_NORMAL: Message = ("Vi [NORMAL]", "Vi [普通]");
pub const VI_SEARCH: Message = ("Vi [SEARCH]", "Vi [搜索]");
pub const VI_PENDING_G: Message = ("g… (gg top, Esc cancel)", "g… (gg 顶部，Esc 取消)");
pub const VI_PENDING_COUNT: Message = (
    "G/gg jump, j/k move, Esc cancel",
    "G/gg 跳转，j/k 移动，Esc 取消",
);
pub const VI_PENDING_COUNT_G: Message = ("g jump, Esc cancel", "g 跳转，Esc 取消");
pub const VI_PENDING_Y_COPY: Message = ("y… (yy copy, Esc cancel)", "y… (yy 复制，Esc 取消)");
pub const VI_PENDING_Y_PRINT: Message = ("y… (yy ID, Esc cancel)", "y… (yy 输出 ID，Esc 取消)");
pub const VI_PENDING_Y_TEXT: Message = (
    "y… (yy select text, Esc cancel)",
    "y… (yy 选择文本，Esc 取消)",
);
pub const VI_SEARCH_HINT: Message = (
    "Enter/Esc List  ^U Clear  ^C Quit  F1 Help",
    "Enter/Esc 返回  ^U 清空  ^C 退出  F1 帮助",
);
pub const VI_SEARCH_TEXT_HINT: Message = (
    "Enter Select  Esc List  ^C Quit  F1 Help  ^U Clear",
    "Enter 选中  Esc 返回  ^C 退出  F1 帮助  ^U 清空",
);
pub const VI_COMPACT_COPY: Message = (
    "yy Copy  / Search  v Preview  q Quit  ? Help",
    "yy 复制  / 搜索  v 预览  q 退出  ? 帮助",
);
pub const VI_COMPACT_PRINT: Message = (
    "yy ID  / Search  v Preview  q Quit  ? Help",
    "yy 输出 ID  / 搜索  v 预览  q 退出  ? 帮助",
);
pub const VI_COMPACT_TEXT: Message = (
    "yy Text  / Search  v Preview  q Quit  ? Help",
    "yy 选文本  / 搜索  v 预览  q 退出  ? 帮助",
);
pub const VI_NORMAL_COPY: Message = (
    "yy/Enter Copy  v Preview  q Quit  ? Help  / Search  i Edit  j/k Move  h/l Page  gg/G Ends",
    "yy/Enter 复制  v 预览  q 退出  ? 帮助  / 搜索  i 编辑  j/k 移动  h/l 翻页  gg/G 首尾",
);
pub const VI_NORMAL_PRINT: Message = (
    "yy/Enter ID  v Preview  q Quit  ? Help  / Search  i Edit  j/k Move  h/l Page  gg/G Ends",
    "yy/Enter 输出 ID  v 预览  q 退出  ? 帮助  / 搜索  i 编辑  j/k 移动  h/l 翻页  gg/G 首尾",
);
pub const VI_NORMAL_TEXT: Message = (
    "yy/Enter Text  v Preview  q Quit  ? Help  / Search  i Edit  j/k Move  h/l Page  gg/G Ends",
    "yy/Enter 选文本  v 预览  q 退出  ? 帮助  / 搜索  i 编辑  j/k 移动  h/l 翻页  gg/G 首尾",
);
pub const VI_PREVIEW_COPY: Message = (
    "yy/Enter Copy  q/Esc Back  ^C Quit  ? Help  v List  j/k Scroll  h/l Page  gg/G Ends",
    "yy/Enter 复制  q/Esc 返回  ^C 退出  ? 帮助  v 列表  j/k 滚动  h/l 翻页  gg/G 首尾",
);
pub const VI_PREVIEW_PRINT: Message = (
    "yy/Enter ID  q/Esc Back  ^C Quit  ? Help  v List  j/k Scroll  h/l Page  gg/G Ends",
    "yy/Enter 输出 ID  q 返回  ^C 退出  ? 帮助  Esc/v 列表  j/k 滚动  h/l 翻页  gg/G 首尾",
);
pub const VI_PREVIEW_TEXT: Message = (
    "yy/Enter Text  q/Esc Back  ^C Quit  ? Help  v List  j/k Scroll  h/l Page  gg/G Ends",
    "yy/Enter 选文本  q 返回  ^C 退出  ? 帮助  Esc/v 列表  j/k 滚动  h/l 翻页  gg/G 首尾",
);
pub const INTERACTIVE_QUERY: Message = ("Optional initial search query.", "可选的初始搜索词。");
pub const PRINT_ID: Message = (
    "Print the selected record UUID to stdout instead of copying.",
    "仅将所选记录的 UUID 输出到标准输出，不写入剪贴板。",
);
pub const PRINT_TEXT: Message = (
    "List text records only and print the selected text to redirected stdout without copying.",
    "仅列出文本记录，将所选完整文本原样输出到已重定向的标准输出，不写入剪贴板。",
);
pub const INTERACTIVE_TTY_REQUIRED: Message = (
    "interactive mode requires stdin and stderr to be terminals",
    "交互模式要求标准输入和标准错误均为终端",
);
pub const INTERACTIVE_PRINT_TEXT_REDIRECT_REQUIRED: Message = (
    "--print-text requires stdout to be redirected",
    "--print-text 要求标准输出已重定向",
);
pub const INTERACTIVE_PROMPT: Message = ("Search", "搜索");
pub const INTERACTIVE_REGEX_TAG: Message = ("[regex]", "[正则]");
pub const INTERACTIVE_PIN_TAG: Message = ("[PIN] ", "[置顶] ");
pub const INTERACTIVE_KIND_TEXT: Message = ("text", "文本");
pub const INTERACTIVE_KIND_IMAGE: Message = ("image", "图片");
pub const INTERACTIVE_KIND_FILES: Message = ("files", "文件");
pub const INTERACTIVE_EMPTY: Message = (
    "No matching records. Edit the query or press Ctrl+U to clear.",
    "没有匹配的记录。可继续编辑搜索词，或按 Ctrl+U 清空。",
);
pub const VI_EMPTY: Message = (
    "No matches. Press / to search, i to edit, or Esc to clear.",
    "没有匹配的记录。按 / 重新搜索，i 编辑，或 Esc 清空。",
);
pub const INTERACTIVE_INVALID_REGEX: Message = (
    "Invalid regular expression. Edit the query to continue.",
    "正则表达式无效，请修改搜索词继续。",
);
pub const INTERACTIVE_INVALID_QUERY: Message = (
    "Search term too long. Shorten it to continue.",
    "搜索词过长，请缩短后继续。",
);
pub const INTERACTIVE_QUERY_TIMEOUT: Message = (
    "Search timed out. Narrow or simplify the query.",
    "搜索超时，请缩小范围或简化搜索词。",
);
pub const INTERACTIVE_CONFLICT_REFRESHED: Message = (
    "History changed. Check and confirm again.",
    "历史已更新，请检查选中项后再次确认。",
);
pub const INTERACTIVE_SELECTION_LOST: Message = (
    "Selection lost. Use ↑/↓ to select again.",
    "原记录已不在结果中，请按 ↑/↓ 重新选择。",
);
pub const INTERACTIVE_REFRESHED: Message = ("History refreshed.", "历史已刷新。");
pub const INTERACTIVE_DETAIL_TITLE: Message = ("Detail", "详情");
pub const INTERACTIVE_DETAIL_NOTE: Message = ("Note", "备注");
pub const INTERACTIVE_SMALL: Message = ("Resize or press Ctrl+C", "请放大窗口或按 Ctrl+C 退出");
pub const INTERACTIVE_DETAIL_TRUNCATED: Message = (
    "… Preview truncated. Enter selects the full record.",
    "… 预览已截断，按 Enter 可选择完整记录。",
);
pub const INTERACTIVE_HINTS_LIST_COPY: Message = (
    "Enter Copy  Tab Preview  ^C Quit  F1 Help  ↑↓ Move  PgUp/Dn Page  ^U Clear  ^R Refresh",
    "Enter 复制  Tab 预览  ^C 退出  F1 帮助  ↑↓ 移动  PgUp/Dn 翻页  ^U 清空  ^R 刷新",
);
pub const INTERACTIVE_HINTS_LIST_PRINT: Message = (
    "Enter ID  Tab Preview  ^C Quit  F1 Help  ↑↓ Move  PgUp/Dn Page  ^U Clear  ^R Refresh",
    "Enter 输出 ID  Tab 预览  ^C 退出  F1 帮助  ↑↓ 移动  PgUp/Dn 翻页  ^U 清空  ^R 刷新",
);
pub const INTERACTIVE_HINTS_LIST_TEXT: Message = (
    "Enter Text  Tab Preview  ^C Quit  F1 Help  ↑↓ Move  PgUp/Dn Page  ^U Clear  ^R Refresh",
    "Enter 选文本  Tab 预览  ^C 退出  F1 帮助  ↑↓ 移动  PgUp/Dn 翻页  ^U 清空  ^R 刷新",
);
pub const INTERACTIVE_HINTS_DETAIL_COPY: Message = (
    "Enter Copy  Esc Back  ^C Quit  ? Help  Tab List  ↑↓ Scroll  PgUp/Dn Page  Home/End Ends",
    "Enter 复制  Esc 返回  ^C 退出  ? 帮助  Tab 列表  ↑↓ 滚动  PgUp/Dn 翻页  Home/End 首尾",
);
pub const INTERACTIVE_HINTS_DETAIL_PRINT: Message = (
    "Enter ID  Esc Back  ^C Quit  ? Help  Tab List  ↑↓ Scroll  PgUp/Dn Page  Home/End Ends",
    "Enter 输出 ID  Esc 返回  ^C 退出  ? 帮助  Tab 列表  ↑↓ 滚动  PgUp/Dn 翻页  Home/End 首尾",
);
pub const INTERACTIVE_HINTS_DETAIL_TEXT: Message = (
    "Enter Text  Esc Back  ^C Quit  ? Help  Tab List  ↑↓ Scroll  PgUp/Dn Page  Home/End Ends",
    "Enter 选文本  Esc 返回  ^C 退出  ? 帮助  Tab 列表  ↑↓ 滚动  PgUp/Dn 翻页  Home/End 首尾",
);
pub const INTERACTIVE_HELP_TITLE_DIRECT: Message =
    ("Shortcuts · Direct input", "快捷键 · 直接输入");
pub const INTERACTIVE_HELP_TITLE_VI: Message = ("Shortcuts · Vi", "快捷键 · Vi 模式");
pub const INTERACTIVE_HELP_STATUS: Message = ("Help", "帮助");
pub const INTERACTIVE_HELP_HINT: Message = (
    "Esc/?/F1/q Close  ↑↓ Scroll  ^C Quit  PgUp/Dn Page",
    "Esc/?/F1/q 关闭  ↑↓ 滚动  ^C 退出  PgUp/Dn 翻页",
);
pub const HELP_COPY: Message = ("Copy and exit", "复制并退出");
pub const HELP_PRINT: Message = ("Print UUID and exit", "输出 UUID 并退出");
pub const HELP_PRINT_TEXT: Message = ("Select text and exit", "选择文本并退出");
pub const HELP_SHELL_PROMPT: Message = (
    "Insert text into prompt, or copy image/files",
    "回填文本到提示符，复制图片和文件",
);
pub const HELP_KEEP_QUERY: Message = ("Keep query and return", "保留搜索词并返回列表");
pub const HELP_DIRECT: &[(&str, Message)] = &[
    ("Tab", ("Toggle preview", "切换预览")),
    ("↑/↓", ("Select or scroll", "选择或滚动")),
    ("PgUp/PgDn", ("Previous / next page", "上一页 / 下一页")),
    ("Home/End", ("First / last", "跳到首尾")),
    ("Esc", ("Back, clear, then quit", "返回、清空搜索、退出")),
    ("?", ("Help in preview", "预览中打开帮助")),
    ("", ("Search in the list", "列表中直接输入搜索词")),
];
pub const HELP_VI: &[(&str, Message)] = &[
    ("/", ("New search", "清空旧词，开始新搜索")),
    ("i", ("Edit query", "编辑当前搜索词")),
    ("v, Tab", ("Toggle preview", "切换预览")),
    ("j/k, ↑/↓", ("Select or scroll", "选择或滚动")),
    ("h/l, ←/→", ("Previous / next page", "上一页 / 下一页")),
    ("Ctrl+B/F", ("Same as PgUp/PgDn", "同 PgUp/PgDn")),
    ("Ctrl+U/D", ("Half page up / down", "上翻 / 下翻半页")),
    ("gg/G, Home/End", ("First / last", "跳到首尾")),
    (
        "NG, Ngg",
        (
            "Jump to result N (from 1) or preview line N",
            "跳到第 N 条（从 1 开始）或预览第 N 行",
        ),
    ),
    (
        "Nj/Nk",
        (
            "Move down / up N (lines in preview)",
            "下移 / 上移 N 条（全屏预览按行）",
        ),
    ),
    ("q", ("Close preview or quit", "关闭预览或退出列表")),
    ("Esc", ("Cancel count or g/y", "优先取消数字前缀或 g/y")),
    ("Esc", ("Back, clear, then quit", "返回、清空搜索、退出")),
    ("?", ("Show help", "打开帮助")),
    ("", ("While searching", "搜索中")),
    ("Esc", HELP_KEEP_QUERY),
    ("Tab", ("Preview selection", "预览选中项")),
];
pub const HELP_EDIT: &[(&str, Message)] = &[
    ("←/→", ("Move cursor", "移动光标")),
    ("Backspace/Del", ("Delete character", "删除字符")),
    ("Ctrl+U", ("Clear search", "清空搜索词")),
    ("", ("General", "通用")),
    ("Ctrl+R", ("Refresh history", "刷新历史")),
    ("F1", ("Toggle help", "切换帮助")),
    ("Ctrl+C", ("Quit at any time", "随时退出")),
];
pub const COPY: Message = ("Write to the system clipboard.", "写入系统剪贴板。");
pub const SAVE: Message = (
    "Save text, an image, or explicit file references.",
    "保存文本、图片或显式指定的文件引用。",
);
pub const DELETE: Message = ("Move a record to Trash.", "将记录移入回收站。");
pub const DELETE_ID: Message = ("UUID of the record to delete.", "要删除的记录 UUID。");
pub const IMPORT: Message = (
    "Preview or import a history archive into a standalone library.",
    "预演或向未加入同步组的库导入历史归档。",
);
pub const EXPORT: Message = (
    "Export history, collections, and Trash as a JSON Lines archive.",
    "将历史、分类和回收站导出为 JSON Lines 归档。",
);
pub const ARCHIVE_INPUT: Message = (
    "Read the archive from a file. Defaults to stdin.",
    "从文件读取归档。默认从标准输入读取。",
);
pub const ARCHIVE_OUTPUT: Message = (
    "Write to a new file. Defaults to stdout.",
    "写入新文件。默认写入标准输出。",
);
pub const IMPORT_APPLY: Message = (
    "Commit the import after backing up the library. Defaults to preview.",
    "备份库后提交导入。默认为预演。",
);
pub const IMPORT_SKIP_INVALID: Message = (
    "Report and skip records whose payload cannot be imported.",
    "报告并跳过无法导入内容的记录。",
);
pub const ARCHIVE_SKIPPED: Message = ("skipped", "已跳过");
pub const COMPLETION: Message = ("Generate shell completions.", "生成 Shell 补全脚本。");
pub const SHELL_INTEGRATION: Message = (
    "Generate shell integration for Tab completion and prompt insertion.",
    "输出 Shell 集成脚本，启用 Tab 补全和文本回填。",
);
pub const SHELL_INTEGRATION_TARGET: Message = (
    "Shell to generate integration for.",
    "要生成集成脚本的 Shell。",
);
pub const SHELL_INTEGRATION_HELP: Message = (
    concat!(
        "Run source <(command uclip shell zsh) in Zsh or add it to ~/.zshrc.\n",
        "Press Tab to complete subcommands and options, for example 'uclip i --no-v'.\n",
        "In 'uclip i', select text to edit it at the prompt. Press Enter again to run it. Images and files are copied to the system clipboard.\n",
        "Run 'command uclip i' to copy text to the system clipboard as well."
    ),
    concat!(
        "在 Zsh 中运行 source <(command uclip shell zsh) 即可启用。写入 ~/.zshrc 可让新终端自动启用。\n",
        "在命令行按 Tab 补全子命令和参数，例如输入 uclip i --no-v 后按 Tab。\n",
        "在 uclip i 中选中文本会回填到命令行供编辑，再次按回车才会执行。选中图片或文件会复制到系统剪贴板。\n",
        "运行 command uclip i 可让文本也复制到系统剪贴板。"
    ),
);
pub const SYNC: Message = ("Configure a synchronization group.", "配置同步组。");
pub const SERVE: Message = (
    "Run encrypted synchronization without a desktop.",
    "无需桌面环境即可运行加密同步。",
);
pub const RECORD_ID: Message = (
    "Record UUID or latest. Defaults to the first record in the selected scope.",
    "记录 UUID 或 latest。默认使用当前范围内的第一条记录。",
);
pub const POSITION: Message = (
    "One-based position in desktop list order.",
    "桌面列表中的位置，从 1 开始。",
);
pub const INDEX: Message = (
    "Zero-based position in desktop list order.",
    "桌面列表中的索引，从 0 开始。",
);
pub const SELECT_COLLECTION: Message = (
    "Select an active collection by name or UUID.",
    "按名称或 UUID 选择一个活动分类。",
);
pub const GET_COPY: Message = (
    "Also write the record to the system clipboard.",
    "同时将记录写入系统剪贴板。",
);
pub const RAW: Message = (
    "Output original bytes without terminal escaping or an added newline.",
    "输出原始字节，保留控制字符且不追加换行。",
);
pub const LIMIT: Message = ("Maximum records to return.", "最多返回的记录数。");
pub const JSON: Message = ("Output one JSON history page.", "以 JSON 输出一页历史。");
pub const FULL: Message = (
    "Output JSON Lines with full content. Images are base64 PNG.",
    "逐行输出包含完整内容的 JSON。图片采用 Base64 编码的 PNG。",
);
pub const TEXT: Message = (
    "Literal text. With no source, read UTF-8 text from stdin.",
    "直接提供文本。未指定来源时，从标准输入读取 UTF-8 文本。",
);
pub const FILE: Message = (
    "Read UTF-8 text from a file, or - for stdin.",
    "从文件读取 UTF-8 文本。使用 - 从标准输入读取。",
);
pub const IMAGE: Message = (
    "Read an image from a file, or - for stdin.",
    "从文件读取图片。使用 - 从标准输入读取。",
);
pub const REFERENCE: Message = (
    "Reference a file or directory without reading its contents. Repeat to add more paths.",
    "引用文件或目录，不读取其内容。重复此选项可添加多个路径。",
);
pub const SAVE_COLLECTION: Message = (
    "Save into an existing collection by name or UUID.",
    "按名称或 UUID 指定要保存到的现有分类。",
);
pub const SAVE_COPY: Message = ("Also copy the saved content.", "同时复制已保存的内容。");
pub const COPY_ID: Message = ("Copy an existing record by UUID.", "按 UUID 复制现有记录。");
pub const COPY_SAVE: Message = (
    "Save the input to history as well.",
    "同时将输入保存到历史。",
);
pub const SYNC_CREATE: Message = (
    "Create a new group with LAN discovery enabled.",
    "创建一个启用局域网发现的新同步组。",
);
pub const SYNC_JOIN: Message = (
    "Join an existing group using a pairing code read from stdin.",
    "从标准输入读取配对码并加入现有同步组。",
);
pub const SYNC_FROM_NOW: Message = (
    "Keep existing clipboard records on this device and sync new records.",
    "将已有剪贴板记录保留在本机，只同步新记录。",
);
pub const SYNC_CODE: Message = (
    "Print the pairing code to stdout for deliberate sharing.",
    "将配对码写到标准输出，以便手动分享。",
);
pub const SYNC_STATUS: Message = (
    "Print the saved configuration without credentials.",
    "输出已保存的配置，省略凭据。",
);
pub const SYNC_LAN: Message = (
    "Enable or disable LAN discovery and synchronization.",
    "开启或关闭局域网发现和同步。",
);
pub const SYNC_REMOTE: Message = (
    "Read a WebDAV, SFTP, Google Drive, or OneDrive configuration in JSON from stdin.",
    "从标准输入读取 JSON 格式的 WebDAV、SFTP、Google Drive 或 OneDrive 配置。",
);
pub const SYNC_CLEAR_REMOTE: Message = (
    "Disable remote storage synchronization.",
    "关闭远端存储同步。",
);

pub const QUERY: Message = ("Text to search for.", "要搜索的文本。");
pub const SHELL: Message = (
    "Shell to generate completions for.",
    "要生成补全脚本的 Shell。",
);
pub const LAN_ENABLED: Message = (
    "Whether LAN synchronization is enabled.",
    "是否开启局域网同步。",
);

pub const CLAP_HELP_TEXT: &[Message] = &[
    ("Usage:", "用法："),
    ("Commands:", "命令："),
    ("Arguments:", "参数："),
    ("Options:", "选项："),
    ("[OPTIONS]", "[选项]"),
    ("<COMMAND>", "<命令>"),
    ("[COMMAND]", "[命令]"),
    (
        "Print help (see more with '--help')",
        "显示帮助（用 --help 查看完整帮助）",
    ),
    (
        "Print help (see a summary with '-h')",
        "显示帮助（用 -h 查看摘要）",
    ),
    ("Print help for the subcommand(s)", "显示指定子命令的帮助"),
    ("Print help", "显示帮助"),
    ("Print version", "显示版本"),
    (
        "Print this message or the help of the given subcommand(s)",
        "显示此帮助或指定子命令的帮助",
    ),
    ("[possible values: ", "[可选值："),
    ("[aliases: ", "[别名："),
    ("[alias: ", "[别名："),
];

pub const ARG_ERROR_HINT: &str = "使用 --help 查看用法。";
pub const ARG_UNKNOWN: &str = "无法识别此参数";
pub const SUBCOMMAND_UNKNOWN: &str = "无法识别此子命令";
pub const ARG_CONFLICT: &str = "这些参数不能一起使用";
pub const ARG_REQUIRED: &str = "缺少必填参数";
pub const SUBCOMMAND_REQUIRED: &str = "缺少子命令";
pub const ARG_COUNT: &str = "参数值数量有误";
pub const ARG_EQUALS: &str = "请用等号连接选项和参数值";
pub const ARG_VALUE: &str = "参数值无效";
pub const ARG_INVALID: &str = "无法解析命令行参数";
pub const ERROR_LABEL: &str = "错误";
pub const DATA_NOT_FOUND: &str = "找不到请求的记录、文件或 UClip 数据库。";
pub const SERVICE_UNAVAILABLE: &str = "本地服务不可用，请重试。";

pub const SYNC_OFF: &str = "关闭";
pub const SYNC_DISCOVERING: &str = "正在发现设备";
pub const SYNC_HOST: &str = "主机";
pub const SYNC_CLIENT: &str = "客户端";
pub const SYNC_NO_ERROR: &str = "无";
pub const SYNC_ROLE_LABEL: &str = "局域网";
pub const SYNC_PEERS_LABEL: &str = "对等设备数";
pub const SYNC_LAN_ERROR_LABEL: &str = "局域网错误";
pub const SYNC_REMOTE_ERROR_LABEL: &str = "远端错误";
