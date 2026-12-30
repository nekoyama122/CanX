use serde::{Deserialize, Serialize};

/// CRC-8 SAE-J1850 (poly 0x1D, init 0xFF, xorout 0xFF, non-reflected).
/// Standard check value: `crc8_sae_j1850(b"123456789") == 0x4B`.
pub fn crc8_sae_j1850(data: &[u8]) -> u8 {
    let mut crc: u8 = 0xFF;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x1D;
            } else {
                crc <<= 1;
            }
        }
    }
    crc ^ 0xFF
}

/// CRC-8 AUTOSAR H2F (poly 0x2F, init 0xFF, xorout 0xFF, non-reflected).
/// Standard check value: `crc8_autosar_2f(b"123456789") == 0xDF`.
pub fn crc8_autosar_2f(data: &[u8]) -> u8 {
    let mut crc: u8 = 0xFF;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x2F;
            } else {
                crc <<= 1;
            }
        }
    }
    crc ^ 0xFF
}

/// CRC-16 CCITT-FALSE (poly 0x1021, init 0xFFFF, xorout 0x0000, non-reflected).
/// Standard check value: `crc16_ccitt_false(b"123456789") == 0x29B1`.
pub fn crc16_ccitt_false(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// CRC-32 AUTOSAR E2E Profile 4 (poly 0xF4ACFB13 reflected, init 0xFFFFFFFF, xorout 0xFFFFFFFF).
/// Standard check value: `crc32_p4(b"123456789") == 0x1697D06A`.
pub fn crc32_p4(data: &[u8]) -> u32 {
    const POLY_REFL: u32 = 0xF4AC_FB13u32.reverse_bits();
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ POLY_REFL;
            } else {
                crc >>= 1;
            }
        }
    }
    crc ^ 0xFFFF_FFFF
}

/// Simple bytewise XOR checksum.
pub fn xor_checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |acc, &b| acc ^ b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum E2eProfile {
    /// CRC-8 SAE-J1850, 4-bit counter (0..=14), DataID
    Profile1,
    /// CRC-8 H2F (0x2F), 4-bit counter (0..=15), DataIDList[16]
    Profile2,
    /// CRC-32P4, 16-bit counter, Length + Counter + DataID
    Profile4,
    /// CRC-16 CCITT-FALSE, 8-bit counter (0..=254), DataID
    Profile5,
    /// CRC-16 CCITT-FALSE, 8-bit counter (0..=254), Length + Counter + DataID
    Profile6,
    /// CRC-8 SAE-J1850, 4-bit counter (0..=14), DataID nibbles/16-bit
    Profile11,
    /// Parameterized CRC + bit offsets
    CustomCrc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum E2eDataIdMode {
    #[default]
    All16Bit,
    Alternating,
    Lower8Bit,
    Nibble,
}

fn default_counter_offset_bits() -> usize {
    8
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct E2eConfig {
    pub profile: E2eProfile,
    #[serde(default)]
    pub data_id: u32,
    #[serde(default)]
    pub data_id_list: Vec<u8>,
    #[serde(default)]
    pub data_id_mode: E2eDataIdMode,
    #[serde(default)]
    pub crc_byte_offset: usize,
    #[serde(default = "default_counter_offset_bits")]
    pub counter_bit_offset: usize,
    #[serde(default)]
    pub counter_max: Option<u32>,
    #[serde(default)]
    pub custom_crc_algo: Option<String>,
}

impl E2eConfig {
    pub fn effective_counter_max(&self) -> u32 {
        self.counter_max.unwrap_or(match self.profile {
            E2eProfile::Profile1 | E2eProfile::Profile11 | E2eProfile::CustomCrc => 14,
            E2eProfile::Profile2 => 15,
            E2eProfile::Profile5 | E2eProfile::Profile6 => 254,
            E2eProfile::Profile4 => 65_534,
        })
    }

    pub fn counter_bit_width(&self) -> usize {
        match self.profile {
            E2eProfile::Profile1 | E2eProfile::Profile2 | E2eProfile::Profile11 => 4,
            E2eProfile::Profile5 | E2eProfile::Profile6 => 8,
            E2eProfile::Profile4 => 16,
            E2eProfile::CustomCrc => {
                if self.effective_counter_max() > 15 {
                    8
                } else {
                    4
                }
            }
        }
    }

    pub fn crc_byte_len(&self) -> usize {
        match self.profile {
            E2eProfile::Profile1 | E2eProfile::Profile2 | E2eProfile::Profile11 => 1,
            E2eProfile::Profile5 | E2eProfile::Profile6 => 2,
            E2eProfile::Profile4 => 4,
            E2eProfile::CustomCrc => match self
                .custom_crc_algo
                .as_deref()
                .unwrap_or("j1850")
                .to_ascii_lowercase()
                .as_str()
            {
                "crc16_ccitt" | "crc16" | "ccitt" => 2,
                "crc32_p4" | "crc32" | "p4" => 4,
                _ => 1,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum E2eFault {
    #[default]
    None,
    BadCrc {
        #[serde(default)]
        xor_mask: Option<u8>,
    },
    FreezeCounter,
    JumpCounter {
        delta: i32,
    },
}

#[derive(Debug, Clone, Default)]
pub struct E2eState {
    pub counter: u32,
    pub initialized: bool,
}

fn write_counter_bits(
    payload: &mut [u8],
    bit_offset: usize,
    width: usize,
    value: u32,
) -> Result<(), String> {
    let needed_bytes = (bit_offset + width).div_ceil(8);
    if payload.len() < needed_bytes {
        return Err(format!(
            "E2E counter offset {}+{} exceeds payload len {}",
            bit_offset,
            width,
            payload.len()
        ));
    }
    if width == 16 && bit_offset.is_multiple_of(8) {
        let byte_idx = bit_offset / 8;
        let bytes = (value as u16).to_be_bytes();
        payload[byte_idx] = bytes[0];
        payload[byte_idx + 1] = bytes[1];
        return Ok(());
    }
    for i in 0..width {
        let abs_bit = bit_offset + i;
        let byte_idx = abs_bit / 8;
        let bit_in_byte = abs_bit % 8;
        if ((value >> i) & 1) != 0 {
            payload[byte_idx] |= 1u8 << bit_in_byte;
        } else {
            payload[byte_idx] &= !(1u8 << bit_in_byte);
        }
    }
    Ok(())
}

fn read_counter_bits(payload: &[u8], bit_offset: usize, width: usize) -> Result<u32, String> {
    let needed_bytes = (bit_offset + width).div_ceil(8);
    if payload.len() < needed_bytes {
        return Err(format!(
            "E2E counter offset {}+{} exceeds payload len {}",
            bit_offset,
            width,
            payload.len()
        ));
    }
    if width == 16 && bit_offset.is_multiple_of(8) {
        let byte_idx = bit_offset / 8;
        return Ok(u16::from_be_bytes([payload[byte_idx], payload[byte_idx + 1]]) as u32);
    }
    let mut val = 0u32;
    for i in 0..width {
        let abs_bit = bit_offset + i;
        let byte_idx = abs_bit / 8;
        let bit_in_byte = abs_bit % 8;
        if ((payload[byte_idx] >> bit_in_byte) & 1) != 0 {
            val |= 1u32 << i;
        }
    }
    Ok(val)
}

fn append_payload_excluding_crc(buf: &mut Vec<u8>, payload: &[u8], crc_start: usize, crc_len: usize) {
    let crc_end = crc_start + crc_len;
    for (idx, &b) in payload.iter().enumerate() {
        if idx < crc_start || idx >= crc_end {
            buf.push(b);
        }
    }
}

fn compute_crc_bytes(cfg: &E2eConfig, payload: &[u8], counter: u32) -> Result<Vec<u8>, String> {
    let crc_len = cfg.crc_byte_len();
    if cfg.crc_byte_offset + crc_len > payload.len() {
        return Err(format!(
            "E2E CRC range {}..{} exceeds payload len {}",
            cfg.crc_byte_offset,
            cfg.crc_byte_offset + crc_len,
            payload.len()
        ));
    }

    let mut input = Vec::with_capacity(payload.len() + 8);
    match cfg.profile {
        E2eProfile::Profile1 | E2eProfile::Profile11 => {
            let lo = (cfg.data_id & 0xFF) as u8;
            let hi = ((cfg.data_id >> 8) & 0xFF) as u8;
            match cfg.data_id_mode {
                E2eDataIdMode::All16Bit => {
                    input.push(lo);
                    input.push(hi);
                }
                E2eDataIdMode::Alternating => {
                    if counter.is_multiple_of(2) {
                        input.push(lo);
                    } else {
                        input.push(hi);
                    }
                }
                E2eDataIdMode::Lower8Bit | E2eDataIdMode::Nibble => {
                    input.push(lo);
                }
            }
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, 1);
            Ok(vec![crc8_sae_j1850(&input)])
        }
        E2eProfile::Profile2 => {
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, 1);
            let id_byte = if !cfg.data_id_list.is_empty() {
                cfg.data_id_list[(counter as usize) % cfg.data_id_list.len()]
            } else {
                (cfg.data_id & 0xFF) as u8
            };
            input.push(id_byte);
            Ok(vec![crc8_autosar_2f(&input)])
        }
        E2eProfile::Profile4 => {
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, 4);
            input.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            input.extend_from_slice(&cfg.data_id.to_be_bytes());
            Ok(crc32_p4(&input).to_be_bytes().to_vec())
        }
        E2eProfile::Profile5 => {
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, 2);
            input.push((cfg.data_id & 0xFF) as u8);
            input.push(((cfg.data_id >> 8) & 0xFF) as u8);
            Ok(crc16_ccitt_false(&input).to_le_bytes().to_vec())
        }
        E2eProfile::Profile6 => {
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, 2);
            input.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            input.push(((cfg.data_id >> 8) & 0xFF) as u8);
            input.push((cfg.data_id & 0xFF) as u8);
            Ok(crc16_ccitt_false(&input).to_be_bytes().to_vec())
        }
        E2eProfile::CustomCrc => {
            if cfg.data_id != 0 {
                input.push((cfg.data_id & 0xFF) as u8);
            }
            append_payload_excluding_crc(&mut input, payload, cfg.crc_byte_offset, crc_len);
            let algo = cfg
                .custom_crc_algo
                .as_deref()
                .unwrap_or("j1850")
                .to_ascii_lowercase();
            match algo.as_str() {
                "h2f" | "autosar_2f" | "crc8_2f" => Ok(vec![crc8_autosar_2f(&input)]),
                "xor" => Ok(vec![xor_checksum(&input)]),
                "crc16_ccitt" | "crc16" | "ccitt" => {
                    Ok(crc16_ccitt_false(&input).to_le_bytes().to_vec())
                }
                "crc32_p4" | "crc32" | "p4" => Ok(crc32_p4(&input).to_be_bytes().to_vec()),
                _ => Ok(vec![crc8_sae_j1850(&input)]),
            }
        }
    }
}

/// Validate that CRC byte range and AliveCounter bit range do not overlap.
pub fn validate_e2e_config(cfg: &E2eConfig) -> Result<(), String> {
    let crc_start_bit = cfg.crc_byte_offset.saturating_mul(8);
    let crc_end_bit = crc_start_bit.saturating_add(cfg.crc_byte_len().saturating_mul(8));
    let cnt_start_bit = cfg.counter_bit_offset;
    let cnt_end_bit = cnt_start_bit.saturating_add(cfg.counter_bit_width());
    if crc_start_bit < cnt_end_bit && cnt_start_bit < crc_end_bit {
        return Err(format!(
            "E2E CRC bit range {}..{} overlaps AliveCounter bit range {}..{} for profile {:?}",
            crc_start_bit, crc_end_bit, cnt_start_bit, cnt_end_bit, cfg.profile
        ));
    }
    Ok(())
}

/// Apply E2E alive counter & CRC protection (with optional fault injection) to `payload`.
pub fn apply_e2e(
    cfg: &E2eConfig,
    state: &mut E2eState,
    payload: &mut [u8],
    fault: &E2eFault,
) -> Result<(), String> {
    validate_e2e_config(cfg)?;
    let modulus = cfg.effective_counter_max().saturating_add(1).max(1);
    if !state.initialized {
        state.counter = 0;
        state.initialized = true;
    } else {
        match fault {
            E2eFault::FreezeCounter => {}
            E2eFault::JumpCounter { delta } => {
                let next = (state.counter as i64 + *delta as i64).rem_euclid(modulus as i64);
                state.counter = next as u32;
            }
            _ => {
                state.counter = (state.counter + 1) % modulus;
            }
        }
    }

    let counter = state.counter;
    write_counter_bits(payload, cfg.counter_bit_offset, cfg.counter_bit_width(), counter)?;

    let mut crc_bytes = compute_crc_bytes(cfg, payload, counter)?;
    if let E2eFault::BadCrc { xor_mask } = fault {
        crc_bytes[0] ^= xor_mask.unwrap_or(0xFF);
    }

    let start = cfg.crc_byte_offset;
    payload[start..start + crc_bytes.len()].copy_from_slice(&crc_bytes);
    Ok(())
}

/// Verify E2E CRC and extract alive counter from `payload`. Returns `(crc_ok, counter)`.
pub fn verify_e2e(cfg: &E2eConfig, payload: &[u8]) -> Result<(bool, u32), String> {
    validate_e2e_config(cfg)?;
    let counter = read_counter_bits(payload, cfg.counter_bit_offset, cfg.counter_bit_width())?;
    let expected = compute_crc_bytes(cfg, payload, counter)?;
    let start = cfg.crc_byte_offset;
    let actual = &payload[start..start + expected.len()];
    Ok((actual == expected.as_slice(), counter))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc_standard_vectors() {
        assert_eq!(crc8_sae_j1850(b"123456789"), 0x4B);
        assert_eq!(crc8_autosar_2f(b"123456789"), 0xDF);
        assert_eq!(crc16_ccitt_false(b"123456789"), 0x29B1);
        assert_eq!(crc32_p4(b"123456789"), 0x1697_D06A);
        assert_eq!(xor_checksum(&[0x12, 0x34, 0x56]), 0x12 ^ 0x34 ^ 0x56);
    }

    #[test]
    fn test_e2e_profiles_roundtrip_and_faults() {
        let profiles = [
            (E2eProfile::Profile1, 8, 0, 8),
            (E2eProfile::Profile2, 8, 0, 8),
            (E2eProfile::Profile4, 12, 0, 32),
            (E2eProfile::Profile5, 8, 0, 16),
            (E2eProfile::Profile6, 12, 0, 16),
            (E2eProfile::Profile11, 8, 0, 8),
            (E2eProfile::CustomCrc, 8, 0, 8),
        ];

        for (profile, len, crc_off, cnt_bit) in profiles {
            let cfg = E2eConfig {
                profile,
                data_id: 0x1234,
                data_id_list: (0..16).map(|i| 0xA0 + i).collect(),
                data_id_mode: E2eDataIdMode::All16Bit,
                crc_byte_offset: crc_off,
                counter_bit_offset: cnt_bit,
                counter_max: None,
                custom_crc_algo: Some("h2f".to_string()),
            };
            let mut state = E2eState::default();
            let mut payload = vec![0x5Au8; len];

            apply_e2e(&cfg, &mut state, &mut payload, &E2eFault::None).unwrap();
            let (ok, c0) = verify_e2e(&cfg, &payload).unwrap();
            assert!(ok, "profile {:?} initial verify", profile);
            assert_eq!(c0, 0);

            apply_e2e(&cfg, &mut state, &mut payload, &E2eFault::None).unwrap();
            let (ok, c1) = verify_e2e(&cfg, &payload).unwrap();
            assert!(ok, "profile {:?} second verify", profile);
            assert_eq!(c1, 1);

            // FreezeCounter
            apply_e2e(&cfg, &mut state, &mut payload, &E2eFault::FreezeCounter).unwrap();
            let (ok, c_freeze) = verify_e2e(&cfg, &payload).unwrap();
            assert!(ok);
            assert_eq!(c_freeze, 1);

            // JumpCounter
            apply_e2e(
                &cfg,
                &mut state,
                &mut payload,
                &E2eFault::JumpCounter { delta: 5 },
            )
            .unwrap();
            let (ok, c_jump) = verify_e2e(&cfg, &payload).unwrap();
            assert!(ok);
            assert_eq!(c_jump, 6);

            // BadCrc
            apply_e2e(
                &cfg,
                &mut state,
                &mut payload,
                &E2eFault::BadCrc {
                    xor_mask: Some(0x55),
                },
            )
            .unwrap();
            let (ok, c_bad) = verify_e2e(&cfg, &payload).unwrap();
            assert!(!ok);
            assert_eq!(c_bad, 7);
        }
    }
}
