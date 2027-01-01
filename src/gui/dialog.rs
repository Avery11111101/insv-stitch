//! 零外部依賴的原生檔案／資料夾瀏覽對話框。
//!
//! - Windows：背景執行 PowerShell 呼叫 `System.Windows.Forms`（帶 `CREATE_NO_WINDOW`，不閃出黑框）。
//! - macOS：呼叫 `osascript` 原生 Finder 選取視窗。
//! - 其他系統：嘗試呼叫 `zenity`。

use std::path::PathBuf;
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 瀏覽結果要寫回哪個 GUI 欄位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerTarget {
    ScanSource,
    MergeInputDir,
    MergeOutputFile,
    SdkExePath,
    ModelRootDir,
    TempRootDir,
    OutputDir,
    FfprobePath,
    FfmpegPath,
    ExiftoolPath,
    SpatialMediaPath,
}

/// 對話框類型與顯示標題／篩選器。
#[derive(Debug, Clone)]
pub(crate) enum PickerKind {
    Folder {
        title: &'static str,
    },
    OpenFile {
        title: &'static str,
        /// WinForms 篩選器格式，例如 `"執行檔 (*.exe)|*.exe|所有檔案 (*.*)|*.*"`。
        win_filter: &'static str,
    },
    SaveFile {
        title: &'static str,
        win_filter: &'static str,
        default_name: &'static str,
    },
}

/// 開啟原生檔案／資料夾選擇視窗；使用者取消或系統不支援時回傳 `None`。
pub(crate) fn pick_path(kind: &PickerKind) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return pick_path_windows(kind);
    }
    #[cfg(target_os = "macos")]
    {
        return pick_path_macos(kind);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        pick_path_zenity(kind)
    }
}

#[cfg(target_os = "windows")]
fn escape_ps_single(input: &str) -> String {
    input.replace('\'', "''")
}

#[cfg(target_os = "windows")]
fn pick_path_windows(kind: &PickerKind) -> Option<PathBuf> {
    let script = match kind {
        PickerKind::Folder { title } => format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{}'; \
             $d.ShowNewFolderButton = $true; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.SelectedPath) }}",
            escape_ps_single(title)
        ),
        PickerKind::OpenFile { title, win_filter } => format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{}'; \
             $d.Filter = '{}'; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.FileName) }}",
            escape_ps_single(title),
            escape_ps_single(win_filter)
        ),
        PickerKind::SaveFile {
            title,
            win_filter,
            default_name,
        } => format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.SaveFileDialog; \
             $d.Title = '{}'; \
             $d.Filter = '{}'; \
             $d.FileName = '{}'; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.Write($d.FileName) }}",
            escape_ps_single(title),
            escape_ps_single(win_filter),
            escape_ps_single(default_name)
        ),
    };

    let output = Command::new("powershell")
        .args(["-NoProfile", "-Sta", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(target_os = "macos")]
fn escape_osascript(input: &str) -> String {
    input.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn pick_path_macos(kind: &PickerKind) -> Option<PathBuf> {
    let script = match kind {
        PickerKind::Folder { title } => format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            escape_osascript(title)
        ),
        PickerKind::OpenFile { title, .. } => format!(
            "POSIX path of (choose file with prompt \"{}\")",
            escape_osascript(title)
        ),
        PickerKind::SaveFile {
            title,
            default_name,
            ..
        } => format!(
            "POSIX path of (choose file name with prompt \"{}\" default name \"{}\")",
            escape_osascript(title),
            escape_osascript(default_name)
        ),
    };

    let output = Command::new("osascript").args(["-e", &script]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn pick_path_zenity(kind: &PickerKind) -> Option<PathBuf> {
    let mut cmd = Command::new("zenity");
    cmd.arg("--file-selection");
    match kind {
        PickerKind::Folder { title } => {
            cmd.arg("--directory").arg(format!("--title={title}"));
        }
        PickerKind::OpenFile { title, .. } => {
            cmd.arg(format!("--title={title}"));
        }
        PickerKind::SaveFile {
            title,
            default_name,
            ..
        } => {
            cmd.arg("--save")
                .arg("--confirm-overwrite")
                .arg(format!("--title={title}"))
                .arg(format!("--filename={default_name}"));
        }
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn escapes_powershell_single_quotes() {
        assert_eq!(escape_ps_single("A'B'C"), "A''B''C");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn escapes_osascript_quotes_and_backslashes() {
        assert_eq!(escape_osascript("A\\B\"C"), "A\\\\B\\\"C");
    }
}
