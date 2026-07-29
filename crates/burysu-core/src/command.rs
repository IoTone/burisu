//! The command/event API — the contract every client speaks (FSD §6.3):
//! the debug UI now, the Svelte shell at M4, and the Muse DSL at M-AI all
//! mutate the document exclusively through [`Document::dispatch`]. The
//! shapes here are the schema M2 freezes; extend by adding variants, never
//! by changing existing ones (serde tags are the wire format).
//!
//! Undo/redo is patch-based: applying a [`Patch`] returns its exact inverse,
//! so undo→redo round-trips preserve object identity and scene bytes.

use serde::{Deserialize, Serialize};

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
    SetSky { sky: Sky },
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
            Patch::SetSky { sky } => {
                let prev = std::mem::replace(&mut scene.sky, sky);
                Patch::SetSky { sky: prev }
            }
        }
    }
}

/// A scene plus its undo/redo history. All mutation goes through
/// [`Document::dispatch`]; `undo`/`redo` replay captured inverses.
#[derive(Default)]
pub struct Document {
    pub scene: Scene,
    undo_stack: Vec<Patch>,
    redo_stack: Vec<Patch>,
}

impl Document {
    pub fn new(scene: Scene) -> Self {
        Self {
            scene,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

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
        self.undo_stack.push(inverse);
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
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
            && matches!(self.undo_stack.last(), Some(Patch::SetTransform { id: prev, .. }) if *prev == id);
        if coalescing {
            // Keep the existing inverse (the pre-gesture transform); just move.
            self.scene.get_mut(id).unwrap().transform = transform;
            self.redo_stack.clear();
            Ok(vec![Event::ObjectChanged { id }])
        } else {
            self.dispatch(Command::SetTransform { id, transform })
        }
    }

    /// Set the sky, coalescing with the previous sky edit during a gesture
    /// (a Sky Lab slider drag or dome drag) so it's one undo step. Pass
    /// `coalesce = false` to open a fresh step (preset clicks, first move).
    pub fn set_sky(&mut self, sky: Sky, coalesce: bool) -> Vec<Event> {
        let coalescing = coalesce && matches!(self.undo_stack.last(), Some(Patch::SetSky { .. }));
        if coalescing {
            self.scene.sky = sky;
            self.redo_stack.clear();
            vec![Event::SkyChanged]
        } else {
            self.dispatch(Command::SetSky { sky })
                .expect("SetSky is infallible")
        }
    }

    /// Undo the most recent command. `SceneReplaced` — undo crosses
    /// arbitrary state, so clients re-mirror wholesale.
    pub fn undo(&mut self) -> Option<Vec<Event>> {
        let patch = self.undo_stack.pop()?;
        let inverse = patch.apply(&mut self.scene);
        self.redo_stack.push(inverse);
        Some(vec![Event::SceneReplaced])
    }

    /// Re-apply the most recently undone command.
    pub fn redo(&mut self) -> Option<Vec<Event>> {
        let patch = self.redo_stack.pop()?;
        let inverse = patch.apply(&mut self.scene);
        self.undo_stack.push(inverse);
        Some(vec![Event::SceneReplaced])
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
                (
                    Patch::SetKind { id, kind },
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
            erosion: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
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
}
