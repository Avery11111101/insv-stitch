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

/// 自動偵測 Windows 記憶卡上常見的 `DCIM\Camera01` 目錄。
pub fn detect_sd_camera_dirs() -> Vec<PathBuf> {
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
}
