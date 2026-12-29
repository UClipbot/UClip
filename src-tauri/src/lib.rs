mod ai;
mod autostart;
mod auxiliary_window;
#[cfg(target_os = "macos")]
mod ax;
pub mod clipboard;
#[cfg(target_os = "linux")]
mod clipboard_foreground;
mod clipboard_watch;
mod commands;
mod desktop;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod graphics;
mod hover_preview;
mod mobile_sync;
#[cfg(target_os = "linux")]
mod native_tray_menu;
mod paste;
mod paths;
mod pinned_image;
mod platform;
mod plugins;
mod quick_paste;
mod result_exclusions;
mod selection;
mod source_icons;
#[cfg(target_os = "linux")]
mod status_notifier;
mod sync_qr;
mod tools;
mod translation;
mod tray_menu;
#[cfg(target_os = "linux")]
mod wayland_portal;
mod window_frame;
use uclip_runtime::sync;
#[cfg(target_os = "linux")]
mod window_activation;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use uclip_core::{AppError, CoreService};

static EXIT_STARTED: AtomicBool = AtomicBool::new(false);

pub(crate) struct AppState {
    core: Result<CoreService, AppError>,
    ai: Option<std::sync::Arc<ai::Assistant>>,
    clipboard: Result<clipboard::ClipboardService, AppError>,
    sync: Result<sync::SyncService, AppError>,
    history_sequence: Arc<AtomicU64>,
    result_exclusions: result_exclusions::ResultExclusions,
}

/// Navigation is restricted independently from CSP/ACL. Never load clipboard HTML as a document.
fn local_navigation(url: &url::Url) -> bool {
    let local = match url.scheme() {
        "tauri" => url.host_str() == Some("localhost"),
        "http" | "https" => url.host_str() == Some("tauri.localhost") && url.port().is_none(),
        _ => false,
    };
    let development = cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(1420);
    (local || development) && url.username().is_empty() && url.password().is_none()
}

pub(crate) fn local_window<'a>(
    app: &'a tauri::AppHandle,
    label: &str,
    page: &str,
) -> WebviewWindowBuilder<'a, tauri::Wry, tauri::AppHandle> {
    app.state::<window_frame::ThemeReadiness>().track(label);
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
        .visible(false)
        .on_navigation(local_navigation);
    #[cfg(target_os = "windows")]
    let builder = builder.on_page_load(|window, page| {
        if matches!(page.event(), tauri::webview::PageLoadEvent::Started) {
            let _ = window.with_webview(|webview| {
                use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
                use windows_core::Interface;

                // SAFETY: with_webview runs on the owning UI thread with a live controller.
                let result = unsafe {
                    webview
                        .controller()
                        .CoreWebView2()
                        .and_then(|view| view.Settings())
                        .and_then(|settings| settings.cast::<ICoreWebView2Settings3>())
                        .and_then(|settings| settings.SetAreBrowserAcceleratorKeysEnabled(false))
                };
                if result.is_err() {
                    eprintln!("webview_browser_shortcuts_disable_failed");
                }
            });
        }
    });
    #[cfg(target_os = "windows")]
    if let Some(arguments) = app.state::<graphics::Preferences>().webview2_browser_args() {
        return builder.additional_browser_args(arguments);
    }
    builder
}

async fn register_main(handle: &tauri::AppHandle, shortcut: String) {
    let app = handle.clone();
    let value = shortcut.clone();
    let registered =
        tauri::async_runtime::spawn_blocking(move || desktop::register_shortcut(&app, &value))
            .await
            .is_ok_and(|r| r.is_ok());
    let state = handle.state::<desktop::DesktopState>();
    if state.preferences().is_some_and(|p| p.shortcut == shortcut) {
        state
            .shortcut_available
            .store(registered && !desktop::wayland(), Ordering::SeqCst);
    } else if registered {
        if let Ok(binding) = desktop::parse_shortcut(&shortcut) {
            let _ = desktop::unbind_shortcut(handle, binding);
        }
    }
}

pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let graphics = graphics::Preferences::initialize(&context.config().identifier);
    let mut builder = tauri::Builder::default()
        // Upstream requires single-instance to be registered before every other plugin.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let app = app.clone();
            if desktop::wayland() && args.get(1).is_some_and(|arg| arg == "--quick-paste") {
                tauri::async_runtime::spawn(async move {
                    if quick_paste::activate(&app, None).await.is_err() {
                        eprintln!("quick_paste_activation_failed");
                    }
                });
                return;
            }
            desktop::show_from_tray(&app);
        }))
        .manage(sync_qr::Camera::default())
        .manage(mobile_sync::Sessions::default())
        .manage(desktop::DesktopState::default())
        .manage(window_frame::ThemeReadiness::default())
        .manage(hover_preview::PreviewState::default())
        .manage(quick_paste::QuickPasteState::default())
        .manage(translation::State::default())
        .manage(pinned_image::PinnedImageState::default())
        .manage(auxiliary_window::SizeState::default())
        .manage(tray_menu::TrayMenuAnchor::default())
        .on_window_event(|window, event| {
            mobile_sync::window_event(window, event);
            desktop::window_event(window, event);
            auxiliary_window::window_event(window, event);
            quick_paste::window_event(window, event);
            tray_menu::window_event(window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            ai::ai_settings,
            ai::ai_codex_models,
            ai::save_ai_settings,
            ai::test_ai_connection,
            ai::open_ai_settings,
            ai::transform::ai_transform,
            ai::transform::copy_transform,
            translation::translation_settings,
            translation::update_translation_settings,
            translation::bubble::translate_button,
            ai::ai_generate,
            ai::ai_scan_images,
            ai::ai_local_search,
            ai::ai_recent_searches,
            ai::clear_ai_searches,
            ai::image_insight,
            ai::clear_image_insight,
            ai::cancel_ai,
            ai::confirm_ai_script,
            ai::confirm_ai_trash,
            ai::copy_ai_result,
            plugins::plugins_list,
            plugins::run_plugin,
            plugins::plugin_result,
            plugins::refresh_plugin_market,
            plugins::install_market_plugin,
            plugins::inspect_plugin,
            plugins::change_plugin,
            plugins::plugin_shortcuts,
            commands::get_settings,
            commands::sync_status,
            commands::sync_history_usage,
            commands::update_sync,
            commands::test_sync_remote,
            commands::sync_pairing_code,
            commands::prepare_sync_join,
            commands::remote_file_status,
            commands::upload_remote_file,
            commands::download_remote_file,
            commands::delete_remote_file,
            mobile_sync::start_device_sync,
            mobile_sync::device_sync_status,
            mobile_sync::stop_device_sync,
            mobile_sync::review_device_setup,
            mobile_sync::client::connect_device_sync,
            sync_qr::save_sync_qr,
            sync_qr::arm_sync_camera,
            sync_qr::read_sync_qr,
            commands::open_data_directory,
            commands::open_project_page,
            commands::update_settings,
            commands::set_ui_language,
            commands::history_query,
            tools::history_tools,
            commands::create_text,
            commands::text_line_counts,
            source_icons::source_icons,
            desktop::set_ai_panel_open,
            commands::clip_detail,
            commands::pin_preview_image,
            commands::clipboard_status,
            commands::import_current_clipboard,
            commands::update_capture_policy,
            commands::copy_clip,
            commands::change_clip_deletion,
            commands::change_clip_deletions,
            commands::purge_trash,
            commands::change_clip_pin,
            commands::update_clip_note,
            commands::deduplicate_pinned,
            commands::collections_list,
            commands::collection_counts,
            commands::create_collection,
            commands::rename_collection,
            commands::delete_collection,
            commands::transfer_clip,
            commands::transfer_clips,
            commands::editable_content,
            commands::edit_clip,
            commands::desktop_status,
            commands::set_hardware_acceleration,
            commands::update_desktop_preferences,
            desktop::set_global_shortcut_recording,
            commands::quick_paste_settings,
            commands::update_quick_paste_settings,
            quick_paste::quick_paste_snapshot,
            quick_paste::search_quick_paste,
            quick_paste::set_quick_paste_continuous,
            quick_paste::select_quick_paste,
            quick_paste::pin_quick_paste_image,
            quick_paste::change_quick_paste_pin,
            quick_paste::trash_quick_paste_item,
            quick_paste::edit_quick_paste,
            quick_paste::take_pending_quick_paste_edit,
            quick_paste::quick_paste_menu,
            quick_paste::quick_paste_file_status,
            quick_paste::open_quick_paste_item,
            quick_paste::take_pending_quick_paste_action,
            quick_paste::expand_quick_paste,
            quick_paste::fit_quick_paste,
            quick_paste::cancel_quick_paste,
            auxiliary_window::resize_auxiliary_corner,
            auxiliary_window::window_resize_available,
            auxiliary_window::start_window_resize,
            commands::update_key_bindings,
            commands::set_autostart,
            commands::set_desktop_interaction,
            commands::hide_main_window,
            commands::minimize_window,
            commands::is_window_maximized,
            commands::toggle_window_maximized,
            commands::start_window_drag,
            commands::close_window,
            commands::open_settings_window,
            window_frame::window_theme_ready,
            commands::dismiss_tray_menu,
            tray_menu::resize_tray_menu,
            commands::show_hover_preview,
            commands::hide_hover_preview,
            commands::get_hover_preview,
            commands::hover_preview_presence,
            commands::quit_app,
        ])
        .setup(|app| {
            #[cfg(target_os = "linux")]
            app.manage(window_frame::LinuxFrame::detect());
            let handle = app.handle().clone();
            let directory = paths::data_dir(&handle);
            // All disk work and migrations happen off the event loop, before exposing the UI.
            tauri::async_runtime::spawn(async move {
                let startup = async {
                    let directory = directory?;
                    let prepared = directory.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        paths::prepare_directory(&prepared)
                    })
                    .await
                    .map_err(|_| uclip_core::AppError::new(uclip_core::ErrorCode::Unavailable))??;
                    handle.manage(tools::Tools::load(directory.clone())?);
                    let core = CoreService::open_with_host(
                        directory.join(uclip_runtime::paths::DATABASE),
                        uclip_runtime::source_host(),
                    )
                    .await?;
                    Ok::<_, uclip_core::AppError>(core)
                }
                .await;
                if let Err(ref error) = startup {
                    eprintln!("startup_failed: {:?}: {}", error.code, error.message);
                }
                let sync = match &startup {
                    Ok(core) => {
                        let core = core.clone();
                        let directory = paths::data_dir(&handle);
                        tauri::async_runtime::spawn_blocking(move || {
                            sync::SyncService::start(core, &directory?)
                        })
                        .await
                        .unwrap_or_else(|_| Err(AppError::new(uclip_core::ErrorCode::Unavailable)))
                    }
                    Err(error) => Err(error.clone()),
                };
                // Even a failed database startup gets a visible, safe error in the local UI.
                let clipboard = match &startup {
                    Ok(core) => {
                        let core = core.clone();
                        let app = handle.clone();
                        let sync = sync.as_ref().ok().cloned();
                        tauri::async_runtime::spawn_blocking(move || {
                            clipboard::ClipboardService::start(core, Some(app), sync)
                        })
                        .await
                        .unwrap_or_else(|_| Err(AppError::new(uclip_core::ErrorCode::Unavailable)))
                    }
                    Err(error) => Err(error.clone()),
                };
                if let Ok(core) = &startup {
                    let mut history_changes = core.subscribe_history_changes();
                    let app_events = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        while history_changes.changed().await.is_ok() {
                            let _ = *history_changes.borrow_and_update();
                            let _ =
                                tauri::Emitter::emit_to(&app_events, "main", "history-changed", ());
                        }
                    });
                    handle
                        .state::<auxiliary_window::SizeState>()
                        .restore(core)
                        .await;
                    if let Err(error) = autostart::initialize(&handle, core).await {
                        eprintln!(
                            "autostart_default_failed: {:?}: {}",
                            error.code, error.message
                        );
                        if let Ok(mut failure) = handle
                            .state::<desktop::DesktopState>()
                            .autostart_error
                            .lock()
                        {
                            *failure = Some(error);
                        }
                    }
                    if let Ok(preferences) = core.desktop_preferences().await {
                        handle
                            .state::<desktop::DesktopState>()
                            .cache(preferences.clone());
                        if !desktop::wayland() {
                            register_main(&handle, preferences.shortcut).await;
                        }
                    }
                }
                let ai = paths::data_dir(&handle).ok();
                let ai = tauri::async_runtime::spawn_blocking(move || {
                    ai.map(|dir| Arc::new(ai::Assistant::open(&dir)))
                })
                .await
                .unwrap_or_default();
                let plugins_dir = paths::data_dir(&handle).ok();
                let plugins = tauri::async_runtime::spawn_blocking(move || {
                    plugins::Host::open(plugins_dir.as_deref())
                })
                .await
                .unwrap_or_else(|_| plugins::Host::open(None));
                handle.manage(plugins);
                handle.manage(AppState {
                    ai,
                    core: startup,
                    clipboard,
                    sync,
                    history_sequence: Arc::default(),
                    result_exclusions: Default::default(),
                });
                // Creating a WebView in an async task avoids Windows synchronous-handler deadlocks.
                let native_titlebar = handle
                    .state::<desktop::DesktopState>()
                    .preferences()
                    .is_none_or(|p| p.native_titlebar);
                let window = window_frame::builder(&handle, "main", "index.html", native_titlebar)
                    .disable_drag_drop_handler()
                    .title("UClip")
                    .always_on_top(true)
                    .inner_size(640.0, 650.0)
                    .min_inner_size(480.0, 390.0);
                let result = async {
                    // Reserve before the first WebView can submit settings writes.
                    // Wayland restores every action in one authorization request.
                    let desktop_state = handle.state::<desktop::DesktopState>();
                    let _restore = commands::DesktopMutation::reserve(&desktop_state.updating)?;
                    let window = window
                        .build()
                        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
                    window_frame::prepare(&window, native_titlebar).await?;
                    window_frame::wait_for_theme(&window).await?;
                    let _ = desktop::restore(&handle).await;
                    tools::start(&handle);
                    #[cfg(not(target_os = "macos"))]
                    window
                        .show()
                        .and_then(|_| window.set_focus())
                        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
                    let _ = desktop::install_tray(&handle).await;
                    #[cfg(target_os = "linux")]
                    if desktop::wayland() {
                        desktop_state.portals.begin_restore();
                    }
                    if let Ok(core) = &handle.state::<AppState>().core {
                        if let Ok(keyboard) = core.keyboard_bindings().await {
                            handle
                                .state::<quick_paste::QuickPasteState>()
                                .cache_keyboard_mode(&keyboard);
                        }
                        if let Ok(prefs) = core.quick_paste_preferences().await {
                            let result = match prefs.shortcut.as_deref() {
                                Some(value) => {
                                    let app = handle.clone();
                                    let binding = desktop::parse_shortcut(value);
                                    match (binding, quick_paste::prepare_window(&handle)) {
                                        (Ok(binding), Ok(_)) => {
                                            tauri::async_runtime::spawn_blocking(move || {
                                                quick_paste::register(&app, binding)
                                            })
                                            .await
                                            .unwrap_or_else(|_| {
                                                Err(AppError::new(
                                                    uclip_core::ErrorCode::Unavailable,
                                                ))
                                            })
                                        }
                                        (Err(e), _) | (_, Err(e)) => Err(e),
                                    }
                                }
                                None => Ok(()),
                            };
                            let available =
                                prefs.shortcut.is_some() && result.is_ok() && !desktop::wayland();
                            handle.state::<quick_paste::QuickPasteState>().cache(
                                prefs,
                                available,
                                result.err(),
                            );
                            let _ = tauri::Emitter::emit(&handle, "settings-changed", ());
                        }
                    }
                    // A portal can display a confirmation dialog. Never hold the
                    // first frame or the clipboard worker waiting for the answer.
                    if desktop::wayland() {
                        if let Some(prefs) = handle.state::<desktop::DesktopState>().preferences() {
                            register_main(&handle, prefs.shortcut).await;
                            let _ = tauri::Emitter::emit(&handle, "settings-changed", ());
                        }
                    }
                    #[cfg(target_os = "macos")]
                    window
                        .show()
                        .and_then(|_| window.set_focus())
                        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
                    plugins::shortcuts::restore(&handle).await;
                    #[cfg(target_os = "linux")]
                    if desktop::wayland() {
                        let app = handle.clone();
                        let _ = tauri::async_runtime::spawn_blocking(move || {
                            app.state::<desktop::DesktopState>()
                                .portals
                                .finish_restore(&app.config().identifier);
                        })
                        .await;
                    }
                    drop(_restore);
                    tools::start_shortcuts(&handle);
                    Ok::<(), AppError>(())
                }
                .await;
                if result.is_err() {
                    eprintln!("desktop_window_creation_failed");
                    handle.exit(1);
                }
            });
            Ok(())
        });
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        builder = builder.manage(graphics);
    }
    #[cfg(not(target_os = "linux"))]
    {
        builder = builder.plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(if cfg!(debug_assertions) {
                    "UClip Development"
                } else {
                    "UClip"
                })
                .build(),
        );
    }
    if !desktop::wayland() {
        builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }
    let app = builder
        .build(context)
        .expect("failed to initialize desktop runtime");

    app.run(|handle, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event {
            // app.exit() is the explicit final exit; ordinary window closure drains storage first.
            if code.is_none() {
                api.prevent_exit();
                shutdown(handle.clone());
            }
        }
    });
}

/// All exit paths drain the native actor before closing the storage worker.
pub(crate) fn shutdown(app: tauri::AppHandle) {
    if EXIT_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        pinned_image::close_all(&app);
        let _ = desktop::save_placement(&app).await;
        auxiliary_window::save_pending(&app).await;
        let clipboard = app
            .try_state::<AppState>()
            .and_then(|s| s.clipboard.as_ref().ok().cloned());
        let core = app
            .try_state::<AppState>()
            .and_then(|s| s.core.as_ref().ok().cloned());
        if let Some(sync) = app
            .try_state::<AppState>()
            .and_then(|s| s.sync.as_ref().ok().cloned())
        {
            let _ = tauri::async_runtime::spawn_blocking(move || sync.stop()).await;
        }
        let clip_failed = if let Some(c) = clipboard {
            c.stop().await.is_err()
        } else {
            false
        };
        let core_failed = if let Some(c) = core {
            c.shutdown().await.is_err()
        } else {
            false
        };
        if clip_failed || core_failed {
            eprintln!("storage_shutdown_failed");
        }
        app.exit(if clip_failed || core_failed { 1 } else { 0 });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_rejects_remote_origins_and_lookalike_hosts() {
        for value in [
            "https://tauri.evil.com",
            "https://tauri.localhost.evil.com",
            "file:///tmp/a.html",
            "javascript:alert(1)",
            "https://example.com",
            "http://localhost:1421",
        ] {
            assert!(!local_navigation(&value.parse().unwrap()), "{value}");
        }
        assert!(local_navigation(
            &"tauri://localhost/index.html".parse().unwrap()
        ));
        assert!(local_navigation(
            &"http://tauri.localhost/index.html".parse().unwrap()
        ));
    }
}
