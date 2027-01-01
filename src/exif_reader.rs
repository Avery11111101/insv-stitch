//! 零外部依賴之輕量級 JPEG EXIF 解析模組。
//!
//! 用於從 360° 照片（`.jpg` / `.jpeg`）直接讀取相機廠牌、型號、韌體、
//! 快門（`ExposureTime`）、光圈（`FNumber`）、`ISO`、焦距（`FocalLength`）與原始拍攝時間，
//! 供 YouTube 說明欄時間軸與 CC 字幕顯示，免除對外部 ExifTool 的依賴。

use std::fs::File;
use std::io::Read;
use std::path::Path;

/// 從 JPEG EXIF 讀出的相機與拍攝詳細參數。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhotoExifInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    pub exposure_time: Option<String>,
    pub f_number: Option<String>,
    pub iso: Option<u32>,
    pub focal_length: Option<String>,
    /// EXIF `DateTimeOriginal` 或 `DateTime`（格式 `YYYY:MM:DD HH:MM:SS`）。
    pub date_time_original: Option<String>,
}

/// 讀取 JPEG 檔案前 256 KiB 內的 EXIF APP1 區段並解析拍攝資訊。
pub fn read_jpeg_exif(path: &Path) -> Option<PhotoExifInfo> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("jpg" | "jpeg")) {
        return None;
    }

    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; 256 * 1024];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    parse_jpeg_exif_bytes(&buf)
}

/// 從 JPEG 位元組切片解析 EXIF（供單元測試直接呼叫）。
pub fn parse_jpeg_exif_bytes(data: &[u8]) -> Option<PhotoExifInfo> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            return None;
        }
        // 略過連續填充的 0xFF
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            return None;
        }
        let marker = data[pos];
        pos += 1;

        // SOS (0xDA) 或 EOI (0xD9) 代表已進入影像壓縮資料區
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // 無長度欄位之標記（RST0..7, SOI, TEM）
        if matches!(marker, 0xD0..=0xD8 | 0x01) {
            continue;
        }
        if pos + 2 > data.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return None;
        }
        let seg_data = &data[pos + 2..pos + seg_len];
        if marker == 0xE1 && seg_data.len() > 6 && &seg_data[0..6] == b"Exif\0\0" {
            return parse_tiff_exif(&seg_data[6..]);
        }
        pos += seg_len;
    }
    None
}

fn parse_tiff_exif(tiff: &[u8]) -> Option<PhotoExifInfo> {
    if tiff.len() < 8 {
        return None;
    }
    let little_endian = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let magic = read_u16(tiff, 2, little_endian)?;
    if magic != 42 {
        return None;
    }
    let ifd0_offset = read_u32(tiff, 4, little_endian)? as usize;

    let mut info = PhotoExifInfo::default();
    let mut exif_ifd_offset: Option<usize> = None;

    parse_ifd(tiff, ifd0_offset, little_endian, |tag, field_type, count, val_slice| {
        match tag {
            0x010F => {
                if let Some(s) = read_ascii(tiff, field_type, count, val_slice, little_endian) {
                    info.make = Some(s);
                }
            }
            0x0110 => {
                if let Some(s) = read_ascii(tiff, field_type, count, val_slice, little_endian) {
                    info.model = Some(s);
                }
            }
            0x0131 => {
                if let Some(s) = read_ascii(tiff, field_type, count, val_slice, little_endian) {
                    info.software = Some(s);
                }
            }
            0x0132 => {
                if info.date_time_original.is_none() {
                    if let Some(s) = read_ascii(tiff, field_type, count, val_slice, little_endian) {
                        info.date_time_original = Some(s);
                    }
                }
            }
            0x8769 => {
                if let Some(off) = read_single_u32(field_type, count, val_slice, little_endian) {
                    exif_ifd_offset = Some(off as usize);
                }
            }
            _ => {}
        }
    });

    if let Some(sub_off) = exif_ifd_offset {
        parse_ifd(tiff, sub_off, little_endian, |tag, field_type, count, val_slice| {
            match tag {
                0x829A => {
                    if let Some((num, den)) =
                        read_rational(tiff, field_type, count, val_slice, little_endian)
                    {
                        info.exposure_time = format_exposure_time(num, den);
                    }
                }
                0x829D => {
                    if let Some((num, den)) =
                        read_rational(tiff, field_type, count, val_slice, little_endian)
                    {
                        info.f_number = format_f_number(num, den);
                    }
                }
                0x8827 => {
                    if let Some(iso) = read_single_u32(field_type, count, val_slice, little_endian) {
                        if iso > 0 {
                            info.iso = Some(iso);
                        }
                    }
                }
                0x9003 => {
                    if let Some(s) = read_ascii(tiff, field_type, count, val_slice, little_endian) {
                        info.date_time_original = Some(s);
                    }
                }
                0x920A => {
                    if let Some((num, den)) =
                        read_rational(tiff, field_type, count, val_slice, little_endian)
                    {
                        info.focal_length = format_focal_length(num, den);
                    }
                }
                _ => {}
            }
        });
    }

    if info == PhotoExifInfo::default() {
        None
    } else {
        Some(info)
    }
}

fn parse_ifd<F>(tiff: &[u8], offset: usize, le: bool, mut on_entry: F)
where
    F: FnMut(u16, u16, u32, &[u8]),
{
    let Some(entry_count) = read_u16(tiff, offset, le) else {
        return;
    };
    let base = offset + 2;
    for i in 0..entry_count as usize {
        let pos = base + i * 12;
        if pos + 12 > tiff.len() {
            break;
        }
        let Some(tag) = read_u16(tiff, pos, le) else {
            break;
        };
        let Some(field_type) = read_u16(tiff, pos + 2, le) else {
            break;
        };
        let Some(count) = read_u32(tiff, pos + 4, le) else {
            break;
        };
        let val_slice = &tiff[pos + 8..pos + 12];
        on_entry(tag, field_type, count, val_slice);
    }
}

fn read_u16(buf: &[u8], offset: usize, le: bool) -> Option<u16> {
    let slice = buf.get(offset..offset + 2)?;
    Some(if le {
        u16::from_le_bytes([slice[0], slice[1]])
    } else {
        u16::from_be_bytes([slice[0], slice[1]])
    })
}

fn read_u32(buf: &[u8], offset: usize, le: bool) -> Option<u32> {
    let slice = buf.get(offset..offset + 4)?;
    Some(if le {
        u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
    } else {
        u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
    })
}

fn read_single_u32(field_type: u16, count: u32, val_slice: &[u8], le: bool) -> Option<u32> {
    if count == 0 || val_slice.len() < 4 {
        return None;
    }
    match field_type {
        3 => read_u16(val_slice, 0, le).map(u32::from), // SHORT
        4 => read_u32(val_slice, 0, le),                // LONG
        _ => None,
    }
}

fn read_ascii(
    tiff: &[u8],
    field_type: u16,
    count: u32,
    val_slice: &[u8],
    le: bool,
) -> Option<String> {
    if field_type != 2 || count == 0 {
        return None;
    }
    let len = count as usize;
    let raw = if len <= 4 {
        &val_slice[..len]
    } else {
        let off = read_u32(val_slice, 0, le)? as usize;
        tiff.get(off..off.checked_add(len)?)?
    };
    let trimmed = raw
        .split(|&b| b == 0)
        .next()
        .unwrap_or(raw);
    let text = String::from_utf8_lossy(trimmed).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn read_rational(
    tiff: &[u8],
    field_type: u16,
    count: u32,
    val_slice: &[u8],
    le: bool,
) -> Option<(u32, u32)> {
    // 5 = RATIONAL (unsigned), 10 = SRATIONAL (signed, 拍攝數值皆為正)
    if (field_type != 5 && field_type != 10) || count == 0 {
        return None;
    }
    let off = read_u32(val_slice, 0, le)? as usize;
    let num = read_u32(tiff, off, le)?;
    let den = read_u32(tiff, off + 4, le)?;
    if den == 0 {
        return None;
    }
    Some((num, den))
}

/// 將快門時間（有理數秒）格式化為友善字串（如 `1/100s`、`0.5s`、`2s`）。
pub fn format_exposure_time(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let secs = num as f64 / den as f64;
    if secs < 0.25 {
        let inv = (den as f64 / num as f64).round() as u32;
        if inv >= 1 {
            return Some(format!("1/{inv}s"));
        }
    }
    if (secs - secs.round()).abs() < 0.01 {
        Some(format!("{}s", secs.round() as u32))
    } else {
        let s = format!("{secs:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        Some(format!("{trimmed}s"))
    }
}

/// 將光圈值格式化為 `f/2.0`、`f/2.8`。
pub fn format_f_number(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let val = num as f64 / den as f64;
    Some(format!("f/{val:.1}"))
}

/// 將焦距格式化為 `1.7mm`、`24mm`。
pub fn format_focal_length(num: u32, den: u32) -> Option<String> {
    if num == 0 || den == 0 {
        return None;
    }
    let val = num as f64 / den as f64;
    if (val - val.round()).abs() < 0.05 {
        Some(format!("{}mm", val.round() as u32))
    } else {
        Some(format!("{val:.1}mm"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_exposure_aperture_and_focal_length() {
        assert_eq!(format_exposure_time(1, 100).as_deref(), Some("1/100s"));
        assert_eq!(format_exposure_time(10, 1000).as_deref(), Some("1/100s"));
        assert_eq!(format_exposure_time(1, 2).as_deref(), Some("0.5s"));
        assert_eq!(format_exposure_time(2, 1).as_deref(), Some("2s"));
        assert_eq!(format_f_number(20, 10).as_deref(), Some("f/2.0"));
        assert_eq!(format_focal_length(17, 10).as_deref(), Some("1.7mm"));
        assert_eq!(format_focal_length(240, 10).as_deref(), Some("24mm"));
    }

    #[test]
    fn parses_real_sample_jpg_if_present() {
        let sample = Path::new("output/IMG_20270101_130900_00_034.jpg");
        if !sample.is_file() {
            return;
        }
        let info = read_jpeg_exif(sample).expect("應成功解析真實 X5 樣本照片 EXIF");
        assert_eq!(info.model.as_deref(), Some("Insta360 X5"));
        assert_eq!(info.f_number.as_deref(), Some("f/2.0"));
        assert!(info.exposure_time.is_some());
        assert!(info.iso.is_some());
    }
}
