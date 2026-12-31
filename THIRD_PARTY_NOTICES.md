# Third-Party Notices & Compliance Information

This document lists the direct open-source dependencies used by **CanX**, notes on dynamic interoperability with user-installed proprietary drivers, and third-party trademark disclaimers.

---

## 1. Dynamic-Driver & Proprietary Asset Non-Redistribution Notice

CanX does **not** bundle, embed, or redistribute any proprietary third-party binaries, driver libraries, or SDK headers (including, without limitation, Vector `vxlapi64.dll` or ECU vendor Seed&Key DLLs).

- **Vector XL Hardware Interop**: When configured by the user, CanX dynamically loads `vxlapi64.dll` from an installation already present on the user's host system via Windows dynamic library loading (`libloading`).
- **XCP Seed&Key Interop**: When configured by the user for XCP security access, CanX dynamically invokes user-supplied Seed&Key DLLs on the user's host system.
- Users are responsible for ensuring they hold appropriate licenses for any proprietary drivers, DLLs, or hardware interfaces installed on their own machines.

---

## 2. Rust Workspace Direct Dependencies (`Cargo.toml` / `Cargo.lock`)

| Crate | Version | License (SPDX) | Usage |
| --- | --- | --- | --- |
| `anyhow` | 1.0.105 | `MIT OR Apache-2.0` | Application error context handling |
| `axum` | 0.8.9 | `MIT` | Built-in local MCP HTTP server |
| `chrono` | 0.4.46 | `MIT OR Apache-2.0` | Timestamps and ASCII/MDF4 formatting |
| `crossbeam-channel` | 0.5.17 | `MIT OR Apache-2.0` | Real-time lock-free message channels |
| `libloading` | 0.8.9 / 0.9.1 | `ISC` | Dynamic loading of user-installed DLLs |
| `parking_lot` | 0.12.5 | `MIT OR Apache-2.0` | Synchronization primitives |
| `portable-pty` | 0.8.1 | `MIT` | Embedded multi-tab PTY terminal |
| `rhai` | 1.28.0 | `MIT OR Apache-2.0` | Embedded real-time ECU scripting |
| `serde` | 1.0.230 | `MIT OR Apache-2.0` | Serialization framework |
| `serde_json` | 1.0.157 | `MIT OR Apache-2.0` | JSON IPC and MCP payloads |
| `serde_yaml` | 0.9.34 | `MIT OR Apache-2.0` | `.canx.yaml` / `sysvars.yaml` / `module.yaml` serialization |
| `tauri` | 2.13.1 | `Apache-2.0 OR MIT` | Desktop application runtime |
| `tauri-build` | 2.8.1 | `Apache-2.0 OR MIT` | Tauri build script support |
| `tauri-plugin-dialog` | 2.9.0 | `Apache-2.0 OR MIT` | Native OS file/folder dialogs |
| `thiserror` | 1.0.69 / 2.0.21 | `MIT OR Apache-2.0` | Structured library error enums |
| `tokio` | 1.54.2 | `MIT` | Async runtime and TCP/process orchestration |
| `tower-http` | 0.6.11 | `MIT` | HTTP middleware (CORS) for MCP server |
| `tracing` | 0.1.45 | `MIT` | Structured runtime diagnostics |
| `tracing-subscriber` | 0.3.24 | `MIT` | Diagnostic log subscriber |
| `uuid` | 1.29.3 | `Apache-2.0 OR MIT` | Unique request/run identifiers |

*(Transitive Rust crate dependencies are resolved via `Cargo.lock` under their respective permissive open-source licenses.)*

---

## 3. Desktop Frontend Direct Dependencies (`apps/desktop/package.json`)

| Package | Version | License (SPDX) | Usage |
| --- | --- | --- | --- |
| `@tauri-apps/api` | 2.13.0 | `Apache-2.0 OR MIT` | Tauri IPC & window APIs |
| `@tauri-apps/cli` | 2.13.1 | `Apache-2.0 OR MIT` | Desktop build CLI (devDependency) |
| `@tauri-apps/plugin-dialog` | 2.9.0 | `MIT OR Apache-2.0` | Native file dialog JS bindings |
| `@types/react` | 19.3.4 | `MIT` | React TypeScript definitions (devDependency) |
| `@types/react-dom` | 19.3.0 | `MIT` | React DOM TypeScript definitions (devDependency) |
| `@vitejs/plugin-react` | 4.7.0 | `MIT` | Vite React transform plugin (devDependency) |
| `@xyflow/react` | 12.12.1 | `MIT` | Visual bus topology canvas |
| `@xterm/addon-fit` | 0.10.0 | `MIT` | Terminal auto-resize addon |
| `@xterm/xterm` | 5.5.0 | `MIT` | Embedded terminal emulator UI |
| `lucide-react` | 0.474.0 | `ISC` | UI icon set |
| `react` | 19.3.1 | `MIT` | Frontend UI framework |
| `react-dom` | 19.3.1 | `MIT` | React DOM renderer |
| `typescript` | 5.9.3 | `Apache-2.0` | Static type checker (devDependency) |
| `vite` | 6.4.6 | `MIT` | Frontend bundler (devDependency) |
| `zustand` | 5.1.0 | `MIT` | Frontend state store |

---

## 4. Python SDK & Worker (`python/canx_sdk`, `python/canx_worker`)

The CanX Python SDK (`canx_sdk`) and Worker (`canx_worker`) use **only the Python 3.10+ Standard Library** (licensed under the **Python Software Foundation License (PSF-2.0)**) and have zero external PyPI runtime dependencies.

---

## 5. Third-Party Trademark Disclaimer

> **商标声明 / Trademark Notice**：本文中提及的 Vector、VN1630、CANoe、CANdb++、CANape、CAPL 等名称均为 Vector Informatik GmbH 或其各自所有者的注册商标。CanX 与上述商标所有者无任何隶属、合作或背书关系；文中及代码中的相关名称仅用于客观说明文件格式（如 `.dbc`、`.asc`、`.mdf`）与第三方物理硬件驱动（如用户自行安装的 `vxlapi64.dll`）的兼容性。
