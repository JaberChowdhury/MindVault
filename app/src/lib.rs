//! MindVault - the library half, so the shell can also be mounted
//! offscreen (see `examples/shot.rs`) without opening a real window.

pub mod app;
mod frontmatter;
mod graph;
mod graph_view;
mod autosave;
mod git;
mod shell;
mod settings;
mod pdf_export;
mod save;
mod themes;
mod trash;
mod vault_index;
mod watcher;
