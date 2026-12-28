"""
CanX Automation Test Module — Powertrain HIL Test Suite (CAN-FD).
Demonstrates nested TestGroups, lifecycle hooks, structured steps/assertions,
and per-case execution against BMS_Sim and MCU_Sim.
"""
from canx_sdk import TestContext, TestSuite

suite = TestSuite("Powertrain_ECU_Tester", description="BMS & MCU automated HIL regression suite")

# CANoe-style report header metadata (SUT, Test Engineer, Bench Setup, External Refs)
suite.report.add_sut_info("ECU Name", "Powertrain VCU/BMS/MCU HIL")
suite.report.add_sut_info("Software Version", "SW 2.4.1 (CAN-FD)")
suite.report.add_sut_info("Hardware Revision", "HW Rev.C")
suite.report.add_engineer_info("Test Engineer", "CanX Validation Team")
suite.report.add_setup_info("Bench", "Virtual VN1630A / Powertrain_FD")
suite.report.add_external_ref(
    "Powertrain HIL Test Specification",
    "https://example.com/specs/powertrain-hil-v2",
    "BMS fault level & MCU torque validation matrix",
)


@suite.before_all
async def init_bench(ctx: TestContext) -> None:
    ctx.step("Reset bench SysVars to baseline before suite", ident="PRE.1")
    await ctx.sysvar.set("Test::OverrideSOC", 78.5)
    await ctx.sysvar.set("Vehicle::ThrottlePct", 35.0)


@suite.after_all
async def restore_bench(ctx: TestContext) -> None:
    ctx.step("Restore bench SysVars after suite completion", ident="POST.1")
    await ctx.sysvar.set("Test::OverrideSOC", 80.0)
    await ctx.sysvar.set("Vehicle::ThrottlePct", 35.0)


with suite.group("Powertrain HIL Test (CAN-FD, by case number)"):
    with suite.group("TestCaseBegin"):
        @suite.testcase(
            "TestCaseBegin - Bus & ECU Communication Check",
            id="tc_begin",
            timeout_sec=5.0,
            req_ids=["REQ-COMM-001"],
            tags=["smoke", "can-fd"],
        )
        async def tc_begin(ctx: TestContext) -> None:
            ctx.step("Wait for live BMS_Status frame on Powertrain_FD", ident="1.1")
            soc = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="PackSOC",
                predicate=lambda v: v > 0.0,
                timeout_sec=3.0,
            )
            ctx.expect_range(soc, 1.0, 100.0, "BMS_Status.PackSOC within valid physical range", ident="1.2")

            ctx.step("Wait for live MCU_Status frame on Powertrain_FD", ident="1.3")
            ready = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="DriveReady",
                predicate=lambda v: v >= 1.0,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(ready), 1, "MCU_Status.DriveReady == 1", ident="1.4")

            ctx.report.add_check_table(
                "Initial ECU Communication Checks",
                [
                    ("BMS_Status.PackSOC", "1..100", f"{soc:.1f}", None, "%", "pass"),
                    ("MCU_Status.DriveReady", "1", str(int(ready)), None, "", "pass"),
                ],
                ident="1.5",
            )

    with suite.group("BMS Fault & Recovery Cases"):
        @suite.testcase(
            "PT_BMS_ECUTEST_001 - Warning FaultLevel under SOC 20%",
            id="tc_001",
            timeout_sec=5.0,
            req_ids=["REQ-BMS-021"],
            tags=["bms", "fault"],
        )
        async def tc_001_bms_warning(ctx: TestContext) -> None:
            ctx.step("Inject Test::OverrideSOC = 20.0%", ident="1.1")
            await ctx.sysvar.set("Test::OverrideSOC", 20.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) == 1,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(fault), 1, "BMS entered Warning FaultLevel (1)", ident="1.2")

        @suite.testcase(
            "PT_BMS_ECUTEST_002 - Critical FaultLevel under SOC 12%",
            id="tc_002",
            timeout_sec=5.0,
            req_ids=["REQ-BMS-042"],
            tags=["bms", "critical"],
        )
        async def tc_002_bms_critical(ctx: TestContext) -> None:
            ctx.step("Inject Test::OverrideSOC = 12.0%", ident="1.1")
            await ctx.sysvar.set("Test::OverrideSOC", 12.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) >= 2,
                timeout_sec=3.0,
            )
            ctx.expect(fault >= 2.0, "BMS entered Critical FaultLevel (>= 2)", detail=f"FaultLevel={int(fault)}", ident="1.2")

            await ctx.report.capture_scope(
                ["BMS_Status.PackSOC", "BMS_Status.FaultLevel"],
                window_sec=3.0,
                title="SOC Drop & FaultLevel Trigger Waveform",
                ident="1.3",
            )
            await ctx.report.capture_trace(
                messages=["BMS_Status"],
                last_n=10,
                title="Recent BMS_Status CAN-FD Frames",
                ident="1.4",
            )
            ctx.report.add_table(
                "Critical Fault Verification Snapshot",
                headers=["Signal", "Condition", "Observed", "Unit"],
                rows=[
                    ["BMS_Status.PackSOC", "<= 15.0", "12.0", "%"],
                    ["BMS_Status.FaultLevel", ">= 2", str(int(fault)), "enum"],
                ],
                cell_styles={"1,2": "pass"},
                ident="1.5",
            )

        @suite.testcase(
            "PT_BMS_ECUTEST_003 - FaultLevel Recovery & PackVoltage Check (SOC 80%)",
            id="tc_003",
            timeout_sec=5.0,
            req_ids=["REQ-BMS-055"],
            tags=["bms", "recovery"],
        )
        async def tc_003_bms_recovery(ctx: TestContext) -> None:
            ctx.step("Restore Test::OverrideSOC = 80.0%", ident="1.1")
            await ctx.sysvar.set("Test::OverrideSOC", 80.0)
            fault = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="FaultLevel",
                predicate=lambda v: int(v) == 0,
                timeout_sec=3.0,
            )
            ctx.expect_eq(int(fault), 0, "BMS FaultLevel cleared to 0", ident="1.2")
            voltage = await ctx.wait_for_signal(
                message="BMS_Status",
                signal="PackVoltage",
                predicate=lambda v: v > 360.0,
                timeout_sec=3.0,
            )
            ctx.expect_range(voltage, 360.0, 420.0, "PackVoltage recovered into nominal HV range", ident="1.3")

    with suite.group("MCU Torque & Throttle Cases"):
        @suite.testcase(
            "PT_MCU_ECUTEST_004 - High Throttle Torque Response (75%)",
            id="tc_004",
            timeout_sec=5.0,
            req_ids=["REQ-MCU-011"],
            tags=["mcu"],
        )
        async def tc_004_mcu_high_throttle(ctx: TestContext) -> None:
            ctx.step("Set Vehicle::ThrottlePct = 75.0%", ident="1.1")
            await ctx.sysvar.set("Vehicle::ThrottlePct", 75.0)
            torque = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="MotorTorque",
                predicate=lambda v: v >= 150.0,
                timeout_sec=3.0,
            )
            ctx.expect(torque >= 150.0, "MCU MotorTorque ramped above 150 Nm", detail=f"MotorTorque={torque}", ident="1.2")

        @suite.testcase(
            "PT_MCU_ECUTEST_005 - Low Throttle Torque Recovery (20%)",
            id="tc_005",
            timeout_sec=5.0,
            req_ids=["REQ-MCU-012"],
            tags=["mcu"],
        )
        async def tc_005_mcu_low_throttle(ctx: TestContext) -> None:
            ctx.step("Set Vehicle::ThrottlePct = 20.0%", ident="1.1")
            await ctx.sysvar.set("Vehicle::ThrottlePct", 20.0)
            torque = await ctx.wait_for_signal(
                message="MCU_Status",
                signal="MotorTorque",
                predicate=lambda v: v <= 90.0,
                timeout_sec=3.0,
            )
            ctx.expect(torque <= 90.0, "MCU MotorTorque dropped below 90 Nm", detail=f"MotorTorque={torque}", ident="1.2")
