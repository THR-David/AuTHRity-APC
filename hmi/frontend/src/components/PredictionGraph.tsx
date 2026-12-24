import React, { useState, useMemo, useEffect, useRef } from 'react';
import {
  LineChart,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  ReferenceLine,
  ReferenceArea,
  ResponsiveContainer,
} from 'recharts';
import { useTagStore } from '../store/tagStore';

interface PredictionGraphProps {
  cvList: string[];
  mvList: string[];
  sampleTime?: number;
}

type HorizonViewMode = 'overlay' | 'distributed';

// Distinct 10-color palettes (indexed stably by cvList / mvList order so colors never jump on toggle)
const CV_COLORS = [
  '#38bdf8', // sky
  '#a78bfa', // violet
  '#f472b6', // pink
  '#34d399', // emerald
  '#fb7185', // rose
  '#60a5fa', // blue
  '#c084fc', // purple
  '#2dd4bf', // teal
  '#fbbf24', // amber
  '#818cf8', // indigo
];

const MV_COLORS = [
  '#f59e0b', // amber
  '#10b981', // emerald
  '#38bdf8', // sky
  '#a3e635', // lime
  '#f97316', // orange
  '#e879f9', // fuchsia
  '#22d3ee', // cyan
  '#facc15', // yellow
];

interface VarBand {
  lo: number;
  hi: number;
  lowLim?: number;
  highLim?: number;
  isSetpoint: boolean;
}

const getVariableBand = (tags: Record<string, any>, tag: string, values?: number[]): VarBand => {
  const low = tags[`${tag}:LowLimit`]?.value;
  const high = tags[`${tag}:HighLimit`]?.value;
  const ll = tags[`${tag}:LowLowLimit`]?.value;
  const hh = tags[`${tag}:HighHighLimit`]?.value;

  const hasLow = typeof low === 'number' && Number.isFinite(low);
  const hasHigh = typeof high === 'number' && Number.isFinite(high);
  const hasLL = typeof ll === 'number' && Number.isFinite(ll);
  const hasHH = typeof hh === 'number' && Number.isFinite(hh);

  if (hasLow && hasHigh) {
    if (high - low > 1e-6) {
      return { lo: low, hi: high, lowLim: low, highLim: high, isSetpoint: false };
    }
    // Setpoint CV (Low == High): center setpoint at 50% using [LowLow, HighHigh]
    if (hasLL && hasHH && hh - ll > 1e-6) {
      const half = Math.max(Math.abs(high - ll), Math.abs(hh - low), 1e-3);
      return { lo: low - half, hi: high + half, lowLim: low, highLim: high, isSetpoint: true };
    }
    const pad = Math.max(Math.abs(low) * 0.1, 1.0);
    return { lo: low - pad, hi: high + pad, lowLim: low, highLim: high, isSetpoint: true };
  }

  if (values && values.length > 0) {
    let min = Infinity;
    let max = -Infinity;
    for (const v of values) {
      if (Number.isFinite(v)) {
        if (v < min) min = v;
        if (v > max) max = v;
      }
    }
    if (min < Infinity && max > -Infinity) {
      const pad = max - min > 1e-6 ? (max - min) * 0.1 : 1.0;
      return { lo: min - pad, hi: max + pad, isSetpoint: false };
    }
  }

  return { lo: 0, hi: 100, isSetpoint: false };
};

const toBandPct = (val: number, band: VarBand): number => {
  const span = band.hi - band.lo;
  if (span <= 1e-9) return 50;
  return ((val - band.lo) / span) * 100;
};

const fmtBound = (v: number): string => {
  const av = Math.abs(v);
  if (av >= 100) return v.toFixed(0);
  if (av >= 10) return v.toFixed(1);
  return v.toFixed(2);
};

export const PredictionGraph: React.FC<PredictionGraphProps> = React.memo(({
  cvList,
  mvList,
  sampleTime = 20,
}) => {
  // Throttled Zustand subscription inside useEffect (max 2x/sec)
  const [throttledData, setThrottledData] = useState<Record<string, any>>(() => useTagStore.getState().tags);
  const lastUpdate = useRef(0);
  const pendingTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    setThrottledData(useTagStore.getState().tags);
    const unsub = useTagStore.subscribe(state => {
      const now = Date.now();
      const elapsed = now - lastUpdate.current;
      if (elapsed >= 500) {
        lastUpdate.current = now;
        if (pendingTimer.current) {
          clearTimeout(pendingTimer.current);
          pendingTimer.current = null;
        }
        setThrottledData(state.tags);
      } else if (!pendingTimer.current) {
        pendingTimer.current = setTimeout(() => {
          pendingTimer.current = null;
          lastUpdate.current = Date.now();
          setThrottledData(useTagStore.getState().tags);
        }, 500 - elapsed);
      }
    });
    return () => {
      unsub();
      if (pendingTimer.current) {
        clearTimeout(pendingTimer.current);
        pendingTimer.current = null;
      }
    };
  }, []);

  const data = throttledData;

  const [viewMode, setViewMode] = useState<HorizonViewMode>('overlay');
  const [selectedCVs, setSelectedCVs] = useState<Set<string>>(new Set());
  const [selectedMVs, setSelectedMVs] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (cvList.length === 0 && mvList.length === 0) return;
    setSelectedCVs(new Set(cvList.slice(0, 6)));
    setSelectedMVs(new Set(mvList));
  }, [cvList, mvList]);

  const toggleCV = (cv: string) => {
    setSelectedCVs(prev => {
      const next = new Set(prev);
      if (next.has(cv)) next.delete(cv);
      else next.add(cv);
      return next;
    });
  };

  const toggleMV = (mv: string) => {
    setSelectedMVs(prev => {
      const next = new Set(prev);
      if (next.has(mv)) next.delete(mv);
      else next.add(mv);
      return next;
    });
  };

  // Stable color maps by variable list order
  const cvColorMap = useMemo(() => {
    const m: Record<string, string> = {};
    cvList.forEach((cv, i) => {
      m[cv] = CV_COLORS[i % CV_COLORS.length];
    });
    return m;
  }, [cvList]);

  const mvColorMap = useMemo(() => {
    const m: Record<string, string> = {};
    mvList.forEach((mv, i) => {
      m[mv] = MV_COLORS[i % MV_COLORS.length];
    });
    return m;
  }, [mvList]);

  // Build normalized Overlay dataset (% of each variable's [Low, High] band) + raw values for tooltips
  const { overlayData, cvPctDomain, mvPctDomain, maxHorizonMin } = useMemo(() => {
    let maxLength = 0;
    cvList.forEach(cv => {
      if (!selectedCVs.has(cv)) return;
      const pred = data[`${cv}:Prediction`]?.value;
      if (Array.isArray(pred)) maxLength = Math.max(maxLength, pred.length);
    });
    mvList.forEach(mv => {
      if (!selectedMVs.has(mv)) return;
      const plan = data[`${mv}:FuturePlan`]?.value;
      if (Array.isArray(plan)) maxLength = Math.max(maxLength, plan.length);
    });

    if (maxLength === 0) {
      return {
        overlayData: [] as any[],
        cvPctDomain: [-15, 115] as [number, number],
        mvPctDomain: [-15, 115] as [number, number],
        maxHorizonMin: 0,
      };
    }

    const cvBands: Record<string, VarBand> = {};
    cvList.forEach(cv => {
      if (selectedCVs.has(cv)) {
        const pred = data[`${cv}:Prediction`]?.value;
        cvBands[cv] = getVariableBand(data, cv, Array.isArray(pred) ? pred : undefined);
      }
    });
    const mvBands: Record<string, VarBand> = {};
    mvList.forEach(mv => {
      if (selectedMVs.has(mv)) {
        const plan = data[`${mv}:FuturePlan`]?.value;
        mvBands[mv] = getVariableBand(data, mv, Array.isArray(plan) ? plan : undefined);
      }
    });

    // Downsample cleanly to <= 150 points for smooth live rendering even at P = 360
    const stride = Math.max(1, Math.floor(maxLength / 150));
    const indices: number[] = [];
    for (let i = 0; i < maxLength; i += stride) indices.push(i);
    if (indices[indices.length - 1] !== maxLength - 1) indices.push(maxLength - 1);

    let cvMinPct = -15;
    let cvMaxPct = 115;
    let mvMinPct = -15;
    let mvMaxPct = 115;

    const points = indices.map(i => {
      const point: Record<string, number> = {
        step: i,
        time: Number(((i * sampleTime) / 60).toFixed(2)),
      };

      cvList.forEach(cv => {
        if (!selectedCVs.has(cv)) return;
        const pred = data[`${cv}:Prediction`]?.value;
        if (Array.isArray(pred) && i < pred.length && typeof pred[i] === 'number' && Number.isFinite(pred[i])) {
          const raw = pred[i];
          const pct = toBandPct(raw, cvBands[cv]);
          point[`${cv}_pct`] = pct;
          point[`${cv}_raw`] = raw;
          if (pct < cvMinPct) cvMinPct = Math.max(-60, Math.floor(pct / 10) * 10 - 10);
          if (pct > cvMaxPct) cvMaxPct = Math.min(160, Math.ceil(pct / 10) * 10 + 10);
        }
      });

      mvList.forEach(mv => {
        if (!selectedMVs.has(mv)) return;
        const plan = data[`${mv}:FuturePlan`]?.value;
        if (Array.isArray(plan) && i < plan.length && typeof plan[i] === 'number' && Number.isFinite(plan[i])) {
          const raw = plan[i];
          const pct = toBandPct(raw, mvBands[mv]);
          point[`${mv}_pct`] = pct;
          point[`${mv}_raw`] = raw;
          if (pct < mvMinPct) mvMinPct = Math.max(-60, Math.floor(pct / 10) * 10 - 10);
          if (pct > mvMaxPct) mvMaxPct = Math.min(160, Math.ceil(pct / 10) * 10 + 10);
        }
      });

      return point;
    });

    const maxMin = ((maxLength - 1) * sampleTime) / 60;
    return {
      overlayData: points,
      cvPctDomain: [cvMinPct, cvMaxPct] as [number, number],
      mvPctDomain: [mvMinPct, mvMaxPct] as [number, number],
      maxHorizonMin: maxMin,
    };
  }, [cvList, mvList, selectedCVs, selectedMVs, data, sampleTime]);

  const activeCvs = useMemo(() => cvList.filter(cv => selectedCVs.has(cv)), [cvList, selectedCVs]);
  const activeMvs = useMemo(() => mvList.filter(mv => selectedMVs.has(mv)), [mvList, selectedMVs]);

  // Custom tooltip displaying REAL engineering units + % of operating band
  const renderOverlayTooltip = (kind: 'CV' | 'MV') => (props: any) => {
    const { active, payload, label } = props;
    if (!active || !payload || payload.length === 0) return null;
    const row = payload[0]?.payload;
    if (!row) return null;

    return (
      <div className="bg-[#1b222c]/95 border border-slate-600 rounded-md px-2.5 py-2 shadow-xl text-[11px]">
        <div className="font-mono text-slate-400 border-b border-slate-700/80 pb-1 mb-1">
          t = {Number(label).toFixed(1)} min · {kind === 'CV' ? 'Outcomes' : 'Actions'}
        </div>
        <div className="space-y-0.5">
          {payload.map((entry: any) => {
            const tag = String(entry.name);
            const raw = row[`${tag}_raw`];
            const pct = entry.value;
            return (
              <div key={tag} className="flex items-center justify-between gap-4 font-mono">
                <span className="flex items-center gap-1.5">
                  <span
                    className="inline-block w-2 h-2 rounded-full"
                    style={{ backgroundColor: entry.color }}
                  />
                  <span className="text-slate-200">{tag}</span>
                </span>
                <span className="text-slate-100 font-semibold">
                  {typeof raw === 'number' ? raw.toFixed(2) : '--'}{' '}
                  <span className="text-slate-400 font-normal">
                    ({typeof pct === 'number' ? `${pct.toFixed(0)}%` : '--'})
                  </span>
                </span>
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  // Dedicated per-variable card in native engineering units with locked [Low, High] Y-axis (Model Studio Horizon Trend Wall style)
  const renderDistributedCard = (tag: string, kind: 'CV' | 'MV') => {
    const values: number[] = Array.isArray(data[`${tag}:${kind === 'CV' ? 'Prediction' : 'FuturePlan'}`]?.value)
      ? data[`${tag}:${kind === 'CV' ? 'Prediction' : 'FuturePlan'}`].value
      : [];
    const band = getVariableBand(data, tag, values);
    const nowVal = data[`${tag}:${kind === 'CV' ? 'PV' : 'SP'}`]?.value;
    const ssVal = data[`${tag}:SteadyState`]?.value;
    const color = kind === 'CV' ? cvColorMap[tag] : mvColorMap[tag];

    // Lock Y-axis to [band.lo - 15%, band.hi + 15%]; only expand if actual trajectory exceeds it
    const span = Math.max(band.hi - band.lo, 1e-4);
    let yMin = band.lo - span * 0.15;
    let yMax = band.hi + span * 0.15;
    for (const v of values) {
      if (Number.isFinite(v)) {
        if (v < yMin) yMin = v - span * 0.05;
        if (v > yMax) yMax = v + span * 0.05;
      }
    }
    const ySpan = Math.max(yMax - yMin, 1e-6);

    const W = 280;
    const H = 104;
    const yToSvg = (v: number) => H - ((v - yMin) / ySpan) * H;

    const n = values.length;
    const stride = Math.max(1, Math.floor(n / 120));
    const pts: string[] = [];
    if (n > 0) {
      for (let k = 0; k < n; k += stride) {
        const x = n > 1 ? (k / (n - 1)) * W : W * 0.5;
        const y = yToSvg(values[k]);
        if (kind === 'MV' && k > 0) {
          // Step-after look for MV control moves
          const prevY = yToSvg(values[Math.max(0, k - stride)]);
          pts.push(`${x.toFixed(1)},${prevY.toFixed(1)}`);
        }
        pts.push(`${x.toFixed(1)},${y.toFixed(1)}`);
      }
      if ((n - 1) % stride !== 0) {
        pts.push(`${W.toFixed(1)},${yToSvg(values[n - 1]).toFixed(1)}`);
      }
    }

    const lowY = band.lowLim !== undefined ? yToSvg(band.lowLim) : null;
    const highY = band.highLim !== undefined ? yToSvg(band.highLim) : null;
    const ssY = typeof ssVal === 'number' && Number.isFinite(ssVal) ? yToSvg(ssVal) : null;
    const endMin = n > 1 ? (((n - 1) * sampleTime) / 60).toFixed(0) : '0';

    return (
      <div
        key={`${kind}-${tag}`}
        className="rounded-md bg-[#161c24] border border-slate-700/80 overflow-hidden flex flex-col"
      >
        {/* Card header */}
        <div className="px-2.5 py-1.5 bg-[#1b222c] border-b border-slate-800 flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 min-w-0">
            <span className="w-2 h-2 rounded-full shrink-0" style={{ backgroundColor: color }} />
            <span className="font-mono text-[11px] font-bold text-slate-100 truncate">{tag}</span>
          </div>
          <div className="font-mono text-[10px] text-slate-400 shrink-0">
            <span>{typeof nowVal === 'number' ? nowVal.toFixed(2) : '--'}</span>
            <span className="text-slate-600 mx-1">→</span>
            <span className="text-slate-200 font-semibold">
              {typeof ssVal === 'number' ? ssVal.toFixed(2) : '--'}
            </span>
          </div>
        </div>

        {/* SVG Plot */}
        <div className="relative h-[104px] w-full bg-[#131820]">
          <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="absolute inset-0 w-full h-full">
            {/* Feasible band shading between Low and High */}
            {lowY !== null && highY !== null && !band.isSetpoint && (
              <rect
                x={0}
                y={Math.min(highY, lowY)}
                width={W}
                height={Math.abs(lowY - highY)}
                fill="#10b981"
                opacity="0.06"
              />
            )}

            {/* Subtle quarter-time grid */}
            <line x1={W * 0.25} y1={0} x2={W * 0.25} y2={H} stroke="#232d3d" strokeWidth="1" />
            <line x1={W * 0.5} y1={0} x2={W * 0.5} y2={H} stroke="#232d3d" strokeWidth="1" />
            <line x1={W * 0.75} y1={0} x2={W * 0.75} y2={H} stroke="#232d3d" strokeWidth="1" />

            {/* High / Low limit lines */}
            {highY !== null && (
              <line
                x1={0}
                y1={highY}
                x2={W}
                y2={highY}
                stroke={band.isSetpoint ? '#34d399' : '#f43f5e'}
                strokeWidth="1"
                strokeDasharray="4 3"
                opacity="0.7"
              />
            )}
            {lowY !== null && !band.isSetpoint && (
              <line
                x1={0}
                y1={lowY}
                x2={W}
                y2={lowY}
                stroke="#f43f5e"
                strokeWidth="1"
                strokeDasharray="4 3"
                opacity="0.7"
              />
            )}

            {/* Dotted steady-state target line */}
            {ssY !== null && ssY >= 0 && ssY <= H && (
              <line
                x1={0}
                y1={ssY}
                x2={W}
                y2={ssY}
                stroke={color}
                strokeWidth="1"
                strokeDasharray="2 3"
                opacity="0.55"
              />
            )}

            {/* Prediction / Future Plan curve */}
            {pts.length > 0 && (
              <polyline
                fill="none"
                stroke={color}
                strokeWidth="2"
                strokeLinejoin="round"
                strokeLinecap="round"
                points={pts.join(' ')}
              />
            )}
          </svg>

          {/* Inline Y bounds (Model Studio style) */}
          <span className="absolute top-[2px] left-[4px] px-1 rounded-[2px] bg-[#131820]/85 font-mono text-[9px] text-slate-400 pointer-events-none">
            {fmtBound(yMax)}
          </span>
          <span className="absolute bottom-[2px] left-[4px] px-1 rounded-[2px] bg-[#131820]/85 font-mono text-[9px] text-slate-400 pointer-events-none">
            {fmtBound(yMin)}
          </span>
          <span className="absolute bottom-[2px] right-[4px] px-1 rounded-[2px] bg-[#131820]/85 font-mono text-[9px] text-slate-500 pointer-events-none">
            {endMin}m
          </span>
        </div>
      </div>
    );
  };

  return (
    <div className="bg-[#161c24] rounded-xl border border-slate-700/80 overflow-hidden shadow-lg">
      {/* HEADER WITH OVERLAY / DISTRIBUTED MODE TOGGLE (MATCHING MODEL STUDIO) */}
      <div className="bg-[#1b222c] px-4 py-2 border-b border-slate-700/80 flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <div className="w-1 h-4 bg-sky-400 rounded-full" />
          <h3 className="font-extrabold text-slate-100 text-xs uppercase tracking-wider">
            Prediction & Control Horizon
          </h3>
          {maxHorizonMin > 0 && (
            <span className="font-mono text-[10px] text-slate-400">
              0 – {Math.round(maxHorizonMin)} min
            </span>
          )}
        </div>

        <div className="flex items-center gap-3">
          {viewMode === 'overlay' && (
            <span className="text-[10px] text-slate-400 hidden sm:inline">
              Normalized to <span className="font-mono text-slate-200">[Low = 0%, High = 100%]</span> · Hover for EU
            </span>
          )}
          <div className="inline-flex rounded-md bg-[#11161d] border border-slate-700 p-0.5">
            <button
              type="button"
              onClick={() => setViewMode('overlay')}
              className={`px-2.5 py-1 rounded text-[11px] font-bold transition-colors ${
                viewMode === 'overlay'
                  ? 'bg-indigo-600 text-white shadow'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
              title="All selected variables on a locked 0%–100% [Low, High] operating-band scale"
            >
              Overlay (% Band)
            </button>
            <button
              type="button"
              onClick={() => setViewMode('distributed')}
              className={`px-2.5 py-1 rounded text-[11px] font-bold transition-colors ${
                viewMode === 'distributed'
                  ? 'bg-indigo-600 text-white shadow'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
              title="Dedicated per-variable trend wall in native engineering units with locked [Low, High] limits"
            >
              Distributed (EU)
            </button>
          </div>
        </div>
      </div>

      <div className="p-4 flex flex-col gap-4">
        {/* VARIABLE SELECTION BAR */}
        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          {/* CVs */}
          <div>
            <div className="flex items-center justify-between mb-1.5">
              <p className="text-[10px] uppercase font-bold tracking-wider text-sky-400">
                Controlled Variables ({selectedCVs.size}/{cvList.length})
              </p>
              <div className="flex items-center gap-2 text-[10px]">
                <button
                  type="button"
                  onClick={() => setSelectedCVs(new Set(cvList))}
                  className="text-slate-400 hover:text-slate-200"
                >
                  All
                </button>
                <span className="text-slate-700">·</span>
                <button
                  type="button"
                  onClick={() => setSelectedCVs(new Set())}
                  className="text-slate-400 hover:text-slate-200"
                >
                  None
                </button>
              </div>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {cvList.map(cv => {
                const active = selectedCVs.has(cv);
                const col = cvColorMap[cv];
                return (
                  <button
                    key={cv}
                    type="button"
                    onClick={() => toggleCV(cv)}
                    className={`px-2 py-0.5 text-[11px] font-mono rounded border transition-all flex items-center gap-1.5 ${
                      active
                        ? 'bg-[#1e2736] text-slate-100 border-slate-500'
                        : 'bg-[#12171f] text-slate-500 border-slate-800 hover:text-slate-300'
                    }`}
                  >
                    <span
                      className="w-2 h-2 rounded-full"
                      style={{ backgroundColor: col, opacity: active ? 1 : 0.3 }}
                    />
                    {cv}
                  </button>
                );
              })}
            </div>
          </div>

          {/* MVs */}
          <div>
            <div className="flex items-center justify-between mb-1.5">
              <p className="text-[10px] uppercase font-bold tracking-wider text-amber-400">
                Manipulated Variables ({selectedMVs.size}/{mvList.length})
              </p>
              <div className="flex items-center gap-2 text-[10px]">
                <button
                  type="button"
                  onClick={() => setSelectedMVs(new Set(mvList))}
                  className="text-slate-400 hover:text-slate-200"
                >
                  All
                </button>
                <span className="text-slate-700">·</span>
                <button
                  type="button"
                  onClick={() => setSelectedMVs(new Set())}
                  className="text-slate-400 hover:text-slate-200"
                >
                  None
                </button>
              </div>
            </div>
            <div className="flex flex-wrap gap-1.5">
              {mvList.map(mv => {
                const active = selectedMVs.has(mv);
                const col = mvColorMap[mv];
                return (
                  <button
                    key={mv}
                    type="button"
                    onClick={() => toggleMV(mv)}
                    className={`px-2 py-0.5 text-[11px] font-mono rounded border transition-all flex items-center gap-1.5 ${
                      active
                        ? 'bg-[#1e2736] text-slate-100 border-slate-500'
                        : 'bg-[#12171f] text-slate-500 border-slate-800 hover:text-slate-300'
                    }`}
                  >
                    <span
                      className="w-2 h-2 rounded-full"
                      style={{ backgroundColor: col, opacity: active ? 1 : 0.3 }}
                    />
                    {mv}
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        {/* CONTENT AREA */}
        {overlayData.length === 0 ? (
          <div className="h-56 flex items-center justify-center text-slate-500 text-sm bg-[#12171f] rounded-lg border border-slate-800">
            No prediction data available. Switch to Open Loop or Closed Loop mode to see predictions.
          </div>
        ) : viewMode === 'overlay' ? (
          <div className="flex flex-col h-[500px] bg-[#12171f] rounded-lg border border-slate-800 p-2">
            {/* CV OVERLAY CHART (TOP 58%) */}
            <div className="h-[58%] w-full relative">
              <div className="absolute top-1.5 right-3 z-10 text-[10px] font-bold text-sky-400/70 uppercase pointer-events-none">
                CV Outcomes (% of [Low, High])
              </div>
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={overlayData} syncId="horizonSync" margin={{ top: 10, right: 16, bottom: 4, left: 4 }}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#222d3d" />
                  <ReferenceArea y1={0} y2={100} fill="#10b981" fillOpacity={0.04} />
                  <ReferenceLine
                    y={100}
                    stroke="#f43f5e"
                    strokeDasharray="4 3"
                    strokeOpacity={0.7}
                    label={{ value: 'High (100%)', position: 'insideTopRight', fill: '#fb7185', fontSize: 10 }}
                  />
                  <ReferenceLine y={50} stroke="#475569" strokeDasharray="2 4" strokeOpacity={0.6} />
                  <ReferenceLine
                    y={0}
                    stroke="#f43f5e"
                    strokeDasharray="4 3"
                    strokeOpacity={0.7}
                    label={{ value: 'Low (0%)', position: 'insideBottomRight', fill: '#fb7185', fontSize: 10 }}
                  />
                  <XAxis dataKey="time" hide={true} type="number" domain={['dataMin', 'dataMax']} />
                  <YAxis
                    stroke="#64748b"
                    tick={{ fontSize: 10, fill: '#94a3b8' }}
                    domain={cvPctDomain}
                    ticks={[0, 25, 50, 75, 100]}
                    tickFormatter={v => `${v}%`}
                    width={46}
                  />
                  <Tooltip content={renderOverlayTooltip('CV')} />
                  {activeCvs.map(cv => (
                    <Line
                      key={`${cv}_pct`}
                      type="monotone"
                      dataKey={`${cv}_pct`}
                      stroke={cvColorMap[cv]}
                      strokeWidth={2}
                      dot={false}
                      name={cv}
                      isAnimationActive={false}
                    />
                  ))}
                </LineChart>
              </ResponsiveContainer>
            </div>

            {/* MV OVERLAY CHART (BOTTOM 42%) */}
            <div className="h-[42%] w-full relative border-t border-slate-800/80 pt-1">
              <div className="absolute top-2 right-3 z-10 text-[10px] font-bold text-amber-400/70 uppercase pointer-events-none">
                MV Actions (% of [Low, High])
              </div>
              <ResponsiveContainer width="100%" height="100%">
                <LineChart data={overlayData} syncId="horizonSync" margin={{ top: 10, right: 16, bottom: 16, left: 4 }}>
                  <CartesianGrid strokeDasharray="3 3" stroke="#222d3d" />
                  <ReferenceArea y1={0} y2={100} fill="#f59e0b" fillOpacity={0.035} />
                  <ReferenceLine y={100} stroke="#f59e0b" strokeDasharray="4 3" strokeOpacity={0.6} />
                  <ReferenceLine y={50} stroke="#475569" strokeDasharray="2 4" strokeOpacity={0.6} />
                  <ReferenceLine y={0} stroke="#f59e0b" strokeDasharray="4 3" strokeOpacity={0.6} />
                  <XAxis
                    dataKey="time"
                    stroke="#64748b"
                    tick={{ fontSize: 10, fill: '#94a3b8' }}
                    type="number"
                    domain={['dataMin', 'dataMax']}
                    tickFormatter={v => `${Math.round(v)}m`}
                    label={{ value: 'Prediction Horizon (Minutes)', position: 'insideBottom', offset: -10, fill: '#64748b', fontSize: 10 }}
                  />
                  <YAxis
                    stroke="#64748b"
                    tick={{ fontSize: 10, fill: '#94a3b8' }}
                    domain={mvPctDomain}
                    ticks={[0, 25, 50, 75, 100]}
                    tickFormatter={v => `${v}%`}
                    width={46}
                  />
                  <Tooltip content={renderOverlayTooltip('MV')} />
                  {activeMvs.map(mv => (
                    <Line
                      key={`${mv}_pct`}
                      type="stepAfter"
                      dataKey={`${mv}_pct`}
                      stroke={mvColorMap[mv]}
                      strokeWidth={2}
                      dot={false}
                      name={mv}
                      isAnimationActive={false}
                    />
                  ))}
                </LineChart>
              </ResponsiveContainer>
            </div>
          </div>
        ) : (
          /* DISTRIBUTED (EU) HORIZON TREND WALL */
          <div className="space-y-4">
            {activeCvs.length > 0 && (
              <div>
                <div className="text-[10px] font-bold uppercase tracking-wider text-sky-400 mb-2">
                  CV Predictions (Native EU · Locked [Low, High] Scale)
                </div>
                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2.5">
                  {activeCvs.map(cv => renderDistributedCard(cv, 'CV'))}
                </div>
              </div>
            )}

            {activeMvs.length > 0 && (
              <div>
                <div className="text-[10px] font-bold uppercase tracking-wider text-amber-400 mb-2">
                  MV Future Plans (Native EU · Locked [Low, High] Scale)
                </div>
                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2.5">
                  {activeMvs.map(mv => renderDistributedCard(mv, 'MV'))}
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
});
