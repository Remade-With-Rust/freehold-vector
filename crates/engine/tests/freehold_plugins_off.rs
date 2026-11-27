//! FH-21 (Tim, 2026-11-11): Freehold Vector starts with plug-ins off until a person turns them on in
//! Preferences. With the setting off, a document using an installed plug-in's live effect neither
//! loads nor runs the plug-in, draws as it does when the plug-in is missing, and the person is told
//! plug-ins are off; turned on, the same plug-in loads and its effect runs.
//!
//! A test binary of its own, and one test: the setting and the installed plug-ins are process-wide.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::{effect, hosting, registry, wat as tpl};

const ID: &str = "test.freehold.offeffect";

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// A new launch with the plug-in store `dir` attached (what the app does at start).
fn launch(dir: &std::path::Path) -> Session {
    for p in registry::list() {
        registry::remove(p.id());
    }
    let mut s = Session::new();
    s.attach_plugin_store(dir.to_path_buf());
    s
}

/// The document's first artboard as PNG bytes: drawing it runs its live effects.
fn render(s: &mut Session) -> Vec<u8> {
    let r = run(s, "document.export", json!({"format": "png"}));
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().expect("png data")).unwrap()
}

#[test]
fn plug_ins_stay_off_until_the_person_turns_them_on() {
    let dir = std::env::temp_dir().join(format!("freehold-vector-plugins-off-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = dir.join("Plug-ins");
    std::fs::create_dir_all(&store).unwrap();
    let choice = dir.join("plug-ins-allowed.txt");

    // The choice file: only the word `on` turns plug-ins on, and the saved choice holds at a start.
    hosting::start_with_plugins_off();
    hosting::remember_choice_in(choice.clone());
    assert!(!hosting::allowed(), "no choice saved: off");
    std::fs::write(&choice, "yes").unwrap();
    hosting::remember_choice_in(choice.clone());
    assert!(!hosting::allowed(), "anything but `on`: off");

    // Earlier, with plug-ins on, a person installed a live effect and used it on a rectangle.
    hosting::turn_on_for_this_run();
    let mut s = launch(&store);
    let module = wat::parse_str(tpl::returning(&tpl::manifest(ID, "effect", "{}"), r#"{"objects":[]}"#)).unwrap();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)}));
    run(&mut s, "file.new", json!({"width": 200, "height": 120}));
    let rect = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 120, "height": 60}));
    let id = rect.get("id").cloned().or_else(|| rect["ids"].get(0).cloned()).expect("the rectangle's id");
    run(&mut s, "effect.apply", json!({"ids": [id], "effect": effect::effect_id(ID), "params": {}}));
    let doc = dir.join("uses-a-plugin.free-vector");
    run(&mut s, "document.save", json!({"path": doc.to_string_lossy(), "compress": false}));
    assert!(std::fs::read_to_string(&doc).unwrap().contains(&effect::effect_id(ID)), "the document names the plug-in's effect");

    // The same plug-in, missing: how upstream draws an effect whose plug-in isn't installed.
    for p in registry::list() {
        registry::remove(p.id());
    }
    let mut missing = Session::new();
    run(&mut missing, "document.open", json!({"path": doc.to_string_lossy()}));
    let drawn_missing = render(&mut missing);

    // A new start of Freehold Vector: plug-ins off. The installed plug-in doesn't load, the document
    // opens, its effect doesn't run and draws as for a missing plug-in, and the person is told why.
    hosting::start_with_plugins_off();
    hosting::remember_choice_in(choice.clone());
    let (loaded, ran) = (hosting::modules_loaded(), hosting::effects_run());
    let mut off = launch(&store);
    run(&mut off, "document.open", json!({"path": doc.to_string_lossy()}));
    let drawn_off = render(&mut off);
    assert_eq!(hosting::modules_loaded(), loaded, "a plug-in loaded while plug-ins are off");
    assert_eq!(hosting::effects_run(), ran, "a plug-in's effect ran while plug-ins are off");
    assert!(registry::get(ID).is_none() && effect::installed(&effect::effect_id(ID)).is_none());
    assert_eq!(drawn_off, drawn_missing, "drawn as upstream draws an effect whose plug-in is missing");
    let refused = off.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap_err().to_string();
    assert!(refused.contains("Plug-ins are off") && refused.contains("Preferences"), "the person is told: {refused}");
    assert_eq!(run(&mut off, "plugin.list", json!({}))["pluginsAllowed"], json!(false), "the plug-in list says they are off");
    assert!(std::fs::read_to_string(&doc).unwrap().contains(&effect::effect_id(ID)), "the file keeps the effect");

    // The person turns plug-ins on in Preferences: saved, and the installed plug-in loads and runs now.
    hosting::choose(true).unwrap();
    assert_eq!(std::fs::read_to_string(&choice).unwrap().trim(), "on");
    vectorcraft_engine::cmd::plugin::load_prefs_folder(&mut off);
    assert!(hosting::modules_loaded() > loaded, "turned on, the installed plug-in loads");
    assert!(registry::get(ID).is_some() && effect::installed(&effect::effect_id(ID)).is_some());
    render(&mut off);
    assert!(hosting::effects_run() > ran, "turned on, the document's plug-in effect runs");
    assert_eq!(run(&mut off, "plugin.list", json!({}))["pluginsAllowed"], json!(true));

    // And the choice holds at the next start.
    hosting::start_with_plugins_off();
    hosting::remember_choice_in(choice.clone());
    assert!(hosting::allowed(), "the saved choice holds at the next start");

    for p in registry::list() {
        registry::remove(p.id());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
