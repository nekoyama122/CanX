use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbcError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Parse error on line {line}: {msg}")]
    Parse { line: usize, msg: String },
    #[error("Message not found: {0}")]
    MessageNotFound(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByteOrder {
    /// `@1` in DBC (Little Endian)
    Intel,
    /// `@0` in DBC (Big Endian, sawtooth bit numbering)
    Motorola,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiplexerMode {
    Plain,
    Multiplexor,
    Multiplexed(u64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbcSignal {
    pub name: String,
    pub start_bit: u16,
    pub length: u16,
    pub byte_order: ByteOrder,
    pub is_signed: bool,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    pub unit: String,
    pub multiplexer: MultiplexerMode,
    pub receivers: Vec<String>,
    pub value_table: HashMap<i64, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbcMessage {
    pub id: u32,
    pub is_extended: bool,
    pub name: String,
    pub dlc: u8,
    pub transmitter: String,
    pub is_fd: bool,
    pub cycle_time_ms: Option<u32>,
    pub signals: Vec<DbcSignal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedSignal {
    pub name: String,
    pub raw_value: i64,
    pub physical_value: f64,
    pub unit: String,
    pub value_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedMessage {
    pub message_name: String,
    pub id: u32,
    pub signals: Vec<DecodedSignal>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DbcDatabase {
    pub source_path: String,
    pub nodes: Vec<String>,
    pub messages_by_id: HashMap<u32, DbcMessage>,
    pub id_by_name: HashMap<String, u32>,
}

impl DbcDatabase {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, DbcError> {
        let content = std::fs::read_to_string(path.as_ref())?;
        let mut db = Self::parse(&content)?;
        db.source_path = path.as_ref().to_string_lossy().to_string();
        Ok(db)
    }

    pub fn merge_from(&mut self, other: DbcDatabase) {
        for n in other.nodes {
            if !self.nodes.contains(&n) {
                self.nodes.push(n);
            }
        }
        for (id, msg) in other.messages_by_id {
            self.id_by_name.insert(msg.name.clone(), id);
            self.messages_by_id.insert(id, msg);
        }
    }

    pub fn parse(input: &str) -> Result<Self, DbcError> {
        let mut db = DbcDatabase::default();
        let mut current_msg_id: Option<u32> = None;

        for (idx, raw_line) in input.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }

            if let Some(rest) = line.strip_prefix("BU_:") {
                db.nodes = rest.split_whitespace().map(|s| s.to_string()).collect();
                current_msg_id = None;
                continue;
            }

            if let Some(rest) = line.strip_prefix("BO_ ") {
                if let Some(msg) = parse_bo_line(rest) {
                    let id = msg.id;
                    db.id_by_name.insert(msg.name.clone(), id);
                    db.messages_by_id.insert(id, msg);
                    current_msg_id = Some(id);
                } else {
                    return Err(DbcError::Parse {
                        line: idx + 1,
                        msg: format!("Invalid BO_ line: {}", line),
                    });
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("SG_ ") {
                if let Some(msg_id) = current_msg_id {
                    if let Some(sig) = parse_sg_line(rest) {
                        if let Some(msg) = db.messages_by_id.get_mut(&msg_id) {
                            msg.signals.push(sig);
                        }
                    }
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("VAL_ ") {
                parse_val_line(rest, &mut db);
                continue;
            }

            if let Some(rest) = line.strip_prefix("BA_ ") {
                parse_ba_line(rest, &mut db);
                continue;
            }
        }

        Ok(db)
    }

    pub fn decode_frame(&self, id: u32, data: &[u8]) -> Option<DecodedMessage> {
        let msg = self.messages_by_id.get(&id)?;

        // Check if there is a multiplexor signal
        let mux_val: Option<u64> = msg
            .signals
            .iter()
            .find(|s| s.multiplexer == MultiplexerMode::Multiplexor)
            .map(|s| extract_raw_bits(data, s.start_bit, s.length, s.byte_order));

        let mut decoded = Vec::with_capacity(msg.signals.len());
        for sig in &msg.signals {
            match sig.multiplexer {
                MultiplexerMode::Multiplexed(expected) => {
                    if mux_val != Some(expected) {
                        continue;
                    }
                }
                _ => {}
            }
            let raw_u = extract_raw_bits(data, sig.start_bit, sig.length, sig.byte_order);
            let raw_i = if sig.is_signed && sig.length > 0 && sig.length < 64 {
                let sign_bit = 1u64 << (sig.length - 1);
                if (raw_u & sign_bit) != 0 {
                    let mask = !((1u64 << sig.length) - 1);
                    (raw_u | mask) as i64
                } else {
                    raw_u as i64
                }
            } else {
                raw_u as i64
            };
            let physical = (raw_i as f64) * sig.factor + sig.offset;
            let value_label = sig.value_table.get(&raw_i).cloned();

            decoded.push(DecodedSignal {
                name: sig.name.clone(),
                raw_value: raw_i,
                physical_value: physical,
                unit: sig.unit.clone(),
                value_label,
            });
        }

        Some(DecodedMessage {
            message_name: msg.name.clone(),
            id: msg.id,
            signals: decoded,
        })
    }

    pub fn encode_frame(
        &self,
        msg_name_or_id: &str,
        signals: &HashMap<String, f64>,
    ) -> Result<(u32, bool, bool, Vec<u8>), DbcError> {
        let msg = if let Some(id) = self.id_by_name.get(msg_name_or_id) {
            self.messages_by_id.get(id)
        } else if let Ok(id) = parse_can_id(msg_name_or_id) {
            self.messages_by_id.get(&id)
        } else {
            None
        }
        .ok_or_else(|| DbcError::MessageNotFound(msg_name_or_id.to_string()))?;

        let mut data = vec![0u8; msg.dlc as usize];
        for sig in &msg.signals {
            if let Some(&phys) = signals.get(&sig.name) {
                let raw_f = if sig.factor != 0.0 {
                    ((phys - sig.offset) / sig.factor).round()
                } else {
                    0.0
                };
                let raw_u = if sig.is_signed {
                    (raw_f as i64) as u64
                } else {
                    (raw_f.max(0.0)) as u64
                };
                insert_raw_bits(&mut data, sig.start_bit, sig.length, sig.byte_order, raw_u);
            }
        }

        Ok((msg.id, msg.is_extended, msg.is_fd, data))
    }

    pub fn messages_sorted(&self) -> Vec<&DbcMessage> {
        let mut list: Vec<&DbcMessage> = self.messages_by_id.values().collect();
        list.sort_by_key(|m| m.id);
        list
    }
}

fn parse_can_id(s: &str) -> Result<u32, std::num::ParseIntError> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16)
    } else {
        trimmed.parse::<u32>()
    }
}

fn parse_bo_line(rest: &str) -> Option<DbcMessage> {
    // Format: <ID> <Name>: <DLC> <Transmitter>
    let mut parts = rest.split_whitespace();
    let raw_id: u32 = parts.next()?.parse().ok()?;
    let name_colon = parts.next()?;
    let name = name_colon.trim_end_matches(':').to_string();
    let dlc: u8 = parts.next()?.parse().ok()?;
    let transmitter = parts.next().unwrap_or("Vector__XXX").to_string();

    let is_extended = (raw_id & 0x8000_0000) != 0;
    let id = raw_id & 0x1FFF_FFFF;

    Some(DbcMessage {
        id,
        is_extended,
        name,
        dlc,
        transmitter,
        is_fd: dlc > 8,
        cycle_time_ms: None,
        signals: Vec::new(),
    })
}

fn parse_sg_line(rest: &str) -> Option<DbcSignal> {
    // Format: <Name> [M|m<N>] : <start>|<len>@<order><sign> (<factor>,<offset>) [<min>|<max>] "<unit>" <receivers>
    let colon_pos = rest.find(':')?;
    let left = rest[..colon_pos].trim();
    let right = rest[colon_pos + 1..].trim();

    let mut left_parts = left.split_whitespace();
    let name = left_parts.next()?.to_string();
    let multiplexer = match left_parts.next() {
        Some("M") => MultiplexerMode::Multiplexor,
        Some(m) if m.starts_with('m') => m[1..]
            .parse::<u64>()
            .map(MultiplexerMode::Multiplexed)
            .unwrap_or(MultiplexerMode::Plain),
        _ => MultiplexerMode::Plain,
    };

    // Parse bit spec: start|len@order+or-
    let mut tokens = right.split_whitespace();
    let bit_spec = tokens.next()?;
    let at_pos = bit_spec.find('@')?;
    let pipe_pos = bit_spec.find('|')?;
    let start_bit: u16 = bit_spec[..pipe_pos].parse().ok()?;
    let length: u16 = bit_spec[pipe_pos + 1..at_pos].parse().ok()?;
    let order_sign = &bit_spec[at_pos + 1..];
    let byte_order = if order_sign.starts_with('1') {
        ByteOrder::Intel
    } else {
        ByteOrder::Motorola
    };
    let is_signed = order_sign.ends_with('-');

    // Parse (factor,offset)
    let scale_spec = tokens.next()?;
    let scale_inner = scale_spec.trim_start_matches('(').trim_end_matches(')');
    let (factor_s, offset_s) = scale_inner.split_once(',')?;
    let factor: f64 = factor_s.parse().ok()?;
    let offset: f64 = offset_s.parse().ok()?;

    // Parse [min|max]
    let range_spec = tokens.next()?;
    let range_inner = range_spec.trim_start_matches('[').trim_end_matches(']');
    let (min_s, max_s) = range_inner.split_once('|')?;
    let min: f64 = min_s.parse().unwrap_or(0.0);
    let max: f64 = max_s.parse().unwrap_or(0.0);

    // Parse "unit" and receivers from remainder of `right`
    let after_range_idx = right.find(']')? + 1;
    let tail = right[after_range_idx..].trim();
    let (unit, receivers_str) = if let Some(q1) = tail.find('"') {
        if let Some(q2) = tail[q1 + 1..].find('"') {
            let u = tail[q1 + 1..q1 + 1 + q2].to_string();
            let r = tail[q1 + 1 + q2 + 1..].trim();
            (u, r)
        } else {
            (String::new(), tail)
        }
    } else {
        (String::new(), tail)
    };

    let receivers = receivers_str
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    Some(DbcSignal {
        name,
        start_bit,
        length,
        byte_order,
        is_signed,
        factor,
        offset,
        min,
        max,
        unit,
        multiplexer,
        receivers,
        value_table: HashMap::new(),
    })
}

fn parse_val_line(rest: &str, db: &mut DbcDatabase) {
    // VAL_ <msg_id> <sig_name> <val1> "<label1>" <val2> "<label2>" ... ;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let mut parts = trimmed.splitn(3, char::is_whitespace);
    let Some(raw_id_s) = parts.next() else { return };
    let Some(sig_name) = parts.next() else { return };
    let Some(pairs_s) = parts.next() else { return };

    let Ok(raw_id) = raw_id_s.parse::<u32>() else { return };
    let id = raw_id & 0x1FFF_FFFF;

    let Some(msg) = db.messages_by_id.get_mut(&id) else { return };
    let Some(sig) = msg.signals.iter_mut().find(|s| s.name == sig_name) else { return };

    let mut cursor = pairs_s.trim();
    while !cursor.is_empty() {
        let Some(sp) = cursor.find(char::is_whitespace) else { break };
        let val_s = &cursor[..sp];
        let Ok(val) = val_s.parse::<i64>() else { break };
        cursor = cursor[sp..].trim_start();
        if !cursor.starts_with('"') {
            break;
        }
        cursor = &cursor[1..];
        let Some(end_q) = cursor.find('"') else { break };
        let label = cursor[..end_q].to_string();
        sig.value_table.insert(val, label);
        cursor = cursor[end_q + 1..].trim_start();
    }
}

fn parse_ba_line(rest: &str, db: &mut DbcDatabase) {
    // BA_ "GenMsgCycleTime" BO_ <id> <ms>;
    // BA_ "VFrameFormat" BO_ <id> <val>;  (14 or 15 indicates CAN FD)
    let trimmed = rest.trim().trim_end_matches(';').trim();
    if let Some(after) = trimmed.strip_prefix("\"GenMsgCycleTime\" BO_ ") {
        let mut p = after.split_whitespace();
        if let (Some(id_s), Some(ms_s)) = (p.next(), p.next()) {
            if let (Ok(raw_id), Ok(ms)) = (id_s.parse::<u32>(), ms_s.parse::<u32>()) {
                if let Some(msg) = db.messages_by_id.get_mut(&(raw_id & 0x1FFF_FFFF)) {
                    msg.cycle_time_ms = Some(ms);
                }
            }
        }
    } else if let Some(after) = trimmed.strip_prefix("\"VFrameFormat\" BO_ ") {
        let mut p = after.split_whitespace();
        if let (Some(id_s), Some(v_s)) = (p.next(), p.next()) {
            if let (Ok(raw_id), Ok(v)) = (id_s.parse::<u32>(), v_s.parse::<u32>()) {
                if v == 14 || v == 15 {
                    if let Some(msg) = db.messages_by_id.get_mut(&(raw_id & 0x1FFF_FFFF)) {
                        msg.is_fd = true;
                    }
                }
            }
        }
    }
}

/// Extract raw unsigned bits from CAN payload supporting both Intel (@1) and Motorola (@0) bit orders.
pub fn extract_raw_bits(data: &[u8], start_bit: u16, length: u16, order: ByteOrder) -> u64 {
    if length == 0 || length > 64 {
        return 0;
    }
    let mut val: u64 = 0;
    match order {
        ByteOrder::Intel => {
            for i in 0..length {
                let bit_idx = (start_bit + i) as usize;
                let byte_idx = bit_idx / 8;
                let bit_in_byte = bit_idx % 8;
                if byte_idx < data.len() && ((data[byte_idx] >> bit_in_byte) & 1) != 0 {
                    val |= 1u64 << i;
                }
            }
        }
        ByteOrder::Motorola => {
            // In DBC Motorola format, start_bit is the MSB.
            // Stepping from MSB toward LSB: within a byte bit decreases (7..0),
            // then moves to next byte's bit 7.
            let mut byte_idx = (start_bit / 8) as usize;
            let mut bit_in_byte = (start_bit % 8) as i32;
            for _ in 0..length {
                val <<= 1;
                if byte_idx < data.len() && ((data[byte_idx] >> bit_in_byte) & 1) != 0 {
                    val |= 1;
                }
                bit_in_byte -= 1;
                if bit_in_byte < 0 {
                    bit_in_byte = 7;
                    byte_idx += 1;
                }
            }
        }
    }
    val
}

/// Insert raw unsigned bits into CAN payload supporting both Intel (@1) and Motorola (@0) bit orders.
pub fn insert_raw_bits(data: &mut [u8], start_bit: u16, length: u16, order: ByteOrder, raw: u64) {
    if length == 0 || length > 64 {
        return;
    }
    match order {
        ByteOrder::Intel => {
            for i in 0..length {
                let bit_idx = (start_bit + i) as usize;
                let byte_idx = bit_idx / 8;
                let bit_in_byte = bit_idx % 8;
                if byte_idx < data.len() {
                    if ((raw >> i) & 1) != 0 {
                        data[byte_idx] |= 1u8 << bit_in_byte;
                    } else {
                        data[byte_idx] &= !(1u8 << bit_in_byte);
                    }
                }
            }
        }
        ByteOrder::Motorola => {
            let mut byte_idx = (start_bit / 8) as usize;
            let mut bit_in_byte = (start_bit % 8) as i32;
            for i in 0..length {
                let shift = length - 1 - i;
                if byte_idx < data.len() {
                    if ((raw >> shift) & 1) != 0 {
                        data[byte_idx] |= 1u8 << bit_in_byte;
                    } else {
                        data[byte_idx] &= !(1u8 << bit_in_byte);
                    }
                }
                bit_in_byte -= 1;
                if bit_in_byte < 0 {
                    bit_in_byte = 7;
                    byte_idx += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DBC: &str = r#"
VERSION ""
BU_: BMS VCU MCU

BO_ 256 BMS_Status: 8 BMS
 SG_ PackSOC : 0|10@1+ (0.1,0) [0|100] "%" VCU
 SG_ PackCurrent : 23|16@0- (0.1,-500) [-500|500] "A" VCU
 SG_ FaultLevel : 32|2@1+ (1,0) [0|3] "" VCU

VAL_ 256 FaultLevel 0 "NoFault" 1 "Warning" 2 "Critical" 3 "Emergency" ;
BA_ "GenMsgCycleTime" BO_ 256 20;
"#;

    #[test]
    fn test_dbc_parse_encode_decode_roundtrip() {
        let db = DbcDatabase::parse(SAMPLE_DBC).expect("parse dbc");
        let msg = db.messages_by_id.get(&256).expect("msg 256");
        assert_eq!(msg.name, "BMS_Status");
        assert_eq!(msg.cycle_time_ms, Some(20));

        let mut vals = HashMap::new();
        vals.insert("PackSOC".to_string(), 82.5);
        vals.insert("PackCurrent".to_string(), -125.4);
        vals.insert("FaultLevel".to_string(), 2.0);

        let (id, ext, fd, data) = db.encode_frame("BMS_Status", &vals).expect("encode");
        assert_eq!(id, 256);
        assert!(!ext);
        assert!(!fd);

        let decoded = db.decode_frame(id, &data).expect("decode");
        let soc = decoded.signals.iter().find(|s| s.name == "PackSOC").unwrap();
        let cur = decoded.signals.iter().find(|s| s.name == "PackCurrent").unwrap();
        let flt = decoded.signals.iter().find(|s| s.name == "FaultLevel").unwrap();

        assert!((soc.physical_value - 82.5).abs() < 0.01);
        assert!((cur.physical_value - (-125.4)).abs() < 0.2);
        assert_eq!(flt.value_label.as_deref(), Some("Critical"));
    }
}
