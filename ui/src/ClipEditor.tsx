import React, { useEffect, useMemo, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import {
  ArrowLeft,
  Download,
  Film,
  Music,
  Pause,
  Play,
  RotateCcw,
  Scissors,
  SkipBack,
  SkipForward,
  Sparkles,
  Type,
  Eye,
  EyeOff,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { ClipEntry, TelemetrySample } from "./types";
import { formatClipTimeRange } from "./TelemetryModal";

type EditorTab = "trim" | "effects" | "text" | "audio";
type AudioRangeDrag = {
  trackIndex: number;
  rangeIndex: number;
  mode: "move" | "start" | "end";
  startX: number;
  initialStart: number;
  initialEnd: number;
  laneWidth: number;
};

interface ClipEditorProps {
  clip: ClipEntry;
  initialTime?: number;
  autoLowLight?: boolean;
  onClose: () => void;
  onExported: (outputPath: string) => void;
  showToast: (msg: string) => void;
}

function fmtTime(sec: number): string {
  const s = Math.max(0, sec);
  const mins = Math.floor(s / 60);
  const rem = Math.floor(s % 60);
  const tenths = Math.floor((s % 1) * 10);
  return `${mins}:${rem.toString().padStart(2, "0")}.${tenths}`;
}

function fmtSize(bytes: number): string {
  const mb = Math.max(0, bytes) / (1024 * 1024);
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${mb.toFixed(1)} MB`;
}

export default function ClipEditor({
  clip,
  initialTime = 0,
  autoLowLight = false,
  onClose,
  onExported,
  showToast,
}: ClipEditorProps) {
  const timeRange = useMemo(
    () => formatClipTimeRange(clip.meta.created_at, clip.meta.duration_seconds),
    [clip.meta.created_at, clip.meta.duration_seconds]
  );
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const originalVideoRef = useRef<HTMLVideoElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState<"playhead" | "in" | "out" | null>(null);

  const srcUrl = useMemo(() => convertFileSrc(clip.video_path), [clip.video_path]);
  const [duration, setDuration] = useState<number>(Math.max(1, clip.meta.duration_seconds));
  const [currentTime, setCurrentTime] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [mutedPreview, setMutedPreview] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [activeTab, setActiveTab] = useState<EditorTab>("trim");

  // Edit parameters
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(Math.max(1, clip.meta.duration_seconds));
  const [speed, setSpeed] = useState(1);

  // Animations & color (with true gamma for dark/low-light rescue)
  const [fadeIn, setFadeIn] = useState(0);
  const [fadeOut, setFadeOut] = useState(0);
  const [motionEffect, setMotionEffect] = useState("none");
  const [colorPreset, setColorPreset] = useState("original");
  const [gamma, setGamma] = useState(1.0);
  const [brightness, setBrightness] = useState(0);
  const [contrast, setContrast] = useState(1);
  const [saturation, setSaturation] = useState(1);
  const [aspectRatio, setAspectRatio] = useState("original");
  const [burnTelemetry, setBurnTelemetry] = useState(false);
  const [analyzingLight, setAnalyzingLight] = useState(false);
  const [lightNote, setLightNote] = useState<string | null>(null);
  const [comparePosition, setComparePosition] = useState(50);
  const hasVisualEdits =
    colorPreset !== "original" ||
    Math.abs(gamma - 1) > 0.001 ||
    Math.abs(brightness) > 0.001 ||
    Math.abs(contrast - 1) > 0.001 ||
    Math.abs(saturation - 1) > 0.001 ||
    motionEffect !== "none" ||
    fadeIn > 0 ||
    fadeOut > 0;

  // Text overlay
  const [textOverlay, setTextOverlay] = useState("");
  const [textPosition, setTextPosition] = useState("bottom");
  const [textColor, setTextColor] = useState("#ffffff");
  const [textSize, setTextSize] = useState(44);
  const [textAnimation, setTextAnimation] = useState("fade");
  const [textStart, setTextStart] = useState(0);
  const [textEnd, setTextEnd] = useState(Math.min(5, Math.max(1, clip.meta.duration_seconds)));

  // Per-track audio mixer state (Game / Discord / Mic)
  const initialTracks = useMemo(
    () =>
      (clip.meta.tracks && clip.meta.tracks.length > 0
        ? clip.meta.tracks
        : [{ index: 0, label: "Legacy mixed audio (Game + Discord)", source_process: null }]
      ).map((t) => ({
        index: t.index,
        label: t.label,
        volume: 1.0,
        muted: false,
        mute_ranges: [] as { start: number; end: number; replacement?: "silence" | "beep" | "quack" }[],
      })),
    [clip.meta.tracks]
  );
  const [trackMixer, setTrackMixer] = useState(initialTracks);
  const [visibleLanes, setVisibleLanes] = useState<Record<string, boolean>>({ video: true, analytics: true });
  const [originalVolume, setOriginalVolume] = useState(1);
  const [muteOriginal, setMuteOriginal] = useState(false);
  const [musicPath, setMusicPath] = useState("");
  const [musicVolume, setMusicVolume] = useState(0.5);
  const [censorMode, setCensorMode] = useState<"silence" | "beep" | "quack">("silence");
  const [selectedTrackIndex, setSelectedTrackIndex] = useState<number | null>(initialTracks[0]?.index ?? null);
  const [audioSelection, setAudioSelection] = useState<{ start: number; end: number } | null>(null);
  const [selectingTrackIndex, setSelectingTrackIndex] = useState<number | null>(null);
  const [audioRangeDrag, setAudioRangeDrag] = useState<AudioRangeDrag | null>(null);
  const audioSelectionStart = useRef(0);
  const [telemetrySamples, setTelemetrySamples] = useState<TelemetrySample[]>([]);

  const selectedDuration = Math.max(0.1, trimEnd - trimStart);
  const exportedDuration = selectedDuration / speed;
  const estimatedExportBytes = clip.meta.total_bytes * (exportedDuration / Math.max(1, duration));

  const laneIsVisible = (key: string) => visibleLanes[key] !== false;
  const toggleLane = (key: string) => setVisibleLanes((prev) => ({ ...prev, [key]: !laneIsVisible(key) }));

  useEffect(() => {
    if (!clip.meta.telemetry_file) {
      setTelemetrySamples([]);
      return;
    }
    invoke<TelemetrySample[]>("get_clip_telemetry", {
      clipDir: clip.dir,
      telemetryFile: clip.meta.telemetry_file,
    }).then(setTelemetrySamples).catch(() => setTelemetrySamples([]));
  }, [clip.dir, clip.meta.telemetry_file]);

  const timeFromAudioLane = (trackIndex: number, clientX: number) => {
    const lane = document.querySelector(`[data-audio-index="${trackIndex}"]`) as HTMLElement | null;
    if (!lane) return 0;
    const rect = lane.getBoundingClientRect();
    return Math.max(0, Math.min(duration, ((clientX - rect.left) / rect.width) * duration));
  };

  useEffect(() => {
    if (selectingTrackIndex === null) return;
    const onMove = (e: MouseEvent) => {
      const t = timeFromAudioLane(selectingTrackIndex, e.clientX);
      setAudioSelection({ start: Math.min(audioSelectionStart.current, t), end: Math.max(audioSelectionStart.current, t) });
    };
    const onUp = () => setSelectingTrackIndex(null);
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [selectingTrackIndex, duration]);

  useEffect(() => {
    if (!audioRangeDrag) return;
    const onMove = (e: PointerEvent) => {
      const delta = ((e.clientX - audioRangeDrag.startX) / audioRangeDrag.laneWidth) * duration;
      setTrackMixer((prev) => prev.map((track) => {
        if (track.index !== audioRangeDrag.trackIndex) return track;
        return {
          ...track,
          mute_ranges: track.mute_ranges.map((range, index) => {
            if (index !== audioRangeDrag.rangeIndex) return range;
            if (audioRangeDrag.mode === "start") {
              return { ...range, start: Math.max(0, Math.min(audioRangeDrag.initialEnd - 0.15, audioRangeDrag.initialStart + delta)) };
            }
            if (audioRangeDrag.mode === "end") {
              return { ...range, end: Math.min(duration, Math.max(audioRangeDrag.initialStart + 0.15, audioRangeDrag.initialEnd + delta)) };
            }
            const width = audioRangeDrag.initialEnd - audioRangeDrag.initialStart;
            const start = Math.max(0, Math.min(duration - width, audioRangeDrag.initialStart + delta));
            return { ...range, start, end: start + width };
          }),
        };
      }));
    };
    const onUp = () => setAudioRangeDrag(null);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
  }, [audioRangeDrag, duration]);

  const addCensorRange = (trackIndex: number, mode = censorMode) => {
    if (trackIndex !== selectedTrackIndex || !audioSelection || audioSelection.end - audioSelection.start <= 0.15) return;
    const selected = audioSelection;
    setTrackMixer((prev) => prev.map((t) => t.index === trackIndex
      ? { ...t, mute_ranges: [...t.mute_ranges, { ...selected, replacement: mode }] }
      : t));
    setSelectedTrackIndex(trackIndex);
    setAudioSelection(null);
    showToast(`${mode === "silence" ? "Silenced" : `Added ${mode}`} ${fmtTime(selected.end - selected.start)} on ${trackMixer.find((t) => t.index === trackIndex)?.label || "track"}`);
  };

  const telemetryPoints = useMemo(() => {
    if (telemetrySamples.length < 2) return "";
    const values = telemetrySamples.map((s) => s.game_frame_time_ms ?? s.encode_latency_ms);
    const min = Math.min(...values);
    const max = Math.max(...values, min + 1);
    return telemetrySamples.map((sample, index) => {
      const x = (Math.max(0, Math.min(duration, sample.offset_seconds)) / duration) * 100;
      const value = sample.game_frame_time_ms ?? sample.encode_latency_ms;
      const y = 92 - ((value - min) / (max - min)) * 78;
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    }).join(" ");
  }, [duration, telemetrySamples]);

  // Keep video playback speed synced live
  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.playbackRate = speed;
    }
  }, [speed]);

  useEffect(() => {
    const original = originalVideoRef.current;
    if (!original) return;
    original.currentTime = currentTime;
    if (playing) original.play().catch(() => {});
    else original.pause();
  }, [currentTime, playing]);

  useEffect(() => {
    if (videoRef.current) {
      videoRef.current.muted = mutedPreview || muteOriginal;
      videoRef.current.volume = Math.min(1, originalVolume);
    }
  }, [mutedPreview, muteOriginal, originalVolume]);

  // Keyboard shortcuts: Space play/pause, Left/Right seek ±2s
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.code === "Space") {
        e.preventDefault();
        togglePlay();
      } else if (e.code === "ArrowLeft") {
        e.preventDefault();
        seekTo(currentTime - 2);
      } else if (e.code === "ArrowRight") {
        e.preventDefault();
        seekTo(currentTime + 2);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  // Timeline drag handling
  useEffect(() => {
    if (!dragging) return;
    const onMove = (e: MouseEvent) => {
      if (!trackRef.current) return;
      const rect = trackRef.current.getBoundingClientRect();
      const pct = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
      const t = pct * duration;
      if (dragging === "playhead") {
        seekTo(t);
      } else if (dragging === "in") {
        const clamped = Math.max(0, Math.min(t, trimEnd - 0.5));
        setTrimStart(clamped);
        seekTo(clamped);
      } else if (dragging === "out") {
        const clamped = Math.min(duration, Math.max(t, trimStart + 0.5));
        setTrimEnd(clamped);
        seekTo(clamped);
      }
    };
    const onUp = () => setDragging(null);
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [dragging, duration, trimStart, trimEnd]);

  const seekTo = (t: number) => {
    const clamped = Math.max(0, Math.min(duration, t));
    setCurrentTime(clamped);
    if (videoRef.current) {
      videoRef.current.currentTime = clamped;
    }
  };

  const togglePlay = () => {
    const v = videoRef.current;
    if (!v) return;
    if (v.paused) {
      if (v.currentTime < trimStart || v.currentTime >= trimEnd - 0.05) {
        v.currentTime = trimStart;
      }
      v.play().then(() => setPlaying(true)).catch(() => {});
    } else {
      v.pause();
      setPlaying(false);
    }
  };

  const handleTimeUpdate = () => {
    const v = videoRef.current;
    if (!v) return;
    setCurrentTime(v.currentTime);
    if (playing && v.currentTime >= trimEnd) {
      v.pause();
      v.currentTime = trimStart;
      setPlaying(false);
    }
  };

  const resetAll = () => {
    setTrimStart(0);
    setTrimEnd(duration);
    setSpeed(1);
    setFadeIn(0);
    setFadeOut(0);
    setMotionEffect("none");
    setColorPreset("original");
    setGamma(1.0);
    setBrightness(0);
    setContrast(1);
    setSaturation(1);
    setLightNote(null);
    setComparePosition(50);
    setAspectRatio("original");
    setBurnTelemetry(false);
    setTextOverlay("");
    setTextPosition("bottom");
    setTextColor("#ffffff");
    setTextSize(44);
    setTextAnimation("fade");
    setTextStart(0);
    setTextEnd(Math.min(5, duration));
    setTrackMixer(initialTracks);
    setOriginalVolume(1);
    setMuteOriginal(false);
    setMusicPath("");
    setMusicVolume(0.5);
    setCensorMode("silence");
    showToast("Reset all edits");
  };

  const handleAutoLowLight = async () => {
    setAnalyzingLight(true);
    try {
      const res = await invoke<{
        avg_luma: number;
        is_dark: boolean;
        label: string;
        recommended_gamma: number;
        recommended_brightness: number;
        recommended_contrast: number;
        recommended_saturation: number;
      }>("analyze_clip_brightness", {
        clipDir: clip.dir,
        videoFile: clip.meta.video_file,
      });
      setColorPreset("original");
      setGamma(res.recommended_gamma);
      setBrightness(res.recommended_brightness);
      setContrast(res.recommended_contrast);
      setSaturation(res.recommended_saturation);
      setLightNote(res.label);
      showToast(res.label);
    } catch (e) {
      showToast(String(e));
    } finally {
      setAnalyzingLight(false);
    }
  };

  useEffect(() => {
    if (autoLowLight) void handleAutoLowLight();
  }, [autoLowLight, clip.meta.id]);

  const handleBrowseMusic = async () => {
    try {
      const picked = await invoke<string | null>("pick_audio_file");
      if (picked) {
        setMusicPath(picked);
        showToast("Music track loaded");
      }
    } catch (e) {
      showToast(String(e));
    }
  };

  const handleExport = async () => {
    setExporting(true);
    try {
      const out = await invoke<string>("edit_clip_advanced", {
        opts: {
          clip_dir: clip.dir,
          video_file: clip.meta.video_file,
          trim_start: trimStart,
          trim_end: trimEnd,
          speed,
          fade_in: fadeIn,
          fade_out: fadeOut,
          color_preset: colorPreset,
          gamma,
          brightness,
          contrast,
          saturation,
          motion_effect: motionEffect,
          aspect_ratio: aspectRatio,
          text_overlay: textOverlay,
          text_position: textPosition,
          text_color: textColor,
          text_size: textSize,
          text_animation: textAnimation,
          text_start: textStart,
          text_end: textEnd,
          original_volume: originalVolume,
          mute_original: muteOriginal,
          track_settings: trackMixer.map((t) => ({
            index: t.index,
            volume: t.volume,
            muted: t.muted,
            mute_ranges: t.mute_ranges,
          })),
          music_path: musicPath.trim() || null,
          music_volume: musicVolume,
          burn_telemetry: burnTelemetry,
        },
      });
      showToast(`Exported: ${out.split(/[\\/]/).pop()}`);
      onExported(out);
    } catch (e) {
      showToast(String(e));
    } finally {
      setExporting(false);
    }
  };

  // Compute effective gamma (matches FFmpeg eq=gamma=...)
  const effectiveGamma = useMemo(() => {
    let g = gamma;
    if (colorPreset === "night_boost") g *= 1.18;
    else if (colorPreset === "ultra_dark") g *= 1.35;
    else if (colorPreset === "hdr_punch") g *= 1.06;
    return Math.max(0.4, Math.min(3.0, g));
  }, [gamma, colorPreset]);

  // Compute live CSS + SVG gamma filter preview matching FFmpeg export
  const previewFilter = useMemo(() => {
    let br = 1 + brightness;
    let ct = contrast;
    let sat = saturation;
    let extra = "";
    if (colorPreset === "night_boost") {
      br += 0.02;
      ct *= 1.06;
      sat *= 1.04;
    } else if (colorPreset === "ultra_dark") {
      br += 0.03;
      ct *= 1.08;
      sat *= 1.02;
    } else if (colorPreset === "hdr_punch") {
      ct *= 1.10;
      sat *= 1.12;
    } else if (colorPreset === "vibrant") {
      ct *= 1.05;
      sat *= 1.15;
    } else if (colorPreset === "cinematic") {
      br *= 0.985;
      ct *= 1.08;
      sat *= 0.92;
    } else if (colorPreset === "contrast") {
      ct *= 1.12;
    } else if (colorPreset === "noir") {
      sat = 0;
      ct *= 1.10;
    } else if (colorPreset === "cool") {
      sat *= 1.08;
      extra = " hue-rotate(6deg)";
    }
    const gammaRef = Math.abs(effectiveGamma - 1.0) > 0.01 ? " url(#synthclip-gamma-filter)" : "";
    return `brightness(${br.toFixed(2)}) contrast(${ct.toFixed(2)}) saturate(${sat.toFixed(2)})${extra}${gammaRef}`;
  }, [brightness, contrast, saturation, colorPreset, effectiveGamma]);

  const localRelT = Math.max(0, (currentTime - trimStart) / speed);
  const fadeOpacity = useMemo(() => {
    let op = 1;
    if (fadeIn > 0.01 && localRelT < fadeIn) {
      op = Math.min(op, Math.max(0, localRelT / fadeIn));
    }
    if (fadeOut > 0.01 && localRelT > exportedDuration - fadeOut) {
      op = Math.min(op, Math.max(0, (exportedDuration - localRelT) / fadeOut));
    }
    return op;
  }, [fadeIn, fadeOut, localRelT, exportedDuration]);

  const motionTransform = useMemo(() => {
    const progress = Math.max(0, Math.min(1, localRelT / Math.max(0.5, exportedDuration)));
    if (motionEffect === "zoom_in") return `scale(${(1 + 0.14 * progress).toFixed(3)})`;
    if (motionEffect === "zoom_out") return `scale(${(1.14 - 0.14 * progress).toFixed(3)})`;
    if (motionEffect === "pulse") {
      return `scale(${(1 + 0.04 * Math.abs(Math.sin(localRelT * 2))).toFixed(3)})`;
    }
    return "scale(1)";
  }, [motionEffect, localRelT, exportedDuration]);

  // Live text overlay animation
  const showTextNow =
    textOverlay.trim().length > 0 && localRelT >= textStart && localRelT <= Math.max(textEnd, textStart + 0.1);
  const textOpacity = useMemo(() => {
    if (!showTextNow) return 0;
    if (textAnimation === "fade") {
      const fi = Math.min(1, (localRelT - textStart) / 0.4);
      const fo = Math.min(1, (textEnd - localRelT) / 0.4);
      return Math.max(0, Math.min(fi, fo));
    }
    return 1;
  }, [showTextNow, textAnimation, localRelT, textStart, textEnd]);

  const textTranslateY = useMemo(() => {
    if (!showTextNow || textAnimation !== "slide_up") return 0;
    return 32 * Math.max(0, 1 - (localRelT - textStart) / 0.45);
  }, [showTextNow, textAnimation, localRelT, textStart]);

  const inPct = (trimStart / duration) * 100;
  const outPct = (trimEnd / duration) * 100;
  const headPct = (currentTime / duration) * 100;

  return (
    <div className="editor-view">
      {/* Hidden SVG filter for mathematically accurate real-time gamma preview */}
      <svg width="0" height="0" style={{ position: "absolute" }}>
        <defs>
          <filter id="synthclip-gamma-filter" colorInterpolationFilters="sRGB">
            <feComponentTransfer>
              <feFuncR type="gamma" amplitude="1" exponent={(1 / effectiveGamma).toFixed(3)} offset="0" />
              <feFuncG type="gamma" amplitude="1" exponent={(1 / effectiveGamma).toFixed(3)} offset="0" />
              <feFuncB type="gamma" amplitude="1" exponent={(1 / effectiveGamma).toFixed(3)} offset="0" />
            </feComponentTransfer>
          </filter>
        </defs>
      </svg>

      {/* Top Toolbar */}
      <div className="editor-topbar">
        <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
          <button className="btn btn-sm" onClick={onClose}>
            <ArrowLeft size={14} /> Back
          </button>
          <div>
            <div style={{ fontSize: 15, fontWeight: 600 }}>
              {clip.meta.game || clip.meta.id}
            </div>
            <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              {timeRange.dateLabel} · {timeRange.rangeLabel} · Selected {selectedDuration.toFixed(1)}s → Export {exportedDuration.toFixed(1)}s · Est. {fmtSize(estimatedExportBytes)}
            </div>
            <div style={{ fontSize: 10.5, color: "var(--text-muted)", marginTop: 2 }}>
              Export size estimate uses the source clip’s average size per second; visual effects and audio changes can shift it.
            </div>
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button className="btn btn-sm" onClick={resetAll} title="Reset edits">
            <RotateCcw size={13} /> Reset
          </button>
          <button className="btn btn-primary btn-sm" disabled={exporting} onClick={handleExport}>
            <Download size={14} /> {exporting ? "Exporting..." : "Export Clip"}
          </button>
        </div>
      </div>

      {/* Main Split: Preview Left, Tools Right */}
      <div className="editor-body">
        <div className="editor-preview-col">
          <div className="editor-stage">
            <div
              className={`editor-frame ${
                aspectRatio === "9:16" ? "frame-vertical" : aspectRatio === "1:1" ? "frame-square" : ""
              }`}
              onClick={togglePlay}
            >
              <video
                ref={videoRef}
                src={srcUrl}
                onLoadedMetadata={(e) => {
                  const d = e.currentTarget.duration;
                  if (d && Number.isFinite(d) && d > 0) {
                    setDuration(d);
                    setTrimEnd(d);
                    setTextEnd(Math.min(5, d));
                    if (initialTime > 0) {
                      const clamped = Math.min(d, Math.max(0, initialTime));
                      e.currentTarget.currentTime = clamped;
                      setCurrentTime(clamped);
                    }
                  }
                }}
                onTimeUpdate={handleTimeUpdate}
                onEnded={() => setPlaying(false)}
                style={{
                  filter: previewFilter,
                  opacity: fadeOpacity,
                  transform: motionTransform,
                }}
              />
              {activeTab === "effects" && hasVisualEdits && <>
              <video
                ref={originalVideoRef}
                src={srcUrl}
                muted
                playsInline
                aria-hidden="true"
                style={{
                  position: "absolute",
                  inset: 0,
                  width: "100%",
                  height: "100%",
                  objectFit: "cover",
                  clipPath: `inset(0 ${100 - comparePosition}% 0 0)`,
                  pointerEvents: "none",
                  opacity: comparePosition <= 0 ? 0 : 1,
                }}
              />
              <div
                className="preview-compare-divider"
                style={{ left: `${comparePosition}%` }}
                role="slider"
                aria-label="Drag to compare original and edited preview"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={comparePosition}
                tabIndex={0}
                onPointerDown={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  e.currentTarget.setPointerCapture(e.pointerId);
                  const rect = e.currentTarget.parentElement!.getBoundingClientRect();
                  setComparePosition(Math.max(0, Math.min(100, ((e.clientX - rect.left) / rect.width) * 100)));
                }}
                onPointerMove={(e) => {
                  if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
                  const rect = e.currentTarget.parentElement!.getBoundingClientRect();
                  setComparePosition(Math.max(0, Math.min(100, ((e.clientX - rect.left) / rect.width) * 100)));
                }}
                onPointerUp={(e) => {
                  if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
                  e.stopPropagation();
                }}
                onClick={(e) => e.stopPropagation()}
                onKeyDown={(e) => {
                  if (e.key === "ArrowLeft") setComparePosition((p) => Math.max(0, p - 2));
                  if (e.key === "ArrowRight") setComparePosition((p) => Math.min(100, p + 2));
                }}
              >
                <span className="preview-compare-grip">↔</span>
              </div>
              <div className="preview-compare-label original">Source</div>
              <div className="preview-compare-label edited">Look preview</div>
              </>}
              {burnTelemetry && (
                <div className="editor-hud-badge">
                  SynthClip &nbsp;{fmtTime(currentTime)}
                </div>
              )}
              {showTextNow && (
                <div
                  className={`editor-text-overlay pos-${textPosition}`}
                  style={{
                    color: textColor,
                    fontSize: `${Math.max(14, Math.round(textSize * 0.65))}px`,
                    opacity: textOpacity,
                    transform: `translate(-50%, ${textTranslateY}px)`,
                  }}
                >
                  {textOverlay}
                </div>
              )}
              <input
                className="preview-playback-scrubber"
                type="range"
                min="0"
                max={duration}
                step="0.01"
                value={currentTime}
                aria-label="Clip playback position"
                title={`${fmtTime(currentTime)} / ${fmtTime(duration)}`}
                style={{ "--playhead": `${duration > 0 ? (currentTime / duration) * 100 : 0}%` } as React.CSSProperties}
                onPointerDown={(e) => e.stopPropagation()}
                onClick={(e) => e.stopPropagation()}
                onInput={(e) => seekTo(Number(e.currentTarget.value))}
                onChange={(e) => seekTo(Number(e.currentTarget.value))}
              />
            </div>
          </div>

          {/* Transport Bar */}
          <div className="editor-transport">
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <button className="btn btn-sm" onClick={() => seekTo(currentTime - 5)} title="Back 5s">
                <SkipBack size={14} />
              </button>
              <button className="btn btn-sm btn-primary" onClick={togglePlay} style={{ minWidth: 74 }}>
                {playing ? <Pause size={14} /> : <Play size={14} />}
                {playing ? "Pause" : "Play"}
              </button>
              <button className="btn btn-sm" onClick={() => seekTo(currentTime + 5)} title="Forward 5s">
                <SkipForward size={14} />
              </button>
              <span className="editor-time">
                {fmtTime(currentTime)} <span>/ {fmtTime(duration)}</span>
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <button
                className="btn btn-sm"
                onClick={() => setMutedPreview((m) => !m)}
                title="Mute preview"
              >
                {mutedPreview || muteOriginal ? <VolumeX size={14} /> : <Volume2 size={14} />}
              </button>
              <select
                className="select"
                style={{ padding: "4px 8px", fontSize: 12 }}
                value={aspectRatio}
                onChange={(e) => setAspectRatio(e.target.value)}
              >
                <option value="original">16:9 Original</option>
                <option value="9:16">9:16 Vertical</option>
                <option value="1:1">1:1 Square</option>
              </select>
            </div>
          </div>

          {/* Visual Interactive Timeline */}
          <div className="editor-timeline">
            <div className="timeline-header">
              <span>Timeline</span>
              <div style={{ display: "flex", gap: 6 }}>
                <button className="btn btn-sm" onClick={() => setTrimStart(Math.min(currentTime, trimEnd - 0.5))}>
                  Set In
                </button>
                <button className="btn btn-sm" onClick={() => setTrimEnd(Math.max(currentTime, trimStart + 0.5))}>
                  Set Out
                </button>
                <button className="btn btn-sm" onClick={() => { setTrimStart(0); setTrimEnd(duration); }}>
                  Full clip
                </button>
              </div>
            </div>

            <div
              className="timeline-stack"
              ref={trackRef}
              onMouseDown={(e) => {
                if ((e.target as HTMLElement).dataset.handle) return;
                if (!trackRef.current) return;
                const rect = trackRef.current.getBoundingClientRect();
                const pct = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
                seekTo(pct * duration);
                setDragging("playhead");
              }}
            >
              <div className={`timeline-lane lane-video ${laneIsVisible("video") ? "" : "lane-hidden"}`}>
                <button className="lane-label" onClick={(e) => { e.stopPropagation(); toggleLane("video"); }}>
                  {laneIsVisible("video") ? <Eye size={12} /> : <EyeOff size={12} />} VIDEO
                </button>
                <div className="lane-track">
                  <div className="timeline-range" style={{ left: `${inPct}%`, width: `${Math.max(0.5, outPct - inPct)}%` }} />
                  {clip.meta.bookmarks.map((b, i) => (
                    <div key={`b-${i}`} className="timeline-marker marker-bookmark" style={{ left: `${(b.offset_seconds / duration) * 100}%` }} title={`Bookmark @ ${fmtTime(b.offset_seconds)}: ${b.note}`} onClick={(e) => { e.stopPropagation(); seekTo(b.offset_seconds); }} />
                  ))}
                  <div className="timeline-handle handle-in" data-handle="in" style={{ left: `${inPct}%` }} onMouseDown={(e) => { e.stopPropagation(); setDragging("in"); }} />
                  <div className="timeline-handle handle-out" data-handle="out" style={{ left: `${outPct}%` }} onMouseDown={(e) => { e.stopPropagation(); setDragging("out"); }} />
                  <div className="timeline-playhead" style={{ left: `${headPct}%` }} />
                </div>
              </div>

              {trackMixer.map((trk) => {
                const key = `audio-${trk.index}`;
                return (
                  <div key={key} className={`timeline-lane lane-audio ${selectedTrackIndex === trk.index ? "lane-selected" : ""} ${laneIsVisible(key) ? "" : "lane-hidden"}`}>
                    <button className="lane-label" onClick={(e) => { e.stopPropagation(); toggleLane(key); }}>
                      {laneIsVisible(key) ? <Eye size={12} /> : <EyeOff size={12} />} {trk.label.toUpperCase()}
                    </button>
                    <div
                      className="lane-track audio-track"
                      data-audio-index={trk.index}
                      onMouseDown={(e) => {
                        e.stopPropagation();
                        setSelectedTrackIndex(trk.index);
                        const t = timeFromAudioLane(trk.index, e.clientX);
                        audioSelectionStart.current = t;
                        setAudioSelection({ start: t, end: t });
                        setSelectingTrackIndex(trk.index);
                      }}
                    >
                      <div className="audio-waveform" />
                      {trk.mute_ranges.map((rng, ri) => (
                        <div
                          key={ri}
                          className={`audio-censor-range censor-${rng.replacement || "silence"}`}
                          style={{ left: `${(rng.start / duration) * 100}%`, width: `${Math.max(0.4, ((rng.end - rng.start) / duration) * 100)}%` }}
                          title={`${rng.replacement || "silence"} ${fmtTime(rng.start)}–${fmtTime(rng.end)} · drag to move, edges to resize, right-click or Delete to remove`}
                          role="button"
                          tabIndex={0}
                          aria-label={`${rng.replacement || "silence"} range ${fmtTime(rng.start)} to ${fmtTime(rng.end)} on ${trk.label}`}
                          onPointerDown={(e) => {
                            e.preventDefault();
                            e.stopPropagation();
                            e.currentTarget.focus();
                            const trackRect = e.currentTarget.parentElement!.getBoundingClientRect();
                            const edge = (e.target as HTMLElement).closest<HTMLElement>("[data-edge]")?.dataset.edge;
                            setAudioRangeDrag({
                              trackIndex: trk.index,
                              rangeIndex: ri,
                              mode: edge === "start" || edge === "end" ? edge : "move",
                              startX: e.clientX,
                              initialStart: rng.start,
                              initialEnd: rng.end,
                              laneWidth: trackRect.width,
                            });
                          }}
                          onMouseDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            setSelectedTrackIndex(trk.index);
                            setAudioSelection({ start: rng.start, end: rng.end });
                            seekTo(rng.start);
                          }}
                          onContextMenu={(e) => {
                            e.preventDefault();
                            e.stopPropagation();
                            setTrackMixer((prev) => prev.map((track) => track.index === trk.index
                              ? { ...track, mute_ranges: track.mute_ranges.filter((_, index) => index !== ri) }
                              : track));
                            showToast("Censor range removed");
                          }}
                          onKeyDown={(e) => {
                            if (e.key !== "Delete" && e.key !== "Backspace") return;
                            e.preventDefault();
                            setTrackMixer((prev) => prev.map((track) => track.index === trk.index
                              ? { ...track, mute_ranges: track.mute_ranges.filter((_, index) => index !== ri) }
                              : track));
                          }}
                        >
                          <span className="audio-censor-handle" data-edge="start" />
                          <span className="audio-censor-handle" data-edge="end" />
                        </div>
                      ))}
                      {audioSelection && selectedTrackIndex === trk.index && (
                        <div className="audio-selection" style={{ left: `${(audioSelection.start / duration) * 100}%`, width: `${Math.max(0.4, ((audioSelection.end - audioSelection.start) / duration) * 100)}%` }} />
                      )}
                      <div className="timeline-playhead" style={{ left: `${headPct}%` }} />
                    </div>
                  </div>
                );
              })}

              <div className={`timeline-lane lane-analytics ${laneIsVisible("analytics") ? "" : "lane-hidden"}`}>
                <button className="lane-label" onClick={(e) => { e.stopPropagation(); toggleLane("analytics"); }}>
                  {laneIsVisible("analytics") ? <Eye size={12} /> : <EyeOff size={12} />} PERFORMANCE
                </button>
                <div className="lane-track analytics-track">
                  {telemetryPoints && (
                    <svg className="analytics-line" viewBox="0 0 100 100" preserveAspectRatio="none" aria-label="Game frame time or encoder latency telemetry">
                      <polyline points={telemetryPoints} fill="none" stroke="var(--amber)" strokeWidth="1.8" vectorEffect="non-scaling-stroke" />
                    </svg>
                  )}
                  {[...clip.meta.hardware_tags, ...clip.auto_tags].map((t, i) => (
                    <div key={`t-${i}`} className={`timeline-marker ${t.kind === "crash" ? "marker-crash" : "marker-spike"}`} style={{ left: `${(t.offset_seconds / duration) * 100}%` }} title={`${t.kind === "crash" ? "Possible game crash" : "Alert"} @ ${fmtTime(t.offset_seconds)}: ${t.note}`} onClick={(e) => { e.stopPropagation(); seekTo(t.offset_seconds); }} />
                  ))}
                  <div className="analytics-baseline" />
                  <div className="timeline-playhead" style={{ left: `${headPct}%` }} />
                </div>
              </div>
            </div>

            <div className="timeline-labels">
              <span>In: {fmtTime(trimStart)}</span>
              <span>Out: {fmtTime(trimEnd)}</span>
            </div>
          </div>
        </div>

        {/* Right Tools Panel */}
        <div className="editor-tools-col">
          <div className="editor-tabs">
            <button className={activeTab === "trim" ? "active" : ""} onClick={() => setActiveTab("trim")}>
              <Scissors size={14} /> Trim
            </button>
            <button className={activeTab === "effects" ? "active" : ""} onClick={() => setActiveTab("effects")}>
              <Sparkles size={14} /> Effects
            </button>
            <button className={activeTab === "text" ? "active" : ""} onClick={() => setActiveTab("text")}>
              <Type size={14} /> Text
            </button>
            <button className={activeTab === "audio" ? "active" : ""} onClick={() => setActiveTab("audio")}>
              <Music size={14} /> Audio
            </button>
          </div>

          <div className="editor-panel">
            {activeTab === "trim" && (
              <>
                <div className="field">
                  <label>Playback Speed ({speed}×)</label>
                  <div className="chip-row">
                    {[0.25, 0.5, 0.75, 1, 1.25, 1.5, 2].map((sp) => (
                      <button
                        key={sp}
                        className={`chip ${speed === sp ? "active" : ""}`}
                        onClick={() => setSpeed(sp)}
                      >
                        {sp}×
                      </button>
                    ))}
                  </div>
                </div>
                <div className="form-grid">
                  <div className="field">
                    <label>Start (sec)</label>
                    <input
                      className="input"
                      style={{ minWidth: 0 }}
                      type="number"
                      step="0.5"
                      min="0"
                      max={duration}
                      value={Number(trimStart.toFixed(1))}
                      onChange={(e) => {
                        const v = Math.max(0, Math.min(Number(e.target.value) || 0, trimEnd - 0.5));
                        setTrimStart(v);
                        seekTo(v);
                      }}
                    />
                  </div>
                  <div className="field">
                    <label>End (sec)</label>
                    <input
                      className="input"
                      style={{ minWidth: 0 }}
                      type="number"
                      step="0.5"
                      min="0.5"
                      max={duration}
                      value={Number(trimEnd.toFixed(1))}
                      onChange={(e) => {
                        const v = Math.min(duration, Math.max(Number(e.target.value) || 0, trimStart + 0.5));
                        setTrimEnd(v);
                        seekTo(v);
                      }}
                    />
                  </div>
                </div>
                <div className="field">
                  <label>Export Framing</label>
                  <div className="chip-row">
                    {[
                      { id: "original", label: "16:9" },
                      { id: "9:16", label: "9:16 Shorts" },
                      { id: "1:1", label: "1:1 Square" },
                    ].map((a) => (
                      <button
                        key={a.id}
                        className={`chip ${aspectRatio === a.id ? "active" : ""}`}
                        onClick={() => setAspectRatio(a.id)}
                      >
                        {a.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="control-row" style={{ padding: "6px 0" }}>
                  <div className="control-label">
                    <strong>Timestamp Badge</strong>
                    <small>Burn subtle SynthClip clock overlay</small>
                  </div>
                  <input
                    type="checkbox"
                    className="toggle"
                    checked={burnTelemetry}
                    onChange={(e) => setBurnTelemetry(e.target.checked)}
                  />
                </div>
              </>
            )}

            {activeTab === "effects" && (
              <>
                <div className="field">
                  <button
                    className="btn btn-primary btn-sm"
                    style={{ width: "100%" }}
                    disabled={analyzingLight}
                    onClick={handleAutoLowLight}
                  >
                    <Sparkles size={13} />{" "}
                    {analyzingLight ? "Analyzing brightness..." : "Analyze & preview low-light"}
                  </button>
                  {lightNote && (
                    <small style={{ color: "var(--cyan)", fontSize: 11, lineHeight: 1.35 }}>
                      {lightNote}
                    </small>
                  )}
                  {hasVisualEdits ? (
                    <div className="preview-action-row">
                      <span>Drag the Source / Look Preview divider on the video.</span>
                      <button className="btn btn-sm" onClick={() => setComparePosition(100)}>Show full look</button>
                      <button className="btn btn-sm" onClick={() => setComparePosition(50)}>Split view</button>
                    </div>
                  ) : (
                    <small className="preview-action-row">Apply a visual effect to compare it with the source.</small>
                  )}
                </div>
                <div className="field">
                  <label>Color &amp; Low-Light Presets</label>
                  <div className="chip-row">
                    {[
                      { id: "original", label: "Original" },
                      { id: "night_boost", label: "Night Boost" },
                      { id: "ultra_dark", label: "Ultra Dark" },
                      { id: "hdr_punch", label: "HDR Punch" },
                      { id: "vibrant", label: "Vibrant" },
                      { id: "cinematic", label: "Cinematic" },
                      { id: "contrast", label: "High Contrast" },
                      { id: "noir", label: "B&W Noir" },
                      { id: "cool", label: "Cool Cyan" },
                    ].map((p) => (
                      <button
                        key={p.id}
                        className={`chip ${colorPreset === p.id ? "active" : ""}`}
                        onClick={() => {
                          setColorPreset(p.id);
                          if (p.id === "original") {
                            setGamma(1);
                            setBrightness(0);
                            setContrast(1);
                            setSaturation(1);
                            setLightNote("Original image restored");
                          }
                        }}
                      >
                        {p.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="field">
                  <label>Gamma / Shadow Lift ({gamma.toFixed(2)})</label>
                  <input type="range" min="0.5" max="2.5" step="0.05" value={gamma} onChange={(e) => setGamma(Number(e.target.value))} />
                </div>
                <div className="field">
                  <label>Brightness ({brightness.toFixed(2)})</label>
                  <input type="range" min="-0.3" max="0.4" step="0.02" value={brightness} onChange={(e) => setBrightness(Number(e.target.value))} />
                </div>
                <div className="field">
                  <label>Contrast ({contrast.toFixed(2)})</label>
                  <input type="range" min="0.6" max="1.8" step="0.02" value={contrast} onChange={(e) => setContrast(Number(e.target.value))} />
                </div>
                <div className="field">
                  <label>Saturation ({saturation.toFixed(2)})</label>
                  <input type="range" min="0" max="2" step="0.05" value={saturation} onChange={(e) => setSaturation(Number(e.target.value))} />
                </div>
                <div className="field">
                  <label>Motion Animation</label>
                  <div className="chip-row">
                    {[
                      { id: "none", label: "None" },
                      { id: "zoom_in", label: "Slow Zoom In" },
                      { id: "zoom_out", label: "Slow Zoom Out" },
                      { id: "pulse", label: "Pulse" },
                    ].map((m) => (
                      <button
                        key={m.id}
                        className={`chip ${motionEffect === m.id ? "active" : ""}`}
                        onClick={() => setMotionEffect(m.id)}
                      >
                        {m.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="form-grid">
                  <div className="field">
                    <label>Fade In ({fadeIn.toFixed(1)}s)</label>
                    <input type="range" min="0" max="3" step="0.1" value={fadeIn} onChange={(e) => setFadeIn(Number(e.target.value))} />
                  </div>
                  <div className="field">
                    <label>Fade Out ({fadeOut.toFixed(1)}s)</label>
                    <input type="range" min="0" max="3" step="0.1" value={fadeOut} onChange={(e) => setFadeOut(Number(e.target.value))} />
                  </div>
                </div>
              </>
            )}

            {activeTab === "text" && (
              <>
                <div className="field">
                  <label>Title / Caption Text</label>
                  <input
                    className="input"
                    style={{ minWidth: 0 }}
                    placeholder="e.g. CLEAN HEADSHOT!"
                    value={textOverlay}
                    onChange={(e) => setTextOverlay(e.target.value)}
                  />
                </div>
                <div className="field">
                  <label>Text Animation</label>
                  <div className="chip-row">
                    {[
                      { id: "fade", label: "Fade In/Out" },
                      { id: "slide_up", label: "Slide Up" },
                      { id: "pop", label: "Pop" },
                      { id: "static", label: "Static" },
                    ].map((a) => (
                      <button
                        key={a.id}
                        className={`chip ${textAnimation === a.id ? "active" : ""}`}
                        onClick={() => setTextAnimation(a.id)}
                      >
                        {a.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="field">
                  <label>Position</label>
                  <div className="chip-row">
                    {[
                      { id: "top", label: "Top" },
                      { id: "center", label: "Center" },
                      { id: "bottom", label: "Bottom" },
                    ].map((p) => (
                      <button
                        key={p.id}
                        className={`chip ${textPosition === p.id ? "active" : ""}`}
                        onClick={() => setTextPosition(p.id)}
                      >
                        {p.label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="form-grid">
                  <div className="field">
                    <label>Size ({textSize}px)</label>
                    <input type="range" min="20" max="96" step="2" value={textSize} onChange={(e) => setTextSize(Number(e.target.value))} />
                  </div>
                  <div className="field">
                    <label>Color</label>
                    <input type="color" value={textColor} onChange={(e) => setTextColor(e.target.value)} style={{ height: 34, width: "100%", border: "none", borderRadius: 6, background: "transparent", cursor: "pointer" }} />
                  </div>
                </div>
                <div className="form-grid">
                  <div className="field">
                    <label>Show From (s)</label>
                    <input className="input" style={{ minWidth: 0 }} type="number" step="0.5" min="0" value={textStart} onChange={(e) => setTextStart(Math.max(0, Number(e.target.value) || 0))} />
                  </div>
                  <div className="field">
                    <label>Show Until (s)</label>
                    <input className="input" style={{ minWidth: 0 }} type="number" step="0.5" min="0" value={textEnd} onChange={(e) => setTextEnd(Math.max(0, Number(e.target.value) || 0))} />
                  </div>
                </div>
              </>
            )}

            {activeTab === "audio" && (
              <>
                <div className="audio-editor-intro">
                  <strong>Timeline audio lanes</strong>
                  <span>{trackMixer.length} captured track{trackMixer.length === 1 ? "" : "s"} · click the eye buttons to focus your edit</span>
                </div>
                {trackMixer.some((t) => t.label.toLowerCase().includes("legacy") || (t.label.toLowerCase().includes("game") && t.label.toLowerCase().includes("discord"))) && (
                  <div className="editor-callout editor-callout-warn">
                    This clip was created before application-loopback separation and contains one legacy Game + Discord mix. New captures use independent Game and Discord process-loopback lanes when those processes are available.
                  </div>
                )}
                <div className="censor-toolbar">
                  <div>
                    <strong>Quick censor</strong>
                    <small>Choose what replaces the selected 5-second range.</small>
                  </div>
                  <select className="select" value={censorMode} onChange={(e) => setCensorMode(e.target.value as typeof censorMode)}>
                    <option value="silence">Silence</option>
                    <option value="beep">Beep</option>
                    <option value="quack">Quack</option>
                  </select>
                </div>
                {audioSelection && selectedTrackIndex !== null && audioSelection.end - audioSelection.start > 0.15 && (
                  <div className="audio-selection-toolbar">
                    <span>Selected <strong>{fmtTime(audioSelection.start)}–{fmtTime(audioSelection.end)}</strong> on {trackMixer.find((t) => t.index === selectedTrackIndex)?.label || "track"}</span>
                    <button className="btn btn-sm btn-primary" onClick={() => addCensorRange(selectedTrackIndex)}>
                      Apply {censorMode === "silence" ? "silence" : censorMode}
                    </button>
                  </div>
                )}
                {trackMixer.map((trk, ti) => (
                  <div
                    key={trk.index}
                    style={{
                      background: "#0d1018",
                      border: "1px solid var(--border)",
                      borderRadius: 9,
                      padding: "10px 11px",
                      display: "flex",
                      flexDirection: "column",
                      gap: 7,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                      <strong style={{ fontSize: 12.5, cursor: "pointer" }} onClick={() => setSelectedTrackIndex(trk.index)}>
                        Track {trk.index + 1}: {trk.label}
                      </strong>
                      <input
                        type="checkbox"
                        className="toggle"
                        title={trk.muted ? "Track muted" : "Track active"}
                        checked={!trk.muted}
                        onChange={(e) =>
                          setTrackMixer((prev) =>
                            prev.map((t, idx) =>
                              idx === ti ? { ...t, muted: !e.target.checked } : t
                            )
                          )
                        }
                      />
                    </div>
                    <div className="field">
                      <label>Volume ({Math.round(trk.volume * 100)}%)</label>
                      <input
                        type="range"
                        min="0"
                        max="2"
                        step="0.05"
                        disabled={trk.muted || muteOriginal}
                        value={trk.volume}
                        onChange={(e) =>
                          setTrackMixer((prev) =>
                            prev.map((t, idx) =>
                              idx === ti ? { ...t, volume: Number(e.target.value) } : t
                            )
                          )
                        }
                      />
                    </div>
                    {trk.mute_ranges.map((rng, ri) => (
                      <div key={ri} style={{ display: "flex", alignItems: "center", gap: 4, fontSize: 11 }}>
                        <select
                          className="select censor-select"
                          value={rng.replacement || "silence"}
                          onChange={(e) => setTrackMixer((prev) => prev.map((t, idx) => idx === ti ? {
                            ...t,
                            mute_ranges: t.mute_ranges.map((r, rIdx) => rIdx === ri ? { ...r, replacement: e.target.value as "silence" | "beep" | "quack" } : r),
                          } : t))}
                        >
                          <option value="silence">Silence</option>
                          <option value="beep">Beep</option>
                          <option value="quack">Quack</option>
                        </select>
                        <input
                          className="input"
                          style={{ minWidth: 0, width: 52, padding: "2px 5px", fontSize: 11 }}
                          type="number"
                          step="0.5"
                          value={rng.start}
                          onChange={(e) =>
                            setTrackMixer((prev) =>
                              prev.map((t, idx) =>
                                idx === ti
                                  ? {
                                      ...t,
                                      mute_ranges: t.mute_ranges.map((r, rIdx) =>
                                        rIdx === ri ? { ...r, start: Number(e.target.value) || 0 } : r
                                      ),
                                    }
                                  : t
                              )
                            )
                          }
                        />
                        <span style={{ color: "var(--text-muted)" }}>–</span>
                        <input
                          className="input"
                          style={{ minWidth: 0, width: 52, padding: "2px 5px", fontSize: 11 }}
                          type="number"
                          step="0.5"
                          value={rng.end}
                          onChange={(e) =>
                            setTrackMixer((prev) =>
                              prev.map((t, idx) =>
                                idx === ti
                                  ? {
                                      ...t,
                                      mute_ranges: t.mute_ranges.map((r, rIdx) =>
                                        rIdx === ri ? { ...r, end: Number(e.target.value) || 0 } : r
                                      ),
                                    }
                                  : t
                              )
                            )
                          }
                        />
                        <span style={{ color: "var(--text-muted)" }}>s</span>
                        <button
                          className="btn btn-sm"
                          style={{ padding: "2px 6px", fontSize: 10 }}
                          onClick={() =>
                            setTrackMixer((prev) =>
                              prev.map((t, idx) =>
                                idx === ti
                                  ? { ...t, mute_ranges: t.mute_ranges.filter((_, rIdx) => rIdx !== ri) }
                                  : t
                              )
                            )
                          }
                        >
                          ×
                        </button>
                      </div>
                    ))}
                  </div>
                ))}

                <div className="control-row" style={{ padding: "4px 0" }}>
                  <div className="control-label">
                    <strong>Master Mute All Tracks</strong>
                    <small>Silence all game/voice tracks in export</small>
                  </div>
                  <input
                    type="checkbox"
                    className="toggle"
                    checked={muteOriginal}
                    onChange={(e) => setMuteOriginal(e.target.checked)}
                  />
                </div>
                <div className="field">
                  <label>Master Volume ({Math.round(originalVolume * 100)}%)</label>
                  <input
                    type="range"
                    min="0"
                    max="2"
                    step="0.05"
                    disabled={muteOriginal}
                    value={originalVolume}
                    onChange={(e) => setOriginalVolume(Number(e.target.value))}
                  />
                </div>
                <div className="field">
                  <label>Background Music</label>
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="input"
                      style={{ minWidth: 0, flex: 1 }}
                      placeholder="No track selected"
                      value={musicPath}
                      onChange={(e) => setMusicPath(e.target.value)}
                    />
                    <button className="btn btn-sm" onClick={handleBrowseMusic}>
                      Browse…
                    </button>
                  </div>
                </div>
                {musicPath && (
                  <div className="field">
                    <label>Music Volume ({Math.round(musicVolume * 100)}%)</label>
                    <input
                      type="range"
                      min="0"
                      max="1.5"
                      step="0.05"
                      value={musicVolume}
                      onChange={(e) => setMusicVolume(Number(e.target.value))}
                    />
                  </div>
                )}
              </>
            )}
          </div>
          <div style={{ fontSize: 11.5, color: "var(--text-muted)", display: "flex", alignItems: "center", gap: 6, padding: "2px 4px" }}>
            <Film size={12} /> Space to play/pause · Drag cyan/violet handles to trim
          </div>
        </div>
      </div>
    </div>
  );
}
