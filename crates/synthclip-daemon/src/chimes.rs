//! Subtle synthesized audio chimes played in-memory via Win32 `PlaySoundW`.
//!
//! Zero external WAV files, zero extra crates, and because process-scoped WASAPI
//! loopback is isolated from our own process, these chimes never bleed into clips.

use std::f32::consts::PI;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const SAMPLE_RATE: u32 = 44_100;

struct ChimeSet {
    start: Vec<u8>,
    saved: Vec<u8>,
    bookmark: Vec<u8>,
    mic_toggle: Vec<u8>,
    tag: Vec<u8>,
    kill: Vec<u8>,
    error: Vec<u8>,
}

static CHIMES: OnceLock<ChimeSet> = OnceLock::new();

fn synthesize_wav(notes: &[(f32, f32, f32)]) -> Vec<u8> {
    let mut pcm: Vec<i16> = Vec::new();
    for &(freq_hz, duration_s, gain) in notes {
        let count = (SAMPLE_RATE as f32 * duration_s) as usize;
        let attack = (count / 12).max(1);
        let release = (count / 4).max(1);
        for i in 0..count {
            let t = i as f32 / SAMPLE_RATE as f32;
            let env = if i < attack {
                i as f32 / attack as f32
            } else if i + release > count {
                (count - i) as f32 / release as f32
            } else {
                1.0
            };
            let sample = (2.0 * PI * freq_hz * t).sin() * env * gain;
            pcm.push((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
        }
    }

    let data_len = (pcm.len() * 2) as u32;
    let file_len = 36 + data_len;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&file_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

fn chimes() -> &'static ChimeSet {
    CHIMES.get_or_init(|| ChimeSet {
        start: synthesize_wav(&[(587.33, 0.075, 0.12)]),
        saved: synthesize_wav(&[(523.25, 0.07, 0.15), (783.99, 0.13, 0.17)]),
        bookmark: synthesize_wav(&[(880.0, 0.06, 0.13)]),
        mic_toggle: synthesize_wav(&[(493.88, 0.055, 0.12)]),
        tag: synthesize_wav(&[(349.23, 0.07, 0.14), (349.23, 0.07, 0.14)]),
        kill: synthesize_wav(&[(440.0, 0.085, 0.14), (293.66, 0.15, 0.14)]),
        error: synthesize_wav(&[(220.0, 0.14, 0.16)]),
    })
}

fn play_wav(wav: &'static [u8], sync_wait: bool) {
    let flags = if sync_wait {
        SND_MEMORY | SND_NODEFAULT
    } else {
        SND_MEMORY | SND_ASYNC | SND_NODEFAULT
    };
    unsafe {
        let _ = PlaySoundW(PCWSTR(wav.as_ptr() as *const u16), None, flags);
    }
}

pub fn play_start(enabled: bool) {
    if enabled {
        play_wav(&chimes().start, false);
    }
}
pub fn play_saved(enabled: bool) {
    if enabled {
        play_wav(&chimes().saved, false);
    }
}
pub fn play_bookmark(enabled: bool) {
    if enabled {
        play_wav(&chimes().bookmark, false);
    }
}
pub fn play_mic_toggle(enabled: bool) {
    if enabled {
        play_wav(&chimes().mic_toggle, false);
    }
}
pub fn play_tag(enabled: bool) {
    if enabled {
        play_wav(&chimes().tag, false);
    }
}
pub fn play_kill(enabled: bool) {
    if enabled {
        play_wav(&chimes().kill, true);
    }
}
pub fn play_error(enabled: bool) {
    if enabled {
        play_wav(&chimes().error, false);
    }
}
