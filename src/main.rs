#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod control;
mod media;
mod server;

fn main() {
    pulse_ui::run("Portal", app::Portal::new);
}
