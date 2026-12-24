//! The program Claude Code starts. It takes no arguments and reads no settings.
use std::{
    io::{IsTerminal, stdin, stdout},
    process::ExitCode,
};

fn main() -> ExitCode {
    if std::env::args_os().len() > 1 || stdin().is_terminal() {
        eprintln!("Claude Code starts this program as an MCP server. It takes no arguments.");
        return ExitCode::from(2);
    }
    match spoke_handoff::connect(stdin().lock(), stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("spoke-handoff: {e}");
            ExitCode::FAILURE
        }
    }
}
