import React, { useEffect, useState } from 'react';
import { useTagStore } from '../store/tagStore';
import { ModeSelector, type OperatorMode } from './ModeSelector';
import { NextRunDisplay } from './NextRunDisplay';
import { hasRoleAtLeast, type UserRole } from '../lib/api';
import {
  resolveControllerVisualState,
  type HostControllerInfo,
} from '../lib/controllerState';

interface ModelInfo {
  name: string;
  prefix: string;
}

interface PlantOverviewProps {
  wsRef: React.RefObject<WebSocket | null>;
  onSelectModel: (name: string) => void;
  currentRole: UserRole;
  hostControllers: Record<string, HostControllerInfo>;
  hostsLoaded: boolean;
}

export const PlantOverview: React.FC<PlantOverviewProps> = ({
  wsRef,
  onSelectModel,
  currentRole,
  hostControllers,
  hostsLoaded,
}) => {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const canOperate = hasRoleAtLeast(currentRole, 'operator');

  useEffect(() => {
    const timer = setInterval(() => setNowMs(Date.now()), 5000);
    return () => clearInterval(timer);
  }, []);

  // 1. Fetch Models and Determine Prefixes
  useEffect(() => {
    const fetchAllModels = async () => {
      try {
        const res = await fetch('/api/models');
        const modelNames: string[] = await res.json();
        
        const infoPromises = modelNames.map(async (name) => {
           try {
             const configRes = await fetch(`/api/model?file=${name}`);
             const configData = await configRes.json();
             // Logic to find prefix (same as App.tsx)
             const systemNode = configData.nodes.find((n: any) => n.node_id.endsWith(":ControlNodes"));
             const prefix = systemNode ? systemNode.node_id.replace(":ControlNodes", "") : "System";
             return { name, prefix };
           } catch (e) {
             console.error(`Failed to load config for ${name}`, e);
             return { name, prefix: "" };
           }
        });

        const loadedModels = await Promise.all(infoPromises);
        setModels(loadedModels.filter(m => m.prefix !== ""));
        setLoading(false);
      } catch (err) {
        console.error("Failed to load plant overview", err);
        setLoading(false);
      }
    };

    fetchAllModels();
  }, []);

  const handleWrite = (nodeId: string, value: number) => {
    if (!canOperate) return;
    if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
    wsRef.current.send(JSON.stringify({ type: "WRITE", nodeId, value }));
  };

  const handleSelectMode = (prefix: string, newMode: OperatorMode) => {
      handleWrite(`${prefix}:OperatingMode`, newMode);
  };

  if (loading) return <div className="p-8 text-slate-500">Scanning Plant Network...</div>;

  return (
    <div className="p-8 animate-in fade-in duration-500">
      <h2 className="text-2xl font-bold text-slate-100 mb-6">Plant Overview</h2>
      
      <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-6">
        {models.map((model) => (
          <ModelCard 
            key={model.name} 
            model={model} 
            canOperate={canOperate}
            hostInfo={hostControllers[model.prefix] ?? hostControllers[model.name]}
            hostsLoaded={hostsLoaded}
            nowMs={nowMs}
            onSelectMode={handleSelectMode}
            onSelect={() => onSelectModel(model.name)}
          />
        ))}
      </div>
    </div>
  );
};

// --- SUB-COMPONENT FOR INDIVIDUAL CARD ---
const ModelCard = ({
    model,
    canOperate,
    hostInfo,
    hostsLoaded,
    nowMs,
    onSelectMode,
    onSelect,
}: {
    model: ModelInfo;
    canOperate: boolean;
    hostInfo?: HostControllerInfo;
    hostsLoaded: boolean;
    nowMs: number;
    onSelectMode: (prefix: string, mode: OperatorMode) => void;
    onSelect: () => void;
}) => {
    // Subscribe to specific mode & diagnostics tags
    const opModeVal = useTagStore(state => state.tags[`${model.prefix}:OperatingMode`]?.value);
    const ctrlStatus = useTagStore(state => state.tags[`${model.prefix}:ControllerStatus`]?.value);
    const activeInterlocks = useTagStore(state => state.tags[`${model.prefix}:ActiveInterlocks`]?.value);
    const whyOff = useTagStore(state => state.tags[`${model.prefix}:WhyOff`]?.value);
    const lastTickMs = useTagStore(state => state.lastTickAt[model.prefix]);

    const visual = resolveControllerVisualState({
        name: model.name,
        opModeVal,
        ctrlStatusVal: ctrlStatus,
        activeInterlocksVal: activeInterlocks,
        lastTickMs,
        nowMs,
        hostInfo,
        hostsLoaded,
    });

    return (
        <div
            className={`border rounded-xl p-5 shadow-lg transition-colors ${
                visual.isOnline
                    ? 'bg-slate-900 border-slate-800 hover:border-indigo-500/30'
                    : 'bg-slate-900/55 border-slate-800/70 hover:border-slate-700'
            }`}
        >
            <div className="flex justify-between items-start mb-4">
                <div className="min-w-0 pr-2">
                    <h3
                        className={`text-lg font-bold cursor-pointer truncate ${
                            visual.isOnline
                                ? 'text-white hover:text-indigo-400'
                                : 'text-slate-400 hover:text-slate-200'
                        }`}
                        onClick={onSelect}
                    >
                        {model.name}
                    </h3>
                    <div className="text-xs text-slate-500 font-mono mt-1 flex items-center gap-2 flex-wrap">
                        <span>{model.prefix}</span>
                        <span className={`px-1.5 py-0.5 rounded text-[10px] font-bold uppercase ${visual.badgeClass}`}>
                            {visual.badgeLabel}
                        </span>
                    </div>
                    {!visual.isOnline ? (
                        <div className="text-[11px] font-mono text-slate-500 mt-1 truncate max-w-[240px]" title={visual.tooltip}>
                            {visual.kind === 'stopped'
                                ? hostInfo?.hostName
                                    ? `Stopped on ${hostInfo.hostName}`
                                    : 'Controller stopped'
                                : 'Host unreachable or not running'}
                        </div>
                    ) : visual.hostUnreachable ? (
                        <div className="text-[11px] font-mono text-amber-400/90 mt-1 truncate max-w-[240px]">
                            Engine ticking — Host API unreachable
                        </div>
                    ) : typeof whyOff === 'string' && whyOff && whyOff !== 'OK' ? (
                        <div className="text-[11px] font-mono text-amber-400 mt-1 truncate max-w-[240px]" title={whyOff}>
                            {whyOff}
                        </div>
                    ) : null}
                </div>
                {/* Next Run Display */}
                <div className="bg-slate-950 rounded-lg p-2 border border-slate-800 shrink-0">
                     <NextRunDisplay systemPrefix={model.prefix} offline={!visual.isOnline} />
                </div>
            </div>

            <div className="h-px bg-slate-800 my-4"></div>

            <ModeSelector
                mode={visual.mode}
                onSelect={(nextMode) => onSelectMode(model.prefix, nextMode)}
                disabled={!canOperate || !visual.isOnline}
                compact
            />
        </div>
    );
};
