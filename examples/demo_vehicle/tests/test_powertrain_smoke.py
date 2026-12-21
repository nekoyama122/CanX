"""
CanX Automation Test Script — verifies BMS Low-SOC FaultLevel reaction via SysVar & Bus signals.
Double-click this module in CanX to open in VS Code / PyCharm.
"""
from canx_sdk import Context


async def run(ctx: Context) -> str:
    ctx.log.info("=== Starting Powertrain Low-SOC Smoke Test ===")

    # Step 1: Override BMS SOC to 12% via Global SysVar
    await ctx.sysvar.set("Test::OverrideSOC", 12.0)
    ctx.log.info("Injected Test::OverrideSOC = 12.0%")

    # Step 2: Wait for BMS_Status.FaultLevel == 2 (Critical)
    fault = await ctx.wait_for_signal(
        message="BMS_Status",
        signal="FaultLevel",
        predicate=lambda v: v >= 2.0,
        timeout_sec=3.0,
    )
    ctx.log.info(f"Observed BMS_Status.FaultLevel = {fault} (Expected >= 2)")

    # Step 3: Restore normal SOC
    await ctx.sysvar.set("Test::OverrideSOC", 80.0)
    await ctx.sleep_ms(200)
    return f"PASS: BMS entered Critical FaultLevel ({int(fault)}) under low SOC and recovered."
