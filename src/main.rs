#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Parts come before what uses them.
#![allow(dead_code, unused_imports)]

mod app;
mod bench;
mod cast;
mod core;
mod gfx;
mod images;
mod logs;
mod media;
mod meta;
mod mpv;
mod names;
mod rows;
mod shelf;
mod store;
mod stream;
mod subs;
mod td;
mod ui;
mod web;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = app::run(&args) {
        let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{e}\n"));
        std::process::exit(1);
    }
}
