//! Everything wrat does that isn't drawing: recording, the spectrum, engines,
//! clean-up, pasting, history, settings, the global-hotkey daemon. The terminal
//! app (`crates/tui`) and the native app (`app/`) are two faces on this.

pub mod access;
pub mod audio;
pub mod child;
pub mod clipboard;
pub mod commands;
pub mod config;
pub mod daemon;
#[cfg(not(target_os = "macos"))]
pub mod desktop_entry;
pub mod dsp;
pub mod engine;
pub mod folders;
pub mod history;
pub mod hotkeys;
pub mod icon;
pub mod live;
#[cfg(target_os = "macos")]
pub mod macapp;
pub mod media;
pub mod meeting;
pub mod noise;
pub mod notes;
pub mod onboard;
pub mod palette;
pub mod paste;
pub(crate) mod pauses;
pub mod polish;
pub mod private;
pub mod scene;
pub mod search;
pub mod segments;
pub mod service;
#[cfg(target_os = "macos")]
pub mod systap;
pub mod take;
pub mod update;
#[cfg(windows)]
pub(crate) mod win;
