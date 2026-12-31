import React, { useState, useEffect, useRef } from 'react';
import { Play, Square, RefreshCw, Server, AlertCircle, Folder, Upload, CheckCircle2 } from 'lucide-react';
import { apiFetch } from '../lib/api';

interface ControllerInfo {
  id: string; // Folder Name
  models: string[]; // JSON filenames
  active_model?: string; // Currently running model (filename)
  state: any; // Raw state
  last_error?: string | null;
  autostart?: boolean;
  boot_mode?: number; // 0 = Off, 1 = Open Loop
  restart_count?: number;
}

// Helper to parse the Rust Enum JSON serialization
const parseState = (state: any): { status: 'Running' | 'Stopped' | 'Failed', pid?: number } => {
    if (state === 'Stopped') return { status: 'Stopped' };
    if (state === 'Failed') return { status: 'Failed' };
    if (typeof state === 'object' && state.Running !== undefined) {
        return { status: 'Running', pid: state.Running };
    }
    return { status: 'Stopped' }; // Default/Fallback
};

interface DeploymentPanelProps {
  filterId?: string;
  onSaveConfig?: () => void;
  isSaving?: boolean;
  canManage?: boolean;
  onDeployed?: () => void;
}

export const DeploymentPanel: React.FC<DeploymentPanelProps> = ({ filterId, onSaveConfig, isSaving, canManage = true, onDeployed }) => {
    const [controllers, setControllers] = useState<ControllerInfo[]>([]);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [actionId, setActionId] = useState<string | null>(null);
    const [deploying, setDeploying] = useState(false);
    const [deployStatus, setDeployStatus] = useState<{ ok: boolean; text: string } | null>(null);
    const fileInputRef = useRef<HTMLInputElement | null>(null);
    
    // Map of ControllerID -> Selected Model Filename
    const [selections, setSelections] = useState<Record<string, string>>({});

    const fetchControllers = async () => {
        if (controllers.length === 0) setLoading(true);
        try {
            const res = await apiFetch('/api/prox/controllers');
            if (!res.ok) throw new Error(await res.text());
            const data: ControllerInfo[] = await res.json();
            
            // Filter if props provided
            const filteredData = filterId 
              ? data.filter(c => c.id === filterId)
              : data;

            setControllers(filteredData);
            
            // Initial selection logic: default to first model or active model
            setSelections(prev => {
                const newSel = { ...prev };
                filteredData.forEach(c => {
                    // Only set default if not already set by user
                    if (!newSel[c.id]) {
                         if (c.active_model) {
                             newSel[c.id] = c.active_model;
                         } else if (c.models.length > 0) {
                             newSel[c.id] = c.models[0];
                         }
                    }
                });
                return newSel;
            });

            setError(null);
        } catch (err: any) {
            setError(err.message);
        } finally {
            setLoading(false);
        }
    };

    useEffect(() => {
        fetchControllers();
        const interval = setInterval(fetchControllers, 2000); 
        return () => clearInterval(interval);
    }, []);

    const handleStart = async (controllerId: string) => {
        const model = selections[controllerId];
        if (!model) return;
        
        setActionId(controllerId);
        try {
            await apiFetch(`/api/prox/controllers/${controllerId}/start`, { 
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ model_filename: model }) 
            }, true);
            await fetchControllers();
        } catch (err) {
            console.error(err);
        } finally {
            setActionId(null);
        }
    };

    const handleStop = async (controllerId: string) => {
        setActionId(controllerId);
        try {
            await apiFetch(`/api/prox/controllers/${controllerId}/stop`, { method: 'POST' }, true);
            await fetchControllers();
        } catch (err) {
            console.error(err);
        } finally {
            setActionId(null);
        }
    };

    const handleAutostartChange = async (
        controllerId: string,
        autostart: boolean,
        bootMode: number,
    ) => {
        if (!canManage) return;
        const model = selections[controllerId];
        setActionId(controllerId);
        try {
            const res = await apiFetch(
                `/api/prox/controllers/${controllerId}/autostart`,
                {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({
                        autostart,
                        boot_mode: bootMode === 0 ? 0 : 1,
                        model_filename: model || undefined,
                    }),
                },
                true,
            );
            if (!res.ok) {
                throw new Error(await res.text());
            }
            await fetchControllers();
        } catch (err: any) {
            setError(err?.message || 'Failed to update auto-start setting');
        } finally {
            setActionId(null);
        }
    };

    const handleUploadDeploy = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const file = e.target.files?.[0];
        if (!file) return;
        setDeploying(true);
        setDeployStatus(null);
        try {
            const form = new FormData();
            form.append('file', file, file.name);
            const res = await apiFetch('/api/deploy', {
                method: 'POST',
                body: form,
            }, true);
            const text = await res.text();
            if (!res.ok) {
                setDeployStatus({ ok: false, text: text || `Deploy failed (${res.status})` });
            } else {
                let summary = text || 'Deployed successfully';
                try {
                    const parsed = JSON.parse(text);
                    const modelLabel = parsed.saved_filename || parsed.controller_id || file.name;
                    const opcNote = parsed.opc_sync_message ? ` • ${parsed.opc_sync_message}` : '';
                    summary = `Deployed ${modelLabel}${opcNote}`;
                } catch {
                }
                setDeployStatus({ ok: true, text: summary });
                await fetchControllers();
                onDeployed?.();
            }
        } catch (err: any) {
            setDeployStatus({ ok: false, text: err?.message || 'Upload failed' });
        } finally {
            setDeploying(false);
            if (fileInputRef.current) {
                fileInputRef.current.value = '';
            }
        }
    };

    const anyRunning = controllers.some(c => parseState(c.state).status === 'Running');

    return (
        <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden shadow-lg mb-6">
            <div className={`px-4 py-3 border-b-2 flex justify-between items-center transition-colors ${anyRunning ? 'bg-gradient-to-r from-emerald-900/40 to-emerald-800/40 border-emerald-500/30' : 'bg-gradient-to-r from-blue-900/20 to-blue-800/20 border-slate-700'}`}>
                <h3 className="font-extrabold text-slate-100 text-[13px] tracking-wide uppercase flex items-center gap-2">
                    <Server size={16} className={anyRunning ? "text-emerald-400" : "text-blue-400"} />
                    APC Engine Manager
                </h3>
                <div className="flex items-center gap-3">
                    <input
                        ref={fileInputRef}
                        type="file"
                        accept=".json,.zip"
                        onChange={handleUploadDeploy}
                        className="hidden"
                    />
                    <button
                        onClick={() => canManage && fileInputRef.current?.click()}
                        disabled={deploying || !canManage}
                        className="px-3 py-1 bg-indigo-600 hover:bg-indigo-500 disabled:bg-slate-700 disabled:text-slate-400 rounded text-xs font-bold text-white transition flex items-center gap-1.5 disabled:cursor-not-allowed"
                        title={canManage ? "Upload a model.json or .zip Release Bundle exported from Model Studio (auto-syncs OPC UA nodes)" : "Engineer or Admin role required to deploy models"}
                    >
                        <Upload size={13} />
                        {deploying ? 'Deploying...' : 'Deploy .json / .zip'}
                    </button>
                    {onSaveConfig && (
                        <button 
                            onClick={onSaveConfig}
                            disabled={isSaving}
                            className="px-3 py-1 bg-emerald-600 hover:bg-emerald-500 disabled:bg-slate-600 rounded text-xs font-bold text-white transition flex items-center gap-2 disabled:cursor-not-allowed"
                            title="Save current tuning parameters to model file"
                        >
                            💾 {isSaving ? 'Saving...' : 'Save Config'}
                        </button>
                    )}
                    <button onClick={fetchControllers} className="text-slate-400 hover:text-white transition-colors">
                        <RefreshCw size={14} className={loading && controllers.length === 0 ? "animate-spin" : ""} />
                    </button>
                </div>
            </div>

            <div className="p-4 grid gap-4">
                {deployStatus && (
                    <div className={`p-3 rounded text-xs flex items-center gap-2 border ${
                        deployStatus.ok
                            ? 'bg-emerald-950/50 border-emerald-500/40 text-emerald-300'
                            : 'bg-red-900/20 border-red-500/30 text-red-400'
                    }`}>
                        {deployStatus.ok ? <CheckCircle2 size={14} /> : <AlertCircle size={14} />}
                        <span className="font-mono break-all">{deployStatus.text}</span>
                    </div>
                )}
                {error && (
                    <div className="bg-red-900/20 border border-red-500/30 text-red-400 p-3 rounded text-xs flex items-center gap-2">
                        <AlertCircle size={14} />
                        {error}
                    </div>
                )}
                
                {controllers.map(c => {
                    const { status, pid } = parseState(c.state);
                    const isRunning = status === 'Running';
                    const isFailed = status === 'Failed';
                    const autostart = Boolean(c.autostart);
                    const bootMode = c.boot_mode === 0 ? 0 : 1;
                    
                    return (
                        <div key={c.id} className={`border rounded-lg p-4 transition-all ${
                            isRunning
                                ? 'bg-slate-800/60 border-emerald-500/30'
                                : isFailed
                                    ? 'bg-red-950/20 border-red-500/40'
                                    : 'bg-slate-800/30 border-slate-700'
                        }`}>
                            <div className="flex items-start justify-between mb-4">
                                <div className="flex items-center gap-3">
                                    <div className={`p-2 rounded-lg ${isRunning ? 'bg-emerald-500/10 text-emerald-400' : isFailed ? 'bg-red-500/10 text-red-400' : 'bg-blue-500/10 text-blue-400'}`}>
                                        <Folder size={20} />
                                    </div>
                                    <div>
                                        <h4 className="font-bold text-slate-200 text-sm">{c.id}</h4>
                                        <div className="flex items-center gap-2 mt-1">
                                            <div className={`w-1.5 h-1.5 rounded-full ${
                                                isRunning
                                                    ? 'bg-emerald-500 animate-pulse'
                                                    : isFailed
                                                        ? 'bg-red-500'
                                                        : 'bg-slate-600'
                                            }`} />
                                            <span className={`text-[10px] font-mono uppercase ${isFailed ? 'text-red-400 font-bold' : 'text-slate-400'}`}>
                                                {isRunning
                                                    ? `Running (PID: ${pid})`
                                                    : isFailed
                                                        ? 'Failed'
                                                        : 'Stopped'}
                                            </span>
                                            {typeof c.restart_count === 'number' && c.restart_count > 0 && (
                                                <span className="text-[10px] font-mono px-1.5 py-0.5 rounded bg-amber-950/60 border border-amber-500/30 text-amber-300">
                                                    Restarts: {c.restart_count}
                                                </span>
                                            )}
                                        </div>
                                        {c.last_error && (
                                            <div className="text-[11px] font-mono text-red-400 mt-1 break-all">
                                                {c.last_error}
                                            </div>
                                        )}
                                    </div>
                                </div>
                                <div className="text-right">
                                    {isRunning && c.active_model && (
                                        <div className="text-[10px] font-mono bg-emerald-900/40 text-emerald-400 px-2 py-1 rounded border border-emerald-500/20">
                                            Active: {c.active_model}
                                        </div>
                                    )}
                                </div>
                            </div>

                            <div className="flex gap-3">
                                <div className="flex-1">
                                    <select 
                                        value={selections[c.id] || ""}
                                        onChange={(e) => setSelections(prev => ({...prev, [c.id]: e.target.value}))}
                                        disabled={!canManage || isRunning || c.models.length === 0}
                                        className={`w-full text-xs font-mono rounded px-3 py-2 border bg-slate-900 focus:outline-none focus:ring-1 ${!canManage || isRunning ? 'border-slate-700 text-slate-500 cursor-not-allowed' : 'border-slate-600 text-slate-300 focus:border-blue-500'}`}
                                    >
                                        {c.models.length === 0 && <option>No models found</option>}
                                        {c.models.map(m => (
                                            <option key={m} value={m}>{m}</option>
                                        ))}
                                    </select>
                                </div>
                                <button
                                    onClick={() => canManage && (isRunning ? handleStop(c.id) : handleStart(c.id))}
                                    disabled={!canManage || actionId === c.id || (!isRunning && !selections[c.id])}
                                    title={canManage ? (isRunning ? 'Stop controller worker (bumpless shed)' : 'Start controller worker') : 'Engineer or Admin role required'}
                                    className={`px-4 rounded text-xs font-bold transition-all flex items-center gap-2 min-w-[100px] justify-center ${
                                        isRunning 
                                        ? 'bg-rose-900/30 text-rose-400 border border-rose-800 hover:bg-rose-900/50' 
                                        : 'bg-emerald-900/30 text-emerald-400 border border-emerald-800 hover:bg-emerald-900/50'
                                    } disabled:opacity-50 disabled:cursor-not-allowed`}
                                >
                                    {actionId === c.id ? <RefreshCw size={14} className="animate-spin"/> : isRunning ? <Square size={14} fill="currentColor"/> : <Play size={14} fill="currentColor"/>}
                                    {isRunning ? 'STOP' : 'START'}
                                </button>
                            </div>

                            {/* Auto-Start on Boot & Safe Boot Mode */}
                            <div className="mt-3 pt-3 border-t border-slate-700/60 flex flex-wrap items-center justify-between gap-2 text-xs">
                                <label
                                    className={`inline-flex items-center gap-2 select-none ${canManage ? 'cursor-pointer text-slate-300 hover:text-white' : 'cursor-not-allowed text-slate-500'}`}
                                    title="Automatically start this controller when Controller Host boots (always starts in safe OFF or OPEN LOOP mode — never auto-engages Closed Loop)"
                                >
                                    <input
                                        type="checkbox"
                                        checked={autostart}
                                        disabled={!canManage || actionId === c.id}
                                        onChange={(e) => handleAutostartChange(c.id, e.target.checked, bootMode)}
                                        className="rounded border-slate-600 bg-slate-900 text-emerald-500 focus:ring-emerald-500/40"
                                    />
                                    <span className="font-semibold">Auto-Start on Boot</span>
                                </label>

                                <div className="flex items-center gap-2">
                                    <span className="text-[10px] uppercase tracking-wider text-slate-400 font-bold">
                                        Boot Mode
                                    </span>
                                    <select
                                        value={bootMode}
                                        disabled={!canManage || actionId === c.id || !autostart}
                                        onChange={(e) => handleAutostartChange(c.id, autostart, Number(e.target.value))}
                                        title="Safe OperatingMode enforced on boot auto-resume or crash recovery (Closed Loop auto-engage is disabled for safety)"
                                        className={`text-[11px] font-mono rounded px-2 py-1 border bg-slate-900 focus:outline-none ${
                                            autostart && canManage
                                                ? 'border-slate-600 text-slate-200 focus:border-blue-500'
                                                : 'border-slate-800 text-slate-500 cursor-not-allowed'
                                        }`}
                                    >
                                        <option value={1}>OPEN LOOP (Safe)</option>
                                        <option value={0}>OFF (Standby)</option>
                                    </select>
                                </div>
                            </div>
                        </div>
                    );
                })}

                {controllers.length === 0 && !loading && (
                    <div className="text-center py-8 text-slate-500 text-sm italic">
                        No controllers found in ./models
                    </div>
                )}
            </div>
        </div>
    );
};
