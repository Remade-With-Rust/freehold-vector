//! Freehold's names in saved files (Tim, 2026-11-07 and 2026-11-08): the build writes the new names
//! and still reads the old ones. A file takes the new name only when a person saves it; nothing on
//! disk is converted.
//!
//! The old names are spelled in pieces (`concat!`), so the brand layer that renamed them in the code
//! can't rename them here too: each test fails if its read-old rule does nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_engine::Session;

const OLD_EXT: &str = concat!("vector", "craft");
/// Saves are pretty-printed JSON: `"format": "<name>"`.
const NEW_FORMAT: &str = "\"format\": \"freehold-vector\"";
const OLD_FORMAT: &str = concat!("\"format\": \"", "vector", "craft\"");
const OLD_GENERATOR: &str = concat!("Vector", "Craft 0.22.0");
const OLD_DISPLAY: &str = concat!("Vector", "Craft");
const OLD_SVG_NS: &str = concat!("urn:", "vector", "craft:editing");
const OLD_SVG_PREFIX: &str = concat!("vector", "craft:document");
const OLD_SVG_XMLNS: &str = concat!("xmlns:", "vector", "craft=");
const OLD_PDF_FILE: &str = concat!("vector", "craft-editing.", "vector", "craft");
const OLD_EPS_BEGIN: &str = concat!("%", "Vector", "Craft_BeginData: ");
const OLD_EPS_END: &str = concat!("%", "Vector", "Craft_EndData");

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("freehold-vector-names-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ps(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A session with one document holding a rectangle and an ellipse.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 150, "y": 40, "width": 80, "height": 80})).unwrap();
    s
}

/// The number of objects in the active document's first layer, a stand-in for "the same document".
fn objects(s: &Session) -> usize {
    let doc = &s.doc().unwrap().doc;
    serde_json::to_value(doc).unwrap().to_string().matches("\"kind\"").count()
}

fn serialize(s: &mut Session, p: Value) -> Vec<u8> {
    let r = s.execute("document.serialize", &p).unwrap();
    match (r["dataBase64"].as_str(), r["text"].as_str()) {
        (Some(b), _) => vectorcraft_format::base64_decode(b).unwrap(),
        (None, Some(t)) => t.as_bytes().to_vec(),
        _ => panic!("no bytes: {r}"),
    }
}

fn open(path: &Path) -> (Session, Value) {
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": ps(path)})).unwrap();
    (s, r)
}

/// A new document saves as `.free-vector`, its `format` Freehold Vector's, with no upstream name in it.
#[test]
fn a_saved_document_carries_only_freehold_names() {
    let dir = folder("fresh");
    let mut s = session();
    let path = dir.join("fresh.free-vector");
    s.execute("document.save", &json!({"path": ps(&path), "compress": false})).unwrap();
    let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
    assert!(text.contains(NEW_FORMAT), "{}", &text[..200.min(text.len())]);
    assert!(text.contains("Freehold Vector 0."), "the generator names Freehold Vector");
    assert!(!text.contains(OLD_FORMAT) && !text.contains(OLD_DISPLAY), "an upstream name in a fresh save");
    assert_eq!(vectorcraft_format::EXTENSION, "free-vector");
    // An untitled document's Save suggests the new extension.
    let mut u = session();
    let r = u.execute("document.save", &json!({})).unwrap();
    assert!(r["name"].as_str().is_some_and(|n| n.ends_with(".free-vector")), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file the old app saved (its extension and `format` name) opens; Save doesn't write over
/// it (it opened as converted, so Save asks and suggests `.free-vector`); saved again, it carries only
/// the new names.
#[test]
fn an_old_file_opens_and_is_saved_under_the_new_name() {
    let dir = folder("old");
    let mut s = session();
    let n = objects(&s);
    let fresh = dir.join("made.free-vector");
    s.execute("document.save", &json!({"path": ps(&fresh), "compress": false})).unwrap();
    let text = String::from_utf8(std::fs::read(&fresh).unwrap()).unwrap();
    let old_text = text.replacen(NEW_FORMAT, OLD_FORMAT, 1).replacen("Freehold Vector 0.", &OLD_GENERATOR[..OLD_GENERATOR.len() - 4], 1);
    assert!(old_text.contains(OLD_FORMAT));
    let old = dir.join(format!("drawing.{OLD_EXT}"));
    std::fs::write(&old, &old_text).unwrap();
    let (mut o, r) = open(&old);
    assert_eq!(objects(&o), n, "the old file opened with its art: {r}");
    // Save without a name doesn't touch the old file; it suggests the new name.
    let r = o.execute("document.save", &json!({})).unwrap();
    assert!(r["name"].as_str().is_some_and(|n| n == "drawing.free-vector"), "{r}");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), old_text, "the old file is untouched");
    let again = dir.join("drawing.free-vector");
    o.execute("document.save", &json!({"path": ps(&again), "compress": false})).unwrap();
    let saved = String::from_utf8_lossy(&std::fs::read(&again).unwrap()).into_owned();
    assert!(saved.contains(NEW_FORMAT) && !saved.contains(OLD_FORMAT) && !saved.contains(OLD_DISPLAY));
    // Its extension is a native document extension (File › Open, links, Batch).
    assert!(vectorcraft_format::is_native_ext(OLD_EXT) && vectorcraft_format::is_native_ext("free-vector"));
    // A compressed old file is recognised by its first bytes too.
    assert!(vectorcraft_format::sniff(old_text.as_bytes()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The old app's own generator still tells its Twist angles apart.
#[test]
fn the_twist_check_reads_vectorcrafts_generator_and_freeholds() {
    assert!(vectorcraft_doc::twist::written_clockwise(Some(concat!("Vector", "Craft 0.21.0"))));
    assert!(!vectorcraft_doc::twist::written_clockwise(Some(concat!("Vector", "Craft 0.20.0"))));
    assert!(vectorcraft_doc::twist::written_clockwise(Some(&format!("Freehold Vector {}", env!("CARGO_PKG_VERSION")))));
}

/// An SVG saved with Preserve Editing carries the document under Freehold's namespace; one the old app
/// saved (its namespace and prefix) still reopens editable.
#[test]
fn preserve_editing_svg_is_written_new_and_read_old() {
    let dir = folder("svg");
    let mut s = session();
    let n = objects(&s);
    let svg = String::from_utf8(serialize(&mut s, json!({"format": "svg", "preserveEditing": true}))).unwrap();
    assert!(svg.contains("urn:freehold-vector:editing") && svg.contains("<freehold-vector:document"), "no editing data");
    assert!(!svg.contains(OLD_SVG_NS) && !svg.contains(OLD_SVG_PREFIX));
    let old_svg = svg.replace("urn:freehold-vector:editing", OLD_SVG_NS).replace("freehold-vector:document", OLD_SVG_PREFIX).replace("xmlns:freehold-vector=", OLD_SVG_XMLNS);
    let old = dir.join("old.svg");
    std::fs::write(&old, &old_svg).unwrap();
    let (o, r) = open(&old);
    assert_eq!(r["restored"], json!(true), "the old app's Preserve Editing SVG must reopen editable: {r}");
    assert_eq!(objects(&o), n);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PDF saved with Preserve Editing attaches the document under Freehold's name; one the old app saved
/// (the attachment's old name) still reopens editable.
#[test]
fn preserve_editing_pdf_is_written_new_and_read_old() {
    let dir = folder("pdf");
    let mut s = session();
    let n = objects(&s);
    let pdf = serialize(&mut s, json!({"format": "pdf", "preserveEditing": true, "compress": false}));
    let new_name = b"(freehold-vector-editing.free-vector)";
    let at: Vec<usize> = pdf.windows(new_name.len()).enumerate().filter(|(_, w)| w == new_name).map(|(i, _)| i).collect();
    assert!(!at.is_empty(), "the attachment is named freehold-vector-editing.free-vector");
    assert!(!pdf.windows(OLD_PDF_FILE.len()).any(|w| w == OLD_PDF_FILE.as_bytes()));
    // The old name is shorter: written in the same place, padded with spaces after the string, every
    // offset stays.
    let mut old_pdf = pdf.clone();
    let old_name = format!("({OLD_PDF_FILE})");
    for i in at {
        let mut with = old_name.clone().into_bytes();
        with.resize(new_name.len(), b' ');
        old_pdf[i..i + new_name.len()].copy_from_slice(&with);
    }
    let old = dir.join("old.pdf");
    std::fs::write(&old, &old_pdf).unwrap();
    let (o, r) = open(&old);
    assert_eq!(r["restored"], json!(true), "the old app's Preserve Editing PDF must reopen editable: {r}");
    assert_eq!(objects(&o), n);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An EPS carries its native document between Freehold's markers; the old app's markers are still read.
#[test]
fn eps_data_markers_are_written_new_and_read_old() {
    let dir = folder("eps");
    let mut s = session();
    let n = objects(&s);
    let eps = String::from_utf8(serialize(&mut s, json!({"format": "eps", "previewFormat": "none"}))).unwrap();
    assert!(eps.contains("%FreeholdVector_BeginData: native") && eps.contains("%FreeholdVector_EndData"), "no native data");
    assert!(!eps.contains(OLD_EPS_BEGIN) && !eps.contains(OLD_DISPLAY));
    let old_eps = eps.replace("%FreeholdVector_BeginData: ", OLD_EPS_BEGIN).replace("%FreeholdVector_EndData", OLD_EPS_END);
    assert!(vectorcraft_eps::has_native(old_eps.as_bytes()), "an old EPS's native document is found");
    let old = dir.join("old.eps");
    std::fs::write(&old, &old_eps).unwrap();
    let (o, r) = open(&old);
    assert_eq!(r["restored"], json!(true), "the old app's EPS must reopen editable: {r}");
    assert_eq!(objects(&o), n);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each preset kind's file is named, and says, Freehold's kind name; the old app's still imports, and a
/// file of another kind still doesn't.
#[test]
fn preset_files_are_written_new_and_read_old() {
    use vectorcraft_engine::cmd;
    for (import, exts, new, old) in [
        ("pdf.preset.import", cmd::pdfcmds::PRESET_EXTS, "free-vector-pdf-presets", concat!("vc", "pdfpresets")),
        ("flattener.presets.import", cmd::flatten::PRESET_EXTS, "free-vector-flattener", concat!("vc", "flattener")),
        ("print.presets.import", cmd::printpresets::PRESET_EXTS, "free-vector-print-presets", concat!("vc", "printpresets")),
        ("perspective.presets.import", cmd::perspgrid::PRESET_EXTS, "free-vector-perspective", concat!("vc", "perspective")),
        ("document.exportPresets.import", cmd::fileio::SCREEN_EXPORT_PRESET_EXTS, "free-vector-export-presets", concat!("vc", "exportpresets")),
    ] {
        assert_eq!(exts.first().copied(), Some(new), "{import}: the extension a save suggests");
        assert!(exts.contains(&old), "{import}: the old app's files are listed in Open");
        let mut s = session();
        for (format, ok) in [(new, true), (old, true), ("other", false)] {
            let r = s.execute(import, &json!({"data": format!("{{\"format\":\"{format}\",\"presets\":[]}}")}));
            assert_eq!(r.is_ok(), ok, "{import} of a `{format}` file: {r:?}");
        }
    }
    assert_eq!(cmd::compositefonts::EXTS, &["free-vector-composite", concat!("vc", "composite")]);
    assert_eq!(cmd::library::LIBRARY_EXTS, &["free-vector-library", concat!("vc", "library")]);
}

/// A library the old app wrote (its `format` name) still imports; a file of another kind doesn't.
#[test]
fn library_files_are_read_old() {
    let mut s = session();
    for (format, ok) in [("free-vector-library", true), (concat!("vc", "library"), true), ("free-vector-swatches", false)] {
        let r = s.execute("library.import", &json!({"data": format!("{{\"format\":\"{format}\",\"name\":\"L\"}}")}));
        assert_eq!(r.is_ok(), ok, "library.import of a `{format}` file: {r:?}");
    }
}

/// Swatch and graphic style libraries: written new, read old.
#[test]
fn swatch_and_style_libraries_are_written_new_and_read_old() {
    let lib = vectorcraft_color::palette_io::read("{\"format\":\"free-vector-swatches\",\"version\":1,\"name\":\"x\",\"swatches\":[]}", "x");
    assert!(lib.is_ok(), "{lib:?}");
    let old = format!("{{\"format\":\"{}\",\"version\":1,\"name\":\"x\",\"swatches\":[]}}", concat!("vc", "swatches"));
    assert!(vectorcraft_color::palette_io::read(&old, "x").is_ok(), "the old app's swatch library must still read");
    assert!(vectorcraft_color::palette_io::sniff(&old));
    // The old format name, given as a library format, names the same format.
    let id = |s: &str| vectorcraft_color::palette_io::PaletteFormat::parse(s).map(|f| f.id());
    assert_eq!(id(concat!("vc", "swatches")), Some("free-vector-swatches"));
    let styles = vectorcraft_doc::style_libs::write(&vectorcraft_doc::style_libs::StyleLibrary::default());
    assert!(styles.contains("\"free-vector-styles\""), "{styles}");
    let old_styles = styles.replace("\"free-vector-styles\"", concat!("\"vc", "styles\""));
    assert!(vectorcraft_doc::style_libs::read(&old_styles, "x").is_ok(), "the old app's style library must still read");
    assert!(vectorcraft_doc::style_libs::sniff(&old_styles));
}

/// MCP's resources and the built-in CMYK profile's old name.
#[test]
fn the_old_cmyk_profile_name_still_names_the_built_in_profile() {
    assert_eq!(vectorcraft_color::cms::canonical_name(concat!("Vector", "Craft Generic CMYK (SWOP-like)")), vectorcraft_color::cms::GENERIC_CMYK);
    assert!(vectorcraft_color::cms::GENERIC_CMYK.starts_with("Freehold Vector"));
}
