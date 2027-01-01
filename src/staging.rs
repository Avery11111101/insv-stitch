//! 純 ASCII 暫存隔離與三層清理機制。
//!
//! 1. 單檔結束即清：`JobTempDir` 實作 `Drop`，無論成功或失敗都會自動刪除該筆 `job_*`。
//! 2. 啟動孤兒清掃：`clean_orphan_jobs` 會清除上次異常中斷遺留的 `job_*` 目錄。
//! 3. 零額外複製：來源為純 ASCII 路徑時直讀；中文路徑優先使用 `hard_link`（解除連結不傷原檔）；
//!    輸出完成後優先執行同磁碟機 `fs::rename` 瞬間移回中文專案目錄。

use crate::scanner::is_ascii_path;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 單一轉檔任務的 RAII 暫存目錄。離開作用域時會自動刪除。
pub struct JobTempDir {
    path: PathBuf,
}

impl JobTempDir {
    /// 在 `temp_root` 下建立新的 `job_<timestamp>_<id>` 目錄。
    pub fn create(temp_root: &Path, job_id: &str) -> Result<Self, String> {
        if !is_ascii_path(temp_root) {
            return Err(format!(
                "暫存根目錄必須為純 ASCII 路徑（避免 MediaSDK 中文路徑錯誤）：{}",
                temp_root.display()
            ));
        }
        fs::create_dir_all(temp_root)
            .map_err(|e| format!("無法建立暫存根目錄 {}: {e}", temp_root.display()))?;
        let dir = temp_root.join(format!("job_{job_id}"));
        fs::create_dir_all(&dir)
            .map_err(|e| format!("無法建立任務暫存目錄 {}: {e}", dir.display()))?;
        Ok(Self { path: dir })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for JobTempDir {
    fn drop(&mut self) {
        if self.path.exists() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// 產生純 ASCII 的唯一任務識別碼（供暫存目錄命名）。
pub fn new_job_id(seq: usize) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{millis}_{seq:04}")
}

/// 清掃暫存根目錄中上次異常中斷遺留的 `job_*` 孤兒資料夾，回傳清理數量。
pub fn clean_orphan_jobs(temp_root: &Path) -> Result<usize, String> {
    if !temp_root.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    let entries = fs::read_dir(temp_root)
        .map_err(|e| format!("無法讀取暫存根目錄 {}: {e}", temp_root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("讀取暫存項目失敗：{e}"))?;
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with("job_") {
                    fs::remove_dir_all(&path)
                        .map_err(|e| format!("無法移除孤兒暫存 {}: {e}", path.display()))?;
                    removed += 1;
                }
            }
        }
    }
    Ok(removed)
}

/// 準備給 MediaSDK 讀取的輸入路徑：
/// - 若原路徑為純 ASCII，直接回傳原路徑（SD 卡直讀免複製）。
/// - 若原路徑含中文，優先建立 NTFS `hard_link` 至暫存目錄；跨磁碟無法 link 時才 fallback 複製。
pub fn prepare_input_path(source: &Path, job_dir: &Path) -> Result<(PathBuf, &'static str), String> {
    if is_ascii_path(source) {
        return Ok((source.to_path_buf(), "direct_read"));
    }
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("insv")
        .to_ascii_lowercase();
    let staged = job_dir.join(format!("input.{ext}"));
    if fs::hard_link(source, &staged).is_ok() {
        return Ok((staged, "hard_link"));
    }
    fs::copy(source, &staged)
        .map_err(|e| format!("無法將非 ASCII 來源暫存至 {}: {e}", staged.display()))?;
    Ok((staged, "copy_fallback"))
}

/// 將暫存輸出檔移回目標中文專案目錄（驗證檔案大小 > 0）。
/// 優先使用同磁碟機 O(1) `rename`；若跨磁碟機失敗，改採 copy + size check + remove。
pub fn commit_output_file(staged_output: &Path, final_output: &Path) -> Result<&'static str, String> {
    let meta = fs::metadata(staged_output)
        .map_err(|e| format!("找不到暫存輸出檔 {}: {e}", staged_output.display()))?;
    if meta.len() == 0 {
        return Err(format!("暫存輸出檔大小為 0，中止搬移：{}", staged_output.display()));
    }
    if let Some(parent) = final_output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("無法建立輸出目錄 {}: {e}", parent.display()))?;
        }
    }
    if final_output.exists() {
        fs::remove_file(final_output)
            .map_err(|e| format!("無法覆蓋既有輸出檔 {}: {e}", final_output.display()))?;
    }
    if fs::rename(staged_output, final_output).is_ok() {
        return Ok("rename");
    }
    let copied = fs::copy(staged_output, final_output)
        .map_err(|e| format!("跨磁碟複製輸出檔失敗 {}: {e}", final_output.display()))?;
    if copied != meta.len() {
        let _ = fs::remove_file(final_output);
        return Err("跨磁碟複製大小不一致，已取消並保留原狀態".to_string());
    }
    let _ = fs::remove_file(staged_output);
    Ok("cross_drive_copy")
}

/// 查詢指定路徑所在磁碟機的可用空間（位元組）。非 Windows 平台或失敗時回傳 `None`。
pub fn get_free_space_bytes(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        extern "system" {
            fn GetDiskFreeSpaceExW(
                lp_directory_name: *const u16,
                lp_free_bytes_available_to_caller: *mut u64,
                lp_total_number_of_bytes: *mut u64,
                lp_total_number_of_free_bytes: *mut u64,
            ) -> i32;
        }
        let check_target = existing_ancestor(path)?;
        let mut wide: Vec<u16> = check_target.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_avail = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        // SAFETY: wide 為以 null 結尾的 UTF-16 字串，三個輸出指標皆指向有效的區域變數。
        let ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
        };
        if ok != 0 {
            return Some(free_avail);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    None
}

#[cfg(windows)]
fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut cur = path.to_path_buf();
    while !cur.exists() {
        if !cur.pop() {
            return None;
        }
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_temp_dir_drops_and_cleans_orphans() {
        let base = std::env::temp_dir().join(format!("insv_stitch_test_{}", new_job_id(99)));
        let orphan = base.join("job_old_orphan");
        fs::create_dir_all(&orphan).expect("create orphan");

        let created_path = {
            let job = JobTempDir::create(&base, "unit_001").expect("create job dir");
            assert!(job.path().exists());
            job.path().to_path_buf()
        };
        assert!(!created_path.exists(), "Drop 應自動刪除任務暫存目錄");

        let removed = clean_orphan_jobs(&base).expect("clean orphans");
        assert_eq!(removed, 1);
        assert!(!orphan.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_output_moves_non_empty_file_and_rejects_empty() {
        let base = std::env::temp_dir().join(format!("insv_stitch_move_{}", new_job_id(1)));
        fs::create_dir_all(&base).expect("mkdir");
        let staged = base.join("out.mp4");
        let target = base.join("中文輸出").join("final.mp4");

        fs::write(&staged, b"dummy").expect("write");
        let mode = commit_output_file(&staged, &target).expect("commit");
        assert_eq!(mode, "rename");
        assert!(target.exists());
        assert!(!staged.exists());

        let empty = base.join("empty.mp4");
        fs::write(&empty, b"").expect("write empty");
        assert!(commit_output_file(&empty, &target).is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
