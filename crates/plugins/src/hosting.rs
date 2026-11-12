//! Freehold: plug-ins stay off until a person turns them on (FH-21; Tim, 2026-11-11).
//!
//! A plug-in is a program a person installed, and a document can name a plug-in's live effect. So a
//! Freehold program calls [`start_with_plugins_off`] first thing; from then on no module loads
//! ([`crate::Plugin::load`] asks, through [`crate::safe_mode::check`]), none runs, and a live effect
//! draws as it does when its plug-in is missing, keeping its settings in the file. The person turns
//! plug-ins on in Edit › Preferences › Plug-ins & Scratch Disks; the command line has
//! `--allow-plugins`.
//!
//! The choice lives in a file of its own beside the preferences, not in them: a command
//! (`prefs.set`, an action set, an agent) can change preferences, and only the person at the
//! Preferences window writes this file ([`choose`]). The library's own default is on, so a program
//! that doesn't call [`start_with_plugins_off`] (the tests) behaves as upstream does.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static OFF: AtomicBool = AtomicBool::new(false);
static LOADED: AtomicUsize = AtomicUsize::new(0);
static RAN: AtomicUsize = AtomicUsize::new(0);
static CHOICE_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What [`choose`] writes for on. Anything else in the file, or no file, means off.
const ON: &str = "on";

/// What a person is told while plug-ins are off.
pub const OFF_NOTE: &str = "Plug-ins are off: turn them on in Edit › Preferences › Plug-ins & Scratch Disks";

/// Off for this process until a person says otherwise. The first line of a Freehold `main`.
pub fn start_with_plugins_off() {
    OFF.store(true, Ordering::SeqCst);
}

/// On for this run only, as the command line's `--allow-plugins` says. Nothing is saved.
pub fn turn_on_for_this_run() {
    OFF.store(false, Ordering::SeqCst);
}

/// Where the person's choice is kept: applies what it says, and [`choose`] saves there from now on.
pub fn remember_choice_in(path: PathBuf) {
    let on = read_choice(&path);
    OFF.store(!on, Ordering::SeqCst);
    *CHOICE_FILE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path);
}

fn read_choice(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| text.trim() == ON)
}

/// May a plug-in load or run now?
pub fn allowed() -> bool {
    !OFF.load(Ordering::SeqCst)
}

/// The error a load or run gets while plug-ins are off.
pub fn off_error() -> crate::Error {
    crate::Error::Io(OFF_NOTE.into())
}

/// A person's choice, from Preferences. Takes effect at once for loads and runs; a module already
/// loaded stays in memory, unused, until the program ends. An error means the choice holds for this
/// run but wasn't saved.
pub fn choose(on: bool) -> std::io::Result<()> {
    OFF.store(!on, Ordering::SeqCst);
    let file = CHOICE_FILE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match file {
        Some(path) => std::fs::write(path, if on { "on\n" } else { "off\n" }),
        None => Ok(()),
    }
}

/// A module got past the gate to be loaded. For the tests that prove none did.
pub fn note_loaded() {
    LOADED.fetch_add(1, Ordering::SeqCst);
}

/// A live effect got past the gate to be run. For the tests that prove none did.
pub fn note_ran() {
    RAN.fetch_add(1, Ordering::SeqCst);
}

/// How many modules this process has let load.
pub fn modules_loaded() -> usize {
    LOADED.load(Ordering::SeqCst)
}

/// How many live-effect runs this process has let start.
pub fn effects_run() -> usize {
    RAN.load(Ordering::SeqCst)
}

// Tested in crates/engine/tests/freehold_plugins_off.rs, a test binary of its own: the setting is for
// the whole process, and the other plug-in tests would see it.
