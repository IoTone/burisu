//! The command/event API — the contract every client speaks (FSD §6.3):
//! the debug UI now, the Svelte shell at M4, and the Muse DSL at M-AI all
//! mutate the document exclusively through [`Document::dispatch`]. The
//! shapes here are the schema M2 freezes; extend by adding variants, never
//! by changing existing ones (serde tags are the wire format).
//!
//! Undo/redo is patch-based: applying a [`Patch`] returns its exact inverse,
//! so undo→redo round-trips preserve object identity and scene bytes.

use serde::{Deserialize, Serialize};

use crate::paint::{sanitize_strokes, Stroke};
use crate::scene::{Object, ObjectId, ObjectKind, Scene, Sky, Transform};

/// FR-SCN-4: minimum undo depth 64; we keep a healthy multiple.
const MAX_UNDO: usize = 256;
const _: () = assert!(MAX_UNDO >= 64, "FR-SCN-4 floor");

/// Every document mutation. JSON-serializable, deterministic, undoable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Add an object of `kind`; the id is allocated by the document and
    /// reported via [`Event::ObjectAdded`].
    AddObject {
        name: String,
        kind: ObjectKind,
        transform: Transform,
    },
    RemoveObject {
        id: ObjectId,
    },
    DuplicateObject {
        id: ObjectId,
    },
    SetTransform {
        id: ObjectId,
        transform: Transform,
    },
    RenameObject {
        id: ObjectId,
        name: String,
    },
    SetHidden {
        id: ObjectId,
        hidden: bool,
    },
    SetLocked {
        id: ObjectId,
        locked: bool,
    },
    /// Replace an object's kind payload (terrain params, water level…).
    SetKind {
        id: ObjectId,
        kind: ObjectKind,
    },
    /// Replace a terrain's painted strokes.
    ///
    /// The whole list rather than an append, because a stroke in progress
    /// grows point by point and the inverse of "grew by one point" is
    /// bookkeeping nobody can read. The list is small — a path is a few dozen
    /// coordinates — and the gesture bracket already folds a drag's worth of
    /// these into one undo step, so the cost is a few kilobytes moved during
    /// a stroke and one entry in the history after it.
    Paint {
        id: ObjectId,
        strokes: Vec<Stroke>,
    },
    SetSky {
        sky: Sky,
    },
}

/// What changed — clients re-mirror only what an event names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    ObjectAdded {
        id: ObjectId,
    },
    ObjectRemoved {
        id: ObjectId,
    },
    ObjectChanged {
        id: ObjectId,
    },
    SkyChanged,
    /// Whole-scene invalidation (load, undo, redo).
    SceneReplaced,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CommandError {
    NoSuchObject(ObjectId),
    Locked(ObjectId),
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchObject(id) => write!(f, "no object with id {}", id.0),
            Self::Locked(id) => write!(f, "object {} is locked", id.0),
        }
    }
}

/// A reversible primitive scene mutation. `apply` returns the inverse patch.
#[derive(Clone, Debug)]
enum Patch {
    InsertObject { index: usize, object: Object },
    RemoveObject { id: ObjectId },
    SetTransform { id: ObjectId, transform: Transform },
    SetName { id: ObjectId, name: String },
    SetHidden { id: ObjectId, hidden: bool },
    SetLocked { id: ObjectId, locked: bool },
    SetKind { id: ObjectId, kind: ObjectKind },
    SetPaint { id: ObjectId, strokes: Vec<Stroke> },
    SetSky { sky: Sky },
}

/// The erosion regions are divided at the two altitudes the material palette
/// changes colour ([`crate::material_bands`]), so that the region being tuned
/// is the region that can be seen. This keeps that true when the palette
/// changes under them — **unless the lines have been moved by hand**, in which
/// case they were moved on purpose and following the palette would throw that
/// away.
///
/// "Moved by hand" is decided by comparison, not by a flag: if the lines are
/// where the *old* palette put them, nothing has touched them. A flag would be
/// a second piece of state saying what the numbers already say, and a document
/// written before it existed would have to guess its value.
///
/// Done here rather than in the shell or the compiler so it holds for every
/// path into the document — a panel click, a DSL line, a preset, a model tier —
/// and cannot be forgotten by one of them.
fn follow_palette(before: Option<&ObjectKind>, mut after: ObjectKind) -> ObjectKind {
    let Some(ObjectKind::Terrain { material: was, .. }) = before else {
        return after;
    };
    let ObjectKind::Terrain {
        material: now,
        erosion: Some(e),
        ..
    } = &mut after
    else {
        return after;
    };
    if was == now {
        return after;
    }
    let [old_lo, old_hi] = crate::material_bands(was);
    let aligned = (e.treeline - old_lo).abs() < 1e-4 && (e.snowline - old_hi).abs() < 1e-4;
    if aligned {
        let [lo, hi] = crate::material_bands(now);
        e.treeline = lo;
        e.snowline = hi;
    }
    after
}

impl Patch {
    fn apply(self, scene: &mut Scene) -> Patch {
        match self {
            Patch::InsertObject { index, object } => {
                let id = object.id;
                scene.objects.insert(index, object);
                Patch::RemoveObject { id }
            }
            Patch::RemoveObject { id } => {
                let index = scene.index_of(id).expect("patch target vanished");
                let object = scene.objects.remove(index);
                Patch::InsertObject { index, object }
            }
            Patch::SetTransform { id, transform } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                let prev = std::mem::replace(&mut o.transform, transform);
                Patch::SetTransform {
                    id,
                    transform: prev,
                }
            }
            Patch::SetName { id, name } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                let prev = std::mem::replace(&mut o.name, name);
                Patch::SetName { id, name: prev }
            }
            Patch::SetHidden { id, hidden } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                let prev = std::mem::replace(&mut o.hidden, hidden);
                Patch::SetHidden { id, hidden: prev }
            }
            Patch::SetLocked { id, locked } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                let prev = std::mem::replace(&mut o.locked, locked);
                Patch::SetLocked { id, locked: prev }
            }
            Patch::SetKind { id, kind } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                let prev = std::mem::replace(&mut o.kind, kind);
                Patch::SetKind { id, kind: prev }
            }
            Patch::SetPaint { id, strokes } => {
                let o = scene.get_mut(id).expect("patch target vanished");
                // Only a terrain carries paint. Anything else is a no-op that
                // still has to hand back a working inverse, so it swaps with
                // an empty list and undoes to an empty list.
                let prev = match &mut o.kind {
                    ObjectKind::Terrain { paint, .. } => std::mem::replace(paint, strokes),
                    _ => Vec::new(),
                };
                Patch::SetPaint { id, strokes: prev }
            }
            Patch::SetSky { sky } => {
                let prev = std::mem::replace(&mut scene.sky, sky);
                Patch::SetSky { sky: prev }
            }
        }
    }
}

/// Move one step — one entry, or every adjacent entry sharing its group —
/// from `from` to `to`, applying each inverse as it goes.
///
/// Undo and redo are the same operation with the stacks swapped, and the order
/// works out: entries come off in reverse chronological order and their
/// inverses land on the far stack such that popping it replays them forwards.
fn transfer(from: &mut Vec<Step>, to: &mut Vec<Step>, scene: &mut Scene) -> Option<()> {
    let first = from.pop()?;
    let group = first.group;
    let mut batch = vec![first];
    if group.is_some() {
        while from.last().is_some_and(|s| s.group == group) {
            batch.push(from.pop().unwrap());
        }
    }
    for step in batch {
        let inverse = step.patch.apply(scene);
        to.push(Step {
            patch: inverse,
            group,
        });
    }
    Some(())
}

/// One history entry: an inverse patch, and the group it belongs to.
///
/// `group` is what makes several commands one undo step. It has to live on the
/// entry rather than be inferred, because "these arrived together" is not
/// something the patches themselves can say: a Muse utterance that builds a
/// terrain, a lake and a sky is three unrelated patches, and pressing undo
/// once has to take back the whole sentence.
struct Step {
    patch: Patch,
    group: Option<u32>,
}

/// A scene plus its undo/redo history. All mutation goes through
/// [`Document::dispatch`]; `undo`/`redo` replay captured inverses.
#[derive(Default)]
pub struct Document {
    pub scene: Scene,
    undo_stack: Vec<Step>,
    redo_stack: Vec<Step>,
    /// Nesting depth of open [`Document::begin_group`] calls.
    group_depth: u32,
    /// The group commands are currently being filed under, if any.
    open_group: Option<u32>,
    /// Monotonic; only ever compared for equality between adjacent entries.
    next_group: u32,
}

impl Document {
    pub fn new(scene: Scene) -> Self {
        Self {
            scene,
            ..Self::default()
        }
    }

    /// Everything dispatched until the matching [`Document::end_group`] undoes
    /// as one step (FR-AST-4). Nests: only the outermost pair opens a group,
    /// so a lab that groups its own work stays one step even when a plan wraps
    /// it in a larger one.
    ///
    /// An unmatched `begin_group` leaves the group open, which degrades to
    /// "the rest of this session undoes at once" — so callers that can panic
    /// between the two should use [`Document::grouped`] instead.
    pub fn begin_group(&mut self) {
        if self.group_depth == 0 {
            self.next_group = self.next_group.wrapping_add(1);
            self.open_group = Some(self.next_group);
        }
        self.group_depth += 1;
    }

    pub fn end_group(&mut self) {
        self.group_depth = self.group_depth.saturating_sub(1);
        if self.group_depth == 0 {
            self.open_group = None;
        }
    }

    /// [`begin_group`](Document::begin_group)/[`end_group`](Document::end_group)
    /// around a closure, so the group closes on every path out.
    pub fn grouped<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.begin_group();
        let out = f(self);
        self.end_group();
        out
    }

    /// Number of history entries, not of undo *steps* — a group of four counts
    /// four. It exists for the status line and the depth-bound test.
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Apply a command; returns the events it produced. A fresh user command
    /// clears the redo stack (standard editor semantics).
    pub fn dispatch(&mut self, command: Command) -> Result<Vec<Event>, CommandError> {
        let (patch, events) = self.compile(command)?;
        let inverse = patch.apply(&mut self.scene);
        let group = self.open_group;
        self.undo_stack.push(Step {
            patch: inverse,
            group,
        });
        self.trim();
        self.redo_stack.clear();
        Ok(events)
    }

    /// Transform an object during a drag gesture. When `coalesce` is true and
    /// the most recent history entry is already a transform of the same
    /// object, the scene is updated in place without pushing a new undo entry
    /// — so a whole gizmo drag or number-field scrub collapses to one undo
    /// step. Pass `coalesce = false` for the first move of a gesture (and for
    /// discrete edits like arrow-key nudges).
    pub fn set_transform(
        &mut self,
        id: ObjectId,
        transform: Transform,
        coalesce: bool,
    ) -> Result<Vec<Event>, CommandError> {
        if self.scene.get(id).is_none() {
            return Err(CommandError::NoSuchObject(id));
        }
        let locked = self.scene.get(id).is_some_and(|o| o.locked);
        if locked {
            return Err(CommandError::Locked(id));
        }
        let coalescing = coalesce
            && matches!(self.undo_stack.last().map(|s| &s.patch), Some(Patch::SetTransform { id: prev, .. }) if *prev == id);
        if coalescing {
            // Keep the existing inverse (the pre-gesture transform); just move.
            self.scene.get_mut(id).unwrap().transform = transform;
            self.redo_stack.clear();
            Ok(vec![Event::ObjectChanged { id }])
        } else {
            self.dispatch(Command::SetTransform { id, transform })
        }
    }

    /// Replace a terrain's strokes, coalescing with the previous paint edit of
    /// the same object during a gesture.
    ///
    /// A stroke grows point by point, so a drag dispatches dozens of these; each
    /// one's inverse is the list as it stood before that point, and every one of
    /// those but the first is an intermediate nobody wants to undo to. Keeping
    /// the first inverse and overwriting the rest makes a whole stroke one step
    /// and one entry — which matters twice over here, because a paint inverse
    /// carries the entire stroke list and thirty of them on a well-painted map is
    /// real memory for a state no one can reach.
    ///
    /// Grouping would also have made the drag one *step*, but not one *entry*:
    /// the count in the status bar would have read thirty, which is the number of
    /// times the pointer moved rather than the number of things you can take
    /// back.
    pub fn set_paint(
        &mut self,
        id: ObjectId,
        strokes: Vec<Stroke>,
        coalesce: bool,
    ) -> Result<Vec<Event>, CommandError> {
        let Some(object) = self.scene.get(id) else {
            return Err(CommandError::NoSuchObject(id));
        };
        if object.locked {
            return Err(CommandError::Locked(id));
        }
        let coalescing = coalesce
            && matches!(self.undo_stack.last().map(|s| &s.patch), Some(Patch::SetPaint { id: prev, .. }) if *prev == id);
        if coalescing {
            // Keep the existing inverse — the painting as it was before the
            // stroke began — and just move the strokes forward.
            if let Some(ObjectKind::Terrain { paint, .. }) =
                self.scene.get_mut(id).map(|o| &mut o.kind)
            {
                *paint = sanitize_strokes(&strokes);
            }
            self.redo_stack.clear();
            Ok(vec![Event::ObjectChanged { id }])
        } else {
            self.dispatch(Command::Paint { id, strokes })
        }
    }

    /// Replace an object's kind, coalescing with the previous kind edit of the
    /// same object during a gesture — a Terrain Lab slider drag is one undo
    /// step, not one per debounce tick. Pass `coalesce = false` to open a
    /// fresh step (the first move of a drag, a preset click, a typed value).
    pub fn set_kind(
        &mut self,
        id: ObjectId,
        kind: ObjectKind,
        coalesce: bool,
    ) -> Result<Vec<Event>, CommandError> {
        let Some(object) = self.scene.get(id) else {
            return Err(CommandError::NoSuchObject(id));
        };
        if object.locked {
            return Err(CommandError::Locked(id));
        }
        let coalescing = coalesce
            && matches!(self.undo_stack.last().map(|s| &s.patch), Some(Patch::SetKind { id: prev, .. }) if *prev == id);
        if coalescing {
            // Keep the existing inverse — the kind from before the gesture.
            self.scene.get_mut(id).unwrap().kind = kind;
            self.redo_stack.clear();
            Ok(vec![Event::ObjectChanged { id }])
        } else {
            self.dispatch(Command::SetKind { id, kind })
        }
    }

    /// Set the sky, coalescing with the previous sky edit during a gesture
    /// (a Sky Lab slider drag or dome drag) so it's one undo step. Pass
    /// `coalesce = false` to open a fresh step (preset clicks, first move).
    pub fn set_sky(&mut self, sky: Sky, coalesce: bool) -> Vec<Event> {
        let coalescing = coalesce
            && matches!(
                self.undo_stack.last().map(|s| &s.patch),
                Some(Patch::SetSky { .. })
            );
        if coalescing {
            self.scene.sky = sky;
            self.redo_stack.clear();
            vec![Event::SkyChanged]
        } else {
            self.dispatch(Command::SetSky { sky })
                .expect("SetSky is infallible")
        }
    }

    /// Undo the most recent command — or the whole group it belongs to.
    /// `SceneReplaced` — undo crosses arbitrary state, so clients re-mirror
    /// wholesale.
    pub fn undo(&mut self) -> Option<Vec<Event>> {
        transfer(&mut self.undo_stack, &mut self.redo_stack, &mut self.scene)?;
        Some(vec![Event::SceneReplaced])
    }

    /// Re-apply the most recently undone command, or group.
    pub fn redo(&mut self) -> Option<Vec<Event>> {
        transfer(&mut self.redo_stack, &mut self.undo_stack, &mut self.scene)?;
        Some(vec![Event::SceneReplaced])
    }

    /// Keep history bounded, dropping whole groups. Trimming mid-group would
    /// leave a step that undoes half of a sentence.
    fn trim(&mut self) {
        while self.undo_stack.len() > MAX_UNDO {
            let dropped = self.undo_stack.remove(0).group;
            if dropped.is_some() {
                while self.undo_stack.first().is_some_and(|s| s.group == dropped) {
                    self.undo_stack.remove(0);
                }
            }
        }
    }

    /// Validate a command against the current scene and lower it to a patch.
    /// Failed commands leave no trace (no mutation, no history entry).
    fn compile(&mut self, command: Command) -> Result<(Patch, Vec<Event>), CommandError> {
        Ok(match command {
            Command::AddObject {
                name,
                kind,
                transform,
            } => {
                let id = self.scene.allocate_id();
                let object = Object {
                    id,
                    name,
                    kind,
                    transform,
                    hidden: false,
                    locked: false,
                };
                (
                    Patch::InsertObject {
                        index: self.scene.objects.len(),
                        object,
                    },
                    vec![Event::ObjectAdded { id }],
                )
            }
            Command::DuplicateObject { id } => {
                let mut copy = self.require(id)?.clone();
                copy.id = self.scene.allocate_id();
                copy.name = format!("{} copy", copy.name);
                copy.locked = false;
                let new_id = copy.id;
                (
                    Patch::InsertObject {
                        index: self.scene.objects.len(),
                        object: copy,
                    },
                    vec![Event::ObjectAdded { id: new_id }],
                )
            }
            Command::RemoveObject { id } => {
                self.require(id)?;
                (
                    Patch::RemoveObject { id },
                    vec![Event::ObjectRemoved { id }],
                )
            }
            Command::SetTransform { id, transform } => {
                self.require_unlocked(id)?;
                (
                    Patch::SetTransform { id, transform },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::RenameObject { id, name } => {
                self.require(id)?;
                (
                    Patch::SetName { id, name },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::SetHidden { id, hidden } => {
                self.require(id)?;
                (
                    Patch::SetHidden { id, hidden },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::SetLocked { id, locked } => {
                self.require(id)?;
                (
                    Patch::SetLocked { id, locked },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::SetKind { id, kind } => {
                self.require_unlocked(id)?;
                let kind = follow_palette(self.scene.get(id).map(|o| &o.kind), kind);
                (
                    Patch::SetKind { id, kind },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::Paint { id, strokes } => {
                self.require_unlocked(id)?;
                // Trimmed here rather than at the renderer, so what the
                // document holds is what the rasterizer will draw and the two
                // can never disagree about a stroke the file happened to
                // contain.
                (
                    Patch::SetPaint {
                        id,
                        strokes: sanitize_strokes(&strokes),
                    },
                    vec![Event::ObjectChanged { id }],
                )
            }
            Command::SetSky { sky } => (Patch::SetSky { sky }, vec![Event::SkyChanged]),
        })
    }

    fn require(&self, id: ObjectId) -> Result<&Object, CommandError> {
        self.scene.get(id).ok_or(CommandError::NoSuchObject(id))
    }

    fn require_unlocked(&self, id: ObjectId) -> Result<&Object, CommandError> {
        let o = self.require(id)?;
        if o.locked {
            return Err(CommandError::Locked(id));
        }
        Ok(o)
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    use crate::{ErosionFilter, NoiseParams, ObjectKind, TerrainSource, Transform};

    fn terrain(material: &str, lines: Option<[f32; 2]>) -> ObjectKind {
        let mut e = ErosionFilter::default();
        let [lo, hi] = lines.unwrap_or_else(|| crate::material_bands(material));
        e.treeline = lo;
        e.snowline = hi;
        ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 256,
            height_scale: 0.55,
            material: material.into(),
            strata: None,
            erosion: Some(e),
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        }
    }

    fn doc_with(kind: ObjectKind) -> (Document, ObjectId) {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind,
            transform: Transform::default(),
        })
        .unwrap();
        let id = doc.scene.objects[0].id;
        (doc, id)
    }

    fn lines_of(doc: &Document) -> [f32; 2] {
        let ObjectKind::Terrain {
            erosion: Some(e), ..
        } = &doc.scene.objects[0].kind
        else {
            unreachable!()
        };
        [e.treeline, e.snowline]
    }

    /// Changing the palette moves the erosion regions to where the new palette
    /// changes colour. Without this, picking `desert` in the Material panel
    /// left the regions banded at verdant's two lines — so the region you were
    /// tuning was not the region you could see, which is the one thing the
    /// regions are for.
    #[test]
    fn the_regions_follow_the_palette() {
        let (mut doc, id) = doc_with(terrain("verdant", None));
        doc.dispatch(Command::SetKind {
            id,
            kind: terrain("desert", Some(crate::material_bands("verdant"))),
        })
        .unwrap();
        assert_eq!(lines_of(&doc), crate::material_bands("desert"));
    }

    /// …but not over the top of someone who moved them. Lines away from the
    /// old palette's were set on purpose, and a palette click is not a reason
    /// to throw that away.
    #[test]
    fn hand_set_lines_are_left_alone() {
        let hand = [0.2f32, 0.9];
        let (mut doc, id) = doc_with(terrain("verdant", Some(hand)));
        doc.dispatch(Command::SetKind {
            id,
            kind: terrain("arctic", Some(hand)),
        })
        .unwrap();
        assert_eq!(
            lines_of(&doc),
            hand,
            "a palette click overwrote hand-set lines"
        );
    }

    /// And it is ordinary history — the follow is part of the same command, so
    /// one undo takes both the palette and the lines back.
    #[test]
    fn following_the_palette_is_one_undo() {
        let (mut doc, id) = doc_with(terrain("verdant", None));
        doc.dispatch(Command::SetKind {
            id,
            kind: terrain("volcanic", Some(crate::material_bands("verdant"))),
        })
        .unwrap();
        assert_eq!(lines_of(&doc), crate::material_bands("volcanic"));
        doc.undo().expect("undoable");
        assert_eq!(lines_of(&doc), crate::material_bands("verdant"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::NoiseParams;
    use crate::TerrainSource;

    fn terrain_kind() -> ObjectKind {
        ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams::default()),
            size: 256,
            height_scale: 0.55,
            material: String::new(),
            strata: None,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        }
    }

    fn add(doc: &mut Document, name: &str, kind: ObjectKind) -> ObjectId {
        let events = doc
            .dispatch(Command::AddObject {
                name: name.into(),
                kind,
                transform: Transform::default(),
            })
            .unwrap();
        match events[0] {
            Event::ObjectAdded { id } => id,
            _ => unreachable!(),
        }
    }

    #[test]
    fn dispatch_undo_redo_round_trip() {
        let mut doc = Document::default();
        let empty = doc.scene.clone();

        let t = add(&mut doc, "terrain", terrain_kind());
        add(&mut doc, "water", ObjectKind::WaterPlane { level: 0.3 });
        doc.dispatch(Command::SetTransform {
            id: t,
            transform: Transform {
                translation: [1.0, 0.0, -2.0],
                ..Transform::default()
            },
        })
        .unwrap();
        doc.dispatch(Command::RemoveObject { id: t }).unwrap();
        let final_scene = doc.scene.clone();

        // Undo everything → byte-identical to the empty scene (minus id
        // counter, which deliberately never rewinds).
        while doc.undo().is_some() {}
        assert_eq!(doc.scene.objects, empty.objects);
        assert_eq!(doc.scene.sky, empty.sky);

        // Redo everything → identical to the final scene, ids preserved.
        while doc.redo().is_some() {}
        assert_eq!(doc.scene, final_scene);
    }

    #[test]
    fn new_command_clears_redo() {
        let mut doc = Document::default();
        add(&mut doc, "a", terrain_kind());
        doc.undo().unwrap();
        assert!(doc.can_redo());
        add(&mut doc, "b", terrain_kind());
        assert!(!doc.can_redo());
    }

    #[test]
    fn locked_objects_reject_edits_but_allow_unlock() {
        let mut doc = Document::default();
        let id = add(&mut doc, "rock", ObjectKind::Cube);
        doc.dispatch(Command::SetLocked { id, locked: true })
            .unwrap();
        let err = doc
            .dispatch(Command::SetTransform {
                id,
                transform: Transform::default(),
            })
            .unwrap_err();
        assert_eq!(err, CommandError::Locked(id));
        doc.dispatch(Command::SetLocked { id, locked: false })
            .unwrap();
        doc.dispatch(Command::SetTransform {
            id,
            transform: Transform::default(),
        })
        .unwrap();
    }

    #[test]
    fn duplicate_allocates_fresh_id_and_name() {
        let mut doc = Document::default();
        let id = add(&mut doc, "hill", terrain_kind());
        let events = doc.dispatch(Command::DuplicateObject { id }).unwrap();
        let Event::ObjectAdded { id: copy } = events[0] else {
            panic!()
        };
        assert_ne!(copy, id);
        assert_eq!(doc.scene.get(copy).unwrap().name, "hill copy");
    }

    /// A whole stroke is one thing to take back, and one thing on the stack.
    /// The count in the status bar has to be the number of undoable steps, not
    /// the number of times the pointer moved.
    #[test]
    fn a_paint_stroke_coalesces_to_one_undo() {
        use crate::paint::{Brush, PaintTarget, Stroke};
        let mut doc = Document::default();
        let id = add(
            &mut doc,
            "hill",
            ObjectKind::Terrain {
                source: crate::scene::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.55,
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
        );
        let start = doc.undo_depth();
        let mut stroke = Stroke::new(PaintTarget::Ground, Brush::default(), [0.2, 0.2]);
        for i in 0..20 {
            stroke.points.push([0.2 + i as f32 * 0.02, 0.2]);
            doc.set_paint(id, vec![stroke.clone()], i > 0).unwrap();
        }
        assert_eq!(
            doc.undo_depth(),
            start + 1,
            "a stroke should be one undo step and one entry"
        );
        let painted = match &doc.scene.get(id).unwrap().kind {
            ObjectKind::Terrain { paint, .. } => paint.clone(),
            _ => unreachable!(),
        };
        assert_eq!(painted.len(), 1);
        assert_eq!(painted[0].points.len(), 21);

        // And one undo returns to *before the stroke*, not to a point in it.
        doc.undo();
        match &doc.scene.get(id).unwrap().kind {
            ObjectKind::Terrain { paint, .. } => assert!(paint.is_empty(), "{paint:?}"),
            _ => unreachable!(),
        }
        // Redo puts the whole stroke back.
        doc.redo();
        match &doc.scene.get(id).unwrap().kind {
            ObjectKind::Terrain { paint, .. } => assert_eq!(paint[0].points.len(), 21),
            _ => unreachable!(),
        }
    }

    /// A second stroke is a second step — the coalescing must not swallow it.
    #[test]
    fn a_second_stroke_is_its_own_step() {
        use crate::paint::{Brush, PaintTarget, Stroke};
        let mut doc = Document::default();
        let id = add(
            &mut doc,
            "hill",
            ObjectKind::Terrain {
                source: crate::scene::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.55,
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
        );
        let dab = |u: f32| Stroke::new(PaintTarget::Ground, Brush::default(), [u, 0.5]);
        let start = doc.undo_depth();
        doc.set_paint(id, vec![dab(0.3)], false).unwrap();
        doc.set_paint(id, vec![dab(0.3), dab(0.7)], false).unwrap();
        assert_eq!(doc.undo_depth(), start + 2);
        doc.undo();
        match &doc.scene.get(id).unwrap().kind {
            ObjectKind::Terrain { paint, .. } => assert_eq!(paint.len(), 1),
            _ => unreachable!(),
        }
    }

    #[test]
    fn undo_depth_is_bounded() {
        let mut doc = Document::default();
        let id = add(&mut doc, "cube", ObjectKind::Cube);
        for i in 0..(MAX_UNDO * 2) {
            doc.dispatch(Command::SetHidden {
                id,
                hidden: i % 2 == 0,
            })
            .unwrap();
        }
        assert_eq!(doc.undo_depth(), MAX_UNDO);
    }

    #[test]
    fn transform_drag_coalesces_to_one_undo() {
        let mut doc = Document::default();
        let id = add(&mut doc, "cube", ObjectKind::Cube);
        let start = doc.undo_depth();

        // A drag: first move opens the gesture, the rest coalesce.
        for (i, x) in [0.1, 0.2, 0.3, 0.4].into_iter().enumerate() {
            doc.set_transform(
                id,
                Transform {
                    translation: [x, 0.0, 0.0],
                    ..Transform::default()
                },
                i > 0,
            )
            .unwrap();
        }
        assert_eq!(doc.undo_depth(), start + 1, "drag should be one undo step");
        assert_eq!(doc.scene.get(id).unwrap().transform.translation[0], 0.4);

        // One undo returns to the pre-drag transform, not an intermediate.
        doc.undo();
        assert_eq!(doc.scene.get(id).unwrap().transform.translation[0], 0.0);

        // A fresh gesture (coalesce=false) is its own step even on the same id.
        doc.redo();
        let depth = doc.undo_depth();
        doc.set_transform(
            id,
            Transform {
                translation: [1.0, 0.0, 0.0],
                ..Transform::default()
            },
            false,
        )
        .unwrap();
        assert_eq!(doc.undo_depth(), depth + 1);
    }

    #[test]
    fn set_transform_respects_lock() {
        let mut doc = Document::default();
        let id = add(&mut doc, "rock", ObjectKind::Cube);
        doc.dispatch(Command::SetLocked { id, locked: true })
            .unwrap();
        assert_eq!(
            doc.set_transform(id, Transform::default(), false)
                .unwrap_err(),
            CommandError::Locked(id)
        );
    }

    #[test]
    fn failed_commands_leave_no_trace() {
        let mut doc = Document::default();
        let before = doc.undo_depth();
        assert!(doc
            .dispatch(Command::RemoveObject { id: ObjectId(999) })
            .is_err());
        assert_eq!(doc.undo_depth(), before);
    }

    #[test]
    fn commands_and_events_have_stable_json() {
        // The wire format the M2 freeze is about: spot-check the tags.
        let cmd = Command::SetHidden {
            id: ObjectId(3),
            hidden: true,
        };
        let json = serde_json::to_string(&cmd).unwrap();
        assert_eq!(json, r#"{"cmd":"set_hidden","id":3,"hidden":true}"#);
        let back: Command = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cmd);

        let ev = Event::ObjectAdded { id: ObjectId(7) };
        assert_eq!(
            serde_json::to_string(&ev).unwrap(),
            r#"{"event":"object_added","id":7}"#
        );
    }

    /// FR-AST-4: an utterance is one action, so it is one undo. "mountains
    /// and a lake at dusk" lowers to three unrelated commands, and a user who
    /// dislikes the result presses undo once — not once per command, guessing
    /// how many the sentence turned into.
    #[test]
    fn a_group_undoes_and_redoes_as_one_step() {
        let mut doc = Document::default();
        let first = add(&mut doc, "sphere", ObjectKind::Sphere);
        let before = doc.scene.clone();

        doc.grouped(|d| {
            add(d, "terrain", terrain_kind());
            add(d, "water", ObjectKind::WaterPlane { level: 0.3 });
            d.set_sky(
                Sky {
                    preset: "dusk".into(),
                    ..Sky::default()
                },
                false,
            );
        });
        assert_eq!(doc.scene.objects.len(), 3);

        assert!(doc.undo().is_some());
        // Objects and sky, not the whole scene: `next_id` deliberately does
        // not rewind, so an id is never handed out twice.
        assert_eq!(
            doc.scene.objects, before.objects,
            "undo took back part of the group"
        );
        assert_eq!(doc.scene.sky, before.sky);

        assert!(doc.redo().is_some());
        assert_eq!(
            doc.scene.objects.len(),
            3,
            "redo restored part of the group"
        );
        assert_eq!(doc.scene.sky.preset, "dusk");

        // The command before the group is still its own step.
        doc.undo();
        doc.undo();
        assert!(doc.scene.objects.is_empty());
        assert!(doc.scene.get(first).is_none());
    }

    /// Groups nest, and only the outermost one counts — a lab that groups its
    /// own work must not become a separate undo step when a plan wraps it.
    #[test]
    fn nested_groups_stay_one_step() {
        let mut doc = Document::default();
        doc.grouped(|d| {
            add(d, "a", ObjectKind::Sphere);
            d.grouped(|d| {
                add(d, "b", ObjectKind::Cube);
                add(d, "c", ObjectKind::Cube);
            });
            add(d, "d", ObjectKind::Sphere);
        });
        assert_eq!(doc.scene.objects.len(), 4);
        doc.undo();
        assert!(doc.scene.objects.is_empty(), "the group split into steps");
    }

    /// A single command outside any group is unaffected, and two adjacent
    /// groups do not merge into each other.
    #[test]
    fn adjacent_groups_do_not_merge() {
        let mut doc = Document::default();
        doc.grouped(|d| {
            add(d, "a", ObjectKind::Sphere);
            add(d, "b", ObjectKind::Sphere);
        });
        doc.grouped(|d| {
            add(d, "c", ObjectKind::Cube);
            add(d, "d", ObjectKind::Cube);
        });
        assert_eq!(doc.scene.objects.len(), 4);
        doc.undo();
        assert_eq!(doc.scene.objects.len(), 2, "the two groups ran together");
        doc.undo();
        assert!(doc.scene.objects.is_empty());
    }

    /// A Terrain Lab slider is a gesture, and a gesture is one undo step. The
    /// sliders debounce at 150 ms, so a three-second drag used to leave twenty
    /// entries on the stack and undo went from "take that back" to "press this
    /// an unknown number of times".
    #[test]
    fn a_kind_drag_coalesces_to_one_undo() {
        let mut doc = Document::default();
        let id = add(&mut doc, "terrain", terrain_kind());
        let depth = doc.undo_depth();

        let at = |scale: f32| {
            let mut k = terrain_kind();
            if let ObjectKind::Terrain { height_scale, .. } = &mut k {
                *height_scale = scale;
            }
            k
        };
        doc.set_kind(id, at(0.6), false).unwrap();
        for step in 1..12 {
            doc.set_kind(id, at(0.6 + step as f32 * 0.02), true)
                .unwrap();
        }
        assert_eq!(doc.undo_depth(), depth + 1, "the drag left a step per tick");

        doc.undo();
        match &doc.scene.get(id).unwrap().kind {
            ObjectKind::Terrain { height_scale, .. } => assert_eq!(*height_scale, 0.55),
            _ => unreachable!(),
        }
    }
}
