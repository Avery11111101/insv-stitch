//! 任務佇列與斷點續傳狀態檔（JSON）。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// 單一來源檔案的處理狀態。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Pending,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub source_path: String,
    pub output_path: String,
    pub status: JobStatus,
    pub last_error: Option<String>,
    pub has_spherical_metadata: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct StateStore {
    pub jobs: BTreeMap<String, JobRecord>,
}

impl StateStore {
    pub fn load_or_empty(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("無法讀取狀態檔 {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("狀態檔 JSON 格式錯誤 {}: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("無法建立狀態檔目錄 {}: {e}", parent.display()))?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化狀態檔失敗：{e}"))?;
        fs::write(path, json)
            .map_err(|e| format!("無法寫入狀態檔 {}: {e}", path.display()))
    }

    pub fn is_completed(&self, source_key: &str) -> bool {
        self.jobs
            .get(source_key)
            .map(|r| r.status == JobStatus::Completed)
            .unwrap_or(false)
    }

    pub fn mark_completed(&mut self, source_key: &str, output_path: &Path, spherical: Option<bool>) {
        self.jobs.insert(
            source_key.to_string(),
            JobRecord {
                source_path: source_key.to_string(),
                output_path: output_path.to_string_lossy().into_owned(),
                status: JobStatus::Completed,
                last_error: None,
                has_spherical_metadata: spherical,
            },
        );
    }

    pub fn mark_pending(&mut self, source_key: &str, output_path: &Path) {
        if self.is_completed(source_key) {
            return;
        }
        self.jobs.insert(
            source_key.to_string(),
            JobRecord {
                source_path: source_key.to_string(),
                output_path: output_path.to_string_lossy().into_owned(),
                status: JobStatus::Pending,
                last_error: None,
                has_spherical_metadata: None,
            },
        );
    }

    pub fn mark_failed(&mut self, source_key: &str, output_path: &Path, error: String) {
        self.jobs.insert(
            source_key.to_string(),
            JobRecord {
                source_path: source_key.to_string(),
                output_path: output_path.to_string_lossy().into_owned(),
                status: JobStatus::Failed,
                last_error: Some(error),
                has_spherical_metadata: None,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_completed_and_failed_jobs() {
        let mut store = StateStore::default();
        assert!(!store.is_completed("a.insv"));
        store.mark_completed("a.insv", Path::new("out/a.mp4"), Some(true));
        assert!(store.is_completed("a.insv"));
        store.mark_failed("b.insv", Path::new("out/b.mp4"), "boom".to_string());
        assert!(!store.is_completed("b.insv"));
        store.mark_pending("a.insv", Path::new("out/a.mp4"));
        assert!(store.is_completed("a.insv"));
        store.mark_pending("c.insv", Path::new("out/c.mp4"));
        assert_eq!(store.jobs.get("c.insv").unwrap().status, JobStatus::Pending);
    }
}
