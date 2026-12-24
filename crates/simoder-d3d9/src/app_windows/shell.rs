#![forbid(unsafe_code)]

//! HTML5 host shell for standalone non-modal `AppWindow`s running the exact same
//! `SimCity_App.package` `window.scrui` (`7D14BE70.js`) + `Simoder-Base/ui/applicator.js`
//! inside the WebView2 process.

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn escape_inline_js_json(raw: &str) -> String {
    serde_json::to_string(raw)
        .unwrap_or_else(|_| "\"{}\"".to_string())
        .replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// Build the HTML document served at `simoder://localhost/window/<window_id>`.
pub fn render_app_window_html(
    window_id: &str,
    title: &str,
    initial_packet_json: Option<&str>,
) -> String {
    let title_esc = escape_html(title);
    let win_id_json = serde_json::to_string(window_id).unwrap_or_else(|_| "\"window\"".to_string());
    let initial_bootstrap = match initial_packet_json {
        Some(pkt) => {
            let pkt_lit = escape_inline_js_json(pkt);
            format!("var __initPkt = {pkt_lit};\n__simoderApplyPacketRaw(__initPkt);")
        }
        None => "window.__simoderRefreshWindow();".to_string(),
    };
    let game_rpc_js = r#"
window.__simoderGameRpcPending = {};
window.__simoderGameRpcSeq = 0;
window.__simoderGameRpc = function (op, args) {
    return new Promise(function (resolve, reject) {
        if (!window.ipc || typeof window.ipc.postMessage !== "function") {
            reject(new Error("host IPC unavailable"));
            return;
        }
        var id = "rpc" + (++window.__simoderGameRpcSeq);
        var timer = setTimeout(function () {
            if (window.__simoderGameRpcPending[id]) {
                delete window.__simoderGameRpcPending[id];
                reject(new Error("game RPC timeout: " + String(op)));
            }
        }, 10000);
        window.__simoderGameRpcPending[id] = { resolve: resolve, reject: reject, timer: timer };
        try {
            window.ipc.postMessage(JSON.stringify({
                windowId: window.__simoderAppWindowId,
                gameRpc: { requestId: id, op: String(op), args: args || {} }
            }));
        } catch (err) {
            clearTimeout(timer);
            delete window.__simoderGameRpcPending[id];
            reject(err);
        }
    });
};
window.__simoderGameRpcResolve = function (requestId, ok, payload) {
    var pending = window.__simoderGameRpcPending[requestId];
    if (!pending) return;
    clearTimeout(pending.timer);
    delete window.__simoderGameRpcPending[requestId];
    if (!ok) {
        pending.reject(new Error(String(payload || "game RPC failed")));
        return;
    }
    try {
        pending.resolve(JSON.parse(payload));
    } catch (err) {
        pending.reject(err);
    }
};
"#;

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8" />
<base href="/" />
<title>{title_esc}</title>
<style>
html, body, .simoder-app-window-slot {{
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: hidden;
    box-sizing: border-box;
}}
</style>
</head>
<body>
<script>
window.__simoderMockPhase = "app.window";
window.__simoderAppWindowId = {win_id_json};
window.__simoderRefreshBusy = false;
window.__simoderRefreshPending = false;
window.__simoderFlushTimer = null;
window.__simoderApplyPacket = null;
var windowDragTarget = null;
var windowFramePacket = null;
window.__simoderWindowMaximized = false;

window.__simoderSetWindowMaximized = function (flag) {{
    var next = !!flag;
    window.__simoderWindowMaximized = next;
    if (document.documentElement && document.documentElement.setAttribute) {{
        document.documentElement.setAttribute("data-simoder-maximized", next ? "true" : "false");
    }}
    if (typeof window.__simoderOnWindowMaximizedChanged === "function") {{
        try {{ window.__simoderOnWindowMaximizedChanged(next); }} catch (_e) {{}}
    }}
}};

window.__simoderWindowHost = {{
    drag: function () {{
        if (!window.ipc || !windowDragTarget) return;
        window.ipc.postMessage(JSON.stringify({{ windowId: window.__simoderAppWindowId, dragTarget: windowDragTarget }}));
    }},
    dragWindow: function () {{
        this.drag();
    }},
    toggleMaximize: function () {{
        if (!window.ipc) return;
        window.ipc.postMessage(JSON.stringify({{ windowId: window.__simoderAppWindowId, toggleMaximize: true }}));
    }},
    isMaximized: function () {{
        return !!window.__simoderWindowMaximized;
    }}
}};

{game_rpc_js}
function __simoderFindDragTarget(node) {{
    if (node && node.nodeType === 3) {{
        node = node.parentNode;
    }}
    while (node && node.getAttribute) {{
        if (node.getAttribute("data-simoder-native-action")
            || node.tagName === "BUTTON" || node.tagName === "INPUT" || node.tagName === "SELECT" || node.tagName === "TEXTAREA"
            || node.getAttribute("role") === "button"
            || (typeof node.className === "string" && node.className.indexOf("simoder-window-controls-tray") >= 0)) return null;
        var id = node.getAttribute("data-simoder-target") || node.id;
        if (id && id === windowDragTarget) {{
            return id;
        }}
        node = node.parentNode;
    }}
    return null;
}}

/** Begin native movement from the declarative drag node. */
document.addEventListener("mousedown", function (event) {{
    if (!windowDragTarget || event.button !== 0 || !window.ipc) return;
    var id = __simoderFindDragTarget(event.target);
    if (id) {{
        event.preventDefault();
        window.ipc.postMessage(JSON.stringify({{
            windowId: window.__simoderAppWindowId,
            dragTarget: id
        }}));
    }}
}}, true);

/** Toggle native window maximization on header double-click. */
document.addEventListener("dblclick", function (event) {{
    if (!windowDragTarget || event.button !== 0 || !window.ipc) return;
    var id = __simoderFindDragTarget(event.target);
    if (id) {{
        event.preventDefault();
        window.ipc.postMessage(JSON.stringify({{
            windowId: window.__simoderAppWindowId,
            toggleMaximize: true
        }}));
    }}
}}, true);

function __simoderReportError(msg) {{
    try {{
        if (window.ipc && typeof window.ipc.postMessage === "function") {{
            window.ipc.postMessage(JSON.stringify({{
                windowId: window.__simoderAppWindowId,
                events: [],
                error: String(msg)
            }}));
        }}
    }} catch (_e) {{}}
}}

function __simoderReportWarn(msg) {{
    try {{
        if (window.ipc && typeof window.ipc.postMessage === "function") {{
            window.ipc.postMessage(JSON.stringify({{
                windowId: window.__simoderAppWindowId,
                events: [],
                warn: String(msg)
            }}));
        }}
    }} catch (_e) {{}}
}}

(function () {{
    if (typeof console !== "undefined") {{
        var origErr = typeof console.error === "function" ? console.error : null;
        console.error = function () {{
            var parts = [];
            for (var i = 0; i < arguments.length; i += 1) parts.push(String(arguments[i]));
            __simoderReportError(parts.join(" "));
            if (origErr) return origErr.apply(console, arguments);
        }};
        var origWarn = typeof console.warn === "function" ? console.warn : null;
        console.warn = function () {{
            var parts = [];
            for (var i = 0; i < arguments.length; i += 1) parts.push(String(arguments[i]));
            __simoderReportWarn(parts.join(" "));
            if (origWarn) return origWarn.apply(console, arguments);
        }};
    }}
}})();

window.onerror = function (message, source, lineno, colno) {{
    __simoderReportError(String(message) + " (" + String(source || "") + ":" + String(lineno || 0) + ":" + String(colno || 0) + ")");
}};
window.addEventListener("unhandledrejection", function (ev) {{
    __simoderReportError("Unhandled rejection: " + String(ev && ev.reason ? ev.reason : "unknown"));
}});
</script>
<script src="/game/js/scrui.js"></script>
<script>
(function () {{
    if (!window.scrui || typeof window.scrui.Initialize !== "function") return;
    try {{
        window.scrui.Assert = function (cond, msg) {{
            if (!cond) {{
                __simoderReportError("scrui.Assert: " + String(msg || "assertion failed"));
            }}
        }};
        window.scrui.Play2DSound = function (soundId) {{
            var id = soundId;
            if (typeof id === "string" && typeof window.scrui.IDFromName === "function") {{
                id = window.scrui.IDFromName(id);
            }}
            var numId = Number(id);
            if (!numId || isNaN(numId) || numId <= 0) return;
            try {{
                if (window.ipc && typeof window.ipc.postMessage === "function") {{
                    window.ipc.postMessage(JSON.stringify({{
                        windowId: window.__simoderAppWindowId,
                        soundId: numId >>> 0
                    }}));
                }}
            }} catch (_e) {{}}
        }};
        if (window.scrui.cLocaleString && window.scrui.cLocaleString.prototype && !("Client" in window)) {{
            window.scrui.cLocaleString.prototype.LoadString = function (cb) {{
                this.mLoaded = true;
                if (typeof cb === "function") cb();
            }};
            window.scrui.cLocaleString.prototype.LoadAndGetTextSynchronous = function () {{
                return this.mFallbackString || "";
            }};
        }}
        window.scrui.Initialize(null, true);
        function syncScruiRootBounds() {{
            if (!window.scrui || !window.scrui.gUIManager || typeof window.scrui.gUIManager.GetRootWindow !== "function") return;
            var rw = window.scrui.gUIManager.GetRootWindow();
            if (rw && typeof rw.SetPosition === "function") {{
                var vw = window.innerWidth || (document.documentElement && document.documentElement.clientWidth) || 1040;
                var vh = window.innerHeight || (document.documentElement && document.documentElement.clientHeight) || 700;
                rw.SetPosition(0, 0, vw, vh);
            }}
            if (typeof window.__simoderApplyPacket === "function") {{
                try {{ window.__simoderApplyPacket('{{"op":"observe"}}'); }} catch (_e) {{}}
            }}
        }}
        syncScruiRootBounds();
        window.addEventListener("resize", syncScruiRootBounds, false);

        function isDevToolsNode(el) {{
            var cur = el;
            while (cur && cur.nodeType === 1) {{
                if (cur.getAttribute && cur.getAttribute("data-simoder-devtools") === "true") return true;
                cur = cur.parentNode;
            }}
            return false;
        }}
        function inspectorBusy() {{
            var ins = window.__simoderUiInspector;
            return !!(ins && (ins.pickMode || ins.drag));
        }}
        function updateControlUnderEvent(ev) {{
            if (!window.scrui || !window.scrui.gUIManager) return;
            var tgt = ev ? ev.target : null;
            if (!tgt || isDevToolsNode(tgt)) return;
            var ctrl = typeof window.scrui.GetControlFromElement === "function"
                ? window.scrui.GetControlFromElement(tgt)
                : null;
            if (ctrl && window.scrui.cRootWindow && ctrl instanceof window.scrui.cRootWindow) {{
                ctrl = null;
            }}
            if (typeof window.scrui.gUIManager.SetControlUnderMouse === "function") {{
                window.scrui.gUIManager.SetControlUnderMouse(ctrl);
            }}
        }}
        document.addEventListener("mousemove", function (ev) {{
            if (!window.scrui || !window.scrui.gUIManager || inspectorBusy() || isDevToolsNode(ev.target)) return;
            updateControlUnderEvent(ev);
            if (typeof window.scrui.gUIManager.MouseMove === "function") {{
                window.scrui.gUIManager.MouseMove(ev, ev.clientX, ev.clientY, !!ev.ctrlKey, !!ev.shiftKey, !!ev.altKey);
            }}
        }}, false);
        document.addEventListener("mousedown", function (ev) {{
            if (!window.scrui || !window.scrui.gUIManager || inspectorBusy() || isDevToolsNode(ev.target)) return;
            if (windowDragTarget && ev && ev.button === 0 && __simoderFindDragTarget(ev.target)) return;
            updateControlUnderEvent(ev);
            if (typeof window.scrui.gUIManager.MouseDown === "function") {{
                window.scrui.gUIManager.MouseDown(ev, ev.button || 0, ev.clientX, ev.clientY, !!ev.ctrlKey, !!ev.shiftKey, !!ev.altKey);
            }}
        }}, false);
        document.addEventListener("mouseup", function (ev) {{
            if (!window.scrui || !window.scrui.gUIManager || inspectorBusy() || isDevToolsNode(ev.target)) return;
            updateControlUnderEvent(ev);
            if (typeof window.scrui.gUIManager.MouseUp === "function") {{
                window.scrui.gUIManager.MouseUp(ev, ev.button || 0, ev.clientX, ev.clientY, !!ev.ctrlKey, !!ev.shiftKey, !!ev.altKey);
            }}
        }}, false);
    }} catch (e) {{
        __simoderReportError("Failed initializing scrui: " + e);
    }}
}})();
</script>
<script src="/applicator.js"></script>
<script src="/dev_ui/bootstrap.js"></script>
<script>
function __simoderLoadApplicator(cb) {{
    var xhr = new XMLHttpRequest();
    xhr.open("GET", "/applicator.js", true);
    xhr.onreadystatechange = function () {{
        if (xhr.readyState === 4) {{
            if (xhr.status >= 200 && xhr.status < 300 && xhr.responseText) {{
                try {{
                    eval(xhr.responseText);
                }} catch (e) {{
                    __simoderReportError("Failed compiling applicator.js: " + e);
                }}
            }} else {{
                __simoderReportError("Failed loading applicator.js: HTTP " + xhr.status);
            }}
            if (cb) cb();
        }}
    }};
    xhr.send();
}}

function __simoderReloadDevUiBootstrap(cb) {{
    var xhr = new XMLHttpRequest();
    xhr.open("GET", "/dev_ui/bootstrap.js", true);
    xhr.onreadystatechange = function () {{
        if (xhr.readyState === 4) {{
            if (xhr.status >= 200 && xhr.status < 300 && xhr.responseText) {{
                try {{
                    eval(xhr.responseText);
                }} catch (_e) {{}}
            }}
            if (cb) cb();
        }}
    }};
    xhr.send();
}}

function __simoderFlushEvents() {{
    if (typeof window.__simoderApplyPacket !== "function") return;
    var host = window.__simoderUiHost;
    if (!host || !host.events || host.events.length === 0) return;
    var drained = host.events.splice(0, host.events.length);
    if (window.ipc && typeof window.ipc.postMessage === "function") {{
        window.ipc.postMessage(JSON.stringify({{
            windowId: window.__simoderAppWindowId,
            events: drained
        }}));
    }}
}}

/** @summary Hot-swap the renderer while keeping the existing mount state for reconciliation. */
window.__simoderReloadApplicator = function () {{
    window.__simoderApplyPacket = null;
    __simoderLoadApplicator(function () {{
        if (typeof window.__simoderApplyPacket === "function") window.__simoderRefreshWindow();
    }});
}};

/** @summary Report whether a native close action was mounted for this revision. */
function __simoderReportFrame(packet, success) {{
    if (packet.op !== "sync") return;
    windowFramePacket = success ? packet : null;
    if (!packet.windowCloseAction || !window.ipc) return;
    var controls = document.querySelectorAll(".simoder-app-window-slot [data-simoder-native-action]");
    var ready = false;
    for (var i = 0; success && i < controls.length; i += 1) {{
        var control = controls[i];
        var bounds = control.getBoundingClientRect();
        var style = window.getComputedStyle(control);
        var visible = true;
        for (var ancestor = control; ancestor && ancestor.nodeType === 1; ancestor = ancestor.parentNode) {{
            if (parseFloat(window.getComputedStyle(ancestor).opacity) === 0) {{
                visible = false;
                break;
            }}
        }}
        if (control.getAttribute("data-simoder-native-action") === packet.windowCloseAction
            && visible
            && bounds.width > 0 && bounds.height > 0
            && bounds.right > 0 && bounds.bottom > 0
            && bounds.left < window.innerWidth && bounds.top < window.innerHeight
            && style.visibility === "visible" && style.pointerEvents !== "none") {{
            var hit = document.elementFromPoint(
                (Math.max(0, bounds.left) + Math.min(window.innerWidth, bounds.right)) / 2,
                (Math.max(0, bounds.top) + Math.min(window.innerHeight, bounds.bottom)) / 2
            );
            if (hit && (hit === control || control.contains(hit))) {{
                ready = true;
                break;
            }}
        }}
    }}
    window.ipc.postMessage(JSON.stringify({{
        windowId: window.__simoderAppWindowId,
        revision: packet.revision,
        renderer: packet.reloadGen,
        frameReady: ready
    }}));
}}

window.addEventListener("resize", function () {{
    if (windowFramePacket) __simoderReportFrame(windowFramePacket, true);
}});

function __simoderApplyPacketRaw(rawJson) {{
    if (typeof window.__simoderApplyPacket !== "function") {{
        __simoderReportError("window.__simoderApplyPacket is not a function");
        return;
    }}
    var packet = null;
    try {{
        packet = JSON.parse(rawJson);
        var replyRaw = window.__simoderApplyPacket(rawJson);
        var reply = JSON.parse(replyRaw || "{{}}");
        __simoderReportFrame(packet, reply.ok === true);
        if (reply && reply.ok === false) {{
            __simoderReportError("applyPatch failed: " + (reply.error || "unknown"));
        }} else if (packet.op === "sync") {{
            windowDragTarget = packet.windowDragTarget || null;
        }}
        if (reply && reply.events && reply.events.length > 0 && window.ipc && typeof window.ipc.postMessage === "function") {{
            window.ipc.postMessage(JSON.stringify({{
                windowId: window.__simoderAppWindowId,
                events: reply.events
            }}));
        }}
    }} catch (e) {{
        if (packet) __simoderReportFrame(packet, false);
        __simoderReportError("AppWindow apply failed: " + e);
    }}
}}

function __simoderScheduleFlush() {{
    if (window.__simoderFlushTimer) clearTimeout(window.__simoderFlushTimer);
    window.__simoderFlushTimer = setTimeout(__simoderFlushEvents, 0);
}}

window.__simoderNotifyEvent = __simoderScheduleFlush;
window.__simoderCopyText = function (txt) {{
    if (txt === undefined || txt === null || !window.ipc || typeof window.ipc.postMessage !== "function") return;
    window.ipc.postMessage(JSON.stringify({{
        windowId: window.__simoderAppWindowId,
        events: [],
        clipboardText: String(txt)
    }}));
}};

document.addEventListener("click", __simoderScheduleFlush, true);
document.addEventListener("change", __simoderScheduleFlush, true);
document.addEventListener("input", function () {{
    setTimeout(__simoderFlushEvents, 140);
}}, true);

/** @summary Deliver a host-authorized command to the named Dev UI module. */
window.__simoderInvokeDevUi = function (modId, packet) {{
    var invoke = function () {{
        var runners = window.__simoderDevUiRunners;
        if (runners && typeof runners[modId] === "function") runners[modId](packet);
    }};
    var runners = window.__simoderDevUiRunners;
    if (runners && typeof runners[modId] === "function") invoke();
    else __simoderReloadDevUiBootstrap(invoke);
}};
setInterval(function () {{
    if (typeof window.__simoderPollDevUiClipboard !== "function") return;
    var clip = window.__simoderPollDevUiClipboard();
    if (clip && window.ipc && typeof window.ipc.postMessage === "function") {{
        window.ipc.postMessage(JSON.stringify({{
            windowId: window.__simoderAppWindowId,
            events: [],
            clipboardText: String(clip)
        }}));
    }}
}}, 400);

window.__simoderRefreshWindow = function () {{
    if (window.__simoderRefreshBusy) {{
        window.__simoderRefreshPending = true;
        return;
    }}
    if (typeof window.__simoderApplyPacket !== "function") {{
        __simoderLoadApplicator(window.__simoderRefreshWindow);
        return;
    }}
    window.__simoderRefreshBusy = true;
    var xhr = new XMLHttpRequest();
    xhr.open("GET", "/state/" + encodeURIComponent(window.__simoderAppWindowId), true);
    xhr.onreadystatechange = function () {{
        if (xhr.readyState === 4) {{
            window.__simoderRefreshBusy = false;
            if (xhr.status >= 200 && xhr.status < 300 && xhr.responseText) {{
                __simoderApplyPacketRaw(xhr.responseText);
            }}
            if (window.__simoderRefreshPending) {{
                window.__simoderRefreshPending = false;
                window.__simoderRefreshWindow();
            }}
        }}
    }};
    xhr.send();
}};

if (typeof window.__simoderApplyPacket === "function") {{
    {initial_bootstrap}
}} else {{
    __simoderLoadApplicator(function () {{
        {initial_bootstrap}
    }});
}}
</script>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::render_app_window_html;

    /// Header descendants initiate movement and double-click maximize while controls retain interaction.
    #[test]
    fn frame_drag_accepts_header_descendants_without_capturing_buttons() {
        let html = render_app_window_html("test.main", "Test", None);
        let (_, script) = html.split_once("function __simoderFindDragTarget").unwrap();
        let (helpers_and_handlers, _) = script
            .split_once("\nfunction __simoderReportError")
            .unwrap();
        let javascript = format!("function __simoderFindDragTarget{helpers_and_handlers}");
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        context.with(|ctx| {
            ctx.eval::<(), _>(format!(r#"
                var sent = [];
                var listeners = {{}};
                var windowDragTarget = "header";
                var document = {{ addEventListener: function (ev, fn) {{ listeners[ev] = fn; }} }};
                var window = {{ ipc: {{ postMessage: function (message) {{ sent.push(JSON.parse(message)); }} }}, __simoderAppWindowId: "test.main" }};
                {javascript}
                var header = {{ tagName: "DIV", getAttribute: function (name) {{ return name === "data-simoder-target" ? "header" : null; }}, closest: function () {{ return true; }} }};
                var text = {{ tagName: "SPAN", parentNode: header, getAttribute: function () {{ return null; }} }};
                var button = {{ tagName: "DIV", parentNode: header, getAttribute: function (name) {{ return name === "role" ? "button" : null; }} }};
                var prevented = false;
                listeners.mousedown({{ button: 0, target: text, preventDefault: function () {{ prevented = true; }} }});
                if (!prevented || sent.length !== 1 || sent[0].dragTarget !== "header") throw Error("header drag not dispatched");
                listeners.mousedown({{ button: 0, target: button, preventDefault: function () {{ throw Error("button intercepted"); }} }});
                if (sent.length !== 1) throw Error("button started a drag");
                listeners.dblclick({{ button: 0, target: text, preventDefault: function () {{}} }});
                if (sent.length !== 2 || sent[1].toggleMaximize !== true) throw Error("header dblclick maximize not dispatched");
                listeners.dblclick({{ button: 0, target: button, preventDefault: function () {{ throw Error("button dblclick intercepted"); }} }});
                if (sent.length !== 2) throw Error("button triggered maximize");
            "#)).unwrap();
        });
    }

    #[test]
    fn renders_app_window_shell_with_scrui_runtime_base_href_and_sync_init() {
        let html = render_app_window_html(
            "simoder.ui_gallery.main",
            "UI Gallery",
            Some(r#"{"op":"sync","text":"</script>"}"#),
        );
        assert!(html.contains("<base href=\"/\" />"));
        assert!(
            !html.contains("/game/css/bundle.css"),
            "Base composes game CSS from raw assets"
        );
        assert!(html.contains("<script src=\"/game/js/scrui.js\"></script>"));
        assert!(html.contains("window.scrui.Initialize(null, true);"));
        assert!(html.contains("<script src=\"/applicator.js\"></script>"));
        assert!(html.contains("<script src=\"/dev_ui/bootstrap.js\"></script>"));
        assert!(html.contains("window.__simoderInvokeDevUi"));
        assert!(html.contains("<\\/script>"));
        assert!(!html.contains("{\"op\":\"sync\",\"text\":\"</script>\"}"));
    }

    /// The shell exposes the window-to-game RPC bridge to approved `dev_ui` overlays.
    #[test]
    fn app_window_shell_exposes_game_rpc_bridge() {
        let html = render_app_window_html("simoder.ui_inspector.devtools", "DevTools", None);
        assert!(html.contains("window.__simoderGameRpc = function"));
        assert!(html.contains("window.__simoderGameRpcResolve = function"));
        assert!(html.contains("gameRpc: { requestId: id, op: String(op), args: args || {} }"));
        assert!(html.contains("window.__simoderAppWindowId"));
    }
}
