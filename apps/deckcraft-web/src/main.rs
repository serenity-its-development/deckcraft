//! DeckCraft in the browser.
//!
//! Runs the same [`deckcraft_ui_egui::SlideApp`] as the desktop app through eframe's web
//! runner (wgpu: WebGPU where available, WebGL2 otherwise). Build with `trunk build --release`
//! from this directory (output in `dist/web`).
//!
//! Differences from the desktop app:
//! - no TCP control channel (browsers can't listen on sockets);
//! - File → Open and Insert → Pictures/Audio/Video use the browser file picker; bytes arrive
//!   asynchronously through `Services::inbox`, applied to the document, slide and operation
//!   that started the pick (a dismissed picker or a closed document drops the file);
//! - Save and Export trigger a browser download (framed by OneOS, the host takes the file: a save is a new version of the
//!   file it opened, an export a copy);
//! - dropped files are read asynchronously by `web::WebShell` and delivered through the inbox;
//! - preferences are not persisted.
//!
//! Framed by OneOS it talks to the ONE parent origin the frame page declared (`host`): the host sends the presentation to
//! open and stores what Slides saves as a new version, the file is a live document (`collab`) when the host says so, and the
//! assistant's allow-listed runs arrive as `craft:command`.
//!
//! URL query flags: `?webgl` forces the WebGL2 backend instead of WebGPU; `?blank` starts with an
//! empty presentation instead of the sample deck; `?show` starts the slide show.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(any(target_arch = "wasm32", test))]
mod handoff;
#[cfg(any(target_arch = "wasm32", test))]
mod export;

#[cfg(target_arch = "wasm32")]
mod collab;
#[cfg(target_arch = "wasm32")]
mod carrier;
#[cfg(target_arch = "wasm32")]
mod host;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
fn main() {
    web::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("deckcraft-web only runs in the browser: build it with `trunk build --release` in apps/deckcraft-web");
}
