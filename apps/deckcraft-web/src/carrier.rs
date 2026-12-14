//! The host carrier (OneOS frameless Craft host). In the Craft window the host hands the editor
//! `globalThis.__craftHost = {port, canvas, libs}`: `port` is a MessagePort whose other end only the host holds, so every
//! message on it is the host's and no window `message` listener is registered. Without a port the editor is framed (or on
//! its own page, upstream) and the carrier is the ONE parent window, at the declared `parent` origin only.
//! [`stop`] (exported) tears the editor down inside a live window.

use std::cell::RefCell;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::js_sys;

#[derive(Clone)]
pub enum Carrier {
    /// The Craft window's own channel to this editor.
    Port(web_sys::MessagePort),
    /// The declared parent origin: the only target and the only sender.
    Parent { parent: web_sys::Window, origin: String },
}

thread_local! {
    /// The running editor, for [`stop`].
    static RUNNER: RefCell<Option<eframe::WebRunner>> = const { RefCell::new(None) };
}

/// `globalThis.__craftHost`, when the host set one.
pub fn declared() -> Option<JsValue> {
    js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("__craftHost")).ok().filter(|d| d.is_object())
}

fn field(name: &str) -> Option<JsValue> {
    declared().and_then(|d| js_sys::Reflect::get(&d, &JsValue::from_str(name)).ok()).filter(|v| !v.is_undefined() && !v.is_null())
}

impl Carrier {
    /// The host's port; else the parent window at the declared origin (`origin_ok` judges it). `None`: not hosted.
    pub fn find(window: &web_sys::Window, origin_ok: fn(&str) -> bool) -> Option<Self> {
        if let Some(port) = field("port").and_then(|p| p.dyn_into::<web_sys::MessagePort>().ok()) {
            return Some(Self::Port(port));
        }
        let parent = window.parent().ok().flatten()?;
        if js_sys::Object::is(&parent, window) {
            return None;
        }
        let origin = field("parent")?.as_string().filter(|o| origin_ok(o))?;
        Some(Self::Parent { parent, origin })
    }

    pub fn post(&self, message: &JsValue, transfer: Option<&JsValue>) -> Result<(), JsValue> {
        match (self, transfer) {
            (Self::Port(port), Some(t)) => port.post_message_with_transferable(message, &js_sys::Array::of1(t)),
            (Self::Port(port), None) => port.post_message(message),
            (Self::Parent { parent, origin }, Some(t)) => parent.post_message_with_transfer(message, origin, &js_sys::Array::of1(t)),
            (Self::Parent { parent, origin }, None) => parent.post_message(message, origin),
        }
    }

    /// The message is the host's: anything on the port; on the window, only the parent's from the declared origin.
    pub fn heard(&self, event: &web_sys::MessageEvent) -> bool {
        match self {
            Self::Port(_) => true,
            Self::Parent { parent, origin } => event.origin() == *origin && event.source().is_some_and(|s| js_sys::Object::is(&s, parent)),
        }
    }

    /// Hear the host: on the port (started), else on the window. True when registered.
    pub fn listen(&self, window: &web_sys::Window, on_message: &js_sys::Function) -> bool {
        match self {
            Self::Port(port) => {
                let ok = port.add_event_listener_with_callback("message", on_message).is_ok();
                port.start();
                ok
            }
            Self::Parent { .. } => window.add_event_listener_with_callback("message", on_message).is_ok(),
        }
    }
}

/// The host's canvas, else the page's `<canvas id>`.
pub fn canvas(id: &str) -> Option<web_sys::HtmlCanvasElement> {
    field("canvas")
        .and_then(|c| c.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        .or_else(|| web_sys::window()?.document()?.get_element_by_id(id)?.dyn_into().ok())
}

/// The `/libs` base the host gave (`__craftHost.libs`), without a trailing slash.
#[allow(dead_code)]
pub fn libs() -> Option<String> {
    field("libs")?.as_string().map(|s| s.trim_end_matches('/').to_string()).filter(|s| !s.is_empty())
}

/// Keep the running editor so [`stop`] can tear it down.
pub fn keep(runner: &eframe::WebRunner) {
    RUNNER.with(|r| *r.borrow_mut() = Some(runner.clone()));
}

/// Tear the editor down: eframe's runner is destroyed (its listeners and frame loop go) and the host's port is closed.
#[wasm_bindgen]
pub fn stop() {
    if let Some(runner) = RUNNER.with(|r| r.borrow_mut().take()) {
        runner.destroy();
    }
    if let Some(port) = field("port").and_then(|p| p.dyn_into::<web_sys::MessagePort>().ok()) {
        port.close();
    }
}
