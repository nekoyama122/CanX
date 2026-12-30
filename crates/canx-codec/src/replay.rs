use canx_core::{CanFrame, FrameDirection};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LogError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Unsupported log format: {0}")]
    UnsupportedFormat(String),
}

#[derive(Debug, Clone)]
pub struct LogRecording {
    pub path: String,
    pub frames: Vec<CanFrame>,
    pub duration_us: u64,
}

impl LogRecording {
    /// Load either `.asc` (Vector CANoe ASCII log) or `.csv` log file.
    pub fn load_file(path: impl AsRef<Path>, bus_id: &str) -> Result<Self, LogError> {
        let p = path.as_ref();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let frames = match ext.as_str() {
            "asc" => parse_asc_file(p, bus_id)?,
            "csv" => parse_csv_file(p, bus_id)?,
            other => return Err(LogError::UnsupportedFormat(other.to_string())),
        };

        let duration_us = frames.last().map(|f| f.timestamp_us).unwrap_or(0);
        Ok(Self {
            path: p.to_string_lossy().to_string(),
            frames,
            duration_us,
        })
    }

    /// Export frames to Vector-compatible `.asc` format.
    pub fn write_asc(path: impl AsRef<Path>, frames: &[CanFrame]) -> Result<(), LogError> {
        let file = File::create(path)?;
        let mut w = BufWriter::new(file);
        writeln!(w, "date {}", chrono::Local::now().format("%a %b %e %H:%M:%S %Y"))?;
        writeln!(w, "base hex  timestamps absolute")?;
        writeln!(w, "internal events logged")?;
        writeln!(w, "Begin Triggerblock")?;

        for f in frames {
            let ts_sec = (f.timestamp_us as f64) / 1_000_000.0;
            if f.is_error {
                writeln!(w, "{:11.6} {:<2} ErrorFrame", ts_sec, f.channel.max(1))?;
                continue;
            }
            let dir = match f.direction {
                FrameDirection::Tx => "Tx",
                _ => "Rx",
            };
            let id_str = if f.is_extended {
                format!("{:X}x", f.id)
            } else {
                format!("{:X}", f.id)
            };
            let hex_bytes: Vec<String> = f.data.iter().map(|b| format!("{:02X}", b)).collect();
            if f.is_fd {
                writeln!(
                    w,
                    "{:11.6} CANFD {:<2} {:<2} {:<10} {:<1} {:<1} {:<2} {:<2} {}",
                    ts_sec,
                    f.channel.max(1),
                    dir,
                    id_str,
                    if f.brs { 1 } else { 0 },
                    if f.esi { 1 } else { 0 },
                    f.dlc,
                    f.data.len(),
                    hex_bytes.join(" ")
                )?;
            } else {
                writeln!(
                    w,
                    "{:11.6} {:<2} {:<10} {:<2} d {} {}",
                    ts_sec,
                    f.channel.max(1),
                    id_str,
                    dir,
                    f.data.len(),
                    hex_bytes.join(" ")
                )?;
            }
        }
        writeln!(w, "End TriggerBlock")?;
        w.flush()?;
        Ok(())
    }
}

fn parse_asc_file(path: &Path, bus_id: &str) -> Result<Vec<CanFrame>, LogError> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut frames = Vec::new();
    let mut base_ts_us: Option<u64> = None;

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("date ")
            || trimmed.starts_with("base ")
            || trimmed.starts_with("internal ")
            || trimmed.starts_with("Begin ")
            || trimmed.starts_with("End ")
            || trimmed.starts_with("//")
        {
            continue;
        }

        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let Ok(ts_sec) = parts[0].parse::<f64>() else {
            continue;
        };
        let raw_ts_us = (ts_sec * 1_000_000.0).max(0.0) as u64;
        let first_ts = *base_ts_us.get_or_insert(raw_ts_us);
        let rel_ts_us = raw_ts_us.saturating_sub(first_ts);

        // Classic CAN or CAN-FD ErrorFrame lines:
        // e.g. `<ts> <ch> ErrorFrame` or `<ts> CANFD <ch> ... ErrorFrame ...`
        if parts[2].eq_ignore_ascii_case("ErrorFrame")
            || (parts[1].eq_ignore_ascii_case("CANFD")
                && parts[2..].iter().any(|p| p.eq_ignore_ascii_case("ErrorFrame")))
        {
            let is_fd = parts[1].eq_ignore_ascii_case("CANFD");
            let channel = if is_fd {
                parts.get(2).and_then(|s| s.parse::<u8>().ok()).unwrap_or(1)
            } else {
                parts[1].parse::<u8>().unwrap_or(1)
            };
            frames.push(CanFrame {
                timestamp_us: rel_ts_us,
                hw_timestamp_ns: None,
                bus_id: bus_id.to_string(),
                channel,
                id: 0,
                is_extended: false,
                is_fd,
                brs: false,
                esi: false,
                is_rtr: false,
                is_error: true,
                dlc: 0,
                data: Vec::new(),
                direction: FrameDirection::Replay,
                source: "log_replay".to_string(),
            });
            continue;
        }

        if parts.len() < 6 {
            continue;
        }

        // CANFD format: <ts> CANFD <ch> <dir> <id> <brs> <esi> <dlc> <len> <bytes...>
        if parts[1].eq_ignore_ascii_case("CANFD") && parts.len() >= 9 {
            let channel = parts[2].parse::<u8>().unwrap_or(1);
            let (id, is_extended) = parse_asc_id(parts[4]);
            let brs = parts[5] == "1";
            let esi = parts[6] == "1";
            let data_len = parts[8].parse::<usize>().unwrap_or(0);
            let mut data = Vec::with_capacity(data_len);
            for b in parts.iter().skip(9).take(data_len) {
                if let Ok(byte) = u8::from_str_radix(b, 16) {
                    data.push(byte);
                }
            }
            frames.push(CanFrame {
                timestamp_us: rel_ts_us,
                hw_timestamp_ns: None,
                bus_id: bus_id.to_string(),
                channel,
                id,
                is_extended,
                is_fd: true,
                brs,
                esi,
                is_rtr: false,
                is_error: false,
                dlc: data.len() as u8,
                data,
                direction: FrameDirection::Replay,
                source: "log_replay".to_string(),
            });
            continue;
        }

        // Standard CAN format: <ts> <ch> <id> <dir> d <dlc> <bytes...>
        let Ok(channel) = parts[1].parse::<u8>() else {
            continue;
        };
        let (id, is_extended) = parse_asc_id(parts[2]);
        if parts[4] != "d" && parts[4] != "D" {
            continue;
        }
        let dlc = parts[5].parse::<usize>().unwrap_or(0);
        let mut data = Vec::with_capacity(dlc);
        for b in parts.iter().skip(6).take(dlc) {
            if let Ok(byte) = u8::from_str_radix(b, 16) {
                data.push(byte);
            }
        }

        frames.push(CanFrame {
            timestamp_us: rel_ts_us,
            hw_timestamp_ns: None,
            bus_id: bus_id.to_string(),
            channel,
            id,
            is_extended,
            is_fd: false,
            brs: false,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: data.len() as u8,
            data,
            direction: FrameDirection::Replay,
            source: "log_replay".to_string(),
        });
    }

    frames.sort_by_key(|f| f.timestamp_us);
    Ok(frames)
}

fn parse_asc_id(s: &str) -> (u32, bool) {
    if let Some(stripped) = s.strip_suffix('x').or_else(|| s.strip_suffix('X')) {
        (u32::from_str_radix(stripped, 16).unwrap_or(0), true)
    } else {
        (u32::from_str_radix(s, 16).unwrap_or(0), false)
    }
}

fn parse_csv_file(path: &Path, bus_id: &str) -> Result<Vec<CanFrame>, LogError> {
    // Expected columns: timestamp_sec,channel,id_hex,is_fd,data_hex
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut frames = Vec::new();
    let mut base_ts_us: Option<u64> = None;

    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() || (idx == 0 && trimmed.to_ascii_lowercase().contains("timestamp")) {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(|c| c.trim()).collect();
        if cols.len() < 5 {
            continue;
        }
        let Ok(ts_sec) = cols[0].parse::<f64>() else { continue };
        let raw_ts_us = (ts_sec * 1_000_000.0).max(0.0) as u64;
        let first_ts = *base_ts_us.get_or_insert(raw_ts_us);
        let channel = cols[1].parse::<u8>().unwrap_or(1);
        let id_clean = cols[2].trim_start_matches("0x").trim_start_matches("0X");
        let (id, is_extended) = parse_asc_id(id_clean);
        let is_fd = cols[3] == "1" || cols[3].eq_ignore_ascii_case("true");
        let data: Vec<u8> = cols[4]
            .split_whitespace()
            .filter_map(|b| u8::from_str_radix(b, 16).ok())
            .collect();

        frames.push(CanFrame {
            timestamp_us: raw_ts_us.saturating_sub(first_ts),
            hw_timestamp_ns: None,
            bus_id: bus_id.to_string(),
            channel,
            id,
            is_extended,
            is_fd,
            brs: is_fd,
            esi: false,
            is_rtr: false,
            is_error: false,
            dlc: data.len() as u8,
            data,
            direction: FrameDirection::Replay,
            source: "log_replay".to_string(),
        });
    }

    frames.sort_by_key(|f| f.timestamp_us);
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_asc_error_frame_parse_and_write_roundtrip() {
        let dir = std::env::temp_dir().join("canx_replay_err_test");
        std::fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("input.asc");
        let dst_path = dir.join("output.asc");

        let asc_content = "\
date Mon Jan  1 00:00:00 2026
base hex  timestamps absolute
Begin Triggerblock
   0.100000 1  120        Rx d 4 01 02 03 04
   0.250000 2  ErrorFrame
   0.350000 CANFD 1 Rx ErrorFrame 0 0
   0.500000 CANFD 1 Rx 200 1 0 8 8 11 22 33 44 55 66 77 88
End TriggerBlock
";
        std::fs::write(&src_path, asc_content).unwrap();

        let rec = LogRecording::load_file(&src_path, "bus_rep").unwrap();
        assert_eq!(rec.frames.len(), 4);

        assert!(!rec.frames[0].is_error);
        assert_eq!(rec.frames[0].id, 0x120);

        assert!(rec.frames[1].is_error);
        assert_eq!(rec.frames[1].channel, 2);
        assert_eq!(rec.frames[1].direction, FrameDirection::Replay);
        assert_eq!(rec.frames[1].timestamp_us, 150_000);

        assert!(rec.frames[2].is_error);
        assert!(rec.frames[2].is_fd);
        assert_eq!(rec.frames[2].channel, 1);
        assert_eq!(rec.frames[2].direction, FrameDirection::Replay);

        assert!(!rec.frames[3].is_error);
        assert!(rec.frames[3].is_fd);
        assert_eq!(rec.frames[3].id, 0x200);

        LogRecording::write_asc(&dst_path, &rec.frames).unwrap();
        let written = std::fs::read_to_string(&dst_path).unwrap();
        assert!(written.contains("ErrorFrame"));

        let rec2 = LogRecording::load_file(&dst_path, "bus_rep").unwrap();
        assert_eq!(rec2.frames.len(), 4);
        assert!(!rec2.frames[0].is_error);
        assert!(rec2.frames[1].is_error);
        assert_eq!(rec2.frames[1].channel, 2);
        assert!(rec2.frames[2].is_error);
        assert_eq!(rec2.frames[2].channel, 1);
        assert!(!rec2.frames[3].is_error);
        assert_eq!(rec2.frames[3].id, 0x200);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
