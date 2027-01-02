//! What Windows and macOS do differently, each in a file of its own. The rest of the app knows
//! neither, except for `gfx` and `update`, which have a file for each as well.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("TMPlayer runs on Windows and macOS.");
