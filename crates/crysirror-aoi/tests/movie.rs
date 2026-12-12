//! `0xe1` `_CTaskMoviePlay@16` through the shared media service.
//!
//! Every byte here is synthetic: one VFS holding one BOX8 container with a
//! script that calls `0xe1`, plus fixture movie bytes in the host double's
//! asset namespace. No game data enters the repository, and the host double
//! never decodes a picture: it scripts the `MediaPhase` the shared runtime
//! reports, so these tests pin what the adapter asks the service for and what
//! it does with each phase.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::RecordingHost;
use crysirror_aoi::archive::{Mount, mount_archives};
use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC};
use crysirror_aoi::native::MOVIE_MEDIA_ID;
use crysirror_aoi::recording::MEDIA_SURFACE_BASE;
use crysirror_aoi::vm::Machine;
use crysirror_core::service::{InputFrame, MediaPhase, MediaRequest, buttons};
use crysirror_core::state::{ClientId, Command, Visual};
use crysirror_core::vm::VmYield;

const CLIENT: ClientId = ClientId(1);

const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

/// A fresh press of `bits`: both the down word and the trigger edge.
fn pressed(bits: u64) -> InputFrame {
    InputFrame {
        buttons_down: bits,
        buttons_pressed: bits,
        pointer_x: 0,
        pointer_y: 0,
    }
}

/// A held key with no new edge.
fn held(bits: u64) -> InputFrame {
    InputFrame {
        buttons_down: bits,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    }
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// An `AOIEV8` payload: header + code section + NUL-separated heap.
fn script_body(code: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SCRIPT_MAGIC);
    put_u32(&mut out, code.len() as u32);
    put_u32(&mut out, strings.len() as u32);
    out.extend_from_slice(code);
    for text in strings {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    out
}

/// One BOX8 container holding one `AOIEV8` entry (bodies XOR `0x5F`).
fn box_body(entry: &str, code: &[u8], strings: &[&str]) -> Vec<u8> {
    let script: Vec<u8> = script_body(code, strings)
        .iter()
        .map(|byte| byte ^ BOX8_XOR_KEY)
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut out, 1);
    out.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..entry.len()].copy_from_slice(entry.as_bytes());
    out.extend_from_slice(&name);
    put_u32(&mut out, 40);
    put_u32(&mut out, script.len() as u32);
    out.extend_from_slice(&script);
    out
}

/// One VFS (`VF`, version `0x0101`, stride 32) holding the given entries.
fn vfs_body(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"VF");
    put_u16(&mut out, 0x0101);
    put_u16(&mut out, entries.len() as u16);
    put_u16(&mut out, 32);
    put_u32(&mut out, 16 + 32 * entries.len() as u32);
    put_u32(&mut out, 0);
    let mut offset = 16 + 32 * entries.len() as u32;
    for (name, body) in entries {
        assert!(name.len() < 19, "the 19-byte VFS row holds {name}");
        let mut row = [0u8; 19];
        row[..name.len()].copy_from_slice(name.as_bytes());
        out.extend_from_slice(&row);
        put_u32(&mut out, offset);
        put_u32(&mut out, body.len() as u32);
        put_u32(&mut out, body.len() as u32);
        out.push(0);
        offset += body.len() as u32;
    }
    out.truncate(16 + 32 * entries.len());
    for (_, body) in entries {
        out.extend_from_slice(body);
    }
    let len = out.len() as u32;
    out[12..16].copy_from_slice(&len.to_le_bytes());
    out
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crysirror-aoi-movie-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

/// A mounted fixture whose `t.box/t0.txt` is
/// `0xe1 <text 0>`, `0x06`, `0x01`.
///
/// `0xe1` consumes its string operand and yields the frame; `0x06` is the
/// wait-flag reset and `0x01` advances, so a resumed script reaches its end
/// two units later.
fn mount_movie(tag: &str, name: &str) -> (Mount, PathBuf) {
    let code = [0xe1u8, 0x04, 0x00, 0x00, 0x06, 0x01];
    let dir = fixture_dir(tag);
    let entries = vec![("t.box", box_body("t0.txt", &code, &[name]))];
    fs::write(dir.join("test.vfs"), vfs_body(&entries)).expect("write fixture archive");
    let mount = mount_archives(&dir, CLIENT).expect("mount the fixture");
    (mount, dir)
}

fn machine(mount: &Mount) -> Machine {
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    Machine::load(script).expect("load the fixture script")
}

/// The movie surface path the shared runtime publishes for `id`.
fn movie_surface(id: u32) -> String {
    format!("__surface/{}", MEDIA_SURFACE_BASE + id)
}

/// The cutscene node the first step published.
fn assert_cutscene_node(commands: &[Command]) {
    let (id, node) = match commands.first() {
        Some(Command::PutVisual { id, node }) => (*id, node),
        other => panic!("the first command is not the cutscene node: {other:?}"),
    };
    assert_eq!(id, 1, "the cutscene takes the first free scene id");
    assert_eq!(node.z, i32::MAX, "the cutscene covers every other visual");
    let Visual::Sprite(sprite) = &node.visual else {
        panic!("the cutscene is not a sprite: {:?}", node.visual);
    };
    assert_eq!(sprite.asset.relative(), movie_surface(MOVIE_MEDIA_ID));
    assert_eq!(
        (sprite.bounds.x, sprite.bounds.y),
        (0, 0),
        "the cutscene is not offset"
    );
    assert_eq!(
        (sprite.bounds.width, sprite.bounds.height),
        (crysirror_aoi::OFFICE_WIDTH, crysirror_aoi::OFFICE_HEIGHT),
        "the cutscene fills the 640x480 canvas"
    );
}

/// The movie opens the staged `.ogv` companion, not the Indeo 5 `.avi` the
/// script names, and publishes exactly one full-screen cutscene node.
#[test]
fn test_movie_opens_the_ogv_companion_and_publishes_the_cutscene() {
    let (mount, dir) = mount_movie("companion", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[
        ("dragon.ogv", b"OggS staged companion"),
        ("dragon.avi", b"RIFF Indeo 5 raw"),
    ]);

    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("0xe1 opens the staged companion");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::WaitForInput);
    assert_eq!(
        host.opened_assets(),
        ["dragon.ogv"],
        "only the companion was opened; the raw AVI stays unread"
    );
    assert_eq!(
        host.media_source(MOVIE_MEDIA_ID),
        Some(b"OggS staged companion".as_slice())
    );
    let options = host
        .media_options(MOVIE_MEDIA_ID)
        .expect("media_reader recorded its options");
    assert!(!options.looping, "a cutscene plays once");
    assert!(options.audio, "the companion carries its own audio track");
    assert_cutscene_node(host.commands());
    assert_eq!(host.commands().len(), 1, "one node per cutscene");
    let movie = machine.movie().expect("the movie task is running");
    assert_eq!(movie.name(), "dragon.avi");
    assert_eq!(movie.entry(), "dragon.ogv");
    assert_eq!(movie.visual(), 1);
    assert_eq!(machine.pc(), 4, "0xe1 consumed its operand");
    assert_eq!(machine.unit(), 1, "the script task waits on the movie");
}

/// A movie still loading keeps the frame and the script waits.
#[test]
fn test_movie_loading_keeps_the_frame_without_republishing() {
    let (mount, dir) = mount_movie("loading", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    assert_eq!(
        host.media_phase(MOVIE_MEDIA_ID),
        Some(MediaPhase::Loading)
    );
    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("a loading movie keeps the frame");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::WaitForInput);
    assert_eq!(host.commands().len(), 1, "the node is published once");
    assert_eq!(machine.pc(), 4, "the script did not advance");
    assert_eq!(machine.unit(), 1);
    assert!(machine.movie().is_some());
}

/// Published pictures are observed, and only the first one owns a command.
#[test]
fn test_movie_frame_poll_observes_the_published_picture() {
    let (mount, dir) = mount_movie("frames", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    host.publish_media_frame(MOVIE_MEDIA_ID);
    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("a playing movie keeps the frame");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::WaitForInput);
    let movie = machine.movie().expect("the movie task is running");
    assert_eq!(movie.frames(), 1, "media_info's published count is recorded");
    assert_eq!(movie.revision(), 1, "media_frame's revision is recorded");
    assert_eq!(host.commands().len(), 1, "a new picture does not republish");
}

/// `Ended` removes the cutscene and resumes the script on the same frame.
#[test]
fn test_movie_ended_removes_the_cutscene_and_resumes_the_script() {
    let (mount, dir) = mount_movie("ended", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    host.publish_media_frame(MOVIE_MEDIA_ID);
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("a playing movie keeps the frame");
    host.set_media_phase(MOVIE_MEDIA_ID, MediaPhase::Ended);
    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the ended movie resumes the script");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::Halted, "the script ran to its end");
    assert!(machine.halted());
    assert_eq!(machine.pc(), 6);
    assert_eq!(machine.unit(), 3, "0xe1, 0x06 and 0x01 ran");
    assert!(machine.movie().is_none(), "the movie task is gone");
    assert_eq!(
        host.commands().len(),
        2,
        "the cutscene node is published and removed"
    );
    assert!(matches!(
        host.commands().last(),
        Some(Command::RemoveVisual { id }) if *id == 1
    ));
    assert!(!host.media_open(MOVIE_MEDIA_ID), "the media resource is closed");
    assert!(matches!(
        host.media_requests().last(),
        Some(MediaRequest::Remove { id }) if *id == MOVIE_MEDIA_ID
    ));
}

/// `Stopped` is a completed movie too.
#[test]
fn test_movie_stopped_removes_the_cutscene() {
    let (mount, dir) = mount_movie("stopped", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    host.set_media_phase(MOVIE_MEDIA_ID, MediaPhase::Stopped);
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("a stopped movie resumes the script");
    fs::remove_dir_all(&dir).ok();

    assert!(machine.movie().is_none());
    assert!(!host.media_open(MOVIE_MEDIA_ID));
    assert!(matches!(
        host.commands().last(),
        Some(Command::RemoveVisual { id }) if *id == 1
    ));
}

/// Confirm, cancel, click and the held key all end the cutscene.
#[test]
fn test_movie_skip_words_end_the_cutscene() {
    for (tag, input) in [
        ("skip-enter", pressed(buttons::ENTER)),
        ("skip-escape", pressed(buttons::ESCAPE)),
        ("skip-click", pressed(buttons::MOUSE_LEFT)),
        ("skip-hold-ctrl", held(buttons::CTRL)),
    ] {
        let (mount, dir) = mount_movie(tag, "dragon.avi");
        let mut machine = machine(&mount);
        let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

        machine
            .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
            .expect("the movie starts");
        assert!(machine.movie().is_some(), "{tag}: the movie is running");
        let outcome = machine
            .step(&mut host, input, 8, &mount, CLIENT)
            .unwrap_or_else(|error| panic!("{tag}: the skip resumed the script: {error:#}"));
        fs::remove_dir_all(&dir).ok();

        assert_eq!(outcome, VmYield::Halted, "{tag}: the script ran to its end");
        assert!(machine.movie().is_none(), "{tag}: the movie task is gone");
        assert!(
            !host.media_open(MOVIE_MEDIA_ID),
            "{tag}: the media resource is closed"
        );
        assert!(
            matches!(host.commands().last(), Some(Command::RemoveVisual { id }) if *id == 1),
            "{tag}: the cutscene node is removed"
        );
    }
}

/// A decoder failure ends the run with a name instead of pretending the
/// cutscene finished.
#[test]
fn test_movie_decoder_failure_fails_by_name_and_cleans_up() {
    let (mount, dir) = mount_movie("failed", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    host.set_media_phase(MOVIE_MEDIA_ID, MediaPhase::Failed);
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("a failed decoder must not resume the script");
    fs::remove_dir_all(&dir).ok();

    let text = format!("{error:#}");
    assert!(text.contains("movie 'dragon.avi' (dragon.ogv)"), "{text}");
    assert!(text.contains("shared media decoder"), "{text}");
    assert!(text.contains("Indeo 5"), "{text}");
    assert!(text.contains("transcode_aoi_iv50_movies"), "{text}");
    assert!(machine.movie().is_none(), "the failed task is dropped");
    assert!(
        !host.media_open(MOVIE_MEDIA_ID),
        "the decoder is released even on failure"
    );
    assert!(
        matches!(host.commands().last(), Some(Command::RemoveVisual { id }) if *id == 1),
        "the dead node leaves the scene"
    );
    assert_eq!(machine.unit(), 1, "the script did not advance past 0xe1");
}

/// A movie the game does not ship fails by name, and the error names both
/// spellings it tried plus the packaging step that stages one.
#[test]
fn test_movie_missing_asset_fails_by_name() {
    let (mount, dir) = mount_movie("missing", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new();

    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("a missing movie must not advance");
    fs::remove_dir_all(&dir).ok();

    let text = format!("{error:#}");
    assert!(
        text.contains("movie 'dragon.avi' is not in the game's asset root"),
        "{text}"
    );
    assert!(text.contains("dragon.ogv, dragon.avi"), "{text}");
    assert!(text.contains("transcode_aoi_iv50_movies"), "{text}");
    assert!(machine.movie().is_none());
    assert!(host.commands().is_empty(), "no node was published");
    assert_eq!(host.opened_assets(), ["dragon.ogv", "dragon.avi"]);
    assert_eq!(machine.unit(), 0, "0xe1 did not advance");
}

/// Without a staged companion the operand's own spelling still opens, so a
/// Cinepak AVI or a directly named Ogg is not refused.
#[test]
fn test_movie_falls_back_to_the_requested_name() {
    let (mount, dir) = mount_movie("fallback", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.avi", b"RIFF cvid synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the requested name is the second candidate");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(host.opened_assets(), ["dragon.ogv", "dragon.avi"]);
    assert_eq!(
        host.media_source(MOVIE_MEDIA_ID),
        Some(b"RIFF cvid synthetic".as_slice())
    );
    assert_eq!(machine.movie().expect("a movie is running").entry(), "dragon.avi");
}

/// An extension-less name tries the three known extensions, companion first.
#[test]
fn test_movie_extensionless_name_tries_the_known_extensions() {
    let (mount, dir) = mount_movie("extensionless", "dragon");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the extension-less name resolves its companion");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(host.opened_assets(), ["dragon.ogv"]);
    assert_eq!(machine.movie().expect("a movie is running").entry(), "dragon.ogv");
}

/// The movie task is session state, not script state: a script snapshot does
/// not carry it and a restore does not fabricate or drop it.
#[test]
fn test_movie_survives_a_script_snapshot_round_trip() {
    let (mount, dir) = mount_movie("snapshot", "dragon.avi");
    let mut machine = machine(&mount);
    let mut host = RecordingHost::new().with_assets(&[("dragon.ogv", b"OggS synthetic")]);

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the movie starts");
    let snapshot = machine.snapshot();
    assert!(!snapshot.is_empty());
    machine
        .restore(&snapshot)
        .expect("a snapshot taken while the movie runs restores");
    assert!(machine.movie().is_some(), "the session movie is still running");
    host.set_media_phase(MOVIE_MEDIA_ID, MediaPhase::Ended);
    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the restored script resumes when the movie ends");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::Halted);
    assert!(machine.movie().is_none());
    assert!(matches!(
        host.commands().last(),
        Some(Command::RemoveVisual { id }) if *id == 1
    ));
}
