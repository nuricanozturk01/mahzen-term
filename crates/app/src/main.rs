//! MahzenTerm application entry point.

// Windows: a window program, so no console window opens next to it (ignored elsewhere).
#![windows_subsystem = "windows"]

mod chrome;
mod commands;
mod feed;
mod input;
mod keyfile;
mod layout;
mod live;
mod offload;
mod palette;
mod project;
mod reserved;
mod search;
mod sessions;
mod shell;
mod state;
mod usage;

use std::process::ExitCode;

use shell::Shell;

/// Window icon, embedded as raw RGBA (128x128, drawn by `assets/icon/generate.py`).
const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-128.rgba");
const ICON_SIZE: u32 = 128;

/// The icon for every window the app opens (taskbar, Alt+Tab, window list).
pub(crate) fn app_icon() -> Option<iced::window::Icon> {
    iced::window::icon::from_rgba(ICON_RGBA.to_vec(), ICON_SIZE, ICON_SIZE).ok()
}

/// Basename of `assets/linux/mahzenterm.desktop`.
const APP_ID: &str = "mahzenterm";

/// What every window the app opens starts from: the icon and the application id.
pub(crate) fn window_defaults() -> iced::window::Settings {
    let mut settings = iced::window::Settings {
        icon: app_icon(),
        ..iced::window::Settings::default()
    };
    mahzenterm_platform::set_application_id!(settings, APP_ID);
    settings
}

fn run() -> anyhow::Result<()> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        mahzenterm_platform::console::attach_parent_console();
        println!(
            "{} {} - {}",
            mahzenterm_core::NAME,
            mahzenterm_core::VERSION,
            mahzenterm_core::SLOGAN
        );
        return Ok(());
    }
    mahzenterm_platform::console::hide_child_consoles();
    // A program started from the desktop has a bare PATH: make the usual tool folders visible to everything it starts.
    mahzenterm_platform::add_tool_dirs_to_path();
    mahzenterm_platform::check_display()?;
    // Language packs from `<config>/languages/*.toml`: new languages, servers and install lines without code.
    if let Some(dir) = mahzenterm_platform::config_dir().map(|d| d.join("languages")) {
        let (loaded, problems) = mahzenterm_core::languages::load_dir(&dir);
        tracing::info!(loaded, "language packs");
        for p in problems {
            tracing::warn!("language pack: {p}");
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    // A daemon, not a single-window application: surfaces can open in extra windows (another monitor), and the
    // main window is opened by `Shell::boot`.
    let mut app = iced::daemon(Shell::boot, Shell::update, Shell::view)
        .title(Shell::title)
        .style(Shell::style)
        .default_font(mahzenterm_ui_kit::fonts::MONO)
        .subscription(Shell::subscription);
    for face in mahzenterm_ui_kit::fonts::all() {
        app = app.font(face);
    }
    app.run()?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mahzenterm: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn the_embedded_window_icon_is_a_valid_rgba_image() {
        assert_eq!(
            super::ICON_RGBA.len(),
            (super::ICON_SIZE * super::ICON_SIZE * 4) as usize
        );
        assert!(super::app_icon().is_some());
    }
}
