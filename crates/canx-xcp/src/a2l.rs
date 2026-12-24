use canx_core::XcpByteOrder;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use thiserror::Error;

use crate::hex::HexImage;

#[derive(Debug, Error)]
pub enum A2lError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("A2L parse error: {0}")]
    Parse(String),
    #[error("Symbol not found: {0}")]
    SymbolNotFound(String),
    #[error("Value decode/encode error: {0}")]
    Codec(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum A2lDataType {
    Ubyte,
    Sbyte,
    Uword,
    Sword,
    Ulong,
    Slong,
    AUint64,
    AInt64,
    Float16Ieee,
    Float32Ieee,
    Float64Ieee,
}

impl A2lDataType {
    pub fn from_str_token(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "UBYTE" => Some(Self::Ubyte),
            "SBYTE" => Some(Self::Sbyte),
            "UWORD" => Some(Self::Uword),
            "SWORD" => Some(Self::Sword),
            "ULONG" => Some(Self::Ulong),
            "SLONG" => Some(Self::Slong),
            "A_UINT64" => Some(Self::AUint64),
            "A_INT64" => Some(Self::AInt64),
            "FLOAT16_IEEE" => Some(Self::Float16Ieee),
            "FLOAT32_IEEE" => Some(Self::Float32Ieee),
            "FLOAT64_IEEE" => Some(Self::Float64Ieee),
            _ => None,
        }
    }

    pub fn byte_size(self) -> usize {
        match self {
            Self::Ubyte | Self::Sbyte => 1,
            Self::Uword | Self::Sword | Self::Float16Ieee => 2,
            Self::Ulong | Self::Slong | Self::Float32Ieee => 4,
            Self::AUint64 | Self::AInt64 | Self::Float64Ieee => 8,
        }
    }

    pub fn decode_raw(self, bytes: &[u8], bo: XcpByteOrder) -> Option<f64> {
        let le = bo == XcpByteOrder::Intel;
        match self {
            Self::Ubyte => bytes.first().map(|&b| b as f64),
            Self::Sbyte => bytes.first().map(|&b| (b as i8) as f64),
            Self::Uword => {
                let arr: [u8; 2] = bytes.get(..2)?.try_into().ok()?;
                Some((if le { u16::from_le_bytes(arr) } else { u16::from_be_bytes(arr) }) as f64)
            }
            Self::Sword => {
                let arr: [u8; 2] = bytes.get(..2)?.try_into().ok()?;
                Some((if le { i16::from_le_bytes(arr) } else { i16::from_be_bytes(arr) }) as f64)
            }
            Self::Ulong => {
                let arr: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
                Some((if le { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) }) as f64)
            }
            Self::Slong => {
                let arr: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
                Some((if le { i32::from_le_bytes(arr) } else { i32::from_be_bytes(arr) }) as f64)
            }
            Self::AUint64 => {
                let arr: [u8; 8] = bytes.get(..8)?.try_into().ok()?;
                Some((if le { u64::from_le_bytes(arr) } else { u64::from_be_bytes(arr) }) as f64)
            }
            Self::AInt64 => {
                let arr: [u8; 8] = bytes.get(..8)?.try_into().ok()?;
                Some((if le { i64::from_le_bytes(arr) } else { i64::from_be_bytes(arr) }) as f64)
            }
            Self::Float16Ieee => {
                let arr: [u8; 2] = bytes.get(..2)?.try_into().ok()?;
                let bits = if le { u16::from_le_bytes(arr) } else { u16::from_be_bytes(arr) };
                Some(f16_to_f64(bits))
            }
            Self::Float32Ieee => {
                let arr: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
                Some((if le { f32::from_le_bytes(arr) } else { f32::from_be_bytes(arr) }) as f64)
            }
            Self::Float64Ieee => {
                let arr: [u8; 8] = bytes.get(..8)?.try_into().ok()?;
                Some(if le { f64::from_le_bytes(arr) } else { f64::from_be_bytes(arr) })
            }
        }
    }

    pub fn encode_raw(self, raw: f64, bo: XcpByteOrder) -> Vec<u8> {
        let le = bo == XcpByteOrder::Intel;
        match self {
            Self::Ubyte => vec![raw.round().clamp(0.0, u8::MAX as f64) as u8],
            Self::Sbyte => vec![(raw.round().clamp(i8::MIN as f64, i8::MAX as f64) as i8) as u8],
            Self::Uword => {
                let v = raw.round().clamp(0.0, u16::MAX as f64) as u16;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::Sword => {
                let v = raw.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::Ulong => {
                let v = raw.round().clamp(0.0, u32::MAX as f64) as u32;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::Slong => {
                let v = raw.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::AUint64 => {
                let v = raw.round().clamp(0.0, u64::MAX as f64) as u64;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::AInt64 => {
                let v = raw.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::Float16Ieee => {
                let bits = f64_to_f16(raw);
                if le { bits.to_le_bytes().to_vec() } else { bits.to_be_bytes().to_vec() }
            }
            Self::Float32Ieee => {
                let v = raw as f32;
                if le { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() }
            }
            Self::Float64Ieee => {
                if le { raw.to_le_bytes().to_vec() } else { raw.to_be_bytes().to_vec() }
            }
        }
    }
}

fn f16_to_f64(bits: u16) -> f64 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let frac = (bits & 0x3FF) as u32;
    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            let mut e = -14i32;
            let mut f = frac;
            while (f & 0x400) == 0 {
                f <<= 1;
                e -= 1;
            }
            f &= 0x3FF;
            (sign << 31) | (((e + 127) as u32) << 23) | (f << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xFF << 23) | (frac << 13)
    } else {
        (sign << 31) | (((exp - 15 + 127) as u32) << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits) as f64
}

fn f64_to_f16(v: f64) -> u16 {
    let bits = (v as f32).to_bits();
    let sign = ((bits >> 31) & 1) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    let frac = ((bits >> 13) & 0x3FF) as u16;
    if exp <= 0 {
        sign << 15
    } else if exp >= 31 {
        (sign << 15) | (0x1F << 10)
    } else {
        (sign << 15) | ((exp as u16) << 10) | frac
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompuConversion {
    Identical,
    Linear { factor: f64, offset: f64 },
    /// ASAM RAT_FUNC: INT = (a*PHYS^2 + b*PHYS + c) / (d*PHYS^2 + e*PHYS + f)
    RatFunc { a: f64, b: f64, c: f64, d: f64, e: f64, f: f64 },
    TabVerb { table: BTreeMap<i64, String>, default_value: Option<String> },
    TabVerbRange { ranges: Vec<(f64, f64, String)>, default_value: Option<String> },
    TabIntp { pairs: Vec<(f64, f64)> },
    TabNointp { pairs: Vec<(f64, f64)> },
    Form { formula: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompuMethod {
    pub name: String,
    pub description: String,
    pub format: String,
    pub unit: String,
    pub conversion: CompuConversion,
}

impl CompuMethod {
    pub fn raw_to_physical(&self, raw: f64) -> f64 {
        match &self.conversion {
            CompuConversion::Identical | CompuConversion::TabVerb { .. } | CompuConversion::TabVerbRange { .. } => raw,
            CompuConversion::Linear { factor, offset } => factor * raw + offset,
            CompuConversion::RatFunc { a, b, c, d, e, f } => {
                // Common linear case (a == 0, d == 0): INT = (b*PHYS + c) / (e*PHYS + f)
                // => PHYS * (b - e*INT) = f*INT - c
                if a.abs() < 1e-15 && d.abs() < 1e-15 {
                    let denom = b - e * raw;
                    if denom.abs() > 1e-15 {
                        (f * raw - c) / denom
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            }
            CompuConversion::TabIntp { pairs } => interpolate_table(pairs, raw, true),
            CompuConversion::TabNointp { pairs } => interpolate_table(pairs, raw, false),
            CompuConversion::Form { .. } => raw,
        }
    }

    pub fn physical_to_raw(&self, phys: f64) -> f64 {
        match &self.conversion {
            CompuConversion::Identical | CompuConversion::TabVerb { .. } | CompuConversion::TabVerbRange { .. } => phys,
            CompuConversion::Linear { factor, offset } => {
                if factor.abs() > 1e-15 {
                    (phys - offset) / factor
                } else {
                    phys
                }
            }
            CompuConversion::RatFunc { a, b, c, d, e, f } => {
                let num = a * phys * phys + b * phys + c;
                let den = d * phys * phys + e * phys + f;
                if den.abs() > 1e-15 {
                    num / den
                } else {
                    phys
                }
            }
            CompuConversion::TabIntp { pairs } | CompuConversion::TabNointp { pairs } => {
                let inv: Vec<(f64, f64)> = pairs.iter().map(|&(x, y)| (y, x)).collect();
                interpolate_table(&inv, phys, true)
            }
            CompuConversion::Form { .. } => phys,
        }
    }

    pub fn enum_text(&self, raw: f64) -> Option<String> {
        match &self.conversion {
            CompuConversion::TabVerb { table, default_value } => {
                let k = raw.round() as i64;
                table.get(&k).cloned().or_else(|| default_value.clone())
            }
            CompuConversion::TabVerbRange { ranges, default_value } => {
                for (lo, hi, label) in ranges {
                    if raw >= *lo && raw <= *hi {
                        return Some(label.clone());
                    }
                }
                default_value.clone()
            }
            _ => None,
        }
    }

    pub fn enum_options(&self) -> Option<BTreeMap<i64, String>> {
        match &self.conversion {
            CompuConversion::TabVerb { table, .. } if !table.is_empty() => Some(table.clone()),
            _ => None,
        }
    }
}

fn interpolate_table(pairs: &[(f64, f64)], x: f64, linear: bool) -> f64 {
    if pairs.is_empty() {
        return x;
    }
    if x <= pairs[0].0 {
        return pairs[0].1;
    }
    if x >= pairs[pairs.len() - 1].0 {
        return pairs[pairs.len() - 1].1;
    }
    for w in pairs.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if x >= x0 && x <= x1 {
            if !linear || (x1 - x0).abs() < 1e-15 {
                return y0;
            }
            let t = (x - x0) / (x1 - x0);
            return y0 + t * (y1 - y0);
        }
    }
    pairs[pairs.len() - 1].1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordLayoutField {
    pub position: u16,
    pub datatype: A2lDataType,
    pub column_dir: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecordLayout {
    pub name: String,
    pub fnc_values: Option<RecordLayoutField>,
    pub no_axis_pts_x: Option<RecordLayoutField>,
    pub no_axis_pts_y: Option<RecordLayoutField>,
    pub axis_pts_x: Option<RecordLayoutField>,
    pub axis_pts_y: Option<RecordLayoutField>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CharacteristicType {
    Value,
    ValBlk,
    Curve,
    Map,
    Cuboid,
    Ascii,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AxisDescr {
    pub attribute: String, // STD_AXIS, COM_AXIS, FIX_AXIS, CURVE_AXIS, RES_AXIS
    pub input_quantity: String,
    pub compu_method: String,
    pub max_axis_pts: usize,
    pub lower_limit: f64,
    pub upper_limit: f64,
    pub axis_pts_ref: Option<String>,
    pub fix_axis_par: Option<(f64, i32, usize)>,
    pub fix_axis_par_dist: Option<(f64, f64, usize)>,
    pub fix_axis_par_list: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AxisPtsDef {
    pub name: String,
    pub description: String,
    pub address: u32,
    pub address_ext: u8,
    pub deposit: String,
    pub compu_method: String,
    pub max_axis_pts: usize,
    pub lower_limit: f64,
    pub upper_limit: f64,
    pub byte_order: Option<XcpByteOrder>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeasurementDef {
    pub name: String,
    pub description: String,
    pub datatype: A2lDataType,
    pub compu_method: String,
    pub address: u32,
    pub address_ext: u8,
    pub bit_mask: Option<u64>,
    pub lower_limit: f64,
    pub upper_limit: f64,
    pub matrix_dim: Vec<usize>,
    pub byte_order: Option<XcpByteOrder>,
    pub format: Option<String>,
    pub unit: String,
    pub default_event_channel: Option<u16>,
    pub groups: Vec<String>,
}

impl MeasurementDef {
    pub fn byte_size(&self) -> usize {
        self.datatype.byte_size()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacteristicDef {
    pub name: String,
    pub description: String,
    pub char_type: CharacteristicType,
    pub address: u32,
    pub address_ext: u8,
    pub deposit: String,
    pub compu_method: String,
    pub lower_limit: f64,
    pub upper_limit: f64,
    pub bit_mask: Option<u64>,
    pub matrix_dim: Vec<usize>,
    pub number: Option<usize>,
    pub byte_order: Option<XcpByteOrder>,
    pub format: Option<String>,
    pub unit: String,
    pub read_only: bool,
    pub axes: Vec<AxisDescr>,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySegment {
    pub name: String,
    pub description: String,
    pub prg_type: String,    // DATA, CODE, RESERVED, VARIABLES...
    pub memory_type: String, // FLASH, RAM, EEPROM...
    pub address: u32,
    pub size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaqEventChannel {
    pub channel: u16,
    pub name: String,
    pub short_name: String,
    pub time_cycle: u8,
    pub time_unit: u8,
    pub max_daq_list: u8,
    pub period_ms: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct A2lXcpParams {
    pub master_can_id: Option<u32>,
    pub slave_can_id: Option<u32>,
    pub broadcast_can_id: Option<u32>,
    pub is_extended: bool,
    pub is_fd: bool,
    pub max_dlc_required: bool,
    pub max_cto: Option<u8>,
    pub max_dto: Option<u8>,
    pub byte_order: Option<XcpByteOrder>,
    pub addr_granularity: Option<u8>,
    pub events: Vec<DaqEventChannel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CharacteristicValue {
    Scalar {
        physical: f64,
        raw: f64,
        text: Option<String>,
    },
    Array {
        values: Vec<f64>,
    },
    Curve {
        axis_x: Vec<f64>,
        values: Vec<f64>,
        axis_x_unit: String,
        axis_x_editable: bool,
    },
    Map {
        axis_x: Vec<f64>,
        axis_y: Vec<f64>,
        /// Row-major `[y][x]` matrix
        values: Vec<Vec<f64>>,
        axis_x_unit: String,
        axis_y_unit: String,
        axis_x_editable: bool,
        axis_y_editable: bool,
    },
    Ascii {
        text: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2lSymbolSummary {
    pub name: String,
    pub kind: String, // "measurement" | "characteristic"
    pub char_type: Option<CharacteristicType>,
    pub datatype: Option<A2lDataType>,
    pub address_hex: String,
    pub unit: String,
    pub lower_limit: f64,
    pub upper_limit: f64,
    pub description: String,
    pub groups: Vec<String>,
    pub enum_options: Option<BTreeMap<i64, String>>,
    pub read_only: bool,
    pub default_event_channel: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2lSummary {
    pub source_path: String,
    pub project_name: String,
    pub module_name: String,
    pub epk: Option<String>,
    pub byte_order: XcpByteOrder,
    pub measurement_count: usize,
    pub characteristic_count: usize,
    pub axis_pts_count: usize,
    pub memory_segments: Vec<MemorySegment>,
    pub xcp_params: Option<A2lXcpParams>,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct A2lDatabase {
    pub source_path: String,
    pub project_name: String,
    pub module_name: String,
    pub epk: Option<String>,
    pub default_byte_order: XcpByteOrder,
    pub measurements: HashMap<String, MeasurementDef>,
    pub characteristics: HashMap<String, CharacteristicDef>,
    pub axis_pts: HashMap<String, AxisPtsDef>,
    pub compu_methods: HashMap<String, CompuMethod>,
    pub record_layouts: HashMap<String, RecordLayout>,
    pub memory_segments: Vec<MemorySegment>,
    pub xcp_params: Option<A2lXcpParams>,
    pub measurement_order: Vec<String>,
    pub characteristic_order: Vec<String>,
    pub groups: Vec<String>,
}

impl A2lDatabase {
    pub fn load_file(path: impl AsRef<Path>) -> Result<Self, A2lError> {
        let p = path.as_ref();
        let bytes = std::fs::read(p)?;
        // Handle UTF-8 or Latin-1/Windows-1252 gracefully (common in legacy automotive A2Ls!)
        let text = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => e.into_bytes().into_iter().map(|b| b as char).collect(),
        };
        let mut db = Self::parse_str(&text)?;
        db.source_path = p.to_string_lossy().to_string();
        Ok(db)
    }

    pub fn parse_str(text: &str) -> Result<Self, A2lError> {
        let tokens = tokenize_a2l(text);
        let mut parser = A2lParser {
            tokens,
            pos: 0,
            db: A2lDatabase::default(),
            compu_tabs: HashMap::new(),
            compu_vtabs: HashMap::new(),
            compu_vtab_ranges: HashMap::new(),
            pending_compu_refs: Vec::new(),
            group_members: Vec::new(),
        };
        parser.parse_root();
        parser.finalize();
        Ok(parser.db)
    }

    pub fn summary(&self) -> A2lSummary {
        A2lSummary {
            source_path: self.source_path.clone(),
            project_name: self.project_name.clone(),
            module_name: self.module_name.clone(),
            epk: self.epk.clone(),
            byte_order: self.default_byte_order,
            measurement_count: self.measurements.len(),
            characteristic_count: self.characteristics.len(),
            axis_pts_count: self.axis_pts.len(),
            memory_segments: self.memory_segments.clone(),
            xcp_params: self.xcp_params.clone(),
            groups: self.groups.clone(),
        }
    }

    pub fn search_symbols(
        &self,
        query: &str,
        kind_filter: Option<&str>,
        group_filter: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> (usize, Vec<A2lSymbolSummary>) {
        let trimmed = query.trim();
        let tokens: Vec<(&[u8], bool)> = trimmed
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| (s.as_bytes(), s.contains('*') || s.contains('?')))
            .collect();
        let include_meas = kind_filter.map(|k| k == "all" || k == "measurement").unwrap_or(true);
        let include_char = kind_filter.map(|k| k == "all" || k == "characteristic").unwrap_or(true);

        let mut matched: Vec<A2lSymbolSummary> = Vec::new();
        let mut total = 0usize;

        if include_meas {
            for name in &self.measurement_order {
                let Some(m) = self.measurements.get(name) else { continue };
                if let Some(gf) = group_filter {
                    if !gf.is_empty() && !m.groups.iter().any(|g| g.eq_ignore_ascii_case(gf)) {
                        continue;
                    }
                }
                if !tokens.is_empty() && !matches_symbol_tokens(&tokens, &m.name, &m.description) {
                    continue;
                }
                if total >= offset && matched.len() < limit {
                    let cm = self.compu_methods.get(&m.compu_method);
                    matched.push(A2lSymbolSummary {
                        name: m.name.clone(),
                        kind: "measurement".to_string(),
                        char_type: None,
                        datatype: Some(m.datatype),
                        address_hex: format!("0x{:08X}", m.address),
                        unit: if !m.unit.is_empty() {
                            m.unit.clone()
                        } else {
                            cm.map(|c| c.unit.clone()).unwrap_or_default()
                        },
                        lower_limit: m.lower_limit,
                        upper_limit: m.upper_limit,
                        description: m.description.clone(),
                        groups: m.groups.clone(),
                        enum_options: cm.and_then(|c| c.enum_options()),
                        read_only: true,
                        default_event_channel: m.default_event_channel,
                    });
                }
                total += 1;
            }
        }

        if include_char {
            for name in &self.characteristic_order {
                let Some(c) = self.characteristics.get(name) else { continue };
                if let Some(gf) = group_filter {
                    if !gf.is_empty() && !c.groups.iter().any(|g| g.eq_ignore_ascii_case(gf)) {
                        continue;
                    }
                }
                if !tokens.is_empty() && !matches_symbol_tokens(&tokens, &c.name, &c.description) {
                    continue;
                }
                if total >= offset && matched.len() < limit {
                    let cm = self.compu_methods.get(&c.compu_method);
                    let dt = self.characteristic_datatype(c);
                    matched.push(A2lSymbolSummary {
                        name: c.name.clone(),
                        kind: "characteristic".to_string(),
                        char_type: Some(c.char_type),
                        datatype: Some(dt),
                        address_hex: format!("0x{:08X}", c.address),
                        unit: if !c.unit.is_empty() {
                            c.unit.clone()
                        } else {
                            cm.map(|x| x.unit.clone()).unwrap_or_default()
                        },
                        lower_limit: c.lower_limit,
                        upper_limit: c.upper_limit,
                        description: c.description.clone(),
                        groups: c.groups.clone(),
                        enum_options: cm.and_then(|x| x.enum_options()),
                        read_only: c.read_only,
                        default_event_channel: None,
                    });
                }
                total += 1;
            }
        }

        (total, matched)
    }

    pub fn characteristic_datatype(&self, c: &CharacteristicDef) -> A2lDataType {
        if let Some(rl) = self.record_layouts.get(&c.deposit) {
            if let Some(fv) = &rl.fnc_values {
                return fv.datatype;
            }
        }
        // Heuristic fallback from common deposit names
        let dep = c.deposit.to_ascii_uppercase();
        if dep.contains("FLOAT64") || dep.contains("F64") {
            A2lDataType::Float64Ieee
        } else if dep.contains("FLOAT") || dep.contains("F32") || dep.contains("REAL32") {
            A2lDataType::Float32Ieee
        } else if dep.contains("SLONG") || dep.contains("S32") || dep.contains("I32") {
            A2lDataType::Slong
        } else if dep.contains("ULONG") || dep.contains("U32") {
            A2lDataType::Ulong
        } else if dep.contains("SWORD") || dep.contains("S16") || dep.contains("I16") {
            A2lDataType::Sword
        } else if dep.contains("UWORD") || dep.contains("U16") {
            A2lDataType::Uword
        } else if dep.contains("SBYTE") || dep.contains("S8") || dep.contains("I8") {
            A2lDataType::Sbyte
        } else {
            A2lDataType::Ubyte
        }
    }

    pub fn decode_measurement(&self, m: &MeasurementDef, raw_bytes: &[u8]) -> Option<(f64, f64, Option<String>)> {
        let bo = m.byte_order.unwrap_or(self.default_byte_order);
        let mut raw = m.datatype.decode_raw(raw_bytes, bo)?;
        if let Some(mask) = m.bit_mask {
            if mask > 0 {
                let shift = mask.trailing_zeros();
                let masked = ((raw as i64 as u64) & mask) >> shift;
                raw = masked as f64;
            }
        }
        let cm = self.compu_methods.get(&m.compu_method);
        let phys = cm.map(|c| c.raw_to_physical(raw)).unwrap_or(raw);
        let text = cm.and_then(|c| c.enum_text(raw));
        Some((phys, raw, text))
    }

    /// Compute the memory span `(address, byte_len)` occupied by a characteristic's primary block
    /// (plus any separate COM_AXIS addresses).
    pub fn characteristic_memory_regions(&self, c: &CharacteristicDef) -> Vec<(u32, usize)> {
        let mut regions = Vec::new();
        let main_len = self.characteristic_primary_byte_len(c);
        if main_len > 0 {
            regions.push((c.address, main_len));
        }
        for ax in &c.axes {
            if ax.attribute.eq_ignore_ascii_case("COM_AXIS") {
                if let Some(ref_name) = &ax.axis_pts_ref {
                    if let Some(ap) = self.axis_pts.get(ref_name) {
                        let ap_len = self.axis_pts_byte_len(ap);
                        if ap_len > 0 && !regions.iter().any(|&(a, l)| a == ap.address && l == ap_len) {
                            regions.push((ap.address, ap_len));
                        }
                    }
                }
            }
        }
        regions
    }

    fn axis_pts_byte_len(&self, ap: &AxisPtsDef) -> usize {
        let rl = self.record_layouts.get(&ap.deposit);
        let no_size = rl
            .and_then(|r| r.no_axis_pts_x.as_ref())
            .map(|f| f.datatype.byte_size())
            .unwrap_or(0);
        let val_dt = rl
            .and_then(|r| r.axis_pts_x.as_ref().or(r.fnc_values.as_ref()))
            .map(|f| f.datatype)
            .unwrap_or(A2lDataType::Uword);
        no_size + ap.max_axis_pts.max(1) * val_dt.byte_size()
    }

    pub fn characteristic_primary_byte_len(&self, c: &CharacteristicDef) -> usize {
        let dt = self.characteristic_datatype(c);
        let elem_sz = dt.byte_size();
        let rl = self.record_layouts.get(&c.deposit);

        match c.char_type {
            CharacteristicType::Value => elem_sz,
            CharacteristicType::Ascii => c.number.or_else(|| c.matrix_dim.first().copied()).unwrap_or(16),
            CharacteristicType::ValBlk => {
                let n = c
                    .number
                    .unwrap_or_else(|| c.matrix_dim.iter().copied().product::<usize>().max(1));
                n * elem_sz
            }
            CharacteristicType::Curve => {
                let nx = c.axes.first().map(|a| a.max_axis_pts).unwrap_or(1).max(1);
                let mut total = nx * elem_sz;
                if let Some(r) = rl {
                    if let Some(f) = &r.no_axis_pts_x {
                        total += f.datatype.byte_size();
                    }
                    if let Some(f) = &r.axis_pts_x {
                        if c.axes.first().map(|a| a.attribute.eq_ignore_ascii_case("STD_AXIS")).unwrap_or(false) {
                            total += nx * f.datatype.byte_size();
                        }
                    }
                }
                total
            }
            CharacteristicType::Map | CharacteristicType::Cuboid => {
                let nx = c.axes.first().map(|a| a.max_axis_pts).unwrap_or(1).max(1);
                let ny = c.axes.get(1).map(|a| a.max_axis_pts).unwrap_or(1).max(1);
                let mut total = nx * ny * elem_sz;
                if let Some(r) = rl {
                    if let Some(f) = &r.no_axis_pts_x {
                        total += f.datatype.byte_size();
                    }
                    if let Some(f) = &r.no_axis_pts_y {
                        total += f.datatype.byte_size();
                    }
                    if let Some(f) = &r.axis_pts_x {
                        if c.axes.first().map(|a| a.attribute.eq_ignore_ascii_case("STD_AXIS")).unwrap_or(false) {
                            total += nx * f.datatype.byte_size();
                        }
                    }
                    if let Some(f) = &r.axis_pts_y {
                        if c.axes.get(1).map(|a| a.attribute.eq_ignore_ascii_case("STD_AXIS")).unwrap_or(false) {
                            total += ny * f.datatype.byte_size();
                        }
                    }
                }
                total
            }
        }
    }

    /// Decode a Characteristic's structured value from a `HexImage` (Working Page or ECU buffer).
    pub fn decode_characteristic(&self, name: &str, img: &HexImage) -> Result<CharacteristicValue, A2lError> {
        let c = self
            .characteristics
            .get(name)
            .ok_or_else(|| A2lError::SymbolNotFound(name.to_string()))?;
        let bo = c.byte_order.unwrap_or(self.default_byte_order);
        let dt = self.characteristic_datatype(c);
        let cm = self.compu_methods.get(&c.compu_method);
        let rl = self.record_layouts.get(&c.deposit);

        match c.char_type {
            CharacteristicType::Value => {
                let bytes = img
                    .read_bytes(c.address, dt.byte_size())
                    .ok_or_else(|| A2lError::Codec(format!("Address 0x{:08X} missing in image", c.address)))?;
                let mut raw = dt.decode_raw(&bytes, bo).ok_or_else(|| A2lError::Codec("Decode failed".into()))?;
                if let Some(mask) = c.bit_mask {
                    if mask > 0 {
                        let shift = mask.trailing_zeros();
                        raw = (((raw as i64 as u64) & mask) >> shift) as f64;
                    }
                }
                let phys = cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw);
                let text = cm.and_then(|m| m.enum_text(raw));
                Ok(CharacteristicValue::Scalar {
                    physical: phys,
                    raw,
                    text,
                })
            }
            CharacteristicType::Ascii => {
                let len = c.number.or_else(|| c.matrix_dim.first().copied()).unwrap_or(16);
                let bytes = img
                    .read_bytes(c.address, len)
                    .ok_or_else(|| A2lError::Codec(format!("Address 0x{:08X} missing in image", c.address)))?;
                let nul = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
                Ok(CharacteristicValue::Ascii {
                    text: String::from_utf8_lossy(&bytes[..nul]).to_string(),
                })
            }
            CharacteristicType::ValBlk => {
                let n = c
                    .number
                    .unwrap_or_else(|| c.matrix_dim.iter().copied().product::<usize>().max(1));
                let esz = dt.byte_size();
                let bytes = img
                    .read_bytes(c.address, n * esz)
                    .ok_or_else(|| A2lError::Codec(format!("Address 0x{:08X} missing in image", c.address)))?;
                let mut values = Vec::with_capacity(n);
                for i in 0..n {
                    let raw = dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(0.0);
                    values.push(cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                }
                Ok(CharacteristicValue::Array { values })
            }
            CharacteristicType::Curve => {
                let ax = c.axes.first();
                let nx_max = ax.map(|a| a.max_axis_pts).unwrap_or(1).max(1);
                let (mut cur_addr, nx) = self.read_opt_count(img, c.address, rl.and_then(|r| r.no_axis_pts_x.as_ref()), nx_max, bo);
                let (axis_x, axis_x_unit, axis_x_editable) = if let Some(a) = ax {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_x.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let mut pts = Vec::with_capacity(nx);
                        let esz = ax_dt.byte_size();
                        if let Some(bytes) = img.read_bytes(cur_addr, nx * esz) {
                            for i in 0..nx {
                                let raw = ax_dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(i as f64);
                                pts.push(ax_cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                            }
                        } else {
                            for i in 0..nx { pts.push(i as f64); }
                        }
                        cur_addr = cur_addr.wrapping_add((nx * esz) as u32);
                        (pts, ax_cm.map(|m| m.unit.clone()).unwrap_or_default(), true)
                    } else {
                        self.resolve_external_or_fixed_axis(a, nx, img, bo)
                    }
                } else {
                    ((0..nx).map(|i| i as f64).collect(), String::new(), false)
                };

                let esz = dt.byte_size();
                let bytes = img
                    .read_bytes(cur_addr, nx * esz)
                    .ok_or_else(|| A2lError::Codec(format!("Curve values at 0x{:08X} missing in image", cur_addr)))?;
                let mut values = Vec::with_capacity(nx);
                for i in 0..nx {
                    let raw = dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(0.0);
                    values.push(cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                }
                Ok(CharacteristicValue::Curve {
                    axis_x,
                    values,
                    axis_x_unit,
                    axis_x_editable,
                })
            }
            CharacteristicType::Map | CharacteristicType::Cuboid => {
                let ax_x = c.axes.first();
                let ax_y = c.axes.get(1);
                let nx_max = ax_x.map(|a| a.max_axis_pts).unwrap_or(1).max(1);
                let ny_max = ax_y.map(|a| a.max_axis_pts).unwrap_or(1).max(1);

                let (addr1, nx) = self.read_opt_count(img, c.address, rl.and_then(|r| r.no_axis_pts_x.as_ref()), nx_max, bo);
                let (mut cur_addr, ny) = self.read_opt_count(img, addr1, rl.and_then(|r| r.no_axis_pts_y.as_ref()), ny_max, bo);

                let (axis_x, axis_x_unit, axis_x_editable) = if let Some(a) = ax_x {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_x.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let esz = ax_dt.byte_size();
                        let mut pts = Vec::with_capacity(nx);
                        if let Some(bytes) = img.read_bytes(cur_addr, nx * esz) {
                            for i in 0..nx {
                                let raw = ax_dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(i as f64);
                                pts.push(ax_cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                            }
                        } else {
                            for i in 0..nx { pts.push(i as f64); }
                        }
                        cur_addr = cur_addr.wrapping_add((nx * esz) as u32);
                        (pts, ax_cm.map(|m| m.unit.clone()).unwrap_or_default(), true)
                    } else {
                        self.resolve_external_or_fixed_axis(a, nx, img, bo)
                    }
                } else {
                    ((0..nx).map(|i| i as f64).collect(), String::new(), false)
                };

                let (axis_y, axis_y_unit, axis_y_editable) = if let Some(a) = ax_y {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_y.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let esz = ax_dt.byte_size();
                        let mut pts = Vec::with_capacity(ny);
                        if let Some(bytes) = img.read_bytes(cur_addr, ny * esz) {
                            for i in 0..ny {
                                let raw = ax_dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(i as f64);
                                pts.push(ax_cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                            }
                        } else {
                            for i in 0..ny { pts.push(i as f64); }
                        }
                        cur_addr = cur_addr.wrapping_add((ny * esz) as u32);
                        (pts, ax_cm.map(|m| m.unit.clone()).unwrap_or_default(), true)
                    } else {
                        self.resolve_external_or_fixed_axis(a, ny, img, bo)
                    }
                } else {
                    ((0..ny).map(|i| i as f64).collect(), String::new(), false)
                };

                let esz = dt.byte_size();
                let col_dir = rl.and_then(|r| r.fnc_values.as_ref()).map(|f| f.column_dir).unwrap_or(false);
                let bytes = img
                    .read_bytes(cur_addr, nx * ny * esz)
                    .ok_or_else(|| A2lError::Codec(format!("Map values at 0x{:08X} missing in image", cur_addr)))?;
                let mut rows = vec![vec![0.0; nx]; ny];
                for y in 0..ny {
                    for x in 0..nx {
                        let idx = if col_dir { x * ny + y } else { y * nx + x };
                        let raw = dt.decode_raw(&bytes[idx * esz..(idx + 1) * esz], bo).unwrap_or(0.0);
                        rows[y][x] = cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw);
                    }
                }
                Ok(CharacteristicValue::Map {
                    axis_x,
                    axis_y,
                    values: rows,
                    axis_x_unit,
                    axis_y_unit,
                    axis_x_editable,
                    axis_y_editable,
                })
            }
        }
    }

    /// Encode a modified CharacteristicValue into `(address, bytes)` patches (ready to download to ECU and write into WP HEX).
    pub fn encode_characteristic_patches(
        &self,
        name: &str,
        value: &CharacteristicValue,
        existing_img: Option<&HexImage>,
    ) -> Result<Vec<(u32, Vec<u8>)>, A2lError> {
        let c = self
            .characteristics
            .get(name)
            .ok_or_else(|| A2lError::SymbolNotFound(name.to_string()))?;
        if c.read_only {
            return Err(A2lError::Codec(format!("Characteristic '{}' is READ_ONLY", name)));
        }
        let bo = c.byte_order.unwrap_or(self.default_byte_order);
        let dt = self.characteristic_datatype(c);
        let cm = self.compu_methods.get(&c.compu_method);
        let rl = self.record_layouts.get(&c.deposit);

        match (c.char_type, value) {
            (CharacteristicType::Value, CharacteristicValue::Scalar { physical, .. }) => {
                let clamped = physical.clamp(c.lower_limit, c.upper_limit);
                let raw = cm.map(|m| m.physical_to_raw(clamped)).unwrap_or(clamped);
                if let Some(mask) = c.bit_mask {
                    if mask > 0 {
                        let shift = mask.trailing_zeros();
                        let base_raw = existing_img
                            .and_then(|img| img.read_bytes(c.address, dt.byte_size()))
                            .and_then(|b| dt.decode_raw(&b, bo))
                            .unwrap_or(0.0) as i64 as u64;
                        let field_bits = ((raw.round() as i64 as u64) << shift) & mask;
                        let merged = (base_raw & !mask) | field_bits;
                        return Ok(vec![(c.address, dt.encode_raw(merged as f64, bo))]);
                    }
                }
                Ok(vec![(c.address, dt.encode_raw(raw, bo))])
            }
            (CharacteristicType::Ascii, CharacteristicValue::Ascii { text }) => {
                let len = c.number.or_else(|| c.matrix_dim.first().copied()).unwrap_or(16);
                let mut buf = vec![0u8; len];
                let src = text.as_bytes();
                let copy_len = src.len().min(len);
                buf[..copy_len].copy_from_slice(&src[..copy_len]);
                Ok(vec![(c.address, buf)])
            }
            (CharacteristicType::ValBlk, CharacteristicValue::Array { values }) => {
                let n = c
                    .number
                    .unwrap_or_else(|| c.matrix_dim.iter().copied().product::<usize>().max(1));
                let mut buf = Vec::with_capacity(n * dt.byte_size());
                for i in 0..n {
                    let phys = values.get(i).copied().unwrap_or(0.0).clamp(c.lower_limit, c.upper_limit);
                    let raw = cm.map(|m| m.physical_to_raw(phys)).unwrap_or(phys);
                    buf.extend_from_slice(&dt.encode_raw(raw, bo));
                }
                Ok(vec![(c.address, buf)])
            }
            (CharacteristicType::Curve, CharacteristicValue::Curve { axis_x, values, .. }) => {
                let ax = c.axes.first();
                let nx = values.len().min(ax.map(|a| a.max_axis_pts).unwrap_or(values.len())).max(1);
                let mut patches = Vec::new();
                let mut cur_addr = c.address;
                if let Some(f) = rl.and_then(|r| r.no_axis_pts_x.as_ref()) {
                    cur_addr = cur_addr.wrapping_add(f.datatype.byte_size() as u32);
                }
                if let Some(a) = ax {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_x.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let mut abuf = Vec::with_capacity(nx * ax_dt.byte_size());
                        for i in 0..nx {
                            let v = axis_x.get(i).copied().unwrap_or(i as f64);
                            let raw = ax_cm.map(|m| m.physical_to_raw(v)).unwrap_or(v);
                            abuf.extend_from_slice(&ax_dt.encode_raw(raw, bo));
                        }
                        patches.push((cur_addr, abuf));
                        cur_addr = cur_addr.wrapping_add((nx * ax_dt.byte_size()) as u32);
                    } else if a.attribute.eq_ignore_ascii_case("COM_AXIS") {
                        if let Some(p) = self.encode_com_axis_patch(a, axis_x, bo) {
                            patches.push(p);
                        }
                    }
                }
                let mut vbuf = Vec::with_capacity(nx * dt.byte_size());
                for i in 0..nx {
                    let phys = values.get(i).copied().unwrap_or(0.0).clamp(c.lower_limit, c.upper_limit);
                    let raw = cm.map(|m| m.physical_to_raw(phys)).unwrap_or(phys);
                    vbuf.extend_from_slice(&dt.encode_raw(raw, bo));
                }
                patches.push((cur_addr, vbuf));
                Ok(patches)
            }
            (CharacteristicType::Map | CharacteristicType::Cuboid, CharacteristicValue::Map { axis_x, axis_y, values, .. }) => {
                let ax_x = c.axes.first();
                let ax_y = c.axes.get(1);
                let ny = values.len().max(1);
                let nx = values.first().map(|r| r.len()).unwrap_or(1).max(1);
                let mut patches = Vec::new();
                let mut cur_addr = c.address;
                if let Some(f) = rl.and_then(|r| r.no_axis_pts_x.as_ref()) {
                    cur_addr = cur_addr.wrapping_add(f.datatype.byte_size() as u32);
                }
                if let Some(f) = rl.and_then(|r| r.no_axis_pts_y.as_ref()) {
                    cur_addr = cur_addr.wrapping_add(f.datatype.byte_size() as u32);
                }
                if let Some(a) = ax_x {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_x.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let mut abuf = Vec::with_capacity(nx * ax_dt.byte_size());
                        for i in 0..nx {
                            let v = axis_x.get(i).copied().unwrap_or(i as f64);
                            let raw = ax_cm.map(|m| m.physical_to_raw(v)).unwrap_or(v);
                            abuf.extend_from_slice(&ax_dt.encode_raw(raw, bo));
                        }
                        patches.push((cur_addr, abuf));
                        cur_addr = cur_addr.wrapping_add((nx * ax_dt.byte_size()) as u32);
                    } else if a.attribute.eq_ignore_ascii_case("COM_AXIS") {
                        if let Some(p) = self.encode_com_axis_patch(a, axis_x, bo) {
                            patches.push(p);
                        }
                    }
                }
                if let Some(a) = ax_y {
                    if a.attribute.eq_ignore_ascii_case("STD_AXIS") {
                        let ax_dt = rl.and_then(|r| r.axis_pts_y.as_ref()).map(|f| f.datatype).unwrap_or(dt);
                        let ax_cm = self.compu_methods.get(&a.compu_method);
                        let mut abuf = Vec::with_capacity(ny * ax_dt.byte_size());
                        for i in 0..ny {
                            let v = axis_y.get(i).copied().unwrap_or(i as f64);
                            let raw = ax_cm.map(|m| m.physical_to_raw(v)).unwrap_or(v);
                            abuf.extend_from_slice(&ax_dt.encode_raw(raw, bo));
                        }
                        patches.push((cur_addr, abuf));
                        cur_addr = cur_addr.wrapping_add((ny * ax_dt.byte_size()) as u32);
                    } else if a.attribute.eq_ignore_ascii_case("COM_AXIS") {
                        if let Some(p) = self.encode_com_axis_patch(a, axis_y, bo) {
                            patches.push(p);
                        }
                    }
                }
                let col_dir = rl.and_then(|r| r.fnc_values.as_ref()).map(|f| f.column_dir).unwrap_or(false);
                let mut flat = vec![0.0; nx * ny];
                for y in 0..ny {
                    for x in 0..nx {
                        let idx = if col_dir { x * ny + y } else { y * nx + x };
                        flat[idx] = values.get(y).and_then(|r| r.get(x)).copied().unwrap_or(0.0);
                    }
                }
                let mut vbuf = Vec::with_capacity(nx * ny * dt.byte_size());
                for phys in flat {
                    let clamped = phys.clamp(c.lower_limit, c.upper_limit);
                    let raw = cm.map(|m| m.physical_to_raw(clamped)).unwrap_or(clamped);
                    vbuf.extend_from_slice(&dt.encode_raw(raw, bo));
                }
                patches.push((cur_addr, vbuf));
                Ok(patches)
            }
            _ => Err(A2lError::Codec(format!(
                "Value variant does not match characteristic '{}' type {:?}",
                name, c.char_type
            ))),
        }
    }

    fn read_opt_count(
        &self,
        img: &HexImage,
        addr: u32,
        field: Option<&RecordLayoutField>,
        max_pts: usize,
        bo: XcpByteOrder,
    ) -> (u32, usize) {
        if let Some(f) = field {
            let sz = f.datatype.byte_size();
            let count = img
                .read_bytes(addr, sz)
                .and_then(|b| f.datatype.decode_raw(&b, bo))
                .map(|v| (v.round() as usize).clamp(1, max_pts))
                .unwrap_or(max_pts);
            (addr.wrapping_add(sz as u32), count)
        } else {
            (addr, max_pts)
        }
    }

    fn resolve_external_or_fixed_axis(
        &self,
        a: &AxisDescr,
        fallback_len: usize,
        img: &HexImage,
        default_bo: XcpByteOrder,
    ) -> (Vec<f64>, String, bool) {
        let ax_cm = self.compu_methods.get(&a.compu_method);
        let unit = ax_cm.map(|m| m.unit.clone()).unwrap_or_default();

        if a.attribute.eq_ignore_ascii_case("COM_AXIS") {
            if let Some(ref_name) = &a.axis_pts_ref {
                if let Some(ap) = self.axis_pts.get(ref_name) {
                    let bo = ap.byte_order.unwrap_or(default_bo);
                    let rl = self.record_layouts.get(&ap.deposit);
                    let (start_addr, count) = self.read_opt_count(
                        img,
                        ap.address,
                        rl.and_then(|r| r.no_axis_pts_x.as_ref()),
                        ap.max_axis_pts.max(1),
                        bo,
                    );
                    let ap_dt = rl
                        .and_then(|r| r.axis_pts_x.as_ref().or(r.fnc_values.as_ref()))
                        .map(|f| f.datatype)
                        .unwrap_or(A2lDataType::Uword);
                    let ap_cm = self.compu_methods.get(&ap.compu_method).or(ax_cm);
                    let esz = ap_dt.byte_size();
                    if let Some(bytes) = img.read_bytes(start_addr, count * esz) {
                        let mut pts = Vec::with_capacity(count);
                        for i in 0..count {
                            let raw = ap_dt.decode_raw(&bytes[i * esz..(i + 1) * esz], bo).unwrap_or(i as f64);
                            pts.push(ap_cm.map(|m| m.raw_to_physical(raw)).unwrap_or(raw));
                        }
                        return (pts, ap_cm.map(|m| m.unit.clone()).unwrap_or(unit), true);
                    }
                }
            }
        }

        if !a.fix_axis_par_list.is_empty() {
            return (a.fix_axis_par_list.clone(), unit, false);
        }
        if let Some((offset, dist, num)) = a.fix_axis_par_dist {
            let pts: Vec<f64> = (0..num).map(|i| offset + (i as f64) * dist).collect();
            return (pts, unit, false);
        }
        if let Some((offset, shift, num)) = a.fix_axis_par {
            let step = 2f64.powi(shift);
            let pts: Vec<f64> = (0..num).map(|i| offset + (i as f64) * step).collect();
            return (pts, unit, false);
        }
        ((0..fallback_len).map(|i| i as f64).collect(), unit, false)
    }

    fn encode_com_axis_patch(
        &self,
        a: &AxisDescr,
        axis_vals: &[f64],
        default_bo: XcpByteOrder,
    ) -> Option<(u32, Vec<u8>)> {
        let ref_name = a.axis_pts_ref.as_ref()?;
        let ap = self.axis_pts.get(ref_name)?;
        let bo = ap.byte_order.unwrap_or(default_bo);
        let rl = self.record_layouts.get(&ap.deposit);
        let mut start_addr = ap.address;
        if let Some(f) = rl.and_then(|r| r.no_axis_pts_x.as_ref()) {
            start_addr = start_addr.wrapping_add(f.datatype.byte_size() as u32);
        }
        let ap_dt = rl
            .and_then(|r| r.axis_pts_x.as_ref().or(r.fnc_values.as_ref()))
            .map(|f| f.datatype)
            .unwrap_or(A2lDataType::Uword);
        let ap_cm = self.compu_methods.get(&ap.compu_method).or_else(|| self.compu_methods.get(&a.compu_method));
        let count = axis_vals.len().min(ap.max_axis_pts);
        let mut buf = Vec::with_capacity(count * ap_dt.byte_size());
        for &v in axis_vals.iter().take(count) {
            let raw = ap_cm.map(|m| m.physical_to_raw(v)).unwrap_or(v);
            buf.extend_from_slice(&ap_dt.encode_raw(raw, bo));
        }
        Some((start_addr, buf))
    }
}

// ---------------------------------------------------------------------------
// Zero-Allocation Case-Insensitive Wildcard (`*`, `?`) & Substring Search
// ---------------------------------------------------------------------------

#[inline]
fn matches_symbol_tokens(tokens: &[(&[u8], bool)], name: &str, desc: &str) -> bool {
    let nb = name.as_bytes();
    let db = desc.as_bytes();
    for &(tok, is_glob) in tokens {
        let hit = if is_glob {
            wildcard_match_ci(tok, nb) || (!db.is_empty() && wildcard_match_ci(tok, db))
        } else {
            contains_ascii_ci(nb, tok) || (!db.is_empty() && contains_ascii_ci(db, tok))
        };
        if !hit {
            return false;
        }
    }
    true
}

/// Zero-allocation case-insensitive ASCII glob matcher supporting `*` (0..N chars) and `?` (1 char).
pub fn wildcard_match_ci(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < text.len() {
        if p < pattern.len()
            && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&text[t]))
        {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(sp) = star_idx {
            p = sp + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// Zero-allocation case-insensitive ASCII substring search.
#[inline]
fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0].to_ascii_lowercase();
    let end = haystack.len() - needle.len();
    for i in 0..=end {
        if haystack[i].to_ascii_lowercase() == first {
            if haystack[i..i + needle.len()].eq_ignore_ascii_case(needle) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// A2L Tokenizer & Recursive-Descent Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Tok {
    Word(String),
    Str(String),
}

impl Tok {
    fn as_str(&self) -> &str {
        match self {
            Tok::Word(s) | Tok::Str(s) => s.as_str(),
        }
    }
}

fn tokenize_a2l(text: &str) -> Vec<Tok> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut out = Vec::with_capacity(len / 8);

    while i < len {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // C-style block comment /* ... */
        if c == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Line comment // ...
        if c == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Quoted string
        if c == b'"' {
            i += 1;
            let mut s = String::new();
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    s.push(bytes[i + 1] as char);
                    i += 2;
                } else if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        s.push('"');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    s.push(bytes[i] as char);
                    i += 1;
                }
            }
            out.push(Tok::Str(s));
            continue;
        }
        // Regular token
        let start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'"' {
            if bytes[i] == b'/' && i + 1 < len && (bytes[i + 1] == b'*' || bytes[i + 1] == b'/') {
                break;
            }
            i += 1;
        }
        if i > start {
            out.push(Tok::Word(text[start..i].to_string()));
        }
    }
    out
}

fn parse_u32_tok(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u32>().ok()
    }
}

fn parse_u64_tok(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u64>().ok()
    }
}

fn parse_f64_tok(s: &str) -> Option<f64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok().map(|v| v as f64)
    } else {
        t.parse::<f64>().ok()
    }
}

struct A2lParser {
    tokens: Vec<Tok>,
    pos: usize,
    db: A2lDatabase,
    compu_tabs: HashMap<String, (bool, Vec<(f64, f64)>)>,
    compu_vtabs: HashMap<String, (BTreeMap<i64, String>, Option<String>)>,
    compu_vtab_ranges: HashMap<String, (Vec<(f64, f64, String)>, Option<String>)>,
    pending_compu_refs: Vec<(String, String)>,
    group_members: Vec<(String, Vec<String>, Vec<String>)>,
}

impl A2lParser {
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(|t| t.as_str())
    }

    fn next_tok(&mut self) -> Option<String> {
        let s = self.tokens.get(self.pos)?.as_str().to_string();
        self.pos += 1;
        Some(s)
    }

    fn is_end_of(&self, block: &str) -> bool {
        self.tokens.get(self.pos).map(|t| t.as_str()) == Some("/end")
            && self
                .tokens
                .get(self.pos + 1)
                .map(|t| t.as_str().eq_ignore_ascii_case(block))
                .unwrap_or(false)
    }

    fn consume_end(&mut self, block: &str) {
        if self.is_end_of(block) {
            self.pos += 2;
        }
    }

    fn skip_block(&mut self, block: &str) {
        let mut depth = 1usize;
        while self.pos < self.tokens.len() && depth > 0 {
            let cur = self.tokens[self.pos].as_str();
            if cur == "/begin" {
                if let Some(name) = self.tokens.get(self.pos + 1) {
                    if name.as_str().eq_ignore_ascii_case(block) {
                        depth += 1;
                    }
                }
                self.pos += 2;
            } else if cur == "/end" {
                if let Some(name) = self.tokens.get(self.pos + 1) {
                    if name.as_str().eq_ignore_ascii_case(block) {
                        depth -= 1;
                    }
                }
                self.pos += 2;
            } else {
                self.pos += 1;
            }
        }
    }

    fn parse_root(&mut self) {
        while self.pos < self.tokens.len() {
            if self.peek() == Some("/begin") {
                self.pos += 1;
                let Some(block) = self.next_tok() else { break };
                match block.to_ascii_uppercase().as_str() {
                    "PROJECT" => {
                        self.db.project_name = self.next_tok().unwrap_or_default();
                        let _desc = self.next_tok();
                    }
                    "MODULE" => {
                        self.db.module_name = self.next_tok().unwrap_or_default();
                        let _desc = self.next_tok();
                    }
                    "MOD_COMMON" => self.parse_mod_common(),
                    "MOD_PAR" => self.parse_mod_par(),
                    "IF_DATA" => self.parse_if_data_root(),
                    "MEASUREMENT" => self.parse_measurement(),
                    "CHARACTERISTIC" => self.parse_characteristic(),
                    "AXIS_PTS" => self.parse_axis_pts(),
                    "COMPU_METHOD" => self.parse_compu_method(),
                    "COMPU_TAB" => self.parse_compu_tab(),
                    "COMPU_VTAB" => self.parse_compu_vtab(),
                    "COMPU_VTAB_RANGE" => self.parse_compu_vtab_range(),
                    "RECORD_LAYOUT" => self.parse_record_layout(),
                    "GROUP" | "FUNCTION" => self.parse_group(&block),
                    _ => self.skip_block(&block),
                }
            } else {
                self.pos += 1;
            }
        }
    }

    fn parse_mod_common(&mut self) {
        let _comment = self.next_tok();
        while self.pos < self.tokens.len() && !self.is_end_of("MOD_COMMON") {
            let tok = self.next_tok().unwrap_or_default();
            if tok.eq_ignore_ascii_case("BYTE_ORDER") {
                if let Some(bo) = self.next_tok() {
                    if bo.eq_ignore_ascii_case("MSB_FIRST") {
                        self.db.default_byte_order = XcpByteOrder::Motorola;
                    } else {
                        self.db.default_byte_order = XcpByteOrder::Intel;
                    }
                }
            } else if tok == "/begin" {
                if let Some(sub) = self.next_tok() {
                    self.skip_block(&sub);
                }
            }
        }
        self.consume_end("MOD_COMMON");
    }

    fn parse_mod_par(&mut self) {
        let _comment = self.next_tok();
        while self.pos < self.tokens.len() && !self.is_end_of("MOD_PAR") {
            let tok = self.next_tok().unwrap_or_default();
            if tok.eq_ignore_ascii_case("EPK") {
                self.db.epk = self.next_tok();
            } else if tok == "/begin" {
                let Some(sub) = self.next_tok() else { break };
                if sub.eq_ignore_ascii_case("MEMORY_SEGMENT") {
                    self.parse_memory_segment();
                } else {
                    self.skip_block(&sub);
                }
            }
        }
        self.consume_end("MOD_PAR");
    }

    fn parse_memory_segment(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let description = self.next_tok().unwrap_or_default();
        let prg_type = self.next_tok().unwrap_or_default();
        let memory_type = self.next_tok().unwrap_or_default();
        let _attribute = self.next_tok();
        let address = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0);
        let size = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0);
        while self.pos < self.tokens.len() && !self.is_end_of("MEMORY_SEGMENT") {
            if self.peek() == Some("/begin") {
                self.pos += 1;
                if let Some(sub) = self.next_tok() {
                    self.skip_block(&sub);
                }
            } else {
                self.pos += 1;
            }
        }
        self.consume_end("MEMORY_SEGMENT");
        self.db.memory_segments.push(MemorySegment {
            name,
            description,
            prg_type,
            memory_type,
            address,
            size,
        });
    }

    fn parse_if_data_root(&mut self) {
        let proto = self.next_tok().unwrap_or_default();
        if !proto.to_ascii_uppercase().starts_with("XCP") {
            self.skip_block("IF_DATA");
            return;
        }
        let mut params = self.db.xcp_params.take().unwrap_or_default();
        while self.pos < self.tokens.len() && !self.is_end_of("IF_DATA") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "CAN_ID_MASTER" => {
                    if let Some(v) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        if (v & 0x8000_0000) != 0 {
                            params.is_extended = true;
                            params.master_can_id = Some(v & 0x1FFF_FFFF);
                        } else {
                            params.master_can_id = Some(v);
                        }
                    }
                }
                "CAN_ID_SLAVE" => {
                    if let Some(v) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        if (v & 0x8000_0000) != 0 {
                            params.is_extended = true;
                            params.slave_can_id = Some(v & 0x1FFF_FFFF);
                        } else {
                            params.slave_can_id = Some(v);
                        }
                    }
                }
                "CAN_ID_BROADCAST" => {
                    if let Some(v) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        params.broadcast_can_id = Some(v & 0x1FFF_FFFF);
                    }
                }
                "MAX_DLC_REQUIRED" => {
                    params.max_dlc_required = true;
                }
                "CAN_FD" => {
                    params.is_fd = true;
                }
                "MAX_CTO" => {
                    if let Some(v) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        params.max_cto = Some(v.min(64) as u8);
                    }
                }
                "MAX_DTO" => {
                    if let Some(v) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        params.max_dto = Some(v.min(64) as u8);
                    }
                }
                "BYTE_ORDER_MSB_FIRST" => params.byte_order = Some(XcpByteOrder::Motorola),
                "BYTE_ORDER_MSB_LAST" => params.byte_order = Some(XcpByteOrder::Intel),
                "ADDRESS_GRANULARITY_BYTE" => params.addr_granularity = Some(1),
                "ADDRESS_GRANULARITY_WORD" => params.addr_granularity = Some(2),
                "ADDRESS_GRANULARITY_DWORD" => params.addr_granularity = Some(4),
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        if sub.eq_ignore_ascii_case("EVENT") {
                            if let Some(ev) = self.parse_xcp_event_block() {
                                params.events.push(ev);
                            }
                        } else if sub.eq_ignore_ascii_case("PROTOCOL_LAYER") {
                            // Protocol layer fields: version, T1..T7, MAX_CTO, MAX_DTO
                            let mut nums = Vec::new();
                            while self.pos < self.tokens.len() && !self.is_end_of("PROTOCOL_LAYER") {
                                let t = self.next_tok().unwrap_or_default();
                                if t.eq_ignore_ascii_case("BYTE_ORDER_MSB_FIRST") {
                                    params.byte_order = Some(XcpByteOrder::Motorola);
                                } else if t.eq_ignore_ascii_case("BYTE_ORDER_MSB_LAST") {
                                    params.byte_order = Some(XcpByteOrder::Intel);
                                } else if let Some(n) = parse_u32_tok(&t) {
                                    nums.push(n);
                                }
                            }
                            if nums.len() >= 10 {
                                params.max_cto = Some(nums[8].min(64) as u8);
                                params.max_dto = Some(nums[9].min(64) as u8);
                            }
                            self.consume_end("PROTOCOL_LAYER");
                        } else if sub.eq_ignore_ascii_case("CAN_FD") {
                            params.is_fd = true;
                        }
                    }
                }
                _ => {}
            }
        }
        self.consume_end("IF_DATA");
        self.db.xcp_params = Some(params);
    }

    fn parse_xcp_event_block(&mut self) -> Option<DaqEventChannel> {
        let name = self.next_tok()?;
        let short_name = self.next_tok().unwrap_or_else(|| name.clone());
        let channel = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as u16;
        let _dir = self.next_tok();
        let max_daq_list = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u8;
        let time_cycle = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(10) as u8;
        let time_unit = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(6) as u8;
        while self.pos < self.tokens.len() && !self.is_end_of("EVENT") {
            self.pos += 1;
        }
        self.consume_end("EVENT");
        let unit_ms = match time_unit {
            0 => 1e-6,  // 1ns
            1 => 1e-5,  // 10ns
            2 => 1e-4,  // 100ns
            3 => 1e-3,  // 1us
            4 => 1e-2,  // 10us
            5 => 0.1,   // 100us
            6 => 1.0,   // 1ms
            7 => 10.0,  // 10ms
            8 => 100.0, // 100ms
            9 => 1000.0,
            _ => 1.0,
        };
        Some(DaqEventChannel {
            channel,
            name,
            short_name,
            time_cycle,
            time_unit,
            max_daq_list,
            period_ms: (time_cycle as f64) * unit_ms,
        })
    }

    fn parse_measurement(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let description = self.next_tok().unwrap_or_default();
        let dt_tok = self.next_tok().unwrap_or_default();
        let datatype = A2lDataType::from_str_token(&dt_tok).unwrap_or(A2lDataType::Uword);
        let compu_method = self.next_tok().unwrap_or_default();
        let _resolution = self.next_tok();
        let _accuracy = self.next_tok();
        let lower_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(-1e9);
        let upper_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1e9);

        let mut address = 0u32;
        let mut address_ext = 0u8;
        let mut bit_mask = None;
        let mut matrix_dim = Vec::new();
        let mut byte_order = None;
        let mut format = None;
        let mut unit = String::new();
        let mut default_event_channel = None;

        while self.pos < self.tokens.len() && !self.is_end_of("MEASUREMENT") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "ECU_ADDRESS" => {
                    address = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0);
                }
                "ECU_ADDRESS_EXTENSION" => {
                    address_ext = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as u8;
                }
                "BIT_MASK" => {
                    bit_mask = self.next_tok().and_then(|s| parse_u64_tok(&s));
                }
                "BYTE_ORDER" => {
                    if let Some(b) = self.next_tok() {
                        byte_order = Some(if b.eq_ignore_ascii_case("MSB_FIRST") {
                            XcpByteOrder::Motorola
                        } else {
                            XcpByteOrder::Intel
                        });
                    }
                }
                "FORMAT" => format = self.next_tok(),
                "PHYS_UNIT" => unit = self.next_tok().unwrap_or_default(),
                "ARRAY_SIZE" => {
                    if let Some(n) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                        matrix_dim = vec![n as usize];
                    }
                }
                "MATRIX_DIM" => {
                    matrix_dim.clear();
                    while let Some(p) = self.peek() {
                        if let Some(n) = parse_u32_tok(p) {
                            matrix_dim.push(n as usize);
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        if sub.eq_ignore_ascii_case("IF_DATA") {
                            while self.pos < self.tokens.len() && !self.is_end_of("IF_DATA") {
                                let t = self.next_tok().unwrap_or_default();
                                if t.eq_ignore_ascii_case("FIXED_EVENT_LIST")
                                    || t.eq_ignore_ascii_case("DEFAULT_EVENT_LIST")
                                {
                                    // Look for EVENT <num>
                                    while self.pos < self.tokens.len()
                                        && !self.is_end_of("IF_DATA")
                                        && self.peek().map(|p| p != "/end").unwrap_or(false)
                                    {
                                        let et = self.next_tok().unwrap_or_default();
                                        if et.eq_ignore_ascii_case("EVENT") {
                                            if let Some(ev) = self.next_tok().and_then(|s| parse_u32_tok(&s)) {
                                                default_event_channel = Some(ev as u16);
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                            self.consume_end("IF_DATA");
                        } else {
                            self.skip_block(&sub);
                        }
                    }
                }
                _ => {}
            }
        }
        self.consume_end("MEASUREMENT");

        if !name.is_empty() {
            if !self.db.measurements.contains_key(&name) {
                self.db.measurement_order.push(name.clone());
            }
            self.db.measurements.insert(
                name.clone(),
                MeasurementDef {
                    name,
                    description,
                    datatype,
                    compu_method,
                    address,
                    address_ext,
                    bit_mask,
                    lower_limit,
                    upper_limit,
                    matrix_dim,
                    byte_order,
                    format,
                    unit,
                    default_event_channel,
                    groups: Vec::new(),
                },
            );
        }
    }

    fn parse_characteristic(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let description = self.next_tok().unwrap_or_default();
        let type_tok = self.next_tok().unwrap_or_default();
        let char_type = match type_tok.to_ascii_uppercase().as_str() {
            "VAL_BLK" => CharacteristicType::ValBlk,
            "CURVE" => CharacteristicType::Curve,
            "MAP" => CharacteristicType::Map,
            "CUBOID" => CharacteristicType::Cuboid,
            "ASCII" => CharacteristicType::Ascii,
            _ => CharacteristicType::Value,
        };
        let address = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0);
        let deposit = self.next_tok().unwrap_or_default();
        let _max_diff = self.next_tok();
        let compu_method = self.next_tok().unwrap_or_default();
        let lower_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(-1e9);
        let upper_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1e9);

        let mut address_ext = 0u8;
        let mut bit_mask = None;
        let mut matrix_dim = Vec::new();
        let mut number = None;
        let mut byte_order = None;
        let mut format = None;
        let mut unit = String::new();
        let mut read_only = false;
        let mut axes = Vec::new();

        while self.pos < self.tokens.len() && !self.is_end_of("CHARACTERISTIC") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "ECU_ADDRESS_EXTENSION" => {
                    address_ext = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as u8;
                }
                "BIT_MASK" => bit_mask = self.next_tok().and_then(|s| parse_u64_tok(&s)),
                "NUMBER" => number = self.next_tok().and_then(|s| parse_u32_tok(&s)).map(|n| n as usize),
                "MATRIX_DIM" => {
                    matrix_dim.clear();
                    while let Some(p) = self.peek() {
                        if let Some(n) = parse_u32_tok(p) {
                            matrix_dim.push(n as usize);
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                "BYTE_ORDER" => {
                    if let Some(b) = self.next_tok() {
                        byte_order = Some(if b.eq_ignore_ascii_case("MSB_FIRST") {
                            XcpByteOrder::Motorola
                        } else {
                            XcpByteOrder::Intel
                        });
                    }
                }
                "FORMAT" => format = self.next_tok(),
                "PHYS_UNIT" => unit = self.next_tok().unwrap_or_default(),
                "READ_ONLY" => read_only = true,
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        if sub.eq_ignore_ascii_case("AXIS_DESCR") {
                            axes.push(self.parse_axis_descr());
                        } else {
                            self.skip_block(&sub);
                        }
                    }
                }
                _ => {}
            }
        }
        self.consume_end("CHARACTERISTIC");

        if !name.is_empty() {
            if !self.db.characteristics.contains_key(&name) {
                self.db.characteristic_order.push(name.clone());
            }
            self.db.characteristics.insert(
                name.clone(),
                CharacteristicDef {
                    name,
                    description,
                    char_type,
                    address,
                    address_ext,
                    deposit,
                    compu_method,
                    lower_limit,
                    upper_limit,
                    bit_mask,
                    matrix_dim,
                    number,
                    byte_order,
                    format,
                    unit,
                    read_only,
                    axes,
                    groups: Vec::new(),
                },
            );
        }
    }

    fn parse_axis_descr(&mut self) -> AxisDescr {
        let attribute = self.next_tok().unwrap_or_default();
        let input_quantity = self.next_tok().unwrap_or_default();
        let compu_method = self.next_tok().unwrap_or_default();
        let max_axis_pts = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as usize;
        let lower_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(-1e9);
        let upper_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1e9);

        let mut axis_pts_ref = None;
        let mut fix_axis_par = None;
        let mut fix_axis_par_dist = None;
        let mut fix_axis_par_list = Vec::new();

        while self.pos < self.tokens.len() && !self.is_end_of("AXIS_DESCR") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "AXIS_PTS_REF" => axis_pts_ref = self.next_tok(),
                "FIX_AXIS_PAR" => {
                    let off = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let sh = self.next_tok().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
                    let n = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(max_axis_pts as u32) as usize;
                    fix_axis_par = Some((off, sh, n));
                }
                "FIX_AXIS_PAR_DIST" => {
                    let off = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let dist = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1.0);
                    let n = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(max_axis_pts as u32) as usize;
                    fix_axis_par_dist = Some((off, dist, n));
                }
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        if sub.eq_ignore_ascii_case("FIX_AXIS_PAR_LIST") {
                            while self.pos < self.tokens.len() && !self.is_end_of("FIX_AXIS_PAR_LIST") {
                                if let Some(v) = self.next_tok().and_then(|s| parse_f64_tok(&s)) {
                                    fix_axis_par_list.push(v);
                                }
                            }
                            self.consume_end("FIX_AXIS_PAR_LIST");
                        } else {
                            self.skip_block(&sub);
                        }
                    }
                }
                _ => {}
            }
        }
        self.consume_end("AXIS_DESCR");

        AxisDescr {
            attribute,
            input_quantity,
            compu_method,
            max_axis_pts,
            lower_limit,
            upper_limit,
            axis_pts_ref,
            fix_axis_par,
            fix_axis_par_dist,
            fix_axis_par_list,
        }
    }

    fn parse_axis_pts(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let description = self.next_tok().unwrap_or_default();
        let address = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0);
        let _input_qty = self.next_tok();
        let deposit = self.next_tok().unwrap_or_default();
        let _max_diff = self.next_tok();
        let compu_method = self.next_tok().unwrap_or_default();
        let max_axis_pts = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as usize;
        let lower_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(-1e9);
        let upper_limit = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1e9);

        let mut address_ext = 0u8;
        let mut byte_order = None;
        while self.pos < self.tokens.len() && !self.is_end_of("AXIS_PTS") {
            let tok = self.next_tok().unwrap_or_default();
            if tok.eq_ignore_ascii_case("ECU_ADDRESS_EXTENSION") {
                address_ext = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as u8;
            } else if tok.eq_ignore_ascii_case("BYTE_ORDER") {
                if let Some(b) = self.next_tok() {
                    byte_order = Some(if b.eq_ignore_ascii_case("MSB_FIRST") {
                        XcpByteOrder::Motorola
                    } else {
                        XcpByteOrder::Intel
                    });
                }
            } else if tok == "/begin" {
                if let Some(sub) = self.next_tok() {
                    self.skip_block(&sub);
                }
            }
        }
        self.consume_end("AXIS_PTS");
        if !name.is_empty() {
            self.db.axis_pts.insert(
                name.clone(),
                AxisPtsDef {
                    name,
                    description,
                    address,
                    address_ext,
                    deposit,
                    compu_method,
                    max_axis_pts,
                    lower_limit,
                    upper_limit,
                    byte_order,
                },
            );
        }
    }

    fn parse_compu_method(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let description = self.next_tok().unwrap_or_default();
        let conv_type = self.next_tok().unwrap_or_default();
        let format = self.next_tok().unwrap_or_default();
        let unit = self.next_tok().unwrap_or_default();

        let mut conversion = CompuConversion::Identical;
        while self.pos < self.tokens.len() && !self.is_end_of("COMPU_METHOD") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "COEFFS" => {
                    let a = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let b = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1.0);
                    let c = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let d = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let e = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    let f = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1.0);
                    conversion = CompuConversion::RatFunc { a, b, c, d, e, f };
                }
                "COEFFS_LINEAR" => {
                    let factor = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(1.0);
                    let offset = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
                    conversion = CompuConversion::Linear { factor, offset };
                }
                "COMPU_TAB_REF" => {
                    if let Some(ref_name) = self.next_tok() {
                        self.pending_compu_refs.push((name.clone(), ref_name));
                    }
                }
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        if sub.eq_ignore_ascii_case("FORMULA") {
                            let formula = self.next_tok().unwrap_or_default();
                            conversion = CompuConversion::Form { formula };
                            self.skip_block("FORMULA");
                        } else {
                            self.skip_block(&sub);
                        }
                    }
                }
                _ => {}
            }
        }
        self.consume_end("COMPU_METHOD");

        let _ = conv_type;
        if !name.is_empty() {
            self.db.compu_methods.insert(
                name.clone(),
                CompuMethod {
                    name,
                    description,
                    format,
                    unit,
                    conversion,
                },
            );
        }
    }

    fn parse_compu_tab(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let _desc = self.next_tok();
        let kind = self.next_tok().unwrap_or_default();
        let linear = kind.eq_ignore_ascii_case("TAB_INTP");
        let n = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as usize;
        let mut pairs = Vec::with_capacity(n);
        for _ in 0..n {
            if self.is_end_of("COMPU_TAB") {
                break;
            }
            let x = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
            let y = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
            pairs.push((x, y));
        }
        while self.pos < self.tokens.len() && !self.is_end_of("COMPU_TAB") {
            self.pos += 1;
        }
        self.consume_end("COMPU_TAB");
        pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        if !name.is_empty() {
            self.compu_tabs.insert(name, (linear, pairs));
        }
    }

    fn parse_compu_vtab(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let _desc = self.next_tok();
        let _kind = self.next_tok();
        let n = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as usize;
        let mut table = BTreeMap::new();
        for _ in 0..n {
            if self.is_end_of("COMPU_VTAB") {
                break;
            }
            let k = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0).round() as i64;
            let v = self.next_tok().unwrap_or_default();
            table.insert(k, v);
        }
        let mut default_val = None;
        while self.pos < self.tokens.len() && !self.is_end_of("COMPU_VTAB") {
            let tok = self.next_tok().unwrap_or_default();
            if tok.eq_ignore_ascii_case("DEFAULT_VALUE") {
                default_val = self.next_tok();
            }
        }
        self.consume_end("COMPU_VTAB");
        if !name.is_empty() {
            self.compu_vtabs.insert(name, (table, default_val));
        }
    }

    fn parse_compu_vtab_range(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let _desc = self.next_tok();
        let n = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(0) as usize;
        let mut ranges = Vec::with_capacity(n);
        for _ in 0..n {
            if self.is_end_of("COMPU_VTAB_RANGE") {
                break;
            }
            let lo = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
            let hi = self.next_tok().and_then(|s| parse_f64_tok(&s)).unwrap_or(0.0);
            let label = self.next_tok().unwrap_or_default();
            ranges.push((lo, hi, label));
        }
        let mut default_val = None;
        while self.pos < self.tokens.len() && !self.is_end_of("COMPU_VTAB_RANGE") {
            let tok = self.next_tok().unwrap_or_default();
            if tok.eq_ignore_ascii_case("DEFAULT_VALUE") {
                default_val = self.next_tok();
            }
        }
        self.consume_end("COMPU_VTAB_RANGE");
        if !name.is_empty() {
            self.compu_vtab_ranges.insert(name, (ranges, default_val));
        }
    }

    fn parse_record_layout(&mut self) {
        let name = self.next_tok().unwrap_or_default();
        let mut rl = RecordLayout {
            name: name.clone(),
            ..Default::default()
        };
        while self.pos < self.tokens.len() && !self.is_end_of("RECORD_LAYOUT") {
            let tok = self.next_tok().unwrap_or_default();
            match tok.to_ascii_uppercase().as_str() {
                "FNC_VALUES" => {
                    let pos = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u16;
                    let dt = self
                        .next_tok()
                        .and_then(|s| A2lDataType::from_str_token(&s))
                        .unwrap_or(A2lDataType::Uword);
                    let idx_mode = self.next_tok().unwrap_or_default();
                    let _addr_type = self.next_tok();
                    rl.fnc_values = Some(RecordLayoutField {
                        position: pos,
                        datatype: dt,
                        column_dir: idx_mode.eq_ignore_ascii_case("COLUMN_DIR"),
                    });
                }
                "NO_AXIS_PTS_X" => {
                    let pos = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u16;
                    let dt = self
                        .next_tok()
                        .and_then(|s| A2lDataType::from_str_token(&s))
                        .unwrap_or(A2lDataType::Uword);
                    rl.no_axis_pts_x = Some(RecordLayoutField {
                        position: pos,
                        datatype: dt,
                        column_dir: false,
                    });
                }
                "NO_AXIS_PTS_Y" => {
                    let pos = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u16;
                    let dt = self
                        .next_tok()
                        .and_then(|s| A2lDataType::from_str_token(&s))
                        .unwrap_or(A2lDataType::Uword);
                    rl.no_axis_pts_y = Some(RecordLayoutField {
                        position: pos,
                        datatype: dt,
                        column_dir: false,
                    });
                }
                "AXIS_PTS_X" => {
                    let pos = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u16;
                    let dt = self
                        .next_tok()
                        .and_then(|s| A2lDataType::from_str_token(&s))
                        .unwrap_or(A2lDataType::Uword);
                    let _idx = self.next_tok();
                    let _addr = self.next_tok();
                    rl.axis_pts_x = Some(RecordLayoutField {
                        position: pos,
                        datatype: dt,
                        column_dir: false,
                    });
                }
                "AXIS_PTS_Y" => {
                    let pos = self.next_tok().and_then(|s| parse_u32_tok(&s)).unwrap_or(1) as u16;
                    let dt = self
                        .next_tok()
                        .and_then(|s| A2lDataType::from_str_token(&s))
                        .unwrap_or(A2lDataType::Uword);
                    let _idx = self.next_tok();
                    let _addr = self.next_tok();
                    rl.axis_pts_y = Some(RecordLayoutField {
                        position: pos,
                        datatype: dt,
                        column_dir: false,
                    });
                }
                "/BEGIN" => {
                    if let Some(sub) = self.next_tok() {
                        self.skip_block(&sub);
                    }
                }
                _ => {}
            }
        }
        self.consume_end("RECORD_LAYOUT");
        if !name.is_empty() {
            self.db.record_layouts.insert(name, rl);
        }
    }

    fn parse_group(&mut self, block_name: &str) {
        let name = self.next_tok().unwrap_or_default();
        let _desc = self.next_tok();
        let mut meas_refs = Vec::new();
        let mut char_refs = Vec::new();
        while self.pos < self.tokens.len() && !self.is_end_of(block_name) {
            if self.peek() == Some("/begin") {
                self.pos += 1;
                let Some(sub) = self.next_tok() else { break };
                match sub.to_ascii_uppercase().as_str() {
                    "REF_MEASUREMENT" | "IN_MEASUREMENT" | "OUT_MEASUREMENT" | "LOC_MEASUREMENT" => {
                        while self.pos < self.tokens.len() && !self.is_end_of(&sub) {
                            if let Some(m) = self.next_tok() {
                                meas_refs.push(m);
                            }
                        }
                        self.consume_end(&sub);
                    }
                    "REF_CHARACTERISTIC" | "DEF_CHARACTERISTIC" => {
                        while self.pos < self.tokens.len() && !self.is_end_of(&sub) {
                            if let Some(c) = self.next_tok() {
                                char_refs.push(c);
                            }
                        }
                        self.consume_end(&sub);
                    }
                    _ => self.skip_block(&sub),
                }
            } else {
                self.pos += 1;
            }
        }
        self.consume_end(block_name);
        if !name.is_empty() && (!meas_refs.is_empty() || !char_refs.is_empty()) {
            self.group_members.push((name, meas_refs, char_refs));
        }
    }

    fn finalize(&mut self) {
        // Resolve COMPU_TAB_REF links
        for (cm_name, tab_name) in std::mem::take(&mut self.pending_compu_refs) {
            if let Some(cm) = self.db.compu_methods.get_mut(&cm_name) {
                if let Some((table, def_val)) = self.compu_vtabs.get(&tab_name) {
                    cm.conversion = CompuConversion::TabVerb {
                        table: table.clone(),
                        default_value: def_val.clone(),
                    };
                } else if let Some((ranges, def_val)) = self.compu_vtab_ranges.get(&tab_name) {
                    cm.conversion = CompuConversion::TabVerbRange {
                        ranges: ranges.clone(),
                        default_value: def_val.clone(),
                    };
                } else if let Some((linear, pairs)) = self.compu_tabs.get(&tab_name) {
                    cm.conversion = if *linear {
                        CompuConversion::TabIntp { pairs: pairs.clone() }
                    } else {
                        CompuConversion::TabNointp { pairs: pairs.clone() }
                    };
                }
            }
        }

        // Propagate group memberships
        let mut group_set = std::collections::BTreeSet::new();
        for (gname, mrefs, crefs) in std::mem::take(&mut self.group_members) {
            group_set.insert(gname.clone());
            for m in mrefs {
                if let Some(md) = self.db.measurements.get_mut(&m) {
                    if !md.groups.contains(&gname) {
                        md.groups.push(gname.clone());
                    }
                }
            }
            for c in crefs {
                if let Some(cd) = self.db.characteristics.get_mut(&c) {
                    if !cd.groups.contains(&gname) {
                        cd.groups.push(gname.clone());
                    }
                }
            }
        }
        self.db.groups = group_set.into_iter().collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_A2L: &str = r#"
ASAP2_VERSION 1 71
/begin PROJECT DemoInv "Inverter Demo"
  /begin MODULE INV_IFX440A "Main Module"
    /begin MOD_COMMON ""
      BYTE_ORDER MSB_LAST
    /end MOD_COMMON
    /begin MOD_PAR ""
      EPK "INV_V2_SIGN_1"
      /begin MEMORY_SEGMENT CalSeg "Calibration" DATA FLASH INTERN 0x80020000 0x1000 -1 -1 -1 -1 -1
      /end MEMORY_SEGMENT
    /end MOD_PAR
    /begin IF_DATA XCP
      /begin PROTOCOL_LAYER 0x0100 0x07D0 0x2710 0x00 0x00 0x00 0x00 0x00 0x08 0x08 BYTE_ORDER_MSB_LAST ADDRESS_GRANULARITY_BYTE /end PROTOCOL_LAYER
      /begin DAQ
        /begin EVENT "10ms_Task" "10ms" 0x00 DAQ 0xFF 0x0A 0x06 0x00 /end EVENT
      /end DAQ
      /begin XCP_ON_CAN
        CAN_ID_MASTER 0x600
        CAN_ID_SLAVE 0x601
      /end XCP_ON_CAN
    /end IF_DATA
    /begin COMPU_METHOD CM_Nm "Torque" RAT_FUNC "%6.2" "Nm"
      COEFFS 0 100 0 0 0 1
    /end COMPU_METHOD
    /begin COMPU_METHOD CM_State "State" TAB_VERB "%s" ""
      COMPU_TAB_REF VTAB_State
    /end COMPU_METHOD
    /begin COMPU_VTAB VTAB_State "" TAB_VERB 2
      0 "INIT"
      1 "DRIVE"
    /end COMPU_VTAB
    /begin RECORD_LAYOUT RL_F32
      FNC_VALUES 1 FLOAT32_IEEE ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT RL_CURVE_S16
      AXIS_PTS_X 1 SWORD INDEX_INCR DIRECT
      FNC_VALUES 2 SWORD ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin RECORD_LAYOUT RL_MAP_S16
      AXIS_PTS_X 1 SWORD INDEX_INCR DIRECT
      AXIS_PTS_Y 2 SWORD INDEX_INCR DIRECT
      FNC_VALUES 3 SWORD ROW_DIR DIRECT
    /end RECORD_LAYOUT
    /begin MEASUREMENT tqEm "Motor torque" SWORD CM_Nm 0 0 -500 500
      ECU_ADDRESS 0x70001000
    /end MEASUREMENT
    /begin MEASUREMENT stOper "Op state" UBYTE CM_State 0 0 0 255
      ECU_ADDRESS 0x70001004
    /end MEASUREMENT
    /begin CHARACTERISTIC Gain_C "Gain" VALUE 0x80020000 RL_F32 0 NO_COMPU_METHOD 0 100
    /end CHARACTERISTIC
    /begin CHARACTERISTIC TrqLimit_CUR "Torque curve" CURVE 0x80020010 RL_CURVE_S16 0 CM_Nm -500 500
      /begin AXIS_DESCR STD_AXIS NO_INPUT_QUANTITY NO_COMPU_METHOD 3 0 10000 /end AXIS_DESCR
    /end CHARACTERISTIC
    /begin CHARACTERISTIC Eff_MAP "Efficiency map" MAP 0x80020040 RL_MAP_S16 0 NO_COMPU_METHOD 0 100
      /begin AXIS_DESCR STD_AXIS NO_INPUT_QUANTITY NO_COMPU_METHOD 2 0 1000 /end AXIS_DESCR
      /begin AXIS_DESCR STD_AXIS NO_INPUT_QUANTITY NO_COMPU_METHOD 2 0 500 /end AXIS_DESCR
    /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#;

    #[test]
    fn test_a2l_parse_and_curve_map_codec() {
        let db = A2lDatabase::parse_str(SAMPLE_A2L).unwrap();
        assert_eq!(db.module_name, "INV_IFX440A");
        assert_eq!(db.epk.as_deref(), Some("INV_V2_SIGN_1"));
        let xp = db.xcp_params.as_ref().unwrap();
        assert_eq!(xp.master_can_id, Some(0x600));
        assert_eq!(xp.slave_can_id, Some(0x601));
        assert_eq!(xp.events.len(), 1);
        assert!((xp.events[0].period_ms - 10.0).abs() < 1e-6);

        let m_tq = db.measurements.get("tqEm").unwrap();
        let (phys, raw, _) = db.decode_measurement(m_tq, &(-125i16).to_le_bytes()).unwrap();
        assert_eq!(raw, -125.0);
        assert!((phys - (-1.25)).abs() < 1e-6);

        let m_st = db.measurements.get("stOper").unwrap();
        let (_, _, txt) = db.decode_measurement(m_st, &[1]).unwrap();
        assert_eq!(txt.as_deref(), Some("DRIVE"));

        let mut img = HexImage::new();
        img.write_bytes(0x8002_0000, &12.5f32.to_le_bytes());
        // Curve: 3 X axis points (0, 1000, 2000) + 3 values (10.00, 20.00, 30.00 Nm -> raw 1000, 2000, 3000)
        let mut cbytes = Vec::new();
        for v in [0i16, 1000, 2000, 1000, 2000, 3000] {
            cbytes.extend_from_slice(&v.to_le_bytes());
        }
        img.write_bytes(0x8002_0010, &cbytes);

        let cv = db.decode_characteristic("TrqLimit_CUR", &img).unwrap();
        match cv {
            CharacteristicValue::Curve { axis_x, values, .. } => {
                assert_eq!(axis_x, vec![0.0, 1000.0, 2000.0]);
                assert_eq!(values, vec![10.0, 20.0, 30.0]);
            }
            _ => panic!("expected curve"),
        }

        // Encode updated MAP and decode back
        let map_val = CharacteristicValue::Map {
            axis_x: vec![100.0, 200.0],
            axis_y: vec![10.0, 20.0],
            values: vec![vec![85.0, 90.0], vec![92.0, 95.0]],
            axis_x_unit: String::new(),
            axis_y_unit: String::new(),
            axis_x_editable: true,
            axis_y_editable: true,
        };
        for (addr, bytes) in db.encode_characteristic_patches("Eff_MAP", &map_val, Some(&img)).unwrap() {
            img.write_bytes(addr, &bytes);
        }
        match db.decode_characteristic("Eff_MAP", &img).unwrap() {
            CharacteristicValue::Map { axis_x, axis_y, values, .. } => {
                assert_eq!(axis_x, vec![100.0, 200.0]);
                assert_eq!(axis_y, vec![10.0, 20.0]);
                assert_eq!(values, vec![vec![85.0, 90.0], vec![92.0, 95.0]]);
            }
            _ => panic!("expected map"),
        }

        // Verify zero-alloc `*` and `?` wildcard symbol search
        let (n1, r1) = db.search_symbols("*_CUR", None, None, 0, 10);
        assert_eq!(n1, 1);
        assert_eq!(r1[0].name, "TrqLimit_CUR");

        let (n2, r2) = db.search_symbols("tq*", Some("measurement"), None, 0, 10);
        assert_eq!(n2, 1);
        assert_eq!(r2[0].name, "tqEm");

        let (n3, r3) = db.search_symbols("*Limit*CUR", Some("characteristic"), None, 0, 10);
        assert_eq!(n3, 1);
        assert_eq!(r3[0].name, "TrqLimit_CUR");

        let (n4, r4) = db.search_symbols("Gain_?", Some("characteristic"), None, 0, 10);
        assert_eq!(n4, 1);
        assert_eq!(r4[0].name, "Gain_C");
    }
}
