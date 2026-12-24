//! Pure Rust ASAM MDF 4.10 (.mf4) streaming measurement recorder.
//! Produces standards-compliant MDF4 files readable by Vector CANape, ETAS INCA/MDA, and Python `asammdf`.

use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mdf4ChannelSpec {
    pub name: String,
    pub unit: String,
    pub comment: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct XcpRecordingStatus {
    pub active: bool,
    pub file_path: String,
    pub channel_count: usize,
    pub sample_count: u64,
    pub bytes_written: u64,
    pub elapsed_sec: f64,
}

pub struct Mdf4Writer {
    file: BufWriter<File>,
    pub file_path: PathBuf,
    pub channels: Vec<Mdf4ChannelSpec>,
    cg_cycle_count_pos: u64,
    dt_block_start_pos: u64,
    record_size_bytes: usize,
    row_buf: Vec<u8>,
    pub sample_count: u64,
    pub bytes_written: u64,
    started_at: Instant,
    closed: bool,
}

impl Mdf4Writer {
    /// Create a new ASAM MDF 4.10 file with 1 Master time channel (`t`, float64 seconds)
    /// followed by `channels` (each float64 physical value).
    pub fn create(path: impl AsRef<Path>, channels: Vec<Mdf4ChannelSpec>) -> std::io::Result<Self> {
        let p = path.as_ref().to_path_buf();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&p)?;
        let mut file = BufWriter::with_capacity(64 * 1024, raw_file);

        // 1. IDBLOCK (64 bytes, offset 0)
        let mut id_block = [0u8; 64];
        id_block[0..8].copy_from_slice(b"MDF     ");
        id_block[8..16].copy_from_slice(b"4.10    ");
        id_block[16..24].copy_from_slice(b"CanX_XCP");
        // version number = 410 (little endian u16 at offset 28)
        id_block[28..30].copy_from_slice(&410u16.to_le_bytes());
        file.write_all(&id_block)?;

        // 2. HDBLOCK (104 bytes, offset 64): 6 links (dg_first, fh_first, ch_first, at_first, ev_first, md_comment)
        let hd_pos = align8_pos(&mut file)?;
        let hd_placeholder = [0u8; 104];
        file.write_all(&hd_placeholder)?;

        // 3. FHBLOCK (56 bytes): File History block (required by MDF 4.x specification)
        let fh_md_pos = write_md_block(
            &mut file,
            "<FHcomment><TX>Recorded by CanX XCP Master</TX><tool_id>CanX</tool_id><tool_vendor>CanX</tool_vendor><tool_version>0.1.0</tool_version></FHcomment>",
        )?;
        let fh_pos = align8_pos(&mut file)?;
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        write_block_header(&mut file, *b"##FH", 56, 2)?;
        write_u64(&mut file, 0)?; // fh_fh_next
        write_u64(&mut file, fh_md_pos)?; // fh_md_comment
        write_u64(&mut file, now_ns)?; // fh_time_ns
        file.write_all(&0i16.to_le_bytes())?; // tz_offset_min
        file.write_all(&0i16.to_le_bytes())?; // dst_offset_min
        file.write_all(&[0u8, 0, 0, 0])?; // time_flags + reserved

        // 4. Write TXBLOCKs for Master Time channel and every signal channel
        let time_name_tx = write_tx_block(&mut file, "t")?;
        let time_unit_tx = write_tx_block(&mut file, "s")?;

        let mut ch_tx_addrs: Vec<(u64, u64, u64)> = Vec::with_capacity(channels.len());
        for ch in &channels {
            let name_tx = write_tx_block(&mut file, &ch.name)?;
            let unit_tx = if ch.unit.is_empty() {
                0
            } else {
                write_tx_block(&mut file, &ch.unit)?
            };
            let comment_tx = if ch.comment.is_empty() {
                0
            } else {
                write_tx_block(&mut file, &ch.comment)?
            };
            ch_tx_addrs.push((name_tx, unit_tx, comment_tx));
        }

        // 5. Write CNBLOCKs in reverse order so each CN links directly to `cn_cn_next`
        let mut next_cn_pos: u64 = 0;
        let total_channels = channels.len();
        for idx in (0..total_channels).rev() {
            let (name_tx, unit_tx, comment_tx) = ch_tx_addrs[idx];
            let byte_offset = ((idx + 1) * 8) as u32;
            let cn_pos = write_cn_block(
                &mut file,
                next_cn_pos,
                name_tx,
                unit_tx,
                comment_tx,
                0, // cn_type: 0 = fixed-length value channel
                0, // cn_sync_type: 0 = none
                4, // cn_data_type: 4 = IEEE 754 float LE
                byte_offset,
                64,
            )?;
            next_cn_pos = cn_pos;
        }

        // Master time channel CNBLOCK (byte offset 0, float64 seconds)
        let first_cn_pos = write_cn_block(
            &mut file,
            next_cn_pos,
            time_name_tx,
            time_unit_tx,
            0,
            2, // cn_type: 2 = master channel
            1, // cn_sync_type: 1 = time
            4, // cn_data_type: 4 = IEEE 754 float LE
            0,
            64,
        )?;

        // 6. CGBLOCK (104 bytes, 6 links)
        let record_size_bytes = (total_channels + 1) * 8;
        let cg_pos = align8_pos(&mut file)?;
        write_block_header(&mut file, *b"##CG", 104, 6)?;
        write_u64(&mut file, 0)?; // cg_cg_next
        write_u64(&mut file, first_cn_pos)?; // cg_cn_first
        write_u64(&mut file, 0)?; // cg_tx_acq_name
        write_u64(&mut file, 0)?; // cg_si_acq_source
        write_u64(&mut file, 0)?; // cg_sr_first
        write_u64(&mut file, 0)?; // cg_md_comment
        write_u64(&mut file, 0)?; // cg_record_id (0 = unsorted/no ID bytes when dg_rec_id_size == 0)
        let cg_cycle_count_pos = file.stream_position()?;
        write_u64(&mut file, 0)?; // cg_cycle_count (backfilled on finalize)
        file.write_all(&0u16.to_le_bytes())?; // cg_flags
        file.write_all(&0u16.to_le_bytes())?; // cg_path_separator
        file.write_all(&[0u8; 4])?; // reserved
        file.write_all(&(record_size_bytes as u32).to_le_bytes())?; // cg_data_bytes
        file.write_all(&0u32.to_le_bytes())?; // cg_inval_bytes

        // 7. DGBLOCK (64 bytes, 4 links)
        let dg_pos = align8_pos(&mut file)?;
        let dt_block_start_pos = dg_pos + 64; // DTBLOCK immediately follows DGBLOCK (8-byte aligned)
        write_block_header(&mut file, *b"##DG", 64, 4)?;
        write_u64(&mut file, 0)?; // dg_dg_next
        write_u64(&mut file, cg_pos)?; // dg_cg_first
        write_u64(&mut file, dt_block_start_pos)?; // dg_data -> DTBLOCK
        write_u64(&mut file, 0)?; // dg_md_comment
        file.write_all(&[0u8; 8])?; // dg_rec_id_size = 0 + 7 reserved bytes

        // 8. DTBLOCK header (24 bytes, 0 links; length updated on finalize)
        debug_assert_eq!(file.stream_position()?, dt_block_start_pos);
        write_block_header(&mut file, *b"##DT", 24, 0)?;

        // 9. Backfill HDBLOCK at offset 64
        let end_pos = file.stream_position()?;
        file.seek(SeekFrom::Start(hd_pos))?;
        write_block_header(&mut file, *b"##HD", 104, 6)?;
        write_u64(&mut file, dg_pos)?; // hd_dg_first
        write_u64(&mut file, fh_pos)?; // hd_fh_first
        write_u64(&mut file, 0)?; // hd_ch_first
        write_u64(&mut file, 0)?; // hd_at_first
        write_u64(&mut file, 0)?; // hd_ev_first
        write_u64(&mut file, 0)?; // hd_md_comment
        write_u64(&mut file, now_ns)?; // hd_start_time_ns
        file.write_all(&0i16.to_le_bytes())?; // tz_offset_min
        file.write_all(&0i16.to_le_bytes())?; // dst_offset_min
        file.write_all(&[0u8, 0, 0, 0])?; // time_flags, time_class, flags, reserved
        file.write_all(&0.0f64.to_le_bytes())?; // start_angle_rad
        file.write_all(&0.0f64.to_le_bytes())?; // start_distance_m

        file.seek(SeekFrom::Start(end_pos))?;

        Ok(Self {
            file,
            file_path: p,
            channels,
            cg_cycle_count_pos,
            dt_block_start_pos,
            record_size_bytes,
            row_buf: Vec::with_capacity(record_size_bytes),
            sample_count: 0,
            bytes_written: end_pos,
            started_at: Instant::now(),
            closed: false,
        })
    }

    /// Append one synchronized sample row `(timestamp_sec, channel_values)` with zero heap allocation.
    pub fn write_sample(&mut self, timestamp_sec: f64, values: &[f64]) -> std::io::Result<()> {
        if self.closed {
            return Ok(());
        }
        self.row_buf.clear();
        self.row_buf.extend_from_slice(&timestamp_sec.to_le_bytes());
        for i in 0..self.channels.len() {
            let v = values.get(i).copied().unwrap_or(f64::NAN);
            self.row_buf.extend_from_slice(&v.to_le_bytes());
        }
        self.file.write_all(&self.row_buf)?;
        self.sample_count += 1;
        self.bytes_written += self.row_buf.len() as u64;
        Ok(())
    }

    pub fn status(&self) -> XcpRecordingStatus {
        XcpRecordingStatus {
            active: !self.closed,
            file_path: self.file_path.to_string_lossy().to_string(),
            channel_count: self.channels.len(),
            sample_count: self.sample_count,
            bytes_written: self.bytes_written,
            elapsed_sec: self.started_at.elapsed().as_secs_f64(),
        }
    }

    /// Backfill `CGBLOCK.cg_cycle_count` and `DTBLOCK.length`, flush and close cleanly.
    pub fn finalize(&mut self) -> std::io::Result<XcpRecordingStatus> {
        if !self.closed {
            let dt_total_len = 24u64 + self.sample_count * (self.record_size_bytes as u64);
            // Update DTBLOCK length (at dt_block_start_pos + 8)
            self.file.seek(SeekFrom::Start(self.dt_block_start_pos + 8))?;
            write_u64(&mut self.file, dt_total_len)?;
            // Update CGBLOCK cycle_count
            self.file.seek(SeekFrom::Start(self.cg_cycle_count_pos))?;
            write_u64(&mut self.file, self.sample_count)?;
            self.file.flush()?;
            self.closed = true;
        }
        Ok(self.status())
    }
}

impl Drop for Mdf4Writer {
    fn drop(&mut self) {
        let _ = self.finalize();
    }
}

fn align8_pos<W: Write + Seek>(file: &mut W) -> std::io::Result<u64> {
    let pos = file.stream_position()?;
    let rem = pos % 8;
    if rem != 0 {
        let pad = (8 - rem) as usize;
        file.write_all(&[0u8; 8][..pad])?;
        Ok(pos + pad as u64)
    } else {
        Ok(pos)
    }
}

fn write_u64<W: Write>(file: &mut W, v: u64) -> std::io::Result<()> {
    file.write_all(&v.to_le_bytes())
}

fn write_block_header<W: Write>(file: &mut W, id: [u8; 4], length: u64, link_count: u64) -> std::io::Result<()> {
    file.write_all(&id)?;
    file.write_all(&[0u8; 4])?; // reserved
    write_u64(file, length)?;
    write_u64(file, link_count)?;
    Ok(())
}

fn write_tx_block<W: Write + Seek>(file: &mut W, text: &str) -> std::io::Result<u64> {
    write_text_like_block(file, *b"##TX", text)
}

fn write_md_block<W: Write + Seek>(file: &mut W, xml: &str) -> std::io::Result<u64> {
    write_text_like_block(file, *b"##MD", xml)
}

fn write_text_like_block<W: Write + Seek>(file: &mut W, id: [u8; 4], text: &str) -> std::io::Result<u64> {
    let pos = align8_pos(file)?;
    let mut payload = text.as_bytes().to_vec();
    payload.push(0); // NUL-terminated UTF-8
    while payload.len() % 8 != 0 {
        payload.push(0);
    }
    let total_len = 24 + payload.len() as u64;
    write_block_header(file, id, total_len, 0)?;
    file.write_all(&payload)?;
    Ok(pos)
}

#[allow(clippy::too_many_arguments)]
fn write_cn_block<W: Write + Seek>(
    file: &mut W,
    cn_next: u64,
    tx_name: u64,
    md_unit: u64,
    md_comment: u64,
    cn_type: u8,
    cn_sync_type: u8,
    cn_data_type: u8,
    byte_offset: u32,
    bit_count: u32,
) -> std::io::Result<u64> {
    let pos = align8_pos(file)?;
    // CNBLOCK is 160 bytes with 8 links (24 header + 64 links + 72 data = 160)
    write_block_header(file, *b"##CN", 160, 8)?;
    write_u64(file, cn_next)?; // cn_cn_next
    write_u64(file, 0)?; // cn_composition
    write_u64(file, tx_name)?; // cn_tx_name
    write_u64(file, 0)?; // cn_si_source
    write_u64(file, 0)?; // cn_cc_conversion
    write_u64(file, 0)?; // cn_data
    write_u64(file, md_unit)?; // cn_md_unit
    write_u64(file, md_comment)?; // cn_md_comment

    // Data section (72 bytes)
    file.write_all(&[cn_type, cn_sync_type, cn_data_type, 0u8])?; // type, sync, data_type, bit_offset=0
    file.write_all(&byte_offset.to_le_bytes())?; // cn_byte_offset
    file.write_all(&bit_count.to_le_bytes())?; // cn_bit_count
    file.write_all(&0u32.to_le_bytes())?; // cn_flags
    file.write_all(&0u32.to_le_bytes())?; // cn_inval_bit_pos
    file.write_all(&[0u8, 0u8])?; // cn_precision, reserved
    file.write_all(&0u16.to_le_bytes())?; // cn_attachment_count
    file.write_all(&0.0f64.to_le_bytes())?; // cn_val_range_min
    file.write_all(&0.0f64.to_le_bytes())?; // cn_val_range_max
    file.write_all(&0.0f64.to_le_bytes())?; // cn_limit_min
    file.write_all(&0.0f64.to_le_bytes())?; // cn_limit_max
    file.write_all(&0.0f64.to_le_bytes())?; // cn_limit_ext_min
    file.write_all(&0.0f64.to_le_bytes())?; // cn_limit_ext_max

    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mdf4_binary_structure_and_samples() {
        let tmp = std::env::temp_dir().join("canx_xcp_test.mf4");
        let mut w = Mdf4Writer::create(
            &tmp,
            vec![
                Mdf4ChannelSpec {
                    name: "tqEm".into(),
                    unit: "Nm".into(),
                    comment: "Motor torque".into(),
                },
                Mdf4ChannelSpec {
                    name: "nEm".into(),
                    unit: "rpm".into(),
                    comment: "Motor speed".into(),
                },
            ],
        )
        .unwrap();

        w.write_sample(0.01, &[12.5, 1500.0]).unwrap();
        w.write_sample(0.02, &[13.25, 1520.0]).unwrap();
        w.write_sample(0.03, &[14.0, 1550.0]).unwrap();
        let st = w.finalize().unwrap();
        assert_eq!(st.sample_count, 3);
        assert!(!st.active);

        let bytes = std::fs::read(&tmp).unwrap();
        assert_eq!(&bytes[0..8], b"MDF     ");
        assert_eq!(&bytes[8..16], b"4.10    ");
        assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), 410);
        assert_eq!(&bytes[64..68], b"##HD");

        let dg_pos = u64::from_le_bytes(bytes[88..96].try_into().unwrap()) as usize;
        assert_eq!(&bytes[dg_pos..dg_pos + 4], b"##DG");

        let cg_pos = u64::from_le_bytes(bytes[dg_pos + 32..dg_pos + 40].try_into().unwrap()) as usize;
        assert_eq!(&bytes[cg_pos..cg_pos + 4], b"##CG");
        let cycles = u64::from_le_bytes(bytes[cg_pos + 80..cg_pos + 88].try_into().unwrap());
        assert_eq!(cycles, 3);

        let dt_pos = u64::from_le_bytes(bytes[dg_pos + 40..dg_pos + 48].try_into().unwrap()) as usize;
        assert_eq!(&bytes[dt_pos..dt_pos + 4], b"##DT");
        let dt_len = u64::from_le_bytes(bytes[dt_pos + 8..dt_pos + 16].try_into().unwrap());
        assert_eq!(dt_len, 24 + 3 * 24);

        // Verify first sample row (t=0.01, tqEm=12.5, nEm=1500.0)
        let s0 = dt_pos + 24;
        let t0 = f64::from_le_bytes(bytes[s0..s0 + 8].try_into().unwrap());
        let v0 = f64::from_le_bytes(bytes[s0 + 8..s0 + 16].try_into().unwrap());
        let v1 = f64::from_le_bytes(bytes[s0 + 16..s0 + 24].try_into().unwrap());
        assert!((t0 - 0.01).abs() < 1e-12);
        assert!((v0 - 12.5).abs() < 1e-12);
        assert!((v1 - 1500.0).abs() < 1e-12);

        let _ = std::fs::remove_file(&tmp);
    }
}
