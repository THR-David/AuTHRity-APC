import React, { useState, useEffect, useMemo } from 'react';
import {
  LineChart,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  ReferenceLine,
  ResponsiveContainer,
} from 'recharts';

interface ModelMetadata {
  name: string;
  description?: string;
  version?: string;
  model_type?: string;
}

interface ModelTuning {
  prediction_horizon: number;
  control_horizon: number;
  sample_time: number;
  solver_tolerance?: number;
  max_iterations?: number;
}

interface CVModel {
  name: string;
  description?: string;
  units?: string;
  rank?: number;
  rank_low?: number;
  is_integrating?: boolean;
  limits?: {
    low_low?: number;
    low?: number;
    high?: number;
    high_high?: number;
  };
}

interface MVModel {
  name: string;
  description?: string;
  units?: string;
  weight_r?: number;
  max_move?: number;
  limits?: {
    low_low?: number;
    low?: number;
    high?: number;
    high_high?: number;
  };
}

interface DVModel {
  name: string;
  description?: string;
  units?: string;
}

interface PhysicsData {
  step_coefficients?: number[][][]; // CV x MV x time_steps
  dv_coefficients?: number[][][];   // CV x DV x time_steps
}

interface PhysicsModel {
  metadata: ModelMetadata;
  tuning: ModelTuning;
  variables: {
    cvs: CVModel[];
    mvs: MVModel[];
    dvs?: DVModel[];
  };
  physics?: PhysicsData;
}

interface SelectedCell {
  cvIdx: number;
  inputIdx: number;
  inputType: 'MV' | 'DV';
  cvName: string;
  cvUnits: string;
  inputName: string;
  inputUnits: string;
  isIntegrating: boolean;
  steadyGain: number;
  rampSlopePerMin: number;
  chartData: Array<{ timeMin: number; gain: number }>;
}

interface ModelsTabProps {
  controllerId: string;
}

const formatBound = (v: number): string => {
  const av = Math.abs(v);
  let s: string;
  if (av >= 100) s = v.toFixed(0);
  else if (av >= 10) s = v.toFixed(1);
  else if (av >= 0.1) s = v.toFixed(2);
  else s = v.toFixed(3);
  return s.includes('.') ? s.replace(/\.?0+$/, '') : s;
};

const formatGainLabel = (val: number, isIntegrating: boolean): string => {
  if (isIntegrating) {
    return `${val >= 0 ? '+' : ''}${val.toFixed(4)}/m`;
  }
  const av = Math.abs(val);
  const digits = av >= 10 ? 2 : 3;
  return `${val >= 0 ? '+' : ''}${val.toFixed(digits)}`;
};

const formatCvRankSubtitle = (cv: CVModel): string => {
  const rkHi = cv.rank ?? 1;
  const rkLo = cv.rank_low ?? rkHi;
  const hiOff = rkHi >= 9999;
  const loOff = rkLo >= 9999;
  let rkStr: string;
  if (hiOff && loOff) rkStr = 'Indication';
  else if (rkHi === rkLo) rkStr = `Rank ${rkHi}`;
  else rkStr = `R:${hiOff ? 'off' : rkHi}/${loOff ? 'off' : rkLo}`;
  return cv.units ? `${rkStr} · ${cv.units}` : rkStr;
};

const curveStrokeColor = (val: number, isIntegrating: boolean): string => {
  const eps = isIntegrating ? 1e-5 : 1e-6;
  if (val > eps) return '#a3be8c'; // Nordic sage green (matches Model Studio)
  if (val < -eps) return '#d06670'; // Nordic coral red (matches Model Studio)
  return '#7dd3fc'; // Subtle sky cyan for near-zero / biphasic
};

export const ModelsTab: React.FC<ModelsTabProps> = ({ controllerId }) => {
  const [model, setModel] = useState<PhysicsModel | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selectedCell, setSelectedCell] = useState<SelectedCell | null>(null);
  const [sharedColumnY, setSharedColumnY] = useState(true);
  const [hideDvs, setHideDvs] = useState(false);
  const [searchTerm, setSearchTerm] = useState('');

  const fetchModel = async () => {
    setLoading(true);
    setError(null);
    setModel(null);

    if (!controllerId) {
      setError('No selected controller');
      setLoading(false);
      return;
    }

    try {
      const response = await fetch(`/api/controller/model?controller_id=${encodeURIComponent(controllerId)}`);
      if (!response.ok) {
        if (response.status === 404) {
          throw new Error(`No running controller for ${controllerId}`);
        }
        throw new Error(`Failed to fetch model: ${response.status}`);
      }
      const data = await response.json();
      setModel(data);
    } catch (err: any) {
      setError(err.message || 'Failed to load model');
      console.error('Model fetch error:', err);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    fetchModel();
  }, [controllerId]);

  const getStepResponse = (cvIdx: number, inputIdx: number, inputType: 'MV' | 'DV'): number[] => {
    if (!model?.physics) return [];
    if (inputType === 'MV' && model.physics.step_coefficients) {
      return model.physics.step_coefficients[cvIdx]?.[inputIdx] || [];
    }
    if (inputType === 'DV' && model.physics.dv_coefficients) {
      return model.physics.dv_coefficients[cvIdx]?.[inputIdx] || [];
    }
    return [];
  };

  // Precompute symmetric per-CV-column Y-scale bounds (matching Model Studio's Shared Column Y-Scale)
  const colYMax = useMemo(() => {
    if (!model) return [] as number[];
    const cvs = model.variables.cvs;
    const mvs = model.variables.mvs;
    const dvs = hideDvs ? [] : (model.variables.dvs || []);
    return cvs.map((_, cvIdx) => {
      let maxAbs = 0;
      for (let j = 0; j < mvs.length; j++) {
        const coeffs = model.physics?.step_coefficients?.[cvIdx]?.[j] || [];
        for (let k = 0; k < coeffs.length; k++) {
          const a = Math.abs(coeffs[k]);
          if (a > maxAbs) maxAbs = a;
        }
      }
      for (let d = 0; d < dvs.length; d++) {
        const coeffs = model.physics?.dv_coefficients?.[cvIdx]?.[d] || [];
        for (let k = 0; k < coeffs.length; k++) {
          const a = Math.abs(coeffs[k]);
          if (a > maxAbs) maxAbs = a;
        }
      }
      return Math.max(maxAbs * 1.15, 1e-4);
    });
  }, [model, hideDvs]);

  if (loading) {
    return (
      <div className="h-full flex items-center justify-center py-20">
        <div className="text-center">
          <div className="inline-block animate-spin rounded-full h-10 w-10 border-b-2 border-indigo-400 mb-3"></div>
          <p className="text-slate-400 text-sm">Loading active controller model...</p>
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="h-full flex items-center justify-center py-20">
        <div className="text-center">
          <h3 className="text-lg font-bold mb-2 text-amber-400">No Active Controller</h3>
          <p className="text-slate-400 text-sm mb-4">{error}</p>
          <button
            onClick={fetchModel}
            className="bg-indigo-600 hover:bg-indigo-500 text-white px-4 py-1.5 rounded text-xs font-bold transition-colors"
          >
            Retry
          </button>
        </div>
      </div>
    );
  }

  if (!model) {
    return (
      <div className="h-full flex items-center justify-center text-slate-500 py-20">
        No model data available
      </div>
    );
  }

  const cvs = model.variables.cvs;
  const mvs = model.variables.mvs;
  const dvs = model.variables.dvs || [];
  const sampleTime = model.tuning.sample_time || 60;
  const pHorizon = model.tuning.prediction_horizon || 0;
  const ttssMin = Math.round((pHorizon * sampleTime) / 60);

  const q = searchTerm.trim().toLowerCase();
  const mvMatches = mvs
    .map((mv, idx) => ({ mv, idx }))
    .filter(({ mv }) => !q || mv.name.toLowerCase().includes(q) || (mv.description || '').toLowerCase().includes(q));
  const dvMatches = (hideDvs ? [] : dvs)
    .map((dv, idx) => ({ dv, idx }))
    .filter(({ dv }) => !q || dv.name.toLowerCase().includes(q) || (dv.description || '').toLowerCase().includes(q));
  const cvMatches = cvs
    .map((cv, idx) => ({ cv, idx }))
    .filter(({ cv }) => !q || cv.name.toLowerCase().includes(q) || (cv.description || '').toLowerCase().includes(q));

  const hasInputMatch = mvMatches.length > 0 || dvMatches.length > 0;
  const hasCvMatch = cvMatches.length > 0;

  const visibleCvs = !q
    ? cvs.map((cv, idx) => ({ cv, idx }))
    : hasInputMatch && !hasCvMatch
      ? cvs.map((cv, idx) => ({ cv, idx }))
      : cvMatches;

  const visibleMvs = !q
    ? mvs.map((mv, idx) => ({ mv, idx }))
    : hasCvMatch && !hasInputMatch
      ? mvs.map((mv, idx) => ({ mv, idx }))
      : mvMatches;

  const visibleDvs = hideDvs
    ? []
    : !q
      ? dvs.map((dv, idx) => ({ dv, idx }))
      : hasCvMatch && !hasInputMatch
        ? dvs.map((dv, idx) => ({ dv, idx }))
        : dvMatches;

  type InputRow = {
    type: 'MV' | 'DV';
    idx: number;
    name: string;
    units: string;
    description?: string;
  };

  const inputRows: InputRow[] = [
    ...visibleMvs.map(({ mv, idx }) => ({
      type: 'MV' as const,
      idx,
      name: mv.name,
      units: mv.units || '',
      description: mv.description,
    })),
    ...visibleDvs.map(({ dv, idx }) => ({
      type: 'DV' as const,
      idx,
      name: dv.name,
      units: dv.units || '',
      description: dv.description,
    })),
  ];

  const openCellModal = (row: InputRow, cv: CVModel, cvIdx: number, coeffs: number[]) => {
    const isInt = Boolean(cv.is_integrating);
    const n = coeffs.length;
    const steadyGain = n > 0 ? coeffs[n - 1] : 0;
    const rampSlopePerMin =
      isInt && n >= 2 ? ((coeffs[n - 1] - coeffs[n - 2]) * 60) / Math.max(sampleTime, 0.1) : 0;
    const chartData = coeffs.map((gain, k) => ({
      timeMin: Number((((k + 1) * sampleTime) / 60).toFixed(2)),
      gain,
    }));
    setSelectedCell({
      cvIdx,
      inputIdx: row.idx,
      inputType: row.type,
      cvName: cv.name,
      cvUnits: cv.units || '',
      inputName: row.name,
      inputUnits: row.units || '',
      isIntegrating: isInt,
      steadyGain,
      rampSlopePerMin,
      chartData,
    });
  };

  const renderInteractionDetail = () => {
    if (!selectedCell) return null;
    const {
      cvName,
      cvUnits,
      inputName,
      inputUnits,
      inputType,
      isIntegrating,
      steadyGain,
      rampSlopePerMin,
      chartData,
    } = selectedCell;

    const metricVal = isIntegrating ? rampSlopePerMin : steadyGain;
    const stroke = curveStrokeColor(metricVal, isIntegrating);

    // Deadtime estimate (first sample exceeding 2% of peak magnitude)
    const peakAbs = chartData.reduce((m, pt) => Math.max(m, Math.abs(pt.gain)), 0);
    const deadIdx = peakAbs > 1e-9 ? chartData.findIndex(pt => Math.abs(pt.gain) >= 0.02 * peakAbs) : -1;
    const deadtimeMin = deadIdx >= 0 ? chartData[deadIdx].timeMin : 0;

    // 95% settling time (for self-regulating CVs)
    const settleThresh = Math.abs(steadyGain * 0.95);
    const settleIdx =
      !isIntegrating && settleThresh > 1e-9
        ? chartData.findIndex(pt => Math.abs(pt.gain) >= settleThresh)
        : -1;
    const settleMin = settleIdx >= 0 ? chartData[settleIdx].timeMin : ttssMin;

    const unitRatio =
      cvUnits && inputUnits ? `${cvUnits} / ${inputUnits}` : cvUnits || 'Response';

    return (
      <div
        className="fixed inset-0 bg-black/75 flex items-center justify-center z-50 backdrop-blur-sm animate-in fade-in duration-150"
        onClick={() => setSelectedCell(null)}
      >
        <div
          className="bg-[#1b222c] border border-slate-600/80 rounded-xl p-6 max-w-4xl w-full max-h-[90vh] overflow-y-auto shadow-2xl"
          onClick={e => e.stopPropagation()}
        >
          <div className="flex items-start justify-between mb-4">
            <div>
              <div className="flex items-center gap-2.5 mb-1">
                <span
                  className={`px-2 py-0.5 rounded text-[10px] font-bold uppercase tracking-wider border ${
                    inputType === 'MV'
                      ? 'bg-sky-900/40 text-sky-300 border-sky-500/40'
                      : 'bg-amber-900/40 text-amber-300 border-amber-500/40'
                  }`}
                >
                  {inputType}
                </span>
                <h3 className="text-xl font-bold text-slate-100 font-mono">
                  {inputName} → {cvName}
                </h3>
                {isIntegrating && (
                  <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase tracking-wider bg-amber-900/40 text-amber-300 border border-amber-500/40">
                    RAMP
                  </span>
                )}
              </div>
              <p className="text-xs text-slate-400">
                Unit step response · {chartData.length} scans @ {sampleTime}s ({ttssMin} min TTSS)
              </p>
            </div>
            <button
              onClick={() => setSelectedCell(null)}
              className="text-slate-400 hover:text-white transition-colors text-2xl leading-none px-2 py-0.5 rounded hover:bg-slate-800"
              aria-label="Close"
            >
              ×
            </button>
          </div>

          <div className="bg-[#12171f] rounded-lg border border-slate-700/80 p-4 mb-5" style={{ height: '380px' }}>
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={chartData} margin={{ top: 16, right: 24, bottom: 28, left: 20 }}>
                <CartesianGrid strokeDasharray="3 3" stroke="#283344" />
                <ReferenceLine y={0} stroke="#64748b" strokeDasharray="4 3" />
                <XAxis
                  dataKey="timeMin"
                  stroke="#94a3b8"
                  tick={{ fontSize: 11 }}
                  label={{ value: 'Time (min)', position: 'insideBottom', offset: -14, fill: '#94a3b8', fontSize: 11 }}
                />
                <YAxis
                  stroke="#94a3b8"
                  tick={{ fontSize: 11 }}
                  width={68}
                  label={{ value: unitRatio, angle: -90, position: 'insideLeft', fill: '#94a3b8', fontSize: 11 }}
                />
                <Tooltip
                  contentStyle={{
                    backgroundColor: '#1e2633',
                    border: '1px solid #475569',
                    borderRadius: '6px',
                    fontSize: '12px',
                  }}
                  labelStyle={{ color: '#94a3b8' }}
                  labelFormatter={v => `t = ${v} min`}
                  formatter={(v: any) => [Number(v).toFixed(4), `${cvName} <- ${inputName}`]}
                />
                <Line
                  type="monotone"
                  dataKey="gain"
                  stroke={stroke}
                  strokeWidth={2.5}
                  dot={false}
                  activeDot={{ r: 4, fill: stroke }}
                  isAnimationActive={false}
                />
              </LineChart>
            </ResponsiveContainer>
          </div>

          <div className="grid grid-cols-3 gap-4">
            <div className="bg-[#151b24] rounded-lg p-3.5 border border-slate-700/70">
              <div className="text-[10px] uppercase font-bold tracking-wider text-slate-400 mb-1">
                {isIntegrating ? 'Tail Ramp Slope' : 'Steady-State Gain'}
              </div>
              <div className="text-2xl font-bold font-mono" style={{ color: stroke }}>
                {formatGainLabel(metricVal, isIntegrating)}
              </div>
              <div className="text-[11px] text-slate-500 mt-0.5">{unitRatio}</div>
            </div>

            <div className="bg-[#151b24] rounded-lg p-3.5 border border-slate-700/70">
              <div className="text-[10px] uppercase font-bold tracking-wider text-slate-400 mb-1">
                Apparent Deadtime
              </div>
              <div className="text-2xl font-bold font-mono text-slate-200">
                {deadtimeMin.toFixed(1)} min
              </div>
              <div className="text-[11px] text-slate-500 mt-0.5">Time to 2% of peak response</div>
            </div>

            <div className="bg-[#151b24] rounded-lg p-3.5 border border-slate-700/70">
              <div className="text-[10px] uppercase font-bold tracking-wider text-slate-400 mb-1">
                {isIntegrating ? 'Horizon End Value' : '95% Settling Time'}
              </div>
              <div className="text-2xl font-bold font-mono text-sky-300">
                {isIntegrating ? `${steadyGain >= 0 ? '+' : ''}${steadyGain.toFixed(2)}` : `${settleMin.toFixed(1)} min`}
              </div>
              <div className="text-[11px] text-slate-500 mt-0.5">
                {isIntegrating ? `At t = ${ttssMin} min` : `TTSS = ${ttssMin} min`}
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  };

  // Compact inline SVG sparkline matching Model Studio's Nordic cell aesthetic
  const renderMatrixCell = (row: InputRow, cv: CVModel, cvIdx: number) => {
    const coeffs = getStepResponse(cvIdx, row.idx, row.type);
    const hasCurve = coeffs.length > 0 && coeffs.some(v => Math.abs(v) > 1e-10);
    const isInt = Boolean(cv.is_integrating);

    if (!hasCurve) {
      return (
        <div
          key={`${row.type}-${row.name}-${cv.name}`}
          className="h-[88px] rounded-[4px] bg-[#19202a] border border-slate-800/90 flex items-center justify-center text-slate-600 select-none text-sm"
        >
          –
        </div>
      );
    }

    const n = coeffs.length;
    const peakAbs = coeffs.reduce((m, v) => Math.max(m, Math.abs(v)), 0);
    const yLim = sharedColumnY ? colYMax[cvIdx] : Math.max(peakAbs * 1.15, 1e-4);

    const endVal = coeffs[n - 1];
    const slopePerMin =
      isInt && n >= 2 ? ((coeffs[n - 1] - coeffs[n - 2]) * 60) / Math.max(sampleTime, 0.1) : 0;
    const gainMetric = isInt ? slopePerMin : endVal;
    const stroke = curveStrokeColor(gainMetric, isInt);
    const gainText = formatGainLabel(gainMetric, isInt);

    // Downsample smoothly to <= 120 SVG points for razor-fast rendering even at P=360
    const stride = Math.max(1, Math.floor(n / 120));
    const W = 200;
    const H = 88;
    const pts: string[] = [];
    for (let k = 0; k < n; k += stride) {
      const x = ((k + 1) / n) * W;
      const clamped = Math.max(-yLim, Math.min(yLim, coeffs[k]));
      const y = H * 0.5 - (clamped / yLim) * (H * 0.46);
      pts.push(`${x.toFixed(1)},${y.toFixed(1)}`);
    }
    if ((n - 1) % stride !== 0) {
      const clamped = Math.max(-yLim, Math.min(yLim, coeffs[n - 1]));
      const y = H * 0.5 - (clamped / yLim) * (H * 0.46);
      pts.push(`${W.toFixed(1)},${y.toFixed(1)}`);
    }

    return (
      <button
        key={`${row.type}-${row.name}-${cv.name}`}
        type="button"
        onClick={() => openCellModal(row, cv, cvIdx, coeffs)}
        title={`${cv.name} ← ${row.name} (${gainText}) — Click to inspect curve`}
        className="relative h-[88px] w-full rounded-[4px] bg-[#1b222d] border border-slate-700/75 hover:border-sky-400/80 hover:bg-[#202937] transition-colors overflow-hidden cursor-pointer group text-left"
      >
        <svg
          viewBox={`0 0 ${W} ${H}`}
          preserveAspectRatio="none"
          className="absolute inset-0 w-full h-full"
        >
          {/* Uniform quarter-time vertical grid lines (no jarring x=100 crosshair!) */}
          <line x1={W * 0.25} y1={0} x2={W * 0.25} y2={H} stroke="#283344" strokeWidth="1" />
          <line x1={W * 0.5} y1={0} x2={W * 0.5} y2={H} stroke="#283344" strokeWidth="1" />
          <line x1={W * 0.75} y1={0} x2={W * 0.75} y2={H} stroke="#283344" strokeWidth="1" />

          {/* Subtle horizontal +50% / -50% grid lines */}
          <line x1={0} y1={H * 0.27} x2={W} y2={H * 0.27} stroke="#283344" strokeWidth="1" />
          <line x1={0} y1={H * 0.73} x2={W} y2={H * 0.73} stroke="#283344" strokeWidth="1" />

          {/* Dotted y = 0 reference line */}
          <line
            x1={0}
            y1={H * 0.5}
            x2={W}
            y2={H * 0.5}
            stroke="#52627a"
            strokeWidth="1"
            strokeDasharray="3 3"
          />

          {/* Step response curve */}
          <polyline
            fill="none"
            stroke={stroke}
            strokeWidth="2"
            strokeLinejoin="round"
            strokeLinecap="round"
            points={pts.join(' ')}
          />

          {/* Subtle amber corner triangle for integrating (ramp) CVs */}
          {isInt && (
            <polygon
              points={`${W - 9},${H} ${W},${H - 9} ${W},${H}`}
              fill="#d97706"
              opacity="0.85"
            />
          )}
        </svg>

        {/* Inline Y-axis bounds (left edge, tucked inside plot like Model Studio) */}
        <span className="absolute top-[2px] left-[4px] px-1 rounded-[2px] bg-[#141a22]/80 font-mono text-[9px] leading-tight text-slate-400 pointer-events-none">
          {formatBound(yLim)}
        </span>
        <span className="absolute top-[33px] left-[4px] font-mono text-[9px] leading-tight text-slate-500 pointer-events-none">
          0
        </span>
        <span className="absolute bottom-[2px] left-[4px] px-1 rounded-[2px] bg-[#141a22]/80 font-mono text-[9px] leading-tight text-slate-400 pointer-events-none">
          {formatBound(-yLim)}
        </span>

        {/* Inline gain readout (top-right, matching Model Studio) */}
        <span
          className="absolute top-[2px] right-[4px] px-1.5 py-[1px] rounded-[2px] bg-[#141a22]/85 font-mono text-[10px] font-bold leading-tight pointer-events-none"
          style={{ color: stroke }}
        >
          {gainText}
        </span>
      </button>
    );
  };

  return (
    <div className="space-y-3 animate-in fade-in duration-200">
      {/* MODEL STUDIO-STYLE TOP RIBBON BAR */}
      <div className="bg-[#1b222c] rounded-lg border border-slate-700/80 px-4 py-2.5 flex flex-wrap items-center justify-between gap-3 shadow">
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex items-center gap-2">
            <div className="w-1 h-4 bg-sky-400 rounded-full" />
            <span className="text-xs font-extrabold uppercase tracking-wider text-slate-200">
              Master Model Matrix
            </span>
          </div>

          <span className="px-2 py-0.5 rounded bg-[#131820] border border-slate-700/80 font-mono text-[11px] text-slate-300">
            DIMS: {cvs.length} CV × {mvs.length} MV{dvs.length > 0 ? ` + ${dvs.length} DV` : ''}
          </span>

          <span className="text-[11px] text-slate-400 font-mono">
            TTSS: <span className="text-slate-200 font-semibold">{ttssMin}</span> min · Ts:{' '}
            <span className="text-slate-200 font-semibold">{sampleTime}</span>s{' '}
            <span className="text-slate-500">(P={pHorizon})</span>
          </span>

          <label className="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer select-none ml-1">
            <input
              type="checkbox"
              checked={sharedColumnY}
              onChange={e => setSharedColumnY(e.target.checked)}
              className="rounded border-slate-600 bg-slate-800 text-sky-500 focus:ring-0"
            />
            Shared Column Y-Scale
          </label>

          {dvs.length > 0 && (
            <label className="inline-flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={hideDvs}
                onChange={e => setHideDvs(e.target.checked)}
                className="rounded border-slate-600 bg-slate-800 text-sky-500 focus:ring-0"
              />
              Hide DVs
            </label>
          )}
        </div>

        <div className="flex items-center gap-2">
          <input
            type="text"
            placeholder="Filter CV / MV / DV..."
            value={searchTerm}
            onChange={e => setSearchTerm(e.target.value)}
            className="w-44 bg-[#12171f] border border-slate-700 rounded px-2.5 py-1 text-xs text-slate-200 placeholder-slate-500 focus:border-sky-500 focus:outline-none"
          />
          <button
            onClick={fetchModel}
            className="bg-slate-800 hover:bg-slate-700 border border-slate-700 text-slate-300 px-2.5 py-1 rounded text-xs font-semibold transition-colors"
            title="Reload active controller model"
          >
            Refresh
          </button>
        </div>
      </div>

      {/* MATRIX GRID: Rows = Inputs (MVs then DVs), Columns = Outputs (CVs) */}
      <div className="bg-[#161c24] rounded-lg border border-slate-700/80 p-3 overflow-x-auto shadow-lg">
        <div
          className="grid gap-1.5 items-stretch"
          style={{
            gridTemplateColumns: `148px repeat(${Math.max(visibleCvs.length, 1)}, minmax(128px, 1fr))`,
          }}
        >
          {/* Top-left corner header */}
          <div className="px-2 py-1.5 flex flex-col justify-end">
            <span className="text-[11px] font-semibold text-slate-400">Input \ Output</span>
            <span className="text-[10px] text-slate-600">Click cell to inspect</span>
          </div>

          {/* CV Column Headers */}
          {visibleCvs.map(({ cv }) => (
            <div key={cv.name} className="px-1.5 py-1 flex flex-col justify-end min-w-0">
              <div className="flex items-center gap-1.5 min-w-0">
                <span
                  className="text-xs font-bold text-slate-100 font-mono truncate"
                  title={cv.description || cv.name}
                >
                  {cv.name}
                </span>
                {cv.is_integrating && (
                  <span className="px-1 py-[1px] rounded text-[9px] font-extrabold uppercase bg-amber-900/40 text-amber-300 border border-amber-500/40 shrink-0">
                    RAMP
                  </span>
                )}
              </div>
              <span className="text-[10px] text-slate-400 truncate">
                {formatCvRankSubtitle(cv)}
              </span>
            </div>
          ))}

          {/* Input Rows (MVs first, then DVs) */}
          {inputRows.map((row, rowPos) => {
            const isFirstDv =
              row.type === 'DV' && (rowPos === 0 || inputRows[rowPos - 1].type === 'MV');
            return (
              <React.Fragment key={`${row.type}-${row.name}`}>
                {isFirstDv && visibleMvs.length > 0 && (
                  <div
                    className="h-[1px] bg-slate-700/70 my-1"
                    style={{ gridColumn: `1 / span ${visibleCvs.length + 1}` }}
                  />
                )}
                {/* Row label */}
                <div className="px-2 py-1.5 flex flex-col justify-start min-w-0">
                  <span
                    className={`text-xs font-bold font-mono truncate ${
                      row.type === 'MV' ? 'text-sky-300' : 'text-amber-300'
                    }`}
                    title={row.description || row.name}
                  >
                    {row.name}
                  </span>
                  <span className="text-[10px] text-slate-400 truncate">
                    {row.type}
                    {row.units ? ` · ${row.units}` : ''}
                  </span>
                </div>

                {/* Cells across all CVs */}
                {visibleCvs.map(({ cv, idx: cvIdx }) => renderMatrixCell(row, cv, cvIdx))}
              </React.Fragment>
            );
          })}
        </div>

        {/* Footer legend strip matching Model Studio */}
        <div className="mt-3 pt-2 border-t border-slate-800/80 flex flex-wrap items-center justify-between gap-2 text-[11px] text-slate-500">
          <div className="flex items-center gap-4">
            <span>
              <span className="inline-block w-2.5 h-0.5 bg-[#a3be8c] align-middle mr-1.5" />
              Positive gain
            </span>
            <span>
              <span className="inline-block w-2.5 h-0.5 bg-[#d06670] align-middle mr-1.5" />
              Negative gain
            </span>
            <span>
              <span className="inline-block w-2 h-2 bg-amber-600 align-middle mr-1.5 rounded-[1px]" />
              Integrating (Ramp)
            </span>
          </div>
          <span className="font-mono text-[10px] text-slate-500">
            {model.metadata.name} {model.metadata.version ? `v${model.metadata.version}` : ''}
          </span>
        </div>
      </div>

      {renderInteractionDetail()}
    </div>
  );
};
