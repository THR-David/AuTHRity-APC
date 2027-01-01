import type { OperatingMode } from '../components/ModeSelector';

export interface HostControllerInfo {
  id: string;
  running: boolean;
  hostName?: string;
}

export type ControllerHealthKind =
  | 'closed_loop'
  | 'open_loop'
  | 'identify'
  | 'off'
  | 'shed'
  | 'fault'
  | 'stopped'
  | 'offline';

export interface ControllerVisualState {
  kind: ControllerHealthKind;
  isOnline: boolean;
  hostUnreachable: boolean;
  mode: OperatingMode;
  badgeLabel: string;
  badgeClass: string;
  sidebarIconClass: string;
  sidebarDotClass: string;
  tooltip: string;
}

/** Maximum age (ms) of a genuine Heartbeat/NextRun change to consider an engine alive without host confirmation. */
export const HEARTBEAT_LIVENESS_MS = 25_000;

export function parseControllerRunningState(state: unknown): boolean {
  if (typeof state === 'string') {
    return state.toLowerCase() === 'running';
  }
  if (state && typeof state === 'object') {
    return Object.prototype.hasOwnProperty.call(state, 'Running');
  }
  return false;
}

export function resolveControllerVisualState(params: {
  name: string;
  opModeVal: unknown;
  ctrlStatusVal: unknown;
  activeInterlocksVal: unknown;
  lastTickMs?: number;
  nowMs: number;
  hostInfo?: HostControllerInfo;
  hostsLoaded: boolean;
}): ControllerVisualState {
  const {
    name,
    opModeVal,
    ctrlStatusVal,
    activeInterlocksVal,
    lastTickMs,
    nowMs,
    hostInfo,
    hostsLoaded,
  } = params;

  const heartbeatAlive =
    typeof lastTickMs === 'number' && nowMs - lastTickMs <= HEARTBEAT_LIVENESS_MS;
  const hostRunning = hostInfo?.running === true;
  const isOnline = hostRunning || heartbeatAlive;
  const hostUnreachable = hostsLoaded && !hostInfo;

  const rawMode = typeof opModeVal === 'number' ? opModeVal : Number(opModeVal);
  const liveMode: OperatingMode =
    rawMode === 3 ? 3 : rawMode === 2 ? 2 : rawMode === 1 ? 1 : 0;

  // Offline or Stopped takes precedence over stale OPC UA status strings
  if (!isOnline) {
    if (hostInfo && !hostInfo.running) {
      return {
        kind: 'stopped',
        isOnline: false,
        hostUnreachable: false,
        mode: 0,
        badgeLabel: 'STOPPED',
        badgeClass: 'bg-slate-800/90 text-slate-400 border border-slate-700',
        sidebarIconClass: 'text-slate-600',
        sidebarDotClass: 'w-2 h-2 rounded-full border border-slate-500 bg-transparent',
        tooltip: hostInfo.hostName
          ? `${name} — Stopped on ${hostInfo.hostName}`
          : `${name} — Stopped`,
      };
    }

    return {
      kind: 'offline',
      isOnline: false,
      hostUnreachable: true,
      mode: 0,
      badgeLabel: 'OFFLINE',
      badgeClass: 'bg-rose-950/50 text-rose-300/80 border border-rose-500/30',
      sidebarIconClass: 'text-slate-600',
      sidebarDotClass: 'w-2 h-2 rounded-full border border-rose-500/60 bg-transparent',
      tooltip: `${name} — Offline (host unreachable or controller not running)`,
    };
  }

  const statusStr = typeof ctrlStatusVal === 'string' ? ctrlStatusVal : '';
  const activeInterlocks = Number(activeInterlocksVal ?? 0) || 0;
  const hostNote = hostUnreachable ? ' (host API unreachable)' : '';

  if (statusStr === 'Fault') {
    return {
      kind: 'fault',
      isOnline: true,
      hostUnreachable,
      mode: liveMode,
      badgeLabel: 'FAULT',
      badgeClass: 'bg-red-900/60 text-red-200 border border-red-500/50',
      sidebarIconClass: 'text-red-400',
      sidebarDotClass: 'w-2 h-2 rounded-full bg-red-500 animate-pulse shadow-[0_0_8px_rgba(239,68,68,0.8)]',
      tooltip: `${name} — Fault${hostNote}`,
    };
  }

  if (statusStr === 'Shed' || activeInterlocks > 0) {
    return {
      kind: 'shed',
      isOnline: true,
      hostUnreachable,
      mode: liveMode,
      badgeLabel: activeInterlocks > 0 ? `INTERLOCK (${activeInterlocks})` : 'SHED',
      badgeClass: 'bg-amber-900/60 text-amber-200 border border-amber-500/50',
      sidebarIconClass: 'text-amber-400',
      sidebarDotClass: 'w-2 h-2 rounded-full bg-amber-400 animate-pulse shadow-[0_0_8px_rgba(251,191,36,0.7)]',
      tooltip: `${name} — ${activeInterlocks > 0 ? 'Interlock Active' : 'Watchdog/Interlock Shed'}${hostNote}`,
    };
  }

  if (liveMode === 3 || statusStr === 'Identify') {
    return {
      kind: 'identify',
      isOnline: true,
      hostUnreachable,
      mode: 3,
      badgeLabel: 'IDENTIFY',
      badgeClass: 'bg-violet-900/60 text-violet-200 border border-violet-500/40',
      sidebarIconClass: 'text-violet-400',
      sidebarDotClass: 'w-2 h-2 rounded-full bg-violet-400 animate-pulse shadow-[0_0_8px_rgba(167,139,250,0.8)]',
      tooltip: `${name} — AuTHRity Identify Active${hostNote}`,
    };
  }

  if (liveMode === 2) {
    return {
      kind: 'closed_loop',
      isOnline: true,
      hostUnreachable,
      mode: 2,
      badgeLabel: 'ACTIVE',
      badgeClass: 'bg-emerald-900/45 text-emerald-300 border border-emerald-500/35',
      sidebarIconClass: 'text-emerald-400',
      sidebarDotClass: 'w-2 h-2 rounded-full bg-emerald-400 shadow-[0_0_8px_rgba(52,211,153,0.75)]',
      tooltip: `${name} — Closed Loop (Active)${hostNote}`,
    };
  }

  if (liveMode === 1) {
    return {
      kind: 'open_loop',
      isOnline: true,
      hostUnreachable,
      mode: 1,
      badgeLabel: 'MONITOR',
      badgeClass: 'bg-blue-900/45 text-blue-300 border border-blue-500/35',
      sidebarIconClass: 'text-blue-400',
      sidebarDotClass: 'w-2 h-2 rounded-full bg-blue-400 shadow-[0_0_8px_rgba(96,165,250,0.75)]',
      tooltip: `${name} — Open Loop (Monitor)${hostNote}`,
    };
  }

  return {
    kind: 'off',
    isOnline: true,
    hostUnreachable,
    mode: 0,
    badgeLabel: 'OFF',
    badgeClass: 'bg-slate-800 text-slate-300 border border-slate-700',
    sidebarIconClass: 'text-slate-400',
    sidebarDotClass: 'w-2 h-2 rounded-full bg-slate-500',
    tooltip: `${name} — Standby (Off)${hostNote}`,
  };
}
