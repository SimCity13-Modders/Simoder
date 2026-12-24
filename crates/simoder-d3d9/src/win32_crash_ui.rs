#![allow(unsafe_code)]

//! Native Win32 modal crash report window (`CRASH-001..004`) displaying a redacted crash report
//! with buttons to copy the shareable anonymous report, open the crash/log folders, or close.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use parking_lot::Mutex;
use simoder_crash::validate_shareable_redaction;

use crate::win32_cstr::to_wide_null;
use crate::win32_native::open_url_in_browser;
use crate::win32_semantic_abi::copy_text_to_clipboard;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HBRUSH, UpdateWindow};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem, GetMessageW,
    GetSystemMetrics, LoadCursorW, MSG, MessageBoxW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage, WNDCLASSEXW,
};

type HWnd = HWND;
type HMenu = windows_sys::Win32::UI::WindowsAndMessaging::HMENU;
type HBrush = HBRUSH;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_BORDER: u32 = 0x0080_0000;
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_READONLY: u32 = 0x0800;
const BS_PUSHBUTTON: u32 = 0x0000;
const BS_DEFPUSHBUTTON: u32 = 0x0001;

const WM_CREATE: u32 = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_SETFONT: u32 = 0x0030;
const WM_COMMAND: u32 = 0x0111;
const COLOR_WINDOW: usize = 5;
const IDC_ARROW: usize = 32512;
const MB_OK: u32 = 0x0000_0000;
const MB_ICONERROR: u32 = 0x0000_0010;
const SW_SHOW: i32 = 5;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;

const ID_COPY: usize = 101;
const ID_OPEN_CRASH: usize = 102;
const ID_OPEN_LOGS: usize = 103;
const ID_CLOSE: usize = 104;

struct ActiveCrashWindowState {
    shareable_text: String,
    crash_dir: PathBuf,
    log_dir: PathBuf,
    header_text: String,
    mono_font: usize,
    ui_font: usize,
}

static ACTIVE_WINDOW_STATE: OnceLock<Mutex<Option<ActiveCrashWindowState>>> = OnceLock::new();

fn window_state_slot() -> &'static Mutex<Option<ActiveCrashWindowState>> {
    ACTIVE_WINDOW_STATE.get_or_init(|| Mutex::new(None))
}

/// Convert crash-window text for a Win32 call, falling back to an empty string when the text
/// contains an interior NUL. Redacted crash text should never carry one; an empty caption is
/// safer than a silently truncated one.
fn crash_ui_wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    to_wide_null(text).unwrap_or_else(|_| vec![0])
}

// SAFETY: Win32 window procedure called by the OS with a live `HWND` and message parameters on the crash UI thread; only handler-owned window state is accessed.
unsafe extern "system" fn crash_window_proc(
    hwnd: HWnd,
    msg: u32,
    w_param: usize,
    l_param: isize,
) -> isize {
    match msg {
        WM_CREATE => {
            // SAFETY: Queries module instance for child control creation on the owning thread.
            let h_inst = unsafe { GetModuleHandleW(null()) };
            let (header_text, body_crlf, mono_font, ui_font) = {
                let mut guard = window_state_slot().lock();
                if let Some(st) = guard.as_mut() {
                    let mono_name = crash_ui_wide("Consolas");
                    let ui_name = crash_ui_wide("Segoe UI");
                    // SAFETY: Creates GDI fonts owned until `WM_DESTROY`.
                    let mono = unsafe {
                        CreateFontW(
                            -13,
                            0,
                            0,
                            0,
                            400,
                            0,
                            0,
                            0,
                            1,
                            0,
                            0,
                            0,
                            0,
                            mono_name.as_ptr(),
                        )
                    };
                    // SAFETY: Creates GDI UI font owned until `WM_DESTROY`.
                    let ui = unsafe {
                        CreateFontW(-14, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, ui_name.as_ptr())
                    };
                    st.mono_font = mono as usize;
                    st.ui_font = ui as usize;
                    (
                        st.header_text.clone(),
                        st.shareable_text.replace('\n', "\r\n"),
                        mono,
                        ui,
                    )
                } else {
                    (String::new(), String::new(), null_mut(), null_mut())
                }
            };

            let static_cls = crash_ui_wide("STATIC");
            let edit_cls = crash_ui_wide("EDIT");
            let btn_cls = crash_ui_wide("BUTTON");
            let hdr_w = crash_ui_wide(&header_text);
            let body_w = crash_ui_wide(&body_crlf);

            // SAFETY: Valid parent `hwnd` and child control parameters.
            unsafe {
                let lbl = CreateWindowExW(
                    0,
                    static_cls.as_ptr(),
                    hdr_w.as_ptr(),
                    WS_CHILD | WS_VISIBLE,
                    14,
                    12,
                    716,
                    40,
                    hwnd,
                    null_mut(),
                    h_inst,
                    null(),
                );
                if !lbl.is_null() && !ui_font.is_null() {
                    SendMessageW(lbl, WM_SETFONT, ui_font as usize, 1);
                }

                let edit = CreateWindowExW(
                    0,
                    edit_cls.as_ptr(),
                    body_w.as_ptr(),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_BORDER
                        | WS_VSCROLL
                        | WS_HSCROLL
                        | ES_MULTILINE
                        | ES_AUTOVSCROLL
                        | ES_READONLY,
                    14,
                    58,
                    716,
                    386,
                    hwnd,
                    null_mut(),
                    h_inst,
                    null(),
                );
                if !edit.is_null() && !mono_font.is_null() {
                    SendMessageW(edit, WM_SETFONT, mono_font as usize, 1);
                }

                let specs = [
                    (ID_COPY, "Copy Anonymous Report", 14, 190, BS_DEFPUSHBUTTON),
                    (ID_OPEN_CRASH, "Open Crash Folder", 214, 150, BS_PUSHBUTTON),
                    (ID_OPEN_LOGS, "Open Logs Folder", 374, 150, BS_PUSHBUTTON),
                    (ID_CLOSE, "Close", 620, 110, BS_PUSHBUTTON),
                ];
                for (id, label, x, w, style) in specs {
                    let lbl_w = crash_ui_wide(label);
                    let btn = CreateWindowExW(
                        0,
                        btn_cls.as_ptr(),
                        lbl_w.as_ptr(),
                        WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                        x,
                        458,
                        w,
                        32,
                        hwnd,
                        id as HMenu,
                        h_inst,
                        null(),
                    );
                    if !btn.is_null() && !ui_font.is_null() {
                        SendMessageW(btn, WM_SETFONT, ui_font as usize, 1);
                    }
                }
            }
            0
        }
        WM_COMMAND => {
            let cmd_id = w_param & 0xFFFF;
            match cmd_id {
                ID_COPY => {
                    let text_opt = window_state_slot()
                        .lock()
                        .as_ref()
                        .map(|s| s.shareable_text.clone());
                    if let Some(text) = text_opt
                        && validate_shareable_redaction(&text).is_ok()
                        && copy_text_to_clipboard(&text).is_ok()
                    {
                        // SAFETY: Updates button caption on owning window thread.
                        unsafe {
                            let btn = GetDlgItem(hwnd, ID_COPY as i32);
                            if !btn.is_null() {
                                let copied = crash_ui_wide("Copied!");
                                SetWindowTextW(btn, copied.as_ptr());
                            }
                        }
                    }
                }
                ID_OPEN_CRASH => {
                    if let Some(dir) = window_state_slot()
                        .lock()
                        .as_ref()
                        .map(|s| s.crash_dir.clone())
                    {
                        open_url_in_browser(&dir.display().to_string());
                    }
                }
                ID_OPEN_LOGS => {
                    if let Some(dir) = window_state_slot()
                        .lock()
                        .as_ref()
                        .map(|s| s.log_dir.clone())
                    {
                        open_url_in_browser(&dir.display().to_string());
                    }
                }
                ID_CLOSE => {
                    // SAFETY: Destroys our own crash report window on user click.
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            if let Some(st) = window_state_slot().lock().take() {
                // SAFETY: Deletes GDI font handles created in `WM_CREATE`.
                unsafe {
                    if st.mono_font != 0 {
                        let _ = DeleteObject(st.mono_font as *mut c_void);
                    }
                    if st.ui_font != 0 {
                        let _ = DeleteObject(st.ui_font as *mut c_void);
                    }
                }
            }
            // SAFETY: Ends the local modal crash window message loop.
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        // SAFETY: Standard Win32 default window procedure forwarding.
        _ => unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) },
    }
}

/// Launch an isolated out-of-process WinForms crash viewer so the dialog remains responsive even
/// after OOM or UI-thread corruption inside the faulted x86 game process.
fn launch_external_crash_viewer(
    title: &str,
    header_text: &str,
    shareable_text: &str,
    crash_dir: &Path,
    log_dir: &Path,
) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if validate_shareable_redaction(shareable_text).is_err() {
        return false;
    }
    if std::fs::create_dir_all(crash_dir).is_err() {
        return false;
    }
    let report_txt = crash_dir.join("crash-report-latest.txt");
    let script_ps1 = crash_dir.join("crash-viewer.ps1");
    if std::fs::write(&report_txt, shareable_text).is_err() {
        return false;
    }

    let ps_escape = |s: &str| s.replace('\'', "''");
    let script_body = format!(
        r#"Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()
$reportText = [System.IO.File]::ReadAllText('{report_path}', [System.Text.Encoding]::UTF8)
$form = New-Object System.Windows.Forms.Form
$form.Text = '{title}'
$form.Size = New-Object System.Drawing.Size(780, 560)
$form.StartPosition = 'CenterScreen'
$form.TopMost = $true

$header = New-Object System.Windows.Forms.Label
$header.Text = '{header}'
$header.Location = New-Object System.Drawing.Point(16, 12)
$header.Size = New-Object System.Drawing.Size(732, 36)
$form.Controls.Add($header)

$box = New-Object System.Windows.Forms.TextBox
$box.Multiline = $true
$box.ReadOnly = $true
$box.ScrollBars = 'Both'
$box.WordWrap = $false
$box.Font = New-Object System.Drawing.Font('Consolas', 9.5)
$box.Text = $reportText
$box.Location = New-Object System.Drawing.Point(16, 54)
$box.Size = New-Object System.Drawing.Size(732, 412)
$box.Anchor = 'Top,Bottom,Left,Right'
$form.Controls.Add($box)

$btnCopy = New-Object System.Windows.Forms.Button
$btnCopy.Text = 'Copy Report'
$btnCopy.Location = New-Object System.Drawing.Point(16, 478)
$btnCopy.Size = New-Object System.Drawing.Size(130, 32)
$btnCopy.Anchor = 'Bottom,Left'
$btnCopy.Add_Click({{
    [System.Windows.Forms.Clipboard]::SetText($reportText)
    $btnCopy.Text = 'Copied!'
}})
$form.Controls.Add($btnCopy)

$btnCrashDir = New-Object System.Windows.Forms.Button
$btnCrashDir.Text = 'Open Crash Folder'
$btnCrashDir.Location = New-Object System.Drawing.Point(156, 478)
$btnCrashDir.Size = New-Object System.Drawing.Size(145, 32)
$btnCrashDir.Anchor = 'Bottom,Left'
$btnCrashDir.Add_Click({{ Start-Process explorer.exe '{crash_dir}' }})
$form.Controls.Add($btnCrashDir)

$btnLogs = New-Object System.Windows.Forms.Button
$btnLogs.Text = 'Open Logs'
$btnLogs.Location = New-Object System.Drawing.Point(311, 478)
$btnLogs.Size = New-Object System.Drawing.Size(120, 32)
$btnLogs.Anchor = 'Bottom,Left'
$btnLogs.Add_Click({{ Start-Process explorer.exe '{log_dir}' }})
$form.Controls.Add($btnLogs)

$btnClose = New-Object System.Windows.Forms.Button
$btnClose.Text = 'Close'
$btnClose.Location = New-Object System.Drawing.Point(638, 478)
$btnClose.Size = New-Object System.Drawing.Size(110, 32)
$btnClose.Anchor = 'Bottom,Right'
$btnClose.Add_Click({{ $form.Close() }})
$form.Controls.Add($btnClose)

[void]$form.ShowDialog()
"#,
        report_path = ps_escape(&report_txt.to_string_lossy()),
        title = ps_escape(title),
        header = ps_escape(header_text),
        crash_dir = ps_escape(&crash_dir.to_string_lossy()),
        log_dir = ps_escape(&log_dir.to_string_lossy()),
    );
    if std::fs::write(&script_ps1, script_body).is_err() {
        return false;
    }

    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_ps1)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

/// Display a native Win32 crash report window with copy-to-clipboard (re-validated for redaction)
/// and folder actions, falling back to `MessageBoxW` if window creation fails.
/// Returns `true` if an external Crash Handler process was launched and took over the UI.
pub(crate) fn show_crash_report_window(
    title: &str,
    shareable_text: &str,
    saved_path: Option<&Path>,
    crash_dir: &Path,
    log_dir: &Path,
) -> bool {
    let header_text = match saved_path {
        Some(p) => format!(
            "SimCity encountered a fatal native exception. Anonymous report saved to:\n{}",
            p.display()
        ),
        None => "SimCity encountered a fatal native exception. Review or copy the anonymous report below.".to_string(),
    };

    if launch_external_crash_viewer(title, &header_text, shareable_text, crash_dir, log_dir) {
        return true;
    }

    *window_state_slot().lock() = Some(ActiveCrashWindowState {
        shareable_text: shareable_text.to_string(),
        crash_dir: crash_dir.to_path_buf(),
        log_dir: log_dir.to_path_buf(),
        header_text: header_text.clone(),
        mono_font: 0,
        ui_font: 0,
    });

    let class_name = crash_ui_wide("SimoderCrashReportWindow");
    let title_w = crash_ui_wide(title);
    // SAFETY: Registers window class, creates centered crash report window, and runs its message loop.
    unsafe {
        let h_inst = GetModuleHandleW(null());
        let wnd_cls = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(crash_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: h_inst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
            hbrBackground: (COLOR_WINDOW + 1) as HBrush,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        let _ = RegisterClassExW(&wnd_cls);

        let win_w = 760;
        let win_h = 540;
        let scr_w = GetSystemMetrics(SM_CXSCREEN).max(win_w);
        let scr_h = GetSystemMetrics(SM_CYSCREEN).max(win_h);
        let x = (scr_w - win_w) / 2;
        let y = (scr_h - win_h) / 2;

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title_w.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            h_inst,
            null(),
        );
        if hwnd.is_null() {
            let fallback_body = format!(
                "{header_text}\n\n{}",
                &shareable_text[..shareable_text.len().min(1200)]
            );
            let body_w = crash_ui_wide(&fallback_body);
            let _ = MessageBoxW(
                null_mut(),
                body_w.as_ptr(),
                title_w.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
            *window_state_slot().lock() = None;
            return false;
        }

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    false
}
