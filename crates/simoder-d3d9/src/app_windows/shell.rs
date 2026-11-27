#![forbid(unsafe_code)]

//! HTML5 host shell for standalone non-modal `AppWindow`s running the exact same
//! `Simoder-Base/ui/applicator.js` (`applyPatch`) inside the WebView2 process.

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Build the HTML document served at `simoder://localhost/window/<window_id>`.
pub fn render_app_window_html(window_id: &str, title: &str) -> String {
    let title_esc = escape_html(title);
    let win_id_json = serde_json::to_string(window_id).unwrap_or_else(|_| "\"window\"".to_string());

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8" />
<title>{title_esc}</title>
<style>
html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: hidden;
    background: #eaedf0;
    font-family: "Segoe UI", Arial, Helvetica, sans-serif;
    color: #1f2b37;
}}
#simoder-app-root {{
    width: 100%;
    height: 100%;
}}
.simoder-app-window-slot {{
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    overflow: hidden;
}}
</style>
</head>
<body>
<div id="simoder-app-root"></div>
<script>
window.__simoderMockPhase = "app.window";
window.__simoderAppWindowId = {win_id_json};
window.__simoderRefreshBusy = false;
window.__simoderFlushTimer = null;
window.__simoderApplyPacket = null;

function __simoderLoadApplicator(cb) {{
    var xhr = new XMLHttpRequest();
    xhr.open("GET", "/applicator.js", true);
    xhr.onreadystatechange = function () {{
        if (xhr.readyState === 4) {{
            if (xhr.status >= 200 && xhr.status < 300 && xhr.responseText) {{
                try {{
                    window.__simoderApplyPacket = eval("(" + xhr.responseText + ")");
                }} catch (e) {{
                    console.error("Failed compiling applicator.js:", e);
                }}
            }}
            if (cb) cb();
        }}
    }};
    xhr.send();
}}

function __simoderFlushEvents() {{
    if (!window.__simoderApplyPacket) return;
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

function __simoderScheduleFlush() {{
    if (window.__simoderFlushTimer) clearTimeout(window.__simoderFlushTimer);
    window.__simoderFlushTimer = setTimeout(__simoderFlushEvents, 0);
}}

document.addEventListener("click", __simoderScheduleFlush, true);
document.addEventListener("change", __simoderScheduleFlush, true);
document.addEventListener("input", function () {{
    setTimeout(__simoderFlushEvents, 140);
}}, true);

window.__simoderRefreshWindow = function () {{
    if (window.__simoderRefreshBusy) return;
    if (!window.__simoderApplyPacket) {{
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
                try {{
                    var replyRaw = window.__simoderApplyPacket(xhr.responseText);
                    var reply = JSON.parse(replyRaw || "{{}}");
                    if (reply && reply.events && reply.events.length > 0 && window.ipc && typeof window.ipc.postMessage === "function") {{
                        window.ipc.postMessage(JSON.stringify({{
                            windowId: window.__simoderAppWindowId,
                            events: reply.events
                        }}));
                    }}
                }} catch (e) {{
                    console.error("AppWindow apply failed:", e);
                }}
            }}
        }}
    }};
    xhr.send();
}};

__simoderLoadApplicator(window.__simoderRefreshWindow);
</script>
</body>
</html>"#
    )
}
