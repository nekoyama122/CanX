use canx_core::IdeSettings;
use std::path::Path;
use std::process::Command;

/// Launch an external IDE (VS Code, PyCharm, or custom command) to edit a Python ECU/Test script.
pub fn open_script_in_ide(
    project_root: &Path,
    script_path: &str,
    settings: &IdeSettings,
) -> Result<String, String> {
    let full_path = {
        let p = Path::new(script_path);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            project_root.join(p)
        }
    };

    if !full_path.exists() {
        // Ensure parent directory exists and create starter file if missing
        if let Some(parent) = full_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let is_rhai = full_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("rhai"))
            .unwrap_or(false);
        let template = if is_rhai {
            let node_name = full_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("ecu_rt_node");
            crate::rt_engine::default_ecu_node_rhai(node_name)
        } else {
            "# CanX Python Script\nfrom canx_sdk import Context, EcuNode, on_start\n".to_string()
        };
        let _ = std::fs::write(&full_path, template);
    }

    let full_str = full_path.to_string_lossy().to_string();
    let ws_str = project_root.to_string_lossy().to_string();

    match settings.preferred_ide.to_ascii_lowercase().as_str() {
        "pycharm" => {
            #[cfg(target_os = "windows")]
            {
                let res = Command::new("cmd")
                    .args(["/C", "start", "", "pycharm64.exe", &ws_str, &full_str])
                    .spawn();
                if res.is_ok() {
                    return Ok(format!("Opened {} in PyCharm", full_str));
                }
                Command::new("cmd")
                    .args(["/C", "start", "", "pycharm", &ws_str, &full_str])
                    .spawn()
                    .map_err(|e| format!("Failed to launch PyCharm: {}", e))?;
            }
            #[cfg(not(target_os = "windows"))]
            {
                Command::new("pycharm")
                    .args([&ws_str, &full_str])
                    .spawn()
                    .map_err(|e| format!("Failed to launch PyCharm: {}", e))?;
            }
            Ok(format!("Opened {} in PyCharm", full_str))
        }
        "custom" => {
            let template = settings
                .custom_command
                .as_deref()
                .unwrap_or("code \"{workspace}\" \"{file}\"");
            let cmd_line = template
                .replace("{workspace}", &ws_str)
                .replace("{file}", &full_str);
            #[cfg(target_os = "windows")]
            Command::new("cmd")
                .args(["/C", &cmd_line])
                .spawn()
                .map_err(|e| format!("Custom IDE command failed: {}", e))?;
            #[cfg(not(target_os = "windows"))]
            Command::new("sh")
                .args(["-c", &cmd_line])
                .spawn()
                .map_err(|e| format!("Custom IDE command failed: {}", e))?;
            Ok(format!("Executed custom IDE command for {}", full_str))
        }
        _ => {
            // Default: VS Code
            #[cfg(target_os = "windows")]
            Command::new("cmd")
                .args(["/C", "code", &ws_str, "-g", &full_str])
                .spawn()
                .map_err(|e| format!("Failed to launch VS Code (`code`): {}", e))?;
            #[cfg(not(target_os = "windows"))]
            Command::new("code")
                .args([&ws_str, "-g", &full_str])
                .spawn()
                .map_err(|e| format!("Failed to launch VS Code: {}", e))?;
            Ok(format!("Opened {} in VS Code", full_str))
        }
    }
}
