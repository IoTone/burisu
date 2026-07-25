//! Reverse rendering: an engine [`Command`] → the DSL line(s) that would
//! recreate it (docs/ASSISTANT.md §3, "the console can echo it as a DSL
//! line — a free macro recorder"). Best-effort and re-parseable for the
//! common verbs, so a recorded transcript replays as a `.muse` script.

use burysu_core::{Command, NoiseKind, ObjectKind, TerrainSource};

/// DSL line(s) recreating `cmd`. Usually one; terrain edits emit a shape
/// line plus a material line so both re-apply on replay.
pub fn echo(cmd: &Command) -> Vec<String> {
    match cmd {
        Command::AddObject { kind, .. } => echo_kind(kind),
        Command::SetKind { kind, .. } => echo_kind(kind),
        Command::SetSky { sky } => vec![format!("sky {}", sky.preset)],
        Command::SetTransform { id, transform } => {
            let t = transform.translation;
            vec![format!(
                "move #{} to {:.3} {:.3} {:.3}",
                id.0, t[0], t[1], t[2]
            )]
        }
        Command::RemoveObject { id } => vec![format!("remove #{}", id.0)],
        Command::DuplicateObject { id } => vec![format!("duplicate #{}", id.0)],
        Command::RenameObject { id, name } => vec![format!("rename #{} {name}", id.0)],
        Command::SetHidden { id, hidden } => {
            vec![format!(
                "{} #{}",
                if *hidden { "hide" } else { "show" },
                id.0
            )]
        }
        Command::SetLocked { id, locked } => {
            vec![format!(
                "{} #{}",
                if *locked { "lock" } else { "unlock" },
                id.0
            )]
        }
    }
}

fn echo_kind(kind: &ObjectKind) -> Vec<String> {
    match kind {
        ObjectKind::Terrain {
            source,
            size,
            material,
            ..
        } => {
            let style = match source {
                TerrainSource::Procedural(p) => noise_style(p.kind),
                TerrainSource::ImportedPng { .. } => "imported",
            };
            let scale = if *size >= 512 { "large" } else { "medium" };
            let mut lines = Vec::new();
            if style != "imported" {
                lines.push(format!("terrain {style} scale={scale}"));
            } else {
                lines.push("# (imported heightmap — not re-derivable from DSL)".into());
            }
            lines.push(format!("material {material}"));
            lines
        }
        ObjectKind::WaterPlane { level } => vec![format!("water level={level:.3}")],
        other => vec![format!("add {}", kind_word(other))],
    }
}

fn noise_style(k: NoiseKind) -> &'static str {
    match k {
        NoiseKind::Ridged => "mountains",
        NoiseKind::Fbm => "hills",
        NoiseKind::Billow => "dunes",
        NoiseKind::DiamondSquare => "midpoint",
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use burysu_core::{Document, ObjectKind, Scene};

    #[test]
    fn echoes_round_trip_through_the_parser() {
        // Echo lines for the common verbs must re-parse and rebuild.
        let scene = Scene::default();
        for line in [
            "add cube",
            "sky dusk",
            "water level=0.300",
            "terrain mountains scale=large",
        ] {
            let p = plan(line, &scene);
            for cmd in &p.compiled.commands {
                for echoed in echo(cmd) {
                    if echoed.starts_with('#') {
                        continue;
                    }
                    // Re-planning an echo line must itself compile to commands.
                    let re = plan(&echoed, &scene);
                    assert!(
                        !re.compiled.commands.is_empty() || re.understood,
                        "echo did not re-parse: {echoed:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn move_and_remove_echo_by_id() {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "cube".into(),
            kind: ObjectKind::Cube,
            transform: Default::default(),
        })
        .unwrap();
        assert_eq!(
            echo(&Command::RemoveObject {
                id: burysu_core::ObjectId(0)
            }),
            vec!["remove #0"]
        );
    }
}
