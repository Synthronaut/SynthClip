//! Native Win32 system tray icon for silent headless operation (zero terminal window).
//!
//! Uses `Shell_NotifyIconW` with the custom `assets/synthclip.ico` icon and a crisp
//! right-click context menu dispatching actions directly to the daemon loop.

use crate::hotkeys::HotkeyEvent;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::thread;
use tracing::warn;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, LoadIconW, LoadImageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, HICON, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_LOADFROMFILE, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    WM_APP, WM_COMMAND, WM_DESTROY, WM_RBUTTONUP, WM_USER, WNDCLASSW,
};

const WM_TRAY_CALLBACK: u32 = WM_APP + 42;
const TRAY_ICON_ID: u32 = 1;

const ID_OPEN_UI: usize = 1001;
const ID_SAVE_REPLAY: usize = 1002;
const ID_BOOKMARK: usize = 1003;
const ID_TOGGLE_MIC: usize = 1004;
const ID_TAG_ISSUE: usize = 1006;
const ID_OPEN_CLIPS: usize = 1007;
const ID_KILL_QUIT: usize = 1099;

static TRAY_TX: OnceLock<Sender<HotkeyEvent>> = OnceLock::new();
static TRAY_CLIPS_DIR: OnceLock<PathBuf> = OnceLock::new();
static TRAY_HWND: OnceLock<usize> = OnceLock::new();

const WM_TRAY_SET_STATE: u32 = WM_APP + 43;

/// Tray icon visual states matching active daemon mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum TrayState {
    Recording = 0,
    Paused = 1,
    Muted = 2,
}

pub fn set_tray_state(state: TrayState) {
    if let Some(&raw) = TRAY_HWND.get() {
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(hwnd),
                WM_TRAY_SET_STATE,
                WPARAM(state as usize),
                LPARAM(0),
            );
        }
    }
}

fn find_icon_by_name(name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            candidates.push(dir.join("assets").join(name));
            if let Some(p1) = dir.parent() {
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("assets").join(name));
                }
            }
        }
    }
    candidates.push(PathBuf::from(r"C:\Users\Dev\Documents\SynthClip\assets").join(name));
    candidates.into_iter().find(|p| p.exists())
}

fn load_hicon(name: &str) -> HICON {
    find_icon_by_name(name)
        .and_then(|p| {
            let wide = to_wide_null(&p.to_string_lossy());
            unsafe {
                LoadImageW(
                    None,
                    PCWSTR(wide.as_ptr()),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                )
                .ok()
                .map(|h| HICON(h.0))
            }
        })
        .unwrap_or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_clips_folder() {
    let dir = TRAY_CLIPS_DIR
        .get()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(r"D:\SynthClip\clips"));
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

fn open_ui_app() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("synthclip-ui.exe");
            if sibling.exists() {
                let _ = std::process::Command::new(sibling).spawn();
                return;
            }
        }
    }
    let fallback = PathBuf::from(
        r"C:\Users\Dev\Documents\SynthClip\ui\src-tauri\target\release\synthclip-ui.exe",
    );
    if fallback.exists() {
        let _ = std::process::Command::new(fallback).spawn();
    } else {
        open_clips_folder();
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_RBUTTONUP || event == WM_USER + 1 {
                show_context_menu(hwnd);
            } else if event == 0x0203
            /* WM_LBUTTONDBLCLK */
            {
                open_ui_app();
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                ID_OPEN_UI => open_ui_app(),
                ID_OPEN_CLIPS => open_clips_folder(),
                ID_SAVE_REPLAY => {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(HotkeyEvent::SaveReplay);
                    }
                }
                ID_BOOKMARK => {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(HotkeyEvent::Bookmark);
                    }
                }
                ID_TOGGLE_MIC => {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(HotkeyEvent::ToggleMic);
                    }
                }
                ID_TAG_ISSUE => {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(HotkeyEvent::TagIssue);
                    }
                }
                ID_KILL_QUIT => {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(HotkeyEvent::KillSwitch);
                    }
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_SET_STATE => {
            let (icon_name, tip_text) = match wparam.0 {
                1 => ("synthclip-paused.ico", "SynthClip — Privacy Shield Paused"),
                2 => ("synthclip-muted.ico", "SynthClip — Recording (Mic Muted)"),
                _ => (
                    "synthclip-recording.ico",
                    "SynthClip — Recording Buffer Active",
                ),
            };
            let hicon = load_hicon(icon_name);
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: TRAY_ICON_ID,
                uFlags: NIF_ICON | NIF_TIP,
                hIcon: hicon,
                ..Default::default()
            };
            let tip = to_wide_null(tip_text);
            let copy_len = tip.len().min(nid.szTip.len());
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else {
        return;
    };
    let _ = AppendMenuW(menu, MF_STRING, ID_OPEN_UI, w!("Open SynthClip"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        ID_SAVE_REPLAY,
        w!("Save Replay  (Alt+Num1)"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        ID_BOOKMARK,
        w!("Drop Bookmark  (Alt+Num2)"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        ID_TOGGLE_MIC,
        w!("Mute / Unmute Mic  (Alt+Num4)"),
    );
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        ID_TAG_ISSUE,
        w!("Tag Stutter / Issue  (Alt+Num6)"),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_OPEN_CLIPS, w!("Open Clips Folder"));
    let _ = AppendMenuW(menu, MF_STRING, ID_KILL_QUIT, w!("Kill & Quit  (Alt+Num0)"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        None,
        hwnd,
        None,
    );
    let _ = DestroyMenu(menu);
}

pub fn spawn_tray_thread(tx: Sender<HotkeyEvent>, clips_dir: PathBuf) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("synthclip-tray".to_string())
        .spawn(move || unsafe {
            let _ = TRAY_TX.set(tx);
            let _ = TRAY_CLIPS_DIR.set(clips_dir);

            let Ok(hinstance) = GetModuleHandleW(None) else {
                warn!("GetModuleHandleW failed; tray disabled");
                return;
            };
            let class_name = w!("SynthClipTrayWindowClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                class_name,
                w!("SynthClip Tray"),
                Default::default(),
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                None,
                None,
                Some(hinstance.into()),
                None,
            ) else {
                warn!("CreateWindowExW failed for tray icon");
                return;
            };

            let _ = TRAY_HWND.set(hwnd.0 as usize);
            let hicon = load_hicon("synthclip-recording.ico");

            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: TRAY_ICON_ID,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_TRAY_CALLBACK,
                hIcon: hicon,
                ..Default::default()
            };

            let tip = to_wide_null("SynthClip — Zero-Copy Recorder Active");
            let copy_len = tip.len().min(nid.szTip.len());
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

            let _ = Shell_NotifyIconW(NIM_ADD, &nid);

            let mut msg = MSG::default();
            while windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, None, 0, 0)
                .as_bool()
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        })
        .expect("Failed to spawn tray thread")
}
