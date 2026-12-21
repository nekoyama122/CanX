# CanX 项目交接文档（供下个对话快速接手）

> **工作区路径**：`f:\project_gen2\CanX`  
> **GitHub 仓库**：`https://github.com/nekoyama122/CanX.git`（当前开发分支：`dev`）  
> **定位**：AI 原生桌面端 Vector CANoe 替代工具，采用 **Rust Core + Tauri v2 (React/TypeScript) + 独立 Python 脚本宿主** 架构，首期聚焦 **CAN / CAN-FD**，风格对标 **Vector CANoe 工业测试软件风**。

---

## 1. 已确认的核心产品与架构决策

1. **技术栈（方案 A）与并发模型**：
   - **实时核心引擎（Rust 多线程 Tokio 运行时）**：`canx-core` / `canx-hal` / `canx-codec` / `canx-storage` / `canx-pybridge` / `canx-mcp`。虚拟负载定时器、SysVar 广播、Log Replay 回放线程、真实 VN1630 RX 轮询线程（1ms 节拍）、内置 MCP Server 与各终端 PTY 读线程均并发运行，互不阻塞。
   - **桌面外壳与 UI**：`Tauri v2 + React 19 + TypeScript + Vite + React Flow (@xyflow/react) + xterm.js`。
   - **Python 运行宿主（独立子进程内 `asyncio` 协程并发）**：`canx_sdk` + `canx_worker`，通过本地 TCP JSON-Lines 与 Rust 核心通信；所有 ECU 节点、自动化 Testcase 与自定义模组 `logic.py` 运行在独立 Python 子进程内（不卡 Rust/UI，注意脚本内应使用 `await ctx.sleep_ms(...)` 避免阻塞事件循环）。双击代码模块调用外部 **VS Code / PyCharm** 并自动生成 `.pyi` 补全存根。若目标便携机未安装 Python，引擎会自动降级跳过 Python 节点而不阻断硬件测量。
2. **硬件无关的 CAN 通道映射（Channel Mapping）**：
   - 画布上放逻辑 **`CAN Channel` 模块**（不直接放硬件盒子），双击可一键映射到：
     - **内置 4 通道 Virtual VN1630**（无需实物即可仿真/负载统计/跨通道短接环回/丢包/延迟/Bus-Off/错误帧注入）；
     - **真实 Vector VN1630 / Vector XL（`vxlapi64.dll` 完整收发）**：动态调用 `xlGetDriverConfig` 枚举真实序列号/收发器/CAN-FD 能力，支持 Classic CAN (V3) 与 CAN-FD (V4) 位定时与双向收发，并提供 **只听模式（Silent Mode）**（实车首次联调安全防发包）。
3. **零冲突独立回放总线（Isolated Replay Bus）**：
   - `CAN Bus` 分 `Live` 与 `Replay` 两种模式。`Log Replay` 仅能连接 `Replay` 总线；校验层禁止 `CAN Channel` / `ECU 节点` / `自动化脚本` 接入 `Replay` 总线（`CustomModule` 仅当 CAN 端口勾选 `read_only` 时允许挂接 Replay），彻底杜绝 ID 冲突，同时支持示波器中 **Live 与 Replay 同屏波形对比**。
4. **自定义空模组（Custom Module）与模组间互联**：
   - 支持创建目录式空模组（自动在工程目录下生成 `modules/<id>/module.yaml`、`panel.json`、`logic.py`、`ui/index.html`）。
   - 支持自由编辑多方向、多类型自定义端口（`can_bus` / `signal` / `event` / `json`），支持 **CustomModule ↔ CustomModule 点对点多端口直连与实时端口路由**（未启动测量时 UI↔UI 也实时联动，启动测量后同步触发 Python `@on_port` / `ctx.port.emit`）。
   - 双 UI 形态共存、一键切换：
     - **可视化拖拽设计器（Panel Designer）**：9 种工业控件（按钮、开关、滑块、数值输入、数值显示、LED、SVG 仪表盘、标签、日志框），8px 网格拖拽/缩放，支持绑定端口、全局 SysVar（含结构体单字段）与 CAN DBC 信号，支持一键导出为 HTML 源码。
     - **自定义 HTML/JS 沙箱**：内嵌受控 `iframe` 并自动注入 `window.canx` SDK（`emitPort`/`onPort`/`sendAction`/`onState`/`getSysVar`/`setSysVar`/`sendCanSignal`），支持在线编辑热重载与外部 IDE 编辑。
5. **全局系统变量（SysVars）分组与结构体**：
   - 支持 **分组（Group）** 与嵌套 **结构体（Struct）**，支持点路径读写（如 `Powertrain::MotorState.rpm`）。
   - 全模块通用：Python（`ctx.sysvar.get/set/group` + `@on_sysvar_change`）、示波器（自动展平结构体数值成员实时绘图）、自定义模组 Panel/HTML、MCP CLI Agent 与独立系统变量管理窗口（左分组树 + 表格内展开结构体成员滑块/开关控制）。
6. **工程管理体系（手动保存模式）**：
   - 顶栏新增 **「文件 ▾」** 菜单，支持 **新建工程（4 套模板：单路 CAN-FD / 双路实时+回放 / 复制 Demo / 空白）**、**打开工程（文件夹或 `.canx.yaml`）**、**最近工程持久化（`%APPDATA%\CanX\recent_projects.json`，启动自动恢复上次工程）**、**手动保存（`Ctrl+S` + `*` 未保存标记）**、**工程另存为（完整深拷贝 `databases/nodes/tests/logs/modules`）**。
   - 切换工程时自动停测量（释放真实 VN1630 句柄与 Python Worker）、清空旧工程 Trace/Scope/日志/回放/端口态、重写新工程 `.mcp.json` 与 `.canx/stubs/` 并跨窗口同步。
   - `CanBusPanel` 与 `LogReplayPanel` 均已接入原生文件浏览弹窗，选中工程外部 `.dbc` / `.asc` / `.csv` 后自动复制到工程 `databases/` / `logs/` 并转为便携相对路径。
7. **内置多标签 AI 终端 & 完整 MCP 闭环**：
   - 支持 **多终端会话标签页**（`+ 新建` / 独立关闭），快捷按钮为 **`agy` / `claude` / `codex`**（已移除 `gemini`）；支持停靠左/下/右/弹出独立窗口，折叠隐藏时改为 CSS 隐藏不卸载组件，后端维护 256KB 历史缓冲，开关终端永不丢失进程与输出。
   - 内置 MCP Server（`http://127.0.0.1:18765/mcp`，自动写工程根目录 `.mcp.json`）已补齐 **全套拓扑与系统变量增删改连线工具**（`topology_add_node` / `update` / `delete` / `connect` / `disconnect`、`sysvar_define` / `remove` / `set` / `list`、`dbc_inspect`、`measurement_control`、`bus_send_frame/signal`、`trace_query`、`scope_get_stats`、`replay_control`、`automation_run`），并通过 `project_events` / `sysvar_events` / `workspace_events` 实时刷新桌面端画布与窗口。
   - **各 CLI Agent 自动加载 MCP 现状**：`claude` 会自动发现工程目录 `.mcp.json`（首次需信任确认）；`agy` 需配置 `~/.gemini/config/mcp_config.json`（或工作区插件 `.agents/plugins/.../mcp_config.json`）；`codex` 需配置 `~/.codex/config.toml` 或启动传 `-c mcp_servers.canx.url="$env:CANX_MCP_URL"`。
8. **暂缓项**：
   - **CDD / UDS 诊断解析**已确认延后开发（`CanBusConfig` 已预留 `cdd_files`）。

---

## 2. 本机开发环境、Git 与常用命令

- **Rust**：`rustc 1.100.1` / `cargo 1.100.1`（`%USERPROFILE%\.cargo\bin`，已配 `rsproxy-sparse` 镜像）
- **C++ 工具链**：Visual Studio 2022 Build Tools（MSVC `link.exe` + Windows SDK）
- **Node.js**：`v24.19.0` / `npm 11.17.0`
- **Python**：`Python 3.14.7`
- **Git / 代理提示**：本机系统代理为 `http://127.0.0.1:10090`，Git 推送至 GitHub 需走该代理（已缓存凭据）。

### 常用命令（PowerShell）
```powershell
# 1. 启动开发模式
.\start-canx.ps1

# 2. 打包 Windows x64 免安装便携版 (产出 dist-portable\CanX-Portable-win64.zip, ~4.5 MB)
.\build-portable.ps1

# 3. 前端编译检查（TypeScript + Vite）
Set-Location f:\project_gen2\CanX\apps\desktop; npm run build

# 4. 运行全量 Rust 单元测试 + ABI 校验 + Python/MCP/CustomModule 端到端测试
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Set-Location f:\project_gen2\CanX; cargo test --workspace

# 5. 推送至 GitHub dev 分支（走系统代理）
git -c http.proxy=http://127.0.0.1:10090 -c https.proxy=http://127.0.0.1:10090 push origin dev
```

---

## 3. 代码仓结构与关键文件索引

```text
f:\project_gen2\CanX\
├── Cargo.toml / package.json / start-canx.ps1 / build-portable.ps1 / README.md / HANDOVER.md
├── crates/
│   ├── canx-core/src/
│   │   ├── frame.rs           # CanFrame (CAN / CAN-FD, BRS/ESI, 时间戳, 方向)
│   │   ├── topology.rs        # CanxProject, CustomModuleConfig/ModulePort/PanelWidget, validate_edge, port_routes_from
│   │   ├── sysvar.rs          # SysVarStore（分组 group、嵌套 Struct、点路径读写、flatten_numeric）
│   │   └── events.rs          # RuntimeEvent, MeasurementState, ReplayStatusEvent
│   ├── canx-hal/src/
│   │   ├── driver.rs          # CanDriver 统一抽象 trait
│   │   ├── virtual_vn1630.rs  # 4 通道 Virtual VN1630（负载、环回、丢包/延迟/错误帧/Bus-Off）
│   │   └── vector_xl.rs       # 完整 vxlapi64.dll 64位 FFI（设备枚举、CAN/CAN-FD 收发、Silent 模式、ABI 单测）
│   ├── canx-codec/src/        # dbc.rs (Intel/Motorola/多路复用/值表), replay.rs (.asc/.csv)
│   ├── canx-storage/src/      # trace_buffer.rs, scope_buffer.rs (Min-Max 降采样)
│   ├── canx-pybridge/src/     # bridge.rs (含 PortRx/EmitPort/UiAction/PushUiState), stubgen.rs
│   └── canx-mcp/src/lib.rs    # Axum MCP Server（含全部拓扑增删改连线与 SysVar 分组/结构体工具）
├── python/
│   ├── canx_sdk/__init__.py   # EcuNode/CustomNode, @on_port/@on_ui_action, 分组/结构体 SysVar 点路径客户端
│   └── canx_worker/__main__.py# 独立 Python Worker 运行宿主
├── examples/demo_vehicle/     # 演示工程（Live+Replay 总线、DBC、BMS/MCU、烟雾测试、含结构体示例的 sysvars.yaml）
└── apps/desktop/
    ├── src-tauri/src/
    │   ├── engine.rs          # CanxEngine（工程管理、真实 VN1630 TX/RX、端口路由、MCP 写操作与广播、4项 E2E 单测）
    │   ├── lib.rs             # Tauri v2 Commands（便携路径、工程创建/打开/保存/另存为、多会话 PTY、跨窗口同步）
    │   ├── pty.rs             # 多会话 PtyManager（HashMap<session_id> + 256KB 历史缓冲）
    │   └── ide.rs             # VS Code / PyCharm 外部脚本启动器
    └── src/
        ├── App.tsx            # 工业顶栏（含自定义空模组入口）+ 画布 + 折叠保活多标签终端 + 独立窗口路由
        ├── main.tsx / styles.css / api/client.ts / store/useCanxStore.ts
        └── components/
            ├── canvas/TopologyCanvas.tsx   # 横向可调长总线、60fps 垂直连线、多端口 CustomModule 节点与模组间正交连线
            └── panels/
                ├── TracePanel.tsx          # CANoe 风格 Trace（左 Pass/Stop Filter、内联信号树、通道页签）
                ├── ScopePanel.tsx          # CANoe Graphics 风格示波器（左表右图、Step 波形、双游标、SignalSearchModal）
                ├── CustomModulePanel.tsx   # 自定义模组独立窗口（运行视图 + 拖拽 Panel Designer + HTML 编辑器 + 接口配置）
                ├── ChannelMappingPanel.tsx # 通道映射 + 只听模式 + Virtual VN1630 故障注入
                ├── CanBusPanel.tsx         # Live/Replay 模式、波特率/采样点、DBC 原生浏览导入与预览
                ├── LogReplayPanel.tsx      # 独立回放控制 + 日志原生浏览导入
                ├── ProjectDialogs.tsx      # 新建工程（4套模板）与工程另存为模态框
                ├── SysVarPanel.tsx         # 左侧分组树 + 结构体可展开树表与成员字段编辑器
                ├── TerminalPanel.tsx       # 多标签持久化 xterm.js 终端（agy/claude/codex）
                └── LogsPanel.tsx           # 运行日志台
```

---

## 4. 关键踩坑记录与开发约束（务必遵守！）

1. **Tauri v2 Windows 弹窗与阻塞红线**：
   - `open_module_window`（`WebviewWindowBuilder::build()`）及 PTY/IDE 命令**必须是 `async fn`**，否则在 Windows WebView2 上死锁主 UI 线程。
   - `capabilities/default.json` 中 `"windows": ["*"]` 不可改回 `["main"]`。
2. **React Flow `ConnectionMode.Loose` 句柄红线**：
   - 画布上所有节点（含 `CanBusRailNode` 隐形吸附点与 `CustomModuleFlowNode` 自定义端口）的 `<Handle>` **必须使用 `type="source"`**，并在端口增删时调用 `useUpdateNodeInternals(id)`。
3. **避免 React Flow 渲染死循环**：
   - `TopologyCanvas.tsx` 同步 `project -> rfNodes` 时，上游 `useMemo` **绝不可依赖 `rfNodes`**。
4. **Vector XL `vxlapi64.dll` 64 位 ABI 红线**：
   - 仅 `XlChannelConfig` 为 `#[repr(C, packed(1))]`（227 bytes），其余结构体均为标准 `#[repr(C)]`；`XLportHandle` 在 Win64 上是 `i32`（C `long`）；V4 CAN-FD 模式下 `xlOpenPort` 的 `rxQueueSize` 以字节计且需为 2 的幂（≥8192）。已有单测 `test_vector_xl_64bit_abi_exact_sizes_and_offsets` 守护。
5. **Serde 命名与 Trace/Scope 连接隔离**：
   - `bridge.rs` 中 `SysVarChanged` / `SetSysVar` 须保留 `#[serde(rename = "sysvar_changed")]` / `"set_sysvar"`。
   - `TracePanel` 和 `ScopePanel` 未连接总线时禁止全量查询，必须保持空态。
6. **终端保活约束**：
   - `App.tsx` 隐藏终端必须通过 CSS `display: none` 而非条件卸载，保证多标签 PTY 进程与历史输出不丢失。

---

## 5. 当前状态与下阶段建议 Backlog

### 当前验证与交付状态
- **前端构建**：`npm run build`（`tsc && vite build`）0 错误。
- **后端测试**：`cargo test --workspace` **14/14 全部通过（0 失败）**：
  - `canx-codec` (1): DBC 解析与 Intel/Motorola 编解码回环
  - `canx-core` (3): Replay 防冲突、CustomModule 端口校验与路由、SysVar 分组与结构体点路径
  - `canx-hal` (3): Virtual VN1630 环回与 Bus-Off、Vector XL 64-bit 精确 ABI 校验、CAN-FD 位定时与 DLC 映射
  - `canx-storage` (3): Scope 窗口边界、回退时间戳重置、时间对齐降采样
  - `canx-desktop` (4): Demo 全链路 E2E、CustomModule 脚手架与点对点端口路由 E2E、MCP 创建节点/Testcase/分组结构体 SysVar E2E、工程创建/手动保存/另存为/打开与资产导入 E2E
- **便携打包**：已通过 `build-portable.ps1` 生成 `dist-portable/CanX-Portable-win64.zip`（**4.54 MB**，内含 `CanX.exe` 14.13 MB + `python/` + `examples/demo_vehicle/`）。注：若需让便携包包含本次最新的 MCP 工具与结构体 SysVar，重跑一次 `.\build-portable.ps1` 即可。
- **Git 同步**：已推送至 `origin/dev`（最新 commit `168f3af`）。

### 建议下一阶段推进方向（按优先级）
1. **真实 VN1630 实机联调与微调**：在装有 `vxlapi64.dll` 与 VN1630 盒子的测试机上实测通道枚举、Classic CAN / CAN-FD 收发、只听模式与真实负载率统计，按实机反馈打磨细节。
2. **更多 CAN 硬件驱动扩展**：基于 `CanDriver` trait 扩展 PCAN (`PCANBasic.dll`)、周立功 ZLG (`zlgcan.dll`)、Kvaser、同星等驱动。
3. **Python 节点强隔离选项（按需）**：在 `PythonBridge` 增加可选「每节点独立 Python 进程」模式，彻底隔离阻塞脚本或崩溃风险。
4. **Trace / 示波器进阶能力**：Trace 十万行虚拟滚动、列宽拖拽、`.blf` 二进制日志读写；示波器触发捕获（Trigger）、PNG/CSV 导出。
5. **后续阶段**：CDD / ODX + ISO-TP + UDS 诊断解析引擎。
