import React, { useState } from 'react';
import { ValueEditorModal } from './ValueEditorModal';
import { useTagStore } from '../store/tagStore';
import { useWriteNode } from '../hooks/useWriteNode';
import type { UserRole } from '../lib/api';

export interface ColumnDef {
    header: string;
    suffix: string;
}

interface ProcessTableProps {
  title: string;
  rowHeaders: string[]; 
  descriptions?: Record<string, string>;
  wsRef: React.RefObject<WebSocket | null>;
  columns: ColumnDef[];
    currentRole: UserRole;
}

interface EditingField {
    nodeId: string;
    title: string;
    currentValue: string;
    unit?: string;
}

export const ProcessTable: React.FC<ProcessTableProps> = ({ title, rowHeaders, descriptions, wsRef, columns, currentRole }) => {
  const tags = useTagStore(s => s.tags);
  const [editingField, setEditingField] = useState<EditingField | null>(null);
    const [deniedReason, setDeniedReason] = useState<string | null>(null);

    const canRoleEditSuffix = (role: UserRole, suffix: string): boolean => {
            if (role === 'admin' || role === 'engineer') return true;
            if (role === 'operator') return suffix !== 'LowLowLimit' && suffix !== 'HighHighLimit';
            return false;
    };

    const deniedReasonForRole = (role: UserRole, suffix: string): string | null => {
            if (canRoleEditSuffix(role, suffix)) return null;
            if (role === 'viewer') return 'viewer role is read-only';
            if (role === 'operator' && (suffix === 'LowLowLimit' || suffix === 'HighHighLimit')) {
                    return 'operator cannot edit safety limits (LowLow/HighHigh)';
            }
            return 'insufficient permissions for this write';
    };
  
  const { isWriting, write } = useWriteNode(
    editingField?.nodeId || '',
    wsRef,
    {
            onSuccess: () => {
                setEditingField(null);
                setDeniedReason(null);
            }
    }
  );

  const EDITABLE_SUFFIXES = ["LowLimit", "HighLimit", "LowLowLimit", "HighHighLimit"];

  const toggleMvEnabled = (rowTag: string, nextEnabled: boolean) => {
      if (currentRole === 'viewer') return;
      if (!wsRef.current || wsRef.current.readyState !== WebSocket.OPEN) return;
      wsRef.current.send(
          JSON.stringify({
              type: 'WRITE',
              node_id: `${rowTag}:Enabled`,
              value: nextEnabled,
          }),
      );
  };

  const handleFieldClick = (row: string, colSuffix: string, currentVal: any) => {
      if (EDITABLE_SUFFIXES.includes(colSuffix)) {
          const denyReason = deniedReasonForRole(currentRole, colSuffix);
          const nodeId = `${row}:${colSuffix}`;
          const friendlyName = `${row} ${colSuffix}`;
          setDeniedReason(denyReason);
          setEditingField({
              nodeId,
              title: friendlyName,
              currentValue: String(currentVal),
              unit: undefined
          });
      }
  };

  return (
    <div className="bg-slate-900/50 rounded-xl border-2 border-slate-700/50 overflow-hidden mb-4 shadow-lg">
      <div className="bg-gradient-to-r from-slate-900 to-slate-800 px-4 py-2 border-b-2 border-slate-700 flex justify-between items-center">
        <h3 className="font-extrabold text-slate-100 text-sm tracking-wide uppercase">{title}</h3>
        <span className="text-[10px] uppercase font-bold text-slate-400 bg-slate-900/80 px-2 py-1 rounded-md border border-slate-700">
            {rowHeaders.length} {rowHeaders.length === 1 ? 'Loop' : 'Loops'}
        </span>
      </div>

      <div className="overflow-x-auto">
        <table className="w-full text-left text-xs table-fixed">
          <thead>
            <tr className="border-b-2 border-slate-700 bg-slate-900/60 text-slate-300">
              <th className="px-3 py-2 font-extrabold uppercase tracking-wider text-[13px] w-36">Tag</th>
              {columns.map(c => (
                  <th key={c.header} className="px-2 py-2 font-extrabold uppercase tracking-wider text-right text-[13px]">{c.header}</th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-slate-800/50">
            {rowHeaders.map((rowTag) => (
              <tr key={rowTag} className="hover:bg-slate-800/40 transition-colors group">
                <td className="px-3 py-1 font-mono text-[11px] text-slate-400 group-hover:text-indigo-300 transition-colors truncate">
                    {rowTag}
                </td>

                {columns.map((col) => {
                    const nodeId = `${rowTag}:${col.suffix}`;
                    const tagData = tags[nodeId];
                    
                    // Special handling for non-OPC columns
                    let val: any;
                    let displayText: string;
                    let statusTitle: string | undefined = undefined;
                    
                    if (col.suffix === "Enabled") {
                        const rawEnabled = tagData?.value;
                        const isEnabled = rawEnabled === undefined ? true : Boolean(rawEnabled);
                        const canToggle = currentRole !== 'viewer';
                        return (
                            <td key={col.header} className="px-2 py-1 text-right text-xs">
                                <button
                                    type="button"
                                    disabled={!canToggle}
                                    onClick={() => toggleMvEnabled(rowTag, !isEnabled)}
                                    title={
                                        canToggle
                                            ? isEnabled
                                                ? `Disable ${rowTag} in APC (bumplessly echoes SP -> SP_Target without dropping DCS RCAS)`
                                                : `Enable ${rowTag} in APC`
                                            : 'Viewer role is read-only'
                                    }
                                    className={`px-2 py-0.5 rounded text-[10px] font-bold uppercase tracking-wider border transition ${
                                        isEnabled
                                            ? 'bg-emerald-950/60 border-emerald-500/40 text-emerald-300 hover:bg-emerald-900/60'
                                            : 'bg-amber-950/60 border-amber-500/40 text-amber-300 hover:bg-amber-900/60'
                                    } disabled:opacity-50 disabled:cursor-not-allowed`}
                                >
                                    {isEnabled ? 'ON' : 'OFF'}
                                </button>
                            </td>
                        );
                    }

                    if (col.suffix === "Description") {
                        // Description comes from YAML config
                        val = descriptions?.[rowTag] || "-";
                        displayText = descriptions?.[rowTag] || "-";
                    } else if (col.suffix === "Status") {
                        // Status logic depends on variable type
                        const pv = tags[`${rowTag}:PV`]?.value as number;
                        const mode = tags[`${rowTag}:Mode`]?.value as number;
                        const mvEnabled = tags[`${rowTag}:Enabled`]?.value;
                        const whyOff = tags[`${rowTag}:WhyOff`]?.value;
                        const liveCvStatus = tags[`${rowTag}:Status`]?.value;
                        
                        // Check if this is an MV (has Mode node) — Pure Native DCS RCAS
                        if (mode !== undefined) {
                            if (typeof whyOff === 'string' && whyOff.trim() !== '' && whyOff !== 'OK') {
                                statusTitle = whyOff;
                            }
                            if (mvEnabled === false) {
                                val = "Disabled";
                                displayText = "DISABLED";
                                statusTitle = statusTitle || "MV disabled from APC commissioning toggle";
                            } else {
                            switch (mode) {
                                case 3:
                                    val = "RCAS (APC)";
                                    displayText = "RCAS (APC)";
                                    break;
                                case 2:
                                    val = "DCS Cascade";
                                    displayText = "DCS Cascade";
                                    break;
                                case 1:
                                    val = "Local Auto";
                                    displayText = "Local Auto";
                                    break;
                                case 0:
                                    val = "Manual";
                                    displayText = "Manual";
                                    break;
                                default:
                                    val = "Unknown Mode";
                                    displayText = "Unknown Mode";
                            }
                            }
                        } else {
                            // CV Status: clearly separate current instantaneous PV violations from
                            // steady-state LP active constraints (`SS HIGH` / `SS LOW` / `SS VIOL`).
                            const low = tags[`${rowTag}:LowLimit`]?.value as number;
                            const high = tags[`${rowTag}:HighLimit`]?.value as number;
                            const lowlow = tags[`${rowTag}:LowLowLimit`]?.value as number;
                            const highhigh = tags[`${rowTag}:HighHighLimit`]?.value as number;
                            const ssVal = tags[`${rowTag}:SteadyState`]?.value as number;
                            const hasLimits = typeof low === 'number' && typeof high === 'number';
                            const span = hasLimits ? Math.abs(high - low) : 0;
                            const isSetpoint = hasLimits && span < 1e-6;
                            const pvTol = Math.max(span * 1e-3, 1e-4);

                            const ssSuffix =
                                typeof ssVal === 'number' ? ` · Steady: ${ssVal.toFixed(2)}` : '';

                            if (typeof pv === 'number' && typeof lowlow === 'number' && pv <= lowlow) {
                                val = "Low Alarm";
                                displayText = "LO ALARM";
                                statusTitle = `Current PV (${pv.toFixed(2)}) at/below LowLow alarm (${lowlow.toFixed(2)})${ssSuffix}`;
                            } else if (typeof pv === 'number' && typeof highhigh === 'number' && pv >= highhigh) {
                                val = "High Alarm";
                                displayText = "HI ALARM";
                                statusTitle = `Current PV (${pv.toFixed(2)}) at/above HighHigh alarm (${highhigh.toFixed(2)})${ssSuffix}`;
                            } else if (!isSetpoint && hasLimits && typeof pv === 'number' && pv > high + pvTol) {
                                val = "PV High";
                                displayText = "PV HIGH";
                                statusTitle = `Current PV (${pv.toFixed(2)}) is above High Limit (${high.toFixed(2)})${ssSuffix}`;
                            } else if (!isSetpoint && hasLimits && typeof pv === 'number' && pv < low - pvTol) {
                                val = "PV Low";
                                displayText = "PV LOW";
                                statusTitle = `Current PV (${pv.toFixed(2)}) is below Low Limit (${low.toFixed(2)})${ssSuffix}`;
                            } else if (typeof liveCvStatus === 'string' && liveCvStatus.trim() !== '') {
                                val = liveCvStatus;
                                if (liveCvStatus === 'HighViolation') {
                                    displayText = 'SS HI VIOL';
                                    statusTitle = `Current PV is in zone, but Steady State exceeds High Limit (${hasLimits ? high.toFixed(2) : '?'})${ssSuffix}`;
                                } else if (liveCvStatus === 'LowViolation') {
                                    displayText = 'SS LO VIOL';
                                    statusTitle = `Current PV is in zone, but Steady State is below Low Limit (${hasLimits ? low.toFixed(2) : '?'})${ssSuffix}`;
                                } else if (liveCvStatus === 'HighLimit') {
                                    displayText = isSetpoint ? 'SETPOINT' : 'SS HIGH';
                                    statusTitle = isSetpoint
                                        ? `Setpoint CV (Target ${low.toFixed(2)})${ssSuffix}`
                                        : `Current PV is in zone; LP optimizer is driving Steady State to High Limit (${hasLimits ? high.toFixed(2) : '?'})${ssSuffix}`;
                                } else if (liveCvStatus === 'LowLimit') {
                                    displayText = isSetpoint ? 'SETPOINT' : 'SS LOW';
                                    statusTitle = isSetpoint
                                        ? `Setpoint CV (Target ${low.toFixed(2)})${ssSuffix}`
                                        : `Current PV is in zone; LP optimizer is driving Steady State to Low Limit (${hasLimits ? low.toFixed(2) : '?'})${ssSuffix}`;
                                } else if (liveCvStatus === 'InterlockDisabled') {
                                    displayText = 'IL OFF';
                                    statusTitle = `CV temporarily disabled by active Phase-0 Interlock${ssSuffix}`;
                                } else if (liveCvStatus === 'BiasFrozen') {
                                    displayText = 'BIAS HOLD';
                                    statusTitle = `CV bias frozen by active Phase-0 Interlock (e.g. analyzer calibration)${ssSuffix}`;
                                } else {
                                    displayText = isSetpoint ? 'SETPOINT' : 'ZONE OK';
                                    statusTitle = isSetpoint
                                        ? `Setpoint CV (Low == High == ${low.toFixed(2)})${ssSuffix}`
                                        : hasLimits
                                            ? `Zone CV [${low.toFixed(2)}, ${high.toFixed(2)}] — PV & Steady State inside limits${ssSuffix}`
                                            : undefined;
                                }
                            } else if (hasLimits && typeof pv === 'number') {
                                val = isSetpoint ? "Setpoint" : "Zone OK";
                                displayText = isSetpoint ? "SETPOINT" : "ZONE OK";
                            } else {
                                val = "No Data";
                                displayText = "NO DATA";
                            }
                        }
                    } else {
                        // Regular OPC UA node
                        val = tagData ? tagData.value : "-";
                        displayText = typeof val === 'number' ? val.toFixed(2) : String(val);
                        if (col.suffix === "SP") {
                            const spTarget = tags[`${rowTag}:SP_Target`]?.value;
                            if (typeof spTarget === 'number') {
                                statusTitle = `Live DCS SP (read-only) · APC SP_Target: ${spTarget.toFixed(2)}`;
                            } else {
                                statusTitle = 'Live DCS SP (read-only)';
                            }
                        }
                    }
                    
                    const isEditableCol = EDITABLE_SUFFIXES.includes(col.suffix);
                    
                    // --- Constraint Logic ---
                    // Fetch limits even if they are not columns for this table
                    const highLimTag = tags[`${rowTag}:HighLimit`];
                    const lowLimTag = tags[`${rowTag}:LowLimit`];
                    const highLim = highLimTag && typeof highLimTag.value === 'number' ? highLimTag.value : undefined;
                    const lowLim = lowLimTag && typeof lowLimTag.value === 'number' ? lowLimTag.value : undefined;
                    const hasLimPair = highLim !== undefined && lowLim !== undefined;
                    const limSpan = hasLimPair ? Math.abs(highLim - lowLim) : 0;
                    const isSetpointRow = hasLimPair && limSpan < 1e-6;
                    const limTol = Math.max(limSpan * 2.5e-3, 1e-3);

                    let constraintStyle = "";
                    const valNum = typeof val === 'number' ? val : parseFloat(String(val));
                    
                    // Highlighting for current PV/OP exceeding zone limits
                    if ((col.suffix === "PV" || col.suffix === "OP") && !isNaN(valNum) && !isSetpointRow) {
                        if (highLim !== undefined && valNum > highLim + limTol) {
                             constraintStyle = "bg-red-950/60 text-red-200 shadow-[0_0_10px_rgba(239,68,68,0.2)] font-black border border-red-500/40 rounded px-1";
                        } else if (lowLim !== undefined && valNum < lowLim - limTol) {
                             constraintStyle = "bg-red-950/60 text-red-200 shadow-[0_0_10px_rgba(239,68,68,0.2)] font-black border border-red-500/40 rounded px-1";
                        }
                    }

                    // Highlighting for Steady State riding or violating active LP limits
                    const isMvRow = tags[`${rowTag}:Mode`] !== undefined;
                    if (col.suffix === "SteadyState" && !isNaN(valNum) && !isSetpointRow && hasLimPair) {
                        if (valNum > highLim + limTol || valNum < lowLim - limTol) {
                            constraintStyle = "text-red-300 font-bold bg-red-950/50 border border-red-500/40 rounded px-1";
                            statusTitle = `Steady State violates ${valNum > highLim ? 'High' : 'Low'} Limit`;
                        } else if (Math.abs(valNum - highLim) <= limTol || Math.abs(valNum - lowLim) <= limTol) {
                            const side = Math.abs(valNum - highLim) <= limTol ? 'High' : 'Low';
                            if (isMvRow) {
                                // MV sitting on a limit means operator bounds or tuning are restricting degrees of freedom
                                constraintStyle = "text-amber-300 font-semibold bg-amber-950/40 border border-amber-500/30 rounded px-1";
                                statusTitle = `MV limit reached: Steady State clamped at ${side} Limit`;
                            } else {
                                // CV driven to its limit is normal optimal DMC economic control
                                constraintStyle = "text-emerald-300 font-semibold bg-emerald-950/40 border border-emerald-500/30 rounded px-1";
                                statusTitle = `Optimal CV constraint: Steady State at ${side} Limit`;
                            }
                        }
                    }

                    return (
                        <td key={col.header} className="px-2 py-1 text-right text-xs">
                            <span 
                                onClick={() => isEditableCol && handleFieldClick(rowTag, col.suffix, val)}
                                title={statusTitle}
                                className={`
                                    inline-block cursor-default transition-all duration-150 px-1 rounded-sm
                                    ${constraintStyle}
                                    ${isEditableCol ? 'hover:text-emerald-400 cursor-pointer hover:scale-105' : ''}
                                    ${!constraintStyle && (col.suffix === "PV" || col.suffix === "OP") ? 'text-cyan-300 font-bold text-[13px]' : ''}
                                    ${!constraintStyle && col.suffix === "SP_Target" ? 'font-mono text-emerald-300 font-semibold' : ''}
                                    ${!constraintStyle && col.suffix !== "PV" && col.suffix !== "OP" && col.suffix !== "SP_Target" ? 'font-mono text-slate-300' : ''}
                                    ${col.suffix === "Status" ? (() => {
                                        // MV Status Colors
                                        if (displayText === "DISABLED") return 'text-amber-400 font-bold text-[11px] uppercase tracking-wide';
                                        if (displayText === "RCAS (APC)") return 'text-emerald-400 font-bold text-[11px] uppercase tracking-wide';
                                        if (displayText === "DCS Cascade") return 'text-blue-400 font-semibold text-[11px] uppercase tracking-wide';
                                        if (displayText === "Local Auto") return 'text-yellow-400 font-semibold text-[11px] uppercase tracking-wide';
                                        if (displayText === "Manual") return 'text-orange-400 font-semibold text-[11px] uppercase tracking-wide';
                                        if (displayText === "Unknown Mode") return 'text-red-400 font-semibold text-[11px] uppercase tracking-wide';
                                        
                                        // CV Status Colors (Current PV alarms/violations vs Steady-State LP constraints)
                                        if (displayText === "IL OFF" || displayText === "BIAS HOLD") {
                                            return 'text-amber-300 font-bold text-[11px] uppercase tracking-wide';
                                        }
                                        if (displayText === "LO ALARM" || displayText === "HI ALARM" || displayText === "SS HI VIOL" || displayText === "SS LO VIOL") {
                                            return 'text-red-400 font-bold text-[11px] uppercase tracking-wide';
                                        }
                                        if (displayText === "PV HIGH" || displayText === "PV LOW") {
                                            return 'text-orange-400 font-bold text-[11px] uppercase tracking-wide';
                                        }
                                        if (displayText === "SS HIGH" || displayText === "SS LOW") {
                                            return 'text-emerald-400 font-semibold text-[11px] uppercase tracking-wide';
                                        }
                                        if (displayText === "SETPOINT") return 'text-emerald-400 font-semibold text-[11px] uppercase tracking-wide';
                                        if (displayText === "ZONE OK") return 'text-sky-400 font-medium text-[11px] uppercase';
                                        return 'text-slate-500 font-normal text-[11px] uppercase';
                                    })() : ''}
                                    ${col.suffix === "Description" ? 'text-slate-400 text-[11px] font-normal' : ''}
                                `}
                            >
                                {displayText}
                            </span>
                        </td>
                    );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      
      <ValueEditorModal
        isOpen={editingField !== null}
                onCancel={() => {
                    setEditingField(null);
                    setDeniedReason(null);
                }}
        title={editingField?.title || ""}
        currentValue={editingField?.currentValue ? parseFloat(editingField.currentValue) : 0}
        onConfirm={write}
        isWriting={isWriting}
                deniedReason={deniedReason}
      />
    </div>
  );
};