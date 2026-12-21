"""
MCU (Motor Control Unit) Simulation Node — transmits MCU_Status (0x110)
and responds to TorqueReq / DriveMode.
"""
import math
import time
from canx_sdk import Context, EcuNode, on_message, on_start, on_timer


class McuSimNode(EcuNode):
    @on_start
    async def init(self, ctx: Context) -> None:
        self.rpm = 1200.0
        self.torque = 80.0
        self.target_torque = 120.0
        self.t0 = time.monotonic()
        ctx.log.info("MCU_Sim initialized")

    @on_timer(period_ms=50)
    async def tx_mcu_status(self, ctx: Context) -> None:
        t = time.monotonic() - self.t0
        throttle = float(ctx.sysvar.get("Vehicle::ThrottlePct", 35.0))
        target_rpm = throttle * 75.0 + 400.0 * math.sin(t * 0.6)
        self.rpm += (target_rpm - self.rpm) * 0.12
        self.torque = (throttle * 2.4) + 15.0 * math.cos(t * 1.1)
        inv_temp = 42.0 + (throttle * 0.25)

        await ctx.bus().send_signal(
            "MCU_Status",
            MotorSpeed=round(self.rpm, 0),
            MotorTorque=round(self.torque, 1),
            InverterTemp=round(inv_temp, 0),
            DriveReady=1,
        )

    @on_message(message="VCU_Command")
    async def on_vcu_cmd(self, ctx: Context, frame) -> None:
        self.target_torque = frame.sig("TorqueReq", self.target_torque)
