import React, { useEffect, useState } from 'react';
import { ValueEditorModal } from './ValueEditorModal';
import { useTagStore } from '../store/tagStore';
import { useWriteNode } from '../hooks/useWriteNode';
import type { UserRole } from '../lib/api';

interface TuningTabProps {
  cvList: string[];
  mvList: string[];
  dvList: string[];
  descriptions: Record<string, string>;
  wsRef: React.RefObject<WebSocket | null>;
  systemPrefix: string;
  currentRole: UserRole;
}

type TuningSubTab = 'limits' | 'advanced';
type WriteScope = 'operational' | 'engineering' | 'safety';

const deniedReasonForTuningWrite = (role: UserRole, scope: WriteScope): string | null => {
  if (role === 'admin' || role === 'engineer') return null;
  if (role === 'viewer') return 'viewer role is read-only';
  if (role === 'operator') {
    if (scope === 'safety') return 'operator cannot edit safety limits (LowLow / HighHigh)';
    if (scope === 'engineering') return 'operator cannot edit engineering tuning parameters (engineer/admin required)';
  }
  return null;
};

interface EditingField {
  nodeId: string;
  title: string;
  currentValue: number;
  unit?: string;
}

interface CvMeta {
  disturbanceModel: string;
  isIntegrating: boolean;
  analyzerDelayMin: number;
  isIntermittent: boolean;
}

interface MvMeta {
  optMode: string;
}

interface UserEntryMeta {
  name: string;
  cleanName: string;
  description: string;
  units: string;
  defaultValue: number;
  minValue: number;
  maxValue: number;
  operatorEditable: boolean;
}

interface ModelMeta {
  sampleTime?: number;
  cvs: Record<string, CvMeta>;
  mvs: Record<string, MvMeta>;
  userEntries: UserEntryMeta[];
}

const formatNumber = (value: any, decimals = 2): string => {
  if (value === undefined || value === null) return '--';
  if (typeof value === 'number' && Number.isFinite(value)) return value.toFixed(decimals);
  return String(value);
};

const formatRank = (value: any): string => {
  if (value === undefined || value === null) return '--';
  const n = Number(value);
  if (!Number.isFinite(n)) return '--';
  if (n >= 9999) return 'off';
  return n.toFixed(0);
};

const formatEce = (value: any): string => {
  if (value === undefined || value === null) return '--';
  const n = Number(value);
  if (!Number.isFinite(n)) return '--';
  if (n >= 1e6) return 'off';
  if (Math.abs(n) < 0.1) return n.toFixed(3);
  return n.toFixed(2);
};

const formatZeroOff = (value: any, decimals = 2): string => {
  if (value === undefined || value === null) return '--';
  const n = Number(value);
  if (!Number.isFinite(n)) return '--';
  if (Math.abs(n) < 1e-9) return 'off';
  return n.toFixed(decimals);
};

const shortObserverLabel = (model: string): string => {
  if (model === 'InputDisturbance') return 'Input Kalman';
  if (model === 'OutputRamp') return 'Ramp Kalman';
  return 'Output Step';
};

// --- CV LIMITS ROW (Sub-tab 1) ---
const CVLimitsRow: React.FC<{
  cv: string;
  description?: string;
  wsRef: React.RefObject<WebSocket | null>;
  currentRole: UserRole;
}> = ({ cv, description, wsRef, currentRole }) => {
  const lowLimit = useTagStore(s => s.tags[`${cv}:LowLimit`]?.value);
  const highLimit = useTagStore(s => s.tags[`${cv}:HighLimit`]?.value);
  const lowLowLimit = useTagStore(s => s.tags[`${cv}:LowLowLimit`]?.value);
  const highHighLimit = useTagStore(s => s.tags[`${cv}:HighHighLimit`]?.value);

  const [editingField, setEditingField] = useState<EditingField | null>(null);
  const [deniedReason, setDeniedReason] = useState<string | null>(null);

  const { isWriting, write } = useWriteNode(editingField?.nodeId || '', wsRef, {
    onSuccess: () => {
      setEditingField(null);
      setDeniedReason(null);
    },
  });

  const handleFieldClick = (nodeId: string, title: string, currentValue: any, scope: WriteScope) => {
    setDeniedReason(deniedReasonForTuningWrite(currentRole, scope));
    setEditingField({ nodeId, title, currentValue: Number(currentValue) || 0 });
  };

  const isSetpoint =
    typeof lowLimit === 'number' &&
    typeof highLimit === 'number' &&
    Math.abs(highLimit - lowLimit) < 1e-6;

  return (
    <>
      <tr className="hover:bg-slate-800/40 transition-colors group">
        <td className="px-3 py-1.5 font-mono text-[11px] text-slate-300 group-hover:text-indigo-300 transition-colors truncate">{cv}</td>
        <td className="px-2 py-1.5 text-[11px] text-slate-400 truncate">{description || '--'}</td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            className={`inline-block px-1.5 py-0.5 rounded text-[10px] font-bold uppercase tracking-wide ${
              isSetpoint
                ? 'bg-emerald-900/40 text-emerald-300 border border-emerald-500/30'
                : 'bg-sky-900/30 text-sky-300 border border-sky-500/30'
            }`}
            title="Setpoint when Low == High; Zone when Low < High"
          >
            {isSetpoint ? 'Setpoint' : 'Zone'}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:LowLowLimit`, `${cv} — Low Low Limit (Safety)`, lowLowLimit, 'safety')}
            className="inline-block cursor-pointer transition-all hover:text-rose-400 hover:scale-105 font-mono text-rose-300/80"
          >
            {formatNumber(lowLowLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:LowLimit`, `${cv} — Low Limit`, lowLimit, 'operational')}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(lowLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:HighLimit`, `${cv} — High Limit`, highLimit, 'operational')}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(highLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:HighHighLimit`, `${cv} — High High Limit (Safety)`, highHighLimit, 'safety')}
            className="inline-block cursor-pointer transition-all hover:text-rose-400 hover:scale-105 font-mono text-rose-300/80"
          >
            {formatNumber(highHighLimit)}
          </span>
        </td>
      </tr>

      {editingField && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingField(null);
            setDeniedReason(null);
          }}
          title={editingField.title}
          currentValue={editingField.currentValue}
          onConfirm={write}
          isWriting={isWriting}
          deniedReason={deniedReason}
        />
      )}
    </>
  );
};

// --- MV LIMITS & ECONOMICS ROW (Sub-tab 1) ---
const MVLimitsEconRow: React.FC<{
  mv: string;
  description?: string;
  meta?: MvMeta;
  wsRef: React.RefObject<WebSocket | null>;
  currentRole: UserRole;
}> = ({ mv, description, meta, wsRef, currentRole }) => {
  const lpCost = useTagStore(s => s.tags[`${mv}:LpCost`]?.value);
  const target = useTagStore(s => s.tags[`${mv}:Target`]?.value);
  const lowLowLimit = useTagStore(s => s.tags[`${mv}:LowLowLimit`]?.value);
  const lowLimit = useTagStore(s => s.tags[`${mv}:LowLimit`]?.value);
  const highLimit = useTagStore(s => s.tags[`${mv}:HighLimit`]?.value);
  const highHighLimit = useTagStore(s => s.tags[`${mv}:HighHighLimit`]?.value);
  const weight = useTagStore(s => s.tags[`${mv}:Weight`]?.value);

  const [editingField, setEditingField] = useState<EditingField | null>(null);
  const [deniedReason, setDeniedReason] = useState<string | null>(null);

  const { isWriting, write } = useWriteNode(editingField?.nodeId || '', wsRef, {
    onSuccess: () => {
      setEditingField(null);
      setDeniedReason(null);
    },
  });

  const handleFieldClick = (nodeId: string, title: string, currentValue: any, scope: WriteScope) => {
    setDeniedReason(deniedReasonForTuningWrite(currentRole, scope));
    setEditingField({ nodeId, title, currentValue: Number(currentValue) || 0 });
  };

  const optMode = meta?.optMode || 'MinCost';
  const optBadgeClass =
    optMode === 'Target'
      ? 'bg-violet-900/40 text-violet-300 border-violet-500/30'
      : optMode === 'MinMove'
        ? 'bg-slate-800 text-slate-300 border-slate-600'
        : 'bg-amber-900/30 text-amber-300 border-amber-500/30';

  return (
    <>
      <tr className="hover:bg-slate-800/40 transition-colors group">
        <td className="px-3 py-1.5 font-mono text-[11px] text-slate-300 group-hover:text-indigo-300 transition-colors truncate">{mv}</td>
        <td className="px-2 py-1.5 text-[11px] text-slate-400 truncate">{description || '--'}</td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            className={`inline-block px-1.5 py-0.5 rounded text-[10px] font-bold uppercase tracking-wide border ${optBadgeClass}`}
            title="Steady-state optimization mode (configured in Model Studio)"
          >
            {optMode}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:LpCost`, `${mv} — LP Cost (<0 maximize, >0 minimize)`, lpCost, 'engineering')}
            className={`inline-block cursor-pointer transition-all hover:text-amber-300 hover:scale-105 font-mono ${
              typeof lpCost === 'number' && lpCost < 0
                ? 'text-emerald-300'
                : typeof lpCost === 'number' && lpCost > 0
                  ? 'text-amber-300'
                  : 'text-slate-400'
            }`}
            title="Linear steady-state economic cost (negative = maximize, positive = minimize)"
          >
            {formatNumber(lpCost)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:Target`, `${mv} — Ideal Resting Target`, target, 'operational')}
            className={`inline-block cursor-pointer transition-all hover:text-violet-300 hover:scale-105 font-mono ${
              optMode === 'Target' ? 'text-violet-300 font-semibold' : 'text-slate-500'
            }`}
            title={optMode === 'Target' ? 'Active Ideal Resting Value target' : 'Stored target (used when Opt Mode is Target)'}
          >
            {formatNumber(target)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:LowLowLimit`, `${mv} — Low Low Limit (Safety)`, lowLowLimit, 'safety')}
            className="inline-block cursor-pointer transition-all hover:text-rose-400 hover:scale-105 font-mono text-rose-300/80"
          >
            {formatNumber(lowLowLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:LowLimit`, `${mv} — Low Limit`, lowLimit, 'operational')}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(lowLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:HighLimit`, `${mv} — High Limit`, highLimit, 'operational')}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(highLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:HighHighLimit`, `${mv} — High High Limit (Safety)`, highHighLimit, 'safety')}
            className="inline-block cursor-pointer transition-all hover:text-rose-400 hover:scale-105 font-mono text-rose-300/80"
          >
            {formatNumber(highHighLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:Weight`, `${mv} — Move Suppression Weight (R)`, weight, 'engineering')}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(weight)}
          </span>
        </td>
      </tr>

      {editingField && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingField(null);
            setDeniedReason(null);
          }}
          title={editingField.title}
          currentValue={editingField.currentValue}
          onConfirm={write}
          isWriting={isWriting}
          deniedReason={deniedReason}
        />
      )}
    </>
  );
};

// --- CV ADVANCED DYNAMICS ROW (Sub-tab 2) ---
const CVAdvancedRow: React.FC<{
  cv: string;
  meta?: CvMeta;
  wsRef: React.RefObject<WebSocket | null>;
  currentRole: UserRole;
}> = ({ cv, meta, wsRef, currentRole }) => {
  const rankHigh = useTagStore(s => s.tags[`${cv}:RankHigh`]?.value);
  const rankLow = useTagStore(s => s.tags[`${cv}:RankLow`]?.value);
  const eceHigh = useTagStore(s => s.tags[`${cv}:EceHigh`]?.value);
  const eceLow = useTagStore(s => s.tags[`${cv}:EceLow`]?.value);
  const dynEceHigh = useTagStore(s => s.tags[`${cv}:DynEceHigh`]?.value);
  const dynEceLow = useTagStore(s => s.tags[`${cv}:DynEceLow`]?.value);
  const biasFilter = useTagStore(s => s.tags[`${cv}:BiasFilter`]?.value);

  const [editingField, setEditingField] = useState<EditingField | null>(null);
  const [deniedReason, setDeniedReason] = useState<string | null>(null);

  const { isWriting, write } = useWriteNode(editingField?.nodeId || '', wsRef, {
    onSuccess: () => {
      setEditingField(null);
      setDeniedReason(null);
    },
  });

  const handleFieldClick = (nodeId: string, title: string, currentValue: any) => {
    setDeniedReason(deniedReasonForTuningWrite(currentRole, 'engineering'));
    setEditingField({ nodeId, title, currentValue: Number(currentValue) || 0 });
  };

  return (
    <>
      <tr className="hover:bg-slate-800/40 transition-colors group">
        <td className="px-3 py-1.5 font-mono text-[11px] text-slate-300 group-hover:text-indigo-300 transition-colors truncate">{cv}</td>
        <td className="px-2 py-1.5 text-left text-xs">
          <div className="flex flex-wrap items-center gap-1">
            <span className="inline-block px-1.5 py-0.5 rounded text-[10px] font-semibold bg-slate-800 text-slate-300 border border-slate-700">
              {shortObserverLabel(meta?.disturbanceModel || 'OutputStep')}
            </span>
            {meta?.isIntegrating && (
              <span className="inline-block px-1.5 py-0.5 rounded text-[10px] font-bold bg-amber-900/40 text-amber-300 border border-amber-500/30">
                RAMP
              </span>
            )}
            {meta && meta.analyzerDelayMin > 0 && (
              <span className="inline-block px-1.5 py-0.5 rounded text-[10px] font-semibold bg-cyan-900/30 text-cyan-300 border border-cyan-500/30">
                Delay {meta.analyzerDelayMin}m
              </span>
            )}
          </div>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:RankHigh`, `${cv} — High Limit Priority Rank (1=highest, 9999=off)`, rankHigh)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatRank(rankHigh)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:RankLow`, `${cv} — Low Limit Priority Rank (1=highest, 9999=off)`, rankLow)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatRank(rankLow)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:EceHigh`, `${cv} — Steady-State ECE High (1000000=off)`, eceHigh)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-300"
          >
            {formatEce(eceHigh)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:EceLow`, `${cv} — Steady-State ECE Low (1000000=off)`, eceLow)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-300"
          >
            {formatEce(eceLow)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:DynEceHigh`, `${cv} — Dynamic ECE High (1000000=off)`, dynEceHigh)}
            className="inline-block cursor-pointer transition-all hover:text-cyan-300 hover:scale-105 font-mono text-cyan-200"
          >
            {formatEce(dynEceHigh)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:DynEceLow`, `${cv} — Dynamic ECE Low (1000000=off)`, dynEceLow)}
            className="inline-block cursor-pointer transition-all hover:text-cyan-300 hover:scale-105 font-mono text-cyan-200"
          >
            {formatEce(dynEceLow)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${cv}:BiasFilter`, `${cv} — Observer Bias Filter Kf (0.01 – 1.0)`, biasFilter)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(biasFilter, 2)}
          </span>
        </td>
      </tr>

      {editingField && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingField(null);
            setDeniedReason(null);
          }}
          title={editingField.title}
          currentValue={editingField.currentValue}
          onConfirm={write}
          isWriting={isWriting}
          deniedReason={deniedReason}
        />
      )}
    </>
  );
};

// --- MV ADVANCED DYNAMICS ROW (Sub-tab 2) ---
const MVAdvancedRow: React.FC<{
  mv: string;
  description?: string;
  wsRef: React.RefObject<WebSocket | null>;
  currentRole: UserRole;
}> = ({ mv, description, wsRef, currentRole }) => {
  const weight = useTagStore(s => s.tags[`${mv}:Weight`]?.value);
  const maxUp = useTagStore(s => s.tags[`${mv}:MaxUp`]?.value);
  const maxDn = useTagStore(s => s.tags[`${mv}:MaxDn`]?.value);
  const maxSsMove = useTagStore(s => s.tags[`${mv}:MaxSsMove`]?.value);
  const minMove = useTagStore(s => s.tags[`${mv}:MinMove`]?.value);
  const pvSpTol = useTagStore(s => s.tags[`${mv}:PvSpTol`]?.value);

  const [editingField, setEditingField] = useState<EditingField | null>(null);
  const [deniedReason, setDeniedReason] = useState<string | null>(null);

  const { isWriting, write } = useWriteNode(editingField?.nodeId || '', wsRef, {
    onSuccess: () => {
      setEditingField(null);
      setDeniedReason(null);
    },
  });

  const handleFieldClick = (nodeId: string, title: string, currentValue: any) => {
    setDeniedReason(deniedReasonForTuningWrite(currentRole, 'engineering'));
    setEditingField({ nodeId, title, currentValue: Number(currentValue) || 0 });
  };

  return (
    <>
      <tr className="hover:bg-slate-800/40 transition-colors group">
        <td className="px-3 py-1.5 font-mono text-[11px] text-slate-300 group-hover:text-indigo-300 transition-colors truncate">{mv}</td>
        <td className="px-2 py-1.5 text-[11px] text-slate-400 truncate">{description || '--'}</td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:Weight`, `${mv} — Move Suppression Weight (R)`, weight)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(weight)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:MaxUp`, `${mv} — MaxUp (Max Upward Move / Scan)`, maxUp)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(maxUp)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:MaxDn`, `${mv} — MaxDn (Max Downward Move / Scan)`, maxDn)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(maxDn)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:MaxSsMove`, `${mv} — SS Max Travel Limit (0 = off)`, maxSsMove)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-300"
          >
            {formatZeroOff(maxSsMove)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:MinMove`, `${mv} — Min Move Deadband (0 = off)`, minMove)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-300"
          >
            {formatZeroOff(minMove, 3)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${mv}:PvSpTol`, `${mv} — PV-SP Anti-Windup Tolerance (0 = off)`, pvSpTol)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-300"
          >
            {formatZeroOff(pvSpTol)}
          </span>
        </td>
      </tr>

      {editingField && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingField(null);
            setDeniedReason(null);
          }}
          title={editingField.title}
          currentValue={editingField.currentValue}
          onConfirm={write}
          isWriting={isWriting}
          deniedReason={deniedReason}
        />
      )}
    </>
  );
};

// --- DV RANGE ROW (Sub-tab 2) ---
const DVRangeRow: React.FC<{
  dv: string;
  description?: string;
  wsRef: React.RefObject<WebSocket | null>;
  currentRole: UserRole;
}> = ({ dv, description, wsRef, currentRole }) => {
  const lowLimit = useTagStore(s => s.tags[`${dv}:LowLimit`]?.value);
  const highLimit = useTagStore(s => s.tags[`${dv}:HighLimit`]?.value);

  const [editingField, setEditingField] = useState<EditingField | null>(null);
  const [deniedReason, setDeniedReason] = useState<string | null>(null);

  const { isWriting, write } = useWriteNode(editingField?.nodeId || '', wsRef, {
    onSuccess: () => {
      setEditingField(null);
      setDeniedReason(null);
    },
  });

  const handleFieldClick = (nodeId: string, title: string, currentValue: any) => {
    setDeniedReason(deniedReasonForTuningWrite(currentRole, 'engineering'));
    setEditingField({ nodeId, title, currentValue: Number(currentValue) || 0 });
  };

  return (
    <>
      <tr className="hover:bg-slate-800/40 transition-colors group">
        <td className="px-3 py-1.5 font-mono text-[11px] text-slate-300 group-hover:text-indigo-300 transition-colors truncate">{dv}</td>
        <td className="px-2 py-1.5 text-[11px] text-slate-400 truncate">{description || '--'}</td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${dv}:LowLimit`, `${dv} — Expected Low Range`, lowLimit)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(lowLimit)}
          </span>
        </td>
        <td className="px-2 py-1.5 text-right text-xs">
          <span
            onClick={() => handleFieldClick(`${dv}:HighLimit`, `${dv} — Expected High Range`, highLimit)}
            className="inline-block cursor-pointer transition-all hover:text-emerald-400 hover:scale-105 font-mono text-slate-200"
          >
            {formatNumber(highLimit)}
          </span>
        </td>
      </tr>

      {editingField && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingField(null);
            setDeniedReason(null);
          }}
          title={editingField.title}
          currentValue={editingField.currentValue}
          onConfirm={write}
          isWriting={isWriting}
          deniedReason={deniedReason}
        />
      )}
    </>
  );
};

export const TuningTab: React.FC<TuningTabProps> = ({
  cvList,
  mvList,
  dvList,
  descriptions,
  wsRef,
  systemPrefix,
  currentRole,
}) => {
  const [subTab, setSubTab] = useState<TuningSubTab>('limits');
  const [modelMeta, setModelMeta] = useState<ModelMeta>({ cvs: {}, mvs: {}, userEntries: [] });
  const allTags = useTagStore(s => s.tags);

  const predictionHorizon = useTagStore(s => s.tags[`${systemPrefix}:PredictionHorizon`]?.value);
  const controlHorizon = useTagStore(s => s.tags[`${systemPrefix}:ControlHorizon`]?.value);
  const sampleTimeTag = useTagStore(s => s.tags[`${systemPrefix}:SampleTime`]?.value);
  const robustness = useTagStore(s => s.tags[`${systemPrefix}:Robustness`]?.value);

  const [editingGlobal, setEditingGlobal] = useState<EditingField | null>(null);
  const [globalDeniedReason, setGlobalDeniedReason] = useState<string | null>(null);

  const { isWriting: isWritingGlobal, write: writeGlobal } = useWriteNode(
    editingGlobal?.nodeId || '',
    wsRef,
    {
      onSuccess: () => {
        setEditingGlobal(null);
        setGlobalDeniedReason(null);
      },
    }
  );

  // Fetch read-only model metadata (Observer type, Integrating flag, Analyzer delay, MV Opt Mode, Sample Time)
  useEffect(() => {
    if (!systemPrefix) return;
    let cancelled = false;
    fetch(`/api/controller/model?controller_id=${encodeURIComponent(systemPrefix)}`)
      .then(res => (res.ok ? res.json() : null))
      .then(data => {
        if (cancelled || !data) return;
        const cvs: Record<string, CvMeta> = {};
        for (const cv of data?.variables?.cvs || []) {
          if (!cv?.name) continue;
          cvs[cv.name] = {
            disturbanceModel: typeof cv.disturbance_model === 'string' ? cv.disturbance_model : 'OutputStep',
            isIntegrating: Boolean(cv.is_integrating),
            analyzerDelayMin: Number(cv.analyzer_delay_min) || 0,
            isIntermittent: Boolean(cv.is_intermittent),
          };
        }
        const mvs: Record<string, MvMeta> = {};
        for (const mv of data?.variables?.mvs || []) {
          if (!mv?.name) continue;
          const optMode =
            typeof mv.optimization_mode === 'string'
              ? mv.optimization_mode
              : mv.optimization_mode?.type || 'MinCost';
          mvs[mv.name] = { optMode };
        }
        const userEntries: UserEntryMeta[] = [];
        for (const ue of data?.user_entries || []) {
          if (!ue?.name) continue;
          const cleanName = String(ue.name)
            .trim()
            .replace(/[^A-Za-z0-9_-]/g, '_') || 'Entry';
          userEntries.push({
            name: String(ue.name),
            cleanName,
            description: String(ue.description || ''),
            units: String(ue.units || ''),
            defaultValue: Number(ue.default_value ?? 0),
            minValue: Number(ue.min_value ?? -1e9),
            maxValue: Number(ue.max_value ?? 1e9),
            operatorEditable: ue.operator_editable !== false,
          });
        }
        setModelMeta({
          sampleTime: typeof data?.tuning?.sample_time === 'number' ? data.tuning.sample_time : undefined,
          cvs,
          mvs,
          userEntries,
        });
      })
      .catch(() => {
        // Optional metadata — live OPC UA tags still render cleanly if controller is stopped
      });
    return () => {
      cancelled = true;
    };
  }, [systemPrefix]);

  const handleRobustnessClick = () => {
    const val = typeof robustness === 'number' ? robustness : 0;
    setGlobalDeniedReason(deniedReasonForTuningWrite(currentRole, 'operational'));
    setEditingGlobal({
      nodeId: `${systemPrefix}:Robustness`,
      title: 'Robustness (0 = Nominal, 0..10 = Exponential R Damping)',
      currentValue: val,
    });
  };

  const sampleTimeDisplay =
    typeof sampleTimeTag === 'number'
      ? `${sampleTimeTag.toFixed(0)} s`
      : modelMeta.sampleTime !== undefined
        ? `${modelMeta.sampleTime.toFixed(0)} s`
        : '--';

  return (
    <div className="space-y-5 animate-in fade-in duration-300">
      {/* SUB-TAB HEADER */}
      <div className="flex items-center justify-between gap-4 border-b border-slate-800 pb-3">
        <div className="inline-flex rounded-lg bg-slate-900 border border-slate-700/80 p-1">
          <button
            onClick={() => setSubTab('limits')}
            className={`px-4 py-1.5 rounded-md text-xs font-bold uppercase tracking-wider transition-all ${
              subTab === 'limits'
                ? 'bg-indigo-600 text-white shadow'
                : 'text-slate-400 hover:text-slate-200'
            }`}
          >
            Limits & Economics
          </button>
          <button
            onClick={() => setSubTab('advanced')}
            className={`px-4 py-1.5 rounded-md text-xs font-bold uppercase tracking-wider transition-all ${
              subTab === 'advanced'
                ? 'bg-indigo-600 text-white shadow'
                : 'text-slate-400 hover:text-slate-200'
            }`}
          >
            Advanced Dynamics
          </button>
        </div>

        <span className="text-[11px] text-slate-500">
          {subTab === 'limits'
            ? 'Operational limits, MV economics & global robustness'
            : 'Engineer commissioning: split ranks, SS/Dyn ECE, observer Kf, move speed & anti-windup'}
        </span>
      </div>

      {subTab === 'limits' ? (
        <>
          {/* CV OPERATIONAL & SAFETY LIMITS */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
              <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                Controlled Variables (CVs) — Operational & Safety Limits
              </h3>
              <span className="text-[10px] font-bold uppercase text-slate-400">{cvList.length} CVs</span>
            </div>

            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs table-fixed">
                <thead>
                  <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
                    <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[12px] w-36">Tag</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-left text-[12px] w-48">Description</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] w-24">Mode</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-rose-300/80">Low Low</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Low</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">High</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-rose-300/80">High High</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-800/50">
                  {cvList.map(cv => (
                    <CVLimitsRow
                      key={cv}
                      cv={cv}
                      description={descriptions[cv]}
                      wsRef={wsRef}
                      currentRole={currentRole}
                    />
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* MV LIMITS & ECONOMICS */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
              <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                Manipulated Variables (MVs) — Economics, Limits & Move Weight
              </h3>
              <span className="text-[10px] font-bold uppercase text-slate-400">{mvList.length} MVs</span>
            </div>

            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs table-fixed">
                <thead>
                  <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
                    <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[12px] w-36">Tag</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-left text-[12px] w-40">Description</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] w-24">Opt</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">LP Cost</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Target</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-rose-300/80">LL</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Low</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">High</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-rose-300/80">HH</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Weight (R)</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-800/50">
                  {mvList.map(mv => (
                    <MVLimitsEconRow
                      key={mv}
                      mv={mv}
                      description={descriptions[mv]}
                      meta={modelMeta.mvs[mv]}
                      wsRef={wsRef}
                      currentRole={currentRole}
                    />
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* USER ENTRIES (LIVE CALCULATION PARAMETERS) */}
          {modelMeta.userEntries.length > 0 && (
            <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
              <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
                <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                  User Entries (Live Calculation Inputs)
                </h3>
                <span className="text-[10px] font-bold uppercase text-slate-400">
                  {modelMeta.userEntries.length} Entries
                </span>
              </div>
              <div className="p-4 grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
                {modelMeta.userEntries.map((ue) => {
                  const prefix = ue.operatorEditable ? 'UE' : 'UE_ENG';
                  const nodeId = `${systemPrefix}:${prefix}:${ue.cleanName}`;
                  const liveVal = allTags[nodeId]?.value;
                  const numericVal = typeof liveVal === 'number' ? liveVal : ue.defaultValue;
                  return (
                    <div
                      key={nodeId}
                      onClick={() => {
                        setGlobalDeniedReason(
                          deniedReasonForTuningWrite(
                            currentRole,
                            ue.operatorEditable ? 'operational' : 'engineering'
                          )
                        );
                        setEditingGlobal({
                          nodeId,
                          title: `${ue.name}${ue.description ? ` — ${ue.description}` : ''} [${ue.minValue} .. ${ue.maxValue}]`,
                          currentValue: numericVal,
                          unit: ue.units || undefined,
                        });
                      }}
                      className="p-3 rounded-lg bg-slate-950/70 border border-slate-700/80 hover:border-sky-400/70 cursor-pointer transition flex items-center justify-between gap-3"
                    >
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="font-mono font-bold text-slate-100 text-xs">{ue.name}</span>
                          {!ue.operatorEditable && (
                            <span className="px-1.5 py-0.5 rounded text-[9px] font-bold uppercase bg-amber-950/60 text-amber-300 border border-amber-500/30">
                              Eng
                            </span>
                          )}
                        </div>
                        {ue.description && (
                          <div className="text-[11px] text-slate-400 truncate mt-0.5">
                            {ue.description}
                          </div>
                        )}
                      </div>
                      <div className="text-right shrink-0">
                        <div className="font-mono font-bold text-base text-sky-300 tabular-nums">
                          {formatNumber(numericVal, 3)}
                        </div>
                        {ue.units && (
                          <div className="text-[10px] text-slate-500">{ue.units}</div>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {/* GLOBAL CONTROLLER PARAMETERS */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700">
              <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                Global Controller Parameters
              </h3>
            </div>

            <div className="p-4">
              <div className="grid grid-cols-4 gap-5">
                <div>
                  <label className="block text-[11px] font-bold text-slate-400 uppercase mb-2">
                    Prediction Horizon (P)
                  </label>
                  <div
                    className="w-full bg-slate-800/50 border border-slate-700 rounded px-3 py-2 text-sm text-slate-400 font-mono text-center"
                    title="Configured in Model Studio (compiled into the deployed model; redeploy to change)"
                  >
                    {formatNumber(predictionHorizon, 0)}
                  </div>
                  <p className="text-[10px] text-slate-500 mt-1 text-center">Scans (from model — read-only)</p>
                </div>

                <div>
                  <label className="block text-[11px] font-bold text-slate-400 uppercase mb-2">
                    Control Horizon (M)
                  </label>
                  <div
                    className="w-full bg-slate-800/50 border border-slate-700 rounded px-3 py-2 text-sm text-slate-400 font-mono text-center"
                    title="Number of increasing-spacing move blocks spanning ~75% of P toward steady state (configured in Model Studio; redeploy to change)"
                  >
                    {formatNumber(controlHorizon, 0)}
                  </div>
                  <p className="text-[10px] text-slate-500 mt-1 text-center">Move blocks across ~75% of P (read-only)</p>
                </div>

                <div>
                  <label className="block text-[11px] font-bold text-slate-400 uppercase mb-2">
                    Sample Time (Ts)
                  </label>
                  <div
                    className="w-full bg-slate-800/50 border border-slate-700 rounded px-3 py-2 text-sm text-slate-400 font-mono text-center"
                    title="Controller scan interval (configured in Model Studio; redeploy to change)"
                  >
                    {sampleTimeDisplay}
                  </div>
                  <p className="text-[10px] text-slate-500 mt-1 text-center">Execution interval (read-only)</p>
                </div>

                <div>
                  <label className="block text-[11px] font-bold text-emerald-400 uppercase mb-2">
                    Robustness (0 – 10)
                  </label>
                  <div
                    onClick={handleRobustnessClick}
                    className="w-full bg-slate-800 border border-emerald-600/50 rounded px-3 py-2 text-sm text-emerald-300 font-bold font-mono text-center cursor-pointer hover:border-emerald-400 hover:scale-105 transition-all"
                    title="Online plant-model mismatch damping: scales MV move suppression R by 10^(Robustness / 5) and damps bias feedback. 0 = nominal, 5 = 10x stiffer, 10 = 100x stiffer."
                  >
                    {formatNumber(robustness, 2)}
                  </div>
                  <p className="text-[10px] text-slate-500 mt-1 text-center">0 = Nominal (click to edit)</p>
                </div>
              </div>

              <div className="mt-4 p-3 bg-slate-800/50 rounded border border-slate-700/50">
                <p className="text-[11px] text-slate-400 leading-relaxed">
                  <span className="font-bold text-slate-200">AuTHRity Live Tuning:</span> CV Setpoint vs. Zone is owned by <span className="font-mono text-slate-200">[Low, High]</span> (<span className="font-mono text-slate-200">Low == High</span> = Setpoint). All edits take effect on the next scan — use <span className="font-mono text-slate-200">Manage → Save Configuration</span> to persist live overrides to disk.
                </p>
              </div>
            </div>
          </div>
        </>
      ) : (
        <>
          {/* CV ADVANCED DYNAMICS: RANKS, SS/DYN ECE, OBSERVER */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
              <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                Controlled Variables (CVs) — Priority Ranks, Equal Concern Error & Observer
              </h3>
              <span className="text-[10px] font-bold uppercase text-indigo-300">Engineer / Admin</span>
            </div>

            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs table-fixed">
                <thead>
                  <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
                    <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[12px] w-36">Tag</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-left text-[12px] w-44">Observer (Model)</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Rk Hi</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Rk Lo</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">SS Hi</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">SS Lo</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-cyan-300">Dyn Hi</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] text-cyan-300">Dyn Lo</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Bias Kf</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-800/50">
                  {cvList.map(cv => (
                    <CVAdvancedRow
                      key={cv}
                      cv={cv}
                      meta={modelMeta.cvs[cv]}
                      wsRef={wsRef}
                      currentRole={currentRole}
                    />
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* MV ADVANCED DYNAMICS: SPEED, TRAVEL, DEADBAND, WINDUP */}
          <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
            <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
              <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                Manipulated Variables (MVs) — Move Speed, Travel Limits & Anti-Windup
              </h3>
              <span className="text-[10px] font-bold uppercase text-indigo-300">Engineer / Admin</span>
            </div>

            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs table-fixed">
                <thead>
                  <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
                    <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[12px] w-36">Tag</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-left text-[12px] w-48">Description</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Weight (R)</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">MaxUp</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">MaxDn</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">SS Max</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">Min Move</th>
                    <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px]">PV-SP Tol</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-800/50">
                  {mvList.map(mv => (
                    <MVAdvancedRow
                      key={mv}
                      mv={mv}
                      description={descriptions[mv]}
                      wsRef={wsRef}
                      currentRole={currentRole}
                    />
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* DV EXPECTED RANGES */}
          {dvList.length > 0 && (
            <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg">
              <div className="bg-slate-800/80 px-4 py-2 border-b-2 border-slate-700 flex items-center justify-between">
                <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase">
                  Disturbance Variables (DVs) — Expected Range
                </h3>
                <span className="text-[10px] font-bold uppercase text-slate-400">{dvList.length} DVs</span>
              </div>

              <div className="overflow-x-auto">
                <table className="w-full text-left text-xs table-fixed">
                  <thead>
                    <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
                      <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[12px] w-36">Tag</th>
                      <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-left text-[12px]">Description</th>
                      <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] w-32">Low</th>
                      <th className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[12px] w-32">High</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-800/50">
                    {dvList.map(dv => (
                      <DVRangeRow
                        key={dv}
                        dv={dv}
                        description={descriptions[dv]}
                        wsRef={wsRef}
                        currentRole={currentRole}
                      />
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </>
      )}

      {editingGlobal && (
        <ValueEditorModal
          isOpen={true}
          onCancel={() => {
            setEditingGlobal(null);
            setGlobalDeniedReason(null);
          }}
          title={editingGlobal.title}
          currentValue={editingGlobal.currentValue}
          onConfirm={writeGlobal}
          isWriting={isWritingGlobal}
          deniedReason={globalDeniedReason}
        />
      )}
    </div>
  );
};
