import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Activity,
  Bookmark,
  FolderTree,
  ExternalLink,
  Film,
  FolderOpen,
  Gamepad2,
  Mic,
  MicOff,
  Play,
  Plus,
  Pencil,
  RefreshCw,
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

type Tab = "capture" | "clips" | "games" | "settings";

function tradeoffText(w: number, h: number, fps: number): string {
  if (w <= 1280 && fps <= 60) return "~0.5–1% GPU · ~55 MB VRAM · ultra-light";
  if (w <= 1920 && fps <= 60) return "~1–2% GPU · ~77 MB VRAM · recommended for 10 GB VRAM";
  if (w <= 1920 && fps > 60) return "~2–3% GPU · ~110 MB VRAM · smooth high-FPS";
  return "~2.5–4% GPU · ~150 MB VRAM · crisp 1440p";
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
  const [libraryFolder, setLibraryFolder] = useState("All clips");
  const [libraryQuery, setLibraryQuery] = useState("");
  const [renamingClip, setRenamingClip] = useState<ClipEntry | null>(null);
  const [renameName, setRenameName] = useState("");
  const [renameFolder, setRenameFolder] = useState("");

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
      if (cmd === "save" || cmd === "recover_orphans" || cmd === "discard_orphans") {
        window.setTimeout(refreshClips, 800);
      }
      await refresh();
    } catch (e) {
      showToast(String(e));
    }
  };

  const handleSaveConfig = async (next: SynthClipConfig) => {
    setConfig(next);
    try {
      await invoke("save_config", { config: next });
      showToast("Settings saved");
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
    setTab("clips");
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

  const libraryFolders = useMemo(() => {
    const folders = new Set<string>();
    for (const clip of clips) folders.add(clip.meta.folder || clip.meta.game || "Unsorted");
    return ["All clips", ...Array.from(folders).sort((a, b) => a.localeCompare(b))];
  }, [clips]);

  const visibleClips = useMemo(() => {
    const query = libraryQuery.trim().toLowerCase();
    return clips.filter((clip) => {
      const folder = clip.meta.folder || clip.meta.game || "Unsorted";
      const haystack = `${clip.meta.display_name || ""} ${clip.meta.game || ""} ${clip.meta.id}`.toLowerCase();
      return (libraryFolder === "All clips" || folder === libraryFolder) && (!query || haystack.includes(query));
    });
  }, [clips, libraryFolder, libraryQuery]);

  const saveClipMetadata = async () => {
    if (!renamingClip) return;
    try {
      await invoke("update_clip_metadata", {
        clipDir: renamingClip.dir,
        displayName: renameName,
        folder: renameFolder,
      });
      setRenamingClip(null);
      await refreshClips();
      showToast("Clip details saved");
    } catch (e) {
      showToast(String(e));
    }
  };

  const status = overview?.status;
  const isRunning = Boolean(status?.running);
  const vramGb = status ? status.vram_used_mb / 1024 : 0;
  const vramTotalGb = status && status.vram_total_mb > 0 ? status.vram_total_mb / 1024 : 10;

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
          <button
            className={`nav-item ${tab === "clips" ? "active" : ""}`}
            onClick={() => {
              setTab("clips");
              refreshClips();
            }}
          >
            <Film size={16} /> Clip Library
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
                {config && (
                  <button className="btn" onClick={() => invoke("open_folder", { path: config.clips_dir })}>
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

            {status && status.orphaned_segments > 0 && (
              <div className="banner banner-warn">
                <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                  <AlertTriangle size={18} />
                  <span>
                    Found <strong>{status.orphaned_segments}</strong> orphaned buffer segment(s)
                    from a previous session.
                  </span>
                </div>
                <div style={{ display: "flex", gap: 8 }}>
                  <button
                    className="btn btn-sm btn-primary"
                    onClick={() => handleCmd("recover_orphans", "Recovering clip...")}
                  >
                    Save Recovered Clip
                  </button>
                  <button
                    className="btn btn-sm"
                    onClick={() => handleCmd("discard_orphans", "Discarded orphaned chunks")}
                  >
                    Discard
                  </button>
                </div>
              </div>
            )}

            <div className="metrics-grid">
              <div className="metric">
                <div className="metric-label">Encode Rate</div>
                <div className="metric-value">{isRunning ? `${status?.fps.toFixed(1)} fps` : "Idle"}</div>
                <div className="metric-sub">
                  {isRunning
                    ? `${status?.encode_ms.toFixed(2)} ms/frame · ${status?.dropped_ticks} dropped`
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
                    <div className="hotkey-item"><span>Manual Rec</span><span className="kbd">Alt+Num3</span></div>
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

        {tab === "clips" && editingClip && (
          <ClipEditor
            clip={editingClip}
            initialTime={editorInitialTime}
            onClose={() => setEditingClip(null)}
            onExported={() => {
              refreshClips();
            }}
            showToast={showToast}
          />
        )}

        {tab === "clips" && !editingClip && (
          <>
            <div className="page-header">
              <div>
                <h1>Clip Library</h1>
                <p>{visibleClips.length} of {clips.length} clip(s) · organized by game and folder</p>
              </div>
              <div className="header-actions">
                <input
                  className="input library-search"
                  placeholder="Search clips…"
                  value={libraryQuery}
                  onChange={(e) => setLibraryQuery(e.target.value)}
                />
                <button className="btn" onClick={refreshClips}>
                  <RefreshCw size={14} /> Refresh
                </button>
                {config && (
                  <button className="btn" onClick={() => invoke("open_folder", { path: config.clips_dir })}>
                    <FolderOpen size={14} /> Open Folder
                  </button>
                )}
              </div>
            </div>

            {clips.length === 0 ? (
              <div className="card empty-state">
                No clips saved yet. Start the recorder and press <strong>Save Replay</strong> (or{" "}
                <strong>Alt + Num 1</strong>) while playing!
              </div>
            ) : (
              <div className="library-layout">
                <aside className="library-folders">
                  <div className="library-section-label"><FolderTree size={13} /> Folders</div>
                  {libraryFolders.map((folder) => (
                    <button
                      key={folder}
                      className={`folder-item ${libraryFolder === folder ? "active" : ""}`}
                      onClick={() => setLibraryFolder(folder)}
                    >
                      <span>{folder}</span>
                      <small>{folder === "All clips" ? clips.length : clips.filter((c) => (c.meta.folder || c.meta.game || "Unsorted") === folder).length}</small>
                    </button>
                  ))}
                </aside>
                <div className="clip-list">
                {visibleClips.map((c) => {
                  const tr = formatClipTimeRange(c.meta.created_at, c.meta.duration_seconds);
                  return (
                  <div key={c.meta.id} className="clip-row">
                    <div className="clip-info">
                      <strong>{c.meta.display_name || c.meta.game || c.meta.id}</strong>
                      <small className="clip-folder"><FolderTree size={11} /> {c.meta.folder || c.meta.game || "Unsorted"}</small>
                      <small style={{ color: "var(--cyan)", display: "block", marginTop: 2 }}>
                        {tr.dateLabel} · {tr.rangeLabel}
                      </small>
                      <small>
                        {c.meta.video_file} · {c.meta.width}×{c.meta.height}@{c.meta.fps} ·{" "}
                        {c.meta.duration_seconds.toFixed(1)}s · {fmtSize(c.meta.total_bytes)}
                      </small>
                      <div>
                        <span className="pill pill-cyan">{c.meta.codec.toUpperCase()}</span>
                        {c.meta.bookmarks.length > 0 && (
                          <span className="pill">{c.meta.bookmarks.length} bookmark(s)</span>
                        )}
                        {c.auto_tags.length > 0 && (
                          <span className="pill pill-amber">{c.auto_tags.length} alert(s)</span>
                        )}
                        {c.peak_vram_mb > 0 && (
                          <span className="pill">Peak VRAM {(c.peak_vram_mb / 1024).toFixed(1)} GB</span>
                        )}
                      </div>
                    </div>
                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap", justifyContent: "flex-end" }}>
                      <button className="btn btn-sm btn-primary" onClick={() => invoke("open_clip_file", { path: c.video_path })}>
                        <Play size={13} /> Play
                      </button>
                      <button className="btn btn-sm" onClick={() => openEditor(c)}>
                        <Scissors size={13} /> Edit
                      </button>
                      <button className="btn btn-sm" onClick={() => {
                        setRenamingClip(c);
                        setRenameName(c.meta.display_name || c.meta.game || c.meta.id);
                        setRenameFolder(c.meta.folder || c.meta.game || "Unsorted");
                      }}>
                        <Pencil size={13} /> Rename
                      </button>
                      {c.meta.telemetry_file && (
                        <button className="btn btn-sm" onClick={() => openTelemetry(c)}>
                          <Activity size={13} /> Stats
                        </button>
                      )}
                      <button className="btn btn-sm" onClick={() => invoke("open_folder", { path: c.dir })}>
                        <FolderOpen size={13} />
                      </button>
                      <button
                        className="btn btn-sm btn-danger"
                        onClick={async () => {
                          await invoke("delete_clip", { clipDir: c.dir });
                          showToast("Deleted clip");
                          refreshClips();
                        }}
                      >
                        <Trash2 size={13} />
                      </button>
                    </div>
                  </div>
                  );
                })}
                {visibleClips.length === 0 && <div className="card empty-state">No clips match this folder or search.</div>}
              </div>
              </div>
            )}
          </>
        )}

        {tab === "games" && (
          <>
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

            {games.length === 0 ? (
              <div className="card empty-state">
                Detecting installed games...
              </div>
            ) : (
              <div className="games-grid">
                {games.map((g) => (
                  <div key={g.id} className="game-card">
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
                          onChange={() => toggleGame(g.id)}
                        />
                      </div>
                    </div>
                  </div>
                ))}
              </div>
            )}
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
                  <strong>Replay Window (seconds)</strong>
                  <small>120s = 2 minutes rolling buffer on D:\</small>
                </div>
                <input
                  className="input"
                  type="number"
                  value={config.replay_buffer_seconds}
                  onChange={(e) =>
                    handleSaveConfig({
                      ...config,
                      replay_buffer_seconds: Math.max(10, Number(e.target.value) || 120),
                    })
                  }
                />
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
            <div className="field">
              <label>Folder / subfolder</label>
              <input className="input" placeholder="Game / Highlights" value={renameFolder} onChange={(e) => setRenameFolder(e.target.value)} />
              <small className="field-help">Use `/` to create nested library folders.</small>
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
