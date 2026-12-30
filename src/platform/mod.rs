//! The few things that need code for one operating system.
//! Windows is the real target. Linux exists so the app can be tested there.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
