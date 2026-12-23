import React, { useMemo, useState } from "react";
import { X, Scissors } from "lucide-react";
import type { ClipEntry, TelemetrySample } from "./types";

interface TelemetryModalProps {
  clip: ClipEntry;
  samples: TelemetrySample[];
  onClose: () => void;
  onJumpToEdit: (offsetSeconds: number) => void;
}

export function formatClipTimeRange(createdAtIso: string, durationSec: number): {
  dateLabel: string;
  rangeLabel: string;
  startMs: number;
  endMs: number;
} {
  const end = new Date(createdAtIso);
  const start = new Date(end.getTime() - durationSec * 1000);
  const dateLabel = start.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
  const fmtClock = (d: Date) =>
    d.toLocaleTimeString(undefined, {
      hour: "numeric",
      minute: "2-digit",
      second: "2-digit",
    });
  return {
    dateLabel,
    rangeLabel: `${fmtClock(start)} – ${fmtClock(end)}`,
    startMs: start.getTime(),
    endMs: end.getTime(),
  };
}

function fmtOffset(sec: number): string {
  const s = Math.max(0, Math.round(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${m}:${r.toString().padStart(2, "0")}`;
}

function fmtRealTime(startMs: number, offsetSec: number): string {
  return new Date(startMs + offsetSec * 1000).toLocaleTimeString(undefined, {
    hour: "numeric",
    minute: "2-digit",
    second: "2-digit",
  });
}

interface ChartConfig {
  key: "vram" | "temp" | "encode" | "frame";
  title: string;
  unit: string;
  color: string;
  threshold?: { value: number; label: string; color: string };
  yMinFixed?: number;
  yMaxFixed?: number;
  getValue: (s: TelemetrySample) => number;
}

export default function TelemetryModal({
  clip,
  samples,
  onClose,
  onJumpToEdit,
}: TelemetryModalProps) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);

  const timeRange = useMemo(
    () => formatClipTimeRange(clip.meta.created_at, clip.meta.duration_seconds),
    [clip.meta.created_at, clip.meta.duration_seconds]
  );

  const charts: ChartConfig[] = useMemo(
    () => [
      {
        key: "vram",
        title: "VRAM Usage",
        unit: "GB",
        color: "#2ee6d6",
        threshold: { value: 9.5, label: "9.5 GB warn", color: "#f5b942" },
        yMinFixed: 0,
        yMaxFixed: Math.max(10, Math.ceil((samples[0]?.vram_total_mb || 10240) / 1024)),
        getValue: (s) => s.vram_used_mb / 1024,
      },
      {
        key: "temp",
        title: "GPU Temperature",
        unit: "°C",
        color: "#ff5c76",
        threshold: { value: 83, label: "83°C throttle", color: "#ff5c76" },
        getValue: (s) => s.gpu_temp_c,
      },
      {
        key: "encode",
        title: "Encoder Latency",
        unit: "ms",
        color: "#7c72ff",
        yMinFixed: 0,
        getValue: (s) => s.encode_latency_ms,
      },
      ...(samples.some((sample) => sample.game_frame_time_ms != null)
        ? [{
            key: "frame" as const,
            title: "Game Frame Time",
            unit: "ms",
            color: "#f5b942",
            threshold: { value: 50, label: "50 ms frame spike", color: "#ff5c76" },
            yMinFixed: 0,
            getValue: (sample: TelemetrySample) => sample.game_frame_time_ms ?? 0,
          }]
        : []),
    ],
    [samples]
  );

  const avgTemp =
    samples.length > 0
      ? samples.reduce((acc, s) => acc + s.gpu_temp_c, 0) / samples.length
      : 0;

  const activeSample = hoverIdx !== null ? samples[hoverIdx] : null;

  // Chart geometry
  const W = 640;
  const H = 112;
  const PAD_L = 46;
  const PAD_R = 14;
  const PAD_T = 12;
  const PAD_B = 26;
  const PLOT_W = W - PAD_L - PAD_R;
  const PLOT_H = H - PAD_T - PAD_B;

  const handleMouseMove = (e: React.MouseEvent<SVGSVGElement>) => {
    if (samples.length < 2) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const xSvg = ((e.clientX - rect.left) / rect.width) * W;
    const ratio = Math.max(0, Math.min(1, (xSvg - PAD_L) / PLOT_W));
    const idx = Math.round(ratio * (samples.length - 1));
    setHoverIdx(idx);
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal"
        style={{ maxWidth: 740, maxHeight: "90vh", overflowY: "auto" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <div>
            <h2>Clip Telemetry</h2>
            <div style={{ fontSize: 12.5, color: "var(--text-muted)", marginTop: 2 }}>
              <strong>{clip.meta.game || clip.meta.id}</strong> · {timeRange.dateLabel} ·{" "}
              {timeRange.rangeLabel}
            </div>
          </div>
          <button className="btn btn-sm" onClick={onClose}>
            <X size={14} />
          </button>
        </div>

        {/* Summary KPI Strip */}
        <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 8 }}>
          <div className="telemetry-kpi">
            <small>Peak VRAM</small>
            <strong style={{ color: "var(--cyan)" }}>
              {(clip.peak_vram_mb / 1024).toFixed(2)} GB
            </strong>
          </div>
          <div className="telemetry-kpi">
            <small>Avg / Peak Temp</small>
            <strong style={{ color: "#ff8ba0" }}>
              {avgTemp.toFixed(0)}° / {clip.peak_gpu_temp_c.toFixed(0)}°C
            </strong>
          </div>
          <div className="telemetry-kpi">
            <small>Peak Encoder Latency</small>
            <strong style={{ color: "#a59eff" }}>
              {clip.peak_encode_latency_ms.toFixed(1)} ms
            </strong>
          </div>
          <div className="telemetry-kpi">
            <small>Detected Alerts</small>
            <strong style={{ color: clip.auto_tags.length > 0 ? "var(--amber)" : "var(--text)" }}>
              {clip.auto_tags.length}
            </strong>
          </div>
        </div>

        {/* Live synchronized hover readout */}
        <div className="telemetry-readout">
          {activeSample ? (
            <>
              <span style={{ color: "var(--text)", fontWeight: 600 }}>
                {fmtOffset(activeSample.offset_seconds)}
              </span>
              <span>({fmtRealTime(timeRange.startMs, activeSample.offset_seconds)})</span>
              <span style={{ color: "var(--cyan)" }}>
                VRAM {(activeSample.vram_used_mb / 1024).toFixed(2)} GB
              </span>
              <span style={{ color: "#ff8ba0" }}>
                Temp {activeSample.gpu_temp_c.toFixed(0)}°C
              </span>
              <span style={{ color: "#a59eff" }}>
                Encode {activeSample.encode_latency_ms.toFixed(1)} ms
              </span>
              {activeSample.game_frame_time_ms != null && (
                <span style={{ color: "#f5b942" }}>
                  Frame {activeSample.game_frame_time_ms.toFixed(1)} ms
                </span>
              )}
              <span>GPU {activeSample.gpu_util_pct.toFixed(0)}%</span>
              <span>CPU {activeSample.cpu_pct.toFixed(0)}%</span>
            </>
          ) : (
            <span>Hover over any graph to inspect exact timestamps &amp; values · Click to jump into Editor</span>
          )}
        </div>

        {samples.length < 2 ? (
          <div className="empty-state" style={{ padding: 24 }}>
            Not enough telemetry samples recorded for this clip.
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {charts.map((c) => {
              const vals = samples.map(c.getValue);
              const rawMin = Math.min(...vals);
              const rawMax = Math.max(...vals);
              const yMin = c.yMinFixed !== undefined ? c.yMinFixed : Math.floor(rawMin - 3);
              const yMaxBase =
                c.yMaxFixed !== undefined
                  ? c.yMaxFixed
                  : Math.ceil(Math.max(rawMax + 4, c.threshold ? c.threshold.value + 4 : rawMax + 4));
              const yMax = Math.max(yMin + 1, yMaxBase);

              const xAt = (i: number) => PAD_L + (i / (samples.length - 1)) * PLOT_W;
              const yAt = (v: number) =>
                PAD_T + PLOT_H - ((v - yMin) / (yMax - yMin)) * PLOT_H;

              const pathD = vals
                .map((v, i) => `${i === 0 ? "M" : "L"}${xAt(i).toFixed(1)},${yAt(v).toFixed(1)}`)
                .join(" ");

              const areaD = `${pathD} L${xAt(samples.length - 1).toFixed(1)},${(PAD_T + PLOT_H).toFixed(1)} L${PAD_L.toFixed(1)},${(PAD_T + PLOT_H).toFixed(1)} Z`;

              const yTicks = [yMin, (yMin + yMax) / 2, yMax];
              const xTickIndices = [0, 0.25, 0.5, 0.75, 1].map((p) =>
                Math.round(p * (samples.length - 1))
              );

              const threshY =
                c.threshold && c.threshold.value >= yMin && c.threshold.value <= yMax
                  ? yAt(c.threshold.value)
                  : null;

              const hx = hoverIdx !== null ? xAt(hoverIdx) : null;
              const hy = hoverIdx !== null ? yAt(vals[hoverIdx]) : null;

              return (
                <div key={c.key} className="telemetry-chart-card">
                  <div style={{ display: "flex", justifyContent: "space-between", fontSize: 12, marginBottom: 4 }}>
                    <span style={{ color: c.color, fontWeight: 600 }}>
                      {c.title} ({c.unit})
                    </span>
                    <span style={{ color: "var(--text-muted)" }}>
                      Min {rawMin.toFixed(c.unit === "°C" ? 0 : 1)} · Max{" "}
                      {rawMax.toFixed(c.unit === "°C" ? 0 : 1)} {c.unit}
                    </span>
                  </div>
                  <svg
                    viewBox={`0 0 ${W} ${H}`}
                    style={{ width: "100%", height: "auto", cursor: "crosshair", display: "block" }}
                    onMouseMove={handleMouseMove}
                    onMouseLeave={() => setHoverIdx(null)}
                    onClick={() => {
                      if (hoverIdx !== null) {
                        onJumpToEdit(samples[hoverIdx].offset_seconds);
                      }
                    }}
                  >
                    {/* Horizontal grid lines + Y-axis labels */}
                    {yTicks.map((tv, i) => {
                      const yy = yAt(tv);
                      return (
                        <g key={i}>
                          <line
                            x1={PAD_L}
                            y1={yy}
                            x2={PAD_L + PLOT_W}
                            y2={yy}
                            stroke="rgba(255,255,255,0.08)"
                            strokeWidth="1"
                          />
                          <text
                            x={PAD_L - 6}
                            y={yy + 3.5}
                            textAnchor="end"
                            fill="#8b95a9"
                            fontSize="9.5"
                            fontFamily="ui-monospace, Consolas, monospace"
                          >
                            {tv.toFixed(c.unit === "°C" || tv >= 10 ? 0 : 1)}
                          </text>
                        </g>
                      );
                    })}

                    {/* Threshold warning line */}
                    {threshY !== null && c.threshold && (
                      <g>
                        <line
                          x1={PAD_L}
                          y1={threshY}
                          x2={PAD_L + PLOT_W}
                          y2={threshY}
                          stroke={c.threshold.color}
                          strokeWidth="1"
                          strokeDasharray="4 4"
                          opacity="0.7"
                        />
                        <text
                          x={PAD_L + PLOT_W - 4}
                          y={threshY - 3}
                          textAnchor="end"
                          fill={c.threshold.color}
                          fontSize="9"
                        >
                          {c.threshold.label}
                        </text>
                      </g>
                    )}

                    {/* Area + Line */}
                    <path d={areaD} fill={c.color} opacity="0.1" />
                    <path
                      d={pathD}
                      fill="none"
                      stroke={c.color}
                      strokeWidth="2"
                      strokeLinejoin="round"
                      strokeLinecap="round"
                    />

                    {/* X-axis video offset + real-world clock timestamps */}
                    {xTickIndices.map((idx, i) => {
                      const xx = xAt(idx);
                      const off = samples[idx].offset_seconds;
                      return (
                        <text
                          key={i}
                          x={xx}
                          y={H - 6}
                          textAnchor={i === 0 ? "start" : i === 4 ? "end" : "middle"}
                          fill="#8b95a9"
                          fontSize="9.2"
                          fontFamily="ui-monospace, Consolas, monospace"
                        >
                          {fmtOffset(off)}
                        </text>
                      );
                    })}

                    {/* Synchronized hover crosshair */}
                    {hx !== null && hy !== null && (
                      <g pointerEvents="none">
                        <line
                          x1={hx}
                          y1={PAD_T}
                          x2={hx}
                          y2={PAD_T + PLOT_H}
                          stroke="rgba(255,255,255,0.45)"
                          strokeWidth="1"
                          strokeDasharray="3 3"
                        />
                        <circle cx={hx} cy={hy} r="4" fill={c.color} stroke="#0b0d12" strokeWidth="1.5" />
                      </g>
                    )}
                  </svg>
                </div>
              );
            })}
          </div>
        )}

        {/* Clickable alert list */}
        {clip.auto_tags.length > 0 && (
          <div>
            <div style={{ fontSize: 12, color: "var(--text-muted)", marginBottom: 6 }}>
              Jump directly to detected spike:
            </div>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              {clip.auto_tags.map((t, idx) => (
                <button
                  key={idx}
                  className="btn btn-sm"
                  style={{
                    background: "rgba(245, 185, 66, 0.12)",
                    borderColor: "rgba(245, 185, 66, 0.35)",
                    color: "#fde3a4",
                  }}
                  onClick={() => onJumpToEdit(t.offset_seconds)}
                >
                  <Scissors size={11} /> {fmtOffset(t.offset_seconds)} ({fmtRealTime(timeRange.startMs, t.offset_seconds)}) · {t.note}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
