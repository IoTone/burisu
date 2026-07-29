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
type PickKey = (TerrainSource, u32, Option<ErosionFilter>, u32, u32);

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
                "error": error,
            });
            let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&snapshot.to_string()));
        });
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
        let key = self.doc.scene.objects.iter().find_map(|o| match &o.kind {
            ObjectKind::Terrain {
                source,
                size,
                erosion,
                thermal_passes,
                hydraulic_passes,
                ..
            } if !o.hidden => Some((
                source.clone(),
                *size,
                *erosion,
                *thermal_passes,
                *hydraulic_passes,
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

    /// After a GPU terrain edit (erosion, brush), snapshot the heights into
    /// the document as an ImportedPng SetKind — that's what makes the edit
    /// undoable and serializable. Returns the fields + readback future.
    // The tuple carries an `impl Future`, which can't live in a type alias
    // without TAIT; the shape is local to two call sites.
    #[allow(clippy::type_complexity)]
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
                ..
            },
        )) = app.first_terrain()
        else {
            return Err(err("no terrain object to import into".into()));
        };
        let (height_scale, size, material) = (*height_scale, hm.size, material.clone());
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

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|slot| {
        let app = slot.borrow().clone()?;
        let mut app = app.borrow_mut();
        Some(f(&mut app))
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
        pick_key: None,
        interacted: false,
        flight: None,
        dragging: false,
        last_pointer: (0.0, 0.0),
        press_pointer: (0.0, 0.0),
        transcript: Vec::new(),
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
            drive_camera(&mut app, t);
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
    let a = app.clone();
    listen(canvas, "pointerdown", move |e| {
        let e: web_sys::PointerEvent = e.dyn_into().unwrap();
        let mut app = a.borrow_mut();
        app.interacted = true;
        // Taking the camera stops the flight; it is the user's now.
        app.flight = None;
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
                                    strata: None,
                                    erosion: None,
                                    vegetation: None,
                                    thermal_passes: 0,
                                    hydraulic_passes: 0,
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
