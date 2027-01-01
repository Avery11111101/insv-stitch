//! 來源素材掃描模組。
//!
//! Insta360 X5 為單一 `.insv` 內含雙鏡頭軌道，因此以單檔為任務單位。
//! 若未指定來源路徑，會自動探測各磁碟代號下的 `DCIM\Camera01`。

use std::fs;
use std::path::{Path, PathBuf};

/// 判斷路徑是否為純 ASCII（用於決定是否直讀免複製）。
pub fn is_ascii_path(path: &Path) -> bool {
    path.to_str().map(|s| s.is_ascii()).unwrap_or(false)
}

/// 判斷檔案是否為支援的 Insta360 原始素材副檔名。
pub fn is_supported_source(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            lower == "insv" || lower == "insp"
        }
        None => false,
    }
}

/// 掃描指定目錄下所有 `.insv` / `.insp` 素材（依檔名排序）。
pub fn scan_directory(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.exists() {
        return Err(format!("來源路徑不存在：{}", dir.display()));
    }
    if dir.is_file() {
        if is_supported_source(dir) {
            return Ok(vec![dir.to_path_buf()]);
        }
        return Err(format!("不支援的來源檔案格式：{}", dir.display()));
    }

    let mut found = Vec::new();
    collect_recursive(dir, &mut found)?;
    found.sort();
    Ok(found)
}

fn collect_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("無法讀取目錄 {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("讀取目錄項目失敗：{e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_recursive(&path, out)?;
        } else if path.is_file() && is_supported_source(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// 從 Insta360 檔名解析時間戳記（`YYYYMMDD_HHMMSS`）。
/// 支援格式例如：`VID_20270101_143907_00_059.insv`、`IMG_20270101_130900_00_034.insp`。
pub fn parse_filename_timestamp(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let parts: Vec<&str> = stem.split('_').collect();
    for pair in parts.windows(2) {
        let d = pair[0];
        let t = pair[1];
        if d.len() == 8
            && t.len() == 6
            && d.bytes().all(|b| b.is_ascii_digit())
            && t.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(format!("{d}_{t}"));
        }
    }
    None
}

/// 將使用者輸入的時間邊界正規化為 `YYYYMMDD_HHMMSS`。
/// 支援：`YYYY-MM-DD`、`YYYY-MM-DD HH:MM`、`YYYY-MM-DD HH:MM:SS`、`YYYY-MM-DDTHH:MM:SS`、`YYYYMMDD_HHMMSS`。
pub fn normalize_time_bound(raw: &str, is_end: bool) -> Result<String, String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let normalized = match digits.len() {
        8 => {
            let suffix = if is_end { "235959" } else { "000000" };
            format!("{digits}_{suffix}")
        }
        12 => {
            let suffix = if is_end { "59" } else { "00" };
            format!("{}_{}{}", &digits[0..8], &digits[8..12], suffix)
        }
        14 => format!("{}_{}", &digits[0..8], &digits[8..14]),
        _ => {
            return Err(format!(
                "無法解析時間格式：{raw}（請使用 YYYY-MM-DD 或 YYYY-MM-DD HH:MM[:SS] 或 YYYYMMDD_HHMMSS）"
            ));
        }
    };
    Ok(normalized)
}

/// 依時間區間（含上下界）篩選素材清單。
pub fn filter_by_time_range(
    paths: Vec<PathBuf>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    if from.is_none() && to.is_none() {
        return Ok(paths);
    }
    let from_key = match from {
        Some(f) => Some(normalize_time_bound(f, false)?),
        None => None,
    };
    let to_key = match to {
        Some(t) => Some(normalize_time_bound(t, true)?),
        None => None,
    };

    let filtered = paths
        .into_iter()
        .filter(|path| {
            let Some(ts) = parse_filename_timestamp(path) else {
                return false;
            };
            if let Some(ref lo) = from_key {
                if ts.as_str() < lo.as_str() {
                    return false;
                }
            }
            if let Some(ref hi) = to_key {
                if ts.as_str() > hi.as_str() {
                    return false;
                }
            }
            true
        })
        .collect();
    Ok(filtered)
}

/// 自動偵測 Windows 記憶卡上常見的 `DCIM\Camera01` 目錄。
pub fn detect_sd_camera_dirs() -> Vec<PathBuf> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        for letter in b'D'..=b'Z' {
            let candidate = PathBuf::from(format!("{}:\\DCIM\\Camera01", letter as char));
            if candidate.is_dir() {
                dirs.push(candidate);
            }
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_path_detection_works() {
        assert!(is_ascii_path(Path::new("E:/DCIM/Camera01/VID_001.insv")));
        assert!(!is_ascii_path(Path::new("D:/專案影片/測試.insv")));
    }

    #[test]
    fn extension_filter_works() {
        assert!(is_supported_source(Path::new("VID_20270101_001.insv")));
        assert!(is_supported_source(Path::new("IMG_001.INSP")));
        assert!(!is_supported_source(Path::new("clip.mp4")));
    }

    #[test]
    fn time_range_filter_works() {
        let img = PathBuf::from("IMG_20270101_130900_00_034.insp");
        let vid = PathBuf::from("VID_20270101_143907_00_059.insv");
        assert_eq!(parse_filename_timestamp(&img), Some("20270101_130900".to_string()));
        assert_eq!(parse_filename_timestamp(&vid), Some("20270101_143907".to_string()));

        let only_afternoon = filter_by_time_range(
            vec![img.clone(), vid.clone()],
            Some("2027-01-01 14:00"),
            Some("2027-01-01 15:00"),
        )
        .expect("filter");
        assert_eq!(only_afternoon, vec![vid]);

        let whole_day = filter_by_time_range(
            vec![img.clone(), PathBuf::from("VID_20270102_010000_00_001.insv")],
            Some("2027-01-01"),
            Some("2027-01-01"),
        )
        .expect("filter");
        assert_eq!(whole_day, vec![img]);
    }
}
