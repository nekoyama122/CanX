use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_embedded_seedkey_x86)");
    println!("cargo:rerun-if-changed=seedkey_bridge/canx_seedkey_x86.c");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let out_exe = out_dir.join("canx-seedkey-x86.exe");

    #[cfg(target_os = "windows")]
    {
        if try_build_x86_bridge(&out_dir, &out_exe) {
            println!("cargo:rustc-cfg=has_embedded_seedkey_x86");
        } else {
            // Write empty placeholder so build never fails on environments without x86 MSVC
            let _ = fs::write(&out_exe, b"");
            println!("cargo:warning=Could not compile optional 32-bit Seed&Key bridge (MSVC x86 toolset not found); 64-bit DLLs remain fully supported.");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = fs::write(&out_exe, b"");
    }
}

#[cfg(target_os = "windows")]
fn try_build_x86_bridge(out_dir: &Path, out_exe: &Path) -> bool {
    let Some((cl_exe, msvc_inc, msvc_lib_x86)) = find_msvc_x86() else {
        return false;
    };
    let Some((sdk_ucrt_inc, sdk_um_inc, sdk_shared_inc, sdk_ucrt_lib, sdk_um_lib)) =
        find_windows_sdk_x86()
    else {
        return false;
    };

    let src = PathBuf::from("seedkey_bridge/canx_seedkey_x86.c");
    if !src.exists() {
        return false;
    }

    let obj = out_dir.join("canx_seedkey_x86.obj");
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

    let status = Command::new(&cl_exe)
        .env("INCLUDE", include_env)
        .env("LIB", lib_env)
        .arg("/nologo")
        .arg("/O2")
        .arg("/MT")
        .arg("/W3")
        .arg(format!("/Fo{}", obj.display()))
        .arg(format!("/Fe{}", out_exe.display()))
        .arg(&src)
        .arg("/link")
        .arg("/SUBSYSTEM:CONSOLE")
        .arg("kernel32.lib")
        .output();

    match status {
        Ok(out) if out.status.success() && out_exe.exists() => true,
        Ok(out) => {
            println!(
                "cargo:warning=cl.exe x86 bridge build failed: {}",
                String::from_utf8_lossy(&out.stdout)
            );
            false
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "windows")]
fn newest_subdir(dir: &Path) -> Option<PathBuf> {
    let mut subs: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subs.sort();
    subs.pop()
}

#[cfg(target_os = "windows")]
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

#[cfg(target_os = "windows")]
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
