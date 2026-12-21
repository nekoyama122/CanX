# CanX 项目交接文档（供下个对话快速接手）

> **工作区路径**：`f:\project_gen2\CanX`  
> **定位**：AI 原生桌面端 Vector CANoe 替代工具，采用 **Rust Core + Tauri v2 (React/TypeScript) + 独立 Python 脚本宿主** 架构，首期聚焦 **CAN / CAN-FD**，风格对标 **Vector CANoe 工业测试软件风**。

---

## 1. 已确认的核心产品与架构决策

1. **技术栈（方案 A）**：
   - 实时核心引擎：**Rust Workspace**（`canx-core` / `canx-hal` / `canx-codec` / `canx-storage` / `canx-pybridge` / `canx-mcp`）。
   - 桌面外壳与 UI：**Tauri v2 + React 19 + TypeScript + Vite + React Flow (`@xyflow/react`) + xterm.js**。
   - ECU 仿真与自动化脚本宿主：**独立 Python 进程**（`canx_sdk` + `canx_worker`），通过本地 TCP JSON-Lines 与 Rust 核心通信；双击代码模块调用外部 **VS Code / PyCharm** 编辑并自动生成 `.pyi` 类型补全桩。
2. **硬件无关的 CAN 通道映射（Channel Mapping）**：
   - 画布上**不放固定硬件盒子模块**，而是放置逻辑 **`CAN Channel` 模块**。
   - 双击 `CAN Channel` 弹出独立窗口，可一键将逻辑通道映射到 **Virtual VN1630（CH1–CH4）**、真实 **Vector VN1630 (`vxlapi64.dll`)** 或未来扩展硬件（PCAN / ZLG / Kvaser），切换硬件零改线。
3. **零冲突独立回放总线（Isolated Replay Bus）**：
   - `CAN Bus` 分为 `Live` 与 `Replay` 两种模式。
   - `Log Replay` 模块只能连接 `Replay` 模式总线；系统在连线校验层与引擎层禁止 `CAN Channel`、`ECU 节点`、`自动化脚本` 接入 `Replay` 总线（也禁止 `Log Replay` 接入 `Live` 总线），彻底杜绝报文 ID 冲突，同时支持 **Live 与 Replay 信号在同一示波器窗口同屏对比**。
4. **UI / 交互规范**：
   - **整体风格**：参考 Vector CANoe 18 的**浅色工业软件风**（冷灰银工具栏 + 纯白高密度表格/绘图区 + 深蓝 `#005fb8` 选中高亮 + 2px–3px 利落边角）。
   - **独立原生窗口**：双击画布模块（`Trace` / `Oscilloscope` / `CAN Channel` / `CAN Bus` / `Log Replay`）及点击顶栏 `系统变量` / `运行日志` 均弹出独立 Tauri `WebviewWindow`，跨窗口通过 Tauri 事件实时同步。
   - **横向总线结构**：CAN 总线为**可拖动两端调整长度的横线**（无固定接线点），拖线至总线任意位置自动磁吸吸附；连线随模块移动自动保持**垂直于总线**（无多余拐弯），提供一键 **“自动优化拓扑”**。
   - **内置 AI 终端 + MCP**：默认停靠在主窗口**右侧**，支持切换 **左 / 下 / 右 / 独立窗口 / 隐藏**；启动时自动开启内置 MCP Server（默认 `http://127.0.0.1:18765/mcp`）并在工程目录写入 `.mcp.json`。
5. **暂缓项**：
   - **CDD / UDS 诊断解析**已确认延后开发（数据结构中已预留 `cdd_files` 字段）。

---

## 2. 本机开发环境与常用命令

本机 Windows 11 环境均已安装并配置国内加速镜像：
- **Rust**：`rustc 1.100.1` / `cargo 1.100.1`（路径 `%USERPROFILE%\.cargo\bin`，已配置 `rsproxy-sparse` 镜像在 `%USERPROFILE%\.cargo\config.toml`）
- **C++ 编译器**：Visual Studio 2022 Build Tools（MSVC `link.exe` + Windows SDK）
- **Node.js**：`v24.19.0` / `npm 11.17.0`
- **Python**：`Python 3.14.7`
- **WebView2 Runtime**：已安装

### 常用命令（PowerShell）
```powershell
# 1. 一键启动桌面端（自动加载 Cargo PATH 并运行 Tauri Dev）
.\start-canx.ps1

# 2. 单独编译检查前端（TypeScript + Vite）
Set-Location f:\project_gen2\CanX\apps\desktop; npm run build

# 3. 运行全量 Rust 单元测试 + Python/Virtual VN1630/Replay 端到端集成测试
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location f:\project_gen2\CanX; cargo test --workspace
```

---

## 3. 代码仓结构与关键文件索引

```text
f:\project_gen2\CanX\
├── Cargo.toml / package.json / start-canx.ps1 / README.md / HANDOVER.md
├── crates/
│   ├── canx-core/src/
│   │   ├── frame.rs           # CanFrame (CAN / CAN-FD, BRS/ESI, 时间戳, 方向)
│   │   ├── topology.rs        # CanxProject, CanChannelNodeConfig, CanBusConfig (含 length), Live/Replay 防冲突校验
│   │   ├── sysvar.rs          # 全局 SysVarStore (定义/编辑/修改/重置/广播)
│   │   └── events.rs          # RuntimeEvent, MeasurementState, ReplayStatusEvent
│   ├── canx-hal/src/
│   │   ├── driver.rs          # CanDriver 统一抽象 trait
│   │   ├── virtual_vn1630.rs  # 4通道 Virtual VN1630（负载率、跨通道短接环回、丢包/延迟/错误帧/Bus-Off）
│   │   └── vector_xl.rs       # 动态探测/加载 vxlapi64.dll（真实 VN1630 适配骨架）
│   ├── canx-codec/src/
│   │   ├── dbc.rs             # DBC 解析与 Intel/Motorola 编解码、多路复用、值表
│   │   └── replay.rs          # Vector .asc / .csv 日志解析与导出
│   ├── canx-storage/src/
│   │   ├── trace_buffer.rs    # Trace 环形缓冲（Chronological + Fixed Position Diff）
│   │   └── scope_buffer.rs    # 示波器时序存储 + Min-Max 峰值保留降采样
│   ├── canx-pybridge/src/
│   │   ├── bridge.rs          # Python Worker 本地 TCP JSON-Lines 进程桥接
│   │   └── stubgen.rs         # 自动生成 .canx/stubs/canx_stubs/*.pyi
│   └── canx-mcp/src/lib.rs    # 内置 Axum MCP HTTP JSON-RPC 2.0 Server + Safe Mode 护栏
├── python/
│   ├── canx_sdk/__init__.py   # EcuNode, Context, @on_start/@on_timer/@on_message/@on_sysvar_change
│   └── canx_worker/__main__.py# 独立 Python 节点与自动化脚本运行宿主
├── examples/demo_vehicle/     # 开箱即用动力域示例工程（自动加载）
│   ├── project.canx.yaml      # 10节点拓扑（Live 总线 + Replay 独立总线）
│   ├── sysvars.yaml           # 4个示例全局变量
│   ├── databases/demo_pt.dbc  # BMS_Status / MCU_Status / VCU_Command / Cluster_Alert
│   ├── nodes/bms_sim.py & mcu_sim.py
│   ├── tests/test_powertrain_smoke.py
│   └── logs/sample_drive.asc  # 41帧示例行车日志
└── apps/desktop/
    ├── src-tauri/src/
    │   ├── engine.rs          # CanxEngine 中央运行时 + Replay 定时器 + McpBackend + 端到端测试
    │   ├── lib.rs             # Tauri v2 Commands（含独立窗口 open_module_window 与跨窗口事件同步）
    │   ├── pty.rs             # portable-pty (Windows ConPTY) 内置终端后端
    │   └── ide.rs             # VS Code / PyCharm 外部脚本启动器
    └── src/
        ├── App.tsx            # 主窗口（工业顶栏 + 画布 + 可调位 AI 终端 + 状态栏）& 独立窗口路由分发
        ├── main.tsx           # 含全局 ErrorBoundary 防白屏
        ├── styles.css         # 工业软件风全局样式（对标 CANoe）
        ├── api/client.ts      # Tauri IPC 封装
        ├── store/useCanxStore.ts # Zustand 全局状态 + 跨窗口事件监听
        └── components/
            ├── canvas/TopologyCanvas.tsx   # 横向可调长总线、60fps垂直连线、全长磁吸、右键/Del删线、自动优化拓扑
            └── panels/
                ├── TracePanel.tsx          # CANoe 风格 Trace（左侧 Pass/Stop Filter、内联信号树、底部通道页签）
                ├── ScopePanel.tsx          # CANoe Graphics 风格示波器（左信号表+深蓝高亮切换主Y轴+Step波形+双游标测量）
                ├── ChannelMappingPanel.tsx # 硬件无关通道映射 + Virtual VN1630 故障注入
                ├── CanBusPanel.tsx         # Live/Replay 模式、波特率/采样点、DBC 管理与预览
                ├── LogReplayPanel.tsx      # 独立回放控制（播放/暂停/倍速/循环/时间轴 Seek）
                ├── SysVarPanel.tsx         # 全局系统变量完整新建/编辑/删除/滑块实时控制/重置
                ├── TerminalPanel.tsx       # xterm.js + ConPTY AI 终端（左/下/右/弹出切换）
                └── LogsPanel.tsx           # 运行时与 Python 脚本日志台
```

---

## 4. 关键踩坑记录与开发约束（务必遵守！）

1. **Tauri v2 Windows 弹窗死锁红线**：
   - 在 Windows WebView2 下，`open_module_window`（调用 `WebviewWindowBuilder::build()`）**必须是 `async fn`**，否则会卡死主 UI 线程！同理 `pty_start`/`pty_write`/`pty_resize`/`open_in_ide` 均已改为 `async fn` + `spawn_blocking`。
   - `capabilities/default.json` 中 `"windows": ["*"]` 不可改回 `["main"]`，否则新弹出的独立模块窗口无权限调用 Tauri IPC。
2. **React Flow `ConnectionMode.Loose` 句柄红线**：
   - 在 `@xyflow/system` 的 `getEdgePosition` 中，即使在 `Loose` 模式下，`sourceHandle` 也**只查找 `handleBounds.source`**。因此画布上所有节点（包括横向 `CanBusRailNode` 的隐形吸附点）的 `<Handle>` **必须使用 `type="source"`**，不要设为 `type="target"`。
3. **避免 React Flow 渲染死循环**：
   - `TopologyCanvas.tsx` 中维护本地 `rfNodes` 状态以支持 60fps 平滑拖拽；`useEffect` 同步 `project -> rfNodes` 时，任何上游 `useMemo` **绝不可依赖 `rfNodes`**，否则会引发 `Maximum update depth exceeded` 白屏。
4. **Serde `snake_case` 命名陷阱**：
   - Rust 枚举变体 `SysVarChanged` / `SetSysVar` 经 `rename_all = "snake_case"` 会序列化为 `sys_var_changed` / `set_sys_var`，而 Python 侧使用 `sysvar_changed` / `set_sysvar`。`crates/canx-pybridge/src/bridge.rs` 中已显式标注 `#[serde(rename = "...")]`，后续新增消息注意保持一致。
5. **Trace / 示波器严格连接隔离**：
   - `TracePanel` 和 `ScopePanel` 必须严格根据 `project.edges` 计算当前 `nodeId` 连接的 `connectedBusIds`；未连总线时禁止传空数组给后端全量查询，必须保持空态。

---

## 5. 当前状态与下阶段建议 Backlog

### 当前验证状态（全部通过）
- 前端 `tsc && vite build`：0 错误通过。
- 后端 `cargo test --workspace`：4 个核心测试全部通过（DBC Intel/Motorola 编解码、Live vs Replay 防冲突校验、Virtual VN1630 环回与 Bus-Off、Demo 工程 Python ECU + 自动化脚本 + 独立回放端到端测试）。

### 建议下一阶段推进方向（按优先级）
1. **文件选择弹窗与工程管理**：接入已安装的 `tauri-plugin-dialog`，支持可视化打开/新建工程目录、浏览选择本地 `.dbc` / `.asc` / `.csv` / `.py` 文件，以及新建 ECU/测试脚本模板。
2. **真实 VN1630 硬件收发完善**：在 `crates/canx-hal/src/vector_xl.rs` 中补全 `xlGetDriverConfig` 通道结构体枚举、`xlOpenPort`、`xlCanFdSetConfiguration`、`xlSetNotification` 独立接收线程与 `xlCanTransmitEx` 真实收发（目前已完成 `vxlapi64.dll` 动态探测与通道映射架构）。
3. **更多 CAN 硬件驱动扩展**：基于 `CanDriver` trait 扩展 PCAN (`PCANBasic.dll`)、周立功 ZLG (`zlgcan.dll`)、Kvaser、同星等驱动。
4. **Trace / 示波器进阶工程能力**：
   - Trace 虚拟滚动（支持十万级帧不卡顿）、列宽拖拽、信号搜索高亮、`.blf` 二进制日志读写。
   - 示波器支持独立多子图分轨（Stacked Axes）、触发抓取（Trigger）、导出 PNG/CSV、信号颜色选择器。
5. **MCP 工具深化**：为内置 `canx-mcp` 增加拓扑编辑类工具（`topology_add_node`、`topology_connect`、`bus_configure`、`virtual_hw_inject_fault`），实现 CLI Agent 全自动搭建拓扑与回归验证。
6. **后续阶段**：CDD / ODX + ISO-TP + UDS 诊断解析与可视化仪表控制面板（Panel）。
