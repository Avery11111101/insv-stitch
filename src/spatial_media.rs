//! 純 Rust 實作之 Google Spatial Media Metadata (V1 `GSpherical`) 檢測與注入模組。
//!
//! - 直接解析與更新 MP4 ISO-BMFF box 結構，零 Python / 外部依賴。
//! - 與 `google/spatial-media`（Spatial Media Metadata Injector）產出完全相容之
//!   `GSpherical` UUID (`ffcc8263-f855-4a93-8814-587a02521fdd`) 球面標籤（僅 Spherical，不含 Stereo 3D）。
//! - 支援 64-bit `largesize` 超大檔案（>4 GiB）與 `moov` 位於 `mdat` 之前（`-movflags +faststart`）的
//!   `stco` / `co64` 偏移量自動修正（含 `stco` 32-bit 溢位自動升級為 `co64`）。

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Google Spatial Media V1 球面標籤 UUID（`ffcc8263-f855-4a93-8814-587a02521fdd`）。
pub const SPHERICAL_UUID: [u8; 16] = [
    0xff, 0xcc, 0x82, 0x63, 0xf8, 0x55, 0x4a, 0x93, 0x88, 0x14, 0x58, 0x7a, 0x02, 0x52, 0x1f,
    0xdd,
];

/// 標準 Google Spatial Media V1 RDF/XML（僅 Spherical / equirectangular，不含 Stereo 3D）。
const SPHERICAL_XML: &str = concat!(
    "<?xml version=\"1.0\"?>",
    "<rdf:SphericalVideo\n",
    "xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"\n",
    "xmlns:GSpherical=\"http://ns.google.com/videos/1.0/spherical/\">",
    "<GSpherical:Spherical>true</GSpherical:Spherical>",
    "<GSpherical:Stitched>true</GSpherical:Stitched>",
    "<GSpherical:StitchingSoftware>Spherical Metadata Tool</GSpherical:StitchingSoftware>",
    "<GSpherical:ProjectionType>equirectangular</GSpherical:ProjectionType>",
    "</rdf:SphericalVideo>"
);

#[derive(Debug, Clone)]
struct TopBox {
    fourcc: [u8; 4],
    offset: u64,
    size: u64,
}

/// 精準檢查 MP4 檔案的視訊軌（`trak`）是否確實包含 YouTube 360° 標準 `GSpherical` UUID box。
///
/// 相較於 `ffprobe` 寬鬆字串比對，此函式直接檢驗 ISO-BMFF `moov -> trak -> uuid(GSpherical)`，
/// 可避免 FFmpeg 合併後殘留部分 side_data 造成誤判而漏打 360° 標籤。
pub fn has_gspherical_uuid_box(mp4_path: &Path) -> Result<bool, String> {
    let mut file = File::open(mp4_path)
        .map_err(|e| format!("無法開啟 MP4 檢查 360° 標籤（{}）：{e}", mp4_path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("無法讀取 MP4 大小：{e}"))?
        .len();
    let top_boxes = scan_top_boxes(&mut file, file_len)?;
    let Some(moov) = top_boxes.iter().find(|b| &b.fourcc == b"moov") else {
        return Ok(false);
    };
    let moov_bytes = read_box_bytes(&mut file, moov)?;
    let moov_header = parse_box_header(&moov_bytes, 0)?;
    let moov_payload = &moov_bytes[moov_header.header_len..];

    let mut pos = 0usize;
    while pos + 8 <= moov_payload.len() {
        let hdr = parse_box_header(moov_payload, pos)?;
        let end = pos + hdr.size;
        if &hdr.fourcc == b"trak" {
            let trak_payload = &moov_payload[pos + hdr.header_len..end];
            if trak_has_gspherical_uuid(trak_payload) {
                return Ok(true);
            }
        }
        pos = end;
    }
    Ok(false)
}

/// 以純 Rust 原生注入 Google Spatial Media V1 (`GSpherical`) 360° 球面標籤至 MP4 視訊軌。
///
/// 採串流方式搬移 `mdat` 至同目錄暫存檔再原子覆寫，低記憶體佔用且支援 >4 GiB 大檔。
pub fn inject_gspherical_native(mp4_path: &Path) -> Result<String, String> {
    let parent = mp4_path
        .parent()
        .ok_or_else(|| "無法取得 MP4 父目錄".to_string())?;
    let file_name = mp4_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("video.mp4");
    let tmp_path = parent.join(format!(".{file_name}.spatial_tmp.mp4"));

    let write_res = (|| -> Result<(), String> {
        let mut reader = File::open(mp4_path)
            .map_err(|e| format!("無法開啟 MP4（{}）：{e}", mp4_path.display()))?;
        let file_len = reader
            .metadata()
            .map_err(|e| format!("無法取得 MP4 大小：{e}"))?
            .len();

        let top_boxes = scan_top_boxes(&mut reader, file_len)?;
        let moov_idx = top_boxes
            .iter()
            .position(|b| &b.fourcc == b"moov")
            .ok_or_else(|| "MP4 缺少 moov atom，無法注入 360° 球面標籤".to_string())?;
        let mdat_offset = top_boxes
            .iter()
            .find(|b| &b.fourcc == b"mdat")
            .map(|b| b.offset);

        let old_moov = &top_boxes[moov_idx];
        let old_moov_bytes = read_box_bytes(&mut reader, old_moov)?;
        let mut new_moov_bytes = rebuild_moov_with_spherical(&old_moov_bytes)?;

        // 若 moov 位於 mdat 之前（例如 -movflags +faststart），moov 變長會使 mdat 往後位移，
        // 必須同步調整所有 trak 的 stco / co64 chunk offset。
        let moov_before_mdat = mdat_offset.map(|m| old_moov.offset < m).unwrap_or(false);
        if moov_before_mdat {
            // 因 stco 升級為 co64 可能使 moov 再次變長，收斂更新直到位移量穩定（最多 4 輪）。
            let mut prev_delta: i64 = 0;
            for _ in 0..4 {
                let target_delta = new_moov_bytes.len() as i64 - old_moov.size as i64;
                let step = target_delta - prev_delta;
                if step == 0 {
                    break;
                }
                new_moov_bytes = shift_moov_chunk_offsets(&new_moov_bytes, step)?;
                prev_delta = target_delta;
            }
        }

        let out_file = File::create(&tmp_path)
            .map_err(|e| format!("無法建立暫存 MP4（{}）：{e}", tmp_path.display()))?;
        let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, out_file);
        let mut copy_buf = vec![0u8; 4 * 1024 * 1024];

        for (idx, b) in top_boxes.iter().enumerate() {
            if idx == moov_idx {
                writer
                    .write_all(&new_moov_bytes)
                    .map_err(|e| format!("寫入更新後的 moov 失敗：{e}"))?;
            } else {
                stream_copy_range(&mut reader, &mut writer, b.offset, b.size, &mut copy_buf)?;
            }
        }
        writer
            .flush()
            .map_err(|e| format!("刷新寫入暫存 MP4 失敗：{e}"))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if !tmp_path.exists() || fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0) == 0 {
        let _ = fs::remove_file(&tmp_path);
        return Err("內建空間媒體注入器未產出有效的輸出檔案".to_string());
    }

    // Windows 上 fs::rename 目標已存在時可能失敗，先以原檔備份再替換以確保安全。
    replace_file_safely(&tmp_path, mp4_path)?;

    Ok("已透過內建 Spatial Media 注入器寫入 360° 球面標籤（GSpherical V1）".to_string())
}

fn replace_file_safely(src: &Path, dst: &Path) -> Result<(), String> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    let backup = dst.with_extension("mp4.bak_spatial");
    let _ = fs::remove_file(&backup);
    fs::rename(dst, &backup)
        .map_err(|e| format!("備份原始 MP4 失敗（{}）：{e}", dst.display()))?;
    match fs::rename(src, dst) {
        Ok(()) => {
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(e) => {
            let _ = fs::rename(&backup, dst);
            Err(format!("覆寫注入後 MP4 失敗（{}）：{e}", dst.display()))
        }
    }
}

fn stream_copy_range(
    reader: &mut File,
    writer: &mut BufWriter<File>,
    offset: u64,
    mut remaining: u64,
    buf: &mut [u8],
) -> Result<(), String> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| format!("讀取定位 MP4 失敗：{e}"))?;
    let mut br = BufReader::new(reader);
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = br
            .read(&mut buf[..to_read])
            .map_err(|e| format!("串流讀取 MP4 失敗：{e}"))?;
        if n == 0 {
            return Err("串流讀取 MP4 時提前遇到檔尾".to_string());
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("串流寫入 MP4 失敗：{e}"))?;
        remaining -= n as u64;
    }
    Ok(())
}

fn scan_top_boxes(file: &mut File, file_len: u64) -> Result<Vec<TopBox>, String> {
    let mut boxes = Vec::new();
    let mut pos = 0u64;
    let mut hdr = [0u8; 8];
    let mut ext = [0u8; 8];

    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("定位 MP4 box 失敗：{e}"))?;
        file.read_exact(&mut hdr)
            .map_err(|e| format!("讀取 MP4 box 標頭失敗：{e}"))?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let fourcc = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let size = if size32 == 1 {
            if pos + 16 > file_len {
                return Err("MP4 64-bit box 標頭不完整".to_string());
            }
            file.read_exact(&mut ext)
                .map_err(|e| format!("讀取 MP4 64-bit box 大小失敗：{e}"))?;
            let s64 = u64::from_be_bytes(ext);
            if s64 < 16 {
                return Err("無效的 MP4 64-bit box 大小".to_string());
            }
            s64
        } else if size32 == 0 {
            file_len - pos
        } else if size32 < 8 {
            return Err("無效的 MP4 box 大小（小於 8 bytes）".to_string());
        } else {
            size32
        };

        if pos.saturating_add(size) > file_len {
            return Err(format!(
                "MP4 box（{}）超出檔案結尾",
                String::from_utf8_lossy(&fourcc)
            ));
        }
        boxes.push(TopBox {
            fourcc,
            offset: pos,
            size,
        });
        pos += size;
    }
    Ok(boxes)
}

fn read_box_bytes(file: &mut File, b: &TopBox) -> Result<Vec<u8>, String> {
    if b.size > 512 * 1024 * 1024 {
        return Err("MP4 moov box 超過 512 MiB，無法於記憶體中解析".to_string());
    }
    file.seek(SeekFrom::Start(b.offset))
        .map_err(|e| format!("定位 box 失敗：{e}"))?;
    let mut buf = vec![0u8; b.size as usize];
    file.read_exact(&mut buf)
        .map_err(|e| format!("讀取 box 內容失敗：{e}"))?;
    Ok(buf)
}

struct BoxHeader {
    fourcc: [u8; 4],
    header_len: usize,
    size: usize,
}

fn parse_box_header(data: &[u8], offset: usize) -> Result<BoxHeader, String> {
    if offset + 8 > data.len() {
        return Err("MP4 子 box 標頭超出範圍".to_string());
    }
    let size32 = u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ]) as usize;
    let fourcc = [
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ];
    let (header_len, size) = if size32 == 1 {
        if offset + 16 > data.len() {
            return Err("MP4 子 64-bit box 標頭不完整".to_string());
        }
        let s64 = u64::from_be_bytes([
            data[offset + 8],
            data[offset + 9],
            data[offset + 10],
            data[offset + 11],
            data[offset + 12],
            data[offset + 13],
            data[offset + 14],
            data[offset + 15],
        ]) as usize;
        if s64 < 16 {
            return Err("無效的 MP4 子 64-bit box 大小".to_string());
        }
        (16, s64)
    } else if size32 == 0 {
        (8, data.len() - offset)
    } else if size32 < 8 {
        return Err("無效的 MP4 子 box 大小".to_string());
    } else {
        (8, size32)
    };
    if offset + size > data.len() {
        return Err("MP4 子 box 超出父容器邊界".to_string());
    }
    Ok(BoxHeader {
        fourcc,
        header_len,
        size,
    })
}

fn wrap_box(fourcc: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = 8u64 + payload.len() as u64;
    if total <= u32::MAX as u64 {
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&(total as u32).to_be_bytes());
        out.extend_from_slice(&fourcc);
        out.extend_from_slice(payload);
        out
    } else {
        let total64 = 16u64 + payload.len() as u64;
        let mut out = Vec::with_capacity(total64 as usize);
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(&fourcc);
        out.extend_from_slice(&total64.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }
}

fn build_gspherical_uuid_box() -> Vec<u8> {
    let mut payload = Vec::with_capacity(16 + SPHERICAL_XML.len());
    payload.extend_from_slice(&SPHERICAL_UUID);
    payload.extend_from_slice(SPHERICAL_XML.as_bytes());
    wrap_box(*b"uuid", &payload)
}

fn trak_has_gspherical_uuid(trak_payload: &[u8]) -> bool {
    let mut pos = 0usize;
    while pos + 8 <= trak_payload.len() {
        let Ok(hdr) = parse_box_header(trak_payload, pos) else {
            break;
        };
        let end = pos + hdr.size;
        if &hdr.fourcc == b"uuid" {
            let body = &trak_payload[pos + hdr.header_len..end];
            if body.len() >= 16 && body[..16] == SPHERICAL_UUID {
                let xml = String::from_utf8_lossy(&body[16..]);
                if xml.contains("<GSpherical:Spherical>true</GSpherical:Spherical>") {
                    return true;
                }
            }
        }
        pos = end;
    }
    false
}

/// 檢查 `trak` 的 `mdia -> hdlr` 是否為視訊軌（handler_type == `"vide"`）。
fn is_video_trak(trak_payload: &[u8]) -> bool {
    let mut pos = 0usize;
    while pos + 8 <= trak_payload.len() {
        let Ok(hdr) = parse_box_header(trak_payload, pos) else {
            break;
        };
        let end = pos + hdr.size;
        if &hdr.fourcc == b"mdia" {
            let mdia_payload = &trak_payload[pos + hdr.header_len..end];
            let mut mpos = 0usize;
            while mpos + 8 <= mdia_payload.len() {
                let Ok(mhdr) = parse_box_header(mdia_payload, mpos) else {
                    break;
                };
                let mend = mpos + mhdr.size;
                if &mhdr.fourcc == b"hdlr" {
                    // hdlr fullbox: version(1) + flags(3) + pre_defined(4) + handler_type(4)
                    let body = &mdia_payload[mpos + mhdr.header_len..mend];
                    if body.len() >= 12 && &body[8..12] == b"vide" {
                        return true;
                    }
                }
                mpos = mend;
            }
        }
        pos = end;
    }
    false
}

fn rebuild_moov_with_spherical(moov_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let hdr = parse_box_header(moov_bytes, 0)?;
    let payload = &moov_bytes[hdr.header_len..hdr.size];
    let mut new_payload = Vec::with_capacity(payload.len() + 512);
    let mut injected = false;

    let mut pos = 0usize;
    while pos + 8 <= payload.len() {
        let ch = parse_box_header(payload, pos)?;
        let end = pos + ch.size;
        if &ch.fourcc == b"trak" {
            let trak_payload = &payload[pos + ch.header_len..end];
            if is_video_trak(trak_payload) {
                let updated_trak = rebuild_video_trak_with_spherical(trak_payload)?;
                new_payload.extend_from_slice(&updated_trak);
                injected = true;
            } else {
                new_payload.extend_from_slice(&payload[pos..end]);
            }
        } else {
            new_payload.extend_from_slice(&payload[pos..end]);
        }
        pos = end;
    }

    if !injected {
        return Err("MP4 的 moov 中找不到視訊軌（vide），無法注入 360° 標籤".to_string());
    }
    Ok(wrap_box(*b"moov", &new_payload))
}

fn rebuild_video_trak_with_spherical(trak_payload: &[u8]) -> Result<Vec<u8>, String> {
    let mut new_payload = Vec::with_capacity(trak_payload.len() + 512);
    let mut pos = 0usize;
    while pos + 8 <= trak_payload.len() {
        let ch = parse_box_header(trak_payload, pos)?;
        let end = pos + ch.size;
        // 移除既有同 UUID 之 uuid box，避免重複寫入
        if &ch.fourcc == b"uuid" {
            let body = &trak_payload[pos + ch.header_len..end];
            if body.len() >= 16 && body[..16] == SPHERICAL_UUID {
                pos = end;
                continue;
            }
        }
        new_payload.extend_from_slice(&trak_payload[pos..end]);
        pos = end;
    }
    new_payload.extend_from_slice(&build_gspherical_uuid_box());
    Ok(wrap_box(*b"trak", &new_payload))
}

/// 遞迴更新 `moov` 內所有 `stco` / `co64` chunk offset（支援 32-bit 溢位自動升級為 `co64`）。
fn shift_moov_chunk_offsets(moov_bytes: &[u8], delta: i64) -> Result<Vec<u8>, String> {
    shift_container_box(moov_bytes, delta)
}

fn shift_container_box(box_bytes: &[u8], delta: i64) -> Result<Vec<u8>, String> {
    let hdr = parse_box_header(box_bytes, 0)?;
    let payload = &box_bytes[hdr.header_len..hdr.size];
    let mut new_payload = Vec::with_capacity(payload.len());

    let mut pos = 0usize;
    while pos + 8 <= payload.len() {
        let ch = parse_box_header(payload, pos)?;
        let end = pos + ch.size;
        let child = &payload[pos..end];
        match &ch.fourcc {
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"edts" => {
                let updated = shift_container_box(child, delta)?;
                new_payload.extend_from_slice(&updated);
            }
            b"stco" => {
                let updated = shift_stco_box(child, delta)?;
                new_payload.extend_from_slice(&updated);
            }
            b"co64" => {
                let updated = shift_co64_box(child, delta)?;
                new_payload.extend_from_slice(&updated);
            }
            _ => new_payload.extend_from_slice(child),
        }
        pos = end;
    }
    Ok(wrap_box(hdr.fourcc, &new_payload))
}

fn shift_stco_box(box_bytes: &[u8], delta: i64) -> Result<Vec<u8>, String> {
    let hdr = parse_box_header(box_bytes, 0)?;
    let body = &box_bytes[hdr.header_len..hdr.size];
    if body.len() < 8 {
        return Err("stco box 格式不完整".to_string());
    }
    let version_flags = &body[0..4];
    let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if body.len() < 8 + count * 4 {
        return Err("stco entry 數量超出 box 長度".to_string());
    }

    let mut new_offsets = Vec::with_capacity(count);
    let mut needs_co64 = false;
    for i in 0..count {
        let base = 8 + i * 4;
        let cur = u32::from_be_bytes([
            body[base],
            body[base + 1],
            body[base + 2],
            body[base + 3],
        ]) as i128;
        let shifted = cur + delta as i128;
        if shifted < 0 {
            return Err("計算 stco chunk offset 時發生負值".to_string());
        }
        if shifted > u32::MAX as i128 {
            needs_co64 = true;
        }
        new_offsets.push(shifted as u64);
    }

    if needs_co64 {
        let mut payload = Vec::with_capacity(8 + count * 8);
        payload.extend_from_slice(version_flags);
        payload.extend_from_slice(&(count as u32).to_be_bytes());
        for off in new_offsets {
            payload.extend_from_slice(&off.to_be_bytes());
        }
        Ok(wrap_box(*b"co64", &payload))
    } else {
        let mut payload = Vec::with_capacity(8 + count * 4);
        payload.extend_from_slice(version_flags);
        payload.extend_from_slice(&(count as u32).to_be_bytes());
        for off in new_offsets {
            payload.extend_from_slice(&(off as u32).to_be_bytes());
        }
        Ok(wrap_box(*b"stco", &payload))
    }
}

fn shift_co64_box(box_bytes: &[u8], delta: i64) -> Result<Vec<u8>, String> {
    let hdr = parse_box_header(box_bytes, 0)?;
    let body = &box_bytes[hdr.header_len..hdr.size];
    if body.len() < 8 {
        return Err("co64 box 格式不完整".to_string());
    }
    let version_flags = &body[0..4];
    let count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if body.len() < 8 + count * 8 {
        return Err("co64 entry 數量超出 box 長度".to_string());
    }

    let mut payload = Vec::with_capacity(8 + count * 8);
    payload.extend_from_slice(version_flags);
    payload.extend_from_slice(&(count as u32).to_be_bytes());
    for i in 0..count {
        let base = 8 + i * 8;
        let cur = u64::from_be_bytes([
            body[base],
            body[base + 1],
            body[base + 2],
            body[base + 3],
            body[base + 4],
            body[base + 5],
            body[base + 6],
            body[base + 7],
        ]) as i128;
        let shifted = cur + delta as i128;
        if shifted < 0 {
            return Err("計算 co64 chunk offset 時發生負值".to_string());
        }
        payload.extend_from_slice(&(shifted as u64).to_be_bytes());
    }
    Ok(wrap_box(*b"co64", &payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 建立最小可解析的 MP4（`ftyp` + `moov` 在 `mdat` 前，含 `vide` 軌與 `stco`）。
    fn build_minimal_faststart_mp4() -> Vec<u8> {
        let ftyp = wrap_box(*b"ftyp", b"isom\x00\x00\x02\x00isommp41");

        // hdlr: version/flags(4) + pre_defined(4) + "vide"(4) + reserved(12) + name(1)
        let mut hdlr_body = vec![0u8; 25];
        hdlr_body[8..12].copy_from_slice(b"vide");
        let hdlr = wrap_box(*b"hdlr", &hdlr_body);

        // 先放佔位 stco（1 entry），算完 moov 大小後再回填正確 mdat payload 偏移
        let mut stco_body = vec![0u8; 12];
        stco_body[7] = 1; // entry_count = 1
        let stco = wrap_box(*b"stco", &stco_body);
        let stbl = wrap_box(*b"stbl", &stco);
        let minf = wrap_box(*b"minf", &stbl);
        let mut mdia_payload = Vec::new();
        mdia_payload.extend_from_slice(&hdlr);
        mdia_payload.extend_from_slice(&minf);
        let mdia = wrap_box(*b"mdia", &mdia_payload);
        let trak = wrap_box(*b"trak", &mdia);
        let moov = wrap_box(*b"moov", &trak);

        let mdat_payload_offset = (ftyp.len() + moov.len() + 8) as u32;
        let mut stco_fixed = vec![0u8; 12];
        stco_fixed[7] = 1;
        stco_fixed[8..12].copy_from_slice(&mdat_payload_offset.to_be_bytes());
        let stco = wrap_box(*b"stco", &stco_fixed);
        let stbl = wrap_box(*b"stbl", &stco);
        let minf = wrap_box(*b"minf", &stbl);
        let mut mdia_payload = Vec::new();
        mdia_payload.extend_from_slice(&hdlr);
        mdia_payload.extend_from_slice(&minf);
        let mdia = wrap_box(*b"mdia", &mdia_payload);
        let trak = wrap_box(*b"trak", &mdia);
        let moov = wrap_box(*b"moov", &trak);

        let mdat = wrap_box(*b"mdat", b"HELLO_360_FRAME_DATA");

        let mut file = Vec::new();
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&moov);
        file.extend_from_slice(&mdat);
        file
    }

    #[test]
    fn injects_gspherical_uuid_and_shifts_faststart_stco() {
        let tmp = std::env::temp_dir().join("insv_stitch_test_spatial_native.mp4");
        let original = build_minimal_faststart_mp4();
        fs::write(&tmp, &original).unwrap();

        assert!(!has_gspherical_uuid_box(&tmp).unwrap());

        let msg = inject_gspherical_native(&tmp).unwrap();
        assert!(msg.contains("GSpherical"));
        assert!(has_gspherical_uuid_box(&tmp).unwrap());

        // 驗證 stco chunk offset 依然精準指向 "HELLO_360_FRAME_DATA"
        let injected = fs::read(&tmp).unwrap();
        let mdat_data_pos = injected
            .windows(20)
            .position(|w| w == b"HELLO_360_FRAME_DATA")
            .expect("mdat payload");
        let stco_pos = injected
            .windows(4)
            .position(|w| w == b"stco")
            .expect("stco box");
        let recorded_offset = u32::from_be_bytes([
            injected[stco_pos + 12],
            injected[stco_pos + 13],
            injected[stco_pos + 14],
            injected[stco_pos + 15],
        ]) as usize;
        assert_eq!(recorded_offset, mdat_data_pos);

        // 重複注入不應重複疊加 uuid box，檔案大小應保持不變
        let len_after_first = injected.len();
        inject_gspherical_native(&tmp).unwrap();
        let len_after_second = fs::read(&tmp).unwrap().len();
        assert_eq!(len_after_first, len_after_second);

        let _ = fs::remove_file(&tmp);
    }
}
