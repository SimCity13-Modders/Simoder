#![forbid(unsafe_code)]

//! Standalone non-modal OS application windows (`tao` + `wry` WebView2) running on a lazy
//! background STA thread with multi-monitor support and direct `dbpf` game-asset serving.

pub mod game_assets;
pub mod shell;

use serde::{Deserialize, Serialize};
use simoder_mods::UiNode;

/// Declarative specification of a standalone OS application window owned by a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowSpec {
    /// Globally namespaced window identifier (`"<owner_mod_id>.<local_id>"`).
    pub window_id: String,
    /// Owning mod identifier.
    pub owner_mod_id: String,
    /// Owning mod generation (`>= 1`).
    pub owner_generation: u64,
    /// Window titlebar text.
    pub title: String,
    /// Initial width in logical pixels.
    pub width: u32,
    /// Initial height in logical pixels.
    pub height: u32,
    /// Minimum width in logical pixels.
    pub min_width: u32,
    /// Minimum height in logical pixels.
    pub min_height: u32,
    /// Monotonic revision bumped whenever `node` or `title` changes.
    pub revision: u64,
    /// Root declarative [`UiNode`] rendered via `Simoder-Base`'s `applicator.js`.
    pub node: UiNode,
}

/// Interaction or lifecycle event emitted from an external [`AppWindowSpec`] back to `Simoder-Base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppWindowEvent {
    /// Window identifier emitting the event.
    pub window_id: String,
    /// Action name (e.g. `"click"`, `"change"`, `"window_closed"`).
    pub action: String,
    /// Optional control `id` inside the window's [`UiNode`] tree.
    #[serde(default)]
    pub target_id: Option<String>,
    /// Optional payload string.
    #[serde(default)]
    pub value: Option<String>,
}

#[cfg(all(windows, not(test)))]
mod win32_host {
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};

    use parking_lot::Mutex;
    use serde::Deserialize;
    use simoder_core::{LogLevel, LogSourceType};
    use simoder_mods::{UiPatchDescriptor, UiPatchEvent, UiPatchOp};
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
    use tao::platform::windows::EventLoopBuilderExtWindows;
    use tao::window::{Window, WindowBuilder, WindowId};
    use wry::{WebContext, WebView, WebViewBuilder, http};

    use super::game_assets::{GameUiAssetProvider, set_shared_game_assets, shared_game_assets};
    use super::shell::render_app_window_html;
    use super::{AppWindowEvent, AppWindowSpec};
    use crate::proxy_ffi::global_simoder_runtime;
    use crate::ui_patch_host::{UI_PATCH_APPLICATOR_ES5, collect_referenced_game_layouts};
    use crate::win32_loader::emit_log;
    use crate::win32_window_dispatch::wake_ui_dispatch;

    #[derive(Debug)]
    enum WinCmd {
        SyncAll,
        Shutdown,
    }

    #[derive(Default)]
    struct SharedWindowState {
        windows: BTreeMap<String, AppWindowSpec>,
        applicator_script: String,
        game_data_dir: Option<PathBuf>,
        cache_dir: Option<PathBuf>,
    }

    static SHARED_STATE: OnceLock<Mutex<SharedWindowState>> = OnceLock::new();
    static PROXY_SLOT: OnceLock<Mutex<Option<EventLoopProxy<WinCmd>>>> = OnceLock::new();
    static ASSET_PROVIDER: OnceLock<Mutex<Option<Arc<GameUiAssetProvider>>>> = OnceLock::new();

    fn shared_state() -> &'static Mutex<SharedWindowState> {
        SHARED_STATE.get_or_init(|| Mutex::new(SharedWindowState::default()))
    }

    fn proxy_slot() -> &'static Mutex<Option<EventLoopProxy<WinCmd>>> {
        PROXY_SLOT.get_or_init(|| Mutex::new(None))
    }

    fn asset_provider() -> Arc<GameUiAssetProvider> {
        if let Some(shared) = shared_game_assets() {
            return shared;
        }
        let mut guard = ASSET_PROVIDER.get_or_init(|| Mutex::new(None)).lock();
        if let Some(existing) = guard.as_ref() {
            return Arc::clone(existing);
        }
        let data_dir = shared_state().lock().game_data_dir.clone();
        let created = match data_dir {
            Some(dir) => set_shared_game_assets(&dir),
            None => Arc::new(GameUiAssetProvider::default()),
        };
        *guard = Some(Arc::clone(&created));
        created
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct IpcEnvelope {
        window_id: String,
        #[serde(default)]
        events: Vec<UiPatchEvent>,
    }

    fn build_window_packet(spec: &AppWindowSpec) -> String {
        let patch = UiPatchDescriptor {
            patch_id: format!("appwin.{}", spec.window_id),
            owner_mod_id: spec.owner_mod_id.clone(),
            owner_generation: spec.owner_generation.max(1),
            view: "app.window".to_string(),
            slot: "window.root".to_string(),
            op: UiPatchOp::Append,
            target: None,
            priority: 0,
            node: spec.node.clone(),
        };
        let patches = [patch];
        let game_layouts = collect_referenced_game_layouts(&patches, |r| {
            global_simoder_runtime().resolve_game_layout(r)
        });
        serde_json::to_string(&serde_json::json!({
            "op": "sync",
            "revision": spec.revision,
            "reloadGen": 0,
            "skipIntro": false,
            "patches": patches,
            "gameLayouts": game_layouts,
        }))
        .unwrap_or_else(|_| "{}".to_string())
    }

    fn http_reply(status: http::StatusCode, mime: &str, body: Vec<u8>) -> http::Response<Vec<u8>> {
        http::Response::builder()
            .status(status)
            .header(http::header::CONTENT_TYPE, mime)
            .header(http::header::CACHE_CONTROL, "no-store")
            .body(body)
            .unwrap_or_else(|_| http::Response::new(Vec::new()))
    }

    fn handle_protocol(uri_path: &str) -> http::Response<Vec<u8>> {
        if let Some(win_id) = uri_path.strip_prefix("/window/") {
            let decoded = url_decode_simple(win_id);
            let title = shared_state()
                .lock()
                .windows
                .get(&decoded)
                .map(|w| w.title.clone())
                .unwrap_or_else(|| "Simoder Tool".to_string());
            let html = render_app_window_html(&decoded, &title);
            return http_reply(http::StatusCode::OK, "text/html; charset=utf-8", html.into_bytes());
        }
        if uri_path == "/applicator.js" {
            let script = {
                let st = shared_state().lock();
                if st.applicator_script.is_empty() {
                    UI_PATCH_APPLICATOR_ES5.to_string()
                } else {
                    st.applicator_script.clone()
                }
            };
            return http_reply(
                http::StatusCode::OK,
                "application/javascript; charset=utf-8",
                script.into_bytes(),
            );
        }
        if let Some(win_id) = uri_path.strip_prefix("/state/") {
            let decoded = url_decode_simple(win_id);
            let st = shared_state().lock();
            if let Some(spec) = st.windows.get(&decoded) {
                let pkt = build_window_packet(spec);
                return http_reply(
                    http::StatusCode::OK,
                    "application/json; charset=utf-8",
                    pkt.into_bytes(),
                );
            }
            return http_reply(http::StatusCode::NOT_FOUND, "application/json", b"{}".to_vec());
        }
        if uri_path == "/game/css/bundle.css" {
            let css = asset_provider().stylesheet_bundle().to_string();
            return http_reply(http::StatusCode::OK, "text/css; charset=utf-8", css.into_bytes());
        }
        if let Some(rel) = uri_path.strip_prefix("/game/asset/") {
            if let Some((mime, bytes)) = asset_provider().read_asset(rel) {
                return http_reply(http::StatusCode::OK, mime, bytes);
            }
            return http_reply(http::StatusCode::NOT_FOUND, "text/plain", Vec::new());
        }
        http_reply(http::StatusCode::NOT_FOUND, "text/plain", Vec::new())
    }

    fn url_decode_simple(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let bytes = input.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(val) = u8::from_str_radix(hex_str, 16)
            {
                out.push(val as char);
                i += 3;
                continue;
            }
            out.push(bytes[i] as char);
            i += 1;
        }
        out
    }

    fn ensure_worker_started() -> Option<EventLoopProxy<WinCmd>> {
        let mut slot = proxy_slot().lock();
        if let Some(proxy) = slot.as_ref() {
            return Some(proxy.clone());
        }

        let (tx, rx) = std::sync::mpsc::sync_channel::<EventLoopProxy<WinCmd>>(1);
        let cache_dir = shared_state()
            .lock()
            .cache_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("simoder-webview2"));
        let _ = std::fs::create_dir_all(&cache_dir);

        let spawn_res = std::thread::Builder::new()
            .name("simoder-app-windows".to_string())
            .spawn(move || {
                let mut builder = EventLoopBuilder::<WinCmd>::with_user_event();
                builder.with_any_thread(true);
                builder.with_dpi_aware(false);
                let event_loop = builder.build();
                let proxy = event_loop.create_proxy();
                let _ = tx.send(proxy);

                let mut web_ctx = WebContext::new(Some(cache_dir));
                let mut active: HashMap<String, (Window, WebView, u64)> = HashMap::new();
                let mut id_map: HashMap<WindowId, String> = HashMap::new();

                event_loop.run(move |event, target, control_flow| {
                    *control_flow = ControlFlow::Wait;
                    match event {
                        Event::WindowEvent {
                            event: WindowEvent::CloseRequested,
                            window_id,
                            ..
                        } => {
                            if let Some(win_key) = id_map.remove(&window_id) {
                                active.remove(&win_key);
                                global_simoder_runtime().push_app_window_events([AppWindowEvent {
                                    window_id: win_key,
                                    action: "window_closed".to_string(),
                                    target_id: None,
                                    value: None,
                                }]);
                                wake_ui_dispatch();
                            }
                        }
                        Event::UserEvent(WinCmd::Shutdown) => {
                            active.clear();
                            id_map.clear();
                            *control_flow = ControlFlow::Exit;
                        }
                        Event::UserEvent(WinCmd::SyncAll) => {
                            let desired = shared_state().lock().windows.clone();
                            let stale_keys: Vec<String> = active
                                .keys()
                                .filter(|k| !desired.contains_key(*k))
                                .cloned()
                                .collect();
                            for k in stale_keys {
                                if let Some((win, _wv, _)) = active.remove(&k) {
                                    id_map.remove(&win.id());
                                }
                            }

                            for (win_key, spec) in desired {
                                if let Some((win, wv, prev_rev)) = active.get_mut(&win_key) {
                                    if *prev_rev != spec.revision {
                                        *prev_rev = spec.revision;
                                        win.set_title(&spec.title);
                                        let _ = wv.evaluate_script(
                                            "if (window.__simoderRefreshWindow) window.__simoderRefreshWindow();",
                                        );
                                    }
                                    continue;
                                }

                                let win_res = WindowBuilder::new()
                                    .with_title(&spec.title)
                                    .with_inner_size(LogicalSize::new(
                                        f64::from(spec.width.max(320)),
                                        f64::from(spec.height.max(240)),
                                    ))
                                    .with_min_inner_size(LogicalSize::new(
                                        f64::from(spec.min_width.max(240)),
                                        f64::from(spec.min_height.max(180)),
                                    ))
                                    .build(target);
                                let Ok(win) = win_res else {
                                    emit_log(
                                        LogLevel::Warning,
                                        LogSourceType::Loader,
                                        "simoder.windows",
                                        &format!("Failed creating OS window '{}'", win_key),
                                    );
                                    continue;
                                };
                                let url = format!(
                                    "simoder://localhost/window/{}",
                                    win_key.replace('%', "%25")
                                );
                                let wv_res = WebViewBuilder::new_with_web_context(&mut web_ctx)
                                    .with_custom_protocol("simoder".into(), |_id, req| {
                                        let path = req.uri().path().to_string();
                                        handle_protocol(&path).map(Into::into)
                                    })
                                    .with_ipc_handler(|req| {
                                        if let Ok(env) = serde_json::from_str::<IpcEnvelope>(req.body()) {
                                            let evs: Vec<AppWindowEvent> = env
                                                .events
                                                .into_iter()
                                                .map(|ev| AppWindowEvent {
                                                    window_id: env.window_id.clone(),
                                                    action: ev.action,
                                                    target_id: ev.target_id,
                                                    value: ev.value,
                                                })
                                                .collect();
                                            if !evs.is_empty() {
                                                global_simoder_runtime().push_app_window_events(evs);
                                                wake_ui_dispatch();
                                            }
                                        }
                                    })
                                    .with_url(&url)
                                    .build(&win);

                                match wv_res {
                                    Ok(wv) => {
                                        id_map.insert(win.id(), win_key.clone());
                                        active.insert(win_key, (win, wv, spec.revision));
                                    }
                                    Err(err) => {
                                        emit_log(
                                            LogLevel::Warning,
                                            LogSourceType::Loader,
                                            "simoder.windows",
                                            &format!("Failed creating WebView2 for '{}': {err}", win_key),
                                        );
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                });
            });

        if spawn_res.is_err() {
            return None;
        }
        if let Ok(proxy) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            *slot = Some(proxy.clone());
            return Some(proxy);
        }
        None
    }

    pub fn configure_paths(game_data_dir: &Path, data_root: &Path) {
        let mut st = shared_state().lock();
        st.game_data_dir = Some(game_data_dir.to_path_buf());
        st.cache_dir = Some(data_root.join("cache").join("webview2"));
        drop(st);
        let _ = set_shared_game_assets(game_data_dir);
    }

    pub fn sync_windows(windows: &[AppWindowSpec], applicator_script: &str) {
        let has_windows = !windows.is_empty();
        {
            let mut st = shared_state().lock();
            st.applicator_script = applicator_script.to_string();
            st.windows.clear();
            for w in windows {
                st.windows.insert(w.window_id.clone(), w.clone());
            }
        }
        let existing_proxy = proxy_slot().lock().clone();
        if !has_windows && existing_proxy.is_none() {
            return;
        }
        if let Some(proxy) = existing_proxy.or_else(ensure_worker_started) {
            let _ = proxy.send_event(WinCmd::SyncAll);
        }
    }

    pub fn shutdown() {
        if let Some(proxy) = proxy_slot().lock().take() {
            let _ = proxy.send_event(WinCmd::Shutdown);
        }
    }
}

/// Configure `SimCityData` and WebView2 cache directories for standalone OS windows.
#[cfg(all(windows, not(test)))]
pub(crate) fn configure_app_window_paths(game_data_dir: &std::path::Path, data_root: &std::path::Path) {
    win32_host::configure_paths(game_data_dir, data_root);
}

/// Synchronize desired standalone OS windows with the background STA WebView2 worker.
#[cfg(all(windows, not(test)))]
pub(crate) fn sync_win32_app_windows(windows: &[AppWindowSpec], applicator_script: &str) {
    win32_host::sync_windows(windows, applicator_script);
}

/// Gracefully close all standalone OS windows and stop the worker thread on DLL detach.
#[cfg(all(windows, not(test)))]
pub(crate) fn shutdown_app_windows() {
    win32_host::shutdown();
}
