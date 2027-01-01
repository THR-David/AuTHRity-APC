import { Cpu, Layers, Settings } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTagStore } from "../store/tagStore";
import {
    resolveControllerVisualState,
    type HostControllerInfo,
} from "../lib/controllerState";

interface SidebarProps {
    activeModel: string;
    onSelect: (model: string) => void;
    allowSettings: boolean;
    username: string;
    role: string;
    modelsVersion?: number;
    hostControllers: Record<string, HostControllerInfo>;
    hostsLoaded: boolean;
    onChangePassword: () => void;
    onLogout: () => void;
}


export const Sidebar = ({
    activeModel,
    onSelect,
    allowSettings,
    username,
    role,
    modelsVersion = 0,
    hostControllers,
    hostsLoaded,
    onChangePassword,
    onLogout,
}: SidebarProps) => {
    const [modelList, setModelList] = useState<string[]>([]);
    const [accountMenuOpen, setAccountMenuOpen] = useState(false);
    const [nowMs, setNowMs] = useState<number>(() => Date.now());
    const accountMenuRef = useRef<HTMLDivElement | null>(null);

    useEffect(() => {
        const timer = setInterval(() => setNowMs(Date.now()), 5000);
        return () => clearInterval(timer);
    }, []);

    useEffect(() => {
        // Fetch list of available models from Backend (re-runs after new deployment)
        fetch('/api/models')
            .then(res => res.json())
            .then(data => { if (Array.isArray(data)) setModelList(data); })
            .catch(err => console.error("Failed to load model list", err));
    }, [modelsVersion]);

    useEffect(() => {
        if (!accountMenuOpen) return;
        const onMouseDown = (event: MouseEvent) => {
            if (!accountMenuRef.current?.contains(event.target as Node)) {
                setAccountMenuOpen(false);
            }
        };
        const onKeyDown = (event: KeyboardEvent) => {
            if (event.key === 'Escape') {
                setAccountMenuOpen(false);
            }
        };
        document.addEventListener('mousedown', onMouseDown);
        document.addEventListener('keydown', onKeyDown);
        return () => {
            document.removeEventListener('mousedown', onMouseDown);
            document.removeEventListener('keydown', onKeyDown);
        };
    }, [accountMenuOpen]);

    const handleChangePassword = () => {
        setAccountMenuOpen(false);
        onChangePassword();
    };

    const handleLogout = () => {
        setAccountMenuOpen(false);
        onLogout();
    };

    return (
        <aside className="w-64 bg-slate-900 border-r border-slate-800 flex flex-col h-screen shrink-0">
            {/* Logo Area */}
            <div className="h-16 flex items-center gap-3 px-5 border-b border-slate-800 bg-slate-950">
                <img
                    src="/favicon.svg"
                    alt="AuTHRity"
                    className="w-9 h-9 rounded-lg shrink-0 shadow-md"
                />
                <div className="min-w-0">
                    <h1 className="font-bold text-lg tracking-wider text-slate-100 leading-tight">AuTHRity</h1>
                    <div className="text-[10px] font-bold uppercase tracking-widest text-slate-500 leading-none">
                        Web HMI
                    </div>
                </div>
            </div>

            {/* Menu */}
            <nav className="flex-1 p-4 space-y-2 overflow-y-auto">
                <button 
                    onClick={() => onSelect("Plant Overview")}
                    className={`w-full flex items-center gap-3 px-3 py-2.5 rounded-lg text-sm font-bold transition-all duration-200 mb-4
                    ${activeModel === "Plant Overview" 
                        ? "bg-indigo-500 text-white shadow-lg shadow-indigo-500/20" 
                        : "bg-slate-800 text-slate-300 hover:bg-slate-700"
                    }`}
                >
                    <Layers size={18} className="shrink-0" />
                    <span className="truncate">Plant Overview</span>
                </button>

                <div className="text-xs font-bold text-slate-500 uppercase px-3 mb-2">Controllers</div>
                
                {/* DYNAMIC MODEL LIST */}
                {modelList.map((modelName) => (
                    <SidebarControllerItem
                        key={modelName}
                        modelName={modelName}
                        isActive={activeModel === modelName}
                        hostInfo={hostControllers[modelName]}
                        hostsLoaded={hostsLoaded}
                        nowMs={nowMs}
                        onSelect={() => onSelect(modelName)}
                    />
                ))}
            </nav>

            {/* Footer */}
            <div className="p-4 border-t border-slate-800 bg-slate-950 space-y-2">
                {allowSettings && (
                    <button 
                        onClick={() => onSelect("Settings")}
                        className={`w-full flex items-center gap-3 px-3 py-2 rounded-lg text-sm font-bold transition-all duration-200
                        ${activeModel === "Settings" 
                            ? "bg-slate-800 text-white" 
                            : "text-slate-500 hover:bg-slate-900 hover:text-slate-300"
                        }`}
                    >
                        <Settings size={18} />
                        Settings
                    </button>
                )}
                
                <div className="flex items-center gap-3 text-slate-400 text-sm px-2 pt-2 border-t border-slate-900">
                    <div className="w-2 h-2 rounded-full bg-emerald-500 animate-pulse"></div>
                    <span>System Online</span>
                </div>

                <div className="mt-2 rounded-lg border border-slate-800 bg-slate-900/60 p-2 text-xs">
                    <div className="flex items-center justify-between gap-2">
                        <div className="text-slate-500">Logged in as</div>
                        <div className="relative" ref={accountMenuRef}>
                            <button
                                onClick={() => setAccountMenuOpen(open => !open)}
                                className="inline-flex items-center justify-center rounded p-1.5 text-slate-400 hover:text-indigo-300 hover:bg-slate-800"
                                title="Account settings"
                                aria-label="Account settings"
                            >
                                <Settings size={14} />
                            </button>
                            {accountMenuOpen && (
                                <div className="absolute right-0 bottom-full mb-1 w-36 rounded border border-slate-700 bg-slate-900 shadow-lg z-20">
                                    <button
                                        onClick={handleChangePassword}
                                        className="w-full text-left px-3 py-2 text-xs text-slate-200 hover:bg-slate-800"
                                    >
                                        Change password
                                    </button>
                                    <button
                                        onClick={handleLogout}
                                        className="w-full text-left px-3 py-2 text-xs text-slate-200 hover:bg-slate-800"
                                    >
                                        Logout
                                    </button>
                                </div>
                            )}
                        </div>
                    </div>
                    <div className="mt-0.5 flex items-center justify-between gap-2">
                        <div className="text-slate-200 font-bold truncate">{username}</div>
                        <div className="text-indigo-400 uppercase tracking-wider shrink-0">{role}</div>
                    </div>
                </div>
            </div>
        </aside>
    );
};

const SidebarControllerItem = ({
    modelName,
    isActive,
    hostInfo,
    hostsLoaded,
    nowMs,
    onSelect,
}: {
    modelName: string;
    isActive: boolean;
    hostInfo?: HostControllerInfo;
    hostsLoaded: boolean;
    nowMs: number;
    onSelect: () => void;
}) => {
    const opModeVal = useTagStore(s => s.tags[`${modelName}:OperatingMode`]?.value);
    const ctrlStatusVal = useTagStore(s => s.tags[`${modelName}:ControllerStatus`]?.value);
    const activeInterlocksVal = useTagStore(s => s.tags[`${modelName}:ActiveInterlocks`]?.value);
    const lastTickMs = useTagStore(s => s.lastTickAt[modelName]);

    const visual = resolveControllerVisualState({
        name: modelName,
        opModeVal,
        ctrlStatusVal,
        activeInterlocksVal,
        lastTickMs,
        nowMs,
        hostInfo,
        hostsLoaded,
    });

    return (
        <button
            onClick={onSelect}
            title={visual.tooltip}
            className={`w-full flex items-center justify-between gap-2 px-3 py-2.5 rounded-lg text-sm font-medium transition-all duration-200 text-left
            ${isActive
                ? "bg-indigo-600/10 text-slate-100 border border-indigo-500/30 shadow-[0_0_15px_rgba(79,70,229,0.12)]"
                : visual.isOnline
                    ? "text-slate-300 hover:bg-slate-800/50 hover:text-slate-100"
                    : "text-slate-500 hover:bg-slate-800/40 hover:text-slate-300"
            }`}
        >
            <span className="flex items-center gap-2.5 min-w-0">
                <Cpu size={17} className={`shrink-0 transition-colors ${visual.sidebarIconClass}`} />
                <span className="truncate">{modelName}</span>
            </span>
            <span className={`shrink-0 ${visual.sidebarDotClass}`} />
        </button>
    );
};