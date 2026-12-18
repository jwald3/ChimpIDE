//! `chimp_app` — the IDE: GPUI window, dock and tool windows (plan.md, Project Structure).
//! Pure models (keymap, project tree, languages) are kept apart from the views so they can be
//! tested without a window.

pub mod actions;
pub mod ado_state;
pub mod diff;
pub mod editor;
pub mod feedback_client;
pub mod keymap;
pub mod language_servers;
pub mod languages;
pub mod memory;
pub mod menu_bar;
pub mod project_tree;
pub mod repo;
pub mod runtime;
pub mod status;
pub mod theme;
pub mod window_state;
pub mod windows;
pub mod workspace;
