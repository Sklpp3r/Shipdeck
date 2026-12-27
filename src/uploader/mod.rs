//! Build Uploader mode: a SteamCMD front end with a GUI and a headless CLI.
//! Shares no state with the studio mode.

pub mod cli;
pub mod config;
pub mod desktop;
pub mod gui;
pub mod job;
pub mod steamcmd;
pub mod update;
pub mod vdf;
