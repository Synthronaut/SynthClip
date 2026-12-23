import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Activity,
  Bookmark,
  Circle,
  ExternalLink,
  FolderOpen,
  Gamepad2,
  Mic,
  MicOff,
  Play,
  Plus,
  Pencil,
  Save,
  Scissors,
  Settings,
  Square,
  Trash2,
  Upload,
  AlertTriangle,
  Headphones,
  X,
} from "lucide-react";
import appIcon from "./assets/icon.png";
import ClipEditor from "./ClipEditor";
import TelemetryModal, { formatClipTimeRange } from "./TelemetryModal";
import type { AppOverview, ClipEntry, GameProfile, SynthClipConfig, TelemetrySample } from "./types";

type Tab = "capture" | "games" | "settings";

function tradeoffText(w: number, h: number, fps: number): string {
  if (w <= 1280 && fps <= 60) return "Estimated: ~0.5–1% GPU · ~55 MB added VRAM · ultra-light";
  if (w <= 1920 && fps <= 60) return "Estimated: ~1–2% GPU · ~77 MB added VRAM · balanced for 10 GB VRAM";
  if (w <= 1920 && fps > 60) return "Estimated: ~2–3% GPU · ~110 MB added VRAM · higher frame rate";
  return "Estimated: ~2.5–4% GPU · ~150 MB added VRAM · 1440p";
}

function fmtSize(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${mb.toFixed(1)} MB`;
}

export default function App() {
  const [tab, setTab] = useState<Tab>("capture");
  const [overview, setOverview] = useState<AppOverview | null>(null);
  const [config, setConfig] = useState<SynthClipConfig | null>(null);
  const [clips, setClips] = useState<ClipEntry[]>([]);
  const [games, setGames] = useState<GameProfile[]>([]);
  const [gameSizes, setGameSizes] = useState<Record<string, { game_bytes: number; clips_bytes: number }>>({});
  const [toast, setToast] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Add Game modal
  const [showAddGame, setShowAddGame] = useState(false);
  const [newGameName, setNewGameName] = useState("");
  const [newGameDir, setNewGameDir] = useState("");
  const [newGameExe, setNewGameExe] = useState("");

  // Clip Editor full view
  const [editingClip, setEditingClip] = useState<ClipEntry | null>(null);
  const [editorInitialTime, setEditorInitialTime] = useState<number>(0);

  // Telemetry viewer modal
  const [telemetryClip, setTelemetryClip] = useState<ClipEntry | null>(null);
  const [telemetrySamples, setTelemetrySamples] = useState<TelemetrySample[]>([]);
  const [selectedGameId, setSelectedGameId] = useState<string | null>(null);
  // Retained only for compatibility with the unreachable pre-redesign JSX block below.
  const [renamingClip, setRenamingClip] = useState<ClipEntry | null>(null);
  const [renameName, setRenameName] = useState("");

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => setToast((cur) => (cur === msg ? null : cur)), 3200);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const ov = await invoke<AppOverview>("get_overview");
      setOverview(ov);
      setConfig((prev) => prev ?? ov.config);
      setGames((prev) => (prev.length === 0 && ov.config.games.length > 0 ? ov.config.games : prev));
    } catch (e) {
      console.error(e);
    }
  }, []);

  const refreshClips = useCallback(async () => {
    try {
      const list = await invoke<ClipEntry[]>("list_clips");
      setClips(list);
    } catch (e) {
      console.error(e);
    }
  }, []);

  useEffect(() => {
    refresh();
    refreshClips();
    // Auto-detect installed games silently on startup — no manual Scan button needed.
    invoke<GameProfile[]>("scan_games")
      .then((found) => {
        setGames(found);
        return invoke<{ id: string; game_bytes: number; clips_bytes: number }[]>("get_game_disk_stats");
      })
      .then((stats) => {
        const map: Record<string, { game_bytes: number; clips_bytes: number }> = {};
        for (const s of stats) map[s.id] = { game_bytes: s.game_bytes, clips_bytes: s.clips_bytes };
        setGameSizes(map);
      })
      .catch((e) => console.error(e));
    const id = window.setInterval(refresh, 1500);
    return () => window.clearInterval(id);
  }, [refresh, refreshClips]);

  const handleStart = async () => {
    setBusy(true);
    try {
      const msg = await invoke<string>("start_daemon");
      showToast(msg);
      window.setTimeout(refresh, 1200);
    } catch (e) {
      showToast(String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleCmd = async (cmd: string, fallbackLabel: string) => {
    try {
      const res = await invoke<string>("send_command", { cmd });
      showToast(res || fallbackLabel);
      if (cmd === "save" || cmd === "toggle_manual" || cmd === "recover_orphans" || cmd === "discard_orphans") {
        window.setTimeout(refreshClips, cmd === "toggle_manual" && status?.manual_recording ? 1200 : 800);
      }
      await refresh();
    } catch (e) {
      showToast(String(e));
    }
  };

  const handleFullSession = async () => {
    setBusy(true);
    try {
      if (!isRunning) {
        showToast("Starting recorder and full-session capture…");
        await invoke<string>("start_daemon");
        let started = false;
        for (let attempt = 0; attempt < 40; attempt += 1) {
          await new Promise((resolve) => window.setTimeout(resolve, 250));
          const next = await invoke<AppOverview>("get_overview");
          setOverview(next);
          if (next.status.running) {
            started = true;
            break;
          }
        }
        if (!started) throw new Error("Recorder did not start. Check the recorder status and try again.");
      }
      const response = await invoke<string>("send_command", { cmd: "toggle_manual" });
      showToast(response || (status?.manual_recording ? "Saving full-session clip…" : "Full-session recording started"));
      await refresh();
      if (status?.manual_recording) window.setTimeout(refreshClips, 1500);
    } catch (e) {
      showToast(String(e));
      await refresh();
    } finally {
      setBusy(false);
    }
  };

  const handleSaveConfig = async (next: SynthClipConfig) => {
    setConfig(next);
    try {
      const message = await invoke<string>("save_config", { config: next });
      showToast(message);
    } catch (e) {
      showToast(String(e));
    }
  };

  const handleAddGame = async () => {
    if (!newGameName.trim()) {
      showToast("Please enter a game name");
      return;
    }
    try {
      const updated = await invoke<GameProfile[]>("add_custom_game", {
        name: newGameName,
        installDir: newGameDir,
        exeName: newGameExe,
      });
      setGames(updated);
      setNewGameName("");
      setNewGameDir("");
      setNewGameExe("");
      setShowAddGame(false);
      showToast("Game added");
    } catch (e) {
      showToast(String(e));
    }
  };

  const toggleGame = async (id: string) => {
    if (!config) return;
    const updated = games.map((g) =>
      g.id === id ? { ...g, record_enabled: !g.record_enabled } : g
    );
    setGames(updated);
    await handleSaveConfig({ ...config, games: updated });
  };

  const openEditor = (clip: ClipEntry, initialTime = 0) => {
    setEditorInitialTime(initialTime);
    setEditingClip(clip);
    setTab("games");
  };

  const openTelemetry = async (clip: ClipEntry) => {
    setTelemetryClip(clip);
    setTelemetrySamples([]);
    if (clip.meta.telemetry_file) {
      try {
        const samples = await invoke<TelemetrySample[]>("get_clip_telemetry", {
          clipDir: clip.dir,
          telemetryFile: clip.meta.telemetry_file,
        });
        setTelemetrySamples(samples);
      } catch (e) {
        console.error(e);
      }
    }
  };

  const saveClipMetadata = async () => {
    if (!renamingClip) return;
    try {
      await invoke("update_clip_metadata", {
        clipDir: renamingClip.dir,
        displayName: renameName,
        folder: renamingClip.meta.game || "Other Recordings",
      });
      setRenamingClip(null);
      await refreshClips();
      showToast("Clip details saved");
    } catch (e) {
      showToast(String(e));
    }
  };

  const selectedGame = games.find((game) => game.id === selectedGameId) ?? null;
  const selectedGameClips = useMemo(() => {
    if (!selectedGame) return [];
    const target = selectedGame.name.toLowerCase();
    return clips.filter((clip) => (clip.meta.game || "").trim().toLowerCase() === target);
  }, [clips, selectedGame]);
  const otherClips = useMemo(
    () => clips.filter((clip) => {
      const capturedFor = (clip.meta.game || "").trim().toLowerCase();
      return !capturedFor || !games.some((game) => game.name.trim().toLowerCase() === capturedFor);
    }),
    [clips, games]
  );
  const browsingOther = selectedGameId === "__other__";
  const browserClips = browsingOther ? otherClips : selectedGameClips;

  const status = overview?.status;
  const isRunning = Boolean(status?.running);
  const vramGb = status ? status.vram_used_mb / 1024 : 0;
  const vramTotalGb = status && status.vram_total_mb > 0 ? status.vram_total_mb / 1024 : 10;
  const replaySeconds = config?.replay_buffer_seconds ?? 120;
  const videoBytesPerSecond = (config?.bitrate_kbps ?? 16000) * 1000 / 8;
  const audioBytesPerSecond = 48_000 * 2 * 2 * 3;
  const voiceSeconds = (config?.discord_buffer_minutes ?? 60) * 60;
  const estimatedReplayVideoBytes = videoBytesPerSecond * replaySeconds;
  const oneTrackBytesPerSecond = 48_000 * 2 * 2;
  const estimatedReplayAudioBytes = oneTrackBytesPerSecond * replaySeconds
    + oneTrackBytesPerSecond * 2 * Math.max(0, voiceSeconds - replaySeconds);
  const estimatedFullSessionBytesPerHour = (videoBytesPerSecond + audioBytesPerSecond) * 3600;

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <img src={appIcon} alt="SynthClip" />
          <div className="brand-title">SynthClip</div>
        </div>

        <nav className="nav">
          <button className={`nav-item ${tab === "capture" ? "active" : ""}`} onClick={() => setTab("capture")}>
            <Activity size={16} /> Capture
          </button>
          <button className={`nav-item ${tab === "games" ? "active" : ""}`} onClick={() => setTab("games")}>
            <Gamepad2 size={16} /> Games
          </button>
          <button className={`nav-item ${tab === "settings" ? "active" : ""}`} onClick={() => setTab("settings")}>
            <Settings size={16} /> Settings
          </button>
        </nav>

        <div className="sidebar-status">
          <div className="status-row">
            <span className={`dot ${isRunning ? (status?.privacy_shield_active ? "paused" : "live") : ""}`} />
            <span>
              {isRunning
                ? status?.privacy_shield_active
                  ? "Privacy Shield"
                  : status?.manual_recording
                    ? "Full-Session Recording"
                    : status?.state === "idle"
                      ? "Waiting for enabled game"
                      : "Recording Buffer"
                : "Recorder Idle"}
            </span>
          </div>
          <div className="sidebar-meta">
            {isRunning
              ? `${status?.resolution} · ${status?.codec} · ${status?.ram_mb.toFixed(0)} MB RAM`
              : "Click Start Recorder to begin capturing into D:\\"}
          </div>
        </div>
      </aside>

      <main className="main">
        {tab === "capture" && (
          <>
            <div className="page-header">
              <div>
                <h1>Capture Dashboard</h1>
                <p>
                  {overview?.ffmpeg_available ? "FFmpeg ready (auto MP4)" : "Raw stream mode"} ·{" "}
                  {isRunning ? "Running silently in system tray" : "Idle"}
                </p>
              </div>
              <div className="header-actions">
                <button
                  className={`btn ${status?.manual_recording ? "btn-danger" : ""}`}
                  disabled={busy}
                  onClick={handleFullSession}
                  title="Alt + Num 3"
                >
                  {status?.manual_recording ? <Square size={14} /> : <Circle size={14} />}
                  {status?.manual_recording ? "Stop & Save Session" : "Record Full Session"}
                </button>
                {config && (
                  <button className="btn" onClick={() => invoke("open_folder", { path: config?.clips_dir ?? "D:\\SynthClip\\clips" })}>
                    <FolderOpen size={15} /> Clips Folder
                  </button>
                )}
                {isRunning ? (
                  <button
                    className="btn btn-danger"
                    onClick={() => handleCmd("quit", "Stopping recorder & freeing GPU...")}
                  >
                    <Square size={14} /> Stop Recorder
                  </button>
                ) : (
                  <button className="btn btn-primary" disabled={busy} onClick={handleStart}>
                    <Play size={14} /> Start Recorder
                  </button>
                )}
              </div>
            </div>

            {status?.last_error && (
              <div className="banner banner-warn">
                <AlertTriangle size={18} />
                <span>{status.last_error}</span>
              </div>
            )}

            <div className="metrics-grid">
              <div className="metric">
                <div className="metric-label">Encode Rate</div>
                <div className="metric-value">{isRunning ? `${status?.fps.toFixed(1)} fps` : "Idle"}</div>
                <div className="metric-sub">
                  {isRunning
                    ? status?.state === "idle"
                      ? "Waiting for an enabled game or manual recording"
                      : `${status?.encode_ms.toFixed(2)} ms/frame · ${status?.dropped_ticks} dropped`
                    : "Click Start Recorder"}
                </div>
              </div>
              <div className="metric">
                <div className="metric-label">VRAM Usage</div>
                <div className="metric-value">
                  {status && status.vram_total_mb > 0 ? `${vramGb.toFixed(2)} GB` : "—"}
                </div>
                <div className="metric-sub">
                  {status && status.vram_total_mb > 0
                    ? `of ${vramTotalGb.toFixed(0)} GB · ${status.gpu_temp_c.toFixed(0)}°C · ${status.gpu_util_pct.toFixed(0)}% GPU`
                    : "Reading GPU..."}
                </div>
              </div>
              <div className="metric">
                <div className="metric-label">Replay Buffer</div>
                <div className="metric-value">{isRunning ? `${status?.buffer_seconds.toFixed(0)}s` : "0s"}</div>
                <div className="metric-sub">
                  {isRunning ? `${status?.active_segments} chunks on D:\\` : "5s crash-safe segments"}
                </div>
              </div>
              <div className="metric">
                <div className="metric-label">Daemon RAM</div>
                <div className="metric-value">{isRunning ? `${status?.ram_mb.toFixed(0)} MB` : "0 MB"}</div>
                <div className="metric-sub">
                  {isRunning ? `CPU ${status?.cpu_pct.toFixed(0)}% · ${status?.bitrate_mbps.toFixed(1)} Mbps` : "Stopped"}
                </div>
              </div>
            </div>

            <div className="card">
              <div className="card-title">
                <span>Quick Actions</span>
                {!isRunning && (
                  <small style={{ color: "var(--text-muted)", fontWeight: 400 }}>
                    Start the recorder to enable live capture actions
                  </small>
                )}
              </div>
              <div className="quick-actions">
                <button className="action-tile" disabled={!isRunning} onClick={() => handleCmd("save", "Saving replay clip...")}>
                  <Save size={18} color="#2ee6d6" />
                  <span>Save Replay</span>
                  <small>Alt + Num 1</small>
                </button>
                <button className="action-tile" disabled={!isRunning} onClick={() => handleCmd("bookmark", "Bookmark dropped")}>
                  <Bookmark size={18} color="#6c63ff" />
                  <span>Bookmark</span>
                  <small>Alt + Num 2</small>
                </button>
                <button
                  className="action-tile"
                  disabled={!isRunning}
                  onClick={() => handleCmd("toggle_mic", status?.mic_muted ? "Mic unmuted" : "Mic muted")}
                >
                  {status?.mic_muted ? <MicOff size={18} color="#ff5c76" /> : <Mic size={18} color="#2ee6d6" />}
                  <span>{status?.mic_muted ? "Unmute Mic" : "Mute Mic"}</span>
                  <small>Alt + Num 4</small>
                </button>
                <button className="action-tile" disabled={!isRunning} onClick={() => handleCmd("dump_discord", "Discord buffer requested")}>
                  <Headphones size={18} color="#6c63ff" />
                  <span>Save Discord</span>
                  <small>Alt + Num 5</small>
                </button>
                <button className="action-tile" disabled={!isRunning} onClick={() => handleCmd("tag_issue", "Hardware issue tagged")}>
                  <AlertTriangle size={18} color="#f5b942" />
                  <span>Tag Stutter</span>
                  <small>Alt + Num 6</small>
                </button>
              </div>
            </div>

            {config && (
              <div className="two-col">
                <div className="card">
                  <div className="card-title">Quality &amp; Performance Preset</div>
                  <div className="control-row">
                    <div className="control-label">
                      <strong>Resolution</strong>
                      <small>{tradeoffText(config.width, config.height, config.fps)}</small>
                    </div>
                    <select
                      className="select"
                      value={`${config.width}x${config.height}`}
                      onChange={(e) => {
                        const [w, h] = e.target.value.split("x").map(Number);
                        handleSaveConfig({ ...config, width: w, height: h });
                      }}
                    >
                      <option value="1280x720">1280×720 (720p)</option>
                      <option value="1920x1080">1920×1080 (1080p)</option>
                      <option value="2560x1440">2560×1440 (1440p)</option>
                    </select>
                  </div>
                  <div className="control-row">
                    <div className="control-label">
                      <strong>Frame Rate</strong>
                      <small>Applies next time recorder starts</small>
                    </div>
                    <select
                      className="select"
                      value={config.fps}
                      onChange={(e) => handleSaveConfig({ ...config, fps: Number(e.target.value) })}
                    >
                      <option value={30}>30 FPS</option>
                      <option value={60}>60 FPS</option>
                      <option value={120}>120 FPS</option>
                    </select>
                  </div>
                  <div className="control-row">
                    <div className="control-label">
                      <strong>Alt-Tab Privacy Shield</strong>
                      <small>Pauses desktop capture on browsers/Discord</small>
                    </div>
                    <input
                      type="checkbox"
                      className="toggle"
                      checked={config.privacy_shield_enabled}
                      onChange={(e) => handleSaveConfig({ ...config, privacy_shield_enabled: e.target.checked })}
                    />
                  </div>
                  <div className="control-row">
                    <div className="control-label">
                      <strong>1 Hz Hardware Telemetry</strong>
                      <small>Logs VRAM/GPU/temps to .telemetry.jsonl</small>
                    </div>
                    <input
                      type="checkbox"
                      className="toggle"
                      checked={config.telemetry_enabled}
                      onChange={(e) => handleSaveConfig({ ...config, telemetry_enabled: e.target.checked })}
                    />
                  </div>
                </div>

                <div className="card">
                  <div className="card-title">Global Hotkeys</div>
                  <div className="hotkey-grid">
                    <div className="hotkey-item"><span>Save Replay</span><span className="kbd">Alt+Num1</span></div>
                    <div className="hotkey-item"><span>Bookmark</span><span className="kbd">Alt+Num2</span></div>
                    <div className="hotkey-item"><span>Full-Session Record / Save</span><span className="kbd">Alt+Num3</span></div>
                    <div className="hotkey-item"><span>Mute Mic</span><span className="kbd">Alt+Num4</span></div>
                    <div className="hotkey-item"><span>Discord Audio</span><span className="kbd">Alt+Num5</span></div>
                    <div className="hotkey-item"><span>Tag Stutter</span><span className="kbd">Alt+Num6</span></div>
                    <div className="hotkey-item" style={{ gridColumn: "span 2" }}>
                      <span>Emergency Kill Switch (releases 100% GPU)</span>
                      <span className="kbd">Alt+Num0</span>
                    </div>
                  </div>
                </div>
              </div>
            )}
          </>
        )}

        {tab === "games" && editingClip && (
          <ClipEditor
            clip={editingClip}
            initialTime={editorInitialTime}
            autoLowLight={config?.auto_low_light_filter ?? false}
            onClose={() => setEditingClip(null)}
            onExported={() => {
              refreshClips();
            }}
            showToast={showToast}
          />
        )}

        {tab === "games" && !editingClip && (
          <>
            {(selectedGame || browsingOther) ? (
              <div className="page-header">
                <div>
                  <button className="btn btn-sm" onClick={() => setSelectedGameId(null)}>← Games</button>
                  <h1 style={{ marginTop: 12 }}>{selectedGame?.name || "Other recordings"}</h1>
                  <p>{browserClips.length} clip{browserClips.length === 1 ? "" : "s"}</p>
                </div>
              </div>
            ) : (
            <div className="page-header">
              <div>
                <h1>Games</h1>
                <p>{games.length} detected automatically</p>
              </div>
              <div className="header-actions">
                <button className="btn" onClick={() => setShowAddGame(true)}>
                  <Plus size={14} /> Add Game
                </button>
              </div>
            </div>
            )}

            {!selectedGame && !browsingOther && (games.length === 0 ? (
              <div className="card empty-state">
                Detecting installed games...
              </div>
            ) : (
              <div className="games-grid">
                {games.map((g) => (
                  <div
                    key={g.id}
                    className={`game-card ${selectedGameId === g.id ? "selected" : ""}`}
                    onClick={() => setSelectedGameId(g.id)}
                    role="button"
                    tabIndex={0}
                    onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") setSelectedGameId(g.id); }}
                  >
                    <div className="game-cover" style={{ background: "#11151f" }}>
                      {g.cover_url && (
                        <img
                          src={g.cover_url}
                          alt={g.name}
                          onError={(e) => {
                            (e.currentTarget as HTMLImageElement).style.display = "none";
                          }}
                        />
                      )}
                      <div className="game-cover-scrim" />
                      <div className="game-cover-title">{g.name}</div>
                    </div>
                    <div className="game-body">
                      <div className="game-card-top">
                        <div style={{ fontSize: 12, color: "var(--text-muted)", lineHeight: 1.45 }}>
                          <div>
                            Game:{" "}
                            <strong style={{ color: "var(--text)" }}>
                              {gameSizes[g.id]?.game_bytes ? fmtSize(gameSizes[g.id].game_bytes) : "—"}
                            </strong>
                          </div>
                          <div>
                            Clips:{" "}
                            <strong style={{ color: "var(--text)" }}>
                              {gameSizes[g.id]?.clips_bytes ? fmtSize(gameSizes[g.id].clips_bytes) : "0 MB"}
                            </strong>
                          </div>
                        </div>
                        <input
                          type="checkbox"
                          className="toggle"
                          title={g.record_enabled ? "Auto-recording enabled" : "Auto-recording off"}
                          checked={g.record_enabled}
                          onClick={(e) => e.stopPropagation()}
                          onChange={() => toggleGame(g.id)}
                        />
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            ))}

            {(selectedGame || browsingOther) && (
              <section className="game-clips-panel">
                {browserClips.length === 0 ? (
                  <div className="empty-state compact-empty">No clips in this collection yet.</div>
                ) : (
                  <div className="game-clip-list">
                    {browserClips.map((c) => {
                      const tr = formatClipTimeRange(c.meta.created_at, c.meta.duration_seconds);
                      return (
                        <div key={c.meta.id} className="game-clip-row">
                          <div>
                            <strong>{c.meta.display_name || c.meta.game || c.meta.id}</strong>
                            <small>{tr.dateLabel} · {tr.rangeLabel} · {c.meta.duration_seconds.toFixed(1)}s</small>
                          </div>
                          <div className="game-clip-actions">
                            <button className="btn btn-sm btn-primary" onClick={() => invoke("open_clip_file", { path: c.video_path })}><Play size={12} /> Play</button>
                            <button className="btn btn-sm" onClick={() => openEditor(c)}><Scissors size={12} /> Edit</button>
                            <button className="btn btn-sm" onClick={() => { setRenamingClip(c); setRenameName(c.meta.display_name || c.meta.game || c.meta.id); }}><Pencil size={12} /> Rename</button>
                            <button className="btn btn-sm btn-danger" onClick={async () => { await invoke("delete_clip", { clipDir: c.dir }); showToast("Deleted clip"); refreshClips(); }}><Trash2 size={12} /></button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
            )}

            {!selectedGame && !browsingOther && <section className="game-clips-panel other-recordings-panel" onClick={() => setSelectedGameId("__other__")} role="button" tabIndex={0} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") setSelectedGameId("__other__"); }}>
              <div className="game-clips-header">
                <div>
                  <h2>Other recordings</h2>
                  <p>Clips that are not associated with a detected game</p>
                </div>
              </div>
              {otherClips.length === 0 ? <div className="other-recordings-empty">No unassociated recordings.</div> : <div className="other-recordings-empty">{otherClips.length} unassociated recording(s) available.</div>}
            </section>}
          </>
        )}

        {tab === "settings" && config && (
          <>
            <div className="page-header">
              <div>
                <h1>Settings</h1>
                <p>Saved to {overview?.config_path}</p>
              </div>
              <button className="btn" onClick={() => invoke("open_external_url", { url: config.fireshare_url })}>
                <ExternalLink size={14} /> Open Fireshare
              </button>
            </div>

            <div className="card">
              <div className="card-title">Encoder &amp; Storage</div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Video Codec</strong>
                  <small>HEVC is smaller on disk; H.264 is universal everywhere</small>
                </div>
                <select
                  className="select"
                  value={config.codec}
                  onChange={(e) => handleSaveConfig({ ...config, codec: e.target.value as "h264" | "hevc" })}
                >
                  <option value="h264">H.264 (AVC)</option>
                  <option value="hevc">H.265 (HEVC)</option>
                </select>
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>NVENC Preset</strong>
                  <small>Look-ahead &amp; Psycho Visual Tuning are permanently OFF</small>
                </div>
                <select
                  className="select"
                  value={config.preset}
                  onChange={(e) => handleSaveConfig({ ...config, preset: e.target.value as "p1" | "p2" | "p3" | "p4" })}
                >
                  <option value="p1">P1 (Fastest)</option>
                  <option value="p2">P2 (Very Fast)</option>
                  <option value="p3">P3 (Balanced — Recommended)</option>
                  <option value="p4">P4 (Higher Quality)</option>
                </select>
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Capture Resolution</strong>
                  <small>{tradeoffText(config.width, config.height, config.fps)} · restart recorder to apply</small>
                </div>
                <select
                  className="select"
                  value={`${config.width}x${config.height}`}
                  onChange={(e) => {
                    const [width, height] = e.target.value.split("x").map(Number);
                    handleSaveConfig({ ...config, width, height });
                  }}
                >
                  <option value="1280x720">1280 × 720</option>
                  <option value="1920x1080">1920 × 1080</option>
                  <option value="2560x1440">2560 × 1440</option>
                </select>
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Capture Frame Rate</strong>
                  <small>Estimate is general; actual game impact depends on the game and system.</small>
                </div>
                <select
                  className="select"
                  value={config.fps}
                  onChange={(e) => handleSaveConfig({ ...config, fps: Number(e.target.value) })}
                >
                  <option value={30}>30 FPS</option>
                  <option value={60}>60 FPS</option>
                  <option value={120}>120 FPS</option>
                </select>
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Bitrate (kbps)</strong>
                  <small>16000 kbps = 16 Mbps</small>
                </div>
                <input
                  className="input"
                  type="number"
                  value={config.bitrate_kbps}
                  onChange={(e) => handleSaveConfig({ ...config, bitrate_kbps: Number(e.target.value) || 12000 })}
                />
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Replay Buffer (minutes)</strong>
                  <small>Save Replay keeps this many minutes before the hotkey or button is pressed · 1–60 minutes</small>
                </div>
                <input
                  className="input"
                  type="number"
                  min={1}
                  max={60}
                  step={1}
                  value={Math.max(1, Math.round(config.replay_buffer_seconds / 60))}
                  onChange={(e) =>
                    handleSaveConfig({
                      ...config,
                      replay_buffer_seconds: Math.max(60, Math.min(3600, (Number(e.target.value) || 2) * 60)),
                    })
                  }
                />
              </div>
              <div className="storage-estimate" aria-live="polite">
                <div className="storage-estimate-title">Estimated storage at current settings</div>
                <div className="storage-estimate-grid">
                  <div>
                    <span>Rolling video</span>
                    <strong>~{fmtSize(estimatedReplayVideoBytes)}</strong>
                  </div>
                  <div>
                  <span>Rolling audio + voice buffer</span>
                    <strong>up to ~{fmtSize(estimatedReplayAudioBytes)}</strong>
                  </div>
                  <div className="storage-estimate-total">
                    <span>Replay buffer total</span>
                    <strong>~{fmtSize(estimatedReplayVideoBytes + estimatedReplayAudioBytes)}</strong>
                  </div>
                  <div>
                    <span>Full-session recording</span>
                    <strong>~{fmtSize(estimatedFullSessionBytesPerHour)} / hour</strong>
                  </div>
                </div>
                <small>
                  Based on {config.bitrate_kbps.toLocaleString()} kbps video, one replay PCM track, and Discord/microphone PCM rings retained for {config.discord_buffer_minutes} minute(s).
                  PCM voice storage is an interim implementation and uses substantially more disk than the planned Opus ring; actual video size varies with encoder output.
                </small>
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Auto Low-Light Filter</strong>
                  <small>Boost gamma &amp; contrast automatically for dark Tarkov / Star Citizen clips</small>
                </div>
                <input
                  type="checkbox"
                  className="toggle"
                  checked={config.auto_low_light_filter}
                  onChange={(e) => handleSaveConfig({ ...config, auto_low_light_filter: e.target.checked })}
                />
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Hotkey Audio Chimes</strong>
                  <small>Subtle synthesized feedback (never recorded)</small>
                </div>
                <input
                  type="checkbox"
                  className="toggle"
                  checked={config.chimes_enabled}
                  onChange={(e) => handleSaveConfig({ ...config, chimes_enabled: e.target.checked })}
                />
              </div>
            </div>

            <div className="card">
              <div className="card-title">Oracle Fireshare Hosting</div>
              <div className="control-row">
                <div className="control-label">
                  <strong>Fireshare URL</strong>
                  <small>Discord-ready inline video embed host</small>
                </div>
                <input
                  className="input"
                  value={config.fireshare_url}
                  onChange={(e) => handleSaveConfig({ ...config, fireshare_url: e.target.value })}
                />
              </div>
              <div className="control-row">
                <div className="control-label">
                  <strong>SteamGridDB API Key (Optional)</strong>
                  <small>Optional custom vertical game cover art</small>
                </div>
                <input
                  className="input"
                  type="password"
                  placeholder="Optional"
                  value={config.steamgriddb_api_key}
                  onChange={(e) => handleSaveConfig({ ...config, steamgriddb_api_key: e.target.value })}
                />
              </div>
              <div style={{ marginTop: 12 }}>
                <button
                  className="btn btn-sm"
                  onClick={() => showToast("Use synthclip.exe publish <file> with FIRESHARE_API_KEY to upload clips")}
                >
                  <Upload size={13} /> CLI Upload Info
                </button>
              </div>
            </div>
          </>
        )}
      </main>

      {showAddGame && (
        <div className="modal-backdrop" onClick={() => setShowAddGame(false)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>Add Game Manually</h2>
              <button className="btn btn-sm" onClick={() => setShowAddGame(false)}><X size={14} /></button>
            </div>
            <div className="field">
              <label>Game Name *</label>
              <input
                className="input"
                placeholder="e.g. Escape from Tarkov"
                value={newGameName}
                onChange={(e) => setNewGameName(e.target.value)}
              />
            </div>
            <div className="field">
              <label>Install Folder (optional)</label>
              <input
                className="input"
                placeholder="e.g. C:\Battlestate Games\Escape from Tarkov"
                value={newGameDir}
                onChange={(e) => setNewGameDir(e.target.value)}
              />
            </div>
            <div className="field">
              <label>Executable Name (optional)</label>
              <input
                className="input"
                placeholder="e.g. EscapeFromTarkov.exe"
                value={newGameExe}
                onChange={(e) => setNewGameExe(e.target.value)}
              />
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 6 }}>
              <button className="btn" onClick={() => setShowAddGame(false)}>Cancel</button>
              <button className="btn btn-primary" onClick={handleAddGame}>Add Game</button>
            </div>
          </div>
        </div>
      )}

      {renamingClip && (
        <div className="modal-backdrop" onClick={() => setRenamingClip(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>Organize Clip</h2>
              <button className="btn btn-sm" onClick={() => setRenamingClip(null)}><X size={14} /></button>
            </div>
            <div className="field">
              <label>Clip name</label>
              <input className="input" value={renameName} onChange={(e) => setRenameName(e.target.value)} autoFocus />
              <small className="field-help">Use a human name for the clip; the original file stays untouched.</small>
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 6 }}>
              <button className="btn" onClick={() => setRenamingClip(null)}>Cancel</button>
              <button className="btn btn-primary" onClick={saveClipMetadata}>Save details</button>
            </div>
          </div>
        </div>
      )}

      {telemetryClip && (
        <TelemetryModal
          clip={telemetryClip}
          samples={telemetrySamples}
          onClose={() => setTelemetryClip(null)}
          onJumpToEdit={(offsetSec) => {
            const target = telemetryClip;
            setTelemetryClip(null);
            openEditor(target, offsetSec);
          }}
        />
      )}

      {toast && <div className="banner-toast">{toast}</div>}
    </div>
  );
}
