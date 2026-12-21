//! `mindvault` — the headless CLI binary.
//!
//! Deliberately separate from the GUI binary (`src/main.rs`): this
//! entry point never initialises GPUI or opens a window, it just
//! forwards to [`markdown_editor::cli::run`]. See that module (or
//! `mindvault --help`) for the command set.

fn main() -> std::process::ExitCode {
    // `args_os` + lossy conversion: a non-UTF8 argument becomes a
    // replacement-character string (and then a clean "not found" /
    // usage error) instead of the panic `std::env::args` would raise.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let code = markdown_editor::cli::run(args);
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
