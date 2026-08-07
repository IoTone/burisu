//! Browser entry point and the engine's JS API surface (FSD §6.3).
//! The Svelte shell (app/src) owns every pixel of DOM; this crate owns the
//! canvas, the render loop, pointer interaction, keyboard shortcuts, and the
//! Document. The UI talks through `burysu_dispatch` / `burysu_query` /
//! `burysu_subscribe` and friends — the same wire format the Muse DSL will
//! use at M-AI.

// This crate is web-only; it compiles to nothing on native targets so that
// plain `cargo test` over the workspace works.
#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use burysu_core::{
    io, Command, Document, ErosionFilter, ErosionKind, Heightmap, NoiseKind, NoiseParams, ObjectId,
    ObjectKind, Query, Sky, TerrainPick, TerrainSource, Transform,
};
use burysu_gpu::{OrbitCamera, Renderer, MAX_SIM_PASSES};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

/// Shared handle to the rAF callback, so the closure can reschedule itself.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

thread_local! {
    /// Set once by `run`; lets the JS API exports reach the app.
    static APP: RefCell<Option<SharedApp>> = const { RefCell::new(None) };
    /// UI change-listener registered via `burysu_subscribe`.
    static SUBSCRIBER: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
}

#[wasm_bindgen(start)]
fn init() {
    console_error_panic_hook::set_once();
}

/// Everything that changes the terrain's heights. Picking has to follow all
/// of it — a ray that misses the eroded surface by half a gully is a bug the
/// user experiences as "clicking does nothing".
type PickKey = (
    TerrainSource,
    u32,
    Option<ErosionFilter>,
    u32,
    u32,
    Vec<burysu_core::Stroke>,
);

struct App {
    renderer: Renderer,
    camera: OrbitCamera,
    doc: Document,
    wireframe: bool,
    selected: Option<ObjectId>,
    /// CPU heightfield mirror of the first visible terrain, for picking, and
    /// the key it was read back for. `pick_key` is set the moment a readback
    /// is issued, so a slider drag queues one request per distinct terrain
    /// rather than one per event, and a stale reply can be discarded.
    terrain_pick: Option<Heightmap>,
    pick_key: Option<PickKey>,
    /// Auto-orbit until the user grabs the camera.
    interacted: bool,
    /// A camera path being played, and the wall-clock millisecond it started.
    /// A flyby is a way of looking at the scene rather than an edit, so it
    /// lives here and not in the document — undo has nothing to take back.
    flight: Option<(burysu_core::Path, f64)>,
    dragging: bool,
    last_pointer: (f32, f32),
    /// Pointer-down position, to tell clicks from drags.
    press_pointer: (f32, f32),
    /// DSL echo of discrete commands — the macro recorder / `.muse` source.
    transcript: Vec<String>,
    /// Whether a drag in the viewport paints instead of orbiting.
    ///
    /// A tool, not a mode: it is one toggle, it announces itself with a cursor
    /// ring, and the camera stays reachable on the wheel and on any button but
    /// the first — so there is nothing to get stuck in.
    paint_armed: bool,
    brush_target: burysu_core::PaintTarget,
    brush: burysu_core::Brush,
    /// The stroke under the pointer right now. Its presence is also what freezes
    /// the pick surface, so that a raise stroke does not chase the ground it is
    /// lifting.
    active_stroke: Option<ActiveStroke>,
    /// Diagnostic-only (branch diag/webgpu-flicker-trace): true while a
    /// paint-triggered sync_scene()'s GPU work is still settling. Every
    /// accepted stroke point calls dispatch_active_paint(), which fires
    /// after_change()/sync_scene() with no fence between consecutive calls
    /// -- unlike every JS-driven edit path (fixed this session with a
    /// busy+fence guard), painting is native Rust driven directly by canvas
    /// pointermove and bypasses all of that. The point is never lost
    /// (extend_stroke already recorded it before this flag is checked), so
    /// it's safe to skip an intermediate GPU refresh while one is in flight.
    paint_gpu_busy: bool,
    /// Root cause, pinpointed (branch diag/webgpu-flicker-trace): every
    /// `after_change()` -> `sync_scene()` submits fresh GPU work (terrain
    /// regenerate/erosion/beach, sky-LUT) and returns without waiting for it
    /// -- but `start_surface_loop`'s rAF closure runs unconditionally and
    /// independently, on every tick, with zero knowledge any of that just
    /// happened. Only the *one* boot-time generation was ever fenced (see
    /// the `wait_idle().await` before `start_surface_loop` is first called
    /// in `run()`, added earlier this session after a hands-off boot showed
    /// "shadow artifacts, then the terrain disappears"). Every subsequent
    /// edit -- a preset click, a slider drag, a sky change, a paint stroke
    /// -- re-creates the exact same unfenced race, just never gated: the
    /// render loop can sample `hm_texture`/`norm_buf`/the skyview LUT mid
    /// write, on this Dawn/Mali GLES-compat combination already shown this
    /// session to synthesize barriers unreliably. That race is the direct
    /// cause of "lighting artifact -> loses shape -> disappears": a stale or
    /// torn heightmap read first shades wrong (bad normals/sun data), then
    /// reads as flat (heights lag behind an already-updated norm buffer, or
    /// vice versa), then goes degenerate (mismatched min/max collapses
    /// displacement to NaN/zero, which the rasterizer culls). `render_gate`
    /// closes this generally: armed by every `after_change()`, cleared once
    /// `Renderer::wait_idle()` resolves (or a safety timeout elapses), and
    /// checked by the render loop, which skips presenting a new frame while
    /// set -- the compositor keeps showing the last good frame instead of a
    /// torn one. `render_gate_epoch` stops a stale timeout from one edit
    /// clearing the gate a *later* edit just armed.
    render_gate: bool,
    render_gate_epoch: u32,
}

/// A stroke being drawn, with the list it will be appended to.
///
/// The prefix is carried rather than read back off the document each time,
/// because every point extends the *same* stroke and the document already holds
/// the previous version of it — reading it back would mean knowing which
/// element to drop, which is one more thing to get wrong on a pointer event.
struct ActiveStroke {
    before: Vec<burysu_core::Stroke>,
    stroke: burysu_core::Stroke,
}

/// Keep the transcript from growing without bound.
const TRANSCRIPT_CAP: usize = 1000;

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
        self.renderer.set_selected(self.selected);
        if let Err(e) = self.renderer.sync_scene(&self.doc.scene) {
            web_sys::console::error_1(&format!("sync failed: {e}").into());
        }
        // After the sync, never before: the pick mirror is read back off the
        // GPU, so it has to see the heights this change produced.
        self.refresh_terrain_pick();
        self.notify(None);
        self.arm_render_gate();
    }

    /// See `render_gate` on `App`. Called at the end of every `after_change()`
    /// -- the single choke point every mutation path (dispatch, selection,
    /// paint strokes) already runs through.
    fn arm_render_gate(&mut self) {
        self.render_gate_epoch = self.render_gate_epoch.wrapping_add(1);
        let epoch = self.render_gate_epoch;
        self.render_gate = true;
        let fut = self.renderer.wait_idle();
        spawn_local(async move {
            fut.await;
            clear_render_gate(epoch);
        });
        // Safety net: a fence that never resolves (e.g. a lost device) would
        // otherwise freeze the render loop forever instead of intermittently
        // corrupting a frame -- worse, not better. Mirrors the 2500ms budget
        // `waitIdle()` already uses on the JS side.
        spawn_local(async move {
            timeout_ms(2500).await;
            clear_render_gate(epoch);
        });
    }

    /// Push a state snapshot to the subscribed UI (FSD §6.3 events).
    fn notify(&self, error: Option<&str>) {
        SUBSCRIBER.with(|sub| {
            let Some(cb) = sub.borrow().clone() else {
                return;
            };
            let tail = self.transcript.len().saturating_sub(200);
            let snapshot = serde_json::json!({
                "scene": self.doc.scene,
                "selected": self.selected.map(|id| id.0),
                "undo_depth": self.doc.undo_depth(),
                "can_redo": self.doc.can_redo(),
                "status_line": self.status(),
                "transcript": &self.transcript[tail..],
                "paint": self.paint_state(),
                "error": error,
            });
            let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&snapshot.to_string()));
        });
    }

    /// The brush, for the panel to mirror. The stroke counts come out of the
    /// document rather than being tallied here, so an undo is reflected without
    /// anything having to remember to decrement.
    fn paint_state(&self) -> serde_json::Value {
        let strokes = match self.first_terrain() {
            Some((_, ObjectKind::Terrain { paint, .. })) => paint.as_slice(),
            _ => &[],
        };
        let per_target: Vec<serde_json::Value> = burysu_core::PaintTarget::ALL
            .iter()
            .map(|t| {
                serde_json::json!({
                    "target": t.word(),
                    "signed": t.is_signed(),
                    "strokes": strokes.iter().filter(|s| s.target == *t).count(),
                })
            })
            .collect();
        serde_json::json!({
            "armed": self.paint_armed,
            "target": self.brush_target.word(),
            "radius": self.brush.radius,
            "hardness": self.brush.hardness,
            "flow": self.brush.flow,
            "strokes": strokes.len(),
            "targets": per_target,
            "max_strokes": burysu_core::paint::MAX_STROKES,
        })
    }

    fn select(&mut self, selected: Option<ObjectId>) {
        if self.selected != selected {
            self.selected = selected;
            self.after_change();
        }
    }

    /// Keep a CPU copy of the terrain heights for picking. It comes off the
    /// GPU rather than being re-derived on the CPU: the heights the renderer
    /// holds have been through the erosion filter, the simulated passes, and
    /// any brush strokes, and re-running all of that in wasm would both cost
    /// tens of milliseconds per slider tick and have to be kept in step with
    /// the kernels forever. A readback is free and can't drift.
    fn refresh_terrain_pick(&mut self) {
        // Not while a stroke is in flight. The ray has to keep meeting the
        // surface the stroke started on, or a raise brush climbs the hill it is
        // building and a carve brush digs out from under itself — the pointer
        // would be chasing its own work. One refresh on release puts it right.
        if self.active_stroke.is_some() {
            return;
        }
        let key = self.doc.scene.objects.iter().find_map(|o| match &o.kind {
            ObjectKind::Terrain {
                source,
                size,
                erosion,
                thermal_passes,
                hydraulic_passes,
                paint,
                ..
            } if !o.hidden => Some((
                source.clone(),
                *size,
                *erosion,
                *thermal_passes,
                *hydraulic_passes,
                paint.clone(),
            )),
            _ => None,
        });
        let Some(key) = key else {
            self.terrain_pick = None;
            self.pick_key = None;
            return;
        };
        if self.pick_key.as_ref() == Some(&key) {
            return;
        }
        self.pick_key = Some(key.clone());
        let fut = self.renderer.export_heightmap();
        spawn_local(async move {
            let Ok(heights) = fut.await else { return };
            APP.with(|slot| {
                let Some(app) = slot.borrow().clone() else {
                    return;
                };
                let mut app = app.borrow_mut();
                // Drop replies overtaken by a newer terrain.
                if app.pick_key.as_ref() == Some(&key) {
                    app.terrain_pick = Some(heights);
                }
            });
        });
    }

    fn terrain_pick_ref(&self) -> Option<TerrainPick<'_>> {
        // Height scale is read live rather than cached: it scales the world,
        // not the heightmap, so dragging it must not cost a readback.
        let height_scale = self.first_terrain().map(|(_, k)| match k {
            ObjectKind::Terrain { height_scale, .. } => *height_scale,
            _ => unreachable!(),
        })?;
        self.terrain_pick.as_ref().map(|heights| TerrainPick {
            heights,
            height_scale,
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

    /// The terrain uv under a canvas-relative NDC position, if the ray hits
    /// the ground.
    fn terrain_uv(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> Option<[f32; 2]> {
        let (origin, dir) = self.camera.screen_ray(aspect, ndc_x, ndc_y);
        let hit = burysu_core::pick_scene(
            &self.doc.scene,
            &burysu_core::Ray { origin, dir },
            self.terrain_pick_ref().as_ref(),
        )?;
        // Only the ground takes paint. A ray that stopped on a sphere in front
        // of the hill has not told us where on the hill to paint.
        if !self
            .doc
            .scene
            .get(hit.id)
            .is_some_and(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
        {
            return None;
        }
        // The terrain slab spans [-1, 1] in x and z.
        Some([(hit.point[0] + 1.0) * 0.5, (hit.point[2] + 1.0) * 0.5])
    }

    /// Send the painting as it currently stands: the strokes that were already
    /// there, plus the one being drawn.
    /// `coalesce` is false for the first point of a stroke and true after, so a
    /// whole drag collapses to one history entry whose inverse is the painting
    /// as it stood before the pointer went down.
    fn dispatch_active_paint(&mut self, coalesce: bool) {
        let Some(active) = &self.active_stroke else {
            return;
        };
        let Some((id, _)) = self.first_terrain() else {
            return;
        };
        let mut strokes = active.before.clone();
        strokes.push(active.stroke.clone());
        match self.doc.set_paint(id, strokes, coalesce) {
            Ok(_) => {
                // Diagnostic-only (branch diag/webgpu-flicker-trace): extend_stroke
                // (coalesce=true) fires on every accepted point along a paint
                // drag, with no fence between consecutive after_change()/
                // sync_scene() calls -- the native-Rust equivalent of the
                // unfenced-GPU-resubmission hazard fixed throughout the JS UI
                // this session. The document above is always kept current;
                // only the (expensive) GPU refresh is skipped while a previous
                // one is still settling. Nothing is lost: the next accepted
                // point (or end_stroke) rebuilds `strokes` from the full
                // accumulated stroke and refreshes then. begin_stroke
                // (coalesce=false) is a single edge event and always goes
                // through.
                if coalesce && self.paint_gpu_busy {
                    return;
                }
                self.after_change();
                if coalesce {
                    self.paint_gpu_busy = true;
                    let fut = self.renderer.wait_idle();
                    spawn_local(async move {
                        fut.await;
                        APP.with(|slot| {
                            if let Some(app) = slot.borrow().clone() {
                                app.borrow_mut().paint_gpu_busy = false;
                            }
                        });
                    });
                }
            }
            Err(e) => self.notify(Some(&e.to_string())),
        }
    }

    /// Start a stroke, and open the undo group that will hold the whole drag.
    fn begin_stroke(&mut self, uv: [f32; 2]) {
        let before = match self.first_terrain() {
            Some((_, ObjectKind::Terrain { paint, .. })) => paint.clone(),
            _ => return,
        };
        self.active_stroke = Some(ActiveStroke {
            before,
            stroke: burysu_core::Stroke::new(self.brush_target, self.brush, uv),
        });
        self.dispatch_active_paint(false);
    }

    /// Extend it — but only once the pointer has moved far enough that another
    /// point could change the mask. That is what keeps a drag from queueing one
    /// terrain rebuild per pointer event.
    fn extend_stroke(&mut self, uv: [f32; 2]) {
        let Some(active) = &mut self.active_stroke else {
            return;
        };
        if !active.stroke.wants_point(uv) {
            return;
        }
        active.stroke.points.push(uv);
        self.dispatch_active_paint(true);
    }

    fn end_stroke(&mut self) {
        if self.active_stroke.take().is_none() {
            return;
        }
        // The pick surface was frozen for the duration; catch it up now so the
        // next stroke lands on the ground this one left.
        self.refresh_terrain_pick();
        self.after_change();
    }

    fn dispatch(&mut self, command: Command) {
        match self.commit(command) {
            Ok(_) => self.after_change(),
            Err(e) => self.notify(Some(&e.to_string())),
        }
    }

    /// Dispatch a command and record its DSL echo in the transcript. This is
    /// the single choke point for discrete edits (palettes, drawer, Muse,
    /// REPL) so the macro recorder captures them; continuous drags (gizmo,
    /// lab sliders) deliberately don't echo.
    fn commit(
        &mut self,
        command: Command,
    ) -> Result<Vec<burysu_core::Event>, burysu_core::CommandError> {
        let echo = burysu_muse::echo(&command);
        let events = self.doc.dispatch(command)?;
        self.record(echo);
        Ok(events)
    }

    fn record<I: IntoIterator<Item = String>>(&mut self, lines: I) {
        self.transcript.extend(lines);
        if self.transcript.len() > TRANSCRIPT_CAP {
            let drop = self.transcript.len() - TRANSCRIPT_CAP;
            self.transcript.drain(0..drop);
        }
    }
}

/// Put the camera where this frame wants it: on the flight path if one is
/// playing, otherwise the idle auto-orbit until the user takes over.
///
/// A path plays once and stops where it ended, leaving the camera somewhere
/// the user can carry on from — snapping back to the pre-flight view would
/// throw away the shot they just asked for.
fn drive_camera(app: &mut App, t: f32) {
    if let Some((path, start)) = &app.flight {
        let elapsed = (js_sys::Date::now() - start) as f32 / 1000.0;
        let u = elapsed / path.duration_s;
        let k = path.at(u.min(1.0));
        app.camera.look_from(k.eye, k.target);
        if u >= 1.0 {
            app.flight = None;
            // Whatever the flight ended on is where the user is now.
            app.interacted = true;
        }
        return;
    }
    if !app.interacted {
        app.camera.yaw = t * 0.15;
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

fn default_terrain() -> Command {
    Command::AddObject {
        name: "terrain".into(),
        kind: ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: burysu_gpu::DEFAULT_HM_SIZE,
            height_scale: 0.55,
            material: String::new(),
            paint: Vec::new(),
            strata: None,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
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
        match app.commit(command) {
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

/// Register the UI change listener; called immediately with the current
/// snapshot and after every document/selection change.
#[wasm_bindgen]
pub fn burysu_subscribe(callback: js_sys::Function) {
    SUBSCRIBER.with(|sub| *sub.borrow_mut() = Some(callback));
    APP.with(|slot| {
        if let Some(app) = slot.borrow().clone() {
            app.borrow().notify(None);
        }
    });
}

#[wasm_bindgen]
pub fn burysu_undo() -> bool {
    with_app(|app| {
        let did = app.doc.undo().is_some();
        if did {
            app.after_change();
        }
        did
    })
    .unwrap_or(false)
}

#[wasm_bindgen]
pub fn burysu_redo() -> bool {
    with_app(|app| {
        let did = app.doc.redo().is_some();
        if did {
            app.after_change();
        }
        did
    })
    .unwrap_or(false)
}

/// Select an object by id; pass a negative id to clear the selection.
#[wasm_bindgen]
pub fn burysu_select(id: i32) {
    with_app(|app| {
        let sel = u32::try_from(id).ok().map(ObjectId);
        app.select(sel);
    });
}

/// Project a world point to NDC (`[x, y, behind]`, y up) using the live
/// camera — the screen-space transform gizmo maps handles with this.
#[wasm_bindgen]
pub fn burysu_project(x: f32, y: f32, z: f32, aspect: f32) -> String {
    let ndc = with_app(|app| app.camera.project(aspect, [x, y, z])).unwrap_or([0.0, 0.0, 1.0]);
    format!("[{},{},{}]", ndc[0], ndc[1], ndc[2])
}

/// Set an object's transform, coalescing consecutive moves of the same
/// object into one undo step (pass `coalesce = false` on the first move of a
/// gizmo drag or number scrub). Errors surface as toasts.
#[wasm_bindgen]
pub fn burysu_set_transform(
    id: u32,
    translation: &[f32],
    rotation: &[f32],
    scale: &[f32],
    coalesce: bool,
) {
    if translation.len() != 3 || rotation.len() != 3 || scale.len() != 3 {
        return;
    }
    let transform = Transform {
        translation: [translation[0], translation[1], translation[2]],
        rotation: [rotation[0], rotation[1], rotation[2]],
        scale: [scale[0], scale[1], scale[2]],
    };
    with_app(
        |app| match app.doc.set_transform(ObjectId(id), transform, coalesce) {
            Ok(_) => app.after_change(),
            Err(e) => app.notify(Some(&e.to_string())),
        },
    );
}

/// Replace an object's kind, continuing the current undo step when
/// `coalesce` is set. This is what a Lab slider drag dispatches: the sliders
/// debounce, so a drag is a stream of kind edits that must land as one step.
#[wasm_bindgen]
pub fn burysu_set_kind(id: u32, kind_json: &str, coalesce: bool) {
    let kind: ObjectKind = match serde_json::from_str(kind_json) {
        Ok(k) => k,
        Err(e) => {
            with_app(|app| app.notify(Some(&format!("bad kind: {e}"))));
            return;
        }
    };
    with_app(|app| {
        // The echo goes to the macro transcript, where a drag is one edit —
        // the same thing coalescing means for undo.
        let echo = burysu_muse::echo(&Command::SetKind {
            id: ObjectId(id),
            kind: kind.clone(),
        });
        match app.doc.set_kind(ObjectId(id), kind, coalesce) {
            Ok(_) => {
                if !coalesce {
                    app.record(echo);
                }
                app.after_change();
            }
            Err(e) => app.notify(Some(&e.to_string())),
        }
    });
}

/// Fresh document: empty scene plus the default terrain.
#[wasm_bindgen]
pub fn burysu_new() {
    with_app(|app| {
        app.doc = Document::default();
        app.selected = None;
        app.dispatch(default_terrain());
    });
}

/// Serialize the current document as .burysu JSON.
#[wasm_bindgen]
pub fn burysu_save() -> String {
    with_app(|app| io::save_scene(&app.doc.scene)).unwrap_or_default()
}

/// Replace the document from .burysu JSON.
#[wasm_bindgen]
pub fn burysu_load(json: &str) -> Result<(), JsValue> {
    with_app(|app| match io::load_scene(json) {
        Ok(scene) => {
            app.doc = Document::new(scene);
            app.selected = None;
            app.after_change();
            Ok(())
        }
        Err(e) => Err(JsValue::from_str(&e)),
    })
    .unwrap_or(Err(JsValue::from_str("engine not running")))
}

/// Import a heightmap PNG (bytes from a file picker) into the first terrain.
#[wasm_bindgen]
pub fn burysu_import_heightmap(bytes: &[u8]) -> Result<(), JsValue> {
    let err = |m: String| JsValue::from_str(&m);
    with_app(|app| {
        let hm = Heightmap::from_png(bytes).map_err(err)?;
        if !hm.size.is_power_of_two() || !(64..=2048).contains(&hm.size) {
            return Err(err(format!(
                "heightmap size must be a power of two in [64, 2048], got {}",
                hm.size
            )));
        }
        let Some((
            id,
            ObjectKind::Terrain {
                height_scale,
                material,
                paint,
                ..
            },
        )) = app.first_terrain()
        else {
            return Err(err("no terrain object to import into".into()));
        };
        // The painting survives an import. It is in map uv, not in texels, so it
        // still means what it meant — and silently discarding hand work is the
        // mistake the brush this replaced used to make.
        let (height_scale, size, material, paint) =
            (*height_scale, hm.size, material.clone(), paint.clone());
        app.dispatch(Command::SetKind {
            id,
            kind: ObjectKind::Terrain {
                source: TerrainSource::ImportedPng {
                    base64: io::base64_encode(bytes),
                },
                size,
                height_scale,
                material,
                // Baked into the pixels now — leaving the filter on would
                // erode the already-eroded heights a second time.
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint,
            },
        });
        Ok(())
    })
    .unwrap_or(Err(JsValue::from_str("engine not running")))
}

/// Export the current heightmap as a 16-bit PNG download.
#[wasm_bindgen]
pub fn burysu_export_heightmap() {
    let Some(fut) = with_app(|app| app.renderer.export_heightmap()) else {
        return;
    };
    spawn_local(async move {
        let result = async {
            let png = fut.await?.to_png16()?;
            download_bytes(&png, "heightmap.png").map_err(|e| format!("{e:?}"))
        }
        .await;
        if let Err(e) = result {
            with_app(|app| app.notify(Some(&format!("export failed: {e}"))));
        }
    });
}

/// Add simulated-erosion passes to the terrain — shared by the t/h shortcuts,
/// `burysu_erode`, and the `erode <kind> <amount>` DSL line.
///
/// The passes live in the document and the renderer re-runs them over a
/// freshly generated base, so this is an ordinary undoable `SetKind` on a
/// couple of integers: no heightmap PNG in the undo stack, and the Terrain
/// Lab's sliders can dial the same numbers *down* again. `add` is signed so
/// the keys and the DSL can keep meaning "erode some more" while the sliders
/// set an absolute amount.
fn erode_by(a: &SharedApp, kind: ErosionKind, add: i64) {
    let mut app = a.borrow_mut();
    let Some((id, terrain)) = app.first_terrain() else {
        return;
    };
    let ObjectKind::Terrain {
        source,
        size,
        height_scale,
        material,
        strata,
        erosion,
        vegetation,
        thermal_passes,
        hydraulic_passes,
        paint,
    } = terrain
    else {
        unreachable!()
    };
    let bump = |n: u32| (n as i64 + add).clamp(0, MAX_SIM_PASSES as i64) as u32;
    let (thermal, hydraulic) = match kind {
        ErosionKind::Thermal => (bump(*thermal_passes), *hydraulic_passes),
        ErosionKind::Hydraulic => (*thermal_passes, bump(*hydraulic_passes)),
    };
    let kind_out = ObjectKind::Terrain {
        source: source.clone(),
        size: *size,
        height_scale: *height_scale,
        material: material.clone(),
        strata: *strata,
        erosion: *erosion,
        vegetation: *vegetation,
        thermal_passes: thermal,
        hydraulic_passes: hydraulic,
        paint: paint.clone(),
    };
    app.dispatch(Command::SetKind { id, kind: kind_out });
    if add > 0 {
        app.record([format!(
            "erode {} {}",
            erosion_word(kind),
            amount_word(add as u32)
        )]);
    }
}

/// Erosion kind → DSL word.
fn erosion_word(kind: ErosionKind) -> &'static str {
    match kind {
        ErosionKind::Thermal => "thermal",
        ErosionKind::Hydraulic => "hydraulic",
    }
}

/// Pass count → the nearest DSL amount word (light 20 / medium 40 / heavy 80).
fn amount_word(passes: u32) -> &'static str {
    if passes <= 20 {
        "light"
    } else if passes <= 40 {
        "medium"
    } else {
        "heavy"
    }
}

/// The erosion filter's default parameters as JSON — the UI's "on" state, so
/// engine and shell can't drift apart on what a fresh filter looks like.
#[wasm_bindgen]
pub fn burysu_erosion_defaults() -> String {
    serde_json::to_string(&burysu_core::ErosionFilter::default()).unwrap_or_default()
}

/// The structural shapes the generator can impose, in the order the Lab shows
/// them. Owned by the engine so the UI and the kernel cannot drift.
#[wasm_bindgen]
pub fn burysu_land_shapes() -> String {
    let list: Vec<_> = burysu_core::LandShape::ALL
        .iter()
        .map(|s| s.word())
        .collect();
    serde_json::to_string(&list).unwrap_or_default()
}

/// Defaults for the bedding operator, same contract as the erosion defaults:
/// the engine owns them so the Lab and the kernel cannot drift.
#[wasm_bindgen]
pub fn burysu_strata_defaults() -> String {
    serde_json::to_string(&burysu_core::Strata::default()).unwrap_or_default()
}

/// Start a camera flyby. `kind` is `orbit`, `flyover` or `through_valley`.
///
/// The path is built against the terrain *as displayed*, so "through the
/// valley" follows the valleys that are actually there — and every path is
/// lifted above the ground it crosses, curve and all, not just at its control
/// points.
#[wasm_bindgen]
pub fn burysu_flyby(kind: &str, duration_s: f32) {
    with_app(|app| {
        let height_scale = app
            .first_terrain()
            .map(|(_, k)| match k {
                ObjectKind::Terrain { height_scale, .. } => *height_scale,
                _ => unreachable!(),
            })
            .unwrap_or(burysu_core::scene::DEFAULT_TERRAIN_HEIGHT_SCALE);
        let path = burysu_core::Path::build(
            burysu_core::PathKind::from_word(kind),
            duration_s,
            app.terrain_pick.as_ref(),
            height_scale,
        );
        app.flight = Some((path, js_sys::Date::now()));
        app.notify(None);
    });
}

/// Stop a flyby where it is. Any camera interaction does this too.
#[wasm_bindgen]
pub fn burysu_flyby_stop() {
    with_app(|app| {
        if app.flight.take().is_some() {
            app.interacted = true;
            app.notify(None);
        }
    });
}

/// The starter scenes the Create rail offers: id, label and a one-line note.
#[wasm_bindgen]
pub fn burysu_scene_presets() -> String {
    let list: Vec<_> = burysu_core::SCENE_PRESETS
        .iter()
        .map(|p| serde_json::json!({ "id": p.id, "label": p.label, "note": p.note }))
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// Apply a starter scene. It is several commands — the terrain, sometimes the
/// water, always the sky — and one undo step, because to the user it was one
/// click.
#[wasm_bindgen]
pub fn burysu_apply_scene_preset(id: &str) {
    with_app(|app| {
        let commands = burysu_core::scene_preset(id, &app.doc.scene);
        app.doc.begin_group();
        let mut applied = 0usize;
        for c in commands {
            if app.commit(c).is_ok() {
                applied += 1;
            }
        }
        app.doc.end_group();
        if applied > 0 {
            app.after_change();
        }
    });
}

/// Defaults for the plant scatter, same contract as the other two.
#[wasm_bindgen]
pub fn burysu_vegetation_defaults() -> String {
    serde_json::to_string(&burysu_core::Vegetation::default()).unwrap_or_default()
}

/// The ceiling on simulated-erosion passes, so the UI's slider range comes
/// from the engine that enforces it rather than a second copy of the number.
#[wasm_bindgen]
pub fn burysu_max_erosion_passes() -> u32 {
    MAX_SIM_PASSES
}

/// Add 40 erosion passes ("thermal" or "hydraulic") — same as the t/h keys.
#[wasm_bindgen]
pub fn burysu_erode(kind: &str) {
    let kind = if kind == "thermal" {
        ErosionKind::Thermal
    } else {
        ErosionKind::Hydraulic
    };
    APP.with(|slot| {
        if let Some(app) = slot.borrow().clone() {
            erode_by(&app, kind, 40);
        }
    });
}

/// The Muse assistant (M-AI, docs/ASSISTANT.md): interpret a typed-DSL line
/// or a natural-language phrase, dispatch the compiled commands, run any
/// erosion post-ops, and return a plan card as JSON:
/// `{ understood, source, actions:[..], matched:[..], notes:[..], applied }`.
#[wasm_bindgen]
pub fn burysu_muse(text: &str) -> String {
    run_plan(|app| {
        // The displayed heights, not the generator's: "valley_floor" is a
        // percentile of the terrain the user is looking at, which has been
        // through the erosion filter and the simulated passes.
        Ok(burysu_muse::plan_with(
            text,
            &app.doc.scene,
            app.terrain_pick.as_ref(),
        ))
    })
}

/// Apply actions that came from an optional LLM tier (FR-AST-3).
///
/// `json` is a Scene Intent DSL array. It is schema-validated on the way in,
/// and from that point it is the *same* `Action` values our own parser
/// produces, compiled by the same deterministic code — there is no path by
/// which a model reaches the document directly. An invalid reply comes back as
/// an error card, and the caller falls back to Tier 0.
#[wasm_bindgen]
pub fn burysu_muse_actions(json: &str) -> String {
    run_plan(|app| burysu_muse::plan_from_json(json, &app.doc.scene, app.terrain_pick.as_ref()))
}

/// What leaves the device on tiers 2 and 3, and nothing else (FR-AST-7): the
/// vocabulary the model must answer in, and a few lines describing the scene
/// so it can say "the terrain" and "#3" and mean something.
#[wasm_bindgen]
pub fn burysu_muse_context() -> String {
    APP.with(|slot| {
        let summary = slot
            .borrow()
            .clone()
            .map(|app| {
                let app = app.borrow();
                let objects: Vec<String> = app
                    .doc
                    .scene
                    .objects
                    .iter()
                    .map(|o| format!("#{} {} ({})", o.id.0, o.name, kind_word(&o.kind)))
                    .collect();
                format!(
                    "sky: {}\nobjects: {}",
                    app.doc.scene.sky.preset,
                    if objects.is_empty() {
                        "none".into()
                    } else {
                        objects.join(", ")
                    }
                )
            })
            .unwrap_or_default();
        serde_json::json!({
            "vocabulary": burysu_muse::VOCABULARY,
            "scene": summary,
            "dsl_version": burysu_muse::DSL_VERSION,
        })
        .to_string()
    })
}

/// Plan, apply as one undo step, run the post-ops, and report a card. Shared
/// by every tier, because the difference between tiers is only where the
/// `Action`s came from.
fn run_plan(make: impl FnOnce(&App) -> Result<burysu_muse::Plan, String>) -> String {
    let (card, erosions) = APP.with(|slot| {
        let Some(app) = slot.borrow().clone() else {
            return (
                "{\"understood\":false,\"error\":\"engine not running\"}".to_string(),
                vec![],
            );
        };
        let mut app = app.borrow_mut();
        let plan = match make(&app) {
            Ok(p) => p,
            Err(e) => {
                return (
                    serde_json::json!({ "understood": false, "error": e }).to_string(),
                    vec![],
                )
            }
        };
        // One utterance, one undo step (FR-AST-4): "mountains and a lake at
        // dusk" is three commands, and taking it back is one action.
        app.doc.begin_group();
        let mut applied = 0usize;
        for c in &plan.compiled.commands {
            if app.commit(c.clone()).is_ok() {
                applied += 1;
            }
        }
        app.doc.end_group();
        if let Some((kind, secs)) = &plan.compiled.flyby {
            let height_scale = app
                .first_terrain()
                .map(|(_, k)| match k {
                    ObjectKind::Terrain { height_scale, .. } => *height_scale,
                    _ => unreachable!(),
                })
                .unwrap_or(burysu_core::scene::DEFAULT_TERRAIN_HEIGHT_SCALE);
            let path = burysu_core::Path::build(
                burysu_core::PathKind::from_word(kind),
                *secs,
                app.terrain_pick.as_ref(),
                height_scale,
            );
            app.flight = Some((path, js_sys::Date::now()));
        }
        let erosions: Vec<(ErosionKind, u32)> = plan
            .compiled
            .erosions
            .iter()
            .map(|(k, p)| {
                let kind = if k == "hydraulic" {
                    ErosionKind::Hydraulic
                } else {
                    ErosionKind::Thermal
                };
                (kind, *p)
            })
            .collect();
        if applied > 0 {
            app.after_change();
        }
        let card = serde_json::json!({
            "understood": plan.understood,
            "source": source_word(plan.source),
            "actions": plan.actions.iter().map(burysu_muse::Action::describe).collect::<Vec<_>>(),
            // The same understanding as a line the user could have typed.
            // `describe` is prose for reading; this is the language itself, and
            // showing it is how someone finds out the console has one.
            "dsl": burysu_muse::print_program(&plan.actions),
            "matched": plan.matched,
            "notes": plan.compiled.notes,
            "applied": applied,
            "flyby": plan.compiled.flyby.as_ref().map(|(k, _)| k.clone()),
        });
        (card.to_string(), erosions)
    });
    // Phase 2: erosion runs on the GPU + async readback, outside the borrow.
    if !erosions.is_empty() {
        APP.with(|slot| {
            if let Some(app) = slot.borrow().clone() {
                for (kind, passes) in erosions {
                    erode_by(&app, kind, passes as i64);
                }
            }
        });
    }
    card
}

/// Which tier answered — the UI labels every request with it (FR-AST-7).
fn source_word(s: burysu_muse::Source) -> &'static str {
    match s {
        burysu_muse::Source::Dsl => "dsl",
        burysu_muse::Source::Nl => "nl",
        burysu_muse::Source::Llm => "llm",
    }
}

/// A word for an object kind (REPL listings / echo).
fn kind_word(kind: &ObjectKind) -> &'static str {
    match kind {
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
    }
}

/// The REPL / control surface (docs/ASSISTANT.md §3): one line in — typed DSL,
/// a natural-language phrase, or a control directive (`undo`, `list`,
/// `select 3`, `move #3 to 1 0 2`, `remove 3`) — one structured JSON result
/// out. This is the seam an external process drives the engine through.
#[wasm_bindgen]
pub fn burysu_repl(line: &str) -> String {
    let (result, erosions) = APP.with(|slot| {
        let Some(app) = slot.borrow().clone() else {
            return (r#"{"ok":false,"error":"engine not running"}"#.to_string(), vec![]);
        };
        let mut app = app.borrow_mut();
        let mut erosions: Vec<(ErosionKind, u32)> = Vec::new();
        let value = match burysu_muse::repl_parse(line) {
            burysu_muse::Repl::Undo => {
                let ok = app.doc.undo().is_some();
                if ok {
                    app.record(["undo".to_string()]);
                    app.after_change();
                }
                serde_json::json!({ "ok": ok, "kind": "undo", "echo": "undo" })
            }
            burysu_muse::Repl::Redo => {
                let ok = app.doc.redo().is_some();
                if ok {
                    app.record(["redo".to_string()]);
                    app.after_change();
                }
                serde_json::json!({ "ok": ok, "kind": "redo", "echo": "redo" })
            }
            burysu_muse::Repl::List => {
                let objects: Vec<_> = app
                    .doc
                    .scene
                    .objects
                    .iter()
                    .map(|o| {
                        serde_json::json!({
                            "id": o.id.0, "name": o.name, "kind": kind_word(&o.kind),
                            "hidden": o.hidden, "locked": o.locked,
                        })
                    })
                    .collect();
                serde_json::json!({ "ok": true, "kind": "list", "echo": "list", "objects": objects })
            }
            burysu_muse::Repl::Help => {
                serde_json::json!({ "ok": true, "kind": "help", "echo": "help", "text": burysu_muse::HELP })
            }
            burysu_muse::Repl::Select(id) => {
                let target = id.map(ObjectId);
                let exists = target.is_none_or(|i| app.doc.scene.get(i).is_some());
                if exists {
                    app.select(target);
                    serde_json::json!({ "ok": true, "kind": "select", "echo": line.trim(), "selected": id })
                } else {
                    serde_json::json!({ "ok": false, "kind": "select", "error": format!("no object #{}", id.unwrap()) })
                }
            }
            burysu_muse::Repl::Plan(text) => {
                let plan =
                    burysu_muse::plan_with(&text, &app.doc.scene, app.terrain_pick.as_ref());
                let mut created = Vec::new();
                let mut applied = 0usize;
                app.doc.begin_group();
                for c in &plan.compiled.commands {
                    if let Ok(events) = app.commit(c.clone()) {
                        applied += 1;
                        for e in events {
                            if let burysu_core::Event::ObjectAdded { id } = e {
                                if let Some(o) = app.doc.scene.get(id) {
                                    created.push(serde_json::json!({
                                        "id": id.0, "name": o.name, "kind": kind_word(&o.kind),
                                    }));
                                }
                            }
                        }
                    }
                }
                app.doc.end_group();
                if let Some((kind, secs)) = &plan.compiled.flyby {
                    let height_scale = app
                        .first_terrain()
                        .map(|(_, k)| match k {
                            ObjectKind::Terrain { height_scale, .. } => *height_scale,
                            _ => unreachable!(),
                        })
                        .unwrap_or(burysu_core::scene::DEFAULT_TERRAIN_HEIGHT_SCALE);
                    let path = burysu_core::Path::build(
                        burysu_core::PathKind::from_word(kind),
                        *secs,
                        app.terrain_pick.as_ref(),
                        height_scale,
                    );
                    app.flight = Some((path, js_sys::Date::now()));
                }
                erosions = plan
                    .compiled
                    .erosions
                    .iter()
                    .map(|(k, p)| {
                        let kind = if k == "hydraulic" {
                            ErosionKind::Hydraulic
                        } else {
                            ErosionKind::Thermal
                        };
                        (kind, *p)
                    })
                    .collect();
                if applied > 0 {
                    app.after_change();
                }
                serde_json::json!({
                    "ok": plan.understood,
                    "kind": "plan",
                    "source": source_word(plan.source),
                    "echo": plan.actions.iter().map(burysu_muse::Action::describe).collect::<Vec<_>>(),
                    // Canonical DSL for the same actions: what an external
                    // driver should send next time to skip the guessing, and
                    // what a transcript of this session would replay.
                    "dsl": burysu_muse::print_program(&plan.actions),
                    "understood": plan.understood,
                    "created": created,
                    "applied": applied,
                    "notes": plan.compiled.notes,
                })
            }
        };
        (value.to_string(), erosions)
    });
    if !erosions.is_empty() {
        APP.with(|slot| {
            if let Some(app) = slot.borrow().clone() {
                for (kind, passes) in erosions {
                    erode_by(&app, kind, passes as i64);
                }
            }
        });
    }
    result
}

/// The full macro-recorder transcript (every discrete edit as a DSL line),
/// newline-joined — the body of a `.muse` script the console can save. The
/// `notify` snapshot only carries the tail; this returns the whole thing.
#[wasm_bindgen]
pub fn burysu_transcript() -> String {
    with_app(|app| app.transcript.join("\n")).unwrap_or_default()
}

/// Clear the transcript (starting a fresh recording).
#[wasm_bindgen]
pub fn burysu_clear_transcript() {
    with_app(|app| {
        app.transcript.clear();
        app.notify(None);
    });
}

/// Material preset layer definitions (for the Material Lab visualization).
#[wasm_bindgen]
pub fn burysu_material_layers(preset: &str) -> String {
    let layers: Vec<_> = burysu_core::material_layers(preset)
        .iter()
        .map(|l| serde_json::json!({ "color": l.color, "alt": l.alt, "slope": l.slope }))
        .collect();
    serde_json::to_string(&layers).unwrap()
}

/// The current effective sky parameters (preset defaults or overrides) —
/// the Sky Lab seeds an override from this before the first slider edit.
#[wasm_bindgen]
pub fn burysu_effective_sky() -> String {
    with_app(|app| serde_json::to_string(&app.doc.scene.sky.effective()).unwrap())
        .unwrap_or_else(|| "null".to_string())
}

/// Set the sky from JSON, coalescing consecutive edits of a gesture into one
/// undo step (`coalesce = false` opens a fresh step).
#[wasm_bindgen]
pub fn burysu_set_sky(json: &str, coalesce: bool) {
    let sky: burysu_core::Sky = match serde_json::from_str(json) {
        Ok(s) => s,
        Err(e) => {
            with_app(|app| app.notify(Some(&format!("bad sky: {e}"))));
            return;
        }
    };
    with_app(|app| {
        app.doc.set_sky(sky, coalesce);
        app.after_change();
    });
}

/// Arm or stow the brush, and set what it is loaded with.
///
/// One entry point rather than five setters: the panel holds all of it as one
/// piece of state, and a brush whose radius could arrive without its target
/// would be a brush that painted the wrong thing once per change.
#[wasm_bindgen]
pub fn burysu_set_brush(json: &str) -> String {
    // Read field by field off a `Value` rather than deriving a wire struct: the
    // crate has no serde derive and pulling one in for five optional fields
    // would spend wasm budget on a macro.
    let w: serde_json::Value = match serde_json::from_str(json) {
        Ok(w) => w,
        Err(e) => return format!("bad brush: {e}"),
    };
    let num = |k: &str| w.get(k).and_then(|v| v.as_f64()).map(|v| v as f32);
    with_app(|app| {
        if let Some(v) = w.get("armed").and_then(|v| v.as_bool()) {
            app.paint_armed = v;
        }
        if let Some(t) = w
            .get("target")
            .and_then(|v| v.as_str())
            .and_then(burysu_core::PaintTarget::from_word)
        {
            app.brush_target = t;
        }
        if let Some(v) = num("radius") {
            app.brush.radius = v;
        }
        if let Some(v) = num("hardness") {
            app.brush.hardness = v;
        }
        if let Some(v) = num("flow") {
            app.brush.flow = v;
        }
        // Sanitized against the target, so switching to `smooth` drops the
        // negative half rather than carrying a sign that channel cannot use.
        app.brush = app.brush.sanitized(app.brush_target);
        app.notify(None);
        String::new()
    })
    .unwrap_or_else(|| "engine not running".to_string())
}

/// Erase strokes: one channel by name, or the whole painting.
#[wasm_bindgen]
pub fn burysu_clear_paint(target: Option<String>) {
    with_app(|app| {
        let Some((id, ObjectKind::Terrain { paint, .. })) = app.first_terrain() else {
            return;
        };
        let keep: Vec<burysu_core::Stroke> = match target
            .as_deref()
            .and_then(burysu_core::PaintTarget::from_word)
        {
            Some(t) => paint.iter().filter(|s| s.target != t).cloned().collect(),
            None => Vec::new(),
        };
        app.dispatch(Command::Paint { id, strokes: keep });
    });
}

/// Where the brush ring goes and how big it is, in canvas NDC.
///
/// Computed here rather than in the shell because the honest answer needs the
/// ray, the terrain it hits and the projection — all three of which already live
/// on this side. A ring whose size the shell guessed from the slider would be
/// wrong at every angle but straight down, and a size indicator that lies about
/// the size is worse than none.
///
/// Returns `null` when the ray misses the ground, which is also the shell's cue
/// to hide the ring: there is nowhere to paint.
#[wasm_bindgen]
pub fn burysu_brush_cursor(ndc_x: f32, ndc_y: f32, aspect: f32) -> String {
    with_app(|app| {
        if !app.paint_armed {
            return "null".to_string();
        }
        let Some(uv) = app.terrain_uv(ndc_x, ndc_y, aspect) else {
            return "null".to_string();
        };
        // Back to world space: the slab spans [-1, 1], so one unit of uv is two
        // of world. The height comes from the pick mirror, so the ring sits on
        // the ground rather than on the plane the ground would be if it were
        // flat.
        let world = |u: f32, v: f32| {
            let h = app
                .terrain_pick_ref()
                .map(|t| {
                    let n = t.heights.size.max(1);
                    let x = ((u.clamp(0.0, 1.0) * (n - 1) as f32) as u32).min(n - 1);
                    let y = ((v.clamp(0.0, 1.0) * (n - 1) as f32) as u32).min(n - 1);
                    t.heights.get(x, y) * t.height_scale
                })
                .unwrap_or(0.0);
            [u * 2.0 - 1.0, h, v * 2.0 - 1.0]
        };
        let centre = app.camera.project(aspect, world(uv[0], uv[1]));
        // Sample the rim in four directions and take the largest, so a ring seen
        // edge-on still reads as the reach of the brush rather than collapsing
        // to a line.
        let r = app.brush.radius;
        let mut radius = 0.0f32;
        for (du, dv) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
            let p = app.camera.project(aspect, world(uv[0] + du, uv[1] + dv));
            // NDC x is squashed by the aspect on the way to pixels; undo it so
            // the shell gets one number it can use for both.
            let dx = (p[0] - centre[0]) * aspect;
            let dy = p[1] - centre[1];
            radius = radius.max((dx * dx + dy * dy).sqrt());
        }
        serde_json::json!({ "x": centre[0], "y": centre[1], "r": radius }).to_string()
    })
    .unwrap_or_else(|| "null".to_string())
}

/// Which generator controls each noise kind actually reads.
///
/// The panel shows only the live ones, so a slider that cannot do anything is
/// never on screen — midpoint displacement has no octave loop, no base
/// frequency and no ratio to step it by, and offering all three invited you to
/// move them, watch nothing happen, and conclude the tool was broken.
///
/// Declared by the engine rather than restated in the shell, so the two cannot
/// drift; `terrain::tests::noise_controls_are_honest` holds the declaration to
/// the generator by measurement.
#[wasm_bindgen]
pub fn burysu_noise_controls() -> String {
    let all: Vec<_> = burysu_core::NoiseKind::ALL
        .iter()
        .map(|k| {
            let c = k.controls();
            serde_json::json!({
                "kind": k.word(),
                "octaves": c.octaves,
                "frequency": c.frequency,
                "lacunarity": c.lacunarity,
                "gain_label": c.gain_label,
            })
        })
        .collect();
    serde_json::to_string(&all).unwrap_or_else(|_| "[]".into())
}

/// How many octaves this map can actually carry, given its size and the rest
/// of the generator's settings.
///
/// The panel caps the octave slider here rather than at a fixed ten, so its
/// travel is the travel that does something. Past this the octaves either fall
/// under one 8-bit level or land finer than four texels, and either way the
/// slider was offering a stretch that changed nothing — the defect ADR 0002
/// removed from the erosion filter, still present in the generator.
#[wasm_bindgen]
pub fn burysu_effective_octaves(size: u32, frequency: f32, lacunarity: f32, gain: f32) -> u32 {
    burysu_core::terrain::effective_octaves(
        size,
        &NoiseParams {
            frequency,
            lacunarity,
            gain,
            ..NoiseParams::default()
        },
    )
}

/// Brush limits, for the panel's sliders. Read from the one place that defines
/// them so the UI cannot offer a radius the rasterizer will clamp.
#[wasm_bindgen]
pub fn burysu_brush_limits() -> String {
    serde_json::json!({
        "min_radius": burysu_core::paint::MIN_RADIUS,
        "max_radius": burysu_core::paint::MAX_RADIUS,
        "targets": burysu_core::PaintTarget::ALL
            .iter()
            .map(|t| serde_json::json!({ "word": t.word(), "signed": t.is_signed() }))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|slot| {
        let app = slot.borrow().clone()?;
        let mut app = app.borrow_mut();
        Some(f(&mut app))
    })
}

/// Diagnostic-only (branch diag/webgpu-flicker-trace): resolves once the GPU
/// work submitted so far has completed. `queue.submit()` is fire-and-forget
/// on every call site — regenerate/apply-preset/import all reuse the same
/// GPU buffers across calls with no fence between separate submissions, so
/// two rapid clicks can genuinely overlap on the GPU timeline (WebGPU
/// requires same-queue submissions to execute in order, but that is exactly
/// the guarantee Dawn's GLES-compatibility backend was already found to miss
/// at a pass boundary — plausibly also at a submission boundary). The engine
/// awaits this after a preset click before re-enabling the UI, so a second
/// click can't fire while the first's GPU work might still be settling.
#[wasm_bindgen]
pub async fn burysu_wait_idle() {
    let Some(app) = APP.with(|slot| slot.borrow().clone()) else {
        return;
    };
    let fut = app.borrow().renderer.wait_idle();
    fut.await;
}

/// Start rendering into the canvas with the given element id.
/// `?present=readback` switches to the presentation fallback (Pi 5 /
/// Linux-GLES — docs/pi5-findings.md, docs/WEBGPU-PLATFORM-NOTES.md B6).
///
/// Diagnostic-only finding (branch diag/webgpu-flicker-trace): `?compat=1`
/// now implies readback by default too, not just an explicit
/// `present=readback`. B6 was documented for the Pi 5 (V3D); this session
/// confirmed the Genio 720 (Mali-G57) hits the identical bug class under
/// real Chromium on real hardware — `grim` (a genuine compositor
/// screenshot, not the app's own canvas) shows a permanently blank canvas
/// while the GPU process spams `SharedImageManager::ProduceSkia: Trying to
/// Produce a Skia representation from a non-existent mailbox` every frame
/// (12k+ occurrences in one session) — the WebGPU-level swapchain present
/// succeeds (no JS error, steady reported fps) but Viz never actually
/// receives a compositable frame. This is invisible from inside the page:
/// every JS-visible signal (first-frame marker, fps counter, absence of
/// `on_uncaptured_error`) is clean, which is exactly the "a running render
/// loop is not visible output" trap this doc already warns about. Without
/// this default, loading the app on this hardware with only `?compat=1`
/// (the flag actually required to get a working adapter at all, B4) shows
/// nothing, with no indication anything is wrong. `?present=direct` opts
/// back into the swapchain path for configurations where it's known to
/// work (desktop SwiftShader/compat testing).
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
    let search = window.location().search().unwrap_or_default();
    let readback = if search.contains("present=direct") {
        false
    } else {
        search.contains("present=readback") || search.contains("compat=1")
    };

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
        web_sys::console::error_1(
            &format!(
                "burysu wgpu error at wallclock={:.0}: {e}",
                js_sys::Date::now()
            )
            .into(),
        );
    }));
    // Diagnostic-only (branch diag/webgpu-flicker-trace): anchors the
    // burysu-stall log's relative t=... timestamps to a wall clock, so this
    // and the render loop's own logging can be lined up with a live report.
    web_sys::console::log_1(&format!("burysu-boot: wallclock={:.0}", js_sys::Date::now()).into());

    let app: SharedApp = Rc::new(RefCell::new(App {
        renderer,
        camera: OrbitCamera::default(),
        doc: Document::default(),
        wireframe: false,
        selected: None,
        terrain_pick: None,
        pick_key: None,
        interacted: false,
        flight: None,
        dragging: false,
        last_pointer: (0.0, 0.0),
        press_pointer: (0.0, 0.0),
        transcript: Vec::new(),
        paint_armed: false,
        brush_target: burysu_core::PaintTarget::Ground,
        brush: burysu_core::Brush::default(),
        active_stroke: None,
        paint_gpu_busy: false,
        render_gate: false,
        render_gate_epoch: 0,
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
                ("water", ObjectKind::water(0.3), [0.0, 0.0, 0.0]),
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

    // Diagnostic-only (branch diag/webgpu-flicker-trace): the initial
    // dispatch(default_terrain()) above (and any ?demo=scene objects) submits
    // real GPU work -- generate()'s heightmap/reduction chain, write_environment()'s
    // sky-LUT chain -- without anything waiting for it to actually complete.
    // queue.submit() is fire-and-forget, so the render loop's very first
    // frames could start reading that data before it's fully visible, on
    // exactly the same same-queue-ordering assumption already shown to be
    // unreliable on this Dawn/Mali combination for every other bug fixed
    // this session. This is the one place that assumption was never
    // explicitly fenced: a hands-off session with zero interaction still hit
    // "shadow artifacts, then the terrain disappears" shortly after boot,
    // and nothing else autonomous runs to explain that. Wait for the boot
    // work to genuinely settle before the first frame renders.
    {
        let fut = app.borrow().renderer.wait_idle();
        fut.await;
    }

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
    // Diagnostic-only (branch diag/webgpu-flicker-trace): the 60-frame rolling
    // average FpsCounter already prints, but averaged over 5s it cannot show a
    // transient visible glitch. This flags any individual rAF-to-rAF gap that
    // is well past one dropped frame at 60Hz, with a wall-clock timestamp, so
    // a live run can be correlated second-for-second against what's seen on
    // the panel.
    let last_frame = Rc::new(std::cell::Cell::new(js_sys::Date::now()));
    // Diagnostic-only: the user reports the view flashing between two very
    // different-looking camera angles every frame, which stops/starts when
    // clicking (flyby's "grabbing the camera stops it"). Log the camera pose
    // whenever it jumps by more than a slow-orbit frame's worth of motion, to
    // see directly whether it's oscillating between two states.
    let last_cam = Rc::new(std::cell::Cell::new((0.0f32, 0.45f32, 2.3f32)));

    *cb_starter.borrow_mut() = Some(Closure::new(move || {
        let now = js_sys::Date::now();
        let t = ((now - t0) / 1000.0) as f32;
        let gap = now - last_frame.get();
        last_frame.set(now);
        if gap > 40.0 {
            web_sys::console::log_1(&format!("burysu-stall: {gap:.1}ms gap at t={t:.2}s").into());
        }
        {
            let mut app = app.borrow_mut();
            drive_camera(&mut app, t);
            // render_gate: a mutation landed and its GPU work may still be
            // settling (see `App::render_gate`). Skip presenting this tick —
            // the compositor keeps showing the last good frame — rather than
            // risk sampling `hm_texture`/`norm_buf`/the sky-LUT mid write.
            if app.render_gate {
                fps.frame_done();
                request_frame(&cb);
                return;
            }
            let (camera, wireframe) = (app.camera, app.wireframe);
            let (pyaw, ppitch, pdist) = last_cam.get();
            let (yaw, pitch, dist) = (camera.yaw, camera.pitch, camera.dist);
            if (yaw - pyaw).abs() > 0.05
                || (pitch - ppitch).abs() > 0.05
                || (dist - pdist).abs() > 0.1
            {
                web_sys::console::log_1(
                    &format!(
                        "burysu-camjump: t={t:.2}s yaw {pyaw:.3}->{yaw:.3} pitch {ppitch:.3}->{pitch:.3} dist {pdist:.3}->{dist:.3} interacted={}",
                        app.interacted
                    )
                    .into(),
                );
            }
            last_cam.set((yaw, pitch, dist));
            if let Err(e) = app.renderer.render(&camera, t, wireframe) {
                web_sys::console::error_1(&format!("render error at t={t:.2}s: {e}").into());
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
        // See `App::render_gate` -- this loop has the same unfenced
        // mutation/render race as `start_surface_loop`, just via a
        // different path (offscreen render + 2D blit instead of a
        // swapchain present). Skip the readback entirely while gated;
        // the canvas just keeps showing the last blit.
        let gated = app.borrow().render_gate;
        if !busy.get() && !gated {
            busy.set(true);
            let t = ((js_sys::Date::now() - t0) / 1000.0) as f32;
            let frame = {
                let mut app = app.borrow_mut();
                drive_camera(&mut app, t);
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
    // Canvas-relative NDC plus the aspect the ray needs. One place, because
    // three handlers were each computing it and a brush that picks with a
    // slightly different ray than the selector reads as a brush that misses.
    fn ndc_at(cv: &web_sys::HtmlCanvasElement, px: f32, py: f32) -> (f32, f32, f32) {
        let rect = cv.get_bounding_client_rect();
        (
            ((px - rect.left() as f32) / rect.width() as f32) * 2.0 - 1.0,
            1.0 - ((py - rect.top() as f32) / rect.height() as f32) * 2.0,
            cv.width() as f32 / cv.height() as f32,
        )
    }

    let a = app.clone();
    let cv = canvas.clone();
    listen(canvas, "pointerdown", move |e| {
        let e: web_sys::PointerEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        app.interacted = true;
        // Taking the camera stops the flight; it is the user's now.
        app.flight = None;
        let (px, py) = (e.client_x() as f32, e.client_y() as f32);
        // The brush takes the first button when it is armed; every other button
        // still orbits, so the camera never becomes unreachable and there is no
        // mode to escape from.
        if app.paint_armed && e.button() == 0 {
            let (nx, ny, aspect) = ndc_at(&cv, px, py);
            if let Some(uv) = app.terrain_uv(nx, ny, aspect) {
                app.begin_stroke(uv);
                return;
            }
        }
        app.dragging = true;
        app.last_pointer = (px, py);
        app.press_pointer = app.last_pointer;
    });
    let a = app.clone();
    let cv = canvas.clone();
    listen(canvas, "pointermove", move |e| {
        let e: web_sys::PointerEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        let (x, y) = (e.client_x() as f32, e.client_y() as f32);
        if app.active_stroke.is_some() {
            let (nx, ny, aspect) = ndc_at(&cv, x, y);
            if let Some(uv) = app.terrain_uv(nx, ny, aspect) {
                app.extend_stroke(uv);
            }
            return;
        }
        if !app.dragging {
            return;
        }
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
            // A stroke ends here and nowhere else: closing the undo group is
            // what turns a whole drag into one step.
            if app.active_stroke.is_some() {
                app.end_stroke();
                return;
            }
            let (px, py) = (e.client_x() as f32, e.client_y() as f32);
            let (sx, sy) = app.press_pointer;
            if (px - sx).abs() + (py - sy).abs() > 5.0 {
                return; // that was a drag, not a click
            }
            let (ndc_x, ndc_y, aspect) = ndc_at(&cv, px, py);
            // Shift-click and ctrl-click used to raise and carve here, through
            // a brush that wrote the heights and then had the whole terrain
            // snapshotted into an embedded PNG — which destroyed the generator,
            // the bedding, the erosion filter, the simulated passes and the
            // plants, all of it, on one click. Painting is a stroke in the
            // document now, so the modifiers are free and a click is a click.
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
        // Taking the camera stops the flight; it is the user's now.
        app.flight = None;
        app.camera.zoom(1.0 + (e.delta_y() as f32) * 0.001);
    });

    let a = app.clone();
    listen(document, "keydown", move |e| {
        let e: web_sys::KeyboardEvent = e.dyn_into().unwrap();
        // Let text fields (the Muse bar, number inputs, labs) own the keyboard.
        if let Some(el) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let tag = el.tag_name();
            if tag == "INPUT" || tag == "TEXTAREA" || el.is_content_editable() {
                return;
            }
        }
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
                    strata,
                    erosion,
                    vegetation,
                    thermal_passes,
                    hydraulic_passes,
                    paint,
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
                        strata: *strata,
                        erosion: *erosion,
                        vegetation: *vegetation,
                        thermal_passes: *thermal_passes,
                        hydraulic_passes: *hydraulic_passes,
                        paint: paint.clone(),
                    },
                })
            };
        let cmd = match key.as_str() {
            "1" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Fbm),
            "2" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Ridged),
            "3" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::Billow),
            "4" => terrain_edit(&app, &|p, _, _| p.kind = NoiseKind::DiamondSquare),
            "r" => terrain_edit(&app, &|p, _, _| p.seed = p.seed.wrapping_add(1)),
            // Brush size, the one control you change *during* a run of strokes
            // rather than before one — which is why every painting tool binds
            // it to these two keys.
            //
            // They already swung the sun, and they still do when the brush is
            // stowed. Before the arm below, so the guard decides: while you
            // are painting, the keys under your left hand belong to the brush.
            // That is what arming a tool means, the panel says which state you
            // are in, and the sun is now on two sliders of its own.
            //
            // Geometric, not linear: the radius spans fifty to one, so a fixed
            // step is either useless at the small end or glacial at the large.
            // A quarter each press is eighteen presses end to end, and the
            // *proportional* change is the same wherever you are — which is
            // what "a bit bigger" means when the thing is a circle.
            "[" | "]" if app.paint_armed => {
                let k: f32 = if key == "[" { 1.0 / 1.25 } else { 1.25 };
                app.brush.radius = (app.brush.radius * k).clamp(
                    burysu_core::paint::MIN_RADIUS,
                    burysu_core::paint::MAX_RADIUS,
                );
                app.notify(None);
                return;
            }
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
                app.notify(None);
                return;
            }
            // Arm and stow the brush. A tool you have to go and find in a panel
            // is a tool you use once; this is the only control in the section
            // that is worth a key, because it is the only one you reach for
            // *between* strokes rather than while setting one up.
            "b" => {
                app.paint_armed = !app.paint_armed;
                app.notify(None);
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
                drop(app);
                erode_by(&a, kind, 40);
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

/// See `App::render_gate`. Only clears the gate if `epoch` still matches --
/// a later `arm_render_gate()` call (a new edit landing before this one's
/// fence/timeout fires) bumps the epoch, so a stale clear here is a no-op
/// rather than re-opening the gate under a still-in-flight submission.
fn clear_render_gate(epoch: u32) {
    APP.with(|slot| {
        if let Some(app) = slot.borrow().clone() {
            let mut app = app.borrow_mut();
            if app.render_gate_epoch == epoch {
                app.render_gate = false;
            }
        }
    });
}

/// Resolve after `ms` milliseconds — the render gate's safety net.
fn timeout_ms(ms: i32) -> impl std::future::Future<Output = ()> {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    async move {
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
    }
}
