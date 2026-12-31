import React from 'react';

export type OperatorMode = 0 | 1 | 2;
export type OperatingMode = 0 | 1 | 2 | 3;

interface ModeSelectorProps {
  mode: OperatingMode;
  onSelect: (mode: OperatorMode) => void;
  disabled?: boolean;
  compact?: boolean;
}

const MODES: {
  value: OperatorMode;
  label: string;
  title: string;
  activeClass: string;
  dotClass: string;
}[] = [
  {
    value: 0,
    label: 'Off',
    title: 'Mode 0 — Controller idle (echoes live DCS SP to SP_Target)',
    activeClass: 'bg-slate-700 text-slate-100 border-slate-500/80 shadow-inner',
    dotClass: 'bg-slate-400',
  },
  {
    value: 1,
    label: 'Open Loop',
    title: 'Mode 1 — Solving predictions & steady-state targets only (no moves written to DCS)',
    activeClass: 'bg-blue-600/90 text-white border-blue-400/70 shadow-[0_0_12px_rgba(37,99,235,0.35)]',
    dotClass: 'bg-sky-200',
  },
  {
    value: 2,
    label: 'Closed Loop',
    title: 'Mode 2 — Active control writing SP_Target moves to RCAS MVs',
    activeClass: 'bg-emerald-600/90 text-white border-emerald-400/70 shadow-[0_0_12px_rgba(16,185,129,0.35)]',
    dotClass: 'bg-emerald-200',
  },
];

export const ModeSelector: React.FC<ModeSelectorProps> = ({
  mode,
  onSelect,
  disabled = false,
  compact = false,
}) => {
  const isIdentifyActive = mode === 3;

  return (
    <div className="flex flex-col gap-1">
      {!compact && (
        <div className="flex items-center justify-between gap-2">
          <span className="text-[10px] font-bold text-slate-400 uppercase tracking-wider">
            Controller Mode
          </span>
          {isIdentifyActive && (
            <span
              title="AuTHRity Identify constrained excitation is active (Engineer mode) — click Off or Open Loop anytime to abort safely"
              className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full bg-violet-600/25 border border-violet-400/60 text-violet-200 text-[10px] font-extrabold uppercase tracking-wider shadow-[0_0_10px_rgba(139,92,246,0.35)]"
            >
              <span className="w-1.5 h-1.5 rounded-full bg-violet-300 animate-pulse" />
              Identify Active
            </span>
          )}
        </div>
      )}
      {compact && isIdentifyActive && (
        <div
          title="AuTHRity Identify constrained excitation is active (Engineer mode) — click Off or Open Loop anytime to abort safely"
          className="inline-flex items-center justify-center gap-1.5 px-2 py-1 rounded-md bg-violet-600/25 border border-violet-400/60 text-violet-200 text-[10px] font-extrabold uppercase tracking-wider"
        >
          <span className="w-1.5 h-1.5 rounded-full bg-violet-300 animate-pulse" />
          Identify Active (Click Off / Open Loop to Abort)
        </div>
      )}
      <div
        role="group"
        aria-label="Controller Mode"
        className={`inline-flex items-center rounded-lg bg-slate-950/90 border p-0.5 ${
          isIdentifyActive ? 'border-violet-500/60' : 'border-slate-700/80'
        } ${compact ? 'w-full' : ''} ${disabled ? 'opacity-50' : ''}`}
      >
        {MODES.map((item) => {
          const isActive = mode === item.value;
          return (
            <button
              key={item.value}
              type="button"
              disabled={disabled}
              title={item.title}
              onClick={() => {
                if (!disabled && mode !== item.value) {
                  onSelect(item.value);
                }
              }}
              className={`
                flex items-center justify-center gap-1.5 rounded-md border font-bold uppercase tracking-wider transition-all duration-150
                ${compact ? 'flex-1 px-2 py-1.5 text-[10px]' : 'px-3 py-1.5 text-[11px]'}
                ${disabled ? 'cursor-not-allowed' : 'cursor-pointer'}
                ${
                  isActive
                    ? item.activeClass
                    : 'border-transparent text-slate-400 hover:text-slate-200 hover:bg-slate-800/70'
                }
              `}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                  isActive ? item.dotClass : 'bg-slate-600'
                }`}
              />
              <span className="whitespace-nowrap">{item.label}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
};
