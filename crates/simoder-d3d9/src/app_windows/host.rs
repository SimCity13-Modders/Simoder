#![forbid(unsafe_code)]

//! Win32 STA WebView2 host loop for standalone non-modal AppWindows.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use serde::Deserialize;
use simoder_core::{LogLevel, LogSourceType};
use simoder_mods::{UiPatchDescriptor, UiPatchEvent, UiPatchOp};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{EventLoopBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder, WindowId};
use wry::{WebContext, WebView, WebViewBuilder, http};

use super::game_assets::{
    GameUiAssetProvider, configure_shared_game_data_dir, set_shared_game_assets, shared_game_assets,
};
use super::shell::render_app_window_html;
use super::{AppWindowEvent, AppWindowSpec};
#[cfg(feature = "dev-ui-overlays")]
use crate::dev_ui_mods::build_dev_ui_packet;
use crate::proxy_ffi::global_simoder_runtime;
use crate::ui_patch_host::{
    GameAssetsRequest, applicator_body, build_game_css_raw, prepare_native_ui,
};
use crate::win32_loader::emit_log;
#[cfg(feature = "dev-ui-overlays")]
use crate::win32_window_dispatch::eval_dev_ui_on_game_thread;
use crate::win32_window_dispatch::wake_ui_dispatch;

/// Maximum accepted game-RPC request identifier length.
const MAX_GAME_RPC_REQUEST_ID: usize = 64;
/// Maximum accepted game-RPC operation name length.
const MAX_GAME_RPC_OP: usize = 128;
/// Maximum accepted serialized game-RPC argument payload.
const MAX_GAME_RPC_ARGS_BYTES: usize = 256 * 1024;
/// Maximum concurrent game-RPC evaluations requested by one profile.
const MAX_GAME_RPC_INFLIGHT: usize = 8;
/// Evaluations currently waiting on the game UI thread.
static GAME_RPC_INFLIGHT: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
#[allow(dead_code)]
enum WinCmd {
    SyncAll,
    DevUiCommand {
        window_id: String,
        mod_id: String,
        command: String,
    },
    /// Result of one window-to-game `dev_ui` operation, delivered back to the WebView.
    GameRpcReply {
        window_id: String,
        request_id: String,
        result: Result<String, String>,
        inspector_binding: Option<(WindowId, u64)>,
    },
    FrameReady {
        window_id: WindowId,
        ready: bool,
        revision: u64,
        renderer: u64,
    },
    Frame {
        window_id: WindowId,
        action: FrameAction,
    },
    Shutdown,
}

/// Operations dispatched on the window's native event loop.
#[derive(Debug, PartialEq, Eq)]
enum FrameAction {
    Drag,
    Minimize,
    Maximize,
    Close,
}

impl FrameAction {
    /// Resolve an action declared by the owning mod.
    fn from_control(frame: &super::AppWindowFrame, action: &str) -> Option<Self> {
        if frame.close_action == action {
            Some(Self::Close)
        } else if frame.minimize_action.as_deref() == Some(action) {
            Some(Self::Minimize)
        } else if frame.maximize_action.as_deref() == Some(action) {
            Some(Self::Maximize)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct SharedWindowState {
    windows: BTreeMap<String, AppWindowSpec>,
    applicator_script: String,
    applicator_revision: u64,
    game_data_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
}

static SHARED_STATE: OnceLock<Mutex<SharedWindowState>> = OnceLock::new();
static PROXY_SLOT: OnceLock<Mutex<Option<EventLoopProxy<WinCmd>>>> = OnceLock::new();
static ASSET_PROVIDER: OnceLock<Mutex<Option<Arc<GameUiAssetProvider>>>> = OnceLock::new();
static APP_WINDOWS_TID: AtomicU32 = AtomicU32::new(0);

struct WorkerTidGuard;

impl WorkerTidGuard {
    fn enter() -> Self {
        APP_WINDOWS_TID.store(crate::win32_console::current_thread_id(), Ordering::Release);
        Self
    }
}

impl Drop for WorkerTidGuard {
    fn drop(&mut self) {
        APP_WINDOWS_TID.store(0, Ordering::Release);
    }
}

pub(super) fn is_worker_thread(tid: u32) -> bool {
    tid != 0 && APP_WINDOWS_TID.load(Ordering::Acquire) == tid
}

fn shared_state() -> &'static Mutex<SharedWindowState> {
    SHARED_STATE.get_or_init(|| Mutex::new(SharedWindowState::default()))
}

/// Check the live AppWindow generation backing a privileged Inspector session.
#[cfg(target_arch = "x86")]
pub(crate) fn owns_inspector_window(owner: &crate::win32_eawebkit_inspector::Owner) -> bool {
    shared_state()
        .lock()
        .windows
        .get(&owner.window)
        .is_some_and(|spec| owner.matches_window(spec))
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
#[serde(deny_unknown_fields)]
struct IpcEnvelope {
    window_id: String,
    #[serde(default)]
    events: Vec<UiPatchEvent>,
    #[serde(default)]
    game_rpc: Option<GameRpcCall>,
    #[serde(default)]
    clipboard_text: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    warn: Option<String>,
    #[serde(default)]
    sound_id: Option<u32>,
    #[serde(default)]
    drag_target: Option<String>,
    #[serde(default)]
    toggle_maximize: bool,
    #[serde(default)]
    frame_ready: Option<bool>,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    renderer: u64,
}

/// One window-to-game request executed against the owning mod's trusted `dev_ui` overlay.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
struct GameRpcCall {
    request_id: String,
    op: String,
    #[serde(default)]
    args: serde_json::Value,
}

impl GameRpcCall {
    /// Validate the bounded request envelope before it reaches the game UI thread.
    ///
    /// @return `Ok` for an admissible request; otherwise a stable diagnostic.
    fn validate(&self) -> Result<(), String> {
        if self.request_id.is_empty()
            || self.request_id.len() > MAX_GAME_RPC_REQUEST_ID
            || !self
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err("invalid game RPC request id".to_string());
        }
        if self.op.is_empty()
            || self.op.len() > MAX_GAME_RPC_OP
            || !self.op.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
        {
            return Err("invalid game RPC operation".to_string());
        }
        let args_len = serde_json::to_vec(&self.args).map_or(usize::MAX, |bytes| bytes.len());
        if args_len > MAX_GAME_RPC_ARGS_BYTES {
            return Err("game RPC arguments exceed the 256 KiB limit".to_string());
        }
        Ok(())
    }
}

/// Deliver a failed game-RPC reply to the requesting WebView.
fn send_game_rpc_error(
    proxy: &EventLoopProxy<WinCmd>,
    window_id: &str,
    request_id: &str,
    message: impl Into<String>,
) {
    let _ = proxy.send_event(WinCmd::GameRpcReply {
        window_id: window_id.to_string(),
        request_id: request_id.to_string(),
        result: Err(message.into()),
        inspector_binding: None,
    });
}

/// Build the initial and reload scripts with the authority captured by this WebView.
#[cfg(feature = "dev-ui-overlays")]
fn build_dev_ui_bootstrap_js(pin: Option<(&str, &str)>) -> String {
    let bundles = crate::win32_dev_ui::active_dev_ui_bundles();
    let mut out =
        String::from("window.__simoderDevUiRunners = window.__simoderDevUiRunners || {};\n");
    for (mod_id, script, keybinds) in bundles {
        if !super::accepts_overlay(pin, &mod_id, &script) {
            continue;
        }
        let mod_id_json = serde_json::to_string(&mod_id).unwrap_or_else(|_| "\"mod\"".to_string());
        let Ok(init_pkt) = crate::dev_ui_mods::build_dev_ui_packet(
            "init",
            &serde_json::json!({ "modId": mod_id, "keybinds": keybinds }),
        ) else {
            continue;
        };
        let init_json = serde_json::to_string(&init_pkt).unwrap_or_else(|_| "\"{}\"".to_string());
        let expr = script.trim().trim_end_matches(';');
        out.push_str(&format!(
            "try {{\n  var __fn = {expr};\n  if (typeof __fn === 'function') {{\n    window.__simoderDevUiRunners[{mod_id_json}] = __fn;\n    __fn({init_json});\n  }}\n}} catch (_e) {{}}\n"
        ));
    }
    out.push_str(
        "window.__simoderPollDevUiClipboard = function () {\n  var runners = window.__simoderDevUiRunners;\n  if (!runners) return null;\n  for (var id in runners) {\n    if (!Object.prototype.hasOwnProperty.call(runners, id)) continue;\n    try {\n      var raw = runners[id]('{\"op\":\"poll_clipboard\",\"args\":{}}');\n      var parsed = JSON.parse(raw || '{}');\n      var clip = parsed && parsed.result && parsed.result.clipboardText;\n      if (clip) return String(clip);\n    } catch (_e) {}\n  }\n  return null;\n};\n",
    );
    out
}

/// Empty Dev UI bootstrap when the release-off developer overlay pipeline is not compiled.
#[cfg(not(feature = "dev-ui-overlays"))]
fn build_dev_ui_bootstrap_js(_pin: Option<(&str, &str)>) -> String {
    String::from("window.__simoderDevUiRunners = window.__simoderDevUiRunners || {};\n")
}

fn build_window_packet(spec: &AppWindowSpec, state: &SharedWindowState) -> String {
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
    let game_layouts_raw = prepare_native_ui(&patches, &state.applicator_script, false, |r| {
        global_simoder_runtime().resolve_game_layout(r)
    });
    serde_json::to_string(&serde_json::json!({
        "op": "sync",
        "revision": spec.revision,
        "reloadGen": state.applicator_revision,
        "patches": patches,
        "gameLayoutsRaw": game_layouts_raw,
        "windowCloseAction": spec.frame.as_ref().map(|frame| &frame.close_action),
        "windowDragTarget": spec.frame.as_ref().and_then(|frame| frame.drag_target.as_deref()),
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

/// Parse the AppWindow raw-asset query string into a Base asset request.
fn parse_raw_asset_request(query: &str) -> GameAssetsRequest {
    let mut request = GameAssetsRequest {
        mode: "rewrite".to_string(),
        ..GameAssetsRequest::default()
    };
    for pair in query.split('&').filter(|part| !part.is_empty()) {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "mode" => {
                request.mode = if value == "inline" {
                    "inline".to_string()
                } else {
                    "rewrite".to_string()
                };
            }
            "fonts" => request.fonts = value == "1" || value == "true",
            "stylesheets" => {
                request.stylesheets = value
                    .split(',')
                    .filter_map(|hex| u32::from_str_radix(hex.trim(), 16).ok())
                    .collect();
            }
            "assets" => {
                request.assets = value
                    .split(',')
                    .map(url_decode_simple)
                    .filter(|path| !path.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    request
}

/// Serve the window shell. The URL cannot select the owner of the Dev UI bootstrap.
fn handle_protocol(uri_path: &str, inspection_owner: Option<&str>) -> http::Response<Vec<u8>> {
    let (route, query) = uri_path.split_once('?').unwrap_or((uri_path, ""));
    if route == "/game/raw/assets.json" {
        let request = parse_raw_asset_request(query);
        let Some(payload) = build_game_css_raw(&request) else {
            return http_reply(
                http::StatusCode::SERVICE_UNAVAILABLE,
                "application/json",
                b"{}".to_vec(),
            );
        };
        return match serde_json::to_vec(&payload) {
            Ok(bytes) => http_reply(http::StatusCode::OK, "application/json", bytes),
            Err(_) => http_reply(
                http::StatusCode::INTERNAL_SERVER_ERROR,
                "application/json",
                b"{}".to_vec(),
            ),
        };
    }
    let uri_path = route;
    if let Some(win_id) = uri_path.strip_prefix("/window/") {
        let decoded = url_decode_simple(win_id);
        let (title, initial_pkt) = {
            let st = shared_state().lock();
            let title = st
                .windows
                .get(&decoded)
                .map(|w| w.title.clone())
                .unwrap_or_else(|| "Simoder Tool".to_string());
            let pkt = st
                .windows
                .get(&decoded)
                .map(|spec| build_window_packet(spec, &st));
            (title, pkt)
        };
        let html = render_app_window_html(&decoded, &title, initial_pkt.as_deref());
        return http_reply(
            http::StatusCode::OK,
            "text/html; charset=utf-8",
            html.into_bytes(),
        );
    }
    if uri_path == "/applicator.js" {
        let raw_script = {
            let st = shared_state().lock();
            st.applicator_script.clone()
        };
        let Some(body) = applicator_body(&raw_script) else {
            return http_reply(
                http::StatusCode::SERVICE_UNAVAILABLE,
                "text/plain",
                Vec::new(),
            );
        };
        let expr = body.trim_end_matches(';');
        let wrapped = format!("window.__simoderApplyPacket = {expr};\n");
        return http_reply(
            http::StatusCode::OK,
            "application/javascript; charset=utf-8",
            wrapped.into_bytes(),
        );
    }
    if uri_path == "/dev_ui/bootstrap.js" {
        let js = match inspection_owner {
            None => build_dev_ui_bootstrap_js(None),
            #[cfg(target_arch = "x86")]
            Some(owner) => match crate::win32_dev_ui::inspector_bundle_source(owner) {
                Ok((_, script, _)) => build_dev_ui_bootstrap_js(Some((owner, &script))),
                Err(_) => return http_reply(http::StatusCode::FORBIDDEN, "text/plain", Vec::new()),
            },
            #[cfg(not(target_arch = "x86"))]
            Some(_) => return http_reply(http::StatusCode::FORBIDDEN, "text/plain", Vec::new()),
        };
        return http_reply(
            http::StatusCode::OK,
            "application/javascript; charset=utf-8",
            js.into_bytes(),
        );
    }
    if let Some(win_id) = uri_path.strip_prefix("/state/") {
        let decoded = url_decode_simple(win_id);
        let st = shared_state().lock();
        if let Some(spec) = st.windows.get(&decoded) {
            let pkt = build_window_packet(spec, &st);
            return http_reply(
                http::StatusCode::OK,
                "application/json; charset=utf-8",
                pkt.into_bytes(),
            );
        }
        return http_reply(
            http::StatusCode::NOT_FOUND,
            "application/json",
            b"{}".to_vec(),
        );
    }
    if uri_path == "/game/js/scrui.js" {
        if let Some(js_bytes) = asset_provider().read_scrui_runtime_js() {
            return http_reply(
                http::StatusCode::OK,
                "application/javascript; charset=utf-8",
                js_bytes,
            );
        }
        return http_reply(
            http::StatusCode::OK,
            "application/javascript; charset=utf-8",
            b"/* scrui.js unavailable */\n".to_vec(),
        );
    }
    if let Some(font_file) = uri_path.strip_prefix("/game/font/") {
        let hex_part = font_file
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        if let Ok(inst) = u32::from_str_radix(hex_part, 16)
            && let Some((mime, bytes)) = asset_provider().read_font(inst)
        {
            return http_reply(http::StatusCode::OK, mime, bytes);
        }
        return http_reply(http::StatusCode::NOT_FOUND, "text/plain", Vec::new());
    }
    if uri_path.starts_with("/Layouts/") || uri_path.starts_with("/layouts/") {
        let rel = uri_path.trim_start_matches('/');
        // Raw declarative layout root; recursive composition is Base-owned.
        if let Ok(json_val) = asset_provider().load_layout(rel)
            && let Ok(bytes) = serde_json::to_vec(&json_val)
        {
            return http_reply(
                http::StatusCode::OK,
                "application/json; charset=utf-8",
                bytes,
            );
        }
        return http_reply(
            http::StatusCode::NOT_FOUND,
            "application/json",
            b"{}".to_vec(),
        );
    }
    if uri_path.starts_with("/Graphics/") || uri_path.starts_with("/graphics/") {
        let rel = uri_path.trim_start_matches('/');
        if let Some((mime, bytes)) = asset_provider().read_asset(rel) {
            return http_reply(http::StatusCode::OK, mime, bytes);
        }
        return http_reply(http::StatusCode::NOT_FOUND, "text/plain", Vec::new());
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
            let _tid_guard = WorkerTidGuard::enter();
            let mut builder = EventLoopBuilder::<WinCmd>::with_user_event();
            builder.with_any_thread(true);
            builder.with_dpi_aware(false);
            let event_loop = builder.build();
            let proxy = event_loop.create_proxy();
            let _ = tx.send(proxy.clone());

            let mut web_ctx = WebContext::new(Some(cache_dir));
            #[allow(clippy::type_complexity)]
            let mut active: HashMap<String, (Window, WebView, (String, u64, u64, bool), bool)> =
                HashMap::new();
            let mut loaded_applicator_revision = 0;
            let mut id_map: HashMap<WindowId, String> = HashMap::new();
            struct ActiveWindowDrag {
                window_id: WindowId,
                hwnd: usize,
                start_cursor: (i32, i32),
                start_win: (i32, i32),
                last_cursor: (i32, i32),
            }
            let mut active_drag: Option<ActiveWindowDrag> = None;

            let sync_maximized_state = |win_key: &str, win: &Window, wv: &WebView, prev_max: &mut bool| {
                let is_max = win.is_maximized();
                if *prev_max == is_max {
                    return;
                }
                *prev_max = is_max;
                let flag_str = if is_max { "true" } else { "false" };
                let _ = wv.evaluate_script(&format!(
                    "if (window.__simoderSetWindowMaximized) window.__simoderSetWindowMaximized({flag_str});"
                ));
                global_simoder_runtime().push_app_window_events([AppWindowEvent {
                    owner_generation: None,
                    window_id: win_key.to_string(),
                    action: "window_maximized_changed".to_string(),
                    target_id: None,
                    value: Some(flag_str.to_string()),
                }]);
                crate::win32_ui_sync::dispatch_app_window_events_now();
                wake_ui_dispatch();
            };

            event_loop.run(move |event, target, control_flow| {
                *control_flow = ControlFlow::Wait;
                match event {
                    Event::WindowEvent {
                        event: WindowEvent::CloseRequested,
                        window_id,
                        ..
                    }
                    | Event::UserEvent(WinCmd::Frame { window_id, action: FrameAction::Close }) => {
                        if active_drag.as_ref().is_some_and(|d| d.window_id == window_id) {
                            active_drag = None;
                        }
                        if let Some(win_key) = id_map.remove(&window_id) {
                            #[cfg(target_arch = "x86")]
                            crate::win32_eawebkit_inspector::close_window(&win_key);
                            active.remove(&win_key);
                            global_simoder_runtime().push_app_window_events([AppWindowEvent {
                                owner_generation: None,
                                window_id: win_key,
                                action: "window_closed".to_string(),
                                target_id: None,
                                value: None,
                            }]);
                            crate::win32_ui_sync::dispatch_app_window_events_now();
                            wake_ui_dispatch();
                        }
                    }
                    Event::WindowEvent {
                        event: WindowEvent::Resized(_),
                        window_id,
                        ..
                    } => {
                        if let Some(win_key) = id_map.get(&window_id).cloned()
                            && let Some((win, wv, _, prev_max)) = active.get_mut(&win_key)
                        {
                            sync_maximized_state(&win_key, win, wv, prev_max);
                        }
                    }
                    Event::UserEvent(WinCmd::Frame { window_id, action }) => {
                        if let Some(win_key) = id_map.get(&window_id).cloned()
                            && let Some((win, wv, _, prev_max)) = active.get_mut(&win_key)
                        {
                            match action {
                                FrameAction::Drag => {
                                    if !win.is_maximized() {
                                        let hwnd = win.hwnd() as usize;
                                        if crate::win32_window_dispatch::is_primary_mouse_button_down()
                                            && let (Some(cur), Some(win_pos)) = (
                                                crate::win32_window_dispatch::query_cursor_screen_pos(),
                                                crate::win32_window_dispatch::query_window_outer_pos(hwnd),
                                            )
                                        {
                                            active_drag = Some(ActiveWindowDrag {
                                                window_id,
                                                hwnd,
                                                start_cursor: cur,
                                                start_win: win_pos,
                                                last_cursor: cur,
                                            });
                                        } else {
                                            let _ = win.drag_window();
                                        }
                                    }
                                }
                                FrameAction::Minimize => {
                                    if active_drag.as_ref().is_some_and(|d| d.window_id == window_id) {
                                        active_drag = None;
                                    }
                                    win.set_minimized(true);
                                }
                                FrameAction::Maximize => {
                                    if active_drag.as_ref().is_some_and(|d| d.window_id == window_id) {
                                        active_drag = None;
                                    }
                                    win.set_maximized(!win.is_maximized());
                                    sync_maximized_state(&win_key, win, wv, prev_max);
                                }
                                FrameAction::Close => {}
                            }
                        }
                    }
                    Event::UserEvent(WinCmd::Shutdown) => {
                        active_drag = None;
                        active.clear();
                        id_map.clear();
                        *control_flow = ControlFlow::Exit;
                    }
                    #[cfg(feature = "dev-ui-overlays")]
                    Event::UserEvent(WinCmd::DevUiCommand { window_id, mod_id, command }) => {
                        if let Some((_, wv, _, _)) = active.get(&window_id)
                            && crate::win32_dev_ui::dev_ui_window_command_status(&mod_id, &command) == "approved"
                            && let Ok(packet) = build_dev_ui_packet(
                                "window_command", &serde_json::json!({ "command": command }),
                            )
                            && let Ok(mod_id_js) = serde_json::to_string(&mod_id)
                            && let Ok(packet_js) = serde_json::to_string(&packet)
                        {
                            let _ = wv.evaluate_script(&format!(
                                "window.__simoderInvokeDevUi && window.__simoderInvokeDevUi({mod_id_js}, {packet_js});"
                            ));
                        }
                    }
                    #[cfg(not(feature = "dev-ui-overlays"))]
                    Event::UserEvent(WinCmd::DevUiCommand { .. }) => {}
                    Event::UserEvent(WinCmd::GameRpcReply { window_id, request_id, result, inspector_binding }) => {
                        if let Some((win, wv, _, _)) = active.get(&window_id)
                            && inspector_binding.is_none_or(|(id, generation)| {
                                win.id() == id && shared_state().lock().windows.get(&window_id)
                                    .is_some_and(|spec| spec.inspection && spec.owner_generation == generation)
                            })
                            && let (Ok(id_js), Ok(payload_js)) = (
                                serde_json::to_string(&request_id),
                                serde_json::to_string(match &result {
                                    Ok(text) => text.as_str(),
                                    Err(err) => err.as_str(),
                                }),
                            )
                        {
                            let ok = result.is_ok();
                            let _ = wv.evaluate_script(&format!(
                                "if (window.__simoderGameRpcResolve) window.__simoderGameRpcResolve({id_js}, {ok}, {payload_js});"
                            ));
                        }
                    }
                    Event::UserEvent(WinCmd::FrameReady { window_id, ready, revision, renderer }) => {
                        if let Some(key) = id_map.get(&window_id)
                            && let Some((win, _, _, _)) = active.get(key)
                        {
                            let state = shared_state().lock();
                            let current = state.applicator_revision == renderer
                                && state.windows.get(key).is_some_and(|spec| spec.revision == revision && spec.frame.is_some());
                            if current && win.is_decorated() == ready {
                                win.set_decorations(!ready);
                                crate::win32_window_dispatch::set_window_sharp_corners(win.hwnd() as usize, ready);
                            }
                        }
                    }
                    Event::NewEvents(StartCause::Init) | Event::UserEvent(WinCmd::SyncAll) => {
                        let (desired, applicator_revision) = {
                            let state = shared_state().lock();
                            (state.windows.clone(), state.applicator_revision)
                        };
                        let reload_applicator = applicator_revision != loaded_applicator_revision;
                        loaded_applicator_revision = applicator_revision;
                        let stale_keys: Vec<String> = active
                            .keys()
                            .filter(|k| !desired.contains_key(*k))
                            .cloned()
                            .collect();
                        for k in stale_keys {
                            #[cfg(target_arch = "x86")]
                            crate::win32_eawebkit_inspector::close_window(&k);
                            if let Some((win, _wv, _, _)) = active.remove(&k) {
                                id_map.remove(&win.id());
                            }
                        }

                        for (win_key, spec) in desired {
                            let version = (spec.owner_mod_id.clone(), spec.owner_generation, spec.revision, spec.inspection);
                            #[cfg(target_arch = "x86")]
                            if active.get(&win_key).is_some_and(|(_, _, revision, _)| {
                                revision.0 != version.0 || revision.1 != version.1 || revision.3 != version.3
                            }) && let Some((win, _webview, _, _)) = active.remove(&win_key) {
                                id_map.remove(&win.id());
                                crate::win32_eawebkit_inspector::close_window(&win_key);
                            }
                            if let Some((win, wv, prev_rev, _)) = active.get_mut(&win_key) {
                                if *prev_rev != version || reload_applicator {
                                    *prev_rev = version;
                                    win.set_title(&spec.title);
                                    if (reload_applicator || spec.frame.is_none()) && !win.is_decorated() {
                                        win.set_decorations(true);
                                        crate::win32_window_dispatch::set_window_sharp_corners(win.hwnd() as usize, false);
                                    }
                                    let script = if reload_applicator {
                                        "if (window.__simoderReloadApplicator) window.__simoderReloadApplicator();"
                                    } else {
                                        "if (window.__simoderRefreshWindow) window.__simoderRefreshWindow();"
                                    };
                                    let _ = wv.evaluate_script(script);
                                }
                                continue;
                            }

                            let win_res = WindowBuilder::new()
                                .with_title(&spec.title)
                                .with_decorations(spec.frame.is_none())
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
                            let ipc_window_id = win.id();
                            let ipc_window_key = win_key.clone();
                            let ipc_proxy = proxy.clone();
                            let inspection_owner = spec.inspection.then(|| spec.owner_mod_id.clone());
                            let builder = WebViewBuilder::new_with_web_context(&mut web_ctx)
                                .with_devtools(true)
                                .with_custom_protocol("simoder".into(), move |_id, req| {
                                    let path = req.uri().path().to_string();
                                    handle_protocol(&path, inspection_owner.as_deref()).map(Into::into)
                                });
                            #[cfg(target_arch = "x86")]
                            let (builder, ipc_owner, ipc_bundle) = {
                                use super::inspector_bundle::{Bundle, response};
                                use crate::win32_eawebkit_inspector::Owner;
                                let owner = Owner { window: win_key.clone(), mod_id: spec.owner_mod_id.clone(),
                                    generation: spec.owner_generation };
                                let protocol_owner = owner.clone();
                                let cache = Arc::new(OnceLock::new());
                                let protocol_cache = Arc::clone(&cache);
                                let builder = if !spec.inspection { builder } else {
                                    builder.with_custom_protocol("simoder-inspector".into(), move |_id, req| {
                                        if !owns_inspector_window(&protocol_owner)
                                        {
                                            return response(http::StatusCode::FORBIDDEN, "text/plain", Vec::new()).map(Into::into);
                                        }
                                        match protocol_cache.get_or_init(|| Bundle::load(&protocol_owner.mod_id)) {
                                            Ok(bundle) if bundle.is_current(&protocol_owner.mod_id) =>
                                                bundle.respond(req.uri().path()).map(Into::into),
                                            Ok(_) => response(http::StatusCode::FORBIDDEN, "text/plain", Vec::new()).map(Into::into),
                                            Err(error) => response(http::StatusCode::FORBIDDEN,
                                                "text/plain; charset=utf-8", error.as_bytes().to_vec()).map(Into::into),
                                        }
                                    })
                                };
                                (builder, owner, cache)
                            };
                            let wv_res = builder
                                .with_ipc_handler(move |req| {
                                    #[cfg(target_arch = "x86")]
                                    if req.uri().scheme_str() != Some("http")
                                        || req.uri().authority().map(|value| value.as_str()) != Some("simoder.localhost")
                                    {
                                        return;
                                    }
                                    if let Ok(env) = serde_json::from_str::<IpcEnvelope>(req.body()) {
                                        if env.window_id != ipc_window_key {
                                            return;
                                        }
                                        let Some((generation, frame, owner_mod_id)) = shared_state().lock().windows.get(&ipc_window_key)
                                            .map(|spec| (spec.owner_generation, spec.frame.clone(), spec.owner_mod_id.clone())) else { return };
                                        #[cfg(target_arch = "x86")]
                                        if generation != ipc_owner.generation || owner_mod_id != ipc_owner.mod_id {
                                            return;
                                        }
                                        if let Some(call) = env.game_rpc {
                                            let request_id = call.request_id.clone();
                                            if let Err(err) = call.validate() {
                                                send_game_rpc_error(&ipc_proxy, &ipc_window_key, &request_id, err);
                                                return;
                                            }
                                            #[cfg(target_arch = "x86")]
                                            if matches!(call.op.as_str(),
                                                "inspector_open" | "inspector_poll" | "inspector_send" | "inspector_close")
                                            {
                                                use crate::win32_eawebkit_inspector::request;
                                                let result = if owns_inspector_window(&ipc_owner)
                                                    && ipc_bundle.get().and_then(|bundle| bundle.as_ref().ok())
                                                        .is_some_and(|bundle| bundle.is_current(&ipc_owner.mod_id))
                                                {
                                                    request(ipc_owner.clone(), &call.op, call.args)
                                                } else {
                                                    Err("The approved Web Inspector frontend is not available in this window".to_string())
                                                };
                                                let _ = ipc_proxy.send_event(WinCmd::GameRpcReply {
                                                    window_id: ipc_window_key.clone(), request_id, result,
                                                    inspector_binding: Some((ipc_window_id, ipc_owner.generation)),
                                                });
                                                wake_ui_dispatch();
                                                return;
                                            }
                                            if GAME_RPC_INFLIGHT.load(Ordering::Acquire) >= MAX_GAME_RPC_INFLIGHT {
                                                send_game_rpc_error(
                                                    &ipc_proxy,
                                                    &ipc_window_key,
                                                    &request_id,
                                                    "too many concurrent game RPC requests",
                                                );
                                                return;
                                            }
                                            GAME_RPC_INFLIGHT.fetch_add(1, Ordering::AcqRel);
                                            let proxy = ipc_proxy.clone();
                                            let owner = owner_mod_id.clone();
                                            let reply_window_key = ipc_window_key.clone();
                                            let op = call.op;
                                            let args = call.args;
                                            std::thread::spawn(move || {
                                                let result = {
                                                        let _ = (&owner, &op, &args);
                                                        Err("dev_ui overlay pipeline is disabled in this build (dev-ui-overlays feature off)".to_string())
                                                    };
                                                GAME_RPC_INFLIGHT.fetch_sub(1, Ordering::AcqRel);
                                                let _ = proxy.send_event(WinCmd::GameRpcReply {
                                                    window_id: reply_window_key,
                                                    request_id,
                                                    result,
                                                    inspector_binding: None,
                                                });
                                            });
                                            return;
                                        }
                                        if let Some(ready) = env.frame_ready {
                                            let _ = ipc_proxy.send_event(WinCmd::FrameReady {
                                                window_id: ipc_window_id,
                                                ready,
                                                revision: env.revision,
                                                renderer: env.renderer,
                                            });
                                            return;
                                        }
                                        if env.toggle_maximize {
                                            if frame.as_ref().and_then(|f| f.maximize_action.as_ref()).is_some() {
                                                let _ = ipc_proxy.send_event(WinCmd::Frame {
                                                    window_id: ipc_window_id,
                                                    action: FrameAction::Maximize,
                                                });
                                            }
                                            return;
                                        }
                                        if let Some(target) = env.drag_target {
                                            if frame.as_ref().and_then(|f| f.drag_target.as_deref()) == Some(target.as_str()) {
                                                let _ = ipc_proxy.send_event(WinCmd::Frame {
                                                    window_id: ipc_window_id,
                                                    action: FrameAction::Drag,
                                                });
                                            }
                                            return;
                                        }
                                        if let Some(err_msg) = env.error.filter(|s| !s.is_empty()) {
                                            emit_log(
                                                LogLevel::Error,
                                                LogSourceType::Mod,
                                                "simoder.windows",
                                                &format!("AppWindow '{}' JS error: {err_msg}", env.window_id),
                                            );
                                        }
                                        if let Some(warn_msg) = env.warn.filter(|s| !s.is_empty()) {
                                            emit_log(
                                                LogLevel::Warning,
                                                LogSourceType::Mod,
                                                "simoder.windows",
                                                &format!("AppWindow '{}' JS warning: {warn_msg}", env.window_id),
                                            );
                                        }
                                        if let Some(sound_id) = env.sound_id.filter(|&id| id > 0) {
                                            crate::win32_ui_sync::enqueue_ui_sound(sound_id);
                                            wake_ui_dispatch();
                                        }
                                        let mut closing = false;
                                        let evs: Vec<AppWindowEvent> = env
                                            .events
                                            .into_iter()
                                            .filter(|ev| {
                                                if closing || ev.owner_generation != Some(generation) {
                                                    return false;
                                                }
                                                if let Some(action) = frame.as_ref().and_then(|frame| FrameAction::from_control(frame, &ev.action)) {
                                                    closing = action == FrameAction::Close;
                                                    let _ = ipc_proxy.send_event(WinCmd::Frame { window_id: ipc_window_id, action });
                                                    return false;
                                                }
                                                true
                                            })
                                            .map(|ev| AppWindowEvent {
                                                owner_generation: ev.owner_generation,
                                                window_id: env.window_id.clone(),
                                                action: ev.action,
                                                target_id: ev.target_id,
                                                value: ev.value,
                                            })
                                            .collect();
                                        if let Some(clip) = env.clipboard_text.filter(|s| !s.is_empty()) {
                                            let _ = crate::win32_semantic_abi::copy_text_to_clipboard(&clip);
                                        }
                                        if !evs.is_empty() {
                                            global_simoder_runtime().push_app_window_events(evs);
                                            crate::win32_ui_sync::dispatch_app_window_events_now();
                                            wake_ui_dispatch();
                                        }
                                    }
                                })
                                .with_url(&url)
                                .build(&win);

                            match wv_res {
                                Ok(wv) => {
                                    if spec.frame.is_some() {
                                        crate::win32_window_dispatch::set_window_sharp_corners(
                                            win.hwnd() as usize,
                                            true,
                                        );
                                    }
                                    let initial_max = win.is_maximized();
                                    id_map.insert(win.id(), win_key.clone());
                                    active.insert(win_key, (win, wv, version, initial_max));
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
                if *control_flow != ControlFlow::Exit
                    && let Some(drag) = active_drag.as_mut()
                {
                    if !id_map.contains_key(&drag.window_id)
                        || !crate::win32_window_dispatch::is_primary_mouse_button_down()
                    {
                        active_drag = None;
                    } else {
                        if let Some(cur) = crate::win32_window_dispatch::query_cursor_screen_pos()
                            && cur != drag.last_cursor
                        {
                            let nx = drag.start_win.0 + (cur.0 - drag.start_cursor.0);
                            let ny = drag.start_win.1 + (cur.1 - drag.start_cursor.1);
                            crate::win32_window_dispatch::move_window_outer_pos(drag.hwnd, nx, ny);
                            drag.last_cursor = cur;
                        }
                        *control_flow = ControlFlow::WaitUntil(
                            std::time::Instant::now() + std::time::Duration::from_millis(8),
                        );
                    }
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

/// Set the game data directory and WebView2 cache root used by the app-window host.
pub fn configure_paths(game_data_dir: &Path, data_root: &Path) {
    let mut st = shared_state().lock();
    st.game_data_dir = Some(game_data_dir.to_path_buf());
    st.cache_dir = Some(data_root.join("cache").join("webview2"));
    drop(st);
    configure_shared_game_data_dir(game_data_dir);
}

/// Reconcile the standalone app windows with the requested specs and applicator script.
///
/// Starts the window worker on demand and is a no-op when nothing changed.
pub fn sync_windows(windows: &[AppWindowSpec], applicator_script: &str) {
    let windows = if applicator_script.is_empty() {
        &[]
    } else {
        windows
    };
    let has_windows = !windows.is_empty();
    let existing_proxy = proxy_slot().lock().clone();
    {
        let mut st = shared_state().lock();
        let unchanged = st.applicator_script == applicator_script
            && st.windows.len() == windows.len()
            && windows.iter().all(|w| {
                st.windows.get(&w.window_id).is_some_and(|prev| {
                    prev.owner_mod_id == w.owner_mod_id
                        && prev.owner_generation == w.owner_generation
                        && prev.revision == w.revision
                        && prev.title == w.title
                        && prev.inspection == w.inspection
                })
            });
        if unchanged && (existing_proxy.is_some() || !has_windows) {
            return;
        }
        if st.applicator_script != applicator_script {
            st.applicator_revision = st.applicator_revision.saturating_add(1);
            st.applicator_script = applicator_script.to_string();
        }
        st.windows.clear();
        for w in windows {
            st.windows.insert(w.window_id.clone(), w.clone());
        }
    }
    if !has_windows && existing_proxy.is_none() {
        return;
    }
    if let Some(proxy) = existing_proxy.or_else(ensure_worker_started) {
        let _ = proxy.send_event(WinCmd::SyncAll);
    }
}

/// Dispatch an approved Dev UI command to its owner's standalone window.
pub(super) fn invoke_dev_ui(
    owner: &str,
    window: &str,
    mod_id: &str,
    command: &str,
) -> &'static str {
    let owned = shared_state()
        .lock()
        .windows
        .get(window)
        .is_some_and(|spec| spec.owner_mod_id == owner);
    if !owned {
        return "unavailable";
    }
    let status = crate::win32_dev_ui::dev_ui_window_command_status(mod_id, command);
    if status != "approved" {
        return status;
    }
    if let Some(proxy) = proxy_slot().lock().as_ref()
        && proxy
            .send_event(WinCmd::DevUiCommand {
                window_id: window.to_string(),
                mod_id: mod_id.to_string(),
                command: command.to_string(),
            })
            .is_ok()
    {
        "approved"
    } else {
        "unavailable"
    }
}

/// Ask the app-window worker to shut down and detach its proxy.
pub fn shutdown() {
    if let Some(proxy) = proxy_slot().lock().take() {
        let _ = proxy.send_event(WinCmd::Shutdown);
    }
}
