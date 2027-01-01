import React, { useEffect, useMemo, useState } from 'react';
import { useTagStore } from '../store/tagStore';
import { useWriteNode } from '../hooks/useWriteNode';
import { hasRoleAtLeast, type UserRole } from '../lib/api';

interface CalcsTabProps {
  systemPrefix: string;
  wsRef: React.RefObject<WebSocket | null>;
  cvList: string[];
  mvList: string[];
  dvList: string[];
  currentRole: UserRole;
}

type CalcPhase = 'PreSolve' | 'PostSolve';

type CalcTargetKind =
  | 'Scratch'
  | 'CvPv'
  | 'CvLowLimit'
  | 'CvHighLimit'
  | 'CvRankHigh'
  | 'CvRankLow'
  | 'MvLowLimit'
  | 'MvHighLimit'
  | 'MvLpCost'
  | 'MvTarget'
  | 'MvWeight'
  | 'MvMaxUp'
  | 'MvMaxDn'
  | 'MvEnabled';

interface CalcRule {
  seq: number;
  enabled: boolean;
  name: string;
  phase: CalcPhase;
  target_kind: CalcTargetKind;
  target_tag: string;
  expression: string;
  description: string;
}

interface CalcRuleStatus {
  seq: number;
  name: string;
  phase: string;
  target: string;
  enabled: boolean;
  ok: boolean;
  value?: number | null;
  error?: string | null;
}

interface UserEntryConfig {
  name: string;
  description?: string;
  units?: string;
  default_value: number;
  min_value: number;
  max_value: number;
  operator_editable: boolean;
}

const PRE_SOLVE_TARGET_KINDS: Array<{ value: CalcTargetKind; label: string }> = [
  { value: 'Scratch', label: 'Calc Variable' },
  { value: 'CvPv', label: 'CV:PV (Derived)' },
  { value: 'CvLowLimit', label: 'CV:LowLimit' },
  { value: 'CvHighLimit', label: 'CV:HighLimit' },
  { value: 'CvRankHigh', label: 'CV:RankHigh' },
  { value: 'CvRankLow', label: 'CV:RankLow' },
  { value: 'MvLowLimit', label: 'MV:LowLimit' },
  { value: 'MvHighLimit', label: 'MV:HighLimit' },
  { value: 'MvLpCost', label: 'MV:LpCost' },
  { value: 'MvTarget', label: 'MV:Target' },
  { value: 'MvWeight', label: 'MV:Weight' },
  { value: 'MvMaxUp', label: 'MV:MaxUp' },
  { value: 'MvMaxDn', label: 'MV:MaxDn' },
  { value: 'MvEnabled', label: 'MV:Enabled' },
];

const POST_SOLVE_TARGET_KINDS: Array<{ value: CalcTargetKind; label: string }> = [
  { value: 'Scratch', label: 'Calc Variable (KPI)' },
];

const isCvKind = (k: CalcTargetKind) =>
  k === 'CvPv' ||
  k === 'CvLowLimit' ||
  k === 'CvHighLimit' ||
  k === 'CvRankHigh' ||
  k === 'CvRankLow';

const isMvKind = (k: CalcTargetKind) =>
  k === 'MvLowLimit' ||
  k === 'MvHighLimit' ||
  k === 'MvLpCost' ||
  k === 'MvTarget' ||
  k === 'MvWeight' ||
  k === 'MvMaxUp' ||
  k === 'MvMaxDn' ||
  k === 'MvEnabled';

const cleanName = (raw: string): string => {
  const s = raw.trim().replace(/[^a-zA-Z0-9_-]/g, '_');
  return s || 'Entry';
};

const normalizeRule = (r: Partial<CalcRule>, idx: number): CalcRule => {
  const phase: CalcPhase = r.phase === 'PostSolve' ? 'PostSolve' : 'PreSolve';
  const rawKind = (r.target_kind as CalcTargetKind) || 'Scratch';
  const target_kind: CalcTargetKind = phase === 'PostSolve' ? 'Scratch' : rawKind;
  return {
    seq: Number.isFinite(Number(r.seq)) ? Math.max(0, Math.round(Number(r.seq))) : (idx + 1) * 10,
    enabled: r.enabled !== undefined ? Boolean(r.enabled) : true,
    name: typeof r.name === 'string' && r.name.trim() ? r.name : `Calc_${idx + 1}`,
    phase,
    target_kind,
    target_tag: typeof r.target_tag === 'string' ? r.target_tag : `Calc_${idx + 1}`,
    expression: typeof r.expression === 'string' ? r.expression : '0.0',
    description: typeof r.description === 'string' ? r.description : '',
  };
};

const formatTargetPreview = (r: CalcRule): string => {
  const t = r.target_tag.trim();
  switch (r.target_kind) {
    case 'Scratch': return `Calc:${t}`;
    case 'CvPv': return `${t}:PV`;
    case 'CvLowLimit': return `${t}:LowLimit`;
    case 'CvHighLimit': return `${t}:HighLimit`;
    case 'CvRankHigh': return `${t}:RankHigh`;
    case 'CvRankLow': return `${t}:RankLow`;
    case 'MvLowLimit': return `${t}:LowLimit`;
    case 'MvHighLimit': return `${t}:HighLimit`;
    case 'MvLpCost': return `${t}:LpCost`;
    case 'MvTarget': return `${t}:Target`;
    case 'MvWeight': return `${t}:Weight`;
    case 'MvMaxUp': return `${t}:MaxUp`;
    case 'MvMaxDn': return `${t}:MaxDn`;
    case 'MvEnabled': return `${t}:Enabled`;
  }
};

const FUNC_SNIPPETS: Array<{ label: string; snippet: string }> = [
  { label: 'if(c,a,b)', snippet: 'if(cond, a, b)' },
  { label: 'clamp', snippet: 'clamp(x, lo, hi)' },
  { label: 'min', snippet: 'min(a, b)' },
  { label: 'max', snippet: 'max(a, b)' },
  { label: 'abs', snippet: 'abs(x)' },
  { label: 'prev(0)', snippet: 'prev(0)' },
  { label: 'isnan', snippet: 'isnan(x)' },
  { label: 'sqrt', snippet: 'sqrt(x)' },
];

export const CalcsTab: React.FC<CalcsTabProps> = ({
  systemPrefix,
  wsRef,
  cvList,
  mvList,
  dvList,
  currentRole,
}) => {
  const canManage = hasRoleAtLeast(currentRole, 'engineer');
  const tags = useTagStore((s) => s.tags);

  const [rules, setRules] = useState<CalcRule[]>([]);
  const [dirty, setDirty] = useState<boolean>(false);
  const [feedback, setFeedback] = useState<string>('');
  const [focusedIdx, setFocusedIdx] = useState<number | null>(null);
  const [showHelper, setShowHelper] = useState<boolean>(false);
  const [userEntries, setUserEntries] = useState<UserEntryConfig[]>([]);
  const [modelFallbackRules, setModelFallbackRules] = useState<CalcRule[] | null>(null);

  const rawCfgJson = tags[`${systemPrefix}:CalcConfig`]?.value;
  const rawStatusJson = tags[`${systemPrefix}:CalcStatus`]?.value;

  const { isWriting, write: writeCalcConfig } = useWriteNode(
    `${systemPrefix}:CalcConfig`,
    wsRef,
    {
      onSuccess: () => {
        setDirty(false);
        setFeedback('Live calculation rules applied — active on next controller scan.');
      },
      onError: (e) => setFeedback(`Failed to apply calculation rules: ${e.message}`),
    }
  );

  // Reset draft & fetch model metadata (User Entries + fallback calculations) when controller switches
  useEffect(() => {
    setDirty(false);
    setFeedback('');
    setFocusedIdx(null);
    setUserEntries([]);
    setModelFallbackRules(null);
    if (!systemPrefix) return;

    let cancelled = false;
    fetch(`/api/controller/model?controller_id=${encodeURIComponent(systemPrefix)}`)
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (cancelled || !data) return;
        const ues = Array.isArray(data.user_entries) ? (data.user_entries as UserEntryConfig[]) : [];
        setUserEntries(ues);
        if (Array.isArray(data.calculations)) {
          setModelFallbackRules(
            data.calculations.map((r: Partial<CalcRule>, idx: number) => normalizeRule(r, idx))
          );
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [systemPrefix]);

  // Hydrate draft from live OPC UA <Ctrl>:CalcConfig (unless user has unsaved edits)
  useEffect(() => {
    if (dirty) return;
    if (typeof rawCfgJson === 'string' && rawCfgJson.trim().startsWith('[')) {
      try {
        const parsed = JSON.parse(rawCfgJson);
        if (Array.isArray(parsed)) {
          setRules(parsed.map((r: Partial<CalcRule>, idx: number) => normalizeRule(r, idx)));
          return;
        }
      } catch {
        // fall through
      }
    }
    if (modelFallbackRules) {
      setRules(modelFallbackRules);
    } else {
      setRules([]);
    }
  }, [rawCfgJson, modelFallbackRules, dirty, systemPrefix]);

  // Parse live <Ctrl>:CalcStatus telemetry
  const liveStatuses: CalcRuleStatus[] = useMemo(() => {
    if (typeof rawStatusJson !== 'string' || !rawStatusJson.trim().startsWith('[')) return [];
    try {
      const parsed = JSON.parse(rawStatusJson);
      return Array.isArray(parsed) ? (parsed as CalcRuleStatus[]) : [];
    } catch {
      return [];
    }
  }, [rawStatusJson]);

  const findLiveStatus = (r: CalcRule): CalcRuleStatus | undefined => {
    const tgt = formatTargetPreview(r);
    return (
      liveStatuses.find(
        (s) => s.name === r.name && s.seq === r.seq && s.target === tgt
      ) ||
      liveStatuses.find((s) => s.name === r.name && s.target === tgt) ||
      liveStatuses.find((s) => s.name === r.name)
    );
  };

  const preCount = rules.filter((r) => r.phase === 'PreSolve').length;
  const postCount = rules.filter((r) => r.phase === 'PostSolve').length;
  const errorCount = liveStatuses.filter((s) => s.enabled && !s.ok).length;

  const updateRule = (idx: number, patch: Partial<CalcRule>) => {
    setRules((prev) =>
      prev.map((r, i) => {
        if (i !== idx) return r;
        const next: CalcRule = { ...r, ...patch };
        if (next.phase === 'PostSolve') {
          next.target_kind = 'Scratch';
        }
        // Auto-seed target_tag when switching target kind category
        if (patch.target_kind && patch.target_kind !== r.target_kind) {
          if (isCvKind(patch.target_kind) && !cvList.includes(next.target_tag)) {
            next.target_tag = cvList[0] ?? '';
          } else if (isMvKind(patch.target_kind) && !mvList.includes(next.target_tag)) {
            next.target_tag = mvList[0] ?? '';
          } else if (patch.target_kind === 'Scratch' && !next.target_tag.trim()) {
            next.target_tag = `Calc_${idx + 1}`;
          }
        }
        return next;
      })
    );
    setDirty(true);
    setFeedback('');
  };

  const addRule = (phase: CalcPhase) => {
    const maxSeq = rules.reduce((m, r) => Math.max(m, r.seq), 0);
    const nextIdx = rules.length + 1;
    const newRule: CalcRule = {
      seq: maxSeq + 10,
      enabled: true,
      name: phase === 'PreSolve' ? `PreCalc_${nextIdx}` : `PostKPI_${nextIdx}`,
      phase,
      target_kind: 'Scratch',
      target_tag: phase === 'PreSolve' ? `Calc_${nextIdx}` : `KPI_${nextIdx}`,
      expression: '0.0',
      description: '',
    };
    setRules((prev) => [...prev, newRule]);
    setFocusedIdx(rules.length);
    setDirty(true);
    setFeedback('');
  };

  const duplicateRule = (idx: number) => {
    const src = rules[idx];
    if (!src) return;
    const copy: CalcRule = {
      ...src,
      seq: src.seq + 5,
      name: `${src.name}_Copy`,
      target_tag: src.target_kind === 'Scratch' ? `${src.target_tag}_Copy` : src.target_tag,
    };
    setRules((prev) => [...prev.slice(0, idx + 1), copy, ...prev.slice(idx + 1)]);
    setFocusedIdx(idx + 1);
    setDirty(true);
    setFeedback('');
  };

  const deleteRule = (idx: number) => {
    setRules((prev) => prev.filter((_, i) => i !== idx));
    setFocusedIdx(null);
    setDirty(true);
    setFeedback('');
  };

  const sortRulesBySeq = () => {
    setRules((prev) =>
      [...prev].sort((a, b) => {
        const pa = a.phase === 'PreSolve' ? 0 : 1;
        const pb = b.phase === 'PreSolve' ? 0 : 1;
        if (pa !== pb) return pa - pb;
        return a.seq - b.seq;
      })
    );
    setDirty(true);
  };

  const insertToken = (token: string) => {
    const targetIdx = focusedIdx !== null && focusedIdx < rules.length ? focusedIdx : rules.length - 1;
    if (targetIdx < 0) return;
    setRules((prev) =>
      prev.map((r, i) => {
        if (i !== targetIdx) return r;
        const expr = r.expression.trim();
        const nextExpr = expr === '' || expr === '0.0' ? token : `${r.expression} ${token}`;
        return { ...r, expression: nextExpr };
      })
    );
    setDirty(true);
  };

  const handleDiscard = () => {
    setDirty(false);
    setFeedback('Reverted unsaved edits.');
  };

  const handleApplyLive = () => {
    if (!canManage || isWriting) return;
    // Basic client-side sanity check before pushing
    for (const r of rules) {
      if (!r.enabled) continue;
      if (!r.expression.trim()) {
        setFeedback(`Cannot apply: rule "${r.name}" has an empty expression.`);
        return;
      }
      if (!r.target_tag.trim()) {
        setFeedback(`Cannot apply: rule "${r.name}" has an empty target tag.`);
        return;
      }
    }
    const payload = JSON.stringify(rules);
    writeCalcConfig(payload);
  };

  const hasCalcConfigNode = tags[`${systemPrefix}:CalcConfig`] !== undefined;

  return (
    <div className="space-y-5">
      {/* HEADER BAR */}
      <div className="bg-slate-900/60 border border-slate-700/70 rounded-xl p-4 shadow-lg">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3 flex-wrap">
            <h2 className="text-sm font-extrabold tracking-wider uppercase text-slate-100">
              Online Pre/Post-Solve Calculations
            </h2>
            <span className="px-2 py-0.5 rounded text-[10px] font-bold uppercase tracking-wider bg-indigo-950/70 text-indigo-300 border border-indigo-500/40">
              Engineer Only
            </span>
            <span className="px-2 py-0.5 rounded text-[10px] font-mono bg-slate-800 text-slate-300 border border-slate-700">
              Pre-Solve: {preCount} · Post-Solve: {postCount}
            </span>
            {errorCount > 0 ? (
              <span className="px-2 py-0.5 rounded text-[10px] font-mono font-bold bg-red-950/70 text-red-300 border border-red-500/40">
                {errorCount} Runtime Error{errorCount > 1 ? 's' : ''}
              </span>
            ) : (
              <span className="px-2 py-0.5 rounded text-[10px] font-mono bg-emerald-950/60 text-emerald-300 border border-emerald-500/30">
                Engine OK
              </span>
            )}
          </div>

          <div className="flex items-center gap-2 flex-wrap">
            <button
              type="button"
              onClick={() => setShowHelper((v) => !v)}
              className={`px-2.5 py-1.5 rounded text-xs font-bold border transition ${
                showHelper
                  ? 'bg-sky-900/60 border-sky-500/50 text-sky-200'
                  : 'bg-slate-800 hover:bg-slate-700 border-slate-700 text-slate-300'
              }`}
            >
              {showHelper ? 'Hide Tag Helper' : 'Tag & Fn Helper'}
            </button>
            <button
              type="button"
              onClick={() => addRule('PreSolve')}
              disabled={!canManage}
              className="px-2.5 py-1.5 rounded text-xs font-bold bg-slate-800 hover:bg-slate-700 border border-slate-700 text-sky-300 disabled:opacity-40 transition"
            >
              + Pre-Solve
            </button>
            <button
              type="button"
              onClick={() => addRule('PostSolve')}
              disabled={!canManage}
              className="px-2.5 py-1.5 rounded text-xs font-bold bg-slate-800 hover:bg-slate-700 border border-slate-700 text-violet-300 disabled:opacity-40 transition"
            >
              + Post-Solve
            </button>
            {rules.length > 1 && (
              <button
                type="button"
                onClick={sortRulesBySeq}
                disabled={!canManage}
                className="px-2.5 py-1.5 rounded text-xs font-bold bg-slate-800 hover:bg-slate-700 border border-slate-700 text-slate-300 disabled:opacity-40 transition"
              >
                Sort Seq
              </button>
            )}
            {dirty && (
              <button
                type="button"
                onClick={handleDiscard}
                className="px-2.5 py-1.5 rounded text-xs font-bold bg-slate-800 hover:bg-slate-700 border border-slate-700 text-slate-300 transition"
              >
                Discard
              </button>
            )}
            <button
              type="button"
              onClick={handleApplyLive}
              disabled={!canManage || !dirty || isWriting}
              className={`px-3.5 py-1.5 rounded text-xs font-extrabold transition ${
                dirty && canManage
                  ? 'bg-emerald-600 hover:bg-emerald-500 text-white shadow'
                  : 'bg-slate-800 text-slate-500 border border-slate-700 cursor-not-allowed'
              }`}
            >
              {isWriting ? 'Applying...' : dirty ? 'Apply Live' : 'Synced'}
            </button>
          </div>
        </div>

        <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-slate-400">
          <span>
            Live edits hot-reload on the next <code className="text-slate-300">apc_engine</code> scan (no restart required).
            Use <span className="text-slate-200 font-semibold">Manage → Save Config</span> to archive changes into a versioned JSON snapshot.
          </span>
          {!hasCalcConfigNode && (
            <span className="text-amber-300 font-mono">
              Note: Redeploy model once to register &lt;Ctrl&gt;:CalcConfig in OPC UA if Apply Live fails.
            </span>
          )}
        </div>

        {feedback && (
          <div
            className={`mt-3 px-3 py-2 rounded text-xs font-mono border ${
              feedback.toLowerCase().includes('fail') || feedback.toLowerCase().includes('cannot')
                ? 'bg-red-950/40 border-red-500/40 text-red-200'
                : 'bg-emerald-950/40 border-emerald-500/40 text-emerald-200'
            }`}
          >
            {feedback}
          </div>
        )}
      </div>

      {/* LIVE USER ENTRIES REFERENCE STRIP */}
      {userEntries.length > 0 && (
        <div className="bg-slate-900/50 border border-slate-700/70 rounded-xl p-3.5">
          <div className="flex items-center justify-between mb-2">
            <span className="text-[11px] font-extrabold uppercase tracking-wider text-slate-300">
              Live User Entries (Edit values in Tuning tab · Click chip to insert into focused expression)
            </span>
            <span className="text-[10px] font-mono text-slate-500">{userEntries.length} configured</span>
          </div>
          <div className="flex flex-wrap gap-2">
            {userEntries.map((ue) => {
              const cn = cleanName(ue.name);
              const nodeId = `${systemPrefix}:${ue.operator_editable ? 'UE' : 'UE_ENG'}:${cn}`;
              const liveVal = tags[nodeId]?.value;
              const numVal = typeof liveVal === 'number' ? liveVal : ue.default_value;
              return (
                <button
                  key={nodeId}
                  type="button"
                  onClick={() => insertToken(`UE:${cn}`)}
                  title={`Click to insert UE:${cn} into the active expression`}
                  className="px-2.5 py-1 rounded-lg bg-slate-950/80 hover:bg-slate-800 border border-slate-700/80 text-xs flex items-center gap-2 transition"
                >
                  <span className="font-mono text-amber-300 font-bold">UE:{cn}</span>
                  <span className="font-mono text-emerald-300">
                    {Number.isFinite(numVal) ? numVal.toFixed(2) : '--'}
                  </span>
                  {ue.units && <span className="text-[10px] text-slate-500">{ue.units}</span>}
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* OPTIONAL CLICK-TO-INSERT TAG & FUNCTION HELPER */}
      {showHelper && (
        <div className="bg-slate-900/70 border border-sky-500/30 rounded-xl p-3.5 space-y-2.5 text-xs">
          <div className="flex items-center justify-between">
            <span className="font-bold text-sky-300 uppercase tracking-wider text-[11px]">
              Quick Insert {focusedIdx !== null && rules[focusedIdx] ? `→ Rule "${rules[focusedIdx].name}"` : '(focus an expression first)'}
            </span>
          </div>
          <div className="flex flex-wrap gap-1.5 items-center">
            <span className="text-[10px] font-bold uppercase text-slate-500 mr-1">Functions:</span>
            {FUNC_SNIPPETS.map((f) => (
              <button
                key={f.label}
                type="button"
                onClick={() => insertToken(f.snippet)}
                className="px-2 py-0.5 rounded bg-slate-950 hover:bg-slate-800 border border-slate-700 font-mono text-[11px] text-indigo-300 transition"
              >
                {f.label}
              </button>
            ))}
          </div>
          {cvList.length > 0 && (
            <div className="flex flex-wrap gap-1.5 items-center">
              <span className="text-[10px] font-bold uppercase text-slate-500 mr-1">CV PVs:</span>
              {cvList.map((cv) => (
                <button
                  key={cv}
                  type="button"
                  onClick={() => insertToken(`${cv}:PV`)}
                  className="px-2 py-0.5 rounded bg-slate-950 hover:bg-slate-800 border border-slate-700 font-mono text-[11px] text-emerald-300 transition"
                >
                  {cv}:PV
                </button>
              ))}
            </div>
          )}
          {mvList.length > 0 && (
            <div className="flex flex-wrap gap-1.5 items-center">
              <span className="text-[10px] font-bold uppercase text-slate-500 mr-1">MV SPs:</span>
              {mvList.map((mv) => (
                <button
                  key={mv}
                  type="button"
                  onClick={() => insertToken(`${mv}:SP`)}
                  className="px-2 py-0.5 rounded bg-slate-950 hover:bg-slate-800 border border-slate-700 font-mono text-[11px] text-sky-300 transition"
                >
                  {mv}:SP
                </button>
              ))}
            </div>
          )}
          {dvList.length > 0 && (
            <div className="flex flex-wrap gap-1.5 items-center">
              <span className="text-[10px] font-bold uppercase text-slate-500 mr-1">DV PVs:</span>
              {dvList.map((dv) => (
                <button
                  key={dv}
                  type="button"
                  onClick={() => insertToken(`${dv}:PV`)}
                  className="px-2 py-0.5 rounded bg-slate-950 hover:bg-slate-800 border border-slate-700 font-mono text-[11px] text-amber-300 transition"
                >
                  {dv}:PV
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {/* CALCULATION RULES LIST */}
      {rules.length === 0 ? (
        <div className="bg-slate-900/40 border border-dashed border-slate-700 rounded-xl p-10 text-center space-y-2">
          <div className="text-sm font-bold text-slate-300">No Online Calculations Configured</div>
          <p className="text-xs text-slate-500 max-w-xl mx-auto">
            Add Pre-Solve rules to compute derived CV PVs, dynamic coupled limits, conditional LP costs, or MV service logic before DMC solves — or Post-Solve rules for live KPIs.
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          {rules.map((rule, idx) => {
            const st = findLiveStatus(rule);
            const hasErr = Boolean(st && st.enabled && !st.ok);
            const targetKinds =
              rule.phase === 'PostSolve' ? POST_SOLVE_TARGET_KINDS : PRE_SOLVE_TARGET_KINDS;
            const isFocused = focusedIdx === idx;

            return (
              <div
                key={idx}
                onClick={() => setFocusedIdx(idx)}
                className={`rounded-xl border p-3.5 space-y-2.5 transition ${
                  hasErr
                    ? 'bg-red-950/20 border-red-500/50'
                    : isFocused
                      ? 'bg-slate-900/80 border-indigo-500/50'
                      : !rule.enabled
                        ? 'bg-slate-900/30 border-slate-800 opacity-70'
                        : 'bg-slate-900/60 border-slate-700/70'
                }`}
              >
                {/* ROW 1: Controls + Target + Live Readout */}
                <div className="flex flex-wrap items-center gap-2">
                  <label className="flex items-center gap-1.5 text-xs text-slate-300 cursor-pointer select-none">
                    <input
                      type="checkbox"
                      checked={rule.enabled}
                      disabled={!canManage}
                      onChange={(e) => updateRule(idx, { enabled: e.target.checked })}
                      className="rounded border-slate-600 bg-slate-950 text-indigo-500 focus:ring-indigo-500"
                    />
                    <span className="text-[10px] font-bold uppercase text-slate-400">On</span>
                  </label>

                  <div className="flex items-center gap-1">
                    <span className="text-[10px] font-mono text-slate-500">Seq</span>
                    <input
                      type="number"
                      value={rule.seq}
                      disabled={!canManage}
                      onChange={(e) =>
                        updateRule(idx, { seq: Math.max(0, Math.round(Number(e.target.value) || 0)) })
                      }
                      className="w-14 bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs font-mono text-slate-200 text-right"
                    />
                  </div>

                  <input
                    type="text"
                    value={rule.name}
                    disabled={!canManage}
                    onChange={(e) => updateRule(idx, { name: e.target.value })}
                    placeholder="Rule Name"
                    className="w-44 bg-slate-950 border border-slate-700 rounded px-2.5 py-1 text-xs font-bold text-slate-100"
                  />

                  <select
                    value={rule.phase}
                    disabled={!canManage}
                    onChange={(e) => updateRule(idx, { phase: e.target.value as CalcPhase })}
                    className="bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs font-bold text-slate-200"
                  >
                    <option value="PreSolve">Pre-Solve</option>
                    <option value="PostSolve">Post-Solve</option>
                  </select>

                  <span className="text-slate-500 font-mono text-xs">→</span>

                  <select
                    value={rule.target_kind}
                    disabled={!canManage}
                    onChange={(e) =>
                      updateRule(idx, { target_kind: e.target.value as CalcTargetKind })
                    }
                    className="bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs text-sky-300 font-mono"
                  >
                    {targetKinds.map((k) => (
                      <option key={k.value} value={k.value}>
                        {k.label}
                      </option>
                    ))}
                  </select>

                  {isCvKind(rule.target_kind) ? (
                    <select
                      value={rule.target_tag}
                      disabled={!canManage}
                      onChange={(e) => updateRule(idx, { target_tag: e.target.value })}
                      className="bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs font-mono text-emerald-300"
                    >
                      {!cvList.includes(rule.target_tag) && (
                        <option value={rule.target_tag}>{rule.target_tag || '-- Select CV --'}</option>
                      )}
                      {cvList.map((cv) => (
                        <option key={cv} value={cv}>
                          {cv}
                        </option>
                      ))}
                    </select>
                  ) : isMvKind(rule.target_kind) ? (
                    <select
                      value={rule.target_tag}
                      disabled={!canManage}
                      onChange={(e) => updateRule(idx, { target_tag: e.target.value })}
                      className="bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs font-mono text-sky-300"
                    >
                      {!mvList.includes(rule.target_tag) && (
                        <option value={rule.target_tag}>{rule.target_tag || '-- Select MV --'}</option>
                      )}
                      {mvList.map((mv) => (
                        <option key={mv} value={mv}>
                          {mv}
                        </option>
                      ))}
                    </select>
                  ) : (
                    <input
                      type="text"
                      value={rule.target_tag}
                      disabled={!canManage}
                      onChange={(e) => updateRule(idx, { target_tag: e.target.value })}
                      placeholder="Output tag name"
                      className="w-36 bg-slate-950 border border-slate-700 rounded px-2 py-1 text-xs font-mono text-violet-300"
                    />
                  )}

                  {/* LIVE VALUE / STATUS BADGE */}
                  <div className="ml-auto flex items-center gap-2">
                    <div
                      className={`px-2.5 py-1 rounded font-mono text-xs font-bold border ${
                        !rule.enabled
                          ? 'bg-slate-950 border-slate-800 text-slate-500'
                          : st?.ok && typeof st.value === 'number'
                            ? 'bg-emerald-950/60 border-emerald-500/40 text-emerald-300'
                            : hasErr
                              ? 'bg-red-950/60 border-red-500/40 text-red-300'
                              : 'bg-slate-950 border-slate-800 text-slate-400'
                      }`}
                    >
                      {!rule.enabled
                        ? 'OFF'
                        : st?.ok && typeof st.value === 'number'
                          ? `= ${st.value.toFixed(4)}`
                          : hasErr
                            ? 'ERR'
                            : dirty
                              ? 'PENDING'
                              : '--'}
                    </div>

                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        duplicateRule(idx);
                      }}
                      disabled={!canManage}
                      title="Duplicate rule"
                      className="px-2 py-1 rounded text-[11px] font-bold bg-slate-800 hover:bg-slate-700 text-slate-300 border border-slate-700 disabled:opacity-40 transition"
                    >
                      Copy
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        deleteRule(idx);
                      }}
                      disabled={!canManage}
                      title="Delete rule"
                      className="px-2 py-1 rounded text-[11px] font-bold bg-slate-800 hover:bg-red-900/70 text-slate-300 hover:text-red-200 border border-slate-700 transition"
                    >
                      Delete
                    </button>
                  </div>
                </div>

                {/* ROW 2: Expression & Description */}
                <div className="grid grid-cols-1 lg:grid-cols-12 gap-2">
                  <div className="lg:col-span-8 flex items-center gap-2">
                    <span className="text-[10px] font-mono uppercase text-slate-500 shrink-0">
                      Expr
                    </span>
                    <input
                      type="text"
                      value={rule.expression}
                      disabled={!canManage}
                      onFocus={() => setFocusedIdx(idx)}
                      onChange={(e) => updateRule(idx, { expression: e.target.value })}
                      placeholder="e.g. clamp(TI_FEED_PV:PV * 0.8 + UE:Offset, 10, 90)"
                      className="w-full bg-slate-950 border border-slate-700 focus:border-indigo-500 rounded px-2.5 py-1.5 text-xs font-mono text-sky-200"
                    />
                  </div>
                  <div className="lg:col-span-4 flex items-center gap-2">
                    <span className="text-[10px] font-mono uppercase text-slate-500 shrink-0">
                      Note
                    </span>
                    <input
                      type="text"
                      value={rule.description}
                      disabled={!canManage}
                      onChange={(e) => updateRule(idx, { description: e.target.value })}
                      placeholder="Optional engineering note..."
                      className="w-full bg-slate-950 border border-slate-700 rounded px-2.5 py-1.5 text-xs text-slate-300"
                    />
                  </div>
                </div>

                {/* RUNTIME ERROR BANNER */}
                {hasErr && st?.error && (
                  <div className="px-2.5 py-1.5 rounded bg-red-950/50 border border-red-500/40 text-[11px] font-mono text-red-200">
                    Evaluation Error: {st.error}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};
