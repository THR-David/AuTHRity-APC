import React from 'react';

export type OperatingMode = 0 | 1 | 2;

interface ModeSelectorProps {
  mode: OperatingMode;
  onSelect: (mode: OperatingMode) => void;
  disabled?: boolean;
  compact?: boolean;
}

const MODES: {
  value: OperatingMode;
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
  return (
    <div className="flex flex-col gap-1">
      {!compact && (
        <span className="text-[10px] font-bold text-slate-400 uppercase tracking-wider">
          Controller Mode
        </span>
      )}
      <div
        role="group"
        aria-label="Controller Mode"
        className={`inline-flex items-center rounded-lg bg-slate-950/90 border border-slate-700/80 p-0.5 ${
          compact ? 'w-full' : ''
        } ${disabled ? 'opacity-50' : ''}`}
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
