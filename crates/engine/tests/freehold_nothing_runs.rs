//! FH-21, nothing in a file runs on open (Freehold). Vector links no script engine (its ECMAScript
//! crate is a test-only dependency, and File › Scripts only checks a script without running it); a
//! document can name a plug-in's live effect but never carries the plug-in; plug-ins are WebAssembly a
//! person installs into Freehold Vector's own folder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::json;
use vectorcraft_engine::Session;

/// The `[dependencies]` part of a manifest (before its dev-dependencies and target sections).
fn normal_dependencies(manifest: &str) -> String {
    let start = manifest.find("[dependencies]").map_or(manifest.len(), |i| i);
    let rest = &manifest[start..];
    let end = rest[1..].find("\n[").map_or(rest.len(), |i| i + 1);
    rest[..end].to_string()
}

#[test]
fn no_script_engine_is_linked_into_the_programs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for manifest in ["crates/engine/Cargo.toml", "apps/vectorcraft/Cargo.toml", "apps/vectorcraft-cli/Cargo.toml", "crates/ui-egui/Cargo.toml", "crates/mcp/Cargo.toml"] {
        let text = std::fs::read_to_string(root.join(manifest)).unwrap();
        let deps = normal_dependencies(&text);
        for engine in ["vectorcraft-js", "boa_engine", "rhai", "mlua", "rquickjs", "v8", "deno_core", "pyo3"] {
            assert!(!deps.contains(&format!("{engine} =")) && !deps.contains(&format!("{engine}.")), "{manifest} links {engine}");
        }
    }
}

/// An SVG with a script element and event handlers, and a document whose object names a plug-in's live
/// effect: opening either installs nothing and runs nothing. A plug-in runs only once a person
/// installs it, and then the same effect finds it.
#[test]
fn opening_files_installs_and_runs_no_plug_in() {
    let dir = std::env::temp_dir().join(format!("freehold-vector-nothing-runs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("ran.txt");
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><script>fetch("file:///{m}")</script><rect x="10" y="10" width="50" height="50" onclick="alert(1)" onload="alert(2)"/></svg>"#,
        m = marker.display()
    );
    std::fs::write(dir.join("scripted.svg"), &svg).unwrap();
    let mut s = Session::new();
    let before = vectorcraft_plugins::registry::list().len();
    s.execute("document.open", &json!({"path": dir.join("scripted.svg").to_string_lossy()})).unwrap();
    assert!(!marker.exists(), "the SVG's script ran");
    // A document naming a plug-in's effect that isn't installed: it opens, nothing installs.
    let id = "test.freehold.effect";
    let effect = vectorcraft_plugins::effect::effect_id(id);
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
    let path = dir.join("names-a-plugin.free-vector");
    s.execute("document.save", &json!({"path": path.to_string_lossy(), "compress": false})).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    // The live effect as a document stores it, on the rectangle's appearance.
    let with_effect = text.replacen("\"appearance\": {", &format!("\"appearance\": {{\"effects\":[{{\"id\":\"{effect}\",\"params\":{{}}}}],"), 1);
    assert_ne!(with_effect, text, "the rectangle carries the plug-in's effect");
    std::fs::write(&path, &with_effect).unwrap();
    let mut o = Session::new();
    o.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(vectorcraft_plugins::registry::list().len(), before, "opening a file installed a plug-in");
    assert!(vectorcraft_plugins::effect::installed(&effect).is_none(), "the effect found a plug-in nobody installed");
    // Installed by a person (plugin.install), the same effect finds it.
    let module = wat::parse_str(vectorcraft_plugins::wat::returning(&vectorcraft_plugins::wat::manifest(id, "effect", "{}"), r#"{"objects":[]}"#)).unwrap();
    o.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    assert!(vectorcraft_plugins::effect::installed(&effect).is_some(), "an installed plug-in is found by the effect that names it");
    vectorcraft_plugins::registry::remove(id);
    let _ = std::fs::remove_dir_all(&dir);
}
