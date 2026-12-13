//! Chess Study for Omarchy — library root shared by `chess-study` binary and
//! headless GTK 4 / Libadwaita user-flow integration tests.

pub mod app;
pub mod assets;
pub mod audio;
pub mod superwhisper;
pub mod theme;
pub mod views;
pub mod widgets;

use adw::prelude::*;
use chess_state::config::{APP_ID, AppPaths};
use gtk4 as gtk;
use libadwaita as adw;

pub fn run() -> gtk::glib::ExitCode {
    let paths = AppPaths::resolve();
    let mut startup_warning: Option<String> = None;
    if let Err(err) = paths.ensure_dirs() {
        eprintln!("chess-study: warning creating XDG directories: {err}");
        startup_warning = Some(format!("Could not create data directories: {err}"));
    }
    if let Err(err) = chess_core::store::initialize(&paths.database) {
        eprintln!(
            "chess-study: warning initializing database {}: {err}",
            paths.database.display()
        );
        startup_warning = Some(format!("Database initialization error: {err}"));
    }

    let flags = if std::env::var_os("OMARCHY_LOOK_SCREENSHOT").is_some()
        || std::env::var_os("CHESS_STUDY_NON_UNIQUE").is_some()
    {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::FLAGS_NONE
    };
    let application = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();

    let paths_for_activate = paths.clone();
    application.connect_activate(move |gtk_app| {
        if let Some(existing) = gtk_app.active_window() {
            existing.present();
            return;
        }
        app::build_window(gtk_app, paths_for_activate.clone(), startup_warning.clone());
    });

    application.run()
}
