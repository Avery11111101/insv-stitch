//! 跨平台子行程建立工具。
//!
//! 在 Windows 下自動加上 `CREATE_NO_WINDOW`（`0x0800_0000`），避免從桌面 GUI 呼叫
//! `MediaSDKTest.exe`、`ffmpeg`、`ffprobe`、`exiftool`、`python`、`where.exe` 等工具時閃出黑框終端機。

use std::ffi::OsStr;
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 建立預設隱藏主控台視窗（僅 Windows 生效）的 `Command`。
pub(crate) fn command_no_window<S: AsRef<OsStr>>(program: S) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}
