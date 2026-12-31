import React, { useState, useEffect } from 'react';
import { useTagStore } from '../store/tagStore';
import { useWriteNode } from '../hooks/useWriteNode';
import { DeploymentPanel } from './DeploymentPanel';
import { hasRoleAtLeast, type UserRole } from '../lib/api';

interface ManageTabProps {
  systemPrefix: string;
  wsRef: React.RefObject<WebSocket | null>;
  cvList: string[];
  mvList: string[];
  dvList: string[];
  currentRole: UserRole;
  onDeployed?: () => void;
}

export const ManageTab: React.FC<ManageTabProps> = ({ 
  systemPrefix,
  wsRef,
  currentRole,
  onDeployed
}) => {
  const canManage = hasRoleAtLeast(currentRole, 'engineer');
  const canResetInterlocks = hasRoleAtLeast(currentRole, 'operator');
  const tags = useTagStore(s => s.tags);
  const [modelSampleTime, setModelSampleTime] = useState<number>(0);
  
  const { isWriting: isSaving, write: writeSaveConfig } = useWriteNode(
    `${systemPrefix}:SaveConfiguration`,
    wsRef,
    {
      onSuccess: () => console.log('✅ Configuration saved successfully')
    }
  );
  const { isWriting: isResettingInterlocks, write: writeResetInterlocks } = useWriteNode(
    `${systemPrefix}:ResetInterlocks`,
    wsRef,
  );
  
  // Fetch model to get sample time
  useEffect(() => {
    const fetchModel = async () => {
      if (!systemPrefix) return;
      try {
        const res = await fetch(`/api/controller/model?controller_id=${encodeURIComponent(systemPrefix)}`);
        if (res.ok) {
          const data = await res.json();
          const ts = data?.tuning?.sample_time ?? data?.sample_time;
          if (typeof ts === 'number' && ts > 0) {
            setModelSampleTime(ts);
          }
        }
      } catch (err) {
        console.error('Failed to fetch model:', err);
      }
    };
    fetchModel();
  }, [systemPrefix]);
  
  const handleSaveConfiguration = () => {
    if (!isSaving) {
      writeSaveConfig(true);
      console.log("💾 Save configuration triggered");
    }
  };

  // Helper to format values
  const formatValue = (value: any): string => {
    if (value === undefined || value === null) return "--";
    if (typeof value === "number") return value.toFixed(2);
    return String(value);
  };

  // Helper to format timestamp
  const formatTimestamp = (timestamp: string | undefined): string => {
    if (!timestamp) return "--";
    try {
      return new Date(timestamp).toLocaleString();
    } catch {
      return timestamp;
    }
  };

  // Helper to safely get numeric value from tag
  const getNumericValue = (tagValue: any): number => {
    if (typeof tagValue === 'number') return tagValue;
    if (typeof tagValue === 'string') return parseFloat(tagValue) || 0;
    return 0;
  };

  // Check if execution time is concerning (warn if > 50% of sample time)
  const executionTimeMs = getNumericValue(tags[`${systemPrefix}:ExecutionTimeMs`]?.value);
  const sampleTimeS = modelSampleTime;
  const thresholdMs = sampleTimeS * 1000 * 0.5;
  const isExecutionTimeConcerning = sampleTimeS > 0 && executionTimeMs > thresholdMs;

  const ctrlStatus = String(tags[`${systemPrefix}:ControllerStatus`]?.value ?? '--');
  const whyOff = String(tags[`${systemPrefix}:WhyOff`]?.value ?? '--');
  const feasibleVal = tags[`${systemPrefix}:Feasible`]?.value;
  const activeConstraints = tags[`${systemPrefix}:ActiveConstraints`]?.value;
  const robustness = tags[`${systemPrefix}:Robustness`]?.value;
  const lastRunTime = tags[`${systemPrefix}:LastRunTime`]?.value;
  const activeInterlocksCount = Number(tags[`${systemPrefix}:ActiveInterlocks`]?.value ?? 0);
  const rawInterlockJson = tags[`${systemPrefix}:InterlockStatus`]?.value;
  const interlockRules: Array<{
    name: string;
    enabled: boolean;
    scope: string;
    target: string;
    action: string;
    condition_summary: string;
    condition_true: boolean;
    tripped: boolean;
    latched: boolean;
    latched_hold: boolean;
    on_delay_sec: number;
    on_elapsed_sec: number;
    why_off: string;
  }> = (() => {
    if (typeof rawInterlockJson !== 'string' || !rawInterlockJson.trim()) return [];
    try {
      const parsed = JSON.parse(rawInterlockJson);
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  })();
  const hasLatchedInterlock = interlockRules.some(r => r.latched_hold);
  const opModeNum = Number(tags[`${systemPrefix}:OperatingMode`]?.value ?? 0);

  return (
    <div className="space-y-4 animate-in fade-in duration-300">
      
      {/* OVERALL STATUS BANNER */}
      <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
        <div className="p-4">
          <div className="flex flex-wrap items-center justify-between gap-4">
            <div className="flex items-center gap-4">
              <div className="text-4xl text-slate-300">
                {feasibleVal === false ? '✕' : tags[`${systemPrefix}:SolverStatus`]?.value === 1 ? '✓' : tags[`${systemPrefix}:SolverStatus`]?.value === 0 ? '◐' : '○'}
              </div>
              <div>
                <div className="text-xs uppercase tracking-wider text-slate-400 font-bold">Controller Status</div>
                <div className="text-2xl font-bold text-slate-100 flex items-center gap-3">
                  <span>{ctrlStatus !== '--' ? ctrlStatus : (tags[`${systemPrefix}:SolverStatus`]?.value === 1 ? 'Optimal' : 'Standby')}</span>
                  {feasibleVal === false && (
                    <span className="text-xs px-2 py-0.5 rounded bg-red-900/50 border border-red-500/40 text-red-300 uppercase">Infeasible</span>
                  )}
                </div>
                {whyOff && whyOff !== '--' && whyOff !== 'OK' && (
                  <div className="text-xs font-mono text-amber-400 mt-1">WhyOff: {whyOff}</div>
                )}
              </div>
            </div>
            <div className="flex items-center gap-6 text-sm">
              <div className="text-center">
                <div className="text-xs text-slate-400 uppercase">Execution</div>
                <div className={`text-xl font-bold font-mono ${
                  isExecutionTimeConcerning
                    ? 'text-red-400' 
                    : 'text-emerald-400'
                }`}>
                  {formatValue(tags[`${systemPrefix}:ExecutionTimeMs`]?.value)} ms
                </div>
              </div>
              <div className="text-center">
                <div className="text-xs text-slate-400 uppercase">Constraints</div>
                <div className="text-xl font-bold font-mono text-amber-300">
                  {activeConstraints !== undefined ? String(activeConstraints) : '--'}
                </div>
              </div>
              <div className="text-center">
                <div className="text-xs text-slate-400 uppercase">Robustness</div>
                <div className="text-xl font-bold font-mono text-emerald-300">
                  {formatValue(robustness)}
                </div>
              </div>
              <div className="text-center">
                <div className="text-xs text-slate-400 uppercase">Objective</div>
                <div className="text-xl font-bold font-mono text-blue-400">
                  {formatValue(tags[`${systemPrefix}:ObjectiveFunction`]?.value)}
                </div>
              </div>
              <div className="text-center">
                <div className="text-xs text-slate-400 uppercase">Mode</div>
                <div className="text-xl font-bold">
                  {opModeNum === 3 ? (
                    <span className="text-violet-400">Identify</span>
                  ) : opModeNum === 2 ? (
                    <span className="text-emerald-400">Closed Loop</span>
                  ) : opModeNum === 1 ? (
                    <span className="text-blue-400">Open Loop</span>
                  ) : (
                    <span className="text-slate-500">Off</span>
                  )}
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* TWO COLUMN LAYOUT */}
      <div className="grid grid-cols-2 gap-4">
        
        {/* LEFT COLUMN: MODEL DEPLOYMENT */}
        <div className="space-y-4">
          <DeploymentPanel 
            filterId={systemPrefix} 
            onSaveConfig={canManage ? handleSaveConfiguration : undefined}
            isSaving={isSaving}
            canManage={canManage}
            onDeployed={onDeployed}
          />
        </div>

        {/* RIGHT COLUMN: HEALTH METRICS */}
        <div className="space-y-4">
          
          {/* HEALTH METRICS */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700">
              <h3 className="font-extrabold text-slate-100 text-xs tracking-wide uppercase">
                ❤️ Controller Health
              </h3>
            </div>

            <div className="p-4 space-y-3">
              {/* Solver Status - Prominent */}
              <div className="p-4 bg-slate-800/60 rounded-lg border-2 border-slate-700">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-[10px] font-bold text-slate-400 uppercase mb-1">Solver Status</div>
                    <div className="text-xl font-bold">
                      {tags[`${systemPrefix}:SolverStatus`]?.value === 1 ? (
                        <span className="text-emerald-400">✓ Optimal</span>
                      ) : tags[`${systemPrefix}:SolverStatus`]?.value === 0 ? (
                        <span className="text-blue-400">✓ Solved</span>
                      ) : (
                        <span className="text-slate-400">? Unknown</span>
                      )}
                    </div>
                  </div>
                  <div className="text-5xl opacity-20">
                    {tags[`${systemPrefix}:SolverStatus`]?.value === 1 ? '✓' : '◐'}
                  </div>
                </div>
              </div>

              {/* Metrics Grid */}
              <div className="grid grid-cols-2 gap-2">
                <div className="p-3 bg-slate-800/50 rounded border border-slate-700">
                  <div className="text-[9px] font-bold text-slate-400 uppercase mb-1">Execution Time</div>
                  <div className={`text-lg font-bold font-mono ${
                    isExecutionTimeConcerning
                      ? 'text-red-400'
                      : 'text-emerald-400'
                  }`}>
                    {formatValue(tags[`${systemPrefix}:ExecutionTimeMs`]?.value)} ms
                  </div>
                  {isExecutionTimeConcerning && (
                    <div className="text-[8px] text-red-400 mt-1">⚠️ High load!</div>
                  )}
                </div>

                <div className="p-3 bg-slate-800/50 rounded border border-slate-700/50">
                  <div className="text-[9px] font-bold text-slate-400 uppercase mb-1">Objective</div>
                  <div className="text-lg font-bold font-mono text-indigo-400">
                    {formatValue(tags[`${systemPrefix}:ObjectiveFunction`]?.value)}
                  </div>
                </div>

                <div className="p-3 bg-slate-800/50 rounded border border-slate-700/50">
                  <div className="text-[9px] font-bold text-slate-400 uppercase mb-1">Last Run Time</div>
                  <div className="text-[10px] font-mono text-slate-300">
                    {lastRunTime ? formatTimestamp(String(lastRunTime)) : '--'}
                  </div>
                </div>

                <div className="p-3 bg-slate-800/50 rounded border border-slate-700/50">
                  <div className="text-[9px] font-bold text-slate-400 uppercase mb-1">Last Heartbeat</div>
                  <div className="text-[10px] font-mono text-slate-300">
                    {formatTimestamp(tags[`${systemPrefix}:Heartbeat`]?.timestamp)}
                  </div>
                </div>
              </div>
            </div>
          </div>

          {/* PHASE-0 INTERLOCKS & PERMISSIVES */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className={`px-4 py-2 border-b-2 flex items-center justify-between ${
              activeInterlocksCount > 0
                ? 'bg-red-950/50 border-red-500/40'
                : 'bg-slate-800/80 border-slate-700'
            }`}>
              <h3 className="font-extrabold text-slate-100 text-xs tracking-wide uppercase flex items-center gap-2">
                <span>Phase-0 Interlocks</span>
                <span className={`px-1.5 py-0.5 rounded text-[10px] font-mono ${
                  activeInterlocksCount > 0
                    ? 'bg-red-900/70 text-red-200 border border-red-500/40'
                    : 'bg-emerald-950/60 text-emerald-300 border border-emerald-500/30'
                }`}>
                  {activeInterlocksCount} Active / {interlockRules.length}
                </span>
              </h3>
              {hasLatchedInterlock && canResetInterlocks && (
                <button
                  onClick={() => !isResettingInterlocks && writeResetInterlocks(true)}
                  disabled={isResettingInterlocks}
                  className="px-2.5 py-1 rounded text-[11px] font-bold bg-amber-600 hover:bg-amber-500 disabled:opacity-50 text-white transition"
                >
                  {isResettingInterlocks ? 'Resetting...' : 'Reset Latched'}
                </button>
              )}
            </div>
            <div className="p-4 space-y-2">
              {interlockRules.length === 0 ? (
                <div className="text-xs text-slate-500 italic">
                  No Phase-0 interlocks configured in this model (configure in Model Studio → Configuration).
                </div>
              ) : (
                interlockRules.map((r, idx) => (
                  <div
                    key={`${r.name}-${idx}`}
                    className={`p-2.5 rounded border text-xs ${
                      r.tripped
                        ? 'bg-red-950/30 border-red-500/40'
                        : r.condition_true
                          ? 'bg-amber-950/30 border-amber-500/40'
                          : 'bg-slate-800/40 border-slate-700/70'
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-bold text-slate-200">{r.name}</span>
                      <span className={`px-1.5 py-0.5 rounded text-[10px] font-mono uppercase font-bold ${
                        !r.enabled
                          ? 'bg-slate-800 text-slate-500'
                          : r.tripped
                            ? 'bg-red-900/70 text-red-200'
                            : r.condition_true
                              ? 'bg-amber-900/70 text-amber-200'
                              : 'bg-emerald-950/60 text-emerald-300'
                      }`}>
                        {!r.enabled
                          ? 'Disabled'
                          : r.latched_hold
                            ? 'Latched'
                            : r.tripped
                              ? 'Tripped'
                              : r.condition_true
                                ? `Delay ${Math.round(r.on_elapsed_sec)}/${Math.round(r.on_delay_sec)}s`
                                : 'Armed'}
                      </span>
                    </div>
                    <div className="text-[11px] font-mono text-slate-400 mt-1">
                      IF {r.condition_summary} → {r.scope}{r.target ? ` (${r.target})` : ''}: {r.action}
                    </div>
                    {r.tripped && r.why_off && (
                      <div className="text-[11px] font-mono text-amber-300 mt-1">
                        WhyOff: {r.why_off}
                      </div>
                    )}
                  </div>
                ))
              )}
            </div>
          </div>

        </div>
      </div>

    </div>
  );
};
