#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bench;
mod cast;
mod core;
#[cfg_attr(target_os = "macos", path = "gfx_mac.rs")]
mod gfx;
mod images;
mod logs;
mod media;
mod meta;
mod mpv;
mod names;
mod os;
mod peek;
mod rows;
mod send;
mod shelf;
mod store;
mod stream;
mod subs;
mod td;
mod ui;
mod update;
#[cfg(target_os = "macos")]
mod video_mac;
mod web;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = app::run(&args) {
        let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{e}\n"));
        std::process::exit(1);
    }
}
