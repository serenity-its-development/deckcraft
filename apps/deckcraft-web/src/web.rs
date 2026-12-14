//! The browser shell: web `Services`, drag-and-drop, the eframe web runner, and (framed by OneOS) the host bridge and live
//! editing.

use deckcraft_engine::Session;
use deckcraft_ui_egui::{Inbox, InboxEvent, InboxFile, Services, SlideApp};
use wasm_bindgen::JsCast as _;

const PRESENTATION_EXTS: &[&str] = &["deckcraft", "pptx", "potx", "ppsx", "ppt", "pps", "pot", "txt", "md"];
const PICTURE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"];
const AUDIO_EXTS: &[&str] = &["wav", "mp3", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff"];
const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "webm"];
const CANVAS_ID: &str = "deckcraft_canvas";
const LOADING_ID: &str = "deckcraft_loading";

pub fn start() {
    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    wasm_bindgen_futures::spawn_local(async {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            log::error!("no document");
            return;
        };
        let Some(canvas) = crate::carrier::canvas(CANVAS_ID) else {
            log::error!("missing <canvas id=\"{CANVAS_ID}\">");
            return;
        };
        // OneOS host bridge: the frame page's loader declares the ONE parent origin this editor answers to
        // (`globalThis.__craftHost`); with none declared the editor runs unframed and saves download.
        let host = crate::host::Bridge::new();
        let host_for_app = host.clone();
        let mut options = eframe::WebOptions::default();
        if query().contains("webgl")
            && let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup
        {
            create.instance_descriptor.backends = eframe::wgpu::Backends::GL;
        }
        let runner = eframe::WebRunner::new();
        crate::carrier::keep(&runner);
        crate::carrier::keep(&runner);
        let result = runner
            .start(
                canvas,
                options,
                Box::new(move |cc| {
                    if let Some(rs) = &cc.wgpu_render_state {
                        log::info!("deckcraft-web {}: wgpu backend {:?}", env!("CARGO_PKG_VERSION"), rs.adapter.get_info().backend);
                    }
                    let inbox: Inbox = Inbox::default();
                    let mut services = services(inbox.clone(), cc.egui_ctx.clone());
                    let bridge = host_for_app.clone();
                    if let Some(b) = &bridge {
                        b.connect(&mut services, cc.egui_ctx.clone());
                    }
                    let mut app = SlideApp::new(Session::new(), services);
                    let q = query();
                    if bridge.is_some() {
                        // The host sends the file: until it does, the Start screen.
                        if let Err(e) = app.run("app.home", serde_json::json!({"on": true})) {
                            log::error!("start screen: {e}");
                        }
                    } else if !q.contains("blank") {
                        if let Err(e) = deckcraft_engine::sample::open_sample(&mut app.session) {
                            log::error!("sample deck: {e}");
                        }
                    } else if let Err(e) = app.run("file.new", serde_json::json!({})) {
                        log::error!("new presentation: {e}");
                    }
                    if q.contains("show") {
                        app.start_show(0, false);
                    }
                    let collab = bridge.clone().map(crate::collab::Collab::new);
                    if let Some(b) = &bridge {
                        b.post_ready();
                    }
                    let handoff = bridge.clone().map(|bridge| (bridge, crate::handoff::Handoff::new()));
                    Ok(Box::new(WebShell { app, inbox, bridge, collab, handoff }))
                }),
            )
            .await;
        if let Some(el) = document.get_element_by_id(LOADING_ID) {
            match result {
                Ok(()) => el.remove(),
                Err(e) => {
                    if let Some(b) = &host {
                        b.post_failed(&format!("{e:?}"));
                    }
                    el.set_inner_html(&format!("<p>Slides failed to start: {e:?}</p><p>A browser with WebGPU or WebGL2 is required.</p>"))
                }
            }
        }
    });
}

fn query() -> String {
    web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default()
}

/// Wraps the app to read dropped files asynchronously (browsers can't read them synchronously)
/// and feed them through the inbox.
struct WebShell {
    app: SlideApp,
    inbox: Inbox,
    /// OneOS host bridge, when framed by it.
    bridge: Option<crate::host::Bridge>,
    /// Live editing through the host (`collab`), when framed by it.
    collab: Option<crate::collab::Collab>,
    /// The progressive open's hand-over to the host (`craft:opened`, the first view's place, `craft:viewed`), when framed by it.
    handoff: Option<(crate::host::Bridge, crate::handoff::Handoff<Option<u64>>)>,
}

impl eframe::App for WebShell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let dropped = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
        for f in dropped {
            // Capture the document and slide now. The bytes arrive later, after the user may
            // have switched slides.
            let id = self.app.begin_external_file("drop");
            let inbox = self.inbox.clone();
            let ctx = ctx.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "dropped".into());
                match f.bytes_async().await {
                    Ok(bytes) => {
                        push_inbox(&inbox, InboxEvent::File(InboxFile { id, name, bytes }));
                        ctx.request_repaint();
                    }
                    Err(e) => {
                        log::error!("couldn't read dropped file {name}: {e}");
                        push_inbox(&inbox, InboxEvent::Cancelled { id });
                        ctx.request_repaint();
                    }
                }
            });
        }
        self.host_events(ctx);
        if let Some((bridge, handoff)) = self.handoff.as_mut() {
            handoff.before(bridge, self.app.host_doc.as_ref().map(|(uid, _)| *uid));
        }
        if let Some(collab) = self.collab.as_mut() {
            collab.pre(&mut self.app);
        }
        self.app.logic(ctx);
        if let Some(collab) = self.collab.as_mut() {
            collab.post(&mut self.app);
        }
        if let Some((bridge, handoff)) = self.handoff.as_mut() {
            let app = &mut self.app;
            let doc = app.host_doc.as_ref().map(|(uid, _)| *uid);
            if handoff.after(bridge, doc, |view| {
                app.open_at_first_view(&view.selection, view.y_fraction());
            }) {
                ctx.request_repaint();
            }
        }
        // The host's asks for the bytes: the presentation as it stands, with nothing committed or marked saved.
        if let Some(bridge) = &self.bridge {
            for (request, keep_original) in bridge.take_exports() {
                let opened = bridge.opened().name;
                match self.app.host_export(&opened, keep_original) {
                    Ok(export) => {
                        if let Err(e) = bridge.post_export(&export.name, &export.bytes, request, &export.losses) {
                            log::warn!("Slides: the export could not be handed to the host: {e}");
                        }
                    }
                    Err(e) => log::warn!("Slides: {opened} was not exported: {e}"),
                }
            }
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.app.raw_input_hook(raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.app.ui(ui);
    }
}

impl WebShell {
    /// What the host said since the last frame: files to open, the live channel, the assistant's runs.
    fn host_events(&mut self, ctx: &egui::Context) {
        let Some(bridge) = self.bridge.clone() else { return };
        for event in bridge.take_events() {
            match event {
                crate::host::Event::Opened(opened, bytes) => {
                    if let Some(collab) = self.collab.as_mut() {
                        collab.opened(&opened, &self.app);
                    }
                    let id = self.app.begin_host_open(&opened.name);
                    push_inbox(&self.inbox, InboxEvent::File(InboxFile { id, name: opened.name.clone(), bytes }));
                }
                crate::host::Event::Command { id, method, params } => {
                    let outcome = if method == "command.batch" {
                        self.app.run_command_batch(&params)
                    } else {
                        Err(format!("unknown-method: this editor does not take `{method}`"))
                    };
                    bridge.answer(&id, outcome);
                }
                other => {
                    if let Some(collab) = self.collab.as_mut() {
                        collab.event(other);
                    }
                }
            }
            ctx.request_repaint();
        }
    }
}

/// Web services: no file paths, so `pick_open`/`pick_save`/`read` stay `None` and the UI falls
/// back to `open_async` (browser picker → inbox) and `download`.
fn services(inbox: Inbox, ctx: egui::Context) -> Services {
    let open_inbox = inbox.clone();
    Services {
        open_async: Some(Box::new(move |purpose: &str, request: u64| {
            let inbox = open_inbox.clone();
            let ctx = ctx.clone();
            let dialog = match purpose {
                "picture" => rfd::AsyncFileDialog::new().add_filter("Pictures", PICTURE_EXTS),
                "audio" => rfd::AsyncFileDialog::new().add_filter("Audio", AUDIO_EXTS),
                "video" => rfd::AsyncFileDialog::new().add_filter("Video", VIDEO_EXTS),
                _ => rfd::AsyncFileDialog::new().add_filter("Presentations", PRESENTATION_EXTS),
            };
            wasm_bindgen_futures::spawn_local(async move {
                let Some(file) = dialog.pick_file().await else {
                    push_inbox(&inbox, InboxEvent::Cancelled { id: request });
                    ctx.request_repaint();
                    return;
                };
                let bytes = file.read().await;
                push_inbox(&inbox, InboxEvent::File(InboxFile { id: request, name: file.file_name(), bytes }));
                ctx.request_repaint();
            });
        })),
        write: Some(Box::new(|name: &str, bytes: &[u8]| download(name, bytes))),
        download: Some(Box::new(|name: &str, bytes: &[u8]| {
            if let Err(e) = download(name, bytes) {
                log::error!("download of {name} failed: {e}");
            }
        })),
        inbox: Some(inbox),
        ..Default::default()
    }
}

fn push_inbox(inbox: &Inbox, event: InboxEvent) {
    inbox.lock().unwrap_or_else(|e| e.into_inner()).push(event);
}

/// Trigger a browser download of `bytes` named after the last component of `path`.
fn download(path: &str, bytes: &[u8]) -> Result<(), String> {
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "deckcraft".into());
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime_for(&name));
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).map_err(js)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(js)?;
    let a: web_sys::HtmlAnchorElement = document.create_element("a").map_err(js)?.dyn_into().map_err(|_| "not an anchor")?;
    a.set_href(&url);
    a.set_download(&name);
    a.style().set_property("display", "none").map_err(js)?;
    let body = document.body().ok_or("no body")?;
    body.append_child(&a).map_err(js)?;
    a.click();
    a.remove();
    // Revoke after the click has been dispatched; the download keeps its own reference.
    let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
        web_sys::Url::revoke_object_url(&url).ok();
    });
    window.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 10_000).map_err(js)?;
    Ok(())
}

fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("pdf") => "application/pdf",
        Some("gif") => "image/gif",
        Some("txt") => "text/plain",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("deckcraft") => "application/zip",
        _ => "application/octet-stream",
    }
}
