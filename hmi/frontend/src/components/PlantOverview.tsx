import React, { useEffect, useState } from 'react';
import { useTagStore } from '../store/tagStore';
import { ModeSelector, type OperatingMode, type OperatorMode } from './ModeSelector';
import { NextRunDisplay } from './NextRunDisplay';
import { hasRoleAtLeast, type UserRole } from '../lib/api';

interface ModelInfo {
  name: string;
  prefix: string;
}

interface PlantOverviewProps {
  wsRef: React.RefObject<WebSocket | null>;
  onSelectModel: (name: string) => void;
  currentRole: UserRole;
}

export const PlantOverview: React.FC<PlantOverviewProps> = ({ wsRef, onSelectModel, currentRole }) => {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const canOperate = hasRoleAtLeast(currentRole, 'operator');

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
            onSelectMode={handleSelectMode}
            onSelect={() => onSelectModel(model.name)}
          />
        ))}
      </div>
    </div>
  );
};

// --- SUB-COMPONENT FOR INDIVIDUAL CARD ---
const ModelCard = ({ model, canOperate, onSelectMode, onSelect }: { 
    model: ModelInfo, 
    canOperate: boolean,
    onSelectMode: (prefix: string, mode: OperatorMode) => void,
    onSelect: () => void
}) => {
    // Subscribe to specific mode & diagnostics tags
    const opModeVal = useTagStore(state => state.tags[`${model.prefix}:OperatingMode`]?.value);
    const ctrlStatus = useTagStore(state => state.tags[`${model.prefix}:ControllerStatus`]?.value);
    const whyOff = useTagStore(state => state.tags[`${model.prefix}:WhyOff`]?.value);
    const rawMode = typeof opModeVal === 'number' ? opModeVal : 0;
    const mode: OperatingMode = rawMode === 3 ? 3 : rawMode === 2 ? 2 : rawMode === 1 ? 1 : 0;

    return (
        <div className="bg-slate-900 border border-slate-800 rounded-xl p-5 shadow-lg hover:border-indigo-500/30 transition-colors">
            <div className="flex justify-between items-start mb-4">
                <div>
                    <h3 className="text-lg font-bold text-white cursor-pointer hover:text-indigo-400" onClick={onSelect}>
                        {model.name}
                    </h3>
                    <div className="text-xs text-slate-500 font-mono mt-1 flex items-center gap-2">
                        <span>{model.prefix}</span>
                        {typeof ctrlStatus === 'string' && ctrlStatus && (
                            <span className={`px-1.5 py-0.5 rounded text-[10px] font-bold uppercase ${
                                ctrlStatus === 'Identify' ? 'bg-violet-900/60 text-violet-200 border border-violet-500/40' :
                                ctrlStatus === 'Active' ? 'bg-emerald-900/40 text-emerald-300' :
                                ctrlStatus === 'Fault' ? 'bg-red-900/40 text-red-300' :
                                ctrlStatus === 'Monitor' ? 'bg-blue-900/40 text-blue-300' :
                                'bg-slate-800 text-slate-400'
                            }`}>
                                {ctrlStatus}
                            </span>
                        )}
                    </div>
                    {typeof whyOff === 'string' && whyOff && whyOff !== 'OK' && (
                        <div className="text-[11px] font-mono text-amber-400 mt-1 truncate max-w-[220px]" title={whyOff}>
                            {whyOff}
                        </div>
                    )}
                </div>
                {/* Next Run Display */}
                <div className="bg-slate-950 rounded-lg p-2 border border-slate-800">
                     <NextRunDisplay systemPrefix={model.prefix} />
                </div>
            </div>

            <div className="h-px bg-slate-800 my-4"></div>

            <ModeSelector
                mode={mode}
                onSelect={(nextMode) => onSelectMode(model.prefix, nextMode)}
                disabled={!canOperate}
                compact
            />
        </div>
    );
};
