use std::process::ExitCode;

mod cli;
mod config;
mod encoding;
#[cfg(feature = "gui")]
mod gui;
mod merge;
mod metadata;
mod pipeline;
mod probe;
mod scanner;
mod sdk;
mod staging;
mod state;

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("❌ 執行失敗：{err}");
            ExitCode::FAILURE
        }
    }
}
