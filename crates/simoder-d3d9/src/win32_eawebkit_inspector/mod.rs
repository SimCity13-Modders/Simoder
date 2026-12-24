#![allow(unsafe_code)]

//! On-demand EAWebKit transport for a content-pinned, approved AppWindow.

mod ffi;
mod session;

pub(crate) use session::{Owner, close_window, request};
use session::{Phase, SESSION};

use std::cell::Cell;
use std::ffi::CString;
use std::time::Duration;

use serde::Deserialize;

use crate::eawebkit_bridge::{active_inspector_view, contains_inspector_view};
use crate::win32_dev_ui::dev_ui_mod_status;
use crate::win32_hook_util::read_struct;
use crate::win32_loader::LOADER_STOPPING;
use std::sync::atomic::Ordering;

const MAX_EVENTS: usize = 256;
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

// The engine creates InspectorFrontendHost when the auxiliary document is loaded. The
// destination has no browser UI or external resources, and blocks its original file navigation.
const SHIM: &[u8] = br#"<script>
(function () {
    var pending = [], chars = 0, overflow = false, disconnected = false;
    window.WebInspector = {
        dispatchMessageFromBackend: function (packet) {
            var event = typeof packet === "string" ? JSON.parse(packet) : packet;
            if (event.method === "Inspector.disconnectFromBackend") {
                disconnected = true;
            }
            var message = typeof packet === "string" ? packet : JSON.stringify(packet);
            if (pending.length >= 128 || chars + message.length > 8000000) {
                overflow = true;
                return;
            }
            chars += message.length;
            pending.push(message);
        }
    };
    window.simoderInspectorDisconnected = function () { return disconnected ? "yes" : "no"; };
    window.simoderInspectorDrain = function () {
        var result = JSON.stringify({messages: pending, overflow: overflow});
        pending = [];
        chars = 0;
        overflow = false;
        return result;
    };
    InspectorFrontendHost.loaded();
}());
</script>"#;

#[derive(Clone, Copy, Default)]
struct Views {
    inspected: usize,
    frontend: usize,
    retired: usize,
    navigation_blocked: bool,
    controller_closed: bool,
}

thread_local! { static VIEWS: Cell<Views> = Cell::new(Views::default()); }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Events {
    messages: Vec<String>,
    overflow: bool,
}

fn phase() -> Option<Phase> {
    session::phase(LOADER_STOPPING.load(Ordering::Acquire))
}

/// Revoke a session promptly, including while the game is stopped in the nested debugger loop.
fn check_owner() {
    let owner = SESSION.lock().as_ref().map(|session| session.owner.clone());
    if let Some(owner) = owner
        && (dev_ui_mod_status(&owner.mod_id) != "approved"
            || !crate::app_windows::owns_inspector_window(&owner))
    {
        fail("The Inspector window or its Dev UI approval expired".into());
    }
}

fn fail(error: String) {
    if let Some(session) = SESSION.lock().as_mut() {
        session.failure.get_or_insert(error);
        session.phase = Phase::Closing;
    }
}

/// Drive commands at the ordinary UI tick. The Inspector pause callback drives its own loop.
pub(crate) fn tick(hwnd: usize) {
    let Some(current) = phase() else { return };
    if current == Phase::Closed {
        return;
    }
    check_owner();
    let result = match phase() {
        Some(Phase::Opening) => attach(hwnd),
        Some(Phase::Ready) => pump(),
        Some(Phase::Closing) => detach(hwnd),
        _ => Ok(()),
    };
    if let Err(error) = result {
        fail(error);
    }
}

fn attach(hwnd: usize) -> Result<(), String> {
    let api = ffi::api()?;
    let inspected = active_inspector_view(hwnd)?;
    api.validate_view(inspected)?;
    api.install(&[
        (2, load_update),
        (5, create_view),
        (6, destroy_view),
        (7, view_update),
        (8, cursor_changed),
        (10, link_notification),
        (13, text_input_state),
        (14, clipboard),
        (15, process_events),
    ])?;
    VIEWS.set(Views {
        inspected,
        ..Views::default()
    });
    api.show_inspector(inspected, true)?;
    let views = VIEWS.get();
    if views.frontend == 0 || !views.navigation_blocked {
        return Err("The native Inspector did not create an isolated frontend".into());
    }
    api.set_html(views.frontend, SHIM)?;
    collect(views.frontend)?;
    if let Some(session) = SESSION.lock().as_mut()
        && session.phase == Phase::Opening
    {
        session.phase = Phase::Ready;
    }
    crate::win32_loader::emit_log(
        simoder_core::LogLevel::Info,
        simoder_core::LogSourceType::Loader,
        "simoder.eawebkit.inspector",
        "Attached native Inspector session",
    );
    Ok(())
}

fn detach(hwnd: usize) -> Result<(), String> {
    let views = VIEWS.get();
    if views.frontend != 0 {
        let api = ffi::api()?;
        if !views.controller_closed {
            if contains_inspector_view(hwnd, views.inspected) {
                close_controller(views.inspected)?;
            } else if api.evaluate_text(views.frontend, "window.simoderInspectorDisconnected();")?
                != "yes"
            {
                return Err("The inspected View left the game context before closing".into());
            }
        }
        let frontend = VIEWS.get().frontend;
        if frontend != 0 {
            // The controller is closed. Complete auxiliary cleanup after the debug loop exits.
            api.evaluate(frontend, c"InspectorFrontendHost.disconnectFromBackend();")?;
        }
        if VIEWS.get().frontend != 0 {
            return Err("EAWebKit did not release its Inspector View".into());
        }
    }
    reap()?;
    VIEWS.set(Views::default());
    if let Some(session) = SESSION.lock().as_mut() {
        session.commands.clear();
        session.phase = Phase::Closed;
    }
    Ok(())
}

fn close_controller(inspected: usize) -> Result<(), String> {
    ffi::api()?.show_inspector(inspected, false)?;
    VIEWS.update(|views| Views {
        controller_closed: true,
        ..views
    });
    Ok(())
}

fn reap() -> Result<(), String> {
    let views = VIEWS.get();
    if views.retired != 0 {
        // Retiring after the SDK callback returns keeps the execution context live during close.
        ffi::api()?.destroy_view(views.retired)?;
        VIEWS.set(Views {
            retired: 0,
            ..views
        });
    }
    Ok(())
}

fn send(frontend: usize, packet: &str) -> Result<(), String> {
    let literal = serde_json::to_string(packet)
        .map_err(|error| error.to_string())?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let code = CString::new(format!(
        "InspectorFrontendHost.sendMessageToBackend({literal});"
    ))
    .map_err(|error| error.to_string())?;
    ffi::api()?.evaluate(frontend, &code)
}

fn collect(frontend: usize) -> Result<(), String> {
    let reply = ffi::api()?.evaluate_text(frontend, "window.simoderInspectorDrain();")?;
    let batch: Events = serde_json::from_str(&reply).map_err(|error| error.to_string())?;
    let mut slot = SESSION.lock();
    let session = slot.as_mut().ok_or("The Inspector session was retired")?;
    let bytes = batch.messages.iter().map(String::len).sum::<usize>();
    if batch.overflow
        || session.events.len() + batch.messages.len() > MAX_EVENTS
        || session.event_bytes + bytes > MAX_EVENT_BYTES
    {
        return Err("EAWebKit Inspector event buffer overflowed".into());
    }
    session.events.extend(batch.messages);
    session.event_bytes += bytes;
    Ok(())
}

fn pump() -> Result<(), String> {
    while phase() == Some(Phase::Ready) {
        let frontend = VIEWS.get().frontend;
        if frontend == 0 {
            return Err("EAWebKit Inspector frontend was closed".into());
        }
        let next = SESSION
            .lock()
            .as_mut()
            .and_then(|session| session.commands.pop_front());
        let Some(command) = next else { break };
        send(frontend, &command)?;
    }
    let frontend = VIEWS.get().frontend;
    if frontend != 0 && phase() == Some(Phase::Ready) {
        collect(frontend)?;
    }
    Ok(())
}

fn is_auxiliary(view: usize) -> bool {
    let state = VIEWS.get();
    view != 0 && (view == state.frontend || view == state.retired)
}

// SAFETY: The installed thunk uses the pinned EAWebKitClient x86 member ABI.
unsafe extern "thiscall-unwind" fn create_view(receiver: usize, event: usize) {
    let state = VIEWS.get();
    if phase() != Some(Phase::Opening)
        || state.frontend != 0
        || read_struct::<usize>(event) != Some(state.inspected)
        || read_struct::<u32>(event + 12) != Some(3)
    {
        ffi::forward(5, receiver, event);
        return;
    }
    let result = (|| {
        let api = ffi::api()?;
        let frontend = api.create_view()?;
        VIEWS.set(Views { frontend, ..state });
        if let Err(error) = api.initialize_view(frontend) {
            VIEWS.set(Views {
                retired: frontend,
                ..state
            });
            return Err(error);
        }
        ffi::set_created_view(event, frontend);
        Ok(())
    })();
    if let Err(error) = result {
        fail(error);
    }
}

// SAFETY: Identical callback ABI; destruction is deferred until the SDK call unwinds.
unsafe extern "thiscall-unwind" fn destroy_view(receiver: usize, event: usize) {
    let state = VIEWS.get();
    if let Some(view) = read_struct::<usize>(event)
        && is_auxiliary(view)
        && read_struct::<u32>(event + 8) == Some(2)
    {
        if view == state.frontend {
            VIEWS.set(Views {
                frontend: 0,
                retired: view,
                ..state
            });
        }
        return;
    }
    ffi::forward(6, receiver, event);
}

// SAFETY: The SDK supplies a four-word ProcessEventsInfo for the owning thread during a pause.
unsafe extern "thiscall-unwind" fn process_events(receiver: usize, event: usize) {
    let state = VIEWS.get();
    if state.frontend == 0
        || !read_struct::<ffi::ProcessEvents>(event).is_some_and(|info| {
            info.target.view == state.inspected && info.frontend.view == state.frontend
        })
    {
        ffi::forward(15, receiver, event);
        return;
    }
    if phase() == Some(Phase::Ready) {
        check_owner();
    }
    if phase() == Some(Phase::Ready)
        && let Err(error) = pump()
    {
        fail(error);
    }
    if phase() != Some(Phase::Ready) {
        // Closing the native controller detaches its debugger listener and exits this pause.
        // The SDK passed the still-live inspected View in ProcessEventsInfo.
        let current = VIEWS.get();
        if current.frontend != 0
            && !current.controller_closed
            && let Err(error) = close_controller(state.inspected)
        {
            fail(error);
        }
    }
    std::thread::sleep(Duration::from_millis(1));
}

// SAFETY: For this SDK, LinkNotification starts with its originating View pointer.
unsafe extern "thiscall-unwind" fn link_notification(receiver: usize, event: usize) {
    if read_struct::<usize>(event).is_some_and(is_auxiliary) {
        ffi::deny_navigation(event);
        if read_struct::<u32>(event + 592) == Some(1) {
            VIEWS.update(|state| Views {
                navigation_blocked: true,
                ..state
            });
        }
    } else {
        ffi::forward(10, receiver, event);
    }
}

// SAFETY: LoadInfo's first word is the View; its retail event enum is used by the game thunk.
unsafe extern "thiscall-unwind" fn load_update(receiver: usize, event: usize) {
    let view = read_struct::<usize>(event);
    if view.is_some_and(is_auxiliary) {
        return;
    }
    let state = VIEWS.get();
    if state.inspected != 0
        && view == Some(state.inspected)
        && read_struct::<u32>(event + 0x128) == Some(1)
    {
        fail("The inspected EAWebKit document changed".into());
    }
    ffi::forward(2, receiver, event);
}

macro_rules! filter_auxiliary {
    ($name:ident, $slot:literal) => {
        // SAFETY: These x86 event records begin with the originating SDK View pointer.
        unsafe extern "thiscall-unwind" fn $name(receiver: usize, event: usize) {
            if !read_struct::<usize>(event).is_some_and(is_auxiliary) {
                ffi::forward($slot, receiver, event);
            }
        }
    };
}
filter_auxiliary!(view_update, 7);
filter_auxiliary!(cursor_changed, 8);
filter_auxiliary!(text_input_state, 13);
filter_auxiliary!(clipboard, 14);
