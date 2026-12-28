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
        let needs_write =
            std::fs::read(&target).ok().as_deref() != Some(EMBEDDED_X86_BRIDGE);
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
    let clamped_seed = &seed[..seed.len().min(255)];
    let seed_hex: String = clamped_seed.iter().map(|b| format!("{:02X}", b)).collect();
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

    #[cfg(all(target_os = "windows", has_embedded_seedkey_x86))]
    mod x86_etas_regression_tests {
        use super::*;

        struct TempDirGuard(PathBuf);

        impl TempDirGuard {
            fn new(prefix: &str) -> Self {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let dir = std::env::temp_dir()
                    .join(format!("{}_{}_{}", prefix, std::process::id(), nanos));
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }

            fn path(&self) -> &Path {
                &self.0
            }
        }

        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn newest_subdir(dir: &Path) -> Option<PathBuf> {
            let mut subs: Vec<PathBuf> = std::fs::read_dir(dir)
                .ok()?
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subs.sort();
            subs.pop()
        }

        fn find_msvc_x86() -> Option<(PathBuf, PathBuf, PathBuf)> {
            let roots = [
                r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC",
                r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\MSVC",
                r"C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Tools\MSVC",
                r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\MSVC",
                r"C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\MSVC",
            ];
            for r in roots {
                let p = Path::new(r);
                if let Some(ver) = newest_subdir(p) {
                    let cl = ver.join("bin").join("Hostx64").join("x86").join("cl.exe");
                    let inc = ver.join("include");
                    let lib = ver.join("lib").join("x86");
                    if cl.exists() && inc.exists() && lib.exists() {
                        return Some((cl, inc, lib));
                    }
                }
            }
            None
        }

        fn find_windows_sdk_x86() -> Option<(PathBuf, PathBuf, PathBuf, PathBuf, PathBuf)> {
            let sdk_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10");
            let inc_ver = newest_subdir(&sdk_root.join("Include"))?;
            let lib_ver = newest_subdir(&sdk_root.join("Lib"))?;
            let ucrt_inc = inc_ver.join("ucrt");
            let um_inc = inc_ver.join("um");
            let shared_inc = inc_ver.join("shared");
            let ucrt_lib = lib_ver.join("ucrt").join("x86");
            let um_lib = lib_ver.join("um").join("x86");
            if ucrt_inc.exists() && um_inc.exists() && ucrt_lib.exists() && um_lib.exists() {
                Some((ucrt_inc, um_inc, shared_inc, ucrt_lib, um_lib))
            } else {
                None
            }
        }

        fn compile_x86_artifact(src_path: &Path, out_path: &Path, is_dll: bool) {
            let (cl_exe, msvc_inc, msvc_lib_x86) =
                find_msvc_x86().expect("MSVC x86 toolset must be available");
            let (sdk_ucrt_inc, sdk_um_inc, sdk_shared_inc, sdk_ucrt_lib, sdk_um_lib) =
                find_windows_sdk_x86().expect("Windows SDK x86 must be available");

            let include_env = format!(
                "{};{};{};{}",
                msvc_inc.display(),
                sdk_ucrt_inc.display(),
                sdk_um_inc.display(),
                sdk_shared_inc.display()
            );
            let lib_env = format!(
                "{};{};{}",
                msvc_lib_x86.display(),
                sdk_ucrt_lib.display(),
                sdk_um_lib.display()
            );

            let obj_path = out_path.with_extension("obj");
            let mut cmd = std::process::Command::new(&cl_exe);
            cmd.env("INCLUDE", include_env)
                .env("LIB", lib_env)
                .arg("/nologo")
                .arg("/O2")
                .arg("/MT")
                .arg("/W3");
            if is_dll {
                cmd.arg("/LD");
            }
            cmd.arg(format!("/Fo{}", obj_path.display()))
                .arg(format!("/Fe{}", out_path.display()))
                .arg(src_path)
                .arg("/link");
            if is_dll {
                cmd.arg("/DLL");
            } else {
                cmd.arg("/SUBSYSTEM:CONSOLE");
            }
            cmd.arg("kernel32.lib");

            let out = cmd.output().expect("failed to invoke x86 cl.exe");
            assert!(
                out.status.success() && out_path.exists(),
                "x86 compile failed for {}:\nstdout: {}\nstderr: {}",
                src_path.display(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        #[test]
        fn test_x86_etas_seednkey_stdcall_seedlen_1_to_96_and_keylength_zero_negative() {
            let tmp = TempDirGuard::new("canx_etas_x86_seedkey");
            let dll_src = tmp.path().join("etas_seedkey_test.c");
            let dll_path = tmp.path().join("etas_seedkey_test.dll");

            // ETAS SeedNKeyXcp-style 32-bit __stdcall DLL:
            // Exports _XCP_ComputeKeyFromSeed@20 and _XCP_GetAvailablePrivileges@4.
            // Validates *keyLength >= 0x60 and *keyLength >= seedLength on entry, returning 3 if not.
            let etas_c = r#"
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

__declspec(dllexport) DWORD __stdcall XCP_GetAvailablePrivileges(BYTE* available) {
    if (!available) return 3;
    *available = 0x1D;
    return 0;
}

__declspec(dllexport) DWORD __stdcall XCP_ComputeKeyFromSeed(
    BYTE resource,
    BYTE seedLength,
    const BYTE* seed,
    BYTE* keyLength,
    BYTE* key
) {
    if (!seed || !keyLength || !key || seedLength == 0) {
        return 3;
    }
    if (*keyLength < 0x60 || *keyLength < seedLength) {
        return 3;
    }
    if (resource != 1 && resource != 4) {
        return 2;
    }
    BYTE out_len = (resource == 1)
        ? seedLength
        : (BYTE)((seedLength + 4 <= 0x60) ? (seedLength + 4) : 0x60);
    for (BYTE i = 0; i < out_len; ++i) {
        BYTE s = seed[i % seedLength];
        key[i] = (BYTE)(s ^ (BYTE)(resource * 0x11 + i));
    }
    *keyLength = out_len;
    return 0;
}
"#;
            std::fs::write(&dll_src, etas_c).unwrap();
            compile_x86_artifact(&dll_src, &dll_path, true);
            assert_eq!(detect_pe_arch(&dll_path).unwrap(), DllArch::X86);

            // 1. Inspect DLL
            let info = inspect_seed_key_dll(&dll_path);
            assert!(info.valid, "inspect failed: {:?}", info.error);
            assert_eq!(info.arch, DllArch::X86);
            assert_eq!(info.available_privileges, Some(0x1D));

            // 2. Full loop seedlen in 1..=96 for resource = 1 and resource = 4
            for resource in [1u8, 4u8] {
                for seedlen in 1u8..=96u8 {
                    let seed: Vec<u8> = (0..seedlen)
                        .map(|i| i.wrapping_mul(37).wrapping_add(0xA5 ^ resource))
                        .collect();
                    let key = compute_key_from_seed(&dll_path, resource, &seed)
                        .unwrap_or_else(|e| {
                            panic!(
                                "compute_key_from_seed failed for resource={}, seedlen={}: {}",
                                resource, seedlen, e
                            )
                        });
                    let expected_len = if resource == 1 {
                        seedlen as usize
                    } else {
                        (seedlen as usize + 4).min(0x60)
                    };
                    assert_eq!(
                        key.len(),
                        expected_len,
                        "key len mismatch for resource={}, seedlen={}",
                        resource,
                        seedlen
                    );
                    for (i, &b) in key.iter().enumerate() {
                        let expected_byte = seed[i % seedlen as usize]
                            ^ resource.wrapping_mul(0x11).wrapping_add(i as u8);
                        assert_eq!(
                            b, expected_byte,
                            "key byte[{}] mismatch for resource={}, seedlen={}",
                            i, resource, seedlen
                        );
                    }
                }
            }

            // 3. Direct CLI invocation of ensure_x86_bridge_exe()
            let bridge_exe = ensure_x86_bridge_exe().unwrap();
            let cli_out = std::process::Command::new(&bridge_exe)
                .args([
                    "--compute",
                    dll_path.to_str().unwrap(),
                    "1",
                    "11223344",
                ])
                .output()
                .expect("failed to run canx-seedkey-x86.exe");
            assert!(
                cli_out.status.success(),
                "CLI bridge failed: status={:?}, stdout={}",
                cli_out.status,
                String::from_utf8_lossy(&cli_out.stdout)
            );
            let cli_json: serde_json::Value =
                serde_json::from_slice(&cli_out.stdout).expect("valid JSON from CLI bridge");
            assert_eq!(cli_json.get("ok").and_then(|v| v.as_bool()), Some(true));
            let expected_cli_key = format!(
                "{:02X}{:02X}{:02X}{:02X}",
                0x11 ^ 0x11,
                0x22 ^ 0x12,
                0x33 ^ 0x13,
                0x44 ^ 0x14
            );
            assert_eq!(
                cli_json.get("key_hex").and_then(|v| v.as_str()),
                Some(expected_cli_key.as_str())
            );

            // 4. Negative case: keyLength = 0 passed to _XCP_ComputeKeyFromSeed@20 returns 3
            let neg_caller_src = tmp.path().join("neg_caller.c");
            let neg_caller_exe = tmp.path().join("neg_caller.exe");
            let neg_caller_c = r#"
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

typedef DWORD (__stdcall *compute_fn_t)(BYTE, BYTE, const BYTE*, BYTE*, BYTE*);

int main(int argc, char** argv) {
    if (argc < 2) return 100;
    HMODULE mod = LoadLibraryA(argv[1]);
    if (!mod) return 101;
    compute_fn_t fn = (compute_fn_t)GetProcAddress(mod, "_XCP_ComputeKeyFromSeed@20");
    if (!fn) fn = (compute_fn_t)GetProcAddress(mod, "XCP_ComputeKeyFromSeed");
    if (!fn) return 102;
    BYTE seed[4] = { 0x11, 0x22, 0x33, 0x44 };
    BYTE key[256] = { 0 };
    BYTE key_len = 0; // reproduces old (BYTE)256 == 0 bug
    DWORD rc = fn(1, 4, seed, &key_len, key);
    FreeLibrary(mod);
    return (int)rc;
}
"#;
            std::fs::write(&neg_caller_src, neg_caller_c).unwrap();
            compile_x86_artifact(&neg_caller_src, &neg_caller_exe, false);
            let neg_status = std::process::Command::new(&neg_caller_exe)
                .arg(&dll_path)
                .status()
                .expect("failed to run neg_caller.exe");
            assert_eq!(
                neg_status.code(),
                Some(3),
                "expected status 3 when keyLength=0, got {:?}",
                neg_status.code()
            );

            // Also verify compute_key_from_seed surfaces status 3 cleanly when a DLL rejects buffer length
            let reject_src = tmp.path().join("reject_len_dll.c");
            let reject_dll = tmp.path().join("reject_len_dll.dll");
            let reject_c = r#"
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

__declspec(dllexport) DWORD __stdcall XCP_ComputeKeyFromSeed(
    BYTE resource,
    BYTE seedLength,
    const BYTE* seed,
    BYTE* keyLength,
    BYTE* key
) {
    (void)resource;
    (void)seedLength;
    (void)seed;
    (void)keyLength;
    (void)key;
    return 3;
}
"#;
            std::fs::write(&reject_src, reject_c).unwrap();
            compile_x86_artifact(&reject_src, &reject_dll, true);
            let err = compute_key_from_seed(&reject_dll, 1, &[1, 2, 3, 4])
                .expect_err("DLL returning status 3 must fail");
            match err {
                SeedKeyError::ComputeFailed(msg) => {
                    assert!(
                        msg.contains('3'),
                        "expected status 3 in error message, got: {}",
                        msg
                    );
                }
                other => panic!("expected ComputeFailed, got {:?}", other),
            }
        }
    }
}
