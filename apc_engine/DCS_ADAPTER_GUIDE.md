# DCS Adapter Guide for AuTHRity APC

This document describes the vendor-neutral native DCS Remote Cascade (`RCAS`) mode protocol and unidirectional OPC UA tag contract used by `apc_engine`.

---

## Vendor-Neutral Mode Protocol

DCS-specific adapters (or native DCS OPC UA clients) map PID loop modes to the standard integer values below:

| Value | Name | Description |
|-------|------|-------------|
| **0** | Operator / Manual | Manual, Initialization Manual, Out of Service |
| **1** | Local Auto | PID controls to local operator setpoint |
| **2** | Cascade | PID accepts setpoint from an upstream DCS loop |
| **3** | Remote Cascade (`RCAS`) | PID accepts setpoint from APC (`SP_Target`) |

---

## Required OPC UA Nodes (per MV — Unidirectional Contract)

To avoid read/write contention on a single tag across DCS–OPC UA links, MV setpoints are strictly split into two unidirectional nodes:

```yaml
# DCS -> APC (Read-only for APC)
MVName:PV            # Process measurement in EU (Double)
MVName:SP            # Live active DCS setpoint in EU / RCAS_OUT (Double)
MVName:OP            # Controller output to field % (Double, used for 0.5%/99.5% windup detection)
MVName:Mode          # Current native DCS mode 0-3 (Int32; 3 = RCAS)

# APC -> DCS (Written by APC)
MVName:SP_Target     # APC target setpoint in EU / RCAS_IN (Double)
MVName:WhyOff        # Per-MV clamp / drop / windup reason (String)
MVName:FuturePlan    # Control horizon visualization (Double[])
MVName:SteadyState   # Stage-1 optimal steady-state MV target (Double)
MVName:LastMove      # Immediate Δu[0] applied this scan (Double)

# Operator & Safety Limits (R/W via HMI/DCS, read by APC every scan)
MVName:HighLimit     # Operational high limit (Double)
MVName:LowLimit      # Operational low limit (Double)
MVName:HighHighLimit # Safety high-high limit (Double)
MVName:LowLowLimit   # Safety low-low limit (Double)
MVName:Weight        # Live move suppression R (Double)
```

> **Backward compatibility**: If an older model JSON omits `node_ids.sp_target`, `apc_engine` falls back to writing `node_ids.sp`. All new exports from `model_studio` emit `SP_Target`.

---

## Pure Native RCAS Operation (No `ModeTarget`)

`apc_engine` never emits or uses a `ModeTarget` handshake tag. Engagement is governed purely by native DCS `Mode == 3` (`RCAS`) and the unidirectional `SP` / `SP_Target` contract:

1. **When `OperatingMode != 2` (Idle/Monitor) or `Mode != 3` (Not in RCAS) or MV Tripped**:
   - The DCS owns the loop setpoint and publishes it on `MVName:SP`.
   - `apc_engine` freezes that MV at $\Delta u = 0$ inside Stage 1 and Stage 2 so active MVs compensate cleanly.
   - `apc_engine` **echoes `MVName:SP_Target = MVName:SP`** every scan so switching the DCS loop into `RCAS` is always bumpless.
2. **When `OperatingMode == 2` (Engage) and `Mode == 3` (In RCAS)**:
   - `apc_engine` reads live `MVName:SP`, solves the constrained move $\Delta u[0]$, checks safety bounds `[LowLowLimit, HighHighLimit]`, and writes `MVName:SP_Target = SP + Δu[0]`.
   - The DCS accepts `SP_Target` (`RCAS_IN`), updates its active setpoint, and publishes the realized setpoint back on `SP` (`RCAS_OUT`).
3. **Watchdog & Heartbeat**:
   - `apc_engine` increments `<Controller>:Heartbeat` every `watchdog.heartbeat_sec` seconds (both after scans and during the inter-scan wait).
   - Configure the DCS to drop loops from `RCAS` back to `AUTO` if `<Controller>:Heartbeat` freezes for more than 2–3 watchdog intervals.
   - On the APC side, if OPC UA reads fail `watchdog.max_missed_cycles` consecutive times, `apc_engine` automatically sheds `OperatingMode` to `0` (Idle), writes `<Controller>:WhyOff`, and reconnects.

---

## Controlled Variable (CV) & System Nodes

- **CV Bounds (`LowLimit`, `HighLimit`)**: `LowLimit == HighLimit` defines a Setpoint CV; `LowLimit < HighLimit` defines a Zone CV. There is no `<CV>:Target`, `<CV>:Weight`, or `<CV>:Alpha` node.
- **CV Diagnostics**: `<CV>:PV` (`DCS -> APC`), `<CV>:Prediction`, `<CV>:Bias`, `<CV>:SteadyState`, `<CV>:Status` (`APC -> HMI/DCS`).
- **Controller Diagnostics**: `<Ctrl>:OperatingMode`, `<Ctrl>:Robustness`, `<Ctrl>:Heartbeat`, `<Ctrl>:ControllerStatus`, `<Ctrl>:WhyOff`, `<Ctrl>:LastRunTime`, `<Ctrl>:SolverStatus`, `<Ctrl>:Feasible`, `<Ctrl>:ActiveConstraints`, `<Ctrl>:ExecutionTimeMs`, `<Ctrl>:NextRun`.

---

## Legacy OPC DA Bridges

If a legacy DCS lacks a native OPC UA client, an external OPC DA ⇄ OPC UA bridge (or Node-RED translation flow) can map DCS `RCAS_OUT` → `MV:SP`, `MV:SP_Target` → DCS `RCAS_IN`, and native loop mode → `MV:Mode` (`0..3`).
