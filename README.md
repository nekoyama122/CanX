# CanX — AI-Native Automotive CAN / CAN-FD Workbench

**CanX** 是一款面向汽车总线仿真、分析、实时控制与自动化测试的 **AI 原生开源桌面工作台**，基于 **Rust 实时内核 + Tauri v2 + React 19 (TypeScript) + 隔离 Python 运行时** 构建，提供硬件解耦的通道映射、可视化总线拓扑、独立回放隔离、高密度 Trace/示波器、多用例 Python 测试与 MCP 工具接口，并兼容 `.dbc`、`.asc`、`.csv` 等行业标准格式及用户本地已安装的第三方物理硬件驱动。

---

## 核心特性

### 1. 硬件解耦的 CAN 通道映射（Channel Mapping）
- 画布中不直接绑定具体硬件盒子，而是放置硬件无关的逻辑 **`CAN Channel`** 模块。
- 支持一键映射到 **内置 4 通道 CanX Virtual CAN（`CANX-VIRT-0001`，无需实物即可完整仿真/测试，支持总线负载统计、虚拟环回与丢帧/延迟/Bus-Off/错误帧注入）**、**真实 Vector VN1630 / Vector XL（仅在用户本机已安装官方驱动时通过 `vxlapi64.dll` 动态加载实现设备/通道枚举、Classic CAN & CAN-FD 位定时配置、只听模式与完整收发；CanX 本身不打包或分发任何厂商专有 DLL/头文件）**，以及后续扩展的 PCAN / ZLG / Kvaser 硬件——切换硬件无需重连拓扑。

### 2. Simulink 风格可视化拓扑画布
- **可调长度横线 CAN 总线**：拖动总线左右端点自由调整长度，无固定接线点；从模块拖线至总线任意位置自动吸附，生成可沿总线微调的圆点，并保持连线**垂直贴合总线**与圆角正交走线。
- 支持一键 **「自动优化拓扑」**、60fps 平滑拖拽、以及选中连线按 `Delete`/`Backspace` 或右键删除。
- **独立原生窗口**：双击 `Trace`、`Oscilloscope`、`CAN Channel`、`CAN Bus`、`Log Replay`、`Custom Module` 或顶栏「系统变量」「运行日志」均弹出独立操作系统窗口，支持多屏并排监控。

### 3. 零冲突独立回放总线（Isolated Log Replay）
- 加载 `.asc` / `.csv` 历史报文日志时，必须接入专用的 **Isolated Replay Bus（回放总线）**，架构层强校验禁止与 `CAN Channel` / `ECU Node` / `Automation Script` 共用同一条实时总线，彻底杜绝报文 ID 冲突。
- 支持播放/暂停/停止、`0.25x–5x` 变速与时间轴即时拖动；示波器可同时挂载 Live 总线与 Replay 总线进行并排波形对比。

### 4. 工业软件风 Trace 与示波器（Graphics）
- **Trace 报文监控**：高密度工业表格，支持左栏可折叠 **Analysis Filter（Stop Filter / DBC Pass Filter / 仅显示变化事件）**、时间模式与通道页签（`ALL / CAN1 / CAN2`）、报文行内 `[+]` 展开 DBC 信号明细、以及未连接总线严格空显示。
- **Oscilloscope 波形视图**：左表右图分栏布局（左侧信号列表支持可见性勾选、颜色选择与 Y 轴切换；右侧纯白精度坐标绘图区支持阶梯 ZOH/线性切换、滚轮缩放、以及 `C1/C2` 双游标 `Δt` / `1/Δt` / `Δy` 精密测量）。

### 5. 自定义空模组（Custom Module）与模组间互联
- 支持创建目录式空模组（自动生成 `module.yaml`、`panel.json`、`logic.py`、`ui/index.html`），自由定义多方向、多类型自定义端口（`CAN Bus`、`Signal`、`Event`、`JSON`），支持 **自定义模组 ↔ 自定义模组** 点对点多端口直连与实时路由。
- **双 UI 形态并存、自由切换**：
  - **可视化拖拽设计器（Panel Designer）**：内置 9 种工业控件（按钮、开关、滑块、数值输入、数值显示、LED 指示灯、SVG 仪表盘、标签、日志框），支持 8px 网格拖拽/缩放并直接绑定端口、全局 SysVar 或 CAN DBC 信号，可一键导出为 HTML 源码。
  - **自定义 HTML/JS 沙箱**：内置在线编辑器（`Ctrl+S` 热重载）、外部 IDE 打开与完整的 `window.canx` JS Bridge，便于借助 AI Agent 快速生成定制仪表盘、台架控制台或诊断面板。

### 6. Python ECU 仿真、自动化测试与全局变量
- 基于 `canx_sdk`（`@on_start`、`@on_stop`、`@on_timer`、`@on_message`、`@on_sysvar_change`、`@on_port`、`@on_ui_action`）在独立 Python 进程中编写 ECU 节点与自动化测试脚本。
- 双击脚本模块自动唤起 **VS Code** 或 **PyCharm**，并自动生成 `.canx/stubs/` 下的 `.pyi` 类型补全存根（DBC 报文/信号 & 系统变量智能提示）。
- 内置可实时增删改与重置的 **全局系统变量（SysVars）**。

### 7. 内置多标签 AI 终端 & MCP Server
- 支持 **多终端会话标签页**（可随时 `+ 新建` / 独立关闭），支持停靠在右侧（默认）/ 左侧 / 底部 / 弹出独立窗口；折叠隐藏时后台 PTY 进程与历史输出完整保留。
- 快捷启动 `agy`、`claude`、`codex` 等 CLI Agent，自动写入工程根目录 `.mcp.json` 并启动本地 **MCP HTTP Server**（`http://127.0.0.1:18765/mcp`），支持 AI 读取拓扑与 DBC、控制测量与回放、查询 Trace/示波器统计及执行自动化测试（内置 **Real-Hardware Safe Mode** 真车发包安全锁）。

---

## 系统架构

```text
CanX/
├── crates/
│   ├── canx-core/        # 拓扑模型、自定义端口校验、Replay 防冲突规则、CAN/CAN-FD 帧、SysVars
│   ├── canx-hal/         # CanDriver 抽象、4 通道 CanX Virtual CAN、Vector XL (vxlapi64.dll) 动态互操作驱动
│   ├── canx-codec/       # DBC 解析与 Intel/Motorola 编解码、.asc/.csv 日志读写
│   ├── canx-storage/     # Trace 环形缓冲（时序/固定位置差分）与 Scope Min-Max 降采样存储
│   ├── canx-pybridge/    # Rust ↔ Python Worker TCP JSON-Lines 桥接与 .pyi 存根生成器
│   └── canx-mcp/         # Axum JSON-RPC 2.0 MCP Server 与硬件安全锁
├── python/
│   ├── canx_sdk/         # Python ECU / 自动化测试 / 自定义模组 SDK
│   └── canx_worker/      # 隔离运行的 Python 节点宿主进程
├── apps/
│   └── desktop/          # Tauri v2 + React 19 + TypeScript + React Flow + xterm.js 桌面工作台
└── examples/
    └── demo_vehicle/     # 开箱即用的动力总成演示工程（DBC、BMS/MCU 脚本、烟雾测试、.asc 日志）
```

---

## 环境要求（Windows 11）

- **Rust**: 1.85+（带 MSVC C++ Build Tools / Windows SDK）
- **Node.js**: 20+ & npm
- **Python**: 3.10+
- **WebView2 Runtime**（Windows 11 默认内置）

---

## 快速开始

### 1. 安装前端依赖

```powershell
cd apps/desktop
npm install
```

### 2. 启动桌面开发模式（自动加载 `examples/demo_vehicle` 演示工程）

```powershell
# 在仓库根目录执行（推荐）
.\start-canx.ps1

# 或使用 npm 脚本
npm run dev
```

### 3. 运行全量测试与前端构建检查

```powershell
# Rust 单元测试 + Python Worker / 自定义模组互联 E2E 测试
cargo test --workspace

# 前端 TypeScript 检查与 Vite 打包
cd apps/desktop
npm run build
```

---

## 分支管理

- `dev`：日常开发主分支（当前全部功能与最新特性在此迭代）。

---

## 后续路线图（Roadmap）

- [ ] 接入原生文件对话框（新建/打开工程目录、浏览加载 `.dbc` / `.asc` / `.csv` / `.py`）
- [x] 真实 Vector VN1630（`vxlapi64.dll`）完整设备枚举、CAN / CAN-FD 位定时配置、只听模式与双向收发（待实机验证）
- [ ] 扩展更多硬件驱动（PCAN / ZLG / Kvaser）
- [ ] Trace 10 万+ 行虚拟滚动与 `.blf` 二进制日志读写；示波器触发捕获与 PNG/CSV 导出
- [ ] 扩展 MCP 拓扑编辑与故障注入工具
- [ ] CDD / ODX 与 ISO-TP / UDS 诊断引擎支持

---

## 第三方组件与免责声明

- **专有驱动与插件不分发声明**：CanX 不包含、不打包亦不以任何形式再分发任何第三方厂商专有二进制文件或 SDK 头文件（包括但不限于 `vxlapi64.dll` 及各 ECU 厂商 Seed&Key DLL）。相关动态库仅在用户自行合法安装后，由 CanX 在运行时按需动态加载以实现硬件或协议互操作。
- **第三方开源组件**：本项目所直接使用的 Rust Crates、npm 开源包与 Python 运行时依赖清单及对应开源许可协议，请参阅仓库根目录的 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。

> **商标声明 / Trademark Notice**：本文中提及的 Vector、VN1630、CANoe、CANdb++、CANape、CAPL 等名称均为 Vector Informatik GmbH 或其各自所有者的注册商标。CanX 与上述商标所有者无任何隶属、合作或背书关系；文中及代码中的相关名称仅用于客观说明文件格式（如 `.dbc`、`.asc`、`.mdf`）与第三方物理硬件驱动（如用户自行安装的 `vxlapi64.dll`）的兼容性。
