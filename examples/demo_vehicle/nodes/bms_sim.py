"""
BMS ECU Simulation Node — periodically transmits BMS_Status (0x100)
and reacts to VCU_Command and Global SysVars.
"""
import math
import time
from canx_sdk import Context, EcuNode, on_message, on_start, on_sysvar_change, on_timer


class BmsSimNode(EcuNode):
    @on_start
    async def init(self, ctx: Context) -> None:
        self.soc = 78.5
        self.voltage = 386.4
        self.current = -42.0
        self.temp = 31.0
        self.counter = 0
        self.t0 = time.monotonic()
        ctx.log.info("BMS_Sim initialized (SOC=78.5%)")

    @on_timer(period_ms=50)
    async def tx_bms_status(self, ctx: Context) -> None:
        if ctx.sysvar.get("Test::MuteBMS", False):
            return

        elapsed = time.monotonic() - self.t0
        # Smooth realistic load fluctuation
        load_amp = 45.0 + 35.0 * math.sin(elapsed * 0.8)
        self.current = -load_amp if not ctx.sysvar.get("Vehicle::Charging", False) else 28.0
        self.soc = max(5.0, min(100.0, self.soc + (0.02 if self.current > 0 else -0.015)))
        self.voltage = 330.0 + self.soc * 0.72 + (self.current * 0.04)
        self.temp = 30.0 + 4.0 * math.sin(elapsed * 0.25)

        fault = 2 if self.soc < 15.0 else (1 if self.soc < 25.0 else 0)
        await ctx.bus().send_signal(
            "BMS_Status",
            PackSOC=round(self.soc, 1),
            PackVoltage=round(self.voltage, 1),
            PackCurrent=round(self.current, 1),
            PackTemp=round(self.temp, 0),
            FaultLevel=fault,
            RollingCounter=self.counter,
        )
        self.counter = (self.counter + 1) & 0x0F

    @on_message(message="VCU_Command")
    async def on_vcu_cmd(self, ctx: Context, frame) -> None:
        if frame.sig("ChargeEnable") > 0.5:
            await ctx.sysvar.set("Vehicle::Charging", True)

    @on_sysvar_change("Test::OverrideSOC")
    async def on_soc_override(self, ctx: Context, new_val: float) -> None:
        if 0.0 <= float(new_val) <= 100.0:
            self.soc = float(new_val)
            ctx.log.info(f"BMS SOC overridden via SysVar to {self.soc:.1f}%")
