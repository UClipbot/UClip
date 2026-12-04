# UClip

English | [Simplified Chinese](README.zh-CN.md)

UClip is a local-first clipboard manager. Save what you copy, then quickly search, organize, and paste it again. History is stored locally, with optional encrypted sync.

## Features

- **Clipboard history**: Keep text, images, and file or folder references across restarts.
- **Sync**: Merge encrypted history across devices over the local network, WebDAV, SFTP, Google Drive, or OneDrive.
- **Quick search**: Search by content and type, with regular expression support.
- **Copy and paste**: Copy history back to the clipboard. Linux X11 also supports pasting into the original app.
- **Capture controls**: Pause or resume capture, set exclusion rules, and keep up to 30,000 local records per tab by default. Each collection and unfiled history have their own count.
- **Manual entries**: Create text records for snippets you use often.
- **Pins and deduplication**: Keep useful content pinned and remove its unpinned duplicates from the pinned view.
- **Collections**: Create and rename collections, and move or copy records between them.
- **Trash**: Restore deleted records, permanently delete selected records, or empty Trash.
- **Hover previews**. Hover over a history item for 1.5 seconds to see its text, image, or file references and latest capture or save time in a separate, resizable window. The preview opens without taking focus. Click it to keep reading, or press Esc to close it.
- **Custom shortcuts**: Adjust search, copy, preview, delete, and navigation shortcuts.
- **Desktop integration**: Show the window from the tray or a shortcut, keep it always on top, pin it to prevent hiding on blur, and launch at login.
- **Interface languages**: Simplified Chinese and English. The default follows your system language; change it in **Settings → Appearance → Language**. Your choice persists across restarts.
- **Appearance**: Light and dark themes and matching rounded window frames across desktop platforms. The main window can use the system title bar on macOS and Linux.

## Usage

1. Launch UClip. Capture starts automatically; you can pause or resume it in **Settings → Capture**. Your choice is saved across restarts.
2. Copy content in other apps. New copies appear in your history.
3. Open UClip from the target app with its main-window shortcut. On Linux X11 the default is Ctrl+Shift+V.
4. Select one record and press Enter to paste it into the original app. If automatic paste is unavailable, UClip copies the record for manual paste.

Use Ctrl+C on Windows and Linux or ⌘C on macOS to copy selected records. Right-click a record to access actions such as viewing its full content, organizing it, or deleting it.

The desktop app runs as a single instance. Launch it again to bring the existing window forward. The development build from `npm run tauri:dev` can run alongside the installed app. On Linux, single-instance detection requires a session D-Bus.

In **Settings → Shortcuts**, configure the main window and Quick Paste panel under **Global shortcuts**. Edit search, paste and navigation in the **Window shortcuts** group on the same page. In Quick Paste, press **1–9** to select a recent item (3–9 items, configured in **Settings → Desktop → Items shown in Quick Paste**, default 5). Use the main-window shortcut to expand the panel. You can also press the panel shortcut's final key again if it is a letter or another non-digit key. To include pinned items, use **Settings → Desktop → Show pinned items in Quick Paste**.

File records store references. The original files must still exist when you use them.

Search and filters are shown by default. Change this in Settings → Appearance.

## Sync history

1. In **Settings → Sync**, create a group on one device and generate an eight-digit pairing code. Enter the code on another device on the same network within two minutes. The code can be used once and securely transfers the sync key and any saved WebDAV or SFTP credentials. Choose whether to merge existing history or replace it with the group's history.
2. Devices discover each other on the same IPv4 local network. The host coordinates changes directly, on a roughly one-second cycle while both devices are online. Another online device takes over when the host leaves. Keep local network access enabled for UClip in your firewall.
3. If devices are online at different times, configure **WebDAV** or **SFTP** under **Server storage** before generating the pairing code. WebDAV uses HTTPS and supports HTTP Basic authentication. SFTP uses password authentication and verifies the SSH host key against the SHA-256 fingerprint you provide. The server stores encrypted history, and local network sync runs independently of server storage.
4. To paste a file from another device, select its item in history and copy or paste it as usual. UClip retrieves the original from the online source over the local network. Transfers support regular files and folders, up to 256 MiB per paste. UClip caches received copies locally and removes copies older than 24 hours at startup or before a later transfer.

For Google Drive or OneDrive, choose the provider in **Server storage** on each paired device. Use an access token for the same cloud account and OAuth app on every device. Google Drive uses the `drive.appdata` scope. OneDrive uses a personal Microsoft account with the `Files.ReadWrite.AppFolder` scope. Enter an HTTP CONNECT proxy address here if needed, then test the connection and save.

Replacing local history first saves a verified copy in a `clip-history-backup-*` folder inside the data directory. Use **Open data directory** in Sync settings to find it. The backup is a separate library that can be read or exported with `uclip --data-dir <backup-folder>`.

Synced items are ordered by capture or save time within the pinned and unpinned groups. A conflict between edits, moves to Trash, and restores keeps the latest operation. Permanent deletion takes precedence for the same record, including restores made while a device was offline. LAN sync uses protocol v4. Remote storage uses encrypted archive manifests v5. Shared history has a 2 GiB payload limit. See **Settings → Sync** for the shared history usage on this device. Synced items are retained across devices independently of the local capture count setting.

Nextcloud WebDAV servers that advertise bulk upload receive encrypted history objects in batches. Other WebDAV servers use a limited number of simultaneous uploads. Sync resumes from objects verified on the server and keeps the same archive format across clients.

In **Server storage**, choose **Sync server storage now** to request an immediate sync with the configured server.

In **Settings → Sync**, choose **Open config and database folder** to locate the current desktop library.

## Common shortcuts

| Action | Default shortcut |
| --- | --- |
| Show or hide search and filters | Ctrl/Cmd+F |
| Settings | Ctrl/Cmd+, |
| Paste one selected record, with copy as a fallback | Enter |
| Copy the selection | Ctrl/Cmd+C |
| View full content | Space |
| Delete selected record | Delete |
| Go back, clear search, or hide window | Esc |

## Platforms

| Platform | Current status |
| --- | --- |
| Linux X11 | Natively verified on Linux Mint 22; capture and automatic paste are supported |
| Linux Wayland | Local UI and history queries verified; capture and automatic paste are not supported yet |
| Windows / macOS | Platform adapters exist; native acceptance testing is pending |

UClip is in development. See [Back up or migrate history](#back-up-or-migrate-history) for archive import and Cliporax migration.

## Command line and headless synchronization

The desktop installers include the `uclip` command. A Linux deb installs it on the system path. On Windows, run `uclip.exe` from the UClip installation directory. On macOS, use `/Applications/UClip.app/Contents/MacOS/uclip`. To install it without the desktop app, use the Rust and C build toolchain below. History and headless sync commands can run without a display server.

```bash
cargo install --locked --path crates/uclip-cli
printf 'A note\n' | uclip save
uclip list --json
uclip search note --full
uclip get latest --raw
uclip copy --file ./notes.txt
```

Use `uclip delete <UUID>` with a record ID from `uclip list` to move it to Trash. You can restore it from Trash in the desktop app.

`get` accepts a UUID, `latest`, `--position` (one-based), or `--index` (zero-based). Text displayed in a terminal escapes control characters except newlines and tabs. Use `--raw` for the original text bytes with no added newline. Images are read as PNG, and file references are read as a JSON array of paths. `list` and `search` accept `--collection` (name or UUID) and `--limit`. `--full` produces JSON Lines with complete content from one history snapshot. Use `--image` to read an image, `--file` to read text, or repeat `--reference` to save paths. `completion bash` and `completion zsh` generate shell completion scripts. Diagnostics go to stderr. Exit codes are `0` for success, `1` for other errors, `2` for invalid input, `3` for missing data, and `4` for conflicts or a busy library. An empty query result succeeds with zero rows.

The default library follows the desktop installation for the same build profile. `--dev` selects the `tauri:dev` library, `--portable` selects a profile under `uclip-data` beside the executable, and `--data-dir` or `UCLIP_DATA_DIR` selects an absolute library directory. On Unix, use a directory private to the account running UClip. History access works without a GUI. Clipboard writes require a supported desktop session, and copying a remote file reference still requires the desktop's LAN retrieval path. On X11, content that exceeds the server's request size limit returns `limit_exceeded`.

CLI help and diagnostics follow the terminal locale (`LC_ALL`, `LC_MESSAGES`, then `LANG`) or the system display language on Windows and macOS. Chinese locales use Simplified Chinese, and other locales use English. Set `UCLIP_LANG` to `zh-CN` or `en` to choose a language, or to `system` for automatic selection. History output and exit codes are language-independent.

To keep an encrypted sync peer online, configure sync for the default library and start the service in the foreground:

```bash
uclip sync create
uclip sync code
uclip serve
```

Pass the eight-digit LAN code or the long group key from `uclip sync code` to `uclip sync join` through stdin. `uclip sync remote < profile.json` accepts WebDAV, SFTP, Google Drive, or OneDrive profiles through stdin. Use `uclip sync remote --help` for the format, and `uclip sync status` to inspect saved settings without credentials.

Google Drive and OneDrive profiles run a preflight account and archive check before saving, store access tokens in the system credential store, and support an optional HTTP CONNECT `proxyUrl` (`http://host:port`; omit for direct routing). Example using a fake placeholder token:

```bash
printf '%s\n' '{"kind":"google_drive","accessToken":"ya29.fake-example-token","proxyUrl":"http://127.0.0.1:8080"}' | uclip sync remote
printf '%s\n' '{"kind":"one_drive","accessToken":"eyJ.fake-example-token"}' | uclip sync remote
```

On Linux, saving a token through Settings or the CLI uses `secret-tool` (from `libsecret-tools` on Debian and Ubuntu) and an available Secret Service. For headless servers, omit `accessToken` and provide a token via `UCLIP_GOOGLE_DRIVE_TOKEN` / `UCLIP_GOOGLE_DRIVE_TOKEN_FILE`, `UCLIP_ONEDRIVE_TOKEN` / `UCLIP_ONEDRIVE_TOKEN_FILE`, or `UCLIP_SYNC_CLOUD_TOKEN` / `UCLIP_SYNC_CLOUD_TOKEN_FILE`. To renew an expired token, run `uclip sync remote` again with a new token, or update the injected token source and restart `uclip serve`.

LAN discovery uses IPv4 multicast, and the headless peer follows the same host election as desktop peers. Run one sync process per library and stop it before changing sync settings. `serve` handles Ctrl+C and Unix SIGTERM, so a service manager can supervise it directly.

## Back up or migrate history

Use a current UClip CLI. For an existing standalone library, `import` previews the result by default. Exit UClip before using `--apply` to import and create a verified SQLite backup in the library directory. The commands use the selected UClip profile, including `--data-dir`, `--dev`, and `--portable`.

```bash
uclip export --output history.jsonl
uclip import --input history.jsonl
uclip import --input history.jsonl --apply
```

The plaintext archive includes text, images, local file references, collections, pins, timestamps, and Trash. Keep it private. File references from other devices are omitted because they require a connection to the original device. The import preserves record IDs and skips IDs already present or permanently deleted in the destination. Capacity and collection-name conflicts roll back the import. To restore the pre-import backup, close UClip and any headless service, move the current database and its SQLite sidecars out of the library directory, and copy the backup to `foundation.sqlite3`.

To migrate from Cliporax on Windows, macOS, or Linux, open UClip once to initialize its library, then exit both apps before running the script with Python 3.11 or newer.

```bash
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db"
python scripts/migrate-cliporax.py --source "/path/to/cliporax.db" --apply
```

Omit `--source` to use the standard Cliporax installation. For a backup from another OS, specify `--source-platform windows`, `macos`, or `linux`. If the source has no device ID, choose a stable `--source-id` and reuse it on later runs. The script reports skipped records, including items marked sensitive, damaged or oversized payloads, and incompatible file paths. File references require the original files at their recorded paths. App settings, sync credentials, and plugin data stay in Cliporax. Use `--uclip` if the current CLI is outside your PATH.

## Run from source

Install Node.js, Rust, and the [Tauri build prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, then run:

```bash
npm ci
npm run tauri:dev
```

Use `npm run dev` for the in-memory browser preview. The browser remembers only language and appearance preferences; reloading resets sample records.

## Install locally on Linux

With the build prerequisites above, run `./scripts/install.sh` from a terminal in your Linux desktop session. The script builds UClip, installs it for your user without `sudo`, adds **UClip** to the applications menu, and starts it. Run it again after updating the source. Once the build is ready, the script closes the running copy of this installation and starts the newly installed build.

## Build installers

```bash
npm run package
```

Build on the target operating system: Linux produces deb and AppImage packages, Windows produces an NSIS installer, and macOS produces app and dmg bundles.

The Windows installer reuses the system's WebView2 Evergreen Runtime and downloads it during setup if it is missing. The MSVC C runtime is statically linked into UClip. Run the setup executable from the `bundle/nsis` directory to install UClip.

Linux deb packages declare the GTK, WebKitGTK, and tray dependencies for the package manager. AppImage includes those libraries and still uses the host's glibc. Build Linux distribution packages on the oldest target distribution you support, using the packaging workflow's Ubuntu 22.04 build environment as a baseline. macOS app bundles use the system's WKWebView.

## Build installers in GitHub Actions

From a clean, up-to-date `main`, run `npm run release -- <version> --package-only` to bump the version and push the version commit to `main`. A single **UClip CI** run checks and builds installers for Linux, Windows, and both Apple Silicon and Intel Macs. Find the five installers in that run's artifacts.

Use `npm run release:watch -- <version>` to follow packaging, or add `--once` for its current status. Run `npm run release -- <version>` to request a GitHub preview release. GitHub Actions tags and publishes the verified build even if the local command exits after pushing the request. The same command can publish a version previously built with `--package-only`. See the [release procedure](AGENTS.md).
