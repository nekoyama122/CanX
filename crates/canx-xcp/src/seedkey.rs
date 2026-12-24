use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SeedKeyError {
    #[error("DLL file not found: {0}")]
    NotFound(String),
    #[error("Failed to inspect PE header: {0}")]
    InvalidPe(String),
    #[error("Unsupported DLL architecture: 0x{0:04X}")]
    UnsupportedArch(u16),
    #[error("Failed to load Seed&Key DLL: {0}")]
    LoadFailed(String),
    #[error("Seed&Key function call failed: {0}")]
    ComputeFailed(String),
    #[error("32-bit Seed&Key bridge unavailable: {0}")]
    BridgeUnavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DllArch {
    X64,
    X86,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedKeyDllInfo {
    pub path: String,
    pub arch: DllArch,
    pub export_symbol: String,
    pub available_privileges: Option<u8>,
    pub valid: bool,
    pub error: Option<String>,
}

/// Detect PE architecture (x64 vs x86) directly from the DLL file header.
pub fn detect_pe_arch(path: &Path) -> Result<DllArch, SeedKeyError> {
    if !path.exists() {
        return Err(SeedKeyError::NotFound(path.display().to_string()));
    }
    let bytes = std::fs::read(path).map_err(|e| SeedKeyError::InvalidPe(e.to_string()))?;
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Err(SeedKeyError::InvalidPe("Missing MZ DOS header".to_string()));
    }
    let pe_off = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if pe_off + 6 > bytes.len() || &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err(SeedKeyError::InvalidPe("Missing PE signature".to_string()));
    }
    let machine = u16::from_le_bytes([bytes[pe_off + 4], bytes[pe_off + 5]]);
    match machine {
        0x8664 => Ok(DllArch::X64),
        0x014C => Ok(DllArch::X86),
        other => Err(SeedKeyError::UnsupportedArch(other)),
    }
}

pub fn inspect_seed_key_dll(path: impl AsRef<Path>) -> SeedKeyDllInfo {
    let p = path.as_ref();
    let path_str = p.to_string_lossy().to_string();
    let arch = match detect_pe_arch(p) {
        Ok(a) => a,
        Err(e) => {
            return SeedKeyDllInfo {
                path: path_str,
                arch: DllArch::X64,
                export_symbol: String::new(),
                available_privileges: None,
                valid: false,
                error: Some(e.to_string()),
            };
        }
    };

    match arch {
        DllArch::X64 => inspect_x64(p),
        DllArch::X86 => inspect_x86(p),
    }
}

pub fn compute_key_from_seed(
    dll_path: impl AsRef<Path>,
    resource: u8,
    seed: &[u8],
) -> Result<Vec<u8>, SeedKeyError> {
    let p = dll_path.as_ref();
    match detect_pe_arch(p)? {
        DllArch::X64 => compute_x64(p, resource, seed),
        DllArch::X86 => compute_x86(p, resource, seed),
    }
}

#[cfg(target_os = "windows")]
fn load_x64_library(path: &Path) -> Result<libloading::Library, SeedKeyError> {
    use libloading::os::windows::{Library as WinLib, LOAD_WITH_ALTERED_SEARCH_PATH};
    unsafe {
        WinLib::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH)
            .or_else(|_| WinLib::new(path))
            .map(libloading::Library::from)
            .map_err(|e| SeedKeyError::LoadFailed(e.to_string()))
    }
}

#[cfg(not(target_os = "windows"))]
fn load_x64_library(path: &Path) -> Result<libloading::Library, SeedKeyError> {
    unsafe { libloading::Library::new(path).map_err(|e| SeedKeyError::LoadFailed(e.to_string())) }
}

type FnComputeKey = unsafe extern "C" fn(u8, u8, *const u8, *mut u8, *mut u8) -> u32;
type FnGetPriv = unsafe extern "C" fn(*mut u8) -> u32;

fn inspect_x64(path: &Path) -> SeedKeyDllInfo {
    let path_str = path.to_string_lossy().to_string();
    let lib = match load_x64_library(path) {
        Ok(l) => l,
        Err(e) => {
            return SeedKeyDllInfo {
                path: path_str,
                arch: DllArch::X64,
                export_symbol: String::new(),
                available_privileges: None,
                valid: false,
                error: Some(e.to_string()),
            };
        }
    };

    let mut found_sym = None;
    for sym in ["XCP_ComputeKeyFromSeed", "ComputeKeyFromSeed"] {
        let cname = format!("{}\0", sym);
        if unsafe { lib.get::<FnComputeKey>(cname.as_bytes()) }.is_ok() {
            found_sym = Some(sym.to_string());
            break;
        }
    }

    let mut priv_val = None;
    for sym in ["XCP_GetAvailablePrivileges", "GetAvailablePrivileges"] {
        let cname = format!("{}\0", sym);
        if let Ok(f) = unsafe { lib.get::<FnGetPriv>(cname.as_bytes()) } {
            let mut p: u8 = 0;
            if unsafe { f(&mut p) } == 0 {
                priv_val = Some(p);
                break;
            }
        }
    }

    match found_sym {
        Some(sym) => SeedKeyDllInfo {
            path: path_str,
            arch: DllArch::X64,
            export_symbol: sym,
            available_privileges: priv_val,
            valid: true,
            error: None,
        },
        None => SeedKeyDllInfo {
            path: path_str,
            arch: DllArch::X64,
            export_symbol: String::new(),
            available_privileges: priv_val,
            valid: false,
            error: Some("Missing XCP_ComputeKeyFromSeed / ComputeKeyFromSeed export".to_string()),
        },
    }
}

fn compute_x64(path: &Path, resource: u8, seed: &[u8]) -> Result<Vec<u8>, SeedKeyError> {
    let lib = load_x64_library(path)?;
    let mut key_buf = [0u8; 256];
    let mut key_len: u8 = 255;

    for sym in ["XCP_ComputeKeyFromSeed", "ComputeKeyFromSeed"] {
        let cname = format!("{}\0", sym);
        if let Ok(func) = unsafe { lib.get::<FnComputeKey>(cname.as_bytes()) } {
            let rc = unsafe {
                func(
                    resource,
                    seed.len().min(255) as u8,
                    seed.as_ptr(),
                    &mut key_len,
                    key_buf.as_mut_ptr(),
                )
            };
            if rc != 0 {
                return Err(SeedKeyError::ComputeFailed(format!(
                    "{} returned status code {}",
                    sym, rc
                )));
            }
            return Ok(key_buf[..key_len as usize].to_vec());
        }
    }
    Err(SeedKeyError::ComputeFailed(
        "Export XCP_ComputeKeyFromSeed not found".to_string(),
    ))
}

#[cfg(has_embedded_seedkey_x86)]
const EMBEDDED_X86_BRIDGE: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/canx-seedkey-x86.exe"));

#[cfg(not(has_embedded_seedkey_x86))]
const EMBEDDED_X86_BRIDGE: &[u8] = &[];

fn ensure_x86_bridge_exe() -> Result<PathBuf, SeedKeyError> {
    // 1. Check alongside current executable first
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let side = dir.join("canx-seedkey-x86.exe");
            if side.exists() && side.metadata().map(|m| m.len() > 1024).unwrap_or(false) {
                return Ok(side);
            }
        }
    }

    // 2. Unpack embedded x86 bridge into %APPDATA%\CanX\bin\canx-seedkey-x86.exe
    if !EMBEDDED_X86_BRIDGE.is_empty() {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("CanX")
            .join("bin");
        std::fs::create_dir_all(&base)
            .map_err(|e| SeedKeyError::BridgeUnavailable(e.to_string()))?;
        let target = base.join("canx-seedkey-x86.exe");
        let needs_write = match std::fs::metadata(&target) {
            Ok(m) => m.len() as usize != EMBEDDED_X86_BRIDGE.len(),
            Err(_) => true,
        };
        if needs_write {
            std::fs::write(&target, EMBEDDED_X86_BRIDGE)
                .map_err(|e| SeedKeyError::BridgeUnavailable(e.to_string()))?;
        }
        return Ok(target);
    }

    Err(SeedKeyError::BridgeUnavailable(
        "canx-seedkey-x86.exe helper not bundled in this build".to_string(),
    ))
}

fn inspect_x86(path: &Path) -> SeedKeyDllInfo {
    let path_str = path.to_string_lossy().to_string();
    let bridge = match ensure_x86_bridge_exe() {
        Ok(b) => b,
        Err(e) => {
            return SeedKeyDllInfo {
                path: path_str,
                arch: DllArch::X86,
                export_symbol: String::new(),
                available_privileges: None,
                valid: false,
                error: Some(e.to_string()),
            };
        }
    };

    let output = run_hidden_command(&bridge, &["--inspect", &path_str]);
    match output {
        Ok(stdout) => {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
                let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                let sym = val
                    .get("symbol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let privs = val
                    .get("privileges")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u8);
                let err = val
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                SeedKeyDllInfo {
                    path: path_str,
                    arch: DllArch::X86,
                    export_symbol: sym,
                    available_privileges: privs,
                    valid: ok,
                    error: err,
                }
            } else {
                SeedKeyDllInfo {
                    path: path_str,
                    arch: DllArch::X86,
                    export_symbol: String::new(),
                    available_privileges: None,
                    valid: false,
                    error: Some(format!("Invalid x86 bridge response: {}", stdout.trim())),
                }
            }
        }
        Err(e) => SeedKeyDllInfo {
            path: path_str,
            arch: DllArch::X86,
            export_symbol: String::new(),
            available_privileges: None,
            valid: false,
            error: Some(e.to_string()),
        },
    }
}

fn compute_x86(path: &Path, resource: u8, seed: &[u8]) -> Result<Vec<u8>, SeedKeyError> {
    let bridge = ensure_x86_bridge_exe()?;
    let seed_hex: String = seed.iter().map(|b| format!("{:02X}", b)).collect();
    let res_str = resource.to_string();
    let path_str = path.to_string_lossy().to_string();
    let stdout = run_hidden_command(&bridge, &["--compute", &path_str, &res_str, &seed_hex])?;
    let val: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|e| SeedKeyError::ComputeFailed(format!("Invalid x86 bridge JSON: {}", e)))?;
    if !val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let msg = val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown x86 bridge error");
        return Err(SeedKeyError::ComputeFailed(msg.to_string()));
    }
    let key_hex = val
        .get("key_hex")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut out = Vec::with_capacity(key_hex.len() / 2);
    let bytes = key_hex.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        if i + 1 < bytes.len() {
            let hi = (bytes[i] as char).to_digit(16).unwrap_or(0);
            let lo = (bytes[i + 1] as char).to_digit(16).unwrap_or(0);
            out.push(((hi << 4) | lo) as u8);
        }
    }
    Ok(out)
}

fn run_hidden_command(exe: &Path, args: &[&str]) -> Result<String, SeedKeyError> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| SeedKeyError::BridgeUnavailable(e.to_string()))?;
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pe_header_arch_detection_x64_and_x86() {
        let dir = std::env::temp_dir().join("canx_pe_arch_test");
        std::fs::create_dir_all(&dir).unwrap();

        let make_fake_pe = |machine: u16| -> Vec<u8> {
            let mut buf = vec![0u8; 0x90];
            buf[0..2].copy_from_slice(b"MZ");
            buf[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            buf[0x80..0x84].copy_from_slice(b"PE\0\0");
            buf[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
            buf
        };

        let p64 = dir.join("fake64.dll");
        let p32 = dir.join("fake32.dll");
        std::fs::write(&p64, make_fake_pe(0x8664)).unwrap();
        std::fs::write(&p32, make_fake_pe(0x014C)).unwrap();

        assert_eq!(detect_pe_arch(&p64).unwrap(), DllArch::X64);
        assert_eq!(detect_pe_arch(&p32).unwrap(), DllArch::X86);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(has_embedded_seedkey_x86)]
    #[test]
    fn test_embedded_x86_bridge_is_valid_pe32() {
        let exe = ensure_x86_bridge_exe().unwrap();
        assert!(exe.exists());
        assert_eq!(detect_pe_arch(&exe).unwrap(), DllArch::X86);
    }
}
