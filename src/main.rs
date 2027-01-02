#![cfg_attr(
    all(feature = "gui", target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use std::process::ExitCode;

mod cli;
mod config;
mod encoding;
mod exif_reader;
mod ffmpeg_rules;
#[cfg(feature = "gui")]
mod gui;
mod i18n;
mod media_verify;
mod merge;
mod merge_encoder;
mod metadata;
mod pipeline;
mod probe;
mod process_util;
mod progress_parser;
mod scanner;
mod sdk;
mod spatial_media;
mod staging;
mod state;
mod subtitle;
mod timeline;

/// 在 Windows GUI Release 版（`windows_subsystem = "windows"`）中，
/// 若使用者是從終端機帶參數呼叫 CLI 子指令，嘗試附加至父層終端機以正常輸出文字；
/// 雙擊啟動或無參數開啟視窗時不執行，避免彈出任何終端機視窗。
#[cfg(all(feature = "gui", target_os = "windows", not(debug_assertions)))]
fn attach_parent_console_if_cli() {
    let has_cli_args = std::env::args()
        .nth(1)
        .map(|arg| arg != "gui")
        .unwrap_or(false);
    if has_cli_args {
        const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
        extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() -> ExitCode {
    #[cfg(all(feature = "gui", target_os = "windows", not(debug_assertions)))]
    attach_parent_console_if_cli();

    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("❌ 執行失敗：{err}");
            ExitCode::FAILURE
        }
    }
}
