# CanX 项目交接文档（供下个对话快速接手）

> **工作区路径**：`f:\project_gen2\CanX`  
> **GitHub 仓库**：`https://github.com/nekoyama122/CanX.git`（当前开发分支：`dev`）  
> **定位**：AI 原生桌面端 Vector CANoe 替代工具，采用 **Rust Core + Tauri v2 (React/TypeScript) + 独立 Python 脚本宿主** 架构，首期聚焦 **CAN / CAN-FD**，风格对标 **Vector CANoe 工业测试软件风**。

---

## 1. 已确认的核心产品与架构决策

1. **技术栈（方案 A）与并发模型**：
   - **实时核心引擎（Rust 多线程 Tokio 运行时）**：`canx-core` / `canx-hal` / `canx-codec` / `canx-storage` / `canx-pybridge` / `canx-mcp`。虚拟负载定时器、SysVar 广播、Log Replay 回放线程、真实 VN1630 RX 轮询线程（1ms 节拍）、内置 MCP Server 与各终端 PTY 读线程均并发运行，互不阻塞。
   - **桌面外壳与 UI**：`Tauri v2 + React 19 + TypeScript + Vite + React Flow (@xyflow/react) + xterm.js`。
   - **Python 运行宿主（独立子进程内 `asyncio` 协程并发）**：`canx_sdk` + `canx_worker`，通过本地 TCP JSON-Lines（**16 MiB 行缓冲上限**）与 Rust 核心通信；所有 ECU 节点、自动化 TestSuite 与自定义模组 `logic.py` 运行在独立 Python 子进程内（不卡 Rust/UI，脚本内应使用 `await ctx.sleep_ms(...)` 避免阻塞事件循环）。Rust 侧持续消费 `stdout`/`stderr` 并转发日志（杜绝 `print()` 写满 OS 管道死锁），定时器采用基于 `loop.time()` 的绝对 deadline 漂移补偿，`wait_for_signal` 采用过滤式持久化 waiter 杜绝同 tick 多帧漏帧竞态。若目标便携机未安装 Python，引擎会自动降级跳过 Python 节点而不阻断硬件测量。
2. **硬件无关的 CAN 通道映射（Channel Mapping）与 Vector XL 自动发现**：
   - 画布上放逻辑 **`CAN Channel` 模块**（不直接放硬件盒子），双击可一键映射到：
     - **内置 4 通道 Virtual VN1630**（无需实物即可仿真/负载统计/跨通道短接环回/丢包/延迟/Bus-Off/错误帧注入，`rx_queue` 有 4096 帧上限防内存泄漏）；
     - **真实 Vector VN1630 / Vector XL（`vxlapi64.dll` 完整收发）**：两阶段 DLL 自动发现 —— **Fast Path（<1ms，零递归）**优先覆盖自定义路径（持久化在 `%APPDATA%\CanX\hardware_settings.json`）、上次命中缓存、`CANX_VXLAPI64_PATH`、exe 同级目录、`System32` 以及 **Vector Platform Manager (`VtpDrivers\Common\vxlapi64.dll`)** / Vector XL Driver Library / Vector Hardware Manager 等标准路径；仅 Fast Path 全部失败时才走 **Deep Scan 兜底**（`DirEntry::file_type()` 浅层扫描 `Vector*` 目录）。Windows 绝对路径加载使用 `LOAD_WITH_ALTERED_SEARCH_PATH` 确保同级依赖库正常解析。通道映射窗口内展示真实驱动诊断卡片并支持手动浏览指定 DLL，同时输出 `%APPDATA%\CanX\hardware_probe.log` 便于无控制台便携版排障。支持 Classic CAN (V3) 与 CAN-FD (V4) 双向收发及 **只听模式（Silent Mode）**。
3. **零冲突独立回放总线（Isolated Replay Bus）**：
   - `CAN Bus` 分 `Live` 与 `Replay` 两种模式。`Log Replay` 仅能连接 `Replay` 总线；校验层禁止 `CAN Channel` / `ECU 节点` / `自动化脚本` 接入 `Replay` 总线（`CustomModule` 仅当 CAN 端口勾选 `read_only` 时允许挂接 Replay），彻底杜绝 ID 冲突，同时支持示波器中 **Live 与 Replay 同屏波形对比**。
   - 后端新增 `replay_events` -> `"replays-updated"` 跨窗广播，确保测量 Idle 状态下启动回放或拖动 Seek 时，Trace 与 Scope 均能即时响应刷新。
4. **CANoe 风格 Trace / Scope / DBC 查看器 / 多用例测试套件**：
   - **Trace（`TracePanel.tsx`）**：Chronological 与 Fixed Diff 双模式、左侧可拖拽 **Pass / Stop Filter** 与 **Statistics 统计面板**（周期 Min/Max/Avg/Count & 信号统计，500ms 独立降频）、**行 `React.memo` + 轻量虚拟滚动**（DOM 节点从 ~6805 降至 ~550）、拖拽 ghost 使用 DOM `transform` 零表格重渲染、滚轮离顶自动暂停/回顶自动恢复/拖拽临时冻结松手恢复。后端 `TraceBuffer` 采用反向尾扫 + $O(1)$ `bus_counts` + 零分配 ASCII 匹配 + 16,384 条目上限。
   - **Scope（`ScopePanel.tsx`）**：分轨独立/同屏叠加、只增不减单调 Y 轴、Step/Linear 波形、双游标 C1/C2、通配符 DBC 搜索、**Canvas 尺寸复用（不重复分配 GPU Texture）+ 独立透明 Hover Overlay Canvas（鼠标划过主波形 0 次重绘）**、后端 `ScopeBuffer` 使用 $O(\log N)$ 二分时间窗口查找。
   - **DBC 查看器（`DbcViewerPanel.tsx`）**：独立窗口浏览总线已加载 `.dbc` 的完整报文列表、信号位布局图、属性、值表与收发节点。
   - **多用例自动化测试模块（`TestModulePanel.tsx`）**：支持 `TestSuite` / `TestGroup` / `TestCase` 树形发现（后端按目录 `.py` `mtime+size` 指纹缓存，秒开）、勾选子集执行、`stop_on_fail`、暂停/恢复/停止、实时 Test Observer 步骤流、HTML/JSON 测试报告导出。
5. **自定义空模组（Custom Module）与模组间互联**：
   - 目录式空模组（`modules/<id>/{module.yaml, panel.json, logic.py, ui/index.html}`），支持多方向多类型端口（`can_bus`/`signal`/`event`/`json`）、模组间点对点多端口实时路由、**可视化 Panel Designer（9 控件 + 导出 HTML）** 与 **自定义 HTML/JS 沙箱（`window.canx` SDK）** 双形态共存。
6. **全局系统变量（SysVars）分组与结构体**：
   - 支持 **分组（Group）** 与嵌套 **结构体（Struct）**、点路径读写（如 `Powertrain::MotorState.rpm`），全模块通用（Python、Scope、Custom Module、MCP、SysVar 窗口），转发带 80ms 尾沿合并节流避免高频写爆多窗口 IPC。
7. **工程管理体系（手动保存模式）**：
   - 顶栏 **「文件 ▾」**：新建工程（4 套模板）、打开工程（文件夹或 `.canx.yaml`）、最近工程持久化（`%APPDATA%\CanX\recent_projects.json`，启动自动恢复）、手动保存（`Ctrl+S` + `*` 脏标）、工程另存为（深拷贝资产/脚本/模组），以及 DBC/Log 原生文件浏览自动导入。
8. **内置多标签 AI 终端 & 完整 MCP 闭环**：
   - 多会话标签页 PTY 终端（`agy` / `claude` / `codex`，已移除 `gemini`），支持左/下/右停靠与独立弹出，CSS `display: none` 折叠保活 + 256KB 历史缓冲。
   - 内置 MCP Server（`http://127.0.0.1:18765/mcp`，自动写 `.mcp.json`）具备全套拓扑与 SysVar CRUD、测量控制、发帧、Trace/Scope/DBC 查询与测试运行工具；MCP 读拓扑复用硬件扫描缓存，不阻塞。
   - **各 CLI Agent 自动加载 MCP 现状**：`claude` 自动发现 `.mcp.json`；`agy` 需配置 `~/.gemini/config/mcp_config.json` 或工作区插件 `.agents/plugins/.../mcp_config.json`；`codex` 需配置 `~/.codex/config.toml` 或启动传 `-c mcp_servers.canx.url="$env:CANX_MCP_URL"`。
9. **暂缓项**：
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

# 2. 打包 Windows x64 免安装便携版 (产出 dist-portable\CanX-Portable-win64.zip, ~5.1 MB)
.\build-portable.ps1

# 3. 前端编译检查（TypeScript + Vite）
Set-Location f:\project_gen2\CanX\apps\desktop; npm run build

# 4. 运行全量 Rust 单元测试 + ABI 校验 + Python/MCP/CustomModule/TestSuite 端到端测试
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
│   │   ├── driver.rs          # CanDriver 统一抽象 trait、VectorXlDiagnostics、HardwareScanResult
│   │   ├── virtual_vn1630.rs  # 4 通道 Virtual VN1630（负载、环回、丢包/延迟/错误帧/Bus-Off、4096 有界队列）
│   │   └── vector_xl.rs       # 完整 vxlapi64.dll 64位 FFI（Fast/Deep 两阶段自动发现、CAN/CAN-FD 收发、Silent 模式、ABI 单测）
│   ├── canx-codec/src/        # dbc.rs (Intel/Motorola/多路复用/值表/详情检查), replay.rs (.asc/.csv)
│   ├── canx-storage/src/      # trace_buffer.rs (反向尾扫/bus_counts/统计/16k上限), scope_buffer.rs (二分窗口/Min-Max 降采样)
│   ├── canx-pybridge/src/     # bridge.rs (stdout/stderr 双消费防死锁、TestSuite 发现与流式事件), stubgen.rs
│   └── canx-mcp/src/lib.rs    # Axum MCP Server（拓扑/SysVar CRUD、测试套件与实时控制）
├── python/
│   ├── canx_sdk/__init__.py   # EcuNode/CustomNode/TestSuite/TestContext、过滤式 wait_for_signal、分组结构体 SysVar
│   └── canx_worker/__main__.py# 独立 Python Worker（16 MiB 行限、绝对 deadline 定时器、多用例测试执行器与 --discover CLI）
├── examples/demo_vehicle/     # 演示工程（Live+Replay 总线、DBC、BMS/MCU、多用例烟雾测试、结构体 sysvars.yaml）
└── apps/desktop/
    ├── src-tauri/src/
    │   ├── engine.rs          # CanxEngine（工程管理、硬件缓存、按需 DBC/Replay 重载、TestSuite 缓存、6项后台/E2E）
    │   ├── lib.rs             # Tauri v2 Commands（全部重活/查询 async 化、6 路带 Lagged 恢复的事件转发、去重广播）
    │   ├── pty.rs             # 多会话 PtyManager（HashMap<session_id> + 256KB 历史缓冲）
    │   └── ide.rs             # VS Code / PyCharm 外部脚本启动器
    └── src/
        ├── App.tsx            # 工业顶栏 + 画布 + 折叠保活多标签终端 + 按窗口模式裁剪的轻量刷新 + 独立窗口路由
        ├── main.tsx / styles.css / api/client.ts / store/useCanxStore.ts
        └── components/
            ├── canvas/TopologyCanvas.tsx   # 横向可调长总线、静态高亮垂直连线（关闭动画边）、Del 删模块、左上未连模块排布
            └── panels/
                ├── TracePanel.tsx          # 虚拟滚动 + 行 memo、Pass/Stop 过滤、Statistics 统计、空闲 0 轮询
                ├── ScopePanel.tsx          # Canvas 尺寸复用 + 独立 Hover Overlay、双游标、空闲 0 轮询、SignalSearchModal
                ├── DbcViewerPanel.tsx      # DBC 报文/信号位图/值表/属性查看器
                ├── TestModulePanel.tsx     # CANoe 风格多用例测试树、Test Observer 与 HTML/JSON 报告导出
                ├── CustomModulePanel.tsx   # 自定义模组独立窗口（运行视图 + Panel Designer + HTML 编辑器 + 接口配置）
                ├── ChannelMappingPanel.tsx # 通道映射 + 懒扫描硬件 + Vector XL 诊断卡片 + 手动指定 DLL + 只听模式
                ├── CanBusPanel.tsx         # Live/Replay 模式、波特率/采样点、DBC 原生浏览导入与查看器入口
                ├── LogReplayPanel.tsx      # 独立回放控制（本地 draft 路径与进度条，松手提交 Seek）
                ├── ProjectDialogs.tsx      # 新建工程（4套模板）与工程另存为模态框
                ├── SysVarPanel.tsx         # 左侧分组树 + 结构体可展开树表与成员字段编辑器
                ├── TerminalPanel.tsx       # 多标签持久化 xterm.js 终端（agy/claude/codex）
                └── LogsPanel.tsx           # 运行日志台
```

---

## 4. 关键踩坑记录与开发约束（务必遵守！）

1. **Tauri v2 Windows 弹窗与阻塞红线**：
   - `open_module_window`（`WebviewWindowBuilder::build()`）、硬件扫描（`scan_hardware_devices` / `list_hardware_devices` / `set_vxlapi_dll_path`）、Trace/Scope 查询及 PTY/IDE 命令**必须是 `async fn`**，防止阻塞同步 IPC 线程或死锁 WebView2。
   - `capabilities/default.json` 中 `"windows": ["*"]` 不可改回 `["main"]`。
2. **React Flow 渲染与 GPU 红线**：
   - 画布所有 `<Handle>`（含 `CanBusRailNode` 与 `CustomModuleFlowNode`）**必须使用 `type="source"`**（`ConnectionMode.Loose` 要求），端口变化调用 `useUpdateNodeInternals(id)`。
   - `TopologyCanvas.tsx` 上游 `useMemo` **绝不可依赖 `rfNodes`**；连线**不可开启 `animated: true`**（CSS `stroke-dashoffset` 会导致 WebView2 持续占 ~19% GPU，最小化仍占 ~17%）。
3. **跨窗口事件与空闲低功耗红线**：
   - `useCanxStore.init()` **禁止调用硬件扫描**（由 `ChannelMappingPanel` 懒触发）；`App.tsx` **禁止加回全局 600ms 轮询**，保持按 `windowMode` + `visibilityState` 裁剪。
   - 所有 `tokio::sync::broadcast` 接收循环**必须显式匹配 `RecvError::Lagged(n)` 并 `continue`**，禁止用 `while let Ok(...)` 防止高频突发导致事件永久中断。
   - `TracePanel` / `ScopePanel` 未连接总线必须保持空态；停测且无已连回放播放时保持 **0 轮询**，依赖 `"replays-updated"` / `"measurement-state"` / `"sysvars-updated"` 触发单次补拉。
4. **Vector XL `vxlapi64.dll` 64 位 ABI 与发现红线**：
   - 仅 `XlChannelConfig` 为 `#[repr(C, packed(1))]`（227 bytes），其余结构体均为标准 `#[repr(C)]`；`XLportHandle` 为 `i32`；V4 CAN-FD `rxQueueSize` 为 2 的幂字节数（≥8192）。已有单测 `test_vector_xl_64bit_abi_exact_sizes_and_offsets` 守护。
   - 保持 Fast Path 短路优先、仅全失败才 Deep Scan，避免在多 CANoe 台架机上遍历 6 万文件卡死 8 秒。
5. **Python Worker 稳定性红线**：
   - `bridge.rs` 中 `SysVarChanged` / `SetSysVar` 须保留 `#[serde(rename = "sysvar_changed")]` / `"set_sysvar"`；`child.stdout` 必须持续异步读取消费；TCP `StreamReader` `limit` 保持 ≥16 MiB。
6. **终端保活约束**：
   - `App.tsx` 隐藏终端必须通过 CSS `display: none` 而非条件卸载，保证多标签 PTY 进程与历史输出不丢失。

---

## 5. 当前状态与下阶段建议 Backlog

### 当前验证与交付状态
- **前端构建**：`npm run build`（`tsc && vite build`）0 错误（2.47s）。
- **后端测试**：`cargo test --workspace` **19/19 全部通过（0 失败，0 warning）**：
  - `canx-codec` (1): DBC 解析与 Intel/Motorola 编解码回环
  - `canx-core` (3): Replay 防冲突、CustomModule 端口校验与路由、SysVar 分组与结构体点路径
  - `canx-hal` (5): Virtual VN1630 环回/Bus-Off 与 4096 队列防泄漏、Vector XL 64-bit 精确 ABI、CAN-FD 位定时与 DLC、DLL 自动发现与路径覆盖
  - `canx-storage` (5): Scope 二分窗口边界/回退重置/时间对齐降采样、Trace 统计周期与信号计算、Trace 反向尾扫/每总线计数/零分配搜索
  - `canx-desktop` (5): Demo 全链路 E2E、CustomModule 脚手架与点对点端口路由 E2E、MCP 拓扑与分组结构体 SysVar E2E、工程创建/手动保存/另存为/打开 E2E、多用例 TestSuite 发现/子集/stop_on_fail/报告 E2E
- **Python 专项验证**：同 tick 多帧突发 `wait_for_signal` 0 漏帧/0 waiter 泄漏、50ms deadline 定时器实测 19.51 Hz、130KB 单行 TCP JSON 正常通信。
- **最新便携包**：`dist-portable/CanX-Portable-win64.zip`（**5.11 MB**，内含 `CanX.exe` **16.05 MB** + `python/` + `examples/demo_vehicle/`），已包含全部 P0/P1/P2 优化与 VN1630 驱动修复。
- **Git 同步**：已推送至 `origin/dev`（最新功能 commit `f49de0e` + 本文档更新）。

### 建议下一阶段推进方向（按优先级）
1. **台架机 VN1630A 性能与实车复测**：验证最新便携包在台架机上的启动/开窗耗时（目标 `<2s`）、运行态 CPU/GPU（目标 CPU `~10%` / GPU `~1%`）、停测空转（目标 `~0%`），以及 VN1630A 实车 Classic CAN / CAN-FD 长时间收发与总线负载率统计。
2. **`agy` / `codex` 零配置自动加载 MCP**：启动/切工程时同步生成 `.agents/plugins/canx-mcp/{plugin.json, mcp_config.json}`，并在 `TerminalPanel.tsx` 为 `codex` 快捷启动自动附加 `-c mcp_servers.canx.url="$env:CANX_MCP_URL"`。
3. **更多 CAN 硬件驱动扩展**：基于 `CanDriver` trait 扩展 PCAN (`PCANBasic.dll`)、周立功 ZLG (`zlgcan.dll`)、Kvaser、同星等驱动。
4. **规模与进阶能力**：Trace `max_entries` 生效/可配、`.blf` 二进制日志读写；TestModule step 增量事件推送（避免 5000 step 全量克隆）与 Test Observer / DBC Viewer 虚拟化；示波器触发捕获（Trigger）与 PNG/CSV 导出。
5. **后续阶段**：CDD / ODX + ISO-TP + UDS 诊断解析引擎。
