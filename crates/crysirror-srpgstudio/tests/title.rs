//! Title/menu frames: the scene the port enters at start-up, the draw calls its
//! scripts make, and the one `host.submit` per frame (task 06.10).
//!
//! The synthetic side (stages below) drives the port's own frame driver through
//! hand-written script units and a hand-built data section; the gated side reads
//! one retail copy only through `SRPG_CENSUS_GAME` and never writes or copies
//! anything under it. Every fixture byte here is built from the grammar the port
//! documents, not from game data.

use std::ffi::OsString;

/// The stage-A skeleton: the four frozen names compile before their bodies
/// exist, so the leaf's verification names are fixed while the implementation
/// lands in stages.
#[test]
fn srpg_title_real_copy_commits_title_frame() {
    let _ = std::env::var_os(OsString::from("SRPG_CENSUS_GAME").as_os_str());
    panic!("06.10 stage C: the retail copy's title frame is not driven yet");
}

#[test]
fn srpg_title_scene_draws_after_enter_and_move() {
    panic!("06.10 stage B: the scene frame driver is not wired yet");
}

#[test]
fn srpg_title_unanswered_member_fails_with_name() {
    panic!("06.10 stage D: the negative anchor is not written yet");
}

#[test]
fn srpg_title_reboot_reaches_same_frame() {
    panic!("06.10 stage C: the reboot frame comparison is not written yet");
}
