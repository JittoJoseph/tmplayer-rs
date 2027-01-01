#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Parts come before what uses them.
#![allow(dead_code, unused_imports)]

mod core;
mod gfx;
mod logs;
mod media;
mod mpv;
mod names;
mod shelf;
mod store;
mod stream;
mod td;

fn main() {}
