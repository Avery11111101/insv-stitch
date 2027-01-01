//! 零外部依賴的 GitHub Releases 版本檢查模組。
//!
//! - 啟動時於背景自動查詢 `Avery11111101/insv-stitch` 的最新正式版與預發佈（測試）版。
//! - Windows 使用 PowerShell `Invoke-RestMethod`（帶 `CREATE_NO_WINDOW`）；macOS/Linux 使用 `curl`。
//! - 失敗時靜默回傳錯誤訊息，絕不阻塞或影響正常轉檔功能。

use crate::process_util::command_no_window;
use serde_json::Value;

const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/Avery11111101/insv-stitch/releases?per_page=10";

/// 單一 GitHub Release 摘要資訊。
#[derive(Debug, Clone)]
pub(crate) struct ReleaseInfo {
    pub tag: String,
    pub name: String,
    pub html_url: String,
    pub is_prerelease: bool,
}

/// 版本檢查結果。
#[derive(Debug, Clone, Default)]
pub(crate) struct UpdateStatus {
    pub current_version: String,
    pub latest_stable: Option<ReleaseInfo>,
    pub latest_prerelease: Option<ReleaseInfo>,
    pub has_newer_stable: bool,
    pub error: Option<String>,
}

/// 解析版本字串（例如 `"v0.3.1"`、`"0.10.0-beta.1"`）為數字片段 `(major, minor, patch)`。
pub(crate) fn parse_version_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let numeric_part = trimmed.split(['-', '+', '_']).next()?;
    let mut parts = numeric_part.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// 判斷候選 tag 是否高於目前版本。
pub(crate) fn is_newer_version(current: &str, candidate_tag: &str) -> bool {
    match (parse_version_tuple(current), parse_version_tuple(candidate_tag)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// 從 GitHub Releases JSON 陣列解析最新正式版與最新預發佈版。
pub(crate) fn parse_releases_json(json_text: &str, current_version: &str) -> UpdateStatus {
    let mut status = UpdateStatus {
        current_version: current_version.to_string(),
        ..Default::default()
    };

    let parsed: Value = match serde_json::from_str(json_text) {
        Ok(v) => v,
        Err(e) => {
            status.error = Some(format!("解析 GitHub Release 回應失敗：{e}"));
            return status;
        }
    };

    let list = match parsed.as_array() {
        Some(arr) => arr,
        None => {
            // PowerShell ConvertTo-Json 在只有 1 筆時可能輸出單一物件而非陣列
            if parsed.is_object() {
                if let Some(info) = value_to_release(&parsed) {
                    if info.is_prerelease {
                        status.latest_prerelease = Some(info);
                    } else {
                        status.has_newer_stable = is_newer_version(current_version, &info.tag);
                        status.latest_stable = Some(info);
                    }
                }
            }
            return status;
        }
    };

    for item in list {
        if item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(info) = value_to_release(item) else {
            continue;
        };
        if info.is_prerelease {
            if status.latest_prerelease.is_none() {
                status.latest_prerelease = Some(info);
            }
        } else if status.latest_stable.is_none() {
            status.has_newer_stable = is_newer_version(current_version, &info.tag);
            status.latest_stable = Some(info);
        }
        if status.latest_stable.is_some() && status.latest_prerelease.is_some() {
            break;
        }
    }

    status
}

fn value_to_release(val: &Value) -> Option<ReleaseInfo> {
    let tag = val.get("tag_name")?.as_str()?.trim().to_string();
    let html_url = val.get("html_url")?.as_str()?.trim().to_string();
    if tag.is_empty() || html_url.is_empty() {
        return None;
    }
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag)
        .to_string();
    let is_prerelease = val
        .get("prerelease")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(ReleaseInfo {
        tag,
        name,
        html_url,
        is_prerelease,
    })
}

/// 連線 GitHub API 檢查最新正式版與測試版（建議於背景執行緒呼叫）。
pub(crate) fn check_github_updates() -> UpdateStatus {
    let current = env!("CARGO_PKG_VERSION");
    match fetch_releases_json() {
        Ok(raw) => parse_releases_json(&raw, current),
        Err(err) => UpdateStatus {
            current_version: current.to_string(),
            error: Some(err),
            ..Default::default()
        },
    }
}

fn fetch_releases_json() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             $res = Invoke-RestMethod -Uri '{GITHUB_RELEASES_API}' \
             -Headers @{{'User-Agent'='insv-stitch'; 'Accept'='application/vnd.github+json'}} \
             -TimeoutSec 8; \
             $res | ConvertTo-Json -Depth 4 -Compress"
        );
        let output = command_no_window("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map_err(|e| format!("啟動版本檢查失敗：{e}"))?;
        if !output.status.success() {
            return Err("無法連線 GitHub 檢查更新（可能離線或逾時）".to_string());
        }
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    #[cfg(not(target_os = "windows"))]
    {
        let output = command_no_window("curl")
            .args([
                "-fsSL",
                "--max-time",
                "8",
                "-H",
                "User-Agent: insv-stitch",
                "-H",
                "Accept: application/vnd.github+json",
                GITHUB_RELEASES_API,
            ])
            .output()
            .map_err(|e| format!("啟動 curl 檢查更新失敗：{e}"))?;
        if !output.status.success() {
            return Err("無法連線 GitHub 檢查更新（可能離線或逾時）".to_string());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// 在系統預設瀏覽器開啟指定網址（如 GitHub Release 下載頁面）。
pub(crate) fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = command_no_window("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = command_no_window("open").arg(url).spawn();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = command_no_window("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_parses_stable_and_prerelease() {
        assert!(is_newer_version("0.1.0", "v0.3.0"));
        assert!(is_newer_version("0.9.0", "v0.10.0"));
        assert!(!is_newer_version("0.3.0", "v0.3.0"));
        assert!(!is_newer_version("0.4.0", "v0.3.9"));

        let sample = r#"[
            {"tag_name":"pre-20270101-abc","name":"Pre-release","html_url":"https://example.com/pre","prerelease":true,"draft":false},
            {"tag_name":"v0.3.0","name":"Release 0.3.0","html_url":"https://example.com/v030","prerelease":false,"draft":false}
        ]"#;
        let status = parse_releases_json(sample, "0.1.0");
        assert!(status.has_newer_stable);
        assert_eq!(status.latest_stable.unwrap().tag, "v0.3.0");
        assert_eq!(status.latest_prerelease.unwrap().tag, "pre-20270101-abc");
    }
}
