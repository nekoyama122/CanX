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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SignalValueType {
    #[default]
    Unsigned,
    Signed,
    IeeeFloat,
    IeeeDouble,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbcSignal {
    pub name: String,
    pub start_bit: u16,
    pub length: u16,
    pub byte_order: ByteOrder,
    pub is_signed: bool,
    #[serde(default)]
    pub value_type: SignalValueType,
    pub factor: f64,
    pub offset: f64,
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub initial_raw_value: Option<f64>,
    #[serde(default)]
    pub initial_value: f64,
    pub unit: String,
    pub multiplexer: MultiplexerMode,
    #[serde(default)]
    pub signal_group: Option<String>,
    pub receivers: Vec<String>,
    pub value_table: HashMap<i64, String>,
    #[serde(default)]
    pub comment: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbcMessage {
    pub id: u32,
    pub is_extended: bool,
    pub name: String,
    pub dlc: u8,
    pub transmitter: String,
    #[serde(default)]
    pub transmitters: Vec<String>,
    pub is_fd: bool,
    pub cycle_time_ms: Option<u32>,
    #[serde(default)]
    pub send_type: Option<String>,
    #[serde(default)]
    pub comment: String,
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
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub bus_type: Option<String>,
    #[serde(default)]
    pub baudrate: Option<u32>,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub node_comments: HashMap<String, String>,
    pub nodes: Vec<String>,
    pub messages_by_id: HashMap<u32, DbcMessage>,
    pub id_by_name: HashMap<String, u32>,
}

impl DbcDatabase {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, DbcError> {
        let bytes = std::fs::read(path.as_ref())?;
        let content = decode_dbc_bytes(&bytes);
        let mut db = Self::parse(&content)?;
        db.source_path = path.as_ref().to_string_lossy().to_string();
        Ok(db)
    }

    pub fn merge_from(&mut self, other: DbcDatabase) {
        if self.source_path.is_empty() && !other.source_path.is_empty() {
            self.source_path = other.source_path;
        }
        if self.version.is_empty() && !other.version.is_empty() {
            self.version = other.version;
        }
        if self.bus_type.is_none() {
            self.bus_type = other.bus_type;
        }
        if self.baudrate.is_none() {
            self.baudrate = other.baudrate;
        }
        if self.comment.is_empty() && !other.comment.is_empty() {
            self.comment = other.comment;
        }
        for (k, v) in other.node_comments {
            self.node_comments.entry(k).or_insert(v);
        }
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
        let mut enum_defs: HashMap<String, Vec<String>> = HashMap::new();
        let mut default_sig_start_value: Option<f64> = None;
        let mut pending_cm: Option<String> = None;

        for (idx, raw_line) in input.lines().enumerate() {
            // Handle continuation of a multi-line CM_ comment statement
            if let Some(mut cm_buf) = pending_cm.take() {
                cm_buf.push('\n');
                cm_buf.push_str(raw_line);
                if cm_statement_complete(&cm_buf) {
                    parse_cm_statement(&cm_buf, &mut db);
                } else {
                    pending_cm = Some(cm_buf);
                }
                continue;
            }

            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }

            if let Some(rest) = line.strip_prefix("VERSION ") {
                if let Some((ver, _)) = extract_quoted_string(rest.trim()) {
                    db.version = ver;
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("BS_:") {
                if let Some(first_tok) = rest.split(|c: char| c.is_whitespace() || c == ':' || c == ',').find(|s| !s.is_empty()) {
                    if let Ok(baud) = first_tok.parse::<u32>() {
                        db.baudrate = Some(baud);
                    }
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("BU_:") {
                db.nodes = rest.split_whitespace().map(|s| s.to_string()).collect();
                current_msg_id = None;
                continue;
            }

            if let Some(rest) = line.strip_prefix("BO_TX_BU_ ") {
                parse_bo_tx_bu_line(rest, &mut db);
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

            if line.starts_with("CM_ ") {
                if cm_statement_complete(line) {
                    parse_cm_statement(line, &mut db);
                } else {
                    pending_cm = Some(line.to_string());
                }
                continue;
            }

            if let Some(rest) = line.strip_prefix("SIG_VALTYPE_ ") {
                parse_sig_valtype_line(rest, &mut db);
                continue;
            }

            if let Some(rest) = line.strip_prefix("SIG_GROUP_ ") {
                parse_sig_group_line(rest, &mut db);
                continue;
            }

            if let Some(rest) = line.strip_prefix("VAL_ ") {
                parse_val_line(rest, &mut db);
                continue;
            }

            if let Some(rest) = line.strip_prefix("BA_DEF_DEF_ ") {
                parse_ba_def_def_line(rest, &mut default_sig_start_value);
                continue;
            }

            if let Some(rest) = line.strip_prefix("BA_DEF_ ") {
                parse_ba_def_line(rest, &mut enum_defs);
                continue;
            }

            if let Some(rest) = line.strip_prefix("BA_ ") {
                parse_ba_line(rest, &mut db, &enum_defs);
                continue;
            }
        }

        if let Some(cm_buf) = pending_cm {
            parse_cm_statement(&cm_buf, &mut db);
        }

        // Compute physical initial values for all signals
        for msg in db.messages_by_id.values_mut() {
            for sig in &mut msg.signals {
                let raw = sig
                    .initial_raw_value
                    .or(default_sig_start_value)
                    .unwrap_or(0.0);
                sig.initial_value = clean_float(raw * sig.factor + sig.offset);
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

fn decode_dbc_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    #[cfg(windows)]
    {
        if let Some(decoded) = decode_windows_acp(bytes) {
            return decoded;
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
fn decode_windows_acp(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            multi_byte_str: *const u8,
            multi_byte_len: i32,
            wide_char_str: *mut u16,
            wide_char_len: i32,
        ) -> i32;
    }
    const CP_ACP: u32 = 0;
    let src_len = i32::try_from(bytes.len()).ok()?;
    let needed = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            0,
            bytes.as_ptr(),
            src_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            0,
            bytes.as_ptr(),
            src_len,
            buf.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    buf.truncate(written as usize);
    Some(String::from_utf16_lossy(&buf))
}

fn clean_float(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let rounded = (v * 1e9).round() / 1e9;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

fn extract_quoted_string(s: &str) -> Option<(String, &str)> {
    let start = s.find('"')?;
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
            out.push('"');
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some((out, &s[i + 1..]));
        }
        let ch = s[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn cm_statement_complete(s: &str) -> bool {
    if let Some((_, tail)) = extract_quoted_string(s) {
        tail.trim().ends_with(';')
    } else {
        false
    }
}

fn parse_cm_statement(stmt: &str, db: &mut DbcDatabase) {
    let rest = match stmt.trim().strip_prefix("CM_") {
        Some(r) => r.trim(),
        None => return,
    };
    if let Some(after) = rest.strip_prefix("SG_ ") {
        let mut parts = after.splitn(3, char::is_whitespace);
        let Some(raw_id_s) = parts.next() else { return };
        let Some(sig_name) = parts.next() else { return };
        let Some(tail) = parts.next() else { return };
        let Ok(raw_id) = raw_id_s.parse::<u32>() else { return };
        let id = raw_id & 0x1FFF_FFFF;
        if let Some((text, _)) = extract_quoted_string(tail.trim()) {
            if let Some(msg) = db.messages_by_id.get_mut(&id) {
                if let Some(sig) = msg.signals.iter_mut().find(|s| s.name == sig_name) {
                    sig.comment = text;
                }
            }
        }
    } else if let Some(after) = rest.strip_prefix("BO_ ") {
        let mut parts = after.splitn(2, char::is_whitespace);
        let Some(raw_id_s) = parts.next() else { return };
        let Some(tail) = parts.next() else { return };
        let Ok(raw_id) = raw_id_s.parse::<u32>() else { return };
        let id = raw_id & 0x1FFF_FFFF;
        if let Some((text, _)) = extract_quoted_string(tail.trim()) {
            if let Some(msg) = db.messages_by_id.get_mut(&id) {
                msg.comment = text;
            }
        }
    } else if let Some(after) = rest.strip_prefix("BU_ ") {
        let mut parts = after.splitn(2, char::is_whitespace);
        let Some(node_name) = parts.next() else { return };
        let Some(tail) = parts.next() else { return };
        if let Some((text, _)) = extract_quoted_string(tail.trim()) {
            db.node_comments.insert(node_name.to_string(), text);
        }
    } else if rest.starts_with('"') {
        if let Some((text, _)) = extract_quoted_string(rest) {
            db.comment = text;
        }
    }
}

fn parse_bo_tx_bu_line(rest: &str, db: &mut DbcDatabase) {
    // Format: BO_TX_BU_ <msg_id> : <node1>,<node2>;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((id_part, nodes_part)) = trimmed.split_once(':') else { return };
    let Ok(raw_id) = id_part.trim().parse::<u32>() else { return };
    let id = raw_id & 0x1FFF_FFFF;
    let Some(msg) = db.messages_by_id.get_mut(&id) else { return };
    for node in nodes_part
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "Vector__XXX")
    {
        if !msg.transmitters.iter().any(|t| t == node) {
            msg.transmitters.push(node.to_string());
        }
    }
}

fn parse_sig_valtype_line(rest: &str, db: &mut DbcDatabase) {
    // Format: SIG_VALTYPE_ <msg_id> <sig_name> : <0|1|2>;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((left, right)) = trimmed.split_once(':') else { return };
    let mut parts = left.split_whitespace();
    let Some(raw_id_s) = parts.next() else { return };
    let Some(sig_name) = parts.next() else { return };
    let Ok(raw_id) = raw_id_s.parse::<u32>() else { return };
    let Ok(vtype) = right.trim().parse::<u8>() else { return };
    let id = raw_id & 0x1FFF_FFFF;
    let Some(msg) = db.messages_by_id.get_mut(&id) else { return };
    let Some(sig) = msg.signals.iter_mut().find(|s| s.name == sig_name) else { return };
    match vtype {
        1 => sig.value_type = SignalValueType::IeeeFloat,
        2 => sig.value_type = SignalValueType::IeeeDouble,
        _ => {
            sig.value_type = if sig.is_signed {
                SignalValueType::Signed
            } else {
                SignalValueType::Unsigned
            };
        }
    }
}

fn parse_sig_group_line(rest: &str, db: &mut DbcDatabase) {
    // Format: SIG_GROUP_ <msg_id> <group_name> <repetitions> : <sig1> <sig2> ... ;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((left, right)) = trimmed.split_once(':') else { return };
    let mut parts = left.split_whitespace();
    let Some(raw_id_s) = parts.next() else { return };
    let Some(group_name) = parts.next() else { return };
    let Ok(raw_id) = raw_id_s.parse::<u32>() else { return };
    let id = raw_id & 0x1FFF_FFFF;
    let Some(msg) = db.messages_by_id.get_mut(&id) else { return };
    for sig_name in right.split_whitespace() {
        if let Some(sig) = msg.signals.iter_mut().find(|s| s.name == sig_name) {
            sig.signal_group = Some(group_name.to_string());
        }
    }
}

fn parse_ba_def_line(rest: &str, enum_defs: &mut HashMap<String, Vec<String>>) {
    // Example: BA_DEF_ BO_ "GenMsgSendType" ENUM "Cyclic","Spontaneous","NotUsed";
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((attr_name, after_name)) = extract_quoted_string(trimmed) else { return };
    let after_name = after_name.trim();
    let Some(enum_rest) = after_name.strip_prefix("ENUM") else { return };
    let mut vals = Vec::new();
    let mut cursor = enum_rest.trim();
    while let Some((label, next)) = extract_quoted_string(cursor) {
        vals.push(label);
        cursor = next.trim().trim_start_matches(',').trim();
    }
    if !vals.is_empty() {
        enum_defs.insert(attr_name, vals);
    }
}

fn parse_ba_def_def_line(rest: &str, default_sig_start_value: &mut Option<f64>) {
    // Example: BA_DEF_DEF_ "GenSigStartValue" 0;
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((attr_name, after_name)) = extract_quoted_string(trimmed) else { return };
    if attr_name == "GenSigStartValue" {
        if let Ok(v) = after_name.trim().parse::<f64>() {
            *default_sig_start_value = Some(v);
        }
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
    let transmitters = if transmitter != "Vector__XXX" && !transmitter.is_empty() {
        vec![transmitter.clone()]
    } else {
        Vec::new()
    };

    Some(DbcMessage {
        id,
        is_extended,
        name,
        dlc,
        transmitter,
        transmitters,
        is_fd: dlc > 8,
        cycle_time_ms: None,
        send_type: None,
        comment: String::new(),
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
            .trim_end_matches('M')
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
    let value_type = if is_signed {
        SignalValueType::Signed
    } else {
        SignalValueType::Unsigned
    };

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
        value_type,
        factor,
        offset,
        min,
        max,
        initial_raw_value: None,
        initial_value: 0.0,
        unit,
        multiplexer,
        signal_group: None,
        receivers,
        value_table: HashMap::new(),
        comment: String::new(),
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

fn parse_ba_line(rest: &str, db: &mut DbcDatabase, enum_defs: &HashMap<String, Vec<String>>) {
    let trimmed = rest.trim().trim_end_matches(';').trim();
    let Some((attr_name, after_attr)) = extract_quoted_string(trimmed) else { return };
    let after = after_attr.trim();

    if attr_name == "BusType" {
        if let Some((bt, _)) = extract_quoted_string(after) {
            db.bus_type = Some(bt);
        } else if !after.is_empty() {
            db.bus_type = Some(after.to_string());
        }
        return;
    }

    if attr_name == "Baudrate" && !after.starts_with("BO_") && !after.starts_with("SG_") && !after.starts_with("BU_") {
        if let Ok(b) = after.parse::<u32>() {
            db.baudrate = Some(b);
        }
        return;
    }

    if let Some(bo_rest) = after.strip_prefix("BO_ ") {
        let mut p = bo_rest.splitn(2, char::is_whitespace);
        let Some(id_s) = p.next() else { return };
        let Some(val_s) = p.next() else { return };
        let Ok(raw_id) = id_s.parse::<u32>() else { return };
        let val_s = val_s.trim();
        let Some(msg) = db.messages_by_id.get_mut(&(raw_id & 0x1FFF_FFFF)) else { return };

        match attr_name.as_str() {
            "GenMsgCycleTime" => {
                if let Ok(ms) = val_s.parse::<f64>() {
                    msg.cycle_time_ms = Some(ms.round() as u32);
                }
            }
            "VFrameFormat" => {
                if let Ok(v) = val_s.parse::<usize>() {
                    let is_fd_enum = enum_defs
                        .get("VFrameFormat")
                        .and_then(|list| list.get(v))
                        .map(|label| label.to_ascii_uppercase().contains("FD"))
                        .unwrap_or(false);
                    if v == 14 || v == 15 || is_fd_enum {
                        msg.is_fd = true;
                    }
                }
            }
            "GenMsgSendType" => {
                if let Some((s, _)) = extract_quoted_string(val_s) {
                    msg.send_type = Some(s);
                } else if let Ok(idx) = val_s.parse::<usize>() {
                    if let Some(label) = enum_defs.get("GenMsgSendType").and_then(|l| l.get(idx)) {
                        msg.send_type = Some(label.clone());
                    } else {
                        msg.send_type = Some(val_s.to_string());
                    }
                }
            }
            _ => {}
        }
        return;
    }

    if let Some(sg_rest) = after.strip_prefix("SG_ ") {
        let mut p = sg_rest.splitn(3, char::is_whitespace);
        let Some(id_s) = p.next() else { return };
        let Some(sig_name) = p.next() else { return };
        let Some(val_s) = p.next() else { return };
        let Ok(raw_id) = id_s.parse::<u32>() else { return };
        let Some(msg) = db.messages_by_id.get_mut(&(raw_id & 0x1FFF_FFFF)) else { return };
        let Some(sig) = msg.signals.iter_mut().find(|s| s.name == sig_name) else { return };

        if attr_name == "GenSigStartValue" {
            if let Ok(raw_v) = val_s.trim().parse::<f64>() {
                sig.initial_raw_value = Some(raw_v);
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
VERSION "1.0"
BU_: BMS VCU MCU

BO_ 256 BMS_Status: 8 BMS
 SG_ PackSOC : 0|10@1+ (0.1,0) [0|100] "%" VCU
 SG_ PackCurrent : 23|16@0- (0.1,-500) [-500|500] "A" VCU
 SG_ FaultLevel : 32|2@1+ (1,0) [0|3] "" VCU

BO_ 263 BMS_Measure: 16 BMS
 SG_ BMS_BattVolt_U7 : 88|14@0+ (0.1,0) [0|1638.3] "V" MCU,VCU
 SG_ BMS_Measure_Checksum : 8|16@0+ (1,0) [0|65535] "" MCU
 SG_ BMS_Measure_Counter : 16|8@0+ (1,0) [0|255] "" MCU

CM_ "Vehicle CAN-FD Network";
CM_ BU_ BMS "Battery Management System";
CM_ BO_ 263 "High-voltage battery measurement frame";
CM_ SG_ 263 BMS_BattVolt_U7 "Battery terminal voltage
measured at U7";

VAL_ 256 FaultLevel 0 "NoFault" 1 "Warning" 2 "Critical" 3 "Emergency" ;
BA_DEF_ BO_ "GenMsgSendType" ENUM "Cyclic","Event","IfActive";
BA_DEF_DEF_ "GenSigStartValue" 0;
BA_ "BusType" "CAN FD";
BA_ "GenMsgCycleTime" BO_ 256 20;
BA_ "GenMsgSendType" BO_ 263 0;
BA_ "VFrameFormat" BO_ 263 14;
BA_ "GenSigStartValue" SG_ 263 BMS_BattVolt_U7 16382;
SIG_GROUP_ 263 Grp_Measure 1 : BMS_Measure_Checksum BMS_Measure_Counter ;
"#;

    #[test]
    fn test_dbc_parse_encode_decode_roundtrip() {
        let db = DbcDatabase::parse(SAMPLE_DBC).expect("parse dbc");
        assert_eq!(db.version, "1.0");
        assert_eq!(db.bus_type.as_deref(), Some("CAN FD"));
        assert_eq!(db.comment, "Vehicle CAN-FD Network");
        assert_eq!(
            db.node_comments.get("BMS").map(String::as_str),
            Some("Battery Management System")
        );

        let msg = db.messages_by_id.get(&256).expect("msg 256");
        assert_eq!(msg.name, "BMS_Status");
        assert_eq!(msg.cycle_time_ms, Some(20));

        let meas = db.messages_by_id.get(&263).expect("msg 263");
        assert!(meas.is_fd);
        assert_eq!(meas.send_type.as_deref(), Some("Cyclic"));
        assert_eq!(meas.comment, "High-voltage battery measurement frame");
        let volt = meas.signals.iter().find(|s| s.name == "BMS_BattVolt_U7").unwrap();
        assert_eq!(volt.byte_order, ByteOrder::Motorola);
        assert_eq!(volt.value_type, SignalValueType::Unsigned);
        assert!((volt.initial_value - 1638.2).abs() < 1e-6);
        assert!(volt.comment.contains("measured at U7"));
        let chk = meas.signals.iter().find(|s| s.name == "BMS_Measure_Checksum").unwrap();
        assert_eq!(chk.signal_group.as_deref(), Some("Grp_Measure"));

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
