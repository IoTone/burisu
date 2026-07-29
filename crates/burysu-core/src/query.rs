//! The read side of the FSD §6.3 contract: JSON-serializable queries with
//! typed results. Same freeze rules as `Command` — extend by adding
//! variants, never by reshaping existing ones.

use serde::{Deserialize, Serialize};

use crate::command::Document;
use crate::pick::{pick_scene, PickHit, Ray, TerrainPick};
use crate::scene::{Object, ObjectId};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum Query {
    /// World-space ray pick (clients build the ray from their camera;
    /// see `OrbitCamera::screen_ray` in burysu-gpu).
    Pick {
        origin: [f32; 3],
        dir: [f32; 3],
    },
    ObjectProperties {
        id: ObjectId,
    },
    Stats,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum QueryResult {
    Pick {
        hit: Option<PickHit>,
    },
    ObjectProperties {
        /// Boxed: an `Object` carries the whole terrain stack, which is an
        /// order of magnitude larger than any other answer, so an unboxed
        /// variant would make every query result that size.
        object: Box<Option<Object>>,
    },
    Stats {
        objects: usize,
        undo_depth: usize,
        can_redo: bool,
    },
}

impl Document {
    /// Answer a query. `terrain` supplies the CPU heightfield mirror for
    /// terrain picking (see [`TerrainPick`]); pass `None` if unavailable —
    /// picks then skip terrain.
    pub fn query(&self, query: &Query, terrain: Option<&TerrainPick>) -> QueryResult {
        match query {
            Query::Pick { origin, dir } => QueryResult::Pick {
                hit: pick_scene(
                    &self.scene,
                    &Ray {
                        origin: *origin,
                        dir: *dir,
                    },
                    terrain,
                ),
            },
            Query::ObjectProperties { id } => QueryResult::ObjectProperties {
                object: Box::new(self.scene.get(*id).cloned()),
            },
            Query::Stats => QueryResult::Stats {
                objects: self.scene.objects.len(),
                undo_depth: self.undo_depth(),
                can_redo: self.can_redo(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::scene::{ObjectKind, Transform};

    #[test]
    fn query_wire_format_and_pick() {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "ball".into(),
            kind: ObjectKind::Sphere,
            transform: Transform::default(),
        })
        .unwrap();

        let q: Query =
            serde_json::from_str(r#"{"query":"pick","origin":[0,0,-2],"dir":[0,0,1]}"#).unwrap();
        let r = doc.query(&q, None);
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.starts_with(r#"{"result":"pick","hit":{"#), "{json}");

        let r = doc.query(&Query::Stats, None);
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"result":"stats","objects":1,"undo_depth":1,"can_redo":false}"#
        );
    }
}
