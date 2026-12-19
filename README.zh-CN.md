<div align="center">

<img src="assets/app-icon.svg" width="96" height="96" alt="UClip" />

<h1>UClip</h1>

<p><strong>安静克制的本地优先剪贴板管理器，支持端到端加密跨设备同步。</strong></p>

<p>
  <a href="https://github.com/UClipbot/UClip/releases">
    <img src="https://img.shields.io/github/v/release/UClipbot/UClip?include_prereleases&style=flat-square&label=release&color=0f766e" alt="最新版本" />
  </a>
  <img src="https://img.shields.io/badge/platforms-Linux%20%C2%B7%20Windows%20%C2%B7%20macOS-172226?style=flat-square" alt="支持平台" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%C2%B7%20Tauri%20%C2%B7%20SQLite-1e2f36?style=flat-square" alt="技术栈" />
  <img src="https://img.shields.io/badge/UI-English%20%C2%B7%20%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87-115e59?style=flat-square" alt="界面语言" />
</p>

<p>
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p>
  <a href="#核心特性">核心特性</a> ·
  <a href="#下载与平台支持">下载安装</a> ·
  <a href="#快速上手">快速上手</a> ·
  <a href="#加密同步">加密同步</a> ·
  <a href="#命令行与无桌面同步">命令行 CLI</a> ·
  <a href="#备份与迁移">备份迁移</a> ·
  <a href="#开发与打包">开发构建</a>
</p>

</div>

---

UClip 将你复制过的内容保存在本机 SQLite 数据库中，让你无需离开键盘即可快速搜索、预览、整理并再次粘贴。数据默认完全留在本地，按需开启局域网或自选存储的端到端加密同步。

## 核心特性

### 本地优先与高效整理
- **完整剪贴板历史**：持久化保存文字、图片以及文件或文件夹引用，重启后随时找回。
- **大容量与精细采集控制**：随时暂停或恢复采集，自定义排除规则；各分类与未分类历史独立计数，每个标签页默认最多保留 **30,000** 条本地记录。
- **快速检索与筛选**：按内容和类型瞬时筛选，支持正则表达式搜索。
- **结构化管理**：支持**分类整理**（新建、重命名、移动、复制）、**置顶与去重**、**手工新建常用片段**，以及**回收站**（恢复、单独永久删除、清空）。

### 键盘优先的桌面工作流
- **可搜索的快捷面板（Quick Paste）**：随时呼出轻量面板，支持按需打开搜索框或按 <kbd>1</kbd>–<kbd>9</kbd> 直接回粘近期条目。
- **不抢焦点的悬停预览**：在条目上悬停 1.5 秒，在独立可调大小的浮窗中查看文本、图片、文件引用及最新采集/保存时间；点击浮窗继续阅读，按 <kbd>Esc</kbd> 关闭。
- **图片贴图置顶桌面**：支持在完整预览、悬停预览及快捷面板中将图片固定为桌面悬浮参考窗口。
- **精致克制的桌面集成**：自定义全局与窗口快捷键、系统托盘常驻、窗口始终置顶与固定不隐藏、登录自启、深浅苔序主题，macOS 与 Linux 主窗口可选系统标题栏。
- **双语界面**：内置简体中文与 English，默认跟随系统语言（**设置 → 外观 → 语言**）。

### 端到端加密跨设备同步
- **零账号局域网同步**：IPv4 局域网自动发现，通过一次性 8 位配对码安全组网。
- **可选服务器与云盘存储**：通过 **WebDAV**、**SFTP**、**Google Drive** 或 **OneDrive** 保存加密归档，设备错峰在线也能同步。
- **跨设备文件传输**支持通过局域网直接粘贴文件或文件夹（单次上限 **256 MiB**），也可手动上传小文件的加密副本，供其他设备稍后下载（单条记录合计上限 **10 MiB**）。

### 内置 CLI 与无桌面节点
- **随包附带 `uclip` 命令**：支持管道读写、JSON Lines 检索与备份迁移、Shell 补全。
- **无桌面常驻同步**：通过 `uclip serve` 在服务器或无显示服务的终端上运行加密同步节点。

## 下载与平台支持

前往 [**GitHub Releases**](https://github.com/UClipbot/UClip/releases) 下载预览版。各平台的发布包均内置 `uclip` 命令行工具，可用 `SHA256SUMS.txt` 校验下载文件。

| 平台 | 发布包格式 | 当前状态 |
| --- | --- | --- |
| **Linux X11** | `.deb`、`AppImage`、`.rpm`、`.tar.gz` | 已在 Linux Mint 22 完成原生验证，支持采集与自动回粘 |
| **Linux Wayland** | `.deb`、`AppImage`、`.rpm`、`.tar.gz` | KWin 和 Sway 已验证自动采集、系统写回及 GTK 文本回粘。Weston 已验证前台手动导入与写回。[查看桌面要求](#wayland) |
| **Windows** | NSIS 安装程序（`.exe`） | 已有适配代码，原生验收测试待完成 |
| **macOS** | Apple Silicon（`.dmg`） | 已有适配代码，原生验收测试待完成 |

Linux 用户可以用系统包管理器安装 `.deb` 或 `.rpm`。使用 AppImage 时，先运行 `chmod +x UClip_*.AppImage` 添加执行权限，再打开文件。使用 `.tar.gz` 时，解压后进入解压目录，运行 `./uclip-desktop`。压缩包中的桌面程序需要系统提供 GTK 3、WebKitGTK 4.1、AppIndicator、D-Bus 和兼容的 `glibc`。

> [!NOTE]
> UClip 仍在积极开发中。归档导入或从 Cliporax 迁移请参阅[备份与迁移](#备份与迁移)。

## 快速上手

1. **启动 UClip** — 应用启动后自动监听剪贴板；可在**设置 → 采集**中暂停或恢复（重启后保持状态）。
2. **正常复制** — 在其他应用复制的文字、图片或文件引用会自动进入历史列表。
3. **快捷键唤起** — 在目标应用按下主窗口全局快捷键（Linux X11 默认为 <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd>）。
4. **一键回粘** — 双击记录，或选中记录后按 <kbd>Enter</kbd>，即可粘贴回原应用。macOS 用户请在「系统设置 → 隐私与安全性 → 辅助功能」中允许 UClip。自动回粘不可用时，会自动复制到剪贴板供手动粘贴。

### Wayland

- **采集和复制**　UClip 按协议选择后端。支持 `ext-data-control` 或 `wlr-data-control` 时，能在后台采集文本、图片和本地文件引用，也支持 `uclip copy`。缺少这两种协议时，切回主窗口点「导入剪贴板」，或选中历史记录按 **Ctrl+C** 写回。暂停采集后不能导入。
- **唤起**　桌面支持 GlobalShortcuts 门户时，按系统提示确认快捷键。实际组合键以系统设置为准。没有门户时，先启动 UClip，再在桌面快捷键设置中绑定 `uclip-desktop` 唤起主窗口，或绑定 `uclip-desktop --quick-paste` 打开快捷面板。可使用可执行文件的完整路径。
- **回粘**　在支持后台采集的桌面，从兼容 AT-SPI 的文本输入框唤起 UClip。只有原输入框重新获得焦点且没有选中文本时，UClip 才请求文本粘贴。图片、文件、密码框或无法确认目标时，请在目标应用中手动粘贴。

### 常用快捷键

| 操作 | 默认快捷键 |
| --- | --- |
| 回粘单条所选记录（不可用时复制） | <kbd>Enter</kbd> |
| 复制所选记录 | <kbd>Ctrl</kbd>+<kbd>C</kbd> / <kbd>⌘</kbd>+<kbd>C</kbd> |
| 查看完整内容 | <kbd>Space</kbd> |
| 显示或隐藏搜索与筛选 | <kbd>Ctrl</kbd>+<kbd>F</kbd> / <kbd>⌘</kbd>+<kbd>F</kbd> |
| 打开设置 | <kbd>Ctrl</kbd>+<kbd>,</kbd> / <kbd>⌘</kbd>+<kbd>,</kbd> |
| 删除所选记录 | <kbd>Delete</kbd> |
| 返回、清空搜索或隐藏窗口 | <kbd>Esc</kbd> |

### 使用说明
- **快捷面板**：在 **设置 → 快捷键** 的「全局快捷键」分组里配置主窗口和快捷面板的快捷键，在同页的「窗口内快捷键」分组里调整搜索、回粘和导航等按键。打开快捷面板后，按 **1–9** 选择近期条目（可在「设置 → 桌面 → 快捷面板显示条目数」设置 3–9 条，默认 5 条）。使用主窗口快捷键可展开面板。再次按完整的面板快捷键会保持面板打开。快捷键以字母等非数字键结尾时，松开后单独按一次末键可展开。拖动面板的左右边缘可以调节并保存宽度，高度始终按内容自适应。搜索框默认隐藏。点击搜索按钮或按 **Ctrl+F** 可显示或隐藏搜索框，macOS 上也可用 **⌘F**。在搜索框中按 **Enter** 粘贴第一条匹配结果，按 **Ctrl+1–9** 粘贴对应编号的结果；如与全局快捷键冲突，可直接按 **↓** 移到列表，再按 **1–9**。将焦点移到图片条目后按 **Shift+Enter**，可将图片贴到桌面。在 macOS 上或已开启 Vi 模式时，焦点离开搜索框后，也可按 **Shift+1–9** 直接贴出对应编号的图片。在「设置 → 桌面」可开启「在快捷面板中显示置顶条目」。
- **Vi 模式**：在 **设置 → 快捷键 → 窗口内快捷键** 中开启 **历史列表 Vi 模式**，主历史列表和快捷面板都会启用。**j**/**k** 上下移动，**gg**/**G** 跳到首条或末条，**/** 聚焦搜索，**Esc** 返回列表并保留搜索词。**yy** 复制，**p** 回粘，**i** 在主窗口打开记录编辑器。在主历史列表中，**dd** 将单条已选记录移入回收站。快捷面板的唤起键尾键与 Vi 键冲突时，用主窗口快捷键展开面板。
- **右键菜单**：右键点击记录可查看完整内容、置顶、移入分类或删除。
- **文件引用**：文件记录保存的是原路径引用，使用时原文件需仍然存在。
- **搜索栏显隐**：搜索与筛选默认显示，可在**设置 → 外观**中关闭。
- **单实例运行**：再次启动会唤回已有窗口；`npm run tauri:dev` 启动的开发版可与正式安装版同时运行。Linux 下单实例检测依赖会话 D-Bus。

### 历史列表外观

在 **设置 → 外观 → 历史列表** 中，可以分别开关来源应用图标、条目序号和文本行数。行数按完整正文计算。应用图标从本机系统读取，找不到图标时保留来源名称。

在「悬停插件按钮」中选择最多三个已启用的插件。将鼠标移到条目上或用键盘聚焦后，右侧会浮出兼容的插件按钮。点击才运行，支持多个处理方式的内置工具会先打开选择窗口。多选时使用右键菜单进行批量操作。

### AI 助手

在桌面版 **设置 → AI** 中选择接入方式。新配置默认选中 Codex，AI 默认关闭。

- **本机 CLI** 复用已安装工具的登录。先在终端运行 `codex login`、`claude auth login` 或 `agy acp --login`，或通过 WorkBuddy（`codebuddy` / `cbc`）登录。选择对应工具即可，无需在 UClip 填写 API Key。模型留空使用 CLI 默认模型。本机登录的 CLI 仍可能将请求发送到云端或保留会话。
  - 路径留空时，UClip 先查找 `PATH`，再检查常见安装目录。在 Linux 和 macOS 上，即使从桌面启动时没有加载 nvm，也会检查 `NVM_DIR` 和 `~/.nvm` 下安装的各个 Node.js 版本。要固定使用某个版本，可填写可执行文件的绝对路径。
- **API** 支持 OpenAI 兼容的 Chat Completions 服务和本机 Ollama。填写服务地址和支持工具调用的模型名。OpenAI 兼容服务还需要 API Key，密钥仅保存在当前进程内。重启应用、更换地址、关闭 AI 或改用其他连接后需要重新输入。

测试连接只发送示例文本。勾选「启用 AI 助手」并保存后，主窗口才会显示机器人。关闭并保存会退出助手。试着问「UClip 是什么工具，你能调用哪些接口？」助手可请求本机搜索（`search_history`）和移入回收站的预览（`trash_history`）。

点击主窗口底栏放大镜旁的机器人，窗口会向右扩展，给助手留出空间。屏幕边缘空间不足时会调整位置，关闭助手后收回扩展宽度。按 **Enter** 提交，**Shift+Enter** 换行。右侧保留本次打开助手期间的提问和回复，左侧列表显示本机匹配的记录或待确认的删除预览。按 **Esc** 退出助手并恢复原来的搜索。

- **回答追问**。试试「帮我改写这段话，先让我选择语气」。AI 通过 `ask_user` 提问时，点击选项，或选「其他」填写自己的答案。没有选项时可直接输入。答完后点「提交答案」继续，也可以点「跳过」结束追问。提交时会把原始请求、附加的文本和本次任务的追问与答案一起发给模型。另起问题不会带上这些问答。
- **处理文本**。单选一条文本，点击「附加当前文本」，再输入「翻译成英文」。模型会收到问题和所附记录的完整正文。左侧列表顶部会临时显示处理结果，原记录保持不变。你可以复制回复，或点击「另存为新记录」写入历史。另存的记录遵循普通历史的同步设置。
- **查找历史**。可以说「找昨天从 Firefox 复制的图片」「找 Base64 编码的条目」或「找备注里有邮箱地址的记录」。UClip 在本机识别疑似 Base64 文本和 JSON 对象或数组。其他特征可以由 AI 写成正则表达式，匹配正文、文件路径或备注。搜索还可以组合类型、来源应用、分类、置顶状态和本机日期。匹配结果留在本机。左侧结果和主列表使用相同的右键菜单、多选和快捷键。置顶、编辑或删除后，结果会在本机刷新。
- **按条件删除**。可以说「删除内容中含有『临时』的文本」。关键词默认匹配正文或文件路径，也可以指定只查备注或同时查两者。核对实际筛选条件和条目后，点击确认才会移入回收站。每次最多 100 条，置顶项受保护。历史变更或预览超过五分钟后需要重新查询。

普通采集和搜索不会调用模型。请先确认所选服务可信，再提交问题或附加文本。

### 翻译

先在 **设置 → AI** 配置并启用本机 CLI 或 API。翻译由桌面端提供，无需安装插件。

- **翻译记录**。在单条文本记录的菜单里选「翻译此条文本」，选择目标语言后点击「翻译」。默认中英互译，中文译成英文，其他语言译成简体中文。
- **划词翻译**。在 **设置 → 快捷键 → 全局快捷键** 录制划词快捷键，或勾选「划词后显示翻译按钮」，点击「保存翻译设置」。在其他应用中选中文字，按快捷键或点击浮钮即可翻译。两种触发方式默认关闭，可以同时启用。仅选中文字不会向 AI 发送内容。
- **选区支持**。X11 读取 PRIMARY，Wayland 在桌面支持时使用主选区或辅助功能，浮钮不可用。Windows 依赖 UI Automation，macOS 需辅助功能权限。部分应用不提供选区，读取失败时请复制文字后从记录菜单翻译。

翻译会将完整选区或记录文本（最多 64 KiB）发送给配置的 AI 服务。结果只在窗口中展示，点击复制才会写入剪贴板。关闭窗口会取消仍在进行的请求。

### 插件商城

在桌面版 **设置 → 插件商城** 安装、停用或卸载插件。商城随应用离线提供，也可以导入可信来源的 `.uclip-plugin` 包。安装前请核对作者、输入范围和操作。插件在本地 WebAssembly 沙箱中运行，无法访问网络或浏览历史列表。

打开商城时，配置了验签公钥的桌面版会在后台检查 [GitHub 最新正式发布](https://github.com/UClipbot/uclip-plugin-market/releases/latest)。也可点击「检查 GitHub 更新」。此请求不含剪贴板内容。新插件和更高版本会显示下载按钮，确认下载后才安装。断网或校验失败不影响内置插件和已安装的版本。本地导入的插件不会被线上同名插件替换。

从 GitHub 单独下载的插件在本地运行。内置 AI 功能只对与当前应用内置包完全相同的插件开放。自行构建时，将商城发布者的 32 字节 Ed25519 公钥以标准 Base64 格式写入构建环境变量 `UCLIP_MARKET_PUBLIC_KEY`。GitHub Actions 从同名仓库变量读取公钥。未配置时仅使用离线商城。

- **复制为文件** 将文本或图片复制成可粘贴的 TXT 或 PNG 文件。
- **文本清洗** 修复段落断行、清理空格、移除空行或按行去重。
- **表格转换** 支持 Excel 复制的制表符文本、CSV、Markdown 表格和扁平 JSON 对象数组。
- **JSON 工具箱** 支持格式化、压缩、转义、反转义和校验。格式化保留键顺序和原始数字。
- **URL 工具箱** 提取链接、清除已知追踪参数、编解码 URL 组件或解析查询参数。
- **时间戳转换** 按行处理 Unix 秒、毫秒、UTC 和北京时间。默认把不超过 10 位的整数当秒，较长的整数当毫秒，无时区日期按北京时间解析。
- **命名转换** 支持大小驼峰、蛇形、短横线和全大写常量名。
- **文本提取** 按顺序提取邮箱、中国大陆手机号、IP、网址或数字。

上述八个工具在文本记录菜单中提供「本地处理并复制」和「用 AI 处理」。本地操作可离线运行，AI 选项会发送完整文本（最多 64 KiB），核对结果后再复制。复制为文件的 AI 选项会整理文本排版。插件快捷键只执行本地操作。

- **隐私脱敏** 在本地遮盖常见手机号、身份证号、邮箱和凭据。先检查预览，确认后可复制或发送预览给 AI 复查。规则可能遗漏敏感信息。
- **图片工具箱** 压缩为 JPEG、宽高减半并保留 PNG 透明度、转高质量 JPEG 或单页 PDF。JPEG 和 PDF 以白色填充透明区域。输入最多 4,194,304 像素、16 MiB PNG。「让 AI 推荐」只发送尺寸、有无透明区域和你填写的需求。确认后在本机生成文件。
- **Base64 编解码** 可将单条文本或图片编码为 Base64、Base64URL 或 Data URL。解码自动复制文本、图片或文件，也可以指定解码为文本或文件。原文、原色 PNG 和解码后的内容最多 16 MiB，含前缀和换行的编码文本最多 22 MiB。成功后在浮层中预览、复制为文件或另存为。关闭浮层不影响已复制的内容。结果不会自动加入历史。
- **文本转二维码**（Clip Item Encode）在一条文本记录的菜单中选择「生成二维码」。文本超过单个二维码的容量时会提示缩短内容。
- **二维码扫描** 在图片记录的菜单中选择「扫描二维码」，或从主窗口右下角「更多」选择「屏幕 · 扫描二维码」。屏幕扫码会短暂隐藏主窗口，读取指针所在的显示器，Wayland 使用系统截图对话框。请让画面内仅有一个二维码。

二维码插件的结果可复制或另存为新记录。扫码得到的网址只按文本显示。安装后可在插件卡片中录制或清除**选中记录快捷键**，图片插件另有**屏幕扫码全局快捷键**。默认均未绑定。选中记录快捷键在主窗口列表单选时生效。停用释放快捷键，再次启用时恢复。

插件源代码与构建脚本在同级项目 `../uclip-plugin-market`。更新内置插件时，在该项目运行 `npm run build && npm test`，将 `market/index.json` 复制到本仓库 `src-tauri/plugin-market/index.json` 后重新构建桌面版。克隆 UClip 单独构建无需商城源码。

## 加密同步

无需注册 UClip 账号即可安全同步历史记录。局域网同步与远端存储相互独立，可单独或组合使用。

| 同步方式 | 适用场景 | 认证与安全机制 |
| --- | --- | --- |
| **局域网（LAN）** | 同 IPv4 局域网实时同步（约 1 秒周期） | 一次性 8 位配对码（2 分钟有效），直连加密同步 |
| **WebDAV** | 自建网盘错峰同步（如 Nextcloud） | HTTPS + HTTP Basic 认证，端到端加密归档 |
| **SFTP** | 已有 SSH / Linux 服务器 | 密码认证 + SSH 主机密钥 SHA-256 指纹校验 |
| **Google Drive** | 个人云盘异步同步 | OAuth 访问令牌（`drive.appdata` 权限）+ 可选 HTTP CONNECT 代理 |
| **OneDrive** | 个人 Microsoft 账号云盘异步同步 | OAuth 访问令牌（`Files.ReadWrite.AppFolder` 权限）+ 可选 HTTP CONNECT 代理 |

### 配置步骤
1. **创建同步组并配对**：在一台设备的**设置 → 同步**中创建同步组并生成 8 位配对码；两分钟内在同局域网另一台设备输入该码。一次性配对码会安全传输同步密钥及已配置的 WebDAV / SFTP 凭据。验证后可选择**合并**本地历史，或**替换**为同步组历史。
   - **离线导入配置**。在已配对设备上点击「导出配置二维码」，设置至少 10 个字符的口令并保存 PNG。在未配对设备上点击「从二维码图片导入配置」，解密后核对服务器和局域网设置，再确认合并。图片可重复使用，包含同步组密钥、局域网开关和已保存的 WebDAV 或 SFTP 凭据，请与口令分开保管。云盘账号需在每台设备上单独配置。替换本地历史仍需局域网配对。
2. **局域网自动协同**：同 IPv4 局域网内的设备会自动发现彼此并选举主机协调变更；主机离线后由其余在线设备接任。如防火墙提示，请允许 UClip 访问专用网络。
3. **配置服务器存储（可选）**：
   - 使用 **WebDAV** 或 **SFTP** 时，建议在生成配对码前于主端的「服务器存储」中完成配置，以便自动安全分发凭据。
   - 使用 **Google Drive** 或 **OneDrive** 时，在每台配对设备的「服务器存储」选择同一提供方并填入同一云盘账号与 OAuth 应用授权的访问令牌；按需填写 HTTP CONNECT 代理，测试连接并保存。
   - 可随时点击「立即同步服务器存储」触发即时同步。
4. **跨设备粘贴文件**：选中来自其他设备的文件记录并正常复制或粘贴，UClip 会通过局域网从在线来源设备拉取原文件或文件夹（单次上限 **256 MiB**）并本地暂存，超过 24 小时的缓存副本会在下次启动或传输前自动清理。
5. **通过服务器传输小文件**。在同一同步组的两台设备上配置相同的 WebDAV、SFTP、Google Drive（含 gwscli）或 OneDrive 存储。来源设备在共享文件记录的完整预览或「更多」菜单中选择「上传到服务器」。记录同步后，另一台设备可选择「从服务器下载」，此时来源设备可以离线。
   - 普通同步只传文件引用。手动上传支持单个或多个普通文件，单条记录合计不超过 **10 MiB**。文件名需跨平台可用，同一条记录内不能重名。不支持文件夹和软链接。
   - 下载单个文件时选择保存位置，下载多个文件时选择目标文件夹。如果目标文件夹里有同名文件，整批取消保存。
   - 文件名和内容均使用同步组密钥端到端加密，服务器保存为名称不含原文件信息的 `.ufile` 对象。修改原文件、删除记录或清空回收站都不会更改或删除已上传的副本。

<details>
<summary><strong>同步协议、冲突规则与替换前安全备份</strong></summary>

- **替换前自动备份**：选择替换本地历史前，UClip 会先将经校验的本地库副本保存至数据目录下的 `clip-history-backup-*` 文件夹。可在**设置 → 同步**点击「打开数据目录」（或「打开配置和数据库目录」）定位该目录，并通过 `uclip --data-dir <备份文件夹>` 读取或导出。
- **排序与冲突处理**：置顶与未置顶组内按最近一次采集、保存或成功自动粘贴的时间排序。新版设备独立合并粘贴时间。同一条目的编辑、移入回收站和恢复冲突时保留最新操作。**永久删除始终具有最高优先级**，包括覆盖设备离线期间执行的恢复。
- **协议版本与限额**：局域网同步采用 **v4 协议**，远端存储采用 **v5 加密归档清单**。共享历史内容上限为 **2 GiB**（可在**设置 → 同步**查看当前用量），且同步记录的保留独立于本机单标签采集条数设置。
- **WebDAV 上传优化**：支持批量上传的 Nextcloud 会分批接收加密历史对象，其他 WebDAV 服务器采用有限并发上传；同步会自动复用服务器上已验证的对象，所有客户端保持一致的归档格式。

</details>

## 命令行与无桌面同步

各平台的发布包都包含 `uclip` 命令。
- 安装 Linux `.deb` 或 `.rpm` 后，可直接运行 `uclip`。
- 使用 AppImage 时，运行 `./UClip_*.AppImage --appimage-extract usr/bin/uclip`，再运行 `./squashfs-root/usr/bin/uclip`。
- 使用 `.tar.gz` 时，在解压目录中运行 `./uclip`，也可将该目录加入 `PATH`。
- **Windows**：从 UClip 安装目录运行 `uclip.exe`。
- **macOS**：`/Applications/UClip.app/Contents/MacOS/uclip`
- **仅从源码安装 CLI**：`cargo install --locked --path crates/uclip-cli`

历史读写与无桌面同步均可在没有显示服务的环境下运行。

### 常用命令示例

```bash
# 保存、列表、全文检索、读取、写入剪贴板、移入回收站
printf 'A note\n' | uclip save
uclip list
uclip search note --full
uclip get latest --raw
uclip copy --file ./notes.txt
uclip delete <UUID>
```

`uclip list` 以制表符分隔序号、内容修改时间（UTC）、UUID、类型和预览。内容未编辑时显示采集或保存时间。序号从 1 开始，可用于 `uclip get --position`。按分类查看时，两个命令使用相同的 `--collection`。使用 `uclip list --json` 可获取结构化输出。

### 在终端中挑选历史记录

运行 `uclip interactive`（简写 `uclip i`）浏览历史。默认可以直接输入关键词搜索文本，清空后重新显示所有类型。开启 Vi 模式时先按 `/` 进入搜索。也可以带着关键词打开，或用 `--collection` 限定分类名或 UUID。

```bash
uclip i
uclip i --vi
uclip i '会议' --collection '工作'
uclip i --regex 'https?://'
```

| 直接输入模式 | 操作 |
| --- | --- |
| ↑ / ↓、PgUp / PgDn | 逐条选择、上下翻页 |
| Home / End | 跳到第一条或最后一条 |
| Tab | 打开或关闭预览。预览中用 ↑ / ↓ 或翻页键滚动，图片显示尺寸。先回到列表再编辑搜索词 |
| ← / →、Backspace / Delete | 移动搜索光标、删除光标前后的字符 |
| Ctrl+U、Ctrl+R | 清空搜索、刷新历史 |
| Enter | 将选中记录复制到系统剪贴板并退出 |
| Esc | 关闭预览。在列表中先清空搜索词，搜索词为空时退出 |
| Ctrl+C | 随时取消并退出 |

**Vi 模式** 默认跟随当前库的「历史列表 Vi 模式」设置。`--vi` 开启，`--no-vi` 关闭，仅影响本次运行。进入后从普通模式开始，方向键、翻页键、Tab 和 Ctrl+R 仍然可用。

| Vi 按键 | 操作 |
| --- | --- |
| `j` / `k`、`gg` / `G` | 下移或上移，跳到首条或末条 |
| `h` / `l`、← / → 或 Ctrl+B / Ctrl+F | 上一页或下一页 |
| Ctrl+U / Ctrl+D | 上翻或下翻半页 |
| `/` | 清空旧词，开始新搜索 |
| `i` | 编辑已有搜索词。搜索时用 ← / → 移动光标，Ctrl+U 清空，Enter 或 Esc 保留搜索词并返回列表 |
| `v` 或 Tab | 切换预览。可用相同按键滚动，Esc 或 `q` 返回列表 |
| `yy` 或 Enter | 在普通模式中复制并退出。使用 `--print-id` 时只输出 UUID |
| Esc | 优先取消等待中的 `g` 或 `y`。在普通列表中先清空搜索词，搜索词为空时退出 |
| `q` | 从普通列表退出。Ctrl+C 可随时取消 |

按 F1 查看快捷键。Vi 普通模式或预览中也可按 `?`。输入搜索词时可以直接输入 `?`。按 Esc 关闭帮助并回到原来的位置。

搜索后打开预览会定位到匹配处附近。文本预览最多显示 128 KiB 正文，预览总行数上限为 4096 行。复制时仍使用完整内容。

Ctrl+R 刷新时会按 UUID 找回选中的记录。浏览期间历史发生变化时，翻页、打开预览或确认会触发刷新，请检查选中项后再次确认。若原记录已不在结果中，请先用方向键重新选择。

通过 SSH 连接到没有桌面剪贴板的主机时，可用 `--print-id` 让 Enter 只输出 UUID。标准输入和标准错误都要连接到终端，标准输出可以重定向。取消时没有输出。

```bash
id=$(uclip i --print-id)
```

### 常驻加密同步节点

在前台启动同步服务（支持 `Ctrl+C` 与 Unix `SIGTERM`，可直接交由 `systemd` 等服务管理器监管）：

```bash
uclip sync create
uclip sync code
uclip serve
```

可通过标准输入将 8 位局域网配对码或 `uclip sync code` 输出的长密钥传给 `uclip sync join`，用 `uclip sync status` 查看当前配置（不含凭据），或通过标准输入配置远端存储（格式见 `uclip sync remote --help`）：

```bash
# Google Drive / OneDrive 配置示例（使用占位令牌）
printf '%s\n' '{"kind":"google_drive","accessToken":"ya29.fake-example-token","proxyUrl":"http://127.0.0.1:8080"}' | uclip sync remote
printf '%s\n' '{"kind":"one_drive","accessToken":"eyJ.fake-example-token"}' | uclip sync remote
```

<details>
<summary><strong>CLI 参数详解、多库配置、退出码与无头云令牌注入</strong></summary>

- **定位与输出格式**：`get` 支持 UUID、`latest`、`--position`（从 1 开始）及 `--index`（从 0 开始）。终端输出文本默认转义换行和制表符以外的控制字符，`--raw` 输出原始字节且不追加换行；图片输出 PNG，文件引用输出 JSON 路径数组。
- **筛选与保存参数**：`list` 与 `search` 支持 `--collection`（分类名或 UUID）、`--limit` 和 `--full`（从同一快照逐行输出完整 JSON Lines）。`save` / `copy` 支持 `--image`、`--file` 及重复的 `--reference`。使用 `uclip completion bash` 或 `uclip completion zsh` 生成补全脚本。
- **退出码**（诊断信息输出到 `stderr`）：`0` 成功（含搜索零匹配）、`1` 其他错误、`2` 输入无效、`3` 数据不存在、`4` 冲突或库忙。
- **选择目标库**：默认复用同构建配置的桌面库；可用 `--dev`（`tauri:dev` 库）、`--portable`（可执行文件旁 `uclip-data`）或 `--data-dir` / `UCLIP_DATA_DIR` 指定绝对目录（Unix 请确保目录仅当前账户可访问）。写入系统剪贴板需要受支持的桌面会话，远端文件引用复制继续走桌面端局域网拉取流程；X11 下超过单次请求上限的内容会返回 `limit_exceeded`。
- **界面与诊断语言**：优先跟随终端区域（`LC_ALL` → `LC_MESSAGES` → `LANG`）或 Windows / macOS 系统显示语言；可用 `UCLIP_LANG=zh-CN`、`en` 或 `system` 显式指定。历史数据输出与退出码与语言无关。
- **云令牌存储与无头注入**：Google Drive / OneDrive 配置保存前会预检账号与归档，支持可选 `proxyUrl`（仅接受 `http://host:port`）。Linux 下通过设置或 CLI 保存令牌依赖 `secret-tool`（Debian/Ubuntu 的 `libsecret-tools` 包）及可用的 Secret Service。无桌面服务器可省略 `accessToken`，通过环境变量 `UCLIP_GOOGLE_DRIVE_TOKEN` / `UCLIP_GOOGLE_DRIVE_TOKEN_FILE`、`UCLIP_ONEDRIVE_TOKEN` / `UCLIP_ONEDRIVE_TOKEN_FILE` 或 `UCLIP_SYNC_CLOUD_TOKEN` / `UCLIP_SYNC_CLOUD_TOKEN_FILE` 注入。令牌过期后，重新运行 `uclip sync remote`，或更新注入令牌并重启 `uclip serve`。
- **同步进程约束**：局域网采用 IPv4 组播发现并参与与桌面端一致的主机选举。同一数据库仅运行一个同步进程，修改同步设置前请先停止。

</details>

## 备份与迁移

### 导出与导入归档（JSONL）

`import` 默认仅预演；请先退出 UClip，再加 `--apply` 正式导入（导入前会在库目录自动生成经校验的 SQLite 备份）。同样支持 `--data-dir`、`--dev` 与 `--portable`。

```bash
uclip export --output history.jsonl
uclip import --input history.jsonl
uclip import --input history.jsonl --apply
```

### 从 Cliporax 迁移

先打开一次 UClip 初始化目标库，退出两个应用后，使用 **Python 3.11+** 运行迁移脚本：

```bash
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db"
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db" --apply
```

<details>
<summary><strong>归档内容、备份恢复与 Cliporax 迁移选项</strong></summary>

- **明文归档注意**：`export` 包含文本、图片、本机文件引用、分类、置顶、时间戳和回收站，**请妥善保管**。其他设备的文件引用依赖来源设备，导出时会跳过。
- **安全导入与回滚**：导入保留原记录 ID，自动跳过已存在或已永久删除的记录；遇到容量超限或分类名冲突时整批回滚。恢复导入前备份时，先退出 UClip 及无桌面同步服务，将当前数据库与 SQLite 附属文件（`-wal` / `-shm`）移出目录，再把备份文件复制为 `foundation.sqlite3`。
- **Cliporax 脚本参数**：省略 `--source` 时读取标准安装路径；跨系统备份可用 `--source-platform windows|macos|linux` 指定来源；旧库缺少设备 ID 时用 `--source-id` 指定固定值并在后续重跑沿用；CLI 不在 `PATH` 时用 `--uclip` 指定路径。标记敏感、损坏、超限或路径不兼容的记录会报告跳过，文件引用需原路径文件仍存在。应用设置、同步凭据与插件数据仍保留在 Cliporax 中。

</details>

## 开发与打包

### 环境依赖与从源码运行

安装 **Node.js**、**Rust** 及对应平台的 [Tauri 构建依赖](https://v2.tauri.app/start/prerequisites/)：

```bash
npm ci
npm run tauri:dev
```

在浏览器中快速预览内存示例界面（仅保存语言和主题偏好，刷新后还原示例数据）：

```bash
npm run dev
```

### 本机 Linux 一键用户安装

在 Linux 桌面会话的终端中进入源码目录并运行（需先准备好构建依赖）：

```bash
./scripts/install.sh
```

脚本会编译 UClip、无需 `sudo` 安装到当前用户目录、添加应用菜单入口并启动应用。更新源码后再次运行即可自动关闭旧实例并切换至新版本。

### 构建安装包

```bash
npm run package
```

请在目标系统上构建。Linux 默认生成 `.deb`、AppImage、`.rpm` 和 `.tar.gz`，也可用 `npm run package -- --bundles rpm,tar.gz,appimage` 指定所需格式。Windows 生成 NSIS 安装程序，macOS 生成 `.app` 和 `.dmg`。

<details>
<summary><strong>各平台打包细节与 GitHub Actions 发布</strong></summary>

- **Windows**：NSIS 安装程序（`bundle/nsis`）会复用系统已有的 WebView2 Evergreen 运行时（缺少时自动联网下载安装），MSVC C 运行库采用静态链接。
- **Linux** 的 CI 构建基线为 Ubuntu 22.04。`.deb` 和 `.rpm` 由包管理器安装依赖。AppImage 内置桌面运行库，仍依赖系统的 `glibc`。构建 `.tar.gz` 需要 GNU tar，压缩包仅包含同一目录下的 `uclip-desktop` 和 `uclip`。
- **macOS**：应用包使用系统自带的 `WKWebView`。Tauri 默认在生成 DMG 前为应用包做临时签名，CI 挂载镜像后会验证应用签名。下载的安装包仍可能触发系统安全提示。使用 Developer ID 分发时，请设置 `APPLE_SIGNING_IDENTITY` 并配置 [Apple 公证](https://v2.tauri.app/distribute/sign/macos/)。
- **GitHub Actions 打包与预览发布**：
  - 在干净且已同步的 `main` 运行 `npm run release -- <版本号> --package-only`，即可更新版本并在一次 **UClip CI** 中为 Linux、Windows 和 macOS Apple Silicon 构建共六个发布包。
  - 使用 `npm run release:watch -- <版本号>` 跟踪打包进度（加 `--once` 单次查询）。
  - 运行 `npm run release -- <版本号>` 发布经校验的 GitHub 预览版（也可直接提升已用 `--package-only` 打包的版本）。详见[发布流程](AGENTS.md)。

</details>
