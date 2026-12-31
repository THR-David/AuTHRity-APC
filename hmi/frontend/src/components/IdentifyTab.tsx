import React, { useEffect, useState } from 'react';
import { useTagStore } from '../store/tagStore';
import { useWriteNode } from '../hooks/useWriteNode';
import { hasRoleAtLeast, type UserRole } from '../lib/api';

interface IdentifyTabProps {
  systemPrefix: string;
  wsRef: React.RefObject<WebSocket | null>;
  cvList: string[];
  mvList: string[];
  descriptions?: Record<string, string>;
  currentRole: UserRole;
}

type IdentifyStrategy = 'OpenLoopBounded' | 'ConstrainedSeedModel';
type IdentifyCvGuardAction = 'Hold' | 'RevertToBase';

interface IdentifyMvConfig {
  mv_name: string;
  enabled: boolean;
  group: number;
  test_low: number | null;
  test_high: number | null;
  amplitude: number;
  min_hold_min: number;
  max_hold_min: number;
  switch_prob: number;
}

interface IdentifyCvGuard {
  cv_name: string;
  protect: boolean;
  guard_low: number;
  guard_high: number;
}

interface IdentifyConfigPayload {
  strategy: IdentifyStrategy;
  duration_min: number;
  active_group: number;
  min_stagger_scans: number;
  multi_level: boolean;
  cv_guard_action: IdentifyCvGuardAction;
  excitation_weight: number;
  blocked_reversal_scans: number;
  mvs: IdentifyMvConfig[];
  cvs: IdentifyCvGuard[];
}

interface IdentifyMvStatus {
  mv_name: string;
  group: number;
  enabled: boolean;
  seeded: boolean;
  state: string;
  base: number;
  target: number;
  test_low: number;
  test_high: number;
  amplitude: number;
  steps_completed: number;
  reversals_from_constraint: number;
  next_switch_min: number;
}

interface IdentifyCvStatus {
  cv_name: string;
  protect: boolean;
  guard_low: number;
  guard_high: number;
  tripped: boolean;
}

interface IdentifyStatusPayload {
  active: boolean;
  completed: boolean;
  strategy: IdentifyStrategy;
  elapsed_min: number;
  duration_min: number;
  remaining_min: number;
  active_group: number;
  cv_guard_active: boolean;
  guard_reason: string;
  summary: string;
  mvs: IdentifyMvStatus[];
  cvs: IdentifyCvStatus[];
}

const numOr = (val: unknown, fallback: number): number => {
  const n = typeof val === 'number' ? val : Number(val);
  return Number.isFinite(n) ? n : fallback;
};

const fmt = (val: unknown, decimals = 2): string => {
  const n = typeof val === 'number' ? val : Number(val);
  return Number.isFinite(n) ? n.toFixed(decimals) : '--';
};

export const IdentifyTab: React.FC<IdentifyTabProps> = ({
  systemPrefix,
  wsRef,
  cvList,
  mvList,
  descriptions = {},
  currentRole,
}) => {
  const canManage = hasRoleAtLeast(currentRole, 'engineer');
  const tags = useTagStore((s) => s.tags);

  const buildDefaultConfig = (): IdentifyConfigPayload => ({
    strategy: 'OpenLoopBounded',
    duration_min: 240,
    active_group: 0,
    min_stagger_scans: 2,
    multi_level: true,
    cv_guard_action: 'Hold',
    excitation_weight: 10.0,
    blocked_reversal_scans: 3,
    mvs: mvList.map((mv_name) => {
      const lo = numOr(tags[`${mv_name}:LowLimit`]?.value, 0);
      const hi = numOr(tags[`${mv_name}:HighLimit`]?.value, 100);
      const span = Math.abs(hi - lo);
      const amp = span > 1e-6 ? Number((0.05 * span).toFixed(2)) : 1.0;
      return {
        mv_name,
        enabled: true,
        group: 1,
        test_low: lo,
        test_high: hi,
        amplitude: Math.max(0.01, amp),
        min_hold_min: 15,
        max_hold_min: 60,
        switch_prob: 0.35,
      };
    }),
    cvs: cvList.map((cv_name) => {
      const lo = numOr(tags[`${cv_name}:LowLimit`]?.value, 0);
      const hi = numOr(tags[`${cv_name}:HighLimit`]?.value, 100);
      const ll = numOr(tags[`${cv_name}:LowLowLimit`]?.value, lo);
      const hh = numOr(tags[`${cv_name}:HighHighLimit`]?.value, hi);
      const isSetpoint = Math.abs(hi - lo) <= 1e-6 && hh > ll + 1e-6;
      return {
        cv_name,
        protect: false,
        guard_low: isSetpoint ? ll : lo,
        guard_high: isSetpoint ? hh : hi,
      };
    }),
  });

  const [draft, setDraft] = useState<IdentifyConfigPayload>(() => buildDefaultConfig());
  const [dirty, setDirty] = useState<boolean>(false);
  const [feedback, setFeedback] = useState<string>('');

  const { isWriting: isWritingCfg, write: writeIdentifyConfig } = useWriteNode(
    `${systemPrefix}:IdentifyConfig`,
    wsRef,
    {
      onSuccess: () => {
        setDirty(false);
        setFeedback('Identify configuration saved to controller.');
      },
      onError: (e) => setFeedback(`Failed to save Identify config: ${e.message}`),
    }
  );
  const { isWriting: isWritingMode, write: writeOperatingMode } = useWriteNode(
    `${systemPrefix}:OperatingMode`,
    wsRef
  );

  const rawCfgJson = tags[`${systemPrefix}:IdentifyConfig`]?.value;
  const rawStatusJson = tags[`${systemPrefix}:IdentifyStatus`]?.value;
  const opModeNum = Number(tags[`${systemPrefix}:OperatingMode`]?.value ?? 0);
  const isIdentifyActive = opModeNum === 3;
  const hasSavedCfgMvs =
    typeof rawCfgJson === 'string' && rawCfgJson.includes('"mvs"');
  const liveLimitsKey = hasSavedCfgMvs
    ? ''
    : [
        ...mvList.map(
          (m) => `${tags[`${m}:LowLimit`]?.value ?? ''}:${tags[`${m}:HighLimit`]?.value ?? ''}`
        ),
        ...cvList.map(
          (c) => `${tags[`${c}:LowLimit`]?.value ?? ''}:${tags[`${c}:HighLimit`]?.value ?? ''}`
        ),
      ].join('|');

  useEffect(() => {
    setDirty(false);
    setFeedback('');
  }, [systemPrefix]);

  useEffect(() => {
    if (dirty) return;
    const base = buildDefaultConfig();
    if (typeof rawCfgJson === 'string' && rawCfgJson.trim().startsWith('{')) {
      try {
        const parsed = JSON.parse(rawCfgJson) as Partial<IdentifyConfigPayload>;
        const parsedMvs = Array.isArray(parsed.mvs) ? parsed.mvs : [];
        const parsedCvs = Array.isArray(parsed.cvs) ? parsed.cvs : [];

        const mergedMvs: IdentifyMvConfig[] = mvList.map((mvName) => {
          const defMv = base.mvs.find((m) => m.mv_name === mvName)!;
          const found = parsedMvs.find((m) => m.mv_name === mvName);
          if (!found) return defMv;
          const tLo = found.test_low !== undefined && found.test_low !== null && Number.isFinite(Number(found.test_low))
            ? Number(found.test_low)
            : defMv.test_low;
          const tHi = found.test_high !== undefined && found.test_high !== null && Number.isFinite(Number(found.test_high))
            ? Number(found.test_high)
            : defMv.test_high;
          return {
            mv_name: mvName,
            enabled: found.enabled ?? true,
            group: Math.max(1, Number(found.group ?? 1)),
            test_low: tLo,
            test_high: tHi,
            amplitude: Math.abs(numOr(found.amplitude, defMv.amplitude)),
            min_hold_min: Math.max(0.1, numOr(found.min_hold_min, 15)),
            max_hold_min: Math.max(0.1, numOr(found.max_hold_min, 60)),
            switch_prob: numOr(found.switch_prob, 0.35),
          };
        });

        const mergedCvs: IdentifyCvGuard[] = cvList.map((cvName) => {
          const defCv = base.cvs.find((c) => c.cv_name === cvName)!;
          const found = parsedCvs.find((c) => c.cv_name === cvName);
          if (!found) return defCv;
          return {
            cv_name: cvName,
            protect: Boolean(found.protect),
            guard_low: numOr(found.guard_low, defCv.guard_low),
            guard_high: numOr(found.guard_high, defCv.guard_high),
          };
        });

        setDraft({
          strategy:
            parsed.strategy === 'ConstrainedSeedModel'
              ? 'ConstrainedSeedModel'
              : 'OpenLoopBounded',
          duration_min: numOr(parsed.duration_min, base.duration_min),
          active_group: numOr(parsed.active_group, base.active_group),
          min_stagger_scans: numOr(parsed.min_stagger_scans, base.min_stagger_scans),
          multi_level: parsed.multi_level ?? base.multi_level,
          cv_guard_action:
            parsed.cv_guard_action === 'RevertToBase' ? 'RevertToBase' : 'Hold',
          excitation_weight: numOr(parsed.excitation_weight, base.excitation_weight),
          blocked_reversal_scans: numOr(
            parsed.blocked_reversal_scans,
            base.blocked_reversal_scans
          ),
          mvs: mergedMvs,
          cvs: mergedCvs,
        });
        return;
      } catch {
        // fall through to defaults
      }
    }
    setDraft(base);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rawCfgJson, mvList, cvList, dirty, systemPrefix, liveLimitsKey]);

  const status: IdentifyStatusPayload | null = (() => {
    if (typeof rawStatusJson !== 'string' || !rawStatusJson.trim()) return null;
    try {
      return JSON.parse(rawStatusJson) as IdentifyStatusPayload;
    } catch {
      return null;
    }
  })();

  if (!canManage) {
    return (
      <div className="p-8 text-center text-slate-400">
        AuTHRity Identify is restricted to Engineer and Admin accounts.
      </div>
    );
  }

  const updateMv = (mvName: string, patch: Partial<IdentifyMvConfig>) => {
    setDirty(true);
    setDraft((prev) => ({
      ...prev,
      mvs: prev.mvs.map((m) => (m.mv_name === mvName ? { ...m, ...patch } : m)),
    }));
  };

  const updateCv = (cvName: string, patch: Partial<IdentifyCvGuard>) => {
    setDirty(true);
    setDraft((prev) => ({
      ...prev,
      cvs: prev.cvs.map((c) => (c.cv_name === cvName ? { ...c, ...patch } : c)),
    }));
  };

  const centerBoundsAroundLiveSp = () => {
    setDirty(true);
    setDraft((prev) => ({
      ...prev,
      mvs: prev.mvs.map((m) => {
        const sp = Number(tags[`${m.mv_name}:SP`]?.value);
        const opLo = numOr(tags[`${m.mv_name}:LowLimit`]?.value, -1e9);
        const opHi = numOr(tags[`${m.mv_name}:HighLimit`]?.value, 1e9);
        if (!Number.isFinite(sp)) return m;
        const halfBox = Math.max(m.amplitude * 1.5, 0.01);
        const lo = Number(Math.max(opLo, sp - halfBox).toFixed(3));
        const hi = Number(Math.min(opHi, sp + halfBox).toFixed(3));
        return { ...m, test_low: Math.min(lo, hi), test_high: Math.max(lo, hi) };
      }),
    }));
    setFeedback('Centered MV Test Low / High bounds around current live SP (±1.5 × Step Size).');
  };

  const handleSave = () => {
    if (isWritingCfg) return;
    writeIdentifyConfig(JSON.stringify(draft));
  };

  const handleStart = () => {
    if (isWritingMode) return;
    if (dirty) {
      writeIdentifyConfig(JSON.stringify(draft));
    }
    writeOperatingMode(3);
    setFeedback('Requested AuTHRity Identify mode (Mode 3).');
  };

  const handleStop = () => {
    if (isWritingMode) return;
    writeOperatingMode(1);
    setFeedback('Stopped Identify — returning safely to Open Loop (Mode 1).');
  };

  const protectedCvCount = draft.cvs.filter((c) => c.protect).length;
  const armedMvCount = draft.mvs.filter((m) => m.enabled && m.amplitude > 1e-9).length;

  return (
    <div className="space-y-5 animate-in fade-in duration-300">
      {/* TOP CONTROL BANNER */}
      <div
        className={`bg-slate-900/60 rounded-xl border-2 overflow-hidden shadow-lg ${
          isIdentifyActive ? 'border-violet-500/70' : 'border-slate-700/60'
        }`}
      >
        <div
          className={`px-5 py-3 border-b-2 flex flex-wrap items-center justify-between gap-3 ${
            isIdentifyActive
              ? 'bg-violet-950/50 border-violet-500/40'
              : 'bg-slate-800/80 border-slate-700'
          }`}
        >
          <div className="flex flex-wrap items-center gap-3">
            <h3 className="font-extrabold text-slate-100 text-sm tracking-wide uppercase">
              AuTHRity Identify — Step-Test &amp; Excitation Campaign
            </h3>
            <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-slate-950 text-slate-300 border border-slate-700">
              Engineer Only
            </span>
            {isIdentifyActive ? (
              <span className="inline-flex items-center gap-1.5 px-2.5 py-0.5 rounded-full text-[10px] font-extrabold uppercase bg-violet-600/30 text-violet-200 border border-violet-400/60">
                <span className="w-1.5 h-1.5 rounded-full bg-violet-300 animate-pulse" />
                Active (Mode 3)
              </span>
            ) : (
              <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-slate-800 text-slate-400">
                Standby
              </span>
            )}
            {status?.cv_guard_active && isIdentifyActive && (
              <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-amber-900/70 text-amber-200 border border-amber-500/50">
                CV Guard Triggered: {status.guard_reason}
              </span>
            )}
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleSave}
              disabled={isWritingCfg || !dirty}
              className="px-3.5 py-1.5 rounded text-xs font-bold bg-slate-700 hover:bg-slate-600 disabled:opacity-40 text-slate-100 transition cursor-pointer disabled:cursor-not-allowed"
            >
              {isWritingCfg ? 'Saving...' : dirty ? 'Save Config *' : 'Saved'}
            </button>
            {!isIdentifyActive ? (
              <button
                type="button"
                onClick={handleStart}
                disabled={isWritingMode || armedMvCount === 0}
                className="px-4 py-1.5 rounded text-xs font-bold bg-violet-600 hover:bg-violet-500 disabled:opacity-40 text-white shadow-[0_0_12px_rgba(124,58,237,0.35)] transition cursor-pointer"
              >
                Start Identify
              </button>
            ) : (
              <button
                type="button"
                onClick={handleStop}
                disabled={isWritingMode}
                className="px-4 py-1.5 rounded text-xs font-bold bg-amber-600 hover:bg-amber-500 disabled:opacity-40 text-white transition cursor-pointer"
              >
                Stop → Open Loop
              </button>
            )}
          </div>
        </div>

        <div className="p-5 space-y-4">
          {/* Live Progress Bar */}
          {status && (status.active || status.completed) && (
            <div className="p-3 rounded-lg bg-slate-950/80 border border-violet-500/30 space-y-2">
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                <span className="font-mono text-violet-200 font-bold">{status.summary}</span>
                <span className="font-mono text-slate-400">
                  {status.elapsed_min.toFixed(1)} / {status.duration_min.toFixed(0)} min
                  {status.active ? ` (${status.remaining_min.toFixed(1)} min remaining)` : ''}
                </span>
              </div>
              <div className="w-full h-2 rounded-full bg-slate-800 overflow-hidden">
                <div
                  className="h-full bg-gradient-to-r from-violet-500 to-fuchsia-400 transition-all duration-300"
                  style={{
                    width: `${Math.min(
                      100,
                      Math.max(0, (status.elapsed_min / Math.max(1, status.duration_min)) * 100)
                    )}%`,
                  }}
                />
              </div>
            </div>
          )}

          {/* Campaign Settings Grid */}
          <div className="grid grid-cols-2 lg:grid-cols-6 gap-3 text-xs">
            <label className="flex flex-col gap-1 lg:col-span-2">
              <span className="text-[10px] font-bold uppercase text-slate-400">
                Excitation Strategy
              </span>
              <select
                value={draft.strategy}
                onChange={(e) => {
                  setDirty(true);
                  setDraft((p) => ({
                    ...p,
                    strategy:
                      e.target.value === 'ConstrainedSeedModel'
                        ? 'ConstrainedSeedModel'
                        : 'OpenLoopBounded',
                  }));
                }}
                className="bg-slate-950 border border-slate-700 rounded px-2.5 py-1.5 text-slate-100 font-semibold"
              >
                <option value="OpenLoopBounded">
                  Open-Loop Bounded (Uncorrelated MV Steps + Opt-In CV Guard)
                </option>
                <option value="ConstrainedSeedModel">
                  Constrained (Seed Model on Protected CVs Only)
                </option>
              </select>
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[10px] font-bold uppercase text-slate-400">Duration (min)</span>
              <input
                type="number"
                min={1}
                max={10080}
                step={10}
                value={draft.duration_min}
                onChange={(e) => {
                  setDirty(true);
                  setDraft((p) => ({
                    ...p,
                    duration_min: Math.max(1, Number(e.target.value) || 1),
                  }));
                }}
                className="bg-slate-950 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-2.5 py-1.5 font-mono tabular-nums text-slate-100"
              />
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[10px] font-bold uppercase text-slate-400">
                Active Test Group
              </span>
              <select
                value={draft.active_group}
                onChange={(e) => {
                  setDirty(true);
                  setDraft((p) => ({ ...p, active_group: Number(e.target.value) }));
                }}
                className="bg-slate-950 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-2.5 py-1.5 text-slate-100"
              >
                <option value={0}>All Groups (0)</option>
                <option value={1}>Group 1</option>
                <option value={2}>Group 2</option>
                <option value={3}>Group 3</option>
                <option value={4}>Group 4</option>
              </select>
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[10px] font-bold uppercase text-slate-400">
                Stagger (scans)
              </span>
              <input
                type="number"
                min={0}
                max={60}
                step={1}
                value={draft.min_stagger_scans}
                onChange={(e) => {
                  setDirty(true);
                  setDraft((p) => ({
                    ...p,
                    min_stagger_scans: Math.max(0, Number(e.target.value) || 0),
                  }));
                }}
                className="bg-slate-950 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-2.5 py-1.5 font-mono tabular-nums text-slate-100"
              />
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[10px] font-bold uppercase text-slate-400">
                CV Guard Action
              </span>
              <select
                value={draft.cv_guard_action}
                onChange={(e) => {
                  setDirty(true);
                  setDraft((p) => ({
                    ...p,
                    cv_guard_action:
                      e.target.value === 'RevertToBase' ? 'RevertToBase' : 'Hold',
                  }));
                }}
                className="bg-slate-950 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-2.5 py-1.5 text-slate-100"
              >
                <option value="Hold">Hold MV</option>
                <option value="RevertToBase">Revert to Base</option>
              </select>
            </label>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 pt-1 text-xs">
            <div className="flex flex-wrap items-center gap-5">
              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={draft.multi_level}
                  onChange={(e) => {
                    setDirty(true);
                    setDraft((p) => ({ ...p, multi_level: e.target.checked }));
                  }}
                  className="w-4 h-4 accent-violet-500 rounded border-slate-600 bg-slate-950 cursor-pointer"
                />
                <span className="text-slate-300 font-semibold">
                  Multi-Level Steps (±Δu and ±0.5 Δu)
                </span>
              </label>
              <span className="text-slate-400">
                Armed MVs: <strong className="text-slate-200">{armedMvCount}/{draft.mvs.length}</strong>
                {' · '}
                Protected CVs: <strong className="text-slate-200">{protectedCvCount}/{draft.cvs.length}</strong>
              </span>
            </div>
            {feedback && <span className="font-mono text-violet-300">{feedback}</span>}
          </div>
        </div>
      </div>

      {/* MV TEST ENVELOPE TABLE */}
      <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
        <div className="bg-slate-800/80 px-4 py-2.5 border-b-2 border-slate-700 flex flex-wrap items-center justify-between gap-2">
          <div>
            <h4 className="font-extrabold text-slate-100 text-xs uppercase tracking-wide">
              1. MV Safe Test Envelope &amp; Stepping Plan
            </h4>
            <p className="text-[11px] text-slate-400 mt-0.5">
              Every MV move is strictly clamped inside <span className="font-mono text-slate-300">[Test Low, Test High]</span> intersected with live operator <span className="font-mono text-slate-300">[Low, High]</span>, rate limits, and RCAS.
            </p>
          </div>
          <button
            type="button"
            onClick={centerBoundsAroundLiveSp}
            className="px-2.5 py-1 rounded text-[11px] font-bold bg-slate-700 hover:bg-slate-600 text-slate-100 transition cursor-pointer"
            title="Set each MV's Test Low / High to Live SP ± 1.5 × Step Size (clamped inside Operator Low/High)"
          >
            Center Around Live SP
          </button>
        </div>

        <div className="overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-slate-800/60 text-[10px] uppercase tracking-wider text-slate-400">
              <tr>
                <th className="px-2.5 py-2 text-center">Step</th>
                <th className="px-2.5 py-2 text-left">MV Tag</th>
                <th className="px-2.5 py-2 text-right">Live SP</th>
                <th className="px-2.5 py-2 text-right">Op [Lo, Hi]</th>
                <th className="px-2.5 py-2 text-right text-violet-300">Test Low</th>
                <th className="px-2.5 py-2 text-right text-violet-300">Test High</th>
                <th className="px-2.5 py-2 text-right">Step ±Δu</th>
                <th className="px-2.5 py-2 text-center">Group</th>
                <th className="px-2.5 py-2 text-right">Hold (m)</th>
                <th className="px-2.5 py-2 text-center">State</th>
                <th className="px-2.5 py-2 text-right">Target / Base</th>
                <th className="px-2.5 py-2 text-right">Steps</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-800/80 bg-slate-950/40">
              {draft.mvs.map((m) => {
                const liveMv = status?.mvs?.find((x) => x.mv_name === m.mv_name);
                const liveSp = tags[`${m.mv_name}:SP`]?.value;
                const opLo = tags[`${m.mv_name}:LowLimit`]?.value;
                const opHi = tags[`${m.mv_name}:HighLimit`]?.value;
                return (
                  <tr key={m.mv_name} className="hover:bg-slate-800/30">
                    <td className="px-2.5 py-2 text-center">
                      <input
                        type="checkbox"
                        checked={m.enabled}
                        onChange={(e) => updateMv(m.mv_name, { enabled: e.target.checked })}
                        className="w-4 h-4 accent-violet-500 rounded border-slate-600 bg-slate-950 cursor-pointer"
                      />
                    </td>
                    <td className="px-2.5 py-2">
                      <div className="font-mono font-bold text-slate-100">{m.mv_name}</div>
                      {descriptions[m.mv_name] && (
                        <div className="text-[10px] text-slate-500 truncate max-w-[160px]">
                          {descriptions[m.mv_name]}
                        </div>
                      )}
                    </td>
                    <td className="px-2.5 py-2 text-right font-mono text-sky-300">
                      {fmt(liveSp)}
                    </td>
                    <td className="px-2.5 py-2 text-right font-mono text-slate-500">
                      {fmt(opLo, 1)} .. {fmt(opHi, 1)}
                    </td>
                    <td className="px-2.5 py-2 text-right">
                      <input
                        type="number"
                        step="any"
                        value={m.test_low ?? ''}
                        onChange={(e) =>
                          updateMv(m.mv_name, {
                            test_low: e.target.value === '' ? null : Number(e.target.value),
                          })
                        }
                        className="w-20 bg-slate-900 border border-violet-500/40 focus:border-violet-400 focus:outline-none rounded px-2 py-1 text-right font-mono tabular-nums text-slate-100"
                      />
                    </td>
                    <td className="px-2.5 py-2 text-right">
                      <input
                        type="number"
                        step="any"
                        value={m.test_high ?? ''}
                        onChange={(e) =>
                          updateMv(m.mv_name, {
                            test_high: e.target.value === '' ? null : Number(e.target.value),
                          })
                        }
                        className="w-20 bg-slate-900 border border-violet-500/40 focus:border-violet-400 focus:outline-none rounded px-2 py-1 text-right font-mono tabular-nums text-slate-100"
                      />
                    </td>
                    <td className="px-2.5 py-2 text-right">
                      <input
                        type="number"
                        min={0}
                        step={0.1}
                        value={m.amplitude}
                        onChange={(e) =>
                          updateMv(m.mv_name, {
                            amplitude: Math.max(0, Number(e.target.value) || 0),
                          })
                        }
                        className="w-16 bg-slate-900 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-2 py-1 text-right font-mono tabular-nums text-slate-100"
                      />
                    </td>
                    <td className="px-2.5 py-2 text-center">
                      <select
                        value={m.group}
                        onChange={(e) => updateMv(m.mv_name, { group: Number(e.target.value) })}
                        className="bg-slate-900 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-1.5 py-1 text-slate-200"
                      >
                        <option value={1}>G1</option>
                        <option value={2}>G2</option>
                        <option value={3}>G3</option>
                        <option value={4}>G4</option>
                      </select>
                    </td>
                    <td className="px-2.5 py-2 text-right">
                      <div className="inline-flex items-center gap-1">
                        <input
                          type="number"
                          min={0.5}
                          step={1}
                          value={m.min_hold_min}
                          title="Min hold time (minutes)"
                          onChange={(e) =>
                            updateMv(m.mv_name, {
                              min_hold_min: Math.max(0.5, Number(e.target.value) || 1),
                            })
                          }
                          className="w-12 bg-slate-900 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-1.5 py-1 text-right font-mono tabular-nums text-slate-100"
                        />
                        <span className="text-slate-600">-</span>
                        <input
                          type="number"
                          min={1}
                          step={5}
                          value={m.max_hold_min}
                          title="Max hold time (minutes)"
                          onChange={(e) =>
                            updateMv(m.mv_name, {
                              max_hold_min: Math.max(m.min_hold_min, Number(e.target.value) || 1),
                            })
                          }
                          className="w-12 bg-slate-900 border border-slate-700 focus:border-violet-400 focus:outline-none rounded px-1.5 py-1 text-right font-mono tabular-nums text-slate-100"
                        />
                      </div>
                    </td>
                    <td className="px-2.5 py-2 text-center font-mono">
                      <span
                        className={`px-1.5 py-0.5 rounded text-[10px] font-bold ${
                          liveMv?.state?.includes('Guard') ||
                          liveMv?.state?.includes('Reversed') ||
                          liveMv?.state?.includes('Clipped')
                            ? 'bg-amber-900/60 text-amber-200'
                            : liveMv?.state?.startsWith('+') || liveMv?.state?.startsWith('-')
                              ? 'bg-violet-900/60 text-violet-200'
                              : 'bg-slate-800 text-slate-400'
                        }`}
                      >
                        {liveMv?.state ?? 'Idle'}
                      </span>
                    </td>
                    <td className="px-2.5 py-2 text-right font-mono text-slate-300">
                      {liveMv && (status?.active || status?.completed)
                        ? `${liveMv.target.toFixed(2)} / ${liveMv.base.toFixed(2)}`
                        : '--'}
                    </td>
                    <td className="px-2.5 py-2 text-right font-mono text-slate-300">
                      {liveMv
                        ? `${liveMv.steps_completed}${
                            liveMv.reversals_from_constraint > 0
                              ? ` (${liveMv.reversals_from_constraint}r)`
                              : ''
                          }`
                        : '0'}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>

      {/* OPT-IN CV PROTECTION / GUARD TABLE */}
      <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
        <div className="bg-slate-800/80 px-4 py-2.5 border-b-2 border-slate-700 flex flex-wrap items-center justify-between gap-2">
          <div>
            <h4 className="font-extrabold text-slate-100 text-xs uppercase tracking-wide">
              2. Opt-In CV Test Protection (Wide Guard Limits)
            </h4>
            <p className="text-[11px] text-slate-400 mt-0.5">
              Unchecked CVs are <strong className="text-slate-200">unconstrained</strong> during step tests so tight production limits or setpoints (<span className="font-mono">Low == High</span>) do not cause MV collinearity. Check only critical CVs (e.g. integrating levels, flooding DP, pressure).
            </p>
          </div>
        </div>

        <div className="overflow-x-auto">
          <table className="w-full text-xs">
            <thead className="bg-slate-800/60 text-[10px] uppercase tracking-wider text-slate-400">
              <tr>
                <th className="px-3 py-2 text-center">Protect</th>
                <th className="px-3 py-2 text-left">CV Tag</th>
                <th className="px-3 py-2 text-right">Live PV</th>
                <th className="px-3 py-2 text-right">Op [Lo, Hi]</th>
                <th className="px-3 py-2 text-right text-amber-300">Guard Low</th>
                <th className="px-3 py-2 text-right text-amber-300">Guard High</th>
                <th className="px-3 py-2 text-center">Status</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-800/80 bg-slate-950/40">
              {draft.cvs.map((c) => {
                const liveCv = status?.cvs?.find((x) => x.cv_name === c.cv_name);
                const livePv = tags[`${c.cv_name}:PV`]?.value;
                const opLo = tags[`${c.cv_name}:LowLimit`]?.value;
                const opHi = tags[`${c.cv_name}:HighLimit`]?.value;
                const tripped = Boolean(liveCv?.tripped);
                return (
                  <tr
                    key={c.cv_name}
                    className={
                      tripped
                        ? 'bg-red-950/30'
                        : c.protect
                          ? 'bg-amber-950/10 hover:bg-slate-800/30'
                          : 'hover:bg-slate-800/20 opacity-80'
                    }
                  >
                    <td className="px-3 py-2 text-center">
                      <input
                        type="checkbox"
                        checked={c.protect}
                        onChange={(e) => updateCv(c.cv_name, { protect: e.target.checked })}
                        className="w-4 h-4 accent-amber-500 rounded border-slate-600 bg-slate-950 cursor-pointer"
                      />
                    </td>
                    <td className="px-3 py-2">
                      <div className="font-mono font-bold text-slate-100">{c.cv_name}</div>
                      {descriptions[c.cv_name] && (
                        <div className="text-[10px] text-slate-500 truncate max-w-[200px]">
                          {descriptions[c.cv_name]}
                        </div>
                      )}
                    </td>
                    <td className="px-3 py-2 text-right font-mono text-sky-300">
                      {fmt(livePv)}
                    </td>
                    <td className="px-3 py-2 text-right font-mono text-slate-500">
                      {fmt(opLo, 2)} .. {fmt(opHi, 2)}
                    </td>
                    <td className="px-3 py-2 text-right">
                      <input
                        type="number"
                        step="any"
                        disabled={!c.protect}
                        value={c.guard_low}
                        onChange={(e) =>
                          updateCv(c.cv_name, { guard_low: Number(e.target.value) })
                        }
                        className="w-24 bg-slate-900 border border-amber-500/40 focus:border-amber-400 focus:outline-none disabled:border-slate-800 disabled:text-slate-600 rounded px-2 py-1 text-right font-mono tabular-nums text-slate-100"
                      />
                    </td>
                    <td className="px-3 py-2 text-right">
                      <input
                        type="number"
                        step="any"
                        disabled={!c.protect}
                        value={c.guard_high}
                        onChange={(e) =>
                          updateCv(c.cv_name, { guard_high: Number(e.target.value) })
                        }
                        className="w-24 bg-slate-900 border border-amber-500/40 focus:border-amber-400 focus:outline-none disabled:border-slate-800 disabled:text-slate-600 rounded px-2 py-1 text-right font-mono tabular-nums text-slate-100"
                      />
                    </td>
                    <td className="px-3 py-2 text-center">
                      {!c.protect ? (
                        <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-slate-800 text-slate-500">
                          Free
                        </span>
                      ) : tripped ? (
                        <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-red-900/70 text-red-200 border border-red-500/40">
                          Guard Tripped
                        </span>
                      ) : (
                        <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase bg-emerald-950/60 text-emerald-300 border border-emerald-500/30">
                          Protected
                        </span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
};
