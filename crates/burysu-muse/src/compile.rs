//! DSL → engine commands (docs/ASSISTANT.md §2). This is where the semantic,
//! scene-relative vocabulary is *resolved*: "valley_floor" becomes an actual
//! water level (a percentile of the terrain's heights), "large" becomes a
//! concrete resolution and height scale. Deterministic code does the judgment
//! a small model is bad at.
//!
//! Actions are lowered against a scratch [`Document`] that accumulates each
//! command's effect, so later actions see earlier ones ("mountains and a
//! lake" resolves the lake against the just-made mountains).

use burysu_core::{
    Brush, Command, Document, ErosionFilter, Heightmap, Landform, NoiseKind, NoiseParams, ObjectId,
    ObjectKind, PaintTarget, Scene, Sky, Strata, Stroke, TerrainSource, Transform,
};

use crate::dsl::*;

/// The result of compiling a plan: engine commands to dispatch, plus GPU
/// post-ops the pure-CPU compiler can't express (erosion runs on the GPU and
/// snapshots back into the document — the platform layer performs these), and
/// human notes for anything recognized-but-not-executed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Compiled {
    pub commands: Vec<Command>,
    /// (erosion kind as "thermal"/"hydraulic", pass count).
    pub erosions: Vec<(String, u32)>,
    /// (path kind as `PathKind::word`, duration in seconds). A camera flyby
    /// changes no document state — it is a way of *looking* at the scene, not
    /// an edit — so it cannot be a command, and undo must not take it back.
    pub flyby: Option<(String, f32)>,
    pub notes: Vec<String>,
}

/// Compile against the scene alone. Scene-relative levels then resolve
/// against a *freshly generated* heightmap, which is the generator's raw
/// output — before the erosion filter, before the simulated passes, before any
/// brush work. Prefer [`compile_with`] wherever the finished heights are on
/// hand; this exists for callers that have no renderer (tests, the CLI-shaped
/// paths) and for the moment before the first readback lands.
pub fn compile(actions: &[Action], scene: &Scene) -> Compiled {
    compile_with(actions, scene, None)
}

/// Compile with the terrain **as displayed** — the heights read back off the
/// GPU, carrying the erosion filter, the thermal and hydraulic passes and
/// every brush stroke.
///
/// This is what "valley_floor" has to mean. A percentile of the generator's
/// output is a percentile of a landscape nobody is looking at: erosion cuts
/// gullies tens of percent deep and hydraulic transport fills the basins back
/// in, so a lake placed at the 30th percentile of the raw fBm sits well above
/// the valleys it was asked to fill — visibly, on any eroded terrain.
pub fn compile_with(actions: &[Action], scene: &Scene, displayed: Option<&Heightmap>) -> Compiled {
    let mut doc = Document::new(scene.clone());
    // Those heights describe the scene we were handed. A plan is free to
    // reshape the terrain partway through ("mountains and a lake" does exactly
    // that), and from that point on the readback is of a landscape that no
    // longer exists — so it is withdrawn, and levels fall back to generating.
    let as_given = terrain_kind(scene).map(|(_, kind)| kind);
    let mut out = Compiled::default();
    for action in actions {
        let current =
            displayed.filter(|_| terrain_kind(&doc.scene).map(|(_, kind)| kind) == as_given);
        match lower(action, &doc.scene, current) {
            Ok(lowered) => {
                for c in &lowered.commands {
                    let _ = doc.dispatch(c.clone());
                }
                out.commands.extend(lowered.commands);
                out.erosions.extend(lowered.erosions);
                if lowered.flyby.is_some() {
                    out.flyby = lowered.flyby;
                }
            }
            Err(note) => out.notes.push(note),
        }
    }
    out
}

struct Lowered {
    commands: Vec<Command>,
    erosions: Vec<(String, u32)>,
    flyby: Option<(String, f32)>,
}
impl Lowered {
    fn cmds(commands: Vec<Command>) -> Self {
        Self {
            commands,
            erosions: Vec::new(),
            flyby: None,
        }
    }
}

fn lower(action: &Action, scene: &Scene, displayed: Option<&Heightmap>) -> Result<Lowered, String> {
    Ok(match action {
        Action::Terrain {
            style,
            scale,
            seed,
            height,
        } => {
            let (size, from_scale) = scale_size_height(*scale);
            // An explicit height wins over the one the scale word implies, and
            // is clamped to the same range the Terrain Lab's slider offers so a
            // hand-edited script cannot ask for a cliff face.
            let height_scale = height.map_or(from_scale, |h| h.clamp(0.05, 2.0));
            let params = NoiseParams {
                kind: style_noise(*style),
                seed: seed.unwrap_or(0),
                ..NoiseParams::default()
            };
            let (beds, cut_low) = style_landform(*style);
            // Keep what the user built. A style owns the *basis* — which
            // fractal, at what scale — and the audit found it quietly taking
            // far more than that: replacing `NoiseParams` wholesale reset the
            // landform to plain, the octaves to eight and, whenever the line
            // omitted `seed=`, rerolled the world. One casual `terrain
            // mountains` undid an hour in three Labs.
            let prior = terrain_kind(scene).and_then(|(_, k)| match k {
                ObjectKind::Terrain {
                    source: TerrainSource::Procedural(p),
                    ..
                } => Some(p),
                _ => None,
            });
            let params = NoiseParams {
                seed: seed.or(prior.map(|p| p.seed)).unwrap_or(0),
                octaves: prior.map_or(params.octaves, |p| p.octaves),
                frequency: prior.map_or(params.frequency, |p| p.frequency),
                lacunarity: prior.map_or(params.lacunarity, |p| p.lacunarity),
                gain: prior.map_or(params.gain, |p| p.gain),
                // …except the landform, which *is* what kind of place this is,
                // and so is the style's to set. A mesa is bedded rock; asking
                // for mountains afterwards has to stop being a mesa.
                landform: prior.map_or(params.landform, |p| Landform {
                    warp: p.landform.warp,
                    ..params.landform
                }),
                ..params
            };
            // A style owns the generator, the size, the palette — and the
            // landform: what rock this is and which end of the hill the water
            // works on. It does not own the *weathering*, so reshaping an
            // existing terrain keeps the gully settings: `terrain mountains`
            // after an hour in the Erosion panel must not throw that hour
            // away. The split is that a style answers "what kind of land" and
            // the Erosion panel answers "how worn", and asking for mountains
            // after a canyon has to actually stop being a canyon.
            let mut commands = match terrain_kind(scene) {
                Some((id, mut kind)) => {
                    if let ObjectKind::Terrain {
                        source,
                        size: sz,
                        height_scale: hs,
                        material,
                        strata,
                        erosion,
                        ..
                    } = &mut kind
                    {
                        *source = TerrainSource::Procedural(params);
                        *sz = size;
                        *hs = height_scale;
                        *material = style_material(*style).to_string();
                        *strata = beds;
                        // Bedded rock with no water on it is a staircase, so a
                        // landform style switches the filter on if it is off —
                        // but never overwrites a filter that is already there
                        // beyond the one field it owns.
                        // Only when the style has an opinion. Overwriting a
                        // filter the user tuned is the same vandalism the
                        // comment above forbids.
                        if erosion.is_none() && beds.is_some() {
                            *erosion = Some(cut_from_below(cut_low));
                        }
                    }
                    vec![Command::SetKind { id, kind }]
                }
                None => vec![Command::AddObject {
                    name: "terrain".into(),
                    kind: ObjectKind::Terrain {
                        source: TerrainSource::Procedural(params),
                        size,
                        height_scale,
                        material: style_material(*style).to_string(),
                        strata: beds,
                        erosion: beds.map(|_| cut_from_below(cut_low)),
                        vegetation: None,
                        thermal_passes: 0,
                        hydraulic_passes: 0,
                        paint: Vec::new(),
                    },
                    transform: Transform::default(),
                }],
            };
            // A style may carry an atmosphere (moonscape → night) — but only
            // as a default. A sky the user has customised is theirs: detaching
            // it as a side effect of a *terrain* line would throw away Sky Lab
            // work they never asked to change, the same way rebuilding the
            // terrain kind used to throw away their erosion settings. An
            // explicit `sky <preset>` still detaches, because that is what
            // asking for a preset means.
            if let Some(preset) = style_sky(*style) {
                if scene.sky.is_linked() {
                    commands.push(Command::SetSky {
                        sky: sky_with_preset(scene, preset),
                    });
                }
            }
            Lowered::cmds(commands)
        }

        // "a lake" on a scene that already has one means *that* lake, not a
        // second sheet of water floating through the first. Three `water`
        // lines used to leave three stacked planes.
        Action::Water { level, shore } => {
            let l = resolve_level(scene, displayed, *level);
            // An unstated shore comes along unchanged. `set_kind` replaces the
            // whole kind, so lowering `water level=0.4` as a bare level would
            // reset a beach the user had widened — a line that says nothing
            // about the shore must not move it.
            match scene.objects.iter().find_map(|o| match o.kind {
                ObjectKind::WaterPlane { shore, .. } => Some((o.id, shore)),
                _ => None,
            }) {
                Some((id, was)) => Lowered::cmds(vec![Command::SetKind {
                    id,
                    kind: ObjectKind::WaterPlane {
                        level: l,
                        shore: shore.unwrap_or(was),
                    },
                }]),
                None => Lowered::cmds(vec![Command::AddObject {
                    name: "water".into(),
                    kind: ObjectKind::WaterPlane {
                        level: l,
                        shore: shore.unwrap_or(1.0),
                    },
                    transform: Transform::default(),
                }]),
            }
        }

        Action::Object { shape, count } => {
            let n = (*count).clamp(1, 32);
            let commands = (0..n)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / n as f32;
                    let (r, y) = (if n > 1 { 0.5 } else { 0.0 }, 0.85);
                    Command::AddObject {
                        name: shape.word().into(),
                        kind: shape_kind(*shape),
                        transform: Transform {
                            translation: [a.cos() * r, y, a.sin() * r],
                            ..Transform::default()
                        },
                    }
                })
                .collect();
            Lowered::cmds(commands)
        }

        Action::Sky { preset } => Lowered::cmds(vec![Command::SetSky {
            sky: sky_with_preset(scene, preset.as_str()),
        }]),

        Action::Material { material } => match terrain_kind(scene) {
            Some((id, mut kind)) => {
                if let ObjectKind::Terrain { material: m, .. } = &mut kind {
                    *m = material.as_str().to_string();
                }
                Lowered::cmds(vec![Command::SetKind { id, kind }])
            }
            None => return Err("No terrain to paint yet.".into()),
        },

        Action::Erode {
            kind,
            amount,
            passes,
        } => Lowered {
            commands: Vec::new(),
            erosions: vec![(
                match kind {
                    Erosion::Thermal => "thermal".into(),
                    Erosion::Hydraulic => "hydraulic".into(),
                },
                // An exact count wins over the word, so a recorded transcript
                // replays the pass count the slider was on rather than the
                // nearest of three adjectives.
                passes.unwrap_or_else(|| amount.passes()),
            )],
            flyby: None,
        },

        Action::Remove { id } => {
            let oid = ObjectId(*id);
            if scene.get(oid).is_none() {
                return Err(format!("No object #{id} to remove."));
            }
            Lowered::cmds(vec![Command::RemoveObject { id: oid }])
        }

        Action::Move { id, to, by } => {
            let oid = ObjectId(*id);
            let obj = scene
                .get(oid)
                .ok_or_else(|| format!("No object #{id} to move."))?;
            let mut transform = obj.transform;
            if let Some(t) = to {
                transform.translation = *t;
            } else if let Some(b) = by {
                for (t, d) in transform.translation.iter_mut().zip(b) {
                    *t += d;
                }
            }
            Lowered::cmds(vec![Command::SetTransform { id: oid, transform }])
        }

        Action::SetVisible { id, hidden } => {
            require(scene, *id)?;
            Lowered::cmds(vec![Command::SetHidden {
                id: ObjectId(*id),
                hidden: *hidden,
            }])
        }
        Action::SetLock { id, locked } => {
            require(scene, *id)?;
            Lowered::cmds(vec![Command::SetLocked {
                id: ObjectId(*id),
                locked: *locked,
            }])
        }
        Action::Duplicate { id } => {
            require(scene, *id)?;
            Lowered::cmds(vec![Command::DuplicateObject { id: ObjectId(*id) }])
        }
        Action::Rename { id, name } => {
            require(scene, *id)?;
            Lowered::cmds(vec![Command::RenameObject {
                id: ObjectId(*id),
                name: name.clone(),
            }])
        }

        Action::Clear => {
            let keep = first_terrain(scene);
            let commands = scene
                .objects
                .iter()
                .filter(|o| Some(o.id) != keep)
                .map(|o| Command::RemoveObject { id: o.id })
                .collect();
            Lowered::cmds(commands)
        }

        Action::Structure {
            shape,
            amount,
            radius,
            warp,
        } => match terrain_kind(scene) {
            Some((id, mut kind)) => {
                if let ObjectKind::Terrain {
                    source: TerrainSource::Procedural(p),
                    ..
                } = &mut kind
                {
                    let lf = &mut p.landform;
                    lf.shape = *shape;
                    if let Some(v) = amount {
                        lf.amount = *v;
                    }
                    if let Some(v) = radius {
                        lf.radius = *v;
                    }
                    if let Some(v) = warp {
                        lf.warp = *v;
                    }
                    *lf = lf.sanitized();
                }
                Lowered::cmds(vec![Command::SetKind { id, kind }])
            }
            None => return Err("No terrain to shape yet.".into()),
        },

        Action::Bedding {
            off,
            amount,
            steps,
            tilt,
        } => match terrain_kind(scene) {
            Some((id, mut kind)) => {
                if let ObjectKind::Terrain { strata, .. } = &mut kind {
                    if *off {
                        *strata = None;
                    } else {
                        let mut st = strata.unwrap_or_default();
                        if let Some(v) = amount {
                            st.amount = *v;
                        }
                        if let Some(v) = steps {
                            st.steps = *v;
                        }
                        if let Some(v) = tilt {
                            st.tilt = *v;
                        }
                        *strata = Some(st.sanitized());
                    }
                }
                Lowered::cmds(vec![Command::SetKind { id, kind }])
            }
            None => return Err("No terrain to bed yet.".into()),
        },

        Action::Plants {
            off,
            density,
            size,
            bare_flats,
            steep_limit,
        } => match terrain_kind(scene) {
            Some((id, mut kind)) => {
                if let ObjectKind::Terrain { vegetation, .. } = &mut kind {
                    if *off {
                        *vegetation = None;
                    } else {
                        let mut v = vegetation.unwrap_or_default();
                        if let Some(d) = density {
                            v.density = *d;
                        }
                        if let Some(sc) = size {
                            v.scale = *sc;
                        }
                        if let Some(b) = bare_flats {
                            v.bare_flats = *b;
                        }
                        if let Some(s) = steep_limit {
                            v.steep_limit = *s;
                        }
                        *vegetation = Some(v.sanitized());
                    }
                }
                Lowered::cmds(vec![Command::SetKind { id, kind }])
            }
            None => return Err("No terrain to plant yet.".into()),
        },

        Action::Paint {
            clear,
            target,
            radius,
            hardness,
            flow,
            path,
        } => {
            let Some((id, kind)) = terrain_kind(scene) else {
                return Err("there is no terrain to paint on".into());
            };
            let ObjectKind::Terrain {
                paint: existing, ..
            } = kind
            else {
                unreachable!("terrain_kind returns a terrain")
            };
            let strokes = if *clear {
                // Naming a channel clears that one alone. Without a name the
                // whole painting goes — which is destructive, but it is also
                // undoable, and a word that means "clear" should not need a
                // qualifier to do it.
                match target {
                    Some(t) => existing.into_iter().filter(|s| s.target != *t).collect(),
                    None => Vec::new(),
                }
            } else {
                let target = target.unwrap_or(PaintTarget::Ground);
                let d = Brush::default();
                let mut next = existing;
                next.push(Stroke {
                    target,
                    brush: Brush {
                        radius: radius.unwrap_or(d.radius),
                        hardness: hardness.unwrap_or(d.hardness),
                        flow: flow.unwrap_or(d.flow),
                    },
                    points: path.clone(),
                });
                next
            };
            Lowered::cmds(vec![Command::Paint { id, strokes }])
        }
        Action::Filter {
            off,
            on,
            zone,
            strength,
            gully_size,
            sediment,
            protect_flats,
            treeline,
            snowline,
            blend,
        } => match terrain_kind(scene) {
            Some((id, mut kind)) => {
                if let ObjectKind::Terrain { erosion, .. } = &mut kind {
                    // `off` with no band named clears the filter; with one, it
                    // switches that band and leaves the rest of the filter
                    // standing. Nothing else in the line can change that
                    // reading, so it is decided first.
                    if *off && zone.is_none() {
                        *erosion = None;
                    } else {
                        let mut e = erosion.unwrap_or_default();
                        // The shape controls: one band if named, all three if
                        // not — an unqualified "deeper gullies" means deeper
                        // everywhere, which is how it read before bands.
                        let shape = |s: &mut burysu_core::ErosionShape| {
                            if let Some(v) = strength {
                                s.strength = *v;
                            }
                            if let Some(v) = protect_flats {
                                s.flat_guard = *v;
                            }
                            if let Some(v) = sediment {
                                s.sediment = *v;
                            }
                        };
                        match zone {
                            Some(z) => {
                                let band = &mut e.zones[z.index()];
                                // Only an explicit keyword moves the switch:
                                // retuning a band that is off must not quietly
                                // bring it back.
                                if *off {
                                    band.on = false;
                                }
                                if *on {
                                    band.on = true;
                                }
                                shape(&mut band.shape);
                            }
                            None => e.set_all(shape),
                        }
                        // Shared across the bands, so a named band does not
                        // narrow where these land. The gully size is here
                        // rather than in `shape` because it *cannot* be per
                        // band — see `ErosionFilter::scale`.
                        if let Some(v) = gully_size {
                            e.scale = *v;
                        }
                        if let Some(v) = treeline {
                            e.treeline = *v;
                        }
                        if let Some(v) = snowline {
                            e.snowline = *v;
                        }
                        if let Some(v) = blend {
                            e.blend = *v;
                        }
                        *erosion = Some(e.sanitized());
                    }
                }
                Lowered::cmds(vec![Command::SetKind { id, kind }])
            }
            None => return Err("No terrain to erode yet.".into()),
        },

        Action::Preset { name } => {
            let known = burysu_core::SCENE_PRESETS.iter().any(|p| p.id == name);
            if !known {
                let names: Vec<_> = burysu_core::SCENE_PRESETS.iter().map(|p| p.id).collect();
                return Err(format!(
                    "No scene called \"{name}\". Try one of: {}.",
                    names.join(", ")
                ));
            }
            Lowered::cmds(burysu_core::scene_preset(name, scene))
        }

        // Move the water that is there. `Action::Water` adds one; conflating
        // the two is how a sequence of level changes ends up as a stack of
        // planes, one per line.
        Action::SetWater { level, shore } => {
            let l = resolve_level(scene, displayed, *level);
            // An unstated shore comes along unchanged. `set_kind` replaces the
            // whole kind, so lowering `water level=0.4` as a bare level would
            // reset a beach the user had widened — a line that says nothing
            // about the shore must not move it.
            match scene.objects.iter().find_map(|o| match o.kind {
                ObjectKind::WaterPlane { shore, .. } => Some((o.id, shore)),
                _ => None,
            }) {
                Some((id, was)) => Lowered::cmds(vec![Command::SetKind {
                    id,
                    kind: ObjectKind::WaterPlane {
                        level: l,
                        shore: shore.unwrap_or(was),
                    },
                }]),
                // Nothing to move: do the obvious thing rather than complain.
                None => Lowered::cmds(vec![Command::AddObject {
                    name: "water".into(),
                    kind: ObjectKind::WaterPlane {
                        level: l,
                        shore: shore.unwrap_or(1.0),
                    },
                    transform: Transform::default(),
                }]),
            }
        }

        Action::Flyby { kind, duration_s } => Lowered {
            commands: Vec::new(),
            erosions: Vec::new(),
            flyby: Some((flyby_word(*kind).into(), *duration_s)),
        },
    })
}

// ---- style / scale mappings ----

fn flyby_word(k: FlybyKind) -> &'static str {
    match k {
        FlybyKind::Orbit => "orbit",
        FlybyKind::Flyover => "flyover",
        FlybyKind::ThroughValley => "through_valley",
    }
}

fn style_noise(s: Style) -> NoiseKind {
    match s {
        Style::Mountains | Style::Volcano | Style::Snowy => NoiseKind::Ridged,
        // Bedded rock reads off a *smooth* base: terracing a ridged
        // multifractal terraces its every spike, and the benches disappear
        // into the detail instead of standing out of it.
        Style::Hills | Style::Plains | Style::Mesa | Style::Canyon => NoiseKind::Fbm,
        Style::Dunes => NoiseKind::Billow,
        Style::Moonscape => NoiseKind::DiamondSquare,
    }
}
fn style_material(s: Style) -> &'static str {
    match s {
        Style::Mountains | Style::Hills | Style::Plains => "verdant",
        Style::Dunes | Style::Mesa | Style::Canyon => "desert",
        Style::Moonscape | Style::Volcano => "volcanic",
        Style::Snowy => "arctic",
    }
}
/// Bedding and where the carving concentrates — the two controls that turn a
/// mountain into canyon country. Every other style leaves them off, which is
/// how a `terrain mountains` line still means what it always did.
/// A filter that carves from the bottom rather than the top — the badlands and
/// canyon reading, where the base level is falling and the cliffs retreat
/// upward into ground that stays flat until it goes.
///
/// Said with the regions, which is where it belongs: a global tilt across the
/// whole relief was a second way to express what three regions with their own
/// strengths already say, and two controls for one quantity means two ways for
/// a scene to be wrong about it.
fn cut_from_below(amount: f32) -> ErosionFilter {
    let base = burysu_core::ErosionShape::default();
    let scaled = |k: f32| burysu_core::ErosionShape {
        strength: (base.strength * k).clamp(0.0, 2.0),
        ..base
    };
    let mut e = ErosionFilter::default();
    e.zones[burysu_core::VALLEY].shape = scaled(1.0 + amount);
    e.zones[burysu_core::SUMMIT].shape = scaled(1.0 - amount);
    e
}

/// The bedding a style implies, and how hard it cuts from the bottom (0 = the
/// same everywhere).
fn style_landform(s: Style) -> (Option<Strata>, f32) {
    match s {
        Style::Mesa => (
            Some(Strata {
                amount: 0.75,
                steps: 8.0,
                tilt: 0.35,
            }),
            // Cut from the bottom: the base level is falling and the cliffs
            // retreat upward into ground that stays flat until it goes.
            0.6,
        ),
        Style::Canyon => (
            Some(Strata {
                amount: 0.85,
                steps: 15.0,
                tilt: 0.45,
            }),
            0.85,
        ),
        _ => (None, 0.0),
    }
}
fn style_sky(s: Style) -> Option<&'static str> {
    match s {
        Style::Moonscape => Some("night"),
        _ => None,
    }
}
fn scale_size_height(s: Scale) -> (u32, f32) {
    match s {
        Scale::Small => (256, 0.35),
        Scale::Medium => (256, 0.55),
        Scale::Large => (512, 0.78),
    }
}
fn shape_kind(s: Shape) -> ObjectKind {
    match s {
        Shape::Sphere => ObjectKind::Sphere,
        Shape::Cube => ObjectKind::Cube,
        Shape::Cylinder => ObjectKind::Cylinder,
        Shape::Cone => ObjectKind::Cone,
        Shape::Torus => ObjectKind::Torus,
    }
}

fn require(scene: &Scene, id: u32) -> Result<(), String> {
    if scene.get(ObjectId(id)).is_none() {
        return Err(format!("No object #{id}."));
    }
    Ok(())
}

fn first_terrain(scene: &Scene) -> Option<ObjectId> {
    scene
        .objects
        .iter()
        .find(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
        .map(|o| o.id)
}
fn terrain_kind(scene: &Scene) -> Option<(ObjectId, ObjectKind)> {
    scene
        .objects
        .iter()
        .find(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
        .map(|o| (o.id, o.kind.clone()))
}

/// A preset sky that keeps the current sun position and drops overrides.
fn sky_with_preset(scene: &Scene, preset: &str) -> Sky {
    scene.sky.with_preset(preset)
}

/// Resolve a water level against the first terrain's heights (the semantic
/// judgment that keeps the DSL relative). Percentile of the normalized
/// heightmap; falls back to a fixed level when there's nothing to sample.
fn resolve_level(scene: &Scene, displayed: Option<&Heightmap>, level: Level) -> f32 {
    let pct = match level {
        Level::Absolute(f) => return f.clamp(0.0, 1.0),
        Level::ValleyFloor => 0.30,
        Level::Shallow => 0.15,
        Level::Deep => 0.45,
    };
    // The displayed heights if we have them; otherwise re-derive what we can.
    // An imported PNG has no generator to re-derive from, so without a
    // readback there is nothing to take a percentile of and the level falls
    // back to a constant — which is exactly the case `compile_with` fixes.
    let generated = displayed.is_none().then(|| {
        scene.objects.iter().find_map(|o| match &o.kind {
            ObjectKind::Terrain {
                source: TerrainSource::Procedural(params),
                size,
                ..
            } if !o.hidden => Some(Heightmap::generate(*size, params)),
            _ => None,
        })
    });
    let Some(heights) = displayed.or(generated.as_ref().and_then(Option::as_ref)) else {
        return 0.30;
    };
    percentile(&heights.data, pct)
}

/// The value below which `pct` of the map lies. Partial sort would be faster;
/// at 512² this is a few milliseconds on one line of input, which is not where
/// the time goes.
fn percentile(data: &[f32], pct: f32) -> f32 {
    if data.is_empty() {
        return 0.30;
    }
    let mut v = data.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    v[((pct * v.len() as f32) as usize).min(v.len() - 1)]
}
