//! Browser entry point: create the WebGPU surface from a canvas, hand it to
//! the renderer, and drive the requestAnimationFrame loop plus all input
//! (orbit camera, keyboard, PNG import/export).

// This crate is web-only; it compiles to nothing on native targets so that
// plain `cargo test` over the workspace works.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use burysu_core::{Heightmap, NoiseKind, NoiseParams};
use burysu_gpu::{OrbitCamera, Renderer};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

/// Shared handle to the rAF callback, so the closure can reschedule itself.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

#[wasm_bindgen(start)]
fn init() {
    console_error_panic_hook::set_once();
}

struct App {
    renderer: Renderer,
    camera: OrbitCamera,
    params: NoiseParams,
    hm_size: u32,
    wireframe: bool,
    /// Auto-orbit until the user grabs the camera.
    interacted: bool,
    dragging: bool,
    last_pointer: (f32, f32),
}

type SharedApp = Rc<RefCell<App>>;

impl App {
    fn status(&self) -> String {
        format!(
            "{:?} · seed {} · {}²{}",
            self.params.kind,
            self.params.seed,
            self.hm_size,
            if self.wireframe { " · wire" } else { "" }
        )
    }
}

fn set_text(id: &str, text: &str) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(id))
    {
        el.set_text_content(Some(text));
    }
}

/// Start rendering into the canvas with the given element id.
/// Resolves once the render loop is running; rejects with a message suitable
/// for showing on the capability page (FR-APP-2).
///
/// `?present=readback` in the page URL switches to the presentation fallback:
/// WebGPU renders offscreen and frames are blitted through a 2D canvas —
/// for platforms where Chromium can't composite WebGPU canvases (Pi 5 /
/// Linux-GLES, docs/pi5-findings.md).
#[wasm_bindgen]
pub async fn run(canvas_id: String) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let canvas: web_sys::HtmlCanvasElement = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| JsValue::from_str(&format!("no canvas #{canvas_id}")))?
        .dyn_into()
        .map_err(|_| "element is not a canvas")?;
    let (width, height) = (canvas.width(), canvas.height());
    let readback = window
        .location()
        .search()
        .map(|s| s.contains("present=readback"))
        .unwrap_or(false);

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let renderer = if readback {
        web_sys::console::log_1(&"burysu: readback presentation fallback active".into());
        Renderer::new_offscreen(&instance, width, height).await
    } else {
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| format!("create_surface failed: {e}"))?;
        Renderer::new(&instance, surface, width, height).await
    }
    .map_err(|e| JsValue::from_str(&e))?;

    // Surface swallowed validation errors — wgpu's error scopes otherwise
    // hide them from both the console and the app.
    renderer.device().on_uncaptured_error(Box::new(|e| {
        web_sys::console::error_1(&format!("burysu wgpu error: {e}").into());
    }));

    let app: SharedApp = Rc::new(RefCell::new(App {
        renderer,
        camera: OrbitCamera::default(),
        params: NoiseParams::default(),
        hm_size: burysu_gpu::DEFAULT_HM_SIZE,
        wireframe: false,
        interacted: false,
        dragging: false,
        last_pointer: (0.0, 0.0),
    }));
    set_text("status", &app.borrow().status());
    attach_input(&canvas, &document, &app);

    if readback {
        let ctx: web_sys::CanvasRenderingContext2d = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .ok_or("no 2d context for readback presentation")?
            .dyn_into()
            .map_err(|_| "not a 2d context")?;
        start_readback_loop(app, ctx, width, height);
    } else {
        start_surface_loop(app);
    }
    Ok(())
}

/// Normal path: render straight into the canvas swapchain each rAF tick.
fn start_surface_loop(app: SharedApp) {
    let fps = FpsCounter::new();
    let cb: FrameCallback = Rc::new(RefCell::new(None));
    let cb_starter = cb.clone();
    let t0 = js_sys::Date::now();

    *cb_starter.borrow_mut() = Some(Closure::new(move || {
        let t = ((js_sys::Date::now() - t0) / 1000.0) as f32;
        {
            let mut app = app.borrow_mut();
            if !app.interacted {
                app.camera.yaw = t * 0.15;
            }
            let (camera, wireframe) = (app.camera, app.wireframe);
            if let Err(e) = app.renderer.render(&camera, t, wireframe) {
                web_sys::console::error_1(&format!("render error: {e}").into());
                return; // don't reschedule — stop the loop on surface loss
            }
        }
        fps.frame_done();
        request_frame(&cb);
    }));

    request_frame(&cb_starter);
}

/// Fallback path: render offscreen, await the readback, blit via 2D canvas.
/// At most one frame is in flight; rAF ticks that arrive while a readback is
/// pending are skipped, so the loop self-paces to the readback latency.
fn start_readback_loop(
    app: SharedApp,
    ctx: web_sys::CanvasRenderingContext2d,
    width: u32,
    height: u32,
) {
    let fps = FpsCounter::new();
    let busy = Rc::new(std::cell::Cell::new(false));
    let cb: FrameCallback = Rc::new(RefCell::new(None));
    let cb_starter = cb.clone();
    let t0 = js_sys::Date::now();

    *cb_starter.borrow_mut() = Some(Closure::new(move || {
        if !busy.get() {
            busy.set(true);
            let t = ((js_sys::Date::now() - t0) / 1000.0) as f32;
            let frame = {
                let mut app = app.borrow_mut();
                if !app.interacted {
                    app.camera.yaw = t * 0.15;
                }
                let (camera, wireframe) = (app.camera, app.wireframe);
                app.renderer.render_offscreen(&camera, t, wireframe)
            };
            let (ctx, busy, fps) = (ctx.clone(), busy.clone(), fps.clone());
            spawn_local(async move {
                match frame.await {
                    Ok(pixels) => {
                        match web_sys::ImageData::new_with_u8_clamped_array_and_sh(
                            wasm_bindgen::Clamped(&pixels),
                            width,
                            height,
                        )
                        .and_then(|img| ctx.put_image_data(&img, 0.0, 0.0))
                        {
                            Ok(()) => fps.frame_done(),
                            Err(e) => web_sys::console::error_1(
                                &format!("readback blit failed: {e:?}").into(),
                            ),
                        }
                    }
                    Err(e) => {
                        web_sys::console::error_1(&format!("readback render failed: {e}").into())
                    }
                }
                busy.set(false);
            });
        }
        request_frame(&cb);
    }));

    request_frame(&cb_starter);
}

/// FPS readout for the Pi 5 spike (bench/PI5-SPIKE.md) + the one-time
/// first-frame console marker that headless/SSH runs grep for.
#[derive(Clone)]
struct FpsCounter {
    state: Rc<std::cell::Cell<(u32, f64, bool)>>, // (frames, window_start, first_done)
}

impl FpsCounter {
    fn new() -> Self {
        Self {
            state: Rc::new(std::cell::Cell::new((0, js_sys::Date::now(), false))),
        }
    }

    fn frame_done(&self) {
        let (mut frames, mut window_start, mut first_done) = self.state.get();
        if !first_done {
            first_done = true;
            web_sys::console::log_1(&"burysu: first frame presented".into());
        }
        frames += 1;
        if frames == 60 {
            let now = js_sys::Date::now();
            let ms = (now - window_start) / 60.0;
            set_text("fps", &format!("{:.0} fps ({ms:.1} ms/frame)", 1000.0 / ms));
            frames = 0;
            window_start = now;
        }
        self.state.set((frames, window_start, first_done));
    }
}

fn listen<F: FnMut(web_sys::Event) + 'static>(target: &web_sys::EventTarget, event: &str, cb: F) {
    let closure: Closure<dyn FnMut(web_sys::Event)> = Closure::new(cb);
    target
        .add_event_listener_with_callback(event, closure.as_ref().unchecked_ref())
        .expect("addEventListener");
    closure.forget(); // listeners live for the page lifetime
}

/// Pointer-drag orbit, wheel zoom, keyboard (1-4 style, r reseed, g size,
/// w wireframe), and the PNG import/export controls.
fn attach_input(
    canvas: &web_sys::HtmlCanvasElement,
    document: &web_sys::Document,
    app: &SharedApp,
) {
    let a = app.clone();
    listen(canvas, "pointerdown", move |e| {
        let e: web_sys::PointerEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        app.interacted = true;
        app.dragging = true;
        app.last_pointer = (e.client_x() as f32, e.client_y() as f32);
    });
    let a = app.clone();
    listen(canvas, "pointermove", move |e| {
        let e: web_sys::PointerEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        if !app.dragging {
            return;
        }
        let (x, y) = (e.client_x() as f32, e.client_y() as f32);
        let (lx, ly) = app.last_pointer;
        app.last_pointer = (x, y);
        app.camera.rotate((lx - x) * 0.005, (y - ly) * 0.005);
    });
    for evt in ["pointerup", "pointerleave"] {
        let a = app.clone();
        listen(canvas, evt, move |_| {
            a.borrow_mut().dragging = false;
        });
    }
    let a = app.clone();
    listen(canvas, "wheel", move |e| {
        e.prevent_default();
        let e: web_sys::WheelEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        app.interacted = true;
        app.camera.zoom(1.0 + (e.delta_y() as f32) * 0.001);
    });

    let a = app.clone();
    listen(document, "keydown", move |e| {
        let e: web_sys::KeyboardEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        match e.key().as_str() {
            "1" => app.params.kind = NoiseKind::Fbm,
            "2" => app.params.kind = NoiseKind::Ridged,
            "3" => app.params.kind = NoiseKind::Billow,
            "4" => app.params.kind = NoiseKind::DiamondSquare,
            "r" => app.params.seed = app.params.seed.wrapping_add(1),
            "g" => app.hm_size = if app.hm_size == 256 { 512 } else { 256 },
            "w" => {
                app.wireframe = !app.wireframe;
                set_text("status", &app.status());
                return;
            }
            "d" => {
                let dump = app.renderer.debug_dump();
                spawn_local(async move {
                    web_sys::console::log_1(&format!("burysu-debug: {}", dump.await).into());
                });
                return;
            }
            _ => return,
        }
        let t0 = js_sys::Date::now();
        let (params, size) = (app.params, app.hm_size);
        app.renderer.regenerate(&params, size);
        let done = app.renderer.wait_idle();
        set_text("status", &app.status());
        drop(app);
        // Time to completed GPU work — the NFR-4 checkpoint signal on the Pi.
        spawn_local(async move {
            done.await;
            let ms = js_sys::Date::now() - t0;
            web_sys::console::log_1(
                &format!("burysu: regen {size}² {:?} in {ms:.0} ms", params.kind).into(),
            );
        });
    });

    if let Some(btn) = document.get_element_by_id("export") {
        let a = app.clone();
        listen(&btn, "click", move |_| {
            let export = a.borrow().renderer.export_heightmap();
            spawn_local(async move {
                let result = async {
                    let png = export.await?.to_png16()?;
                    download_bytes(&png, "heightmap.png").map_err(|e| format!("{e:?}"))
                }
                .await;
                if let Err(e) = result {
                    web_sys::console::error_1(&format!("export failed: {e}").into());
                    set_text("status", &format!("export failed: {e}"));
                }
            });
        });
    }

    if let Some(input) = document.get_element_by_id("import") {
        let a = app.clone();
        listen(&input, "change", move |e| {
            let input: web_sys::HtmlInputElement = e.target().unwrap().dyn_into().unwrap();
            let Some(file) = input.files().and_then(|f| f.get(0)) else {
                return;
            };
            let a = a.clone();
            spawn_local(async move {
                let result = async {
                    let buf = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                        .await
                        .map_err(|e| format!("read failed: {e:?}"))?;
                    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                    let hm = Heightmap::from_png(&bytes)?;
                    let mut app = a.borrow_mut();
                    app.renderer.import_heightmap(&hm)?;
                    app.hm_size = hm.size;
                    let status = app.status();
                    drop(app);
                    set_text("status", &format!("{status} · imported"));
                    Ok::<(), String>(())
                }
                .await;
                if let Err(e) = result {
                    web_sys::console::error_1(&format!("import failed: {e}").into());
                    set_text("status", &format!("import failed: {e}"));
                }
            });
        });
    }
}

/// Trigger a browser download of `bytes` as `filename`.
fn download_bytes(bytes: &[u8], filename: &str) -> Result<(), JsValue> {
    let array = js_sys::Uint8Array::from(bytes);
    let parts = js_sys::Array::of1(&array.buffer());
    let blob = web_sys::Blob::new_with_buffer_source_sequence(&parts)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)?;
    let document = web_sys::window().unwrap().document().unwrap();
    let a: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
    a.set_href(&url);
    a.set_download(filename);
    a.click();
    web_sys::Url::revoke_object_url(&url)?;
    Ok(())
}

fn request_frame(cb: &FrameCallback) {
    if let Some(closure) = cb.borrow().as_ref() {
        web_sys::window()
            .unwrap()
            .request_animation_frame(closure.as_ref().unchecked_ref())
            .expect("requestAnimationFrame failed");
    }
}
