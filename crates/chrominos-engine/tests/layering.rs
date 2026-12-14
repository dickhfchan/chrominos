//! Architecture fitness function: enforces the crate layering rules in
//! `docs/architecture/ARCHITECTURE.md` §3. A crate may depend only on
//! crates in a strictly lower layer, so the dependency graph stays acyclic
//! and the pipeline stays one-directional.

use std::collections::BTreeMap;
use std::path::Path;

/// Layer of each workspace crate (higher may depend on lower).
const LAYERS: &[(&str, u8)] = &[
    ("chrominos-dom", 0),
    ("chrominos-css", 0),
    ("chrominos-text", 0),
    ("chrominos-net", 0),
    ("chrominos-html", 1),
    ("chrominos-style", 1),
    ("chrominos-gfx", 1),
    ("chrominos-layout", 2),
    ("chrominos-ui", 2),
    ("chrominos-media", 2),
    ("chrominos-gpu", 2),
    ("chrominos-webgl", 2),
        ("chrominos-webgpu", 2),
    ("chrominos-js", 3),
    ("chrominos-paint", 3),
    ("chrominos-engine", 4),
    ("chrominos-devtools", 5),
    ("chrominos-shell", 6),
    ("chrominos-compare", 6),
];

fn internal_deps(manifest: &str) -> Vec<String> {
    let mut deps = Vec::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            // Normal dependencies only; dev-dependencies may cross layers.
            in_deps = line == "[dependencies]";
            continue;
        }
        if in_deps
            && let Some(name) = line.split(['.', ' ', '=']).next()
            && name.starts_with("chrominos-")
        {
            deps.push(name.to_owned());
        }
    }
    deps
}

#[test]
fn crates_only_depend_on_lower_layers() {
    let layers: BTreeMap<&str, u8> = LAYERS.iter().copied().collect();
    let crates_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut violations = Vec::new();
    let mut edges = 0;
    for entry in std::fs::read_dir(&crates_dir).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) else { continue };
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let Some(&own) = layers.get(name.as_str()) else {
            violations.push(format!("{name} has no layer assigned in LAYERS"));
            continue;
        };
        for dep in internal_deps(&manifest) {
            edges += 1;
            match layers.get(dep.as_str()) {
                Some(&l) if l < own => {}
                Some(&l) => violations.push(format!("{name} (layer {own}) -> {dep} (layer {l})")),
                None => violations.push(format!("{name} -> unknown crate {dep}")),
            }
        }
    }
    assert!(edges > 20, "parsed only {edges} internal edges; manifest parsing is broken");
    assert!(violations.is_empty(), "layering violations:\n{}", violations.join("\n"));
}
