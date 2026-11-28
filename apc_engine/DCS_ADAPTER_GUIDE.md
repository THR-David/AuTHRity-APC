# DCS Adapter Guide for AuTHRity MPC System

This document describes the generic MPC mode protocol and required OPC UA nodes used by `apc_engine`.

---

## Generic MPC Protocol

The MPC system uses a **vendor-neutral mode protocol**. DCS-specific adapters translate native PID modes to the values below.

### MPC Mode Values

| Value | Name | Description |
|-------|------|-------------|
| **0** | Operator Control | Manual, Initialization Manual, Out of Service |
| **1** | Local Auto | PID controls to local setpoint |
| **2** | Cascade | PID accepts setpoint from upstream controller |
| **3** | Remote Cascade | PID accepts setpoint from MPC ← **MPC writes here** |

### Required OPC UA Nodes (per MV)

For each Manipulated Variable, provide these nodes (names are examples):

```yaml
MVName:PV            # Process measurement (Double)
MVName:SP            # Setpoint input for MPC in engineering units (Double)
MVName:OP            # Controller output to field % (Double)
MVName:Mode          # Current PID mode 0-3 (Int32)
MVName:FuturePlan    # Control horizon visualization (Double[])
MVName:HighLimit     # MV high limit
MVName:LowLimit      # MV low limit
MVName:HighHighLimit # MV high-high limit (safety)
MVName:LowLowLimit   # MV low-low limit (safety)
```

---

## Pure RCAS Operation (No Custom Handshake)

`apc_engine` relies on native DCS Remote Cascade (`RCAS`) behavior — no separate `ModeTarget` handshake tag is required:

1. **When `Mode != 3` (not in RCAS)**:
   - The DCS owns `SP` and handles bumpless transfer natively when transitioning into RCAS.
   - `apc_engine` does **not** write to `SP` and freezes that MV at $\Delta u = 0$ inside the QP so active MVs compensate cleanly.
2. **When `Mode == 3` (in RCAS)**:
   - `apc_engine` reads the current `SP` (engineering units), computes the constrained move $\Delta u$, and writes `SP + Δu` when in Engage mode (`OperatingMode == 2`) and within `[LowLowLimit, HighHighLimit]`.
3. **Watchdog**:
   - `apc_engine` increments `<Controller>:Heartbeat` every scan. Configure the DCS to drop loops from `RCAS` back to `AUTO` if `Heartbeat` stops updating.

---

## OPC DA to OPC UA Bridge (Placeholder)

If your DCS does not include an OPC UA client (or licensing is costly), an OPC DA → OPC UA bridge can be used to expose tags over OPC UA.

Placeholder repo link: <ADD-OPCDA-OPCUA-BRIDGE-REPO-URL>
