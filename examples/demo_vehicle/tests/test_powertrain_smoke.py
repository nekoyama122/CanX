"""
CanX Automation Test Module — Powertrain HIL Test Suite (CAN-FD).
Demonstrates nested TestGroups, lifecycle hooks, structured steps/assertions,
and per-case execution against BMS_Sim and MCU_Sim.
"""
from canx_sdk import TestContext, TestSuite

suite = TestSuite("Powertrain_ECU_Tester", description="BMS & MCU automated HIL regression suite")


@suite.before_all
async def init_bench(ctx: TestContext) -> None:
    ctx.step("Reset bench SysVars to baseline before suite")
    await ctx.sysvar.set("Test::OverrideSOC", 78.5)
    await ctx.sysvar.set("Vehicle::ThrottlePct", 35.0)


@suite.after_all
async def restore_bench(ctx: TestContext) -> None:
    ctx.step("Restore bench SysVars after suite completion")
    await ctx.sysvar.set("Test::OverrideSOC", 80.0)
    await ctx.sysvar.set("Vehicle::ThrottlePct", 35.0)


with suite.group("Powertrain HIL Test (CAN-FD, by case number)"):
    with suite.group("TestCaseBegin"):
        @suite.testcase("TestCaseBegin - Bus & ECU Communication Check", id="tc_begin", timeout_sec=5.0)
        async def tc_begin(ctx: TestContext) -> None:
            ctx.step("Wait for live BMS_Status frame on Powertrain_FD")
            soc = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="PackSOC",
                predicate=lambda v: v > 0.0,
                timeout_sec=3.0,
            )
            ctx.expect_range(soc, 1.0, 100.0, "BMS_Status.PackSOC within valid physical range")

            ctx.step("Wait for live MCU_Status frame on Powertrain_FD")
            ready = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="DriveReady",
                predicate=lambda v: v >= 1.0,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(ready), 1, "MCU_Status.DriveReady == 1")

    with suite.group("BMS Fault & Recovery Cases"):
        @suite.testcase("PT_BMS_ECUTEST_001 - Warning FaultLevel under SOC 20%", id="tc_001", timeout_sec=5.0)
        async def tc_001_bms_warning(ctx: TestContext) -> None:
            ctx.step("Inject Test::OverrideSOC = 20.0%")
            await ctx.sysvar.set("Test::OverrideSOC", 20.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) == 1,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(fault), 1, "BMS entered Warning FaultLevel (1)")

        @suite.testcase("PT_BMS_ECUTEST_002 - Critical FaultLevel under SOC 12%", id="tc_002", timeout_sec=5.0)
        async def tc_002_bms_critical(ctx: TestContext) -> None:
            ctx.step("Inject Test::OverrideSOC = 12.0%")
            await ctx.sysvar.set("Test::OverrideSOC", 12.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) >= 2,
                timeout_sec=3.0,
            )
            ctx.expect(fault >= 2.0, "BMS entered Critical FaultLevel (>= 2)", detail=f"FaultLevel={int(fault)}")

        @suite.testcase("PT_BMS_ECUTEST_003 - FaultLevel Recovery & PackVoltage Check (SOC 80%)", id="tc_003", timeout_sec=5.0)
        async def tc_003_bms_recovery(ctx: TestContext) -> None:
            ctx.step("Restore Test::OverrideSOC = 80.0%")
            await ctx.sysvar.set("Test::OverrideSOC", 80.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) == 0,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(fault), 0, "BMS FaultLevel cleared to 0")
            voltage = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="PackVoltage",
                predicate=lambda v: v > 360.0,
                timeout_sec=3.0,
            )
            ctx.expect_range(voltage, 360.0, 420.0, "PackVoltage recovered into nominal HV range")

    with suite.group("MCU Torque & Throttle Cases"):
        @suite.testcase("PT_MCU_ECUTEST_004 - High Throttle Torque Response (75%)", id="tc_004", timeout_sec=5.0)
        async def tc_004_mcu_high_throttle(ctx: TestContext) -> None:
            ctx.step("Set Vehicle::ThrottlePct = 75.0%")
            await ctx.sysvar.set("Vehicle::ThrottlePct", 75.0)
            torque = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="MotorTorque",
                predicate=lambda v: v >= 150.0,
                timeout_sec=3.0,
            )
            ctx.expect(torque >= 150.0, "MCU MotorTorque ramped above 150 Nm", detail=f"MotorTorque={torque}")

        @suite.testcase("PT_MCU_ECUTEST_005 - Low Throttle Torque Recovery (20%)", id="tc_005", timeout_sec=5.0)
        async def tc_005_mcu_low_throttle(ctx: TestContext) -> None:
            ctx.step("Set Vehicle::ThrottlePct = 20.0%")
            await ctx.sysvar.set("Vehicle::ThrottlePct", 20.0)
            torque = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="MotorTorque",
                predicate=lambda v: v <= 90.0,
                timeout_sec=3.0,
            )
            ctx.expect(torque <= 90.0, "MCU MotorTorque dropped below 90 Nm", detail=f"MotorTorque={torque}")
