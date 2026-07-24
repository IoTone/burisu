//! Browser entry point: the M2 debug shell. Owns the [`Document`], mirrors
//! it into the renderer after every command, and exposes the command API to
//! the page (buttons, keyboard) and the JS console (`burysu_dispatch`).
//! This UI is deliberately throwaway — the real shell arrives at M4; the
//! command traffic it generates is the product being tested.

// This crate is web-only; it compiles to nothing on native targets so that
// plain `cargo test` over the workspace works.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use burysu_core::{
    io, Command, Document, ErosionKind, Event, Heightmap, NoiseKind, NoiseParams, ObjectId,
    ObjectKind, Query, Scene, Sky, TerrainPick, TerrainSource, Transform,
};
use burysu_gpu::{OrbitCamera, Renderer};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

/// Shared handle to the rAF callback, so the closure can reschedule itself.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

thread_local! {
    /// Set once by `run`; lets `burysu_dispatch` (JS console) reach the app.
    static APP: RefCell<Option<SharedApp>> = const { RefCell::new(None) };
}

#[wasm_bindgen(start)]
fn init() {
    console_error_panic_hook::set_once();
}

/// CPU heightfield mirror of the first visible terrain, for picking.
struct TerrainPickCache {
    source: TerrainSource,
    size: u32,
    height_scale: f32,
    heights: Heightmap,
}

struct App {
    renderer: Renderer,
    camera: OrbitCamera,
    doc: Document,
    wireframe: bool,
    selected: Option<ObjectId>,
    terrain_pick: Option<TerrainPickCache>,
    /// Auto-orbit until the user grabs the camera.
    interacted: bool,
    dragging: bool,
    last_pointer: (f32, f32),
    /// Pointer-down position, to tell clicks from drags.
    press_pointer: (f32, f32),
}

type SharedApp = Rc<RefCell<App>>;

impl App {
    fn status(&self) -> String {
        let terrain = self.first_terrain().map(|(_, k)| match k {
            ObjectKind::Terrain {
                source: TerrainSource::Procedural(p),
                size,
                ..
            } => format!("{:?} · seed {} · {size}²", p.kind, p.seed),
            ObjectKind::Terrain { size, .. } => format!("imported · {size}²"),
            _ => unreachable!(),
        });
        let sel = self
            .selected
            .and_then(|id| self.doc.scene.get(id))
            .map(|o| format!(" · selected #{} {}", o.id.0, o.name))
            .unwrap_or_default();
        format!(
            "{} objects · {}{}· undo {}{sel}",
            self.doc.scene.objects.len(),
            terrain.as_deref().unwrap_or("no terrain "),
            if self.wireframe { " · wire " } else { " " },
            self.doc.undo_depth(),
        )
    }

    fn first_terrain(&self) -> Option<(burysu_core::ObjectId, &ObjectKind)> {
        self.doc
            .scene
            .objects
            .iter()
            .find(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
            .map(|o| (o.id, &o.kind))
    }

    /// Mirror document → renderer + DOM after any change.
    fn after_change(&mut self) {
        // Drop selection when its object is gone.
        if let Some(id) = self.selected {
            if self.doc.scene.get(id).is_none() {
                self.selected = None;
            }
        }
        self.refresh_terrain_pick();
        self.renderer.set_selected(self.selected);
        if let Err(e) = self.renderer.sync_scene(&self.doc.scene) {
            web_sys::console::error_1(&format!("sync failed: {e}").into());
        }
        set_text("status", &self.status());
        self.rebuild_panel();
    }

    fn select(&mut self, selected: Option<ObjectId>) {
        if self.selected != selected {
            self.selected = selected;
            self.after_change();
        }
    }

    /// Keep a CPU copy of the terrain heights for picking; regenerate only
    /// when the terrain source changes.
    fn refresh_terrain_pick(&mut self) {
        let terrain = self.doc.scene.objects.iter().find_map(|o| match &o.kind {
            ObjectKind::Terrain {
                source,
                size,
                height_scale,
                ..
            } if !o.hidden => Some((source.clone(), *size, *height_scale)),
            _ => None,
        });
        let Some((source, size, height_scale)) = terrain else {
            self.terrain_pick = None;
            return;
        };
        let up_to_date = self.terrain_pick.as_ref().is_some_and(|c| {
            c.source == source && c.size == size && c.height_scale == height_scale
        });
        if up_to_date {
            return;
        }
        let heights = match &source {
            TerrainSource::Procedural(params) => Some(Heightmap::generate(size, params)),
            TerrainSource::ImportedPng { base64 } => {
                io::base64_decode(base64).and_then(|bytes| Heightmap::from_png(&bytes).ok())
            }
        };
        self.terrain_pick = heights.map(|heights| TerrainPickCache {
            source,
            size,
            height_scale,
            heights,
        });
    }

    fn terrain_pick_ref(&self) -> Option<TerrainPick<'_>> {
        self.terrain_pick.as_ref().map(|c| TerrainPick {
            heights: &c.heights,
            height_scale: c.height_scale,
        })
    }

    /// Pick at canvas-relative NDC coordinates and select the hit.
    fn pick_at(&mut self, ndc_x: f32, ndc_y: f32, aspect: f32) {
        let (origin, dir) = self.camera.screen_ray(aspect, ndc_x, ndc_y);
        let hit = burysu_core::pick_scene(
            &self.doc.scene,
            &burysu_core::Ray { origin, dir },
            self.terrain_pick_ref().as_ref(),
        );
        self.select(hit.map(|h| h.id));
    }

    fn rebuild_panel(&self) {
        let Some(panel) = document().and_then(|d| d.get_element_by_id("objects")) else {
            return;
        };
        let mut html = String::new();
        for o in &self.doc.scene.objects {
            let kind = match &o.kind {
                ObjectKind::Terrain { .. } => "terrain",
                ObjectKind::WaterPlane { .. } => "water",
                ObjectKind::GroundPlane => "ground",
                ObjectKind::Sphere => "sphere",
                ObjectKind::Cube => "cube",
                ObjectKind::Cylinder => "cylinder",
                ObjectKind::Cone => "cone",
                ObjectKind::Torus => "torus",
                ObjectKind::PointLight { .. } => "light",
                ObjectKind::Camera { .. } => "camera",
            };
            html.push_str(&format!(
                "<div class=\"obj{}\"><button data-act=\"sel\" data-id=\"{}\" class=\"name\">#{} {} <i>({kind})</i></button>\
                 <span><button data-act=\"hide\" data-id=\"{}\">{}</button>\
                 <button data-act=\"del\" data-id=\"{}\">✕</button></span></div>",
                if self.selected == Some(o.id) { " sel" } else { "" },
                o.id.0,
                o.id.0,
                html_escape(&o.name),
                o.id.0,
                if o.hidden { "show" } else { "hide" },
                o.id.0,
            ));
        }
        panel.set_inner_html(&html);
    }

    /// After a GPU terrain edit (erosion, brush), snapshot the heights into
    /// the document as an ImportedPng SetKind — that's what makes the edit
    /// undoable and serializable. Returns the fields + readback future.
    fn snapshot_terrain(
        &mut self,
    ) -> Option<(
        ObjectId,
        u32,
        f32,
        String,
        impl std::future::Future<Output = Result<Heightmap, String>> + 'static,
    )> {
        let (
            id,
            ObjectKind::Terrain {
                size,
                height_scale,
                material,
                ..
            },
        ) = self.first_terrain()?
        else {
            return None;
        };
        let (size, height_scale, material) = (*size, *height_scale, material.clone());
        let fut = self.renderer.export_heightmap();
        Some((id, size, height_scale, material, fut))
    }

    fn dispatch(&mut self, command: Command) {
        match self.doc.dispatch(command) {
            Ok(_) => self.after_change(),
            Err(e) => set_text("status", &format!("error: {e}")),
        }
    }
}

fn document() -> Option<web_sys::Document> {
    web_sys::window().and_then(|w| w.document())
}

fn set_text(id: &str, text: &str) {
    if let Some(el) = document().and_then(|d| d.get_element_by_id(id)) {
        el.set_text_content(Some(text));
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;")
}

fn default_terrain() -> Command {
    Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: burysu_gpu::DEFAULT_HM_SIZE,
            height_scale: 0.55,
            material: String::new(),
        },
        transform: Transform::default(),
    }
}

/// Dispatch a JSON command from the JS console and return the events, e.g.
/// `burysu_dispatch('{"cmd":"set_hidden","id":0,"hidden":true}')`.
#[wasm_bindgen]
pub fn burysu_dispatch(json: &str) -> String {
    APP.with(|slot| {
        let Some(app) = slot.borrow().clone() else {
            return "\"engine not running\"".to_string();
        };
        let command: Command = match serde_json::from_str(json) {
            Ok(c) => c,
            Err(e) => return format!("\"bad command: {e}\""),
        };
        let mut app = app.borrow_mut();
        match app.doc.dispatch(command) {
            Ok(events) => {
                app.after_change();
                serde_json::to_string(&events).unwrap()
            }
            Err(e) => format!("\"{e}\""),
        }
    })
}

/// Answer a JSON query from the JS console, e.g.
/// `burysu_query('{"query":"stats"}')` or
/// `burysu_query('{"query":"pick","origin":[0,2,0],"dir":[0,-1,0]}')`.
#[wasm_bindgen]
pub fn burysu_query(json: &str) -> String {
    APP.with(|slot| {
        let Some(app) = slot.borrow().clone() else {
            return "\"engine not running\"".to_string();
        };
        let query: Query = match serde_json::from_str(json) {
            Ok(q) => q,
            Err(e) => return format!("\"bad query: {e}\""),
        };
        let app = app.borrow();
        let result = app.doc.query(&query, app.terrain_pick_ref().as_ref());
        serde_json::to_string(&result).unwrap()
    })
}

/// Start rendering into the canvas with the given element id.
/// `?present=readback` switches to the presentation fallback (Pi 5 /
/// Linux-GLES — docs/pi5-findings.md).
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
        doc: Document::default(),
        wireframe: false,
        selected: None,
        terrain_pick: None,
        interacted: false,
        dragging: false,
        last_pointer: (0.0, 0.0),
        press_pointer: (0.0, 0.0),
    }));
    APP.with(|slot| *slot.borrow_mut() = Some(app.clone()));

    {
        let mut a = app.borrow_mut();
        a.dispatch(default_terrain());
        // ?demo=scene populates one of everything — used by remote smoke
        // tests and screenshots to exercise the whole object set.
        let demo = window
            .location()
            .search()
            .map(|s| s.contains("demo=scene"))
            .unwrap_or(false);
        if demo {
            let objs: [(&str, ObjectKind, [f32; 3]); 5] = [
                ("cube", ObjectKind::Cube, [-0.6, 0.75, 0.2]),
                ("sphere", ObjectKind::Sphere, [0.5, 0.85, -0.3]),
                ("torus", ObjectKind::Torus, [0.1, 0.95, 0.55]),
                (
                    "water",
                    ObjectKind::WaterPlane { level: 0.3 },
                    [0.0, 0.0, 0.0],
                ),
                (
                    "light",
                    ObjectKind::PointLight {
                        color: [1.0, 0.9, 0.4],
                        intensity: 1.0,
                    },
                    [0.0, 1.2, 0.0],
                ),
            ];
            for (name, kind, translation) in objs {
                a.dispatch(Command::AddObject {
                    name: name.into(),
                    kind,
                    transform: Transform {
                        translation,
                        ..Transform::default()
                    },
                });
            }
        }
    }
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

/// Pointer-drag orbit, wheel zoom, keyboard, add-object buttons, the object
/// panel (hide/delete), save/load, and PNG heightmap import/export.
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
        app.press_pointer = app.last_pointer;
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
    {
        let a = app.clone();
        let cv = canvas.clone();
        listen(canvas, "pointerup", move |e| {
            let e: web_sys::PointerEvent = e.dyn_into().unwrap();
            let mut app = a.borrow_mut();
            app.dragging = false;
            let (px, py) = (e.client_x() as f32, e.client_y() as f32);
            let (sx, sy) = app.press_pointer;
            if (px - sx).abs() + (py - sy).abs() > 5.0 {
                return; // that was a drag, not a click
            }
            let rect = cv.get_bounding_client_rect();
            let ndc_x = ((px - rect.left() as f32) / rect.width() as f32) * 2.0 - 1.0;
            let ndc_y = 1.0 - ((py - rect.top() as f32) / rect.height() as f32) * 2.0;
            let aspect = cv.width() as f32 / cv.height() as f32;
            // Shift+click raises terrain, Ctrl+click carves; plain click picks.
            if e.shift_key() || e.ctrl_key() {
                let (origin, dir) = app.camera.screen_ray(aspect, ndc_x, ndc_y);
                let hit = burysu_core::pick_scene(
                    &app.doc.scene,
                    &burysu_core::Ray { origin, dir },
                    app.terrain_pick_ref().as_ref(),
                );
                let is_terrain = hit.is_some_and(|h| {
                    app.doc
                        .scene
                        .get(h.id)
                        .is_some_and(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
                });
                if let (Some(hit), true) = (hit, is_terrain) {
                    let uv = [(hit.point[0] + 1.0) * 0.5, (hit.point[2] + 1.0) * 0.5];
                    let amount = if e.shift_key() { 0.12 } else { -0.12 };
                    app.renderer.brush_at(uv, 0.12, amount);
                    let Some((id, size, height_scale, material, fut)) = app.snapshot_terrain()
                    else {
                        return;
                    };
                    drop(app);
                    let a2 = a.clone();
                    spawn_local(async move {
                        if let Ok(png) = fut.await.and_then(|hm| hm.to_png16()) {
                            a2.borrow_mut().dispatch(Command::SetKind {
                                id,
                                kind: ObjectKind::Terrain {
                                    source: TerrainSource::ImportedPng {
                                        base64: io::base64_encode(&png),
                                    },
                                    size,
                                    height_scale,
                                    material,
                                },
                            });
                        }
                    });
                }
                return;
            }
            app.pick_at(ndc_x, ndc_y, aspect);
        });
    }
    {
        let a = app.clone();
        listen(canvas, "pointerleave", move |_| {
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
        let key = e.key();
        // Terrain parameter keys mutate the first terrain via SetKind.
        let terrain_edit =
            |app: &App, f: &dyn Fn(&mut NoiseParams, &mut u32, &mut String)| -> Option<Command> {
                let (id, kind) = app.first_terrain()?;
                let ObjectKind::Terrain {
                    source,
                    size,
                    height_scale,
                    material,
                } = kind
                else {
                    unreachable!()
                };
                let mut params = match source {
                    TerrainSource::Procedural(p) => *p,
                    TerrainSource::ImportedPng { .. } => NoiseParams::default(),
                };
                let mut new_size = *size;
                let mut new_material = material.clone();
                f(&mut params, &mut new_size, &mut new_material);
                Some(Command::SetKind {
                    id,
                    kind: ObjectKind::Terrain {
                        source: TerrainSource::Procedural(params),
                        size: new_size,
                        height_scale: *height_scale,
                        material: new_material,
                    },
                })
            };
        let cmd = match key.as_str() {
            "1" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Fbm),
            "2" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Ridged),
            "3" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Billow),
            "4" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::DiamondSquare),
            "r" => terrain_edit(&app, &|p, _, _| p.seed = p.seed.wrapping_add(1)),
            "s" | "[" | "]" | "-" | "=" => {
                let mut sky = app.doc.scene.sky.clone();
                match key.as_str() {
                    "s" => {
                        let i = Sky::PRESETS
                            .iter()
                            .position(|p| *p == sky.preset)
                            .unwrap_or(0);
                        sky.preset = Sky::PRESETS[(i + 1) % Sky::PRESETS.len()].into();
                    }
                    "[" => sky.sun_azimuth = (sky.sun_azimuth - 15.0).rem_euclid(360.0),
                    "]" => sky.sun_azimuth = (sky.sun_azimuth + 15.0).rem_euclid(360.0),
                    "-" => sky.sun_elevation = (sky.sun_elevation - 10.0).max(2.0),
                    _ => sky.sun_elevation = (sky.sun_elevation + 10.0).min(88.0),
                }
                Some(Command::SetSky { sky })
            }
            "g" => terrain_edit(&app, &|_, s, _| *s = if *s == 256 { 512 } else { 256 }),
            "m" => terrain_edit(&app, &|_, _, m| {
                let i = burysu_core::MATERIAL_PRESETS
                    .iter()
                    .position(|p| *p == m.as_str())
                    .unwrap_or(0);
                *m = burysu_core::MATERIAL_PRESETS[(i + 1) % burysu_core::MATERIAL_PRESETS.len()]
                    .to_string();
            }),
            "w" => {
                app.wireframe = !app.wireframe;
                let s = app.status();
                set_text("status", &s);
                return;
            }
            "z" => {
                if app.doc.undo().is_some() {
                    app.after_change();
                }
                return;
            }
            "y" => {
                if app.doc.redo().is_some() {
                    app.after_change();
                }
                return;
            }
            "Delete" | "Backspace" => {
                if let Some(id) = app.selected {
                    app.dispatch(Command::RemoveObject { id });
                }
                return;
            }
            "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" => {
                let Some(id) = app.selected else { return };
                let Some(obj) = app.doc.scene.get(id) else {
                    return;
                };
                e.prevent_default();
                let mut tr = obj.transform;
                let step = 0.05;
                match key.as_str() {
                    "ArrowLeft" => tr.translation[0] -= step,
                    "ArrowRight" => tr.translation[0] += step,
                    "ArrowUp" => tr.translation[2] -= step,
                    _ => tr.translation[2] += step,
                }
                app.dispatch(Command::SetTransform { id, transform: tr });
                return;
            }
            "t" | "h" => {
                let kind = if key == "t" {
                    ErosionKind::Thermal
                } else {
                    ErosionKind::Hydraulic
                };
                app.renderer.erode(kind, 40);
                let Some((id, size, height_scale, material, fut)) = app.snapshot_terrain() else {
                    return;
                };
                drop(app);
                let a2 = a.clone();
                spawn_local(async move {
                    match fut.await.and_then(|hm| hm.to_png16()) {
                        Ok(png) => a2.borrow_mut().dispatch(Command::SetKind {
                            id,
                            kind: ObjectKind::Terrain {
                                source: TerrainSource::ImportedPng {
                                    base64: io::base64_encode(&png),
                                },
                                size,
                                height_scale,
                                material,
                            },
                        }),
                        Err(e) => set_text("status", &format!("erosion snapshot failed: {e}")),
                    }
                });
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
        };
        if let Some(cmd) = cmd {
            app.dispatch(cmd);
        }
    });

    // Add-object buttons (#add-cube etc.).
    let adds: [(&str, ObjectKind, f32); 5] = [
        ("add-cube", ObjectKind::Cube, 0.8),
        ("add-sphere", ObjectKind::Sphere, 0.9),
        ("add-torus", ObjectKind::Torus, 0.9),
        ("add-water", ObjectKind::WaterPlane { level: 0.35 }, 0.0),
        (
            "add-light",
            ObjectKind::PointLight {
                color: [1.0, 0.9, 0.4],
                intensity: 1.0,
            },
            1.2,
        ),
    ];
    for (btn_id, kind, y) in adds {
        if let Some(btn) = document.get_element_by_id(btn_id) {
            let a = app.clone();
            let name = btn_id.trim_start_matches("add-").to_string();
            listen(&btn, "click", move |_| {
                a.borrow_mut().dispatch(Command::AddObject {
                    name: name.clone(),
                    kind: kind.clone(),
                    transform: Transform {
                        translation: [0.0, y, 0.0],
                        ..Transform::default()
                    },
                });
            });
        }
    }

    // Object panel: delegated clicks for hide/delete.
    if let Some(panel) = document.get_element_by_id("objects") {
        let a = app.clone();
        listen(&panel, "click", move |e| {
            let Some(el) = e
                .target()
                .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
            else {
                return;
            };
            let (Some(act), Some(id)) = (el.get_attribute("data-act"), el.get_attribute("data-id"))
            else {
                return;
            };
            let Ok(id) = id.parse::<u32>() else { return };
            let id = burysu_core::ObjectId(id);
            let mut app = a.borrow_mut();
            let cmd = match act.as_str() {
                "del" => Command::RemoveObject { id },
                "hide" => {
                    let hidden = app.doc.scene.get(id).map(|o| o.hidden).unwrap_or(false);
                    Command::SetHidden {
                        id,
                        hidden: !hidden,
                    }
                }
                _ => return,
            };
            app.dispatch(cmd);
        });
    }

    // Save / load .burysu.
    if let Some(btn) = document.get_element_by_id("save") {
        let a = app.clone();
        listen(&btn, "click", move |_| {
            let json = io::save_scene(&a.borrow().doc.scene);
            if let Err(e) = download_bytes(json.as_bytes(), "scene.burysu") {
                web_sys::console::error_1(&format!("save failed: {e:?}").into());
            }
        });
    }
    if let Some(input) = document.get_element_by_id("load") {
        let a = app.clone();
        listen(&input, "change", move |e| {
            let input: web_sys::HtmlInputElement = e.target().unwrap().dyn_into().unwrap();
            let Some(file) = input.files().and_then(|f| f.get(0)) else {
                return;
            };
            let a = a.clone();
            spawn_local(async move {
                let result: Result<(), String> = async {
                    let text = wasm_bindgen_futures::JsFuture::from(file.text())
                        .await
                        .map_err(|e| format!("read failed: {e:?}"))?;
                    let scene: Scene = io::load_scene(&text.as_string().unwrap_or_default())?;
                    let mut app = a.borrow_mut();
                    app.doc = Document::new(scene);
                    app.after_change();
                    Ok(())
                }
                .await;
                if let Err(e) = result {
                    set_text("status", &format!("load failed: {e}"));
                }
            });
        });
    }

    // Heightmap PNG export (GPU readback) / import (becomes a SetKind).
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
                let result: Result<(), String> = async {
                    let buf = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                        .await
                        .map_err(|e| format!("read failed: {e:?}"))?;
                    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                    // Validate + normalize size before it enters the document.
                    let hm = Heightmap::from_png(&bytes)?;
                    if !hm.size.is_power_of_two() || !(64..=2048).contains(&hm.size) {
                        return Err(format!(
                            "heightmap size must be a power of two in [64, 2048], got {}",
                            hm.size
                        ));
                    }
                    let mut app = a.borrow_mut();
                    let Some((
                        id,
                        ObjectKind::Terrain {
                            height_scale,
                            material,
                            ..
                        },
                    )) = app.first_terrain()
                    else {
                        return Err("no terrain object to import into".into());
                    };
                    let (height_scale, size, material) = (*height_scale, hm.size, material.clone());
                    app.dispatch(Command::SetKind {
                        id,
                        kind: ObjectKind::Terrain {
                            source: TerrainSource::ImportedPng {
                                base64: io::base64_encode(&bytes),
                            },
                            size,
                            height_scale,
                            material,
                        },
                    });
                    Ok(())
                }
                .await;
                if let Err(e) = result {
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
