//! Global hotkey listener using Win32 `RegisterHotKey` on a zero-polling message thread.
//!
//! Full Phase 2–4 bindings:
//! - `Alt + Num 1`: Save Replay (stitch rolling ring buffer)
//! - `Alt + Num 2`: Drop Bookmark
//! - `Alt + Num 3`: Toggle Manual Continuous Recording
//! - `Alt + Num 4`: Mute/Unmute Mic Track (does not mute Discord)
//! - `Alt + Num 5`: Dump Discord + Mic audio buffer
//! - `Alt + Num 6`: Tag Hardware Issue / Stutter
//! - `Alt + Num 0`: Emergency Kill Switch (immediately tear down & release 100% GPU/NVENC)

use std::sync::mpsc::Sender;
use std::thread;
use tracing::{info, warn};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2,
    VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

const HK_SAVE_REPLAY: i32 = 1;
const HK_BOOKMARK: i32 = 2;
const HK_TOGGLE_MANUAL: i32 = 3;
const HK_TOGGLE_MIC: i32 = 4;
const HK_DUMP_DISCORD: i32 = 5;
const HK_TAG_ISSUE: i32 = 6;
const HK_KILL_SWITCH: i32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    SaveReplay,
    Bookmark,
    ToggleManual,
    ToggleMic,
    DumpDiscord,
    TagIssue,
    KillSwitch,
}

pub fn spawn_hotkey_thread(tx: Sender<HotkeyEvent>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("synthclip-hotkeys".to_string())
        .spawn(move || unsafe {
            let mods = MOD_ALT | MOD_NOREPEAT;
            let bindings = [
                (HK_SAVE_REPLAY, VK_NUMPAD1.0 as u32, "Alt+Num1 (Save Replay)"),
                (HK_BOOKMARK, VK_NUMPAD2.0 as u32, "Alt+Num2 (Bookmark)"),
                (HK_TOGGLE_MANUAL, VK_NUMPAD3.0 as u32, "Alt+Num3 (Manual Rec)"),
                (HK_TOGGLE_MIC, VK_NUMPAD4.0 as u32, "Alt+Num4 (Mute Mic)"),
                (HK_DUMP_DISCORD, VK_NUMPAD5.0 as u32, "Alt+Num5 (Save Discord)"),
                (HK_TAG_ISSUE, VK_NUMPAD6.0 as u32, "Alt+Num6 (Tag Stutter)"),
                (HK_KILL_SWITCH, VK_NUMPAD0.0 as u32, "Alt+Num0 (Kill Switch)"),
            ];
            for (id, vk, label) in bindings {
                if let Err(e) = RegisterHotKey(None, id, mods, vk) {
                    warn!("Failed to register {label}: {e}");
                } else {
                    info!("Hotkey registered: {label}");
                }
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY {
                    let event = match msg.wParam.0 as i32 {
                        HK_SAVE_REPLAY => Some(HotkeyEvent::SaveReplay),
                        HK_BOOKMARK => Some(HotkeyEvent::Bookmark),
                        HK_TOGGLE_MANUAL => Some(HotkeyEvent::ToggleManual),
                        HK_TOGGLE_MIC => Some(HotkeyEvent::ToggleMic),
                        HK_DUMP_DISCORD => Some(HotkeyEvent::DumpDiscord),
                        HK_TAG_ISSUE => Some(HotkeyEvent::TagIssue),
                        HK_KILL_SWITCH => Some(HotkeyEvent::KillSwitch),
                        _ => None,
                    };
                    if let Some(ev) = event {
                        if tx.send(ev).is_err() {
                            break;
                        }
                        if ev == HotkeyEvent::KillSwitch {
                            break;
                        }
                    }
                }
            }

            for (id, _, _) in bindings {
                let _ = UnregisterHotKey(None, id);
            }
        })
        .expect("Failed to spawn hotkey thread")
}
