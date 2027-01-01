#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Parts come before what uses them.
#![allow(dead_code, unused_imports)]

mod cast;
mod core;
mod gfx;
mod images;
mod logs;
mod media;
mod meta;
mod mpv;
mod names;
mod shelf;
mod store;
mod stream;
mod subs;
mod td;
mod web;

fn main() {}
