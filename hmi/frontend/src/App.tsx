import { useEffect, useState, useRef } from 'react';
import { ProcessTable } from './components/ProcessTable';
import { Sidebar } from './components/Sidebar';
import { ModeSelector, type OperatingMode, type OperatorMode } from './components/ModeSelector';
import { TabNavigation } from './components/TabNavigation'; 
import { PredictionGraph } from './components/PredictionGraph';
import { NextRunDisplay } from './components/NextRunDisplay';
import { TrendsTab } from './components/TrendsTab';
import { TuningTab } from './components/TuningTab';
import { ManageTab } from './components/ManageTab';
import { IdentifyTab } from './components/IdentifyTab';
import { CalcsTab } from './components/CalcsTab';
import { ModelsTab } from './components/ModelsTab';
import { PlantOverview } from './components/PlantOverview';
import { SettingsView } from './components/SettingsView';
import { ControllerDiagnostics } from './components/ControllerDiagnostics';
import { useTagStore } from './store/tagStore';
import { apiChangePassword, apiLogin, apiLogout, apiMe, hasRoleAtLeast, type UserRole } from './lib/api';
import {
  HEARTBEAT_LIVENESS_MS,
  parseControllerRunningState,
  type HostControllerInfo,
} from './lib/controllerState';

// --- TYPES ---
type OpcUpdate = {
  node_id: string;
  value: number | string | boolean | number[];
  timestamp: string;
  status: number;
};

// Represents a node from the YAML file (Flat Structure)
type NodeSpec = {
  node_id: string;
  node_class: string;
  description?: string;
  initial_value?: any; 
};

type ModelConfig = {
  nodes: NodeSpec[];
};

function App() {
    const CONTROLLER_FRESHNESS_WINDOW_MS = 20000;

    const [authReady, setAuthReady] = useState(false);
    const [authenticated, setAuthenticated] = useState(false);
    const [username, setUsername] = useState('');
    const [role, setRole] = useState<UserRole>('viewer');
    const [loginUser, setLoginUser] = useState('');
    const [loginPassword, setLoginPassword] = useState('');
    const [authError, setAuthError] = useState('');
    const [forcePasswordChange, setForcePasswordChange] = useState(false);
    const [showPasswordDialog, setShowPasswordDialog] = useState(false);
    const [currentPassword, setCurrentPassword] = useState('');
    const [newPassword, setNewPassword] = useState('');
    const [passwordStatus, setPasswordStatus] = useState('');

  const [wsConnected, setWsConnected] = useState(false); 
  // DON'T subscribe to tags here - it causes re-render on every update!
  const updateTag = useTagStore(state => state.updateTag);
  const updateTags = useTagStore(state => state.updateTags);
  const resetTags = useTagStore(state => state.resetTags);
  const [modelsVersion, setModelsVersion] = useState(0);
  
  const [descriptions, setDescriptions] = useState<Record<string, string>>({});
  
  // These lists are populated by "Scanning" the YAML structure
  const [cvList, setCvList] = useState<string[]>([]);
  const [mvList, setMvList] = useState<string[]>([]);
  const [dvList, setDvList] = useState<string[]>([]);

  const [configLoaded, setConfigLoaded] = useState(false);
  const [systemPrefix, setSystemPrefix] = useState("");
  const liveOperatingModeVal = useTagStore((state) =>
    systemPrefix ? state.tags[`${systemPrefix}:OperatingMode`]?.value : undefined
  );
  const operatingMode: OperatingMode = (() => {
    const mode = Number(liveOperatingModeVal);
    return mode === 3 ? 3 : mode === 2 ? 2 : mode === 1 ? 1 : 0;
  })();
  
  // Default active model
  const [activeModel, setActiveModel] = useState("Plant Overview"); 
  const [activeTab, setActiveTab] = useState("Overview");  

  const [dataStale, setDataStale] = useState(false);
    const [controllerRunning, setControllerRunning] = useState<boolean | null>(null);
    const [controllerSummary, setControllerSummary] = useState<any | null>(null);
    const [hostControllers, setHostControllers] = useState<Record<string, HostControllerInfo>>({});
    const [hostsLoaded, setHostsLoaded] = useState(false);
    const [modelSampleTime, setModelSampleTime] = useState<number>(10);
    const activeLastTickMs = useTagStore((state) =>
      systemPrefix ? state.lastTickAt[systemPrefix] : undefined
    );
    const activeHeartbeatAlive =
      typeof activeLastTickMs === 'number' &&
      Date.now() - activeLastTickMs <= HEARTBEAT_LIVENESS_MS;
    const activeControllerOnline = controllerRunning === true || activeHeartbeatAlive;

  const ws = useRef<WebSocket | null>(null);

    const getControllerLiveness = () => {
        if (!systemPrefix) {
            return { isFresh: false, nodeId: '', ageMs: Number.POSITIVE_INFINITY };
        }

        const tags = useTagStore.getState().tags;
        const candidateNodes = [
            `${systemPrefix}:Heartbeat`,
            `${systemPrefix}:NextRun`,
            `${systemPrefix}:SolverStatus`,
            `${systemPrefix}:OperatingMode`,
        ];

        let bestAgeMs = Number.POSITIVE_INFINITY;
        let freshestNode = '';

        candidateNodes.forEach(nodeId => {
            const timestamp = tags[nodeId]?.timestamp;
            if (!timestamp) return;

            const tsMs = new Date(timestamp).getTime();
            if (!Number.isFinite(tsMs)) return;

            const ageMs = Date.now() - tsMs;
            if (ageMs < bestAgeMs) {
                bestAgeMs = ageMs;
                freshestNode = nodeId;
            }
        });

        return {
            isFresh: bestAgeMs <= CONTROLLER_FRESHNESS_WINDOW_MS,
            nodeId: freshestNode,
            ageMs: bestAgeMs,
        };
    };

    useEffect(() => {
        const bootstrapAuth = async () => {
            try {
                const me = await apiMe();
                if (me.authenticated && me.username && me.role) {
                    setAuthenticated(true);
                    setUsername(me.username);
                    setRole(me.role);
                    setForcePasswordChange(me.force_password_change);
                }
            } finally {
                setAuthReady(true);
            }
        };
        bootstrapAuth();
    }, []);

    // Keep auth session alive while HMI is open.
    useEffect(() => {
        if (!authenticated) return;

        let cancelled = false;

        const keepAlive = async () => {
            try {
                const me = await apiMe();
                if (cancelled) return;

                if (!me.authenticated) {
                    setAuthenticated(false);
                    setUsername('');
                    setRole('viewer');
                    setForcePasswordChange(false);
                    setAuthError('Session expired. Please log in again.');
                    return;
                }

                if (me.username && me.role) {
                    setUsername(me.username);
                    setRole(me.role);
                    setForcePasswordChange(me.force_password_change);
                }
            } catch {
                // Ignore transient network errors; next keepalive will retry.
            }
        };

        const interval = setInterval(() => {
            void keepAlive();
        }, 5 * 60 * 1000);

        const onVisibilityChange = () => {
            if (document.visibilityState === 'visible') {
                void keepAlive();
            }
        };

        document.addEventListener('visibilitychange', onVisibilityChange);
        void keepAlive();

        return () => {
            cancelled = true;
            clearInterval(interval);
            document.removeEventListener('visibilitychange', onVisibilityChange);
        };
    }, [authenticated]);

  // 1. CONFIG LOAD (YAML Structure Inference)
  useEffect(() => {
        if (!authenticated) return;
    if (activeModel === "Plant Overview") {
        setSystemPrefix("");
        setConfigLoaded(true);
        return;
    }

    const controller = new AbortController();
    const selectedModel = activeModel;

    setConfigLoaded(false);
    setSystemPrefix("");
    setCvList([]);
    setMvList([]);
    setDvList([]);
    setDescriptions({});

    fetch(`/api/model?file=${selectedModel}`, { signal: controller.signal })
      .then(res => res.json())
      .then((data: ModelConfig) => {
        if (controller.signal.aborted) return;
        const nodes = data.nodes;
        
        // Find system prefix (e.g., "VP_Splitter", "VP_PassBalancing")
        const systemNode = nodes.find(n => n.node_id.endsWith(":ControlNodes"));
        const prefix = systemNode ? systemNode.node_id.replace(":ControlNodes", "") : "System";
        setSystemPrefix(prefix);
        console.log("🔧 System node prefix:", prefix);
        
        // 1. FILTER: Exclude "System" AND "ControlNodes"
        const potentialTags = nodes.filter(n => 
            n.node_class === "Object" && 
            !n.node_id.endsWith(":ControlNodes")
        );
        
        const allNodeIds = new Set(nodes.map(n => n.node_id));
        
        const detectedCVs: string[] = [];
        const detectedMVs: string[] = [];
        const detectedDVs: string[] = []; // <--- 1. New Array
        const descriptionsMap: Record<string, string> = {};
        
        potentialTags.forEach(tag => {
            // Store description if available
            if (tag.description) {
                descriptionsMap[tag.node_id] = tag.description;
            }
            
            // CVs have a Prediction array
            const hasPrediction = allNodeIds.has(`${tag.node_id}:Prediction`);
            // MVs have a FuturePlan array
            const hasFuturePlan = allNodeIds.has(`${tag.node_id}:FuturePlan`);
            
            if (hasPrediction) {
                detectedCVs.push(tag.node_id);
            } else if (hasFuturePlan) {
                detectedMVs.push(tag.node_id);
            } else {
                // <--- 2. UPDATED LOGIC
                // If it's an Object but has no Prediction or FuturePlan, 
                // we treat it as a Disturbance Variable (DV).
                detectedDVs.push(tag.node_id);
            }
        });

        setCvList(detectedCVs);
        setMvList(detectedMVs);
        setDvList(detectedDVs); // <--- 3. Set State
        setDescriptions(descriptionsMap);
                setConfigLoaded(true);
      })
      .catch(err => {
                    if (controller.signal.aborted) return;
          console.error("Failed to load config:", err);
                    setSystemPrefix("");
          setConfigLoaded(true);
      });

        return () => {
            controller.abort();
        };
        }, [activeModel, authenticated]);

  // 2. WEBSOCKET (with rAF batching + exponential-backoff auto-reconnect)
  useEffect(() => {
    if (!authenticated || forcePasswordChange) return;

    let disposed = false;
    let reconnectAttempt = 0;
    let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
    let rafId: number | null = null;
    let flushTimer: ReturnType<typeof setTimeout> | null = null;
    let pendingBatch: OpcUpdate[] = [];

    const flushBatch = () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (flushTimer !== null) {
        clearTimeout(flushTimer);
        flushTimer = null;
      }
      if (pendingBatch.length === 0) return;
      const batch = pendingBatch;
      pendingBatch = [];
      updateTags(batch);
    };

    const scheduleFlush = () => {
      if (document.hidden) {
        if (flushTimer === null) {
          flushTimer = setTimeout(flushBatch, 250);
        }
      } else if (rafId === null) {
        rafId = window.requestAnimationFrame(flushBatch);
      }
    };

    const onVisibilityChange = () => {
      if (!document.hidden) {
        flushBatch();
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);

    const connect = () => {
      if (disposed) return;
      const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
      const url = `${protocol}//${window.location.host}/ws`;
      const socket = new WebSocket(url);
      ws.current = socket;

      socket.onopen = () => {
        if (disposed) {
          socket.close();
          return;
        }
        reconnectAttempt = 0;
        setWsConnected(true);
        socket.send(JSON.stringify({ type: 'REFRESH' }));
      };

      socket.onclose = () => {
        setWsConnected(false);
        if (ws.current === socket) {
          ws.current = null;
        }
        if (!disposed) {
          const delayMs = Math.min(1000 * Math.pow(2, reconnectAttempt), 10000);
          reconnectAttempt = Math.min(reconnectAttempt + 1, 5);
          reconnectTimer = setTimeout(connect, delayMs);
        }
      };

      socket.onerror = () => {
        socket.close();
      };

      socket.onmessage = (event) => {
        try {
          const msg: OpcUpdate = JSON.parse(event.data);
          pendingBatch.push(msg);
          scheduleFlush();
        } catch (e) {
          console.error(e);
        }
      };
    };

    connect();

    return () => {
      disposed = true;
      document.removeEventListener('visibilitychange', onVisibilityChange);
      if (reconnectTimer) clearTimeout(reconnectTimer);
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      if (flushTimer !== null) clearTimeout(flushTimer);
      pendingBatch = [];
      if (ws.current) {
        ws.current.close();
        ws.current = null;
      }
      setWsConnected(false);
    };
  }, [authenticated, forcePasswordChange, updateTags]);

  // 3. HYDRATE TAGS FROM OPC UA ON MODEL SWITCH
  useEffect(() => {
    if (!systemPrefix) return;

    if (ws.current && ws.current.readyState === WebSocket.OPEN) {
      ws.current.send(JSON.stringify({ type: 'REFRESH' }));
    }
  }, [systemPrefix]);

  // 4. CONTROLLER LIVENESS CHECK
  useEffect(() => {
    if (!systemPrefix) {
      setDataStale(false);
      return;
    }

    const checkLiveness = () => {
      const liveness = getControllerLiveness();
      setDataStale(!liveness.isFresh);
    };

    // Evaluate immediately on controller switch, then poll every 2s.
    checkLiveness();
    const interval = setInterval(checkLiveness, 2000);
    const onVisible = () => {
      if (!document.hidden) checkLiveness();
    };
    document.addEventListener('visibilitychange', onVisible);

    return () => {
      clearInterval(interval);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [systemPrefix]);

    // 5. CONTROLLER RUNNING STATUS ACROSS ALL REACHABLE HOSTS (from /api/prox/controllers)
    useEffect(() => {
        if (!authenticated) return;

        const isControllerView = activeModel !== "Plant Overview" && activeModel !== "Settings";
        if (!isControllerView) {
            setControllerRunning(null);
            setControllerSummary(null);
        }

        let isCancelled = false;
        let sampleTimeFetchedFor: string | null = null;

        const refreshControllerState = async () => {
            try {
                const res = await fetch('/api/prox/controllers');
                if (!res.ok) return;

                const controllers = await res.json();
                if (isCancelled || !Array.isArray(controllers)) return;

                const hostMap: Record<string, HostControllerInfo> = {};
                for (const c of controllers) {
                    if (!c || typeof c.id !== 'string') continue;
                    const running = parseControllerRunningState(c.state);
                    const existing = hostMap[c.id];
                    // If duplicate ID exists across hosts, prefer the running instance
                    if (!existing || (running && !existing.running)) {
                        hostMap[c.id] = {
                            id: c.id,
                            running,
                            hostName: typeof c.supervisor_name === 'string' ? c.supervisor_name : undefined,
                        };
                    }
                }
                setHostControllers(hostMap);
                setHostsLoaded(true);

                if (!isControllerView) return;

                const target = controllers.find((controller: any) =>
                    controller?.id === activeModel || (systemPrefix && controller?.id === systemPrefix)
                );

                if (!target) {
                    setControllerRunning(false);
                    setControllerSummary(null);
                    return;
                }

                setControllerRunning(parseControllerRunningState(target.state));
                setControllerSummary(target);

                // Prefer live OPC UA SampleTime; otherwise fetch model JSON once per controller switch.
                const opcSampleTime = systemPrefix
                    ? useTagStore.getState().tags[`${systemPrefix}:SampleTime`]?.value
                    : undefined;
                if (typeof opcSampleTime === 'number' && opcSampleTime > 0) {
                    setModelSampleTime(opcSampleTime);
                    sampleTimeFetchedFor = target.id;
                } else if (sampleTimeFetchedFor !== target.id) {
                    sampleTimeFetchedFor = target.id;
                    try {
                        const modelRes = await fetch(`/api/controller/model?controller_id=${encodeURIComponent(target.id)}`);
                        if (modelRes.ok) {
                            const modelData = await modelRes.json();
                            const ts = modelData?.tuning?.sample_time ?? modelData?.sample_time;
                            if (typeof ts === 'number' && ts > 0 && !isCancelled) {
                                setModelSampleTime(ts);
                            }
                        }
                    } catch {
                    }
                }
            } catch {
            }
        };

        refreshControllerState();
        const interval = setInterval(refreshControllerState, 5000);

        return () => {
            isCancelled = true;
            clearInterval(interval);
        };
    }, [authenticated, activeModel, systemPrefix]);

  const handleWrite = (nodeId: string, newValue: string | number | boolean) => {
        if (!hasRoleAtLeast(role, 'operator')) return;
    if (!ws.current || ws.current.readyState !== WebSocket.OPEN) return;
    
    let payload: any;
    if (typeof newValue === 'string') {
      payload = { type: "WRITE", nodeId: nodeId, value: newValue };
    } else if (typeof newValue === 'boolean') {
      payload = { type: "WRITE", nodeId: nodeId, value: newValue };
    } else {
      payload = { type: "WRITE", nodeId: nodeId, value: Number(newValue) };
    }
    
    ws.current.send(JSON.stringify(payload));
  };

  const getStatusColor = () => {
    if (!wsConnected) return "bg-red-500"; 

        if (systemPrefix) {
            if (controllerRunning === false) return "bg-red-500";
            if (controllerRunning === null) return "bg-amber-500 animate-pulse";

            const liveness = getControllerLiveness();
            if (!liveness.isFresh || dataStale) return "bg-amber-500 animate-pulse";
            return "bg-emerald-500";
        }

        if (dataStale) return "bg-amber-500 animate-pulse";
    const plcStatus = useTagStore.getState().tags["System:PlcConnection"]?.value;
    if (plcStatus === 1) return "bg-emerald-500"; 
    return "bg-amber-500 animate-pulse"; 
  };

  const getStatusText = () => {
      if (!wsConnected) return "Server Disconnected";

            if (systemPrefix) {
          if (controllerRunning === false) return "System Offline";
          if (controllerRunning === null) return "Checking controller...";

                                        const liveness = getControllerLiveness();
                                        if (!liveness.nodeId) return "Data Stale (No Live Controller Signals)";
                                        if (!liveness.isFresh || dataStale) return "Data Stale (Controller Updates Delayed)";
                    return "System Online";
            }

            if (dataStale) return "Data Stale (Heartbeat Lost)";
      const plcStatus = useTagStore.getState().tags["System:PlcConnection"]?.value;
      if (plcStatus === 1) return "System Online";
      return "Connecting to PLC...";
  };

  const handleSelectMode = (newMode: OperatorMode) => {
      if (!hasRoleAtLeast(role, 'operator')) return;
      if (!systemPrefix) return;
      const nodeId = `${systemPrefix}:OperatingMode`;
      updateTag({
        node_id: nodeId,
        value: newMode,
        timestamp: new Date().toISOString(),
        status: 1,
      });
      console.log(`📩 Web Command: Write ${newMode} to ${nodeId}`);
      handleWrite(nodeId, newMode);
  };

    const canOperate = hasRoleAtLeast(role, 'operator');
    const canEngineer = hasRoleAtLeast(role, 'engineer');
    const canAdmin = role === 'admin';

    const tabs = canEngineer
        ? ["Overview", "Trends", "Models", "Tuning", "Identify", "Calcs", "Manage", "Details"]
        : canOperate
            ? ["Overview", "Trends", "Models", "Tuning", "Details"]
            : ["Overview", "Trends", "Models", "Details"];

    useEffect(() => {
        if (!tabs.includes(activeTab)) {
            setActiveTab(tabs[0]);
        }
    }, [activeTab, tabs]);

    const onLogin = async (e: React.FormEvent) => {
        e.preventDefault();
        setAuthError('');
        try {
            const result = await apiLogin(loginUser.trim(), loginPassword);
            setAuthenticated(true);
            setUsername(result.username);
            setRole(result.role);
            setForcePasswordChange(result.force_password_change);
            setLoginPassword('');
        } catch (error: any) {
            setAuthError(error?.message || 'Login failed');
        }
    };

    const onLogout = async () => {
        try {
            await apiLogout();
        } finally {
            setAuthenticated(false);
            setUsername('');
            setRole('viewer');
            setForcePasswordChange(false);
            setShowPasswordDialog(false);
            resetTags();
            if (ws.current) {
                ws.current.close();
                ws.current = null;
            }
        }
    };

    const openChangePassword = () => {
        setPasswordStatus('');
        setCurrentPassword('');
        setNewPassword('');
        setShowPasswordDialog(true);
    };

    const onChangePassword = async (e: React.FormEvent) => {
        e.preventDefault();
        setPasswordStatus('');
        if (!forcePasswordChange && !currentPassword.trim()) {
            setPasswordStatus('❌ Current password is required');
            return;
        }
        if (newPassword.trim().length < 8) {
            setPasswordStatus('❌ New password must be at least 8 characters');
            return;
        }

        try {
            await apiChangePassword(forcePasswordChange ? '' : currentPassword, newPassword.trim());
            const me = await apiMe();
            if (!me.authenticated || !me.username || !me.role) {
                setAuthenticated(false);
                setUsername('');
                setRole('viewer');
                setForcePasswordChange(false);
                setShowPasswordDialog(false);
                setPasswordStatus('✅ Password changed. Please sign in again.');
                return;
            }

            setAuthenticated(true);
            setUsername(me.username);
            setRole(me.role);
            setForcePasswordChange(me.force_password_change);
            setShowPasswordDialog(false);
            setCurrentPassword('');
            setNewPassword('');
            setPasswordStatus('✅ Password changed');
        } catch (error: any) {
            setPasswordStatus(error?.message || '❌ Password change failed');
        }
    };

    if (!authReady) {
        return <div className="h-screen bg-slate-950 flex items-center justify-center text-slate-400">Loading session...</div>;
    }

    if (!authenticated) {
        return (
            <div className="h-screen bg-slate-950 flex items-center justify-center text-slate-200">
                <form onSubmit={onLogin} className="w-full max-w-sm bg-slate-900 border border-slate-800 rounded-xl p-6 space-y-4">
                      <h1 className="text-xl font-bold text-white">AuTHRity Login</h1>
                    <input
                        value={loginUser}
                        onChange={(e) => setLoginUser(e.target.value)}
                        placeholder="Username"
                        className="w-full bg-slate-950 border border-slate-700 rounded px-3 py-2"
                    />
                    <input
                        type="password"
                        value={loginPassword}
                        onChange={(e) => setLoginPassword(e.target.value)}
                        placeholder="Password"
                        className="w-full bg-slate-950 border border-slate-700 rounded px-3 py-2"
                    />
                    {authError && <div className="text-rose-400 text-sm">{authError}</div>}
                    <button className="w-full bg-indigo-600 hover:bg-indigo-500 rounded py-2 font-bold">Sign in</button>
                </form>
            </div>
        );
    }

    if (!configLoaded && activeModel !== "Plant Overview") return <div className="h-screen bg-slate-900 flex items-center justify-center text-slate-500">Loading Configuration...</div>;

  return (
    <div className="flex h-screen bg-slate-950 font-mono text-slate-200 overflow-hidden">
      
            <Sidebar
                activeModel={activeModel}
                onSelect={setActiveModel}
                allowSettings={canEngineer}
                username={username}
                role={role}
                modelsVersion={modelsVersion}
                hostControllers={hostControllers}
                hostsLoaded={hostsLoaded}
                onChangePassword={openChangePassword}
                onLogout={onLogout}
            />

      <div className="flex-1 flex flex-col h-screen overflow-hidden">
        
        {/* --- VIEW SWITCHER --- */}
        {activeModel === "Settings" ? (
            canEngineer ? <SettingsView isAdmin={canAdmin} /> : <div className="h-full flex items-center justify-center text-slate-500">Forbidden</div>
        ) : activeModel === "Plant Overview" ? (
            <PlantOverview
                wsRef={ws}
                onSelectModel={setActiveModel}
                currentRole={role}
                hostControllers={hostControllers}
                hostsLoaded={hostsLoaded}
            />
        ) : (
            <>
                <header className="h-16 bg-slate-900 border-b border-slate-800 flex items-center justify-between px-8 shadow-sm z-10 shrink-0">
                <div>
                    <h2 className="text-xl font-bold text-white tracking-tight">{activeModel}</h2>
                    <div className="flex items-center gap-2 text-xs text-slate-500 mt-1">
                        <span className={`w-2 h-2 rounded-full transition-colors duration-500 ${getStatusColor()}`}></span>
                        {getStatusText()}
                    </div>
                </div>
                </header>

                <div className="flex items-center justify-between border-b border-slate-800 bg-slate-900/50 px-8 shrink-0">
                    <TabNavigation 
                        tabs={tabs} 
                        activeTab={activeTab} 
                        onTabChange={setActiveTab} 
                    />

                    <div className="flex items-center gap-6 py-2">
                        <NextRunDisplay systemPrefix={systemPrefix} offline={!activeControllerOnline} />
                        <div className="w-px h-8 bg-slate-700/50"></div>
                        <ModeSelector
                            mode={activeControllerOnline ? operatingMode : 0}
                            onSelect={handleSelectMode}
                            disabled={!canOperate || !systemPrefix || !activeControllerOnline}
                        />
                    </div>
                </div>

                <main className="flex-1 overflow-y-auto p-8">
                    {activeTab === "Overview" && (
                        <div className="animate-in fade-in duration-300">
                            {/* CV TABLE */}
                            <ProcessTable 
                                title="Controlled Variables (CVs)" 
                                rowHeaders={cvList} 
                                descriptions={descriptions}
                                wsRef={ws} 
                                currentRole={role}
                                columns={[
                                    { header: "Description", suffix: "Description" },
                                    { header: "Status", suffix: "Status" },
                                    { header: "Low", suffix: "LowLimit" },
                                    { header: "PV", suffix: "PV" },
                                    { header: "Steady", suffix: "SteadyState" },
                                    { header: "High", suffix: "HighLimit" },
                                ]}
                            />
                            {/* --- ADDED: DV TABLE --- */}
                            {dvList.length > 0 && (
                                <ProcessTable 
                                    title="Disturbance Variables (DVs)" 
                                    rowHeaders={dvList} 
                                    descriptions={descriptions}
                                    wsRef={ws} 
                                    currentRole={role}
                                    columns={[
                                        { header: "Description", suffix: "Description" },
                                        { header: "Low",    suffix: "LowLimit" },
                                        { header: "PV",     suffix: "PV" },
                                        { header: "High",   suffix: "HighLimit" },
                                    ]}
                                />
                            )}

                            {/* MV TABLE */}
                            <ProcessTable 
                                title="Manipulated Variables (MVs)" 
                                rowHeaders={mvList} 
                                descriptions={descriptions}
                                wsRef={ws}
                                currentRole={role}
                                columns={[
                                    { header: "Description", suffix: "Description" },
                                    { header: "Service", suffix: "Enabled" },
                                    { header: "Status", suffix: "Status" },
                                    { header: "Low", suffix: "LowLimit" },
                                    { header: "PV", suffix: "PV" },
                                    { header: "SP", suffix: "SP" },
                                    { header: "Steady", suffix: "SteadyState" },
                                    { header: "High", suffix: "HighLimit" },
                                    { header: "Move", suffix: "LastMove" },
                                ]}
                            />

                            {/* PREDICTION GRAPH */}
                            <PredictionGraph 
                                cvList={cvList}
                                mvList={mvList}
                                sampleTime={modelSampleTime}
                            />
                        </div>
                    )}
                    {activeTab === "Trends" && (
                        <div className="animate-in fade-in duration-300">
                            <TrendsTab 
                                cvList={cvList}
                                mvList={mvList}
                                dvList={dvList}
                                descriptions={descriptions}
                            />
                        </div>
                    )}
                    {activeTab === "Models" && (
                        <div className="animate-in fade-in duration-300">
                            <ModelsTab controllerId={systemPrefix} />
                        </div>
                    )}
                    {activeTab === "Tuning" && (
                        <div className="animate-in fade-in duration-300">
                            <TuningTab 
                                cvList={cvList}
                                mvList={mvList}
                                dvList={dvList}
                                descriptions={descriptions}
                                wsRef={ws}
                                systemPrefix={systemPrefix}
                                currentRole={role}
                            />
                        </div>
                    )}
                    {activeTab === "Identify" && canEngineer && (
                        <div className="animate-in fade-in duration-300">
                            <IdentifyTab
                                systemPrefix={systemPrefix}
                                wsRef={ws}
                                cvList={cvList}
                                mvList={mvList}
                                descriptions={descriptions}
                                currentRole={role}
                            />
                        </div>
                    )}
                    {activeTab === "Calcs" && canEngineer && (
                        <div className="animate-in fade-in duration-300">
                            <CalcsTab
                                systemPrefix={systemPrefix}
                                wsRef={ws}
                                cvList={cvList}
                                mvList={mvList}
                                dvList={dvList}
                                currentRole={role}
                            />
                        </div>
                    )}
                    {activeTab === "Manage" && (
                        <div className="animate-in fade-in duration-300">
                            <ManageTab 
                                systemPrefix={systemPrefix}
                                wsRef={ws}
                                cvList={cvList}
                                mvList={mvList}
                                dvList={dvList}
                                currentRole={role}
                                onDeployed={() => setModelsVersion(v => v + 1)}
                            />
                        </div>
                    )}
                    {activeTab === "Details" && (
                        <div className="h-full flex flex-col">
                            <ControllerDiagnostics
                                controllerId={systemPrefix || activeModel}
                                summary={controllerSummary}
                            />
                        </div>
                    )}
                    <div className="text-center text-xs text-slate-600 mt-8 mb-4">
                        AuTHRity Web HMI • Powered by Rust & React
                    </div>
                </main>
            </>
        )}
      </div>

            {(forcePasswordChange || showPasswordDialog) && (
                <div className="fixed inset-0 bg-black/70 flex items-center justify-center z-50">
                    <form onSubmit={onChangePassword} className="w-full max-w-md bg-slate-900 border border-slate-700 rounded-xl p-6 space-y-4">
                        <h3 className="text-lg font-bold text-white">{forcePasswordChange ? 'Password Update Required' : 'Change Password'}</h3>
                        <p className="text-xs text-slate-400">
                            {forcePasswordChange
                                ? 'You must set a new password before continuing. Current password is not required.'
                                : 'Update your account password.'}
                        </p>
                        {!forcePasswordChange && (
                            <input
                                type="password"
                                value={currentPassword}
                                onChange={(e) => setCurrentPassword(e.target.value)}
                                placeholder="Current password"
                                className="w-full bg-slate-950 border border-slate-700 rounded px-3 py-2"
                            />
                        )}
                        <input
                            type="password"
                            value={newPassword}
                            onChange={(e) => setNewPassword(e.target.value)}
                            placeholder="New password"
                            className="w-full bg-slate-950 border border-slate-700 rounded px-3 py-2"
                        />
                        {passwordStatus && <div className="text-sm text-slate-300">{passwordStatus}</div>}
                        <div className="flex items-center gap-2">
                            {!forcePasswordChange && (
                                <button
                                    type="button"
                                    onClick={() => setShowPasswordDialog(false)}
                                    className="flex-1 bg-slate-800 hover:bg-slate-700 rounded py-2 font-bold"
                                >
                                    Cancel
                                </button>
                            )}
                            <button className="flex-1 bg-indigo-600 hover:bg-indigo-500 rounded py-2 font-bold">
                                Update Password
                            </button>
                        </div>
                    </form>
                </div>
            )}
    </div>
  );
}

export default App;