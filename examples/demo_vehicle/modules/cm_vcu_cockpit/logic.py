"""
CanX Custom Module: VCU_Cockpit (`cm_vcu_cockpit`)

Live Powertrain VCU Cockpit & Health Telemetry Monitor:
- Listens to `BMS_Status` (0x100) and `MCU_Status` (0x110) on `bus_pt_live`
- Derives `vehicle_speed` (km/h), `power_kw` (kW), and `health_status`
- Emits `vehicle_speed`, `telemetry_json`, and `health_event` (when FaultLevel >= 2)
- Pushes structured UI state snapshots via `await ctx.ui.push(...)`
- Handles explicit user actions (`Send Sport VCU Cmd`, `send_vcu_cmd`,
  `toggle_charging`, `set_drive_mode`) and incoming `drive_mode_req` port requests
  without ever mutating `Test::OverrideSOC` or `Vehicle::ThrottlePct` on startup/timer.
"""
from __future__ import annotations

from typing import Any, Dict

from canx_sdk import Context, CustomNode, ReceivedFrame, on_message, on_port, on_start, on_ui_action

DRIVE_MODES: Dict[int, str] = {
    0: "Park",
    1: "Eco",
    2: "Normal",
    3: "Sport",
    4: "Reverse",
}
DRIVE_MODE_BY_NAME: Dict[str, int] = {name.lower(): code for code, name in DRIVE_MODES.items()}

# Conversion factor from motor shaft speed (rpm) to vehicle road speed (km/h)
# (~8.8:1 final drive ratio, ~0.34m tire radius -> ~0.0185 km/h per rpm)
RPM_TO_KMH = 0.0185


def _parse_drive_mode(raw: Any, default_code: int = 2) -> int:
    if isinstance(raw, bool):
        return default_code
    if isinstance(raw, (int, float)):
        code = int(raw)
        return code if code in DRIVE_MODES else default_code
    if isinstance(raw, str):
        s = raw.strip().lower()
        if s in DRIVE_MODE_BY_NAME:
            return DRIVE_MODE_BY_NAME[s]
        try:
            code = int(float(s))
            return code if code in DRIVE_MODES else default_code
        except ValueError:
            return default_code
    return default_code


class VcuCockpitLogic(CustomNode):
    @on_start
    async def setup(self, ctx: Context) -> None:
        self.pack_soc: float = 0.0
        self.pack_voltage: float = 0.0
        self.pack_current: float = 0.0
        self.pack_temp: float = 25.0
        self.fault_level: int = 0

        self.motor_speed: float = 0.0
        self.motor_torque: float = 0.0
        self.inverter_temp: float = 25.0
        self.drive_ready: int = 0

        self.drive_mode_code: int = 2  # Normal
        self.last_fault_level: int = 0
        self.last_cmd_summary: str = "None"

        ctx.log.info("VCU_Cockpit custom module started")
        await ctx.ui.push(self._build_ui_state(ctx, status="ready"))

    def _bus_handle(self, ctx: Context):
        if "bus_pt_live" in ctx.buses:
            return ctx.bus("bus_pt_live")
        return ctx.bus()

    def _compute_metrics(self) -> Dict[str, Any]:
        vehicle_speed = round(min(300.0, abs(self.motor_speed) * RPM_TO_KMH), 2)
        # PackCurrent < 0 during discharge, > 0 during charging; report positive discharge power
        power_kw = round(-(self.pack_voltage * self.pack_current) / 1000.0, 2)

        if self.fault_level >= 3:
            health_status = "EMERGENCY"
        elif self.fault_level == 2:
            health_status = "CRITICAL"
        elif self.fault_level == 1 or self.pack_temp >= 65.0 or self.inverter_temp >= 85.0:
            health_status = "WARNING"
        else:
            health_status = "OK"

        return {
            "vehicle_speed": vehicle_speed,
            "power_kw": power_kw,
            "health_status": health_status,
        }

    def _build_ui_state(self, ctx: Context, *, status: str = "active") -> Dict[str, Any]:
        metrics = self._compute_metrics()
        return {
            "status": status,
            "drive_mode": DRIVE_MODES.get(self.drive_mode_code, "Normal"),
            "drive_mode_code": self.drive_mode_code,
            "vehicle_speed": metrics["vehicle_speed"],
            "power_kw": metrics["power_kw"],
            "health_status": metrics["health_status"],
            "fault_level": self.fault_level,
            "pack_soc": self.pack_soc,
            "pack_voltage": self.pack_voltage,
            "pack_current": self.pack_current,
            "pack_temp": self.pack_temp,
            "motor_speed": self.motor_speed,
            "motor_torque": self.motor_torque,
            "inverter_temp": self.inverter_temp,
            "drive_ready": bool(self.drive_ready),
            "charging": bool(ctx.sysvar.get("Vehicle::Charging", False)),
            "throttle_pct": float(ctx.sysvar.get("Vehicle::ThrottlePct", 35.0)),
            "last_command": self.last_cmd_summary,
        }

    async def _publish_telemetry(self, ctx: Context) -> None:
        metrics = self._compute_metrics()
        telemetry = {
            "vehicle_speed_kmh": metrics["vehicle_speed"],
            "power_kw": metrics["power_kw"],
            "health_status": metrics["health_status"],
            "fault_level": self.fault_level,
            "drive_mode": DRIVE_MODES.get(self.drive_mode_code, "Normal"),
            "pack_soc": self.pack_soc,
            "pack_voltage": self.pack_voltage,
            "pack_current": self.pack_current,
            "pack_temp": self.pack_temp,
            "motor_speed": self.motor_speed,
            "motor_torque": self.motor_torque,
            "inverter_temp": self.inverter_temp,
            "drive_ready": bool(self.drive_ready),
        }
        await ctx.port.emit("vehicle_speed", metrics["vehicle_speed"])
        await ctx.port.emit("telemetry_json", telemetry)
        await ctx.ui.push(self._build_ui_state(ctx, status="active"))

    @on_message(message="BMS_Status")
    async def on_bms_status(self, ctx: Context, frame: ReceivedFrame) -> None:
        self.pack_soc = round(frame.sig("PackSOC", self.pack_soc), 1)
        self.pack_voltage = round(frame.sig("PackVoltage", self.pack_voltage), 1)
        self.pack_current = round(frame.sig("PackCurrent", self.pack_current), 1)
        self.pack_temp = round(frame.sig("PackTemp", self.pack_temp), 1)
        self.fault_level = int(round(frame.sig("FaultLevel", float(self.fault_level))))

        if self.fault_level >= 2:
            metrics = self._compute_metrics()
            event_payload = {
                "severity": metrics["health_status"],
                "fault_level": self.fault_level,
                "pack_soc": self.pack_soc,
                "pack_voltage": self.pack_voltage,
                "pack_temp": self.pack_temp,
                "message": f"BMS FaultLevel={self.fault_level} (SOC={self.pack_soc:.1f}%)",
            }
            await ctx.port.emit("health_event", event_payload)
            if self.last_fault_level < 2:
                ctx.log.warn(event_payload["message"])
        self.last_fault_level = self.fault_level

        await self._publish_telemetry(ctx)

    @on_message(message="MCU_Status")
    async def on_mcu_status(self, ctx: Context, frame: ReceivedFrame) -> None:
        self.motor_speed = round(frame.sig("MotorSpeed", self.motor_speed), 1)
        self.motor_torque = round(frame.sig("MotorTorque", self.motor_torque), 1)
        self.inverter_temp = round(frame.sig("InverterTemp", self.inverter_temp), 1)
        self.drive_ready = int(round(frame.sig("DriveReady", float(self.drive_ready))))

        await self._publish_telemetry(ctx)

    async def _send_vcu_command(
        self,
        ctx: Context,
        *,
        torque_req: float,
        drive_mode_code: int,
        charge_enable: int,
    ) -> None:
        clamped_torque = max(-400.0, min(400.0, float(torque_req)))
        mode_code = drive_mode_code if drive_mode_code in DRIVE_MODES else 2
        self.drive_mode_code = mode_code
        mode_name = DRIVE_MODES[mode_code]

        await self._bus_handle(ctx).send_signal(
            "VCU_Command",
            TorqueReq=round(clamped_torque, 1),
            ChargeEnable=1 if charge_enable else 0,
            DriveMode=mode_code,
        )
        self.last_cmd_summary = (
            f"VCU_Command(Mode={mode_name}, TorqueReq={clamped_torque:.1f} Nm, Charge={int(bool(charge_enable))})"
        )
        ctx.log.info(f"Sent {self.last_cmd_summary}")
        await ctx.ui.push(self._build_ui_state(ctx, status="command_sent"))

    @on_port("drive_mode_req")
    async def on_drive_mode_req(self, ctx: Context, port: str, value: Any) -> None:
        mode_code = _parse_drive_mode(value, default_code=self.drive_mode_code)
        charging = 1 if ctx.sysvar.get("Vehicle::Charging", False) else 0
        default_torque = 220.0 if mode_code == 3 else (90.0 if mode_code == 1 else (0.0 if mode_code == 0 else 140.0))
        await self._send_vcu_command(
            ctx,
            torque_req=default_torque,
            drive_mode_code=mode_code,
            charge_enable=charging,
        )

    @on_ui_action("*")
    async def handle_ui_action(self, ctx: Context, action: str, payload: Any) -> None:
        if action in ("Send Sport VCU Cmd", "send_sport_vcu_cmd"):
            charging = 1 if ctx.sysvar.get("Vehicle::Charging", False) else 0
            await self._send_vcu_command(
                ctx,
                torque_req=240.0,
                drive_mode_code=3,  # Sport
                charge_enable=charging,
            )
            return

        if action == "send_vcu_cmd":
            data = payload if isinstance(payload, dict) else {}
            mode_code = _parse_drive_mode(data.get("drive_mode", self.drive_mode_code), self.drive_mode_code)
            torque_req = float(data.get("torque_req", 180.0))
            charge_enable = int(bool(data.get("charge_enable", ctx.sysvar.get("Vehicle::Charging", False))))
            await self._send_vcu_command(
                ctx,
                torque_req=torque_req,
                drive_mode_code=mode_code,
                charge_enable=charge_enable,
            )
            return

        if action == "set_drive_mode":
            raw_mode = payload.get("mode") if isinstance(payload, dict) else payload
            mode_code = _parse_drive_mode(raw_mode, self.drive_mode_code)
            charging = 1 if ctx.sysvar.get("Vehicle::Charging", False) else 0
            throttle = float(ctx.sysvar.get("Vehicle::ThrottlePct", 35.0))
            if isinstance(payload, dict) and "throttle_pct" in payload:
                throttle = max(0.0, min(100.0, float(payload["throttle_pct"])))
                await ctx.sysvar.set("Vehicle::ThrottlePct", throttle)
            scale = 2.8 if mode_code == 3 else (1.5 if mode_code == 1 else (0.0 if mode_code == 0 else 2.2))
            await self._send_vcu_command(
                ctx,
                torque_req=throttle * scale,
                drive_mode_code=mode_code,
                charge_enable=charging,
            )
            return

        if action == "toggle_charging":
            if isinstance(payload, dict) and "enabled" in payload:
                next_charge = bool(payload["enabled"])
            elif isinstance(payload, bool):
                next_charge = payload
            else:
                next_charge = not bool(ctx.sysvar.get("Vehicle::Charging", False))
            await ctx.sysvar.set("Vehicle::Charging", next_charge)
            await self._send_vcu_command(
                ctx,
                torque_req=0.0 if next_charge else self.motor_torque,
                drive_mode_code=0 if next_charge else self.drive_mode_code,
                charge_enable=1 if next_charge else 0,
            )
            return

        ctx.log.info(f"Unhandled UI action '{action}': {payload}")
