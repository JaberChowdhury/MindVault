//! MindVault - the library half, so the shell can also be mounted
//! offscreen (see `examples/shot.rs`) without opening a real window.

pub mod app;
pub mod cli;
pub mod mcp;
pub mod perf;
mod commands;
mod find_replace;
mod layout;
mod attachments;
mod frontmatter;
mod graph;
mod graph_view;
mod autosave;
mod git;
mod link_rewrite;
mod links_pane;
mod shell;
mod settings;
mod pdf_export;
mod properties;
mod quick_capture;
mod recovery;
mod calendar_view;
mod canvas_pane;
mod periodic;
mod tags;
mod tasks;
mod dataview;
mod templates;
mod save;
mod themes;
mod trash;
mod vault_config;
mod vault_index;
mod watcher;
mod embeds;
mod wikilinks;
