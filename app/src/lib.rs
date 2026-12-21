//! MindVault - the library half, so the shell can also be mounted
//! offscreen (see `examples/shot.rs`) without opening a real window.

pub mod app;
mod frontmatter;
mod autosave;
mod git;
mod shell;
mod settings;
mod pdf_export;
mod properties;
mod tags;
mod save;
mod themes;
mod trash;
mod vault_index;
mod watcher;
