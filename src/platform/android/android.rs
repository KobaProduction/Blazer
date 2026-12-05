//! Android composition root and transport for the shared presentation controller.

#[cfg(target_os = "android")]
mod bridge;

#[cfg(target_os = "android")]
mod renderer;

#[cfg(target_os = "android")]
mod release_native;
