<div align="center">

<img src="assets/app-icon.svg" width="96" height="96" alt="UClip" />

<h1>UClip</h1>

<p><strong>A quiet, local-first clipboard manager with end-to-end encrypted sync.</strong></p>

<p>
  <a href="https://github.com/UClipbot/UClip/releases">
    <img src="https://img.shields.io/github/v/release/UClipbot/UClip?include_prereleases&style=flat-square&label=release&color=0f766e" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/platforms-Linux%20%C2%B7%20Windows%20%C2%B7%20macOS-172226?style=flat-square" alt="Platforms" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%C2%B7%20Tauri%20%C2%B7%20SQLite-1e2f36?style=flat-square" alt="Stack" />
  <img src="https://img.shields.io/badge/UI-English%20%C2%B7%20%E7%AE%80%E4%BD%93%E4%B8%AD%E6%96%87-115e59?style=flat-square" alt="Languages" />
</p>

<p>
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p>
  <a href="#highlights">Highlights</a> ·
  <a href="#download--platforms">Download</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#encrypted-sync">Sync</a> ·
  <a href="#command-line--headless-sync">CLI</a> ·
  <a href="#backup--migration">Migration</a> ·
  <a href="#development--packaging">Build</a>
</p>

</div>

---

UClip captures what you copy into a local SQLite library so you can search, organize, preview, and paste it again without leaving the keyboard. Everything stays on your device by default, with optional end-to-end encrypted sync over LAN or your own storage.

## Highlights

### Local-first history & organization
- **Rich clipboard history**: Save text, images, and file or folder references across restarts.
- **High-capacity capture controls**: Pause or resume capture anytime, define exclusion rules, and retain up to **30,000** local records per tab by default (each collection and unfiled history are counted independently).
- **Fast search & filtering**: Filter by content and item type, with regular expression support.
- **Structured management**: Organize records with **Collections** (create, rename, move, or copy), **Pins & deduplication**, **Manual text snippets**, and **Trash** (restore, delete selected, or empty).

### Keyboard-first desktop workflow
- **Searchable Quick Paste**: Open the compact Quick Paste panel, show search on demand, or press <kbd>1</kbd>–<kbd>9</kbd> to paste recent items immediately.
- **Focus-free hover previews**: Hover over an item for 1.5 seconds to inspect text, images, or file paths and timestamps in a separate, resizable floating window without losing focus. Click to keep reading, or press <kbd>Esc</kbd> to dismiss.
- **Pin images to desktop**. Right-click an image in history, full preview, hover preview, or Quick Paste to keep it on top. Focus stays in the current window.
- **Refined desktop integration**: Customizable global and window shortcuts, system tray access, always-on-top and pin-on-blur modes, launch at login, light/dark themes, and optional system title bars on macOS and Linux.
- **Bilingual UI**: Simplified Chinese and English, following your system language by default (**Settings → Appearance → Language**).

### End-to-end encrypted sync
- **Zero-account LAN sync**: Automatic IPv4 local-network discovery paired with a single-use 8-digit code.
- **Optional server & cloud storage**: Sync across devices that are online at different times using **WebDAV**, **SFTP**, **Google Drive**, or **OneDrive** with encrypted archives.
- **Cross-device file transfer** supports files and folders up to **256 MiB** per LAN transfer. You can also upload an encrypted copy of up to **10 MiB** per record for later download.

### Bundled CLI & headless peer
- **Scriptable `uclip` CLI**: Included with every desktop installer for shell pipelines, JSON Lines queries, backup/import, and shell completions.
- **Headless sync daemon**: Run `uclip serve` on a server or always-on machine without a display server.

## Download & Platforms

Download prebuilt preview packages from [**GitHub Releases**](https://github.com/UClipbot/UClip/releases). Every release package bundles the `uclip` CLI and is published with `SHA256SUMS.txt` for verification.

| Platform | Package / Format | Current Status |
| --- | --- | --- |
| **Linux X11** | `.deb`, `AppImage`, `.rpm`, `.tar.gz` | Natively verified on Linux Mint 22; capture and automatic paste supported |
| **Linux Wayland** | `.deb`, `AppImage`, `.rpm`, `.tar.gz` | Automatic capture, clipboard writes and GTK text paste tested on KWin and Sway. Manual import and copying tested on Weston. [Desktop requirements](#wayland) |
| **Windows** | NSIS Setup (`.exe`) | Windows 11 verified for text, image and file capture and copy, global shortcuts, and text paste into WinForms |
| **macOS** | Apple Silicon (`.dmg`) | Verified Chrome text capture and source app, title bar switching, restart and hover preview |

On Linux, install the `.deb` or `.rpm` with your package manager. To run the AppImage, make it executable with `chmod +x UClip_*.AppImage` and open it. For `.tar.gz`, extract the archive, enter the extracted directory and run `./uclip-desktop`. The desktop program in the archive uses the system's GTK 3, WebKitGTK 4.1, AppIndicator, D-Bus and `glibc` libraries.

> [!NOTE]
> UClip is under active development. Moving from an existing library or Cliporax? See [Backup & Migration](#backup--migration).

## Quick Start

1. **Launch UClip** — Clipboard capture starts automatically. Pause or resume anytime in **Settings → Capture** (persists across restarts).
2. **Copy as usual** — Text, images, and file/folder references copied in other apps appear in your history.
3. **Summon UClip** — Press your main-window global shortcut from the target app (default on Linux X11: <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd>).
4. **Paste back** — Double-click a record or select it and press <kbd>Enter</kbd> to paste into the original app. On macOS, allow UClip in **System Settings → Privacy & Security → Accessibility**. Where automatic paste is unavailable, UClip copies the item to the clipboard for manual paste.

### Text deduplication and short text

Copying the same text again reuses an unpinned, unfiled capture and keeps the latest copy verbatim. Matching ignores outer whitespace and line ending differences while preserving indentation in multiline text and internal spacing. Existing duplicates stay in history.

To skip short copies, enable **Filter short text** in **Settings → Capture** and save the rules. The filter is off by default. Once enabled, it skips text under 3 characters after trimming whitespace and single English words (A–Z or a–z only) under 5 letters. For example, it skips ` ok ` and `test` but keeps `123` and `hello`. Adjust either minimum or set it to 0 to disable that limit. Only new clipboard captures are filtered. Manual entries and existing history are unaffected.

### Wayland

- **Capture and copy** work in the background with `ext-data-control` or `wlr-data-control`. These protocols support text, images, local file references and `uclip copy`. Without either protocol, focus the main window and choose **Import clipboard**, or select a record and press **Ctrl+C** to copy. Pausing capture disables import.
- **Shortcuts** are assigned by the desktop through the GlobalShortcuts portal. Confirm the binding when prompted. If your desktop has no shortcut portal, start UClip and bind `uclip-desktop` to bring up the main window or `uclip-desktop --quick-paste` to open Quick Paste. Use the full executable path if needed.
- **Single text paste** requires data control and a compatible AT-SPI editor. Invoke UClip from a text field. UClip inserts text when the original field regains focus and has no selection. Paste manually for images, files, password fields and unverified targets.
- **Chrome address bar**. With **Continuous** off, invoke UClip from the address bar. UClip briefly opens the address bar menu and chooses the browser's **Paste** command. This replaces a selected address and leaves navigation to you. English and Chinese menus are supported.

### Common Shortcuts

| Action | Default Shortcut |
| --- | --- |
| Paste selected record (falls back to copy) | <kbd>Enter</kbd> |
| Paste a text record as plain text | <kbd>Shift</kbd>+<kbd>Enter</kbd> |
| Copy selected records | <kbd>Ctrl</kbd>+<kbd>C</kbd> / <kbd>⌘</kbd>+<kbd>C</kbd> |
| View full content | <kbd>Space</kbd> |
| Show or hide search & filters | <kbd>Ctrl</kbd>+<kbd>F</kbd> / <kbd>⌘</kbd>+<kbd>F</kbd> |
| Open Settings | <kbd>Ctrl</kbd>+<kbd>,</kbd> / <kbd>⌘</kbd>+<kbd>,</kbd> |
| Delete selected history items | <kbd>Delete</kbd> / <kbd>Backspace</kbd> |
| Go back, clear search, or hide window | <kbd>Esc</kbd> |

### Workflow Notes
- **Quick Paste panel**: In **Settings → Shortcuts**, configure the main window and Quick Paste panel under **Global shortcuts**. Edit search, paste and navigation in the **Window shortcuts** group on the same page. In Quick Paste, press **1–9** to select a recent item (3–9 items, configured in **Settings → Desktop → Items shown in Quick Paste**, default 5). Use the main-window shortcut to expand the panel. Pressing the full panel shortcut again keeps the panel open. You can also release the keys and press its final key alone if it is a letter or another non-digit key. Drag either side of the panel to adjust and save its width. Its height follows the content. Search starts hidden. Click the search button or press **Ctrl+F** to show or hide it. On macOS, **⌘F** also works. Press **Enter** in the search box to paste the first match, **Ctrl+1–9** to paste a numbered result, or **Down** then **1–9** when a global shortcut uses that key. Focus an image row and press **Shift+Enter** to pin it to the desktop. On macOS or in Vi mode, press **Shift+1–9** outside the search field to pin an image by its number. To include pinned items, use **Settings → Desktop → Show pinned items in Quick Paste**.
- **Vi mode**: Enable **History Vi mode** under **Settings → Shortcuts → Window shortcuts** for the main history list and Quick Paste. Use **j**/**k** to move, **gg**/**G** to jump to the first or last record, and **/** to focus search. **Esc** returns focus to the list and keeps the query. **yy** copies, **p** pastes, and **i** opens the record editor in the main window. In main history, use **dd** to move one selected record to Trash. If a vi key is also the Quick Paste shortcut’s final key, use the main-window shortcut to expand the panel.
- **Record editor** opens with the caret at the end on the first visit. UClip remembers the last field and caret position locally for up to 100 records, even with Vi disabled.
- **Vi text editing** starts in normal mode with line numbers and the cursor position visible. Move with `h/j/k/l` and jump to the first, last or twelfth line with `gg`, `G` or `12G`. Use `i` to insert, `A` to append, `o` to open a line below and `Esc` to return to normal mode. Use `dd` to delete a line, `yy` to copy it and `p` to paste. Select characters with `v` or lines with `V`, then indent with `>` or outdent with `<`. Search with `/`, jump between matches with `n` and `N`, or replace all matches with `:%s/old/new/g`.
- **Undo and save in Vi mode.** Press `u` to undo one edit and `Ctrl+R` to redo. The toolbar shares the same history. Even a reset can be undone. Use `Ctrl+S`, `:w` or `:wq` to save and close. In normal mode, `Esc` and `:q` ask before discarding changes. Undo history lasts until you close the editor.
- **Context menu**: Right-click any record to view full content, pin, organize into collections, or delete.
- **File references**: File records store paths rather than copies; the original files must still exist when reused.
- **Search bar visibility**: Search and filters are visible by default and can be toggled in **Settings → Appearance**.
- **Single instance**: Launching UClip again focuses the running window. A development build (`npm run tauri:dev`) can run alongside an installed release. On Linux, single-instance detection requires a session D-Bus.

### Continuous paste and history tools

- Open Quick Paste from a text field and select **Continuous**. The panel keeps keyboard focus and the original slot numbers, so you can press <kbd>2</kbd>, <kbd>1</kbd>, <kbd>2</kbd> in sequence. Press <kbd>Esc</kbd> to stop.
- UClip inserts plain text into the original field and checks the caret after each edit. If the caret moves unexpectedly or an edit cannot be confirmed, the remaining requests are canceled. Check the field before trying again. To change fields, focus the new field and press the Quick Paste shortcut again.
- Continuous insertion requires an accessible editor on Linux or macOS, or a supported native edit control on Windows. Images and files go to the clipboard. The next text item still goes to the original field. To paste an image or file manually, do so before selecting the next item.
- Select records in the main window and right-click **Add to paste queue**. Adding items leaves the clipboard unchanged. The queue survives restarts. Opening a nonempty queue from **More → Paste queue** or **Filters → Queue** starts sequential paste and immediately copies the first item to the clipboard.
- The window stays visible and shows the current and remaining items. In the receiving app, hold Ctrl and tap V, or use Shift+Insert (⌘V on macOS). Wait for the next item to appear between presses. Automatic mode advances on the shortcut and cannot verify insertion in another app. Replacing the clipboard pauses the queue until you reload the item. On native Wayland or when key monitoring is unavailable, click **Pasted, next item** after each paste.
- Choose **Manage queue** to end the session and reorder the remaining items, paste the next item or merge text into one paste. Items stay in place if UClip cannot send the paste request. Choose **Sequential paste** to start again in the new order.
- Choose **Go back one** to return the last item to the front. You can repeat this even after the queue finishes. Undo inserted content in the receiving app itself. Choose **Exit** or press Esc in the panel to return to history. In automatic mode, Esc also works in the receiving app. Closing or minimizing the window ends the session and keeps unused items queued.
- Drag a record from the main window into another app. Text offers plain text and available HTML and RTF. Images offer a PNG file and, on Linux, PNG data. Files and folders use path references. The receiving app chooses a format. Cancelled and rejected drops leave history intact. Restore missing source files before dragging them.
- Right-click **Item tools** to set a title and tags, convert to Markdown, save a file or bind a shortcut to a pinned or collected record. Install **Offline OCR** in **Settings → Plugin Market** to extract text from images.
- Open **More → History tools** to save filters and revisit recent searches. Titles and tags sync with history. The queue, shortcuts, OCR and views stay on this device.

#### Privacy and cleanup

Under **Privacy**, skip the next capture or ignore specific apps. High-risk credentials are blocked by default. With blocking disabled, a positive retention time holds one sensitive text in memory. Zero discards it. Allowlisted apps can save and sync credentials. Automatic cleanup moves unused, unorganized captures to Trash and skips queued items.

#### Live clipboard

Enable receiving on a device in the same sync group. On the sender, turn on live sending or choose a single target under **Item tools**. Automatic delivery keeps only the latest captured text or image for up to five minutes offline. Direct file delivery transfers file contents. Both features use the LAN and work independently of automatic history sync.

#### Encrypted backup

In **Backup**, enter a password to export history. To restore, preview the file before confirming the merge. The archive includes stored rich text, OCR and labels. File references retain their original paths, so back up the source files separately.

### History list appearance

In **Settings → Appearance → History list**, toggle source app icons, item numbers and text line counts independently. Line counts use the complete text. UClip looks up app icons locally and keeps the source name visible when the icon is unavailable.

In **Settings → Appearance → Item plugin shortcut buttons**, choose up to three enabled plugins. Their icons appear in the order you add them, next to the other actions on each compatible item. Click an icon to run the plugin or choose a mode. For multiple selected items, use the context menu for batch actions.

### AI Assistant

Open **Settings → AI** in the desktop app. New configurations default to Codex with AI switched off.

- **Local CLI** uses an installed tool's login. Run `codex login`, `claude auth login` or `agy acp --login` in a terminal, or sign in through WorkBuddy (`codebuddy` / `cbc`). Select that tool in UClip. Leave the model blank for the CLI default. UClip needs no API key for this mode. The CLI may still send requests to a cloud service or retain sessions.
  - UClip prefers ACP for all four tools. Antigravity and WorkBuddy support it directly. For Codex and Claude Code, UClip looks for [codex-acp](https://github.com/agentclientprotocol/codex-acp) and [claude-agent-acp](https://github.com/agentclientprotocol/claude-agent-acp) respectively. If it cannot find the adapter, it uses `codex exec --json` or `claude -p`. An explicit path selects that adapter or CLI. UClip does not resend a failed request through a different tool.
  - Leave the path blank to search `PATH` first, then common installation directories. On Linux and macOS, UClip also checks Node.js versions under `NVM_DIR` and `~/.nvm` even when the desktop session hasn't loaded nvm. To pin a specific version, enter the absolute path to its executable.
- **API** supports OpenAI-compatible Chat Completions and local Ollama. Enter the base URL and a model with tool calling. OpenAI-compatible services require an API key. UClip keeps it in process memory only. Enter it again after restarting, changing endpoints, disabling AI or switching providers.

**Test connection** sends only sample text and waits up to 180 seconds for the model to reply by default. Set the test timeout to any whole number from 1 to 300 seconds. You can test the new value immediately and save it for future tests. Regular AI requests have a separate 180-second timeout.

Select **Enable AI assistant** and save to show the robot. Disabling AI and saving closes the assistant. Ask “What is UClip and which tools can you use?” to learn about local search (`search_history`) and Trash previews (`trash_history`).

Click the robot beside Search in the bottom toolbar to expand the window to the right. UClip adjusts its position near the screen edge and retracts the extra width when you close the assistant. Drag the divider between the list and the assistant, or focus it and press **← / →** to adjust the split. UClip remembers the assistant width on this device. Double-click the divider to reset it. Press **Enter** to send or **Shift+Enter** for a new line. Your prompts and replies stay visible on the right while the assistant is open. The list on the left shows local matches or a preview of records to move to Trash. Press **Esc** to return to your previous search.

Choose a model and thinking level above the prompt. These choices last until you close the assistant. Save defaults in **Settings → AI**. You can keep browsing the previous results while waiting for a reply. They stay visible if you cancel or the request fails. Changing the prompt, model, or thinking level makes a pending Trash preview read-only. Run the query again to confirm deletion.

In the assistant, type `/` to open the command menu. Use **↑ / ↓** to choose a command, **Tab** to complete it or **Enter** to run it. Start with `//` to send a literal slash. With the menu closed, **↑ / ↓** recall up to 50 inputs from this session. Press **↓** past the latest entry to restore your draft. Recall fills in text only and never attaches or sends records.

- Use `/list` to browse clipboard history or `/search invoice` for a local keyword search. Click **Recent searches** or enter `/history` to reopen one of the last 12 distinct searches. UClip runs the saved filters against current records, including new matches. These actions work without a model call.
- Use `/model` and `/effort` to open the selectors or enter `/model model-name` or `/effort high` directly. Use `/status` for current settings, `/clear` to clear this conversation and its input history, and `/help` for the menu.
- Hiding the panel keeps the conversation and input history. Start a new conversation or enter `/clear` to clear both. **Clear searches** removes saved filters and progress while keeping image notes and clipboard records.

Right-click a record or a group of selected records and choose **Add to AI**. Each record appears as a card above the input, with a text preview or an image thumbnail. The input keeps your draft. Add more records of the same type or click × on a card to remove it. Attachments go with the next chat message only. Local searches leave them in place. Answers to follow-up questions keep the original attachments for that task.

- **Answer follow-up questions.** Try “Rewrite this text and let me pick the tone first.” When the assistant uses `ask_user`, choose an option or select **Other** to write your own answer. For open questions, type directly. Choose **Submit answers** to continue or **Skip** to end the follow-up. Submitting sends the original request, the attached text and the questions and answers for this task. A new prompt starts independently.
- **Run a script.** Ask “Count duplicate lines across these text clips.” In text chat the model can propose `run_script` and choose sandboxed JavaScript, Python 3 or the system shell. Review the purpose, interpreter and full script before granting one run. The offer expires after five minutes. **Settings → AI → Allow AI to run sandboxed scripts automatically** is off by default. Turning it on allows JavaScript to process the question and attached text without access to files, network or system commands. Python and shell scripts run as your OS user and can modify files, start programs or send data over the network. They always require confirmation. Python requires a local installation. The shell is `/bin/sh` on Linux and macOS and Windows PowerShell on Windows. Scripts have two seconds for JavaScript or 15 seconds for native execution, with up to 64 KiB of output. You can copy or save the result. UClip leaves it out of subsequent model requests.
- **Process text.** Add one or more text records to AI, then ask for a translation or a combined summary. You can attach up to 12 records totaling 64 KiB. When you submit, UClip sends your prompt and the full texts in attachment order in one request. A temporary preview appears at the top of the list on the left. The originals stay unchanged. Copy the answer or choose **Save as new record** to add it to your history with your normal sync settings.
- **Find records.** Try “Find images copied from Firefox yesterday,” “Find Base64-encoded clips” or “Find notes containing an email address.” UClip checks for likely Base64 text and JSON objects or arrays locally. For other patterns the model can write a regular expression to match text, file paths or notes. Combine these searches with type, source app, collection, pinned state and local dates. Matches stay on your device. Use the same row menus, multi-selection and keyboard shortcuts as in the main list. Pinning, editing or deleting records refreshes the results locally.
- **Narrow a search.** Try “Only show yesterday’s records” or “Among those matches, find errors.” UClip filters the last matches, respecting any exclusions. Ask for a new search to start from all records. Follow-ups can include earlier questions, filters, counts and scan progress. UClip does not automatically attach the matching records.
- **Continue a scan.** If you stop a text or image scan or lose the connection, completed batches and their matches remain available in the current conversation. Enter `continue` to return to the confirmation button. Confirm within five minutes to resume at the unfinished batch.
- **Move matches to Trash.** Try “Delete text records containing ‘temporary’.” Keywords match text or file paths by default. You can also specify notes alone or both content and notes. Review the filters and items before confirming. Each batch can contain up to 100 unpinned records. Submit again if history changes or the five-minute preview expires.

#### Ask about an image or search by content

Choose a model that accepts images. Right-click an image, choose **Add to AI**, then select **Read text** or type a question. To compare screenshots, attach up to 12 images at once. Multiple images can total up to 4,194,304 pixels before resizing. UClip sends your question and the images in attachment order in one request. Attach text records and images in separate requests.

- Use `/image ruler` to find a drawing of a ruler. Use `/ocr ruler` to find that word in a screenshot. Enter `/ocr` by itself to find images containing any readable text. Both start locally without sending the keyword. To combine filters, try “Find images of rulers copied from Firefox yesterday”. The model receives your question to choose the filters.
- Local matches appear immediately. You can skip the remaining images or choose how many to check. Once you confirm, UClip groups images in history order by size, sending up to 12 small images per request. UClip scales down large images and displays new matches as each batch finishes. Approving another 12 or 48 images advances to the next group. After cancelling or closing the assistant, reopen the search to check new and unfinished images. UClip skips previously checked images for that search, including misses.
- UClip saves descriptions, object tags and visible text on this device for each image checked during a search. Future searches match whole tags or text fragments, ignoring case. Press **Space** on an image to view or clear **AI image notes**. These notes stay separate from your own notes and are excluded from sync.

Normal capture and search do not call a model. Check that you trust the configured service before sending prompts, attaching content or confirming an image scan.

### Plugin Market

Open **Settings → Plugin Market** on the desktop to install, disable, or uninstall plugins. UClip includes an offline catalog and accepts local `.uclip-plugin` packages. Check the author, input scope, and actions before installing a package from a trusted source. WebAssembly packages run locally in a sandbox without network or history browsing access. The built-in OCR plugin uses a local recognition engine.

Search for a plugin by name or action, or filter the list by installed plugins and available updates. Expand a row to review its permissions and actions. After installation, click the gear to configure the plugin. Changes are saved automatically.

When you open Plugin Market, builds with a verification key check the [latest stable GitHub release](https://github.com/UClipbot/uclip-plugin-market/releases/latest) in the background. Select **Check GitHub** to refresh. The request carries no clipboard content. Choose a download button to install a new plugin or a newer version. Bundled and installed plugins remain available offline and after verification failures. Online updates cannot replace local imports.

Separately downloaded plugins run locally. Built-in AI actions require an exact match with the bundled package. For a custom build set `UCLIP_MARKET_PUBLIC_KEY` to the publisher's standard Base64-encoded 32-byte Ed25519 public key at build time. GitHub Actions reads the repository variable of the same name. Builds without a key use only the offline catalog.

- **Copy as File** puts text or a color image on the clipboard as a pasteable TXT or PNG file.
- **Text Cleanup** rejoins paragraphs or removes excess spaces, blank lines and duplicate lines.
- **Table Converter** converts Excel clipboard text, CSV, Markdown tables and flat JSON object arrays.
- **JSON Toolkit** formats, minifies, quotes, unquotes and validates JSON. Formatting preserves key order and numeric literals.
- **URL Toolkit** extracts links, strips known tracking keys, encodes and decodes URL components and parses ordered query pairs.
- **Timestamp Converter** converts Unix seconds and milliseconds, UTC and Beijing time. Up to ten digits means seconds. Longer integers mean milliseconds. Dates without offsets use UTC+08:00.
- **Case Converter** converts identifiers to camelCase, PascalCase, snake_case, kebab-case or CONSTANT_CASE.
- **Text Extractor** finds emails, mainland Chinese mobile numbers, IPs, links or numbers in source order.

For these eight tools choose local processing or AI in the menu on a text item. Local operations work offline. The AI option sends the complete text (up to 64 KiB) to your configured service for review before copying. For a TXT file, AI tidies the layout. Shortcuts for these eight tools run locally.

- **Privacy Redactor** masks common phones, ID numbers, email addresses and credentials locally. Check the preview before copying it or sending it for AI review. Rules can miss sensitive information.
- **Image Toolkit** compresses images to JPEG, halves dimensions to transparent PNG, converts to high-quality JPEG or makes a one-page PDF. JPEG and PDF flatten transparency onto white. Limit of 4,194,304 pixels and 16 MiB of PNG data. AI receives only dimensions, whether transparency is present and your stated goal. Confirm the suggested preset to generate the file locally.
- **Base64 Codec** encodes text or a PNG as Base64, Base64URL or a data URL. Decoding copies text, an image or a file immediately. You can also request text or a file explicitly. Raw UTF-8, PNG and decoded data are limited to 16 MiB. Encoded text including headers and line breaks can occupy up to 22 MiB. Use the notification to preview, copy as a file or save the original bytes. Dismissing it leaves the clipboard intact. Results stay out of history.
- **Offline OCR** is an optional built-in plugin. After installation, right-click an image and choose **Extract text (OCR)**. It copies the recognized text and makes the image searchable locally. Windows uses Windows OCR and macOS uses Vision. On Linux, install Tesseract and the appropriate language packs. Disabling or uninstalling the plugin stops new recognition and preserves existing search results. The AI assistant’s `/ocr` command is separate.
- **Clip Item Encode** generates a QR code from one selected text record. Choose **Generate QR Code** from its menu. Oversized text triggers an error without truncation.
- **QR Scanner** reads an image record from its menu. To scan the display under the pointer, open **More → Screen · Scan QR Code**. UClip briefly hides its main window. Wayland uses the system screenshot dialog. Keep one QR code in view.

You can copy QR results or save them as new records. URLs appear as plain text. Each plugin card lets you record or clear a shortcut for a single selected record in the main list. QR Scanner also supports a global screen shortcut. Shortcuts start unassigned. Disabling a plugin releases its shortcuts until you enable it again.

The sibling project `../uclip-plugin-market` contains the plugin sources and build scripts. To refresh the catalog, run `npm run build && npm test` there and copy `market/index.json` to `src-tauri/plugin-market/index.json` here before rebuilding the desktop app. The app builds independently from the checked-in snapshot.

#### Translate

Install and enable **Translate** in **Settings → Plugin Market**. Configure and enable a local CLI or API connection in **Settings → AI**.

- **Translate a record** by choosing **Translate** from a single text item's menu or using the in-app shortcut set on the plugin card. Pick a target and click **Translate**. Automatic mode translates Chinese to English and other languages to Simplified Chinese.
- **Translate a selection** by assigning a global shortcut or enabling the floating button on the **Translate** card in Plugin Market. Changes are saved automatically. Both gestures start off and can coexist. Select text in another application, then press the shortcut or click Translate. Selecting alone sends nothing. Installing the plugin restores selection settings saved before the upgrade. Disabling it releases the shortcut and hides the button. Uninstalling clears the settings.
- X11 uses PRIMARY. Wayland requires primary selection or an accessible text control and lacks floating button placement. Windows relies on UI Automation. macOS requires Accessibility permission. For applications that do not expose selections, copy the text and translate its history item.

UClip sends the requested text (up to 64 KiB) to your configured service. The plugin supplies translation instructions and has no access to your AI key or selections in other apps. Preview the translation and click Copy to write it to the clipboard. Closing the dialog cancels a pending request.

## Encrypted Sync

Keep history synchronized across devices without a central UClip account. LAN sync and remote storage run independently and can be combined.

| Transport | Best For | Authentication & Security |
| --- | --- | --- |
| **Local Network (LAN)** | Devices on the same IPv4 network (~1s cycle) | Single-use 8-digit pairing code (2 min TTL), direct encrypted sync |
| **WebDAV** | Self-hosted async sync (e.g., Nextcloud) | HTTPS + HTTP Basic; encrypted archives |
| **SFTP** | Existing SSH/Linux servers | Password auth + SSH host key SHA-256 fingerprint verification |
| **Google Drive** | Async cloud sync | OAuth access token (`drive.appdata` scope) + optional HTTP CONNECT proxy |
| **OneDrive** | Async cloud sync (personal Microsoft account) | OAuth access token (`Files.ReadWrite.AppFolder` scope) + optional HTTP CONNECT proxy |

### Sync devices by QR code

On either device, open **Settings → Sync → Device sync** and choose **Show QR code**. On the other device on the same LAN, scan the code or select its image. Check the address and fingerprint, then choose **Sync now**. Choose **Sync again** within 10 minutes of generation. Stop sharing or leave the desktop sharing page to end the invitation early. Only show the code to devices you trust.

The devices merge up to 100 recent unique clips, including text up to 64 KiB and images up to 4,194,304 pixels. Desktop history is preserved. Pinned, filed and local-only desktop records are excluded. By default, scanning leaves sync groups unchanged and shares no group keys or server credentials.

To connect Android to your existing SFTP or WebDAV storage, enable **Offer WebDAV or SFTP settings to Android after approval** before showing the code. On Android, scan it and select **Receive file sync settings**. Compare the six digits, then approve on desktop within 30 seconds. Verify the destination and group on Android and enable sync. The QR contains only a short-lived invitation. The pinned TLS connection transfers the server password and group key once after approval. Cloud tokens and WebDAV connections with a custom trust certificate are excluded. File sync includes recent text, images and categories.

### Setup Steps
1. **Create & pair a group**: In **Settings → Sync**, create a sync group on one device and generate an 8-digit pairing code. Enter it on another device on the same network within two minutes. The one-time code transfers the sync key and saved WebDAV or SFTP credentials, except WebDAV profiles with custom certificates. Choose whether to **merge** existing local history or **replace** it with the group's history.
   - **Already using WebDAV but missing history?** Compare group IDs and storage locations in **Settings → Sync** on both devices. The same server can hold several encrypted groups. If the IDs differ, choose **Join existing sync group**. Enter an 8-digit code or run `uclip sync code` on the original device to get its long-term `uclip1-` key. Keep the key private. Neither the group ID nor the WebDAV password can recover it.
   - **Switching groups** keeps this device’s saved storage settings and certificate. Review the target group and storage location. UClip backs up the local library before switching and leaves the old group’s server data intact. **Switch and keep old clips local** receives incoming history and shares collections and new clips. Merging also shares existing syncable clips. Local-only clips and file references from other devices in the previous group stay local.
2. **Automatic LAN coordination**: Devices discover each other on the same IPv4 network. The elected host coordinates changes roughly every second while online, and another online device takes over automatically if the host leaves. Allow UClip through your local-network firewall.
3. **Configure Server Storage (optional)**:
   - Configure **SFTP** or **WebDAV** with system trust before generating the pairing code to transfer credentials automatically.
   - For **WebDAV with a temporary certificate**, enter the HTTPS folder URL and enable **Trust self-signed or private CA certificate**. Choose a file or paste a single PEM certificate (up to 8 KiB), enter the credentials again and save. Use the private CA certificate or a valid self-signed server certificate (`CA:FALSE`). The server certificate's SAN must cover the hostname or IP in the URL. Keep private keys on the server.
   - Custom trust applies only to this WebDAV connection on this device, for both history and file transfers. Import a replacement self-signed certificate when it changes. Turn the option off and save to restore system trust. The CLI accepts the PEM text in the optional `trustedCertificatePem` field of the JSON passed to `uclip sync remote`.
   - For **Google Drive** or **OneDrive**, select the provider in **Server storage** on each paired device using an access token from the same cloud account and OAuth app, add an HTTP CONNECT proxy if needed, test the connection, and save.
   - Click **Sync now** to trigger an immediate sync.
4. **Paste files from another device**: Select a remote file record and copy or paste as usual. UClip fetches the original file or folder (up to **256 MiB**) from the online source device over LAN and caches it locally (cached copies older than 24 hours are cleaned at startup or before a later transfer).
5. **Transfer small files through server storage.** Configure the same WebDAV, SFTP, Google Drive (including gwscli), or OneDrive storage on both devices in the group. On the source device, open a shared file record’s preview or **More** menu and choose **Upload to server**. Once the record syncs, choose **Download from server** on the other device. The source can be offline.
   - Ordinary sync shares only file references. To upload, select a record containing regular files with distinct, portable names, up to **10 MiB** in total. Folders and symlinks are excluded.
   - Choose a save location for a single file or a destination folder for multiple files. A batch stops if any name already exists.
   - UClip encrypts file contents and names with the group key and stores each snapshot as an opaque `.ufile` object. Editing the originals, deleting the record, or emptying Trash leaves the server copy unchanged.
   - On the source device, choose **Delete from server** in the preview or **More** menu and confirm. This removes all files in that upload. Your history, local files, and previous downloads stay intact. You can upload again from the same record.

<details>
<summary><strong>Sync protocol, conflict rules & safety backups</strong></summary>

- **Pre-replace safety backup**: Replacing local history first writes a verified backup into `clip-history-backup-*` inside your data directory. Use **Open data directory** (or **Open config and database folder**) in **Settings → Sync** to locate it, and inspect or export it with `uclip --data-dir <backup-folder>`.
- **Ordering & conflicts**: Within pinned and unpinned groups, ordering uses the latest capture, save, or successful automatic paste. Updated clients merge paste timestamps independently of edits. Conflicts across edits, moves to Trash, and restores keep the latest operation. **Permanent deletion always takes precedence** for the same record, including over offline restores.
- **Protocols & limits**: LAN sync uses **protocol v4**; remote storage uses **encrypted archive manifests v5**. Shared history has a **2 GiB** payload limit (view current usage in **Settings → Sync**) and is retained across devices independently of local per-tab capture limits.
- **WebDAV upload behavior**: Nextcloud servers advertising bulk upload receive encrypted history objects in batches; other WebDAV servers use bounded concurrent uploads. All clients share the same archive format and reuse objects already verified on the server.

</details>

## Command Line & Headless Sync

Each package includes the `uclip` command.
- The Linux `.deb` and `.rpm` packages install `uclip` on your `PATH`.
- For AppImage, run `./UClip_*.AppImage --appimage-extract usr/bin/uclip` and use `./squashfs-root/usr/bin/uclip`.
- For `.tar.gz`, run `./uclip` in the extracted directory or add that directory to `PATH`.
- **Windows**: Run `uclip.exe` from the UClip installation directory.
- **macOS**: `/Applications/UClip.app/Contents/MacOS/uclip`
- **CLI-only from source**: `cargo install --locked --path crates/uclip-cli`

History and headless sync commands work without a display server.

### Everyday CLI Usage

```bash
# Save, list, search, inspect, copy, and move to Trash
printf 'A note\n' | uclip save
uclip list
uclip search note --full
uclip get latest
uclip copy --file ./notes.txt
uclip delete <UUID>
```

`uclip list` prints the position, content modification time (UTC), UUID, type, and preview, separated by tabs. The time shows when the record was captured or saved until its content is edited. Use the one-based position with `uclip get --position`, and pass the same `--collection` to both commands when listing a collection. Use `uclip list --json` for structured output.

### Preview images in the terminal

Find an `image` record with `uclip list`. If it is at position 3, run `uclip get --position 3` to view it. In `uclip i`, selecting an image shows it on the right in wide windows. Press `v` or Tab for a full-screen preview. Press Esc to return.

On the first image preview, UClip queries the terminal for graphics support and cell size in pixels. It prefers inline PNG via Kitty or iTerm2 and also supports Sixel. The picker reuses the result for the session. If the query is inconclusive, UClip checks environment variables and falls back to truecolor half blocks. Inside a multiplexer such as tmux or screen, UClip uses Sixel only when the multiplexer advertises support.

To skip detection, try `UCLIP_IMAGE_PROTOCOL=ansi uclip get latest`. The options are `kitty`, `iterm2`, `sixel`, `ansi` and `plain` (ASCII).

Use `uclip get --position 3 > image.png` to save the full-size image. Pipes, redirection and `--raw` always produce PNG without preview escape sequences.

### Pick a history item in the terminal

Run `uclip interactive` (short form `uclip i`) to browse history. Browsing and searching include text, images, and files by default. Try searching for a file name or an image note. The picker starts in **Vi normal mode** regardless of the desktop setting. Pass `--no-vi` to type a search directly. You can also start with a query or use `--collection` to limit results to a collection by name or UUID.

```bash
uclip i
uclip i --no-vi
uclip i 'meeting' --collection 'Work'
uclip i --regex 'https?://'
```

Results are numbered from 1 across pages. Each search or collection has its own numbering. In Vi normal mode, the status line below the search box shows the keys as you type and briefly displays the completed command.

| Vi keys (default) | Action |
| --- | --- |
| `j` / `k`, `gg` / `G` | Move down or up, jump to the first or last result |
| `12G` or `12gg` | Jump to result 12 or to line 12 in full-screen preview |
| `3j` / `3k` | Move down or up 3 results or preview lines |
| `h` / `l`, ← / → or Ctrl+B / Ctrl+F | Page backward or forward |
| Ctrl+U / Ctrl+D | Move up or down half a page |
| `/` | Clear the previous query and start a new search |
| `i` | Edit the existing query. While searching, ← / → move the cursor, Ctrl+U clears the query, and Esc returns to the list and keeps the query |
| `v` or Tab | Toggle full-screen preview. Use the same movement keys to scroll, or Esc or `q` to return to the list |
| `yy` or Enter | Copy the selection to the system clipboard and exit. With Zsh integration, text goes to the prompt |
| Esc | Cancel a pending count, `g`, or `y` first. In the normal-mode list, clear the query or exit if it is empty |
| `q` | Quit from the normal-mode list. Ctrl+C cancels at any time |

Arrow keys, PgUp / PgDn, Home / End, Tab, and Ctrl+R also work in Vi mode.

| Direct input (`--no-vi`) | Action |
| --- | --- |
| Type / paste, ← / →, Backspace / Delete | Edit the search query in the list |
| ↑ / ↓, PgUp / PgDn, Home / End | Move by item, page, or jump to ends |
| Tab | Open or close the full-screen preview. Scroll with ↑ / ↓ or the page keys. Return to the list to edit the query |
| Ctrl+U, Ctrl+R | Clear the query or refresh history |
| Enter | Select and exit as in Vi normal mode |
| Esc, Ctrl+C | Esc closes the preview, clears the query, or quits. Ctrl+C cancels at any time |

Press F1 for keyboard shortcuts. In Vi normal mode or a preview, you can also press `?`. When editing a query, `?` enters a literal question mark. Esc closes help and restores your place.

In terminals at least 80 columns wide and 8 rows tall, the list appears on the left. The right pane follows the selection and shows text, file paths, notes or images. Smaller windows show just the list. Tab opens the full preview at any size. After a search, previews open near the match. Previews show up to 128 KiB of text and 4,096 lines. Selecting uses the full record.

Ctrl+R refreshes the list and finds the selected record by UUID. If history changes while you browse, the next page change, preview, or confirmation refreshes the list. Check the selection and confirm again. If the record has left the results, use the arrow keys to select another one first.

#### Enable Tab completion and Zsh prompt insertion

Run this command in Zsh to enable integration. Add it to `~/.zshrc` to enable it in new terminals.

```zsh
source <(command uclip shell zsh)
```

At the prompt, press Tab to complete subcommands and options. Try `uclip inter` for `uclip interactive` or `uclip i --no-v` for `uclip i --no-vi`. Inside the picker, Tab still toggles the preview.

Run `uclip i` at the Zsh prompt. Use `j` / `k` to choose a record or `/` to search. Press Enter to select and exit, even during a search. You can also select with `yy` in normal mode. Text goes to the next command line for editing. Press Enter again to run it. Images and files go to the system clipboard.

Run `command uclip i` to copy text to the system clipboard too. Scripts, pipes, redirections, help, and explicit output flags keep their usual behavior.

In Bash, run `source <(uclip completion bash)` to enable Tab completion. Add the line to `~/.bashrc` to enable it in new terminals.

#### Output without touching the system clipboard

Use `--print-id` to print the UUID. With `--print-text`, the picker lists only text records and writes the exact text, including trailing newlines, to redirected stdout. During a Vi search, Enter selects the current match with `--print-text` and returns to the list for clipboard copy or `--print-id`. Both stdin and stderr must be terminals. Canceling produces no output.

```bash
id=$(uclip i --print-id)
uclip i --print-text > selection.txt
```

### Headless Encrypted Sync Peer

Run a foreground sync service (handles `Ctrl+C` and Unix `SIGTERM`, ready for `systemd` or any supervisor):

```bash
uclip sync create
uclip sync code
uclip serve
```

Join an existing group by piping the 8-digit LAN code or long group key to `uclip sync join`, inspect saved config (without credentials) with `uclip sync status`, or configure remote storage via stdin (`uclip sync remote --help`):

```bash
# Example Google Drive / OneDrive profiles (placeholder tokens)
printf '%s\n' '{"kind":"google_drive","accessToken":"ya29.fake-example-token","proxyUrl":"http://127.0.0.1:8080"}' | uclip sync remote
printf '%s\n' '{"kind":"one_drive","accessToken":"eyJ.fake-example-token"}' | uclip sync remote
```

<details>
<summary><strong>CLI flags, profiles, exit codes & headless cloud tokens</strong></summary>

- **Selectors & formats**: `get` accepts a UUID, `latest`, `--position` (1-based), or `--index` (0-based). Terminal text output escapes control characters except newlines and tabs. `--raw` prints exact bytes without an extra newline. Images display in the terminal by default. File references print as a JSON path array.
- **Queries & input**: `list` and `search` support `--collection` (name or UUID), `--limit`, and `--full` (JSON Lines with complete content from one snapshot). `save` / `copy` accept `--image`, `--file`, or repeated `--reference` flags. Generate shell completions with `uclip completion bash` or `uclip completion zsh`.
- **Exit codes** (diagnostics go to `stderr`): `0` success (including empty search), `1` general error, `2` invalid input, `3` missing data, `4` conflict or busy library.
- **Library profiles**: Uses the matching desktop build profile by default. Override with `--dev` (`tauri:dev` library), `--portable` (`uclip-data` next to the binary), or `--data-dir` / `UCLIP_DATA_DIR` (absolute path; on Unix, keep the directory private to your user). Writing to the system clipboard requires a supported desktop session; remote file references still require desktop LAN retrieval. On X11, oversized payloads return `limit_exceeded`.
- **CLI language**: Follows `LC_ALL`, `LC_MESSAGES`, `LANG` (or OS display language on Windows/macOS). Override with `UCLIP_LANG=zh-CN`, `en`, or `system`. Data output and exit codes are language-independent.
- **Cloud token storage & headless injection**: Cloud profiles run a preflight check before saving and support optional `proxyUrl` (`http://host:port`). On Linux, saving tokens uses `secret-tool` (`libsecret-tools` on Debian/Ubuntu) and an active Secret Service. On headless servers, omit `accessToken` and inject via `UCLIP_GOOGLE_DRIVE_TOKEN` / `UCLIP_GOOGLE_DRIVE_TOKEN_FILE`, `UCLIP_ONEDRIVE_TOKEN` / `UCLIP_ONEDRIVE_TOKEN_FILE`, or `UCLIP_SYNC_CLOUD_TOKEN` / `UCLIP_SYNC_CLOUD_TOKEN_FILE`. To renew an expired token, re-run `uclip sync remote` or update the injected token and restart `uclip serve`.
- **Sync process discipline**: LAN discovery uses IPv4 multicast with the same host election as desktop peers. Run only one sync process per library and stop it before changing sync settings.

</details>

## Backup & Migration

### Export & Import Archive (JSONL)

`import` previews changes by default. Exit UClip before running `--apply`; UClip creates a verified SQLite backup in the library directory before modifying data. Supports `--data-dir`, `--dev`, and `--portable`.

```bash
uclip export --output history.jsonl
uclip import --input history.jsonl
uclip import --input history.jsonl --apply
```

### Migrate from Cliporax

Open UClip once to initialize its library, exit both apps, then run the migration script with **Python 3.11+**:

```bash
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db"
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db" --apply
```

<details>
<summary><strong>Archive format, backup restore & Cliporax migration options</strong></summary>

- **Plaintext archive**: `export` includes text, images, local file references, collections, pins, timestamps, and Trash—**keep the file private**. Remote file references from other devices are omitted.
- **Safe import & restore**: Import preserves record IDs, skips already present or permanently deleted IDs, and rolls back completely on capacity or collection-name conflicts. To restore a pre-import backup, stop UClip and any headless sync service, move the current database and its SQLite sidecars (`-wal` / `-shm`) out of the library directory, and copy the backup file to `foundation.sqlite3`.
- **Cliporax script flags**: Omit `--source` to read the default Cliporax installation. Use `--source-platform windows|macos|linux` for cross-OS backups, `--source-id <id>` (reused across runs) if the source lacks a device ID, and `--uclip <path>` if `uclip` is not on `PATH`. Sensitive, damaged, oversized, or path-incompatible entries are reported as skipped. Original files must exist at their recorded paths. App settings, sync credentials, and plugin data remain in Cliporax.

</details>

## Development & Packaging

### Prerequisites & Run from Source

Install **Node.js**, **Rust**, and the [Tauri build prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS:

```bash
npm ci
npm run tauri:dev
```

For a fast in-memory UI preview in the browser (persists only language and theme; reloads reset sample records):

```bash
npm run dev
```

### Local Linux User Install

From a terminal inside your Linux desktop session (with build prerequisites installed):

```bash
./scripts/install.sh
```

Builds UClip, installs it for your user without `sudo`, adds **UClip** to your applications menu, and starts it. Re-run after pulling updates to replace and restart the installed build cleanly.

### Build Installers

```bash
npm run package
```

Build on the target OS. Linux produces `.deb`, AppImage, `.rpm` and `.tar.gz` by default. Use `npm run package -- --bundles rpm,tar.gz,appimage` to select specific formats. Windows produces an NSIS installer. macOS produces `.app` and `.dmg`.

<details>
<summary><strong>Platform packaging notes & GitHub Actions releases</strong></summary>

- **Windows**: The NSIS setup (`bundle/nsis`) reuses the system WebView2 Evergreen Runtime (downloading it during setup if missing) and links the MSVC C runtime statically.
- **Linux packages** use the Ubuntu 22.04 CI baseline. The package manager resolves dependencies for `.deb` and `.rpm`. AppImage bundles desktop libraries and uses the system's `glibc`. The `.tar.gz` build uses GNU tar to pack just `uclip-desktop` and `uclip` into a single directory.
- **macOS**: App bundles use the system `WKWebView`. Tauri signs the app with an ad hoc signature by default before creating the DMG. CI verifies the app signature inside the mounted image. Downloaded builds may still trigger a Gatekeeper warning. For distribution with a Developer ID, set `APPLE_SIGNING_IDENTITY` and configure [Apple notarization](https://v2.tauri.app/distribute/sign/macos/).
- **GitHub Actions packaging & preview releases**:
  - From a clean, up-to-date `main`, run `npm run release -- <version> --package-only` to bump versions and build all six packages for Linux, Windows and macOS Apple Silicon in **UClip CI**.
  - Track progress with `npm run release:watch -- <version>` (add `--once` for a single check).
  - Run `npm run release -- <version>` to publish a verified GitHub preview release (also works to promote a `--package-only` build). See the full [release procedure](AGENTS.md).

</details>
