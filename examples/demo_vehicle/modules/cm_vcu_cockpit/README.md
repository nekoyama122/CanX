# VCU_Cockpit (`cm_vcu_cockpit`) — Demo Custom Module

`VCU_Cockpit` is a runnable **Custom Module** instance included in `examples/demo_vehicle` to demonstrate CanX's directory-based custom module architecture: live CAN-FD monitoring, Python logic (`CustomNode`), typed module ports, Visual Panel Designer widgets, and custom HTML/JS cockpit UI (`window.canx` SDK).

## Directory Layout

```text
examples/demo_vehicle/modules/cm_vcu_cockpit/
├── module.yaml       # Module manifest & port declarations
├── panel.json        # Panel Designer widget layout (PanelWidget[])
├── logic.py          # Python CustomNode runtime logic (VcuCockpitLogic)
├── ui/
│   └── index.html    # Custom HTML/JS cockpit powered by window.canx SDK
└── README.md         # This documentation
```

## Declared Ports (`module.yaml`)

| ID | Name | Direction | Kind | Side | Unit | Description |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `p_can` | `can_pt` | `in_out` | `can_bus` | `top` | — | Attached to `bus_pt_live` (`Powertrain_FD`) via edge `e_bus_vcu_cockpit` |
| `p_mode_in` | `drive_mode_req` | `input` | `signal` | `left` | — | Accepts drive mode code/name (`Park`/`Eco`/`Normal`/`Sport`/`Reverse`) |
| `p_speed_out` | `vehicle_speed` | `output` | `signal` | `right` | `km/h` | Derived road speed computed from `MCU_Status.MotorSpeed` |
| `p_health_evt` | `health_event` | `output` | `event` | `right` | — | Emitted when `BMS_Status.FaultLevel >= 2` |
| `p_telemetry` | `telemetry_json` | `output` | `json` | `bottom` | — | Combined powertrain telemetry JSON snapshot |

## Panel Designer Widgets (`panel.json`)

The default `ui_mode: panel` view renders 9 industrial widgets bound to live CAN signals, SysVars, output ports, and Python UI actions:

1. **Motor Speed** (`gauge`) → `can_signal`: `bus_pt_live::MCU_Status.MotorSpeed` (`0..10000 rpm`)
2. **Pack SOC** (`gauge`) → `can_signal`: `bus_pt_live::BMS_Status.PackSOC` (`0..100 %`)
3. **Vehicle Speed** (`value_display`) → `port_out`: `vehicle_speed` (`km/h`)
4. **Pack Voltage** (`value_display`) → `can_signal`: `bus_pt_live::BMS_Status.PackVoltage` (`V`)
5. **MCU Drive Ready** (`led`) → `can_signal`: `bus_pt_live::MCU_Status.DriveReady`
6. **Throttle Pedal** (`slider`) → `sys_var`: `Vehicle::ThrottlePct` (`0..100 %`)
7. **Charge Enable** (`toggle`) → `sys_var`: `Vehicle::Charging` (`true`/`false`)
8. **Send Sport VCU Cmd** (`button`) → triggers `@on_ui_action` (`"Send Sport VCU Cmd"`)
9. **VCU Cockpit Events** (`log_box`) → displays real-time port TX/RX event stream

## Custom HTML Cockpit (`ui/index.html`)

Switching the module's **运行 UI** dropdown to **自定义 HTML (`html`)** renders `ui/index.html` inside the sandboxed CanX bridge using `window.canx`:
- Subscribes via `onReady`, `onPort("*")`, `onState`, and `onSysVar`
- Reads live bus signals via `getCanSignals()` and SysVars via `getSysVar()`
- Dispatches interactive commands via `sendAction("set_drive_mode" | "toggle_charging" | "Send Sport VCU Cmd", ...)` and `setSysVar(...)`

## Python Runtime Behavior (`logic.py`)

- Subclasses `CustomNode` (`VcuCockpitLogic`)
- `@on_start`: initializes state and pushes `{"status": "ready", ...}` via `ctx.ui.push(...)`
- `@on_message(message="BMS_Status")` & `@on_message(message="MCU_Status")`: computes `vehicle_speed` (`km/h`), `power_kw` (`kW`), and `health_status`, emits `vehicle_speed` + `telemetry_json`, emits `health_event` when `FaultLevel >= 2`, and updates UI state
- `@on_port("drive_mode_req")` & `@on_ui_action("*")`: transmits `VCU_Command` on `bus_pt_live` or updates `Vehicle::Charging` / `Vehicle::ThrottlePct` **only** when triggered by user interaction or incoming port requests (never overwriting `Test::OverrideSOC` or `Vehicle::ThrottlePct` automatically)

## How to Open, Inspect & Run in CanX

1. Open `examples/demo_vehicle` in CanX.
2. Locate **VCU_Cockpit** below `Powertrain_FD` on the topology canvas and double-click it to open its module window.
3. Click **开始测量 (Start Measurement)** in the main toolbar.
4. Observe live gauges, `Vehicle Speed`, `Pack Voltage`, `MCU Drive Ready`, and `VCU Cockpit Events`.
5. Test interactive controls: drag **Throttle Pedal**, toggle **Charge Enable**, or click **Send Sport VCU Cmd** (check `VCU_Command` frames in Trace).
6. Use the **运行 UI** selector in the module header to switch between **可视化 Panel** and **自定义 HTML**, or inspect **可视化拖拽设计器 / HTML/JS 源码 / 接口与属性** tabs.
