use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HexError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid HEX/SREC format at line {line}: {reason}")]
    Parse { line: usize, reason: String },
    #[error("Address range 0x{addr:08X}..+0x{len:X} not found in HEX image")]
    AddressNotFound { addr: u32, len: usize },
}

/// Sparse contiguous-segment memory image loaded from Intel HEX (.hex/.ihex) or Motorola S-Record (.s19/.srec/.mot).
#[derive(Debug, Clone, Default)]
pub struct HexImage {
    /// Sorted map of `segment_start_address -> contiguous bytes`. Adjacent segments are merged automatically.
    segments: BTreeMap<u32, Vec<u8>>,
    pub source_path: String,
    pub total_bytes: usize,
}

impl HexImage {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_file(path: impl AsRef<Path>) -> Result<Self, HexError> {
        let p = path.as_ref();
        let file = File::open(p)?;
        let reader = BufReader::new(file);
        let mut lines = Vec::new();
        for l in reader.lines() {
            lines.push(l?);
        }
        let first_non_empty = lines
            .iter()
            .map(|s| s.trim())
            .find(|s| !s.is_empty())
            .unwrap_or("");

        let mut img = if first_non_empty.starts_with(':') {
            Self::parse_intel_hex_lines(&lines)?
        } else if first_non_empty.starts_with('S') || first_non_empty.starts_with('s') {
            Self::parse_srec_lines(&lines)?
        } else {
            return Err(HexError::Parse {
                line: 1,
                reason: "Unrecognized file header (expected Intel HEX ':' or Motorola S-Record 'S')".to_string(),
            });
        };
        img.source_path = p.to_string_lossy().to_string();
        Ok(img)
    }

    pub fn parse_intel_hex_str(text: &str) -> Result<Self, HexError> {
        let lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        Self::parse_intel_hex_lines(&lines)
    }

    fn parse_intel_hex_lines(lines: &[String]) -> Result<Self, HexError> {
        let mut img = HexImage::new();
        let mut upper_addr: u32 = 0;

        for (idx, raw) in lines.iter().enumerate() {
            let line_no = idx + 1;
            let s = raw.trim();
            if s.is_empty() {
                continue;
            }
            let Some(body) = s.strip_prefix(':') else {
                continue;
            };
            if body.len() < 10 || body.len() % 2 != 0 {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: "Invalid Intel HEX record length".to_string(),
                });
            }
            let bytes = decode_hex_bytes(body).ok_or_else(|| HexError::Parse {
                line: line_no,
                reason: "Invalid hex characters".to_string(),
            })?;
            let count = bytes[0] as usize;
            if bytes.len() != count + 5 {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: format!("Byte count mismatch: header={}, actual={}", count, bytes.len() - 5),
                });
            }
            let checksum: u8 = bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
            if checksum != 0 {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: "Intel HEX checksum mismatch".to_string(),
                });
            }
            let offset = u16::from_be_bytes([bytes[1], bytes[2]]) as u32;
            let rec_type = bytes[3];
            let payload = &bytes[4..4 + count];

            match rec_type {
                0x00 => {
                    let addr = upper_addr.wrapping_add(offset);
                    img.insert_bytes(addr, payload);
                }
                0x01 => break, // EOF
                0x02 if count == 2 => {
                    let seg = u16::from_be_bytes([payload[0], payload[1]]) as u32;
                    upper_addr = seg << 4;
                }
                0x04 if count == 2 => {
                    let ext = u16::from_be_bytes([payload[0], payload[1]]) as u32;
                    upper_addr = ext << 16;
                }
                0x03 | 0x05 => {
                    // Start segment/linear address — informational only
                }
                _ => {}
            }
        }
        img.recompute_total_bytes();
        Ok(img)
    }

    pub fn parse_srec_str(text: &str) -> Result<Self, HexError> {
        let lines: Vec<String> = text.lines().map(|s| s.to_string()).collect();
        Self::parse_srec_lines(&lines)
    }

    fn parse_srec_lines(lines: &[String]) -> Result<Self, HexError> {
        let mut img = HexImage::new();
        for (idx, raw) in lines.iter().enumerate() {
            let line_no = idx + 1;
            let s = raw.trim();
            if s.is_empty() || (!s.starts_with('S') && !s.starts_with('s')) {
                continue;
            }
            if s.len() < 10 {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: "S-Record line too short".to_string(),
                });
            }
            let rec_type = s.as_bytes()[1] as char;
            let bytes = decode_hex_bytes(&s[2..]).ok_or_else(|| HexError::Parse {
                line: line_no,
                reason: "Invalid hex characters in S-Record".to_string(),
            })?;
            if bytes.is_empty() {
                continue;
            }
            let count = bytes[0] as usize;
            if bytes.len() != count + 1 {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: "S-Record byte count mismatch".to_string(),
                });
            }
            let sum: u8 = bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
            if sum != 0xFF {
                return Err(HexError::Parse {
                    line: line_no,
                    reason: "S-Record checksum mismatch".to_string(),
                });
            }
            let addr_bytes = match rec_type {
                '1' => 2,
                '2' => 3,
                '3' => 4,
                '0' | '5' | '6' | '7' | '8' | '9' => continue,
                _ => continue,
            };
            if bytes.len() < 1 + addr_bytes + 1 {
                continue;
            }
            let mut addr: u32 = 0;
            for b in &bytes[1..1 + addr_bytes] {
                addr = (addr << 8) | (*b as u32);
            }
            let payload = &bytes[1 + addr_bytes..bytes.len() - 1];
            img.insert_bytes(addr, payload);
        }
        img.recompute_total_bytes();
        Ok(img)
    }

    pub fn insert_bytes(&mut self, addr: u32, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let end = addr.saturating_add(data.len() as u32);

        // Fast path: extend preceding contiguous segment
        let prev_key = self
            .segments
            .range(..=addr)
            .next_back()
            .map(|(&k, v)| (k, k.saturating_add(v.len() as u32)));

        if let Some((pk, pend)) = prev_key {
            if pend == addr {
                if let Some(seg) = self.segments.get_mut(&pk) {
                    seg.extend_from_slice(data);
                }
                self.merge_following(pk);
                self.recompute_total_bytes();
                return;
            }
            if pend > addr {
                // Overlaps existing segment: overwrite / extend
                if let Some(seg) = self.segments.get_mut(&pk) {
                    let rel = (addr - pk) as usize;
                    let needed = rel + data.len();
                    if needed > seg.len() {
                        seg.resize(needed, 0);
                    }
                    seg[rel..rel + data.len()].copy_from_slice(data);
                }
                self.merge_following(pk);
                self.recompute_total_bytes();
                return;
            }
        }

        // Insert new segment and merge any overlapped/adjacent following segments
        self.segments.insert(addr, data.to_vec());
        let _ = end;
        self.merge_following(addr);
        self.recompute_total_bytes();
    }

    fn merge_following(&mut self, key: u32) {
        loop {
            let cur_end = match self.segments.get(&key) {
                Some(v) => key.saturating_add(v.len() as u32),
                None => return,
            };
            let next_key = self
                .segments
                .range((std::ops::Bound::Excluded(key), std::ops::Bound::Unbounded))
                .next()
                .map(|(&nk, _)| nk);

            let Some(nk) = next_key else { break };
            if nk > cur_end {
                break;
            }
            if let Some(next_data) = self.segments.remove(&nk) {
                if let Some(cur) = self.segments.get_mut(&key) {
                    let overlap = (cur_end - nk) as usize;
                    if overlap < next_data.len() {
                        cur.extend_from_slice(&next_data[overlap..]);
                    }
                }
            }
        }
    }

    fn recompute_total_bytes(&mut self) {
        self.total_bytes = self.segments.values().map(|v| v.len()).sum();
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn segment_ranges(&self) -> Vec<(u32, usize)> {
        self.segments.iter().map(|(&k, v)| (k, v.len())).collect()
    }

    /// Read `len` contiguous bytes starting at `addr` (returns None if any byte is missing).
    pub fn read_bytes(&self, addr: u32, len: usize) -> Option<Vec<u8>> {
        if len == 0 {
            return Some(Vec::new());
        }
        let (&seg_start, seg_data) = self.segments.range(..=addr).next_back()?;
        let offset = (addr - seg_start) as usize;
        if offset + len <= seg_data.len() {
            Some(seg_data[offset..offset + len].to_vec())
        } else {
            None
        }
    }

    /// Overwrite or insert bytes at `addr`.
    pub fn write_bytes(&mut self, addr: u32, data: &[u8]) {
        self.insert_bytes(addr, data);
    }

    /// Export the image to standard Intel HEX (32-bit extended linear address records + 16-byte data lines).
    pub fn write_intel_hex(&self, path: impl AsRef<Path>) -> Result<(), HexError> {
        let file = File::create(path)?;
        let mut w = BufWriter::new(file);
        let mut current_upper: Option<u16> = None;

        for (&seg_start, seg_data) in &self.segments {
            let mut offset = 0usize;
            while offset < seg_data.len() {
                let addr = seg_start.wrapping_add(offset as u32);
                let upper = (addr >> 16) as u16;
                let lower = (addr & 0xFFFF) as u16;
                if current_upper != Some(upper) {
                    write_ihex_record(&mut w, 0x0000, 0x04, &upper.to_be_bytes())?;
                    current_upper = Some(upper);
                }
                let max_before_wrap = (0x10000u32 - lower as u32) as usize;
                let chunk_len = (seg_data.len() - offset).min(16).min(max_before_wrap);
                write_ihex_record(&mut w, lower, 0x00, &seg_data[offset..offset + chunk_len])?;
                offset += chunk_len;
            }
        }
        write_ihex_record(&mut w, 0x0000, 0x01, &[])?;
        w.flush()?;
        Ok(())
    }

    /// Compute standard XCP CRC-16-CCITT (or ADD_11 / ADD_22 / ADD_44) over a range in the image.
    pub fn xcp_checksum_add_44(&self, addr: u32, len: usize) -> Option<u32> {
        let bytes = self.read_bytes(addr, len)?;
        let mut sum: u32 = 0;
        for chunk in bytes.chunks(4) {
            let mut arr = [0u8; 4];
            arr[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_le_bytes(arr));
        }
        Some(sum)
    }

    pub fn xcp_checksum_crc16_ccitt(&self, addr: u32, len: usize) -> Option<u32> {
        let bytes = self.read_bytes(addr, len)?;
        let mut crc: u16 = 0xFFFF;
        for b in bytes {
            crc ^= (b as u16) << 8;
            for _ in 0..8 {
                if (crc & 0x8000) != 0 {
                    crc = (crc << 1) ^ 0x1021;
                } else {
                    crc <<= 1;
                }
            }
        }
        Some(crc as u32)
    }
}

fn write_ihex_record<W: Write>(
    w: &mut W,
    addr: u16,
    rec_type: u8,
    data: &[u8],
) -> Result<(), HexError> {
    let count = data.len() as u8;
    let [ah, al] = addr.to_be_bytes();
    let mut sum = count
        .wrapping_add(ah)
        .wrapping_add(al)
        .wrapping_add(rec_type);
    for &b in data {
        sum = sum.wrapping_add(b);
    }
    let checksum = (!sum).wrapping_add(1);
    write!(w, ":{:02X}{:04X}{:02X}", count, addr, rec_type)?;
    for &b in data {
        write!(w, "{:02X}", b)?;
    }
    writeln!(w, "{:02X}", checksum)?;
    Ok(())
}

fn decode_hex_bytes(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let b = s.as_bytes();
    for i in (0..b.len()).step_by(2) {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_intel_hex_roundtrip_and_modify() {
        let mut img = HexImage::new();
        img.write_bytes(0x8002_0000, &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        img.write_bytes(0x8002_0006, &[0x77, 0x88]);
        assert_eq!(img.segment_ranges(), vec![(0x8002_0000, 8)]);
        assert_eq!(
            img.read_bytes(0x8002_0002, 4).unwrap(),
            vec![0x33, 0x44, 0x55, 0x66]
        );

        let tmp = std::env::temp_dir().join("canx_hex_roundtrip_test.hex");
        img.write_intel_hex(&tmp).unwrap();

        let reloaded = HexImage::load_file(&tmp).unwrap();
        assert_eq!(
            reloaded.read_bytes(0x8002_0000, 8).unwrap(),
            vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_motorola_srec_parse() {
        // S3 record: len=09 (4 addr + 4 data + 1 cksum), addr=0x80010000, data=DE AD BE EF
        // sum = 09 + 80 + 01 + 00 + 00 + DE + AD + BE + EF = 0x3C2 -> ~0xC2 = 0x3D
        let srec = "S00600004844521B\nS30980010000DEADBEEF3D\nS70500000000FA\n";
        let img = HexImage::parse_srec_str(srec).unwrap();
        assert_eq!(
            img.read_bytes(0x8001_0000, 4).unwrap(),
            vec![0xDE, 0xAD, 0xBE, 0xEF]
        );
    }
}
