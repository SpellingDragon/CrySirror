//! The `AOIEV8` machine over synthetic scripts.
//!
//! Every byte is built here: the fixture is one VFS holding one BOX8 container
//! with the script plus one IPH image, so a draw syscall reaches the shared
//! `aoi/iph` decoder without any game data entering the repository.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::RecordingHost;
use crysirror_aoi::archive::{Mount, Script, mount_archives};
use crysirror_aoi::census::SCRIPT_MAGIC;
use crysirror_aoi::ui::Ground;
use crysirror_aoi::vm::{Area, Machine};
use crysirror_core::service::InputFrame;
use crysirror_core::state::{ClientId, Command, Visual};
use crysirror_core::vm::VmYield;

const CLIENT: ClientId = ClientId(1);
const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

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

/// Minimal uncompressed IPH: `RIFF` + `IPH\0`, the `bmp ` marker at `0x38`,
/// width/height at `0x40`, 16-bit Bgr555 rows from `0x58`.
fn iph_body(width: u16, height: u16, pixels: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; 0x58];
    out[..4].copy_from_slice(b"RIFF");
    out[8..12].copy_from_slice(b"IPH\0");
    out[0x38..0x3c].copy_from_slice(b"bmp ");
    out[0x40..0x42].copy_from_slice(&width.to_le_bytes());
    out[0x42..0x44].copy_from_slice(&height.to_le_bytes());
    out[0x50..0x52].copy_from_slice(&16u16.to_le_bytes());
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

/// One BOX8 container holding one `AOIEV8` entry.
fn box_body(entry: &str, code: &[u8], strings: &[&str]) -> Vec<u8> {
    // BOX8 stores entry bodies XOR-`0x5F`; `archive::BoxArchive::open` undoes it.
    let script: Vec<u8> = script_body(code, strings)
        .iter()
        .map(|byte| byte ^ crysirror_aoi::census::BOX8_XOR_KEY)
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
    let dir = std::env::temp_dir().join(format!("crysirror-aoi-vm-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

fn draw_script() -> Vec<u8> {
    // `0x52 <text 0> <imm 4> <imm 5> <imm 8>`, twice, then `0x07 <imm 100>`,
    // then `0x06`. Written out so the operand layout stays readable.
    let mut code = vec![0x05];
    for z in [8u32, 9] {
        code.push(0x52);
        code.extend_from_slice(&[0x04, 0x00, 0x00]); // text 0
        code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]); // x
        code.extend_from_slice(&[0x10, 0x05, 0x00, 0x00, 0x00]); // y
        code.push(0x10);
        code.extend_from_slice(&z.to_le_bytes());
    }
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    code.push(0x06);
    code
}

fn mount(tag: &str) -> (Mount, PathBuf) {
    mount_with(tag, &draw_script(), &["pic.iph"])
}

/// One VFS holding `code` as `t.box/t0.txt` plus the `pic.iph` image.
fn mount_with(tag: &str, code: &[u8], strings: &[&str]) -> (Mount, PathBuf) {
    let dir = fixture_dir(tag);
    let mut entries: Vec<(&str, Vec<u8>)> =
        vec![("t.box", box_body("t0.txt", code, strings))];
    let image = iph_body(2, 2, &[0x7c00, 0x03e0, 0x001f, 0x7fff]);
    entries.push(("pic.iph", image));
    fs::write(dir.join("test.vfs"), vfs_body(&entries)).expect("write fixture archive");
    let mount = mount_archives(&dir, CLIENT).expect("mount the fixture");
    (mount, dir)
}

fn synthetic(code: &[u8], strings: &[&str]) -> Script {
    Script::parse("synthetic", &script_body(code, strings)).expect("parse the synthetic script")
}

/// `0x40 <imm track>` and, when `stop`, `0x41`, then the wait that ends the
/// frame. Both handlers are one value/dispatch each (`0x40428f`/`0x4042be`).
fn bgm_script(track: u32, stop: bool) -> Vec<u8> {
    let mut code = vec![0x05, 0x40, 0x10];
    code.extend_from_slice(&track.to_le_bytes());
    if stop {
        code.push(0x41);
    }
    code.extend_from_slice(&[0x07, 0x10, 0x05, 0x00, 0x00, 0x00]);
    code
}

/// One VFS holding the script plus the named `bgm%02d.ogg` entries.
fn mount_audio(tag: &str, code: &[u8], tracks: &[u32]) -> (Mount, PathBuf) {
    let dir = fixture_dir(tag);
    let mut entries: Vec<(String, Vec<u8>)> =
        vec![("t.box".to_string(), box_body("t0.txt", code, &[]))];
    for track in tracks {
        entries.push((format!("bgm{track:02}.ogg"), b"OggS synthetic".to_vec()));
    }
    let borrowed: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(name, body)| (name.as_str(), body.clone()))
        .collect();
    fs::write(dir.join("test.vfs"), vfs_body(&borrowed)).expect("write fixture archive");
    let mount = mount_archives(&dir, CLIENT).expect("mount the fixture");
    (mount, dir)
}

/// `0x40` resolves the track to `bgm%02d.ogg` (`Dragon.exe` `0x46e08`) and
/// plays it on the BGM channel 0, looping, at the session BGM level.
#[test]
fn test_bgm_track_plays_looping_on_channel_zero() {
    let (mount, dir) = mount_audio("bgm-play", &bgm_script(2, false), &[2]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    machine.set_bgm_level(5);

    let outcome = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("0x40 resolves the synthetic track");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::WaitForInput);
    assert_eq!(machine.bgm_track(), Some(2));
    assert_eq!(machine.bgm_level(), 5);
    let voice = host
        .commands()
        .iter()
        .find_map(|command| match command {
            Command::PlayAudio { channel, voice } => Some((*channel, voice)),
            _ => None,
        })
        .expect("0x40 submits PlayAudio");
    assert_eq!(voice.0, 0, "BGM is the shared channel 0");
    assert!(voice.1.looping, "a BGM track loops");
    assert_eq!(voice.1.gain_milli, 333, "5 of 0xf is 333 milli");
    assert_eq!(
        crysirror_aoi::media::bgm_entry(2),
        "bgm02.ogg",
        "the track number is the file stem"
    );
    assert!(
        voice.1.asset.relative().ends_with("bgm02.ogg"),
        "asset {} carries the entry",
        voice.1.asset.relative()
    );
}

/// `0x41` stops the BGM channel and clears the current track.
#[test]
fn test_bgm_stop_clears_the_track() {
    let (mount, dir) = mount_audio("bgm-stop", &bgm_script(3, true), &[3]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();

    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("0x40 then 0x41 run");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(machine.bgm_track(), None, "0x41 stores 0xffffffff");
    let stops = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::StopAudio { channel: 0 }))
        .count();
    assert_eq!(stops, 1, "one StopAudio on channel 0: {:?}", host.commands());
}

/// A copy that carries no such track fails by name instead of playing silently.
#[test]
fn test_bgm_track_missing_from_the_mount_fails_by_name() {
    let (mount, dir) = mount("bgm-missing");
    let mut machine = Machine::load(synthetic(&bgm_script(2, false), &[])).expect("load");
    let mut host = RecordingHost::new();

    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("bgm02.ogg is not in the fixture");
    fs::remove_dir_all(&dir).ok();

    let text = format!("{error:#}");
    assert!(
        text.contains("BGM track 2") && text.contains("bgm02.ogg"),
        "the failure names the track and its entry: {text}"
    );
    assert_eq!(machine.bgm_track(), None, "nothing started");
}

/// `0x4228af`: the staged `0x44450` block replaces the live session block, and
/// anything else is refused before the ground work block is touched.
#[test]
fn test_restore_ground_accepts_only_a_ground_block() {
    let mut machine = Machine::load(synthetic(&[0x06], &[])).expect("load");
    let block = Ground::default()
        .to_block()
        .expect("serialise the default ground block");

    let mut expected = Ground::default();
    expected.game_start_loaded();
    machine
        .restore_ground(&block)
        .expect("0x4228af accepts a 0x44450 block");
    assert_eq!(
        machine.ground().to_block().expect("reserialise"),
        expected.to_block().expect("serialise expected ground block"),
        "the session block round-trips through the native load with game_start_loaded set"
    );

    let error = machine
        .restore_ground(&block[..16])
        .expect_err("16 bytes are not a ground block");
    assert!(
        format!("{error:#}").contains("0x44450"),
        "the failure names the block length: {error:#}"
    );
}

#[test]
fn test_machine_reaches_first_wait_from_synthetic_script() {
    let (mount, dir) = mount("wait");
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();

    let outcome = machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect("the synthetic script runs to its wait");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "0x07 installs `_CTaskWait@16(v,0x1403,0x2000,2)` instead of a clock deadline"
    );
    assert_eq!(
        machine.wait().map(|wait| wait.frames),
        Some(100),
        "the wait carries the script's 100-frame budget"
    );
    assert_eq!(machine.draws().len(), 2, "two 0x52 draws ran");
    let visuals = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::PutVisual { .. }))
        .count();
    assert_eq!(
        visuals,
        2,
        "each draw reaches the host: {:?}",
        host.commands()
    );
    let first = &machine.draws()[0];
    assert_eq!(first.asset, "pic.iph");
    assert_eq!((first.width, first.height), (2, 2));
    assert!(first.colours >= 2, "decoded surface is blank: {first:?}");

    // `v` frames are consumed without input, then the script runs on. The
    // installing frame is one step; the predicate completes on the 101st.
    let mut frames = 0;
    loop {
        frames += 1;
        assert!(frames <= 200, "the wait budget never expired");
        let yielded = machine
            .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
            .expect("the wait predicate consumes the frame");
        if yielded == VmYield::Halted {
            break;
        }
        assert_eq!(yielded, VmYield::WaitForInput, "frame {frames}");
    }
    assert_eq!(
        frames, 101,
        "100 budget frames plus the frame that completes it"
    );
    eprintln!(
        "aoi vm: reached the first wait after {} units, {} draws at pc {:#06x}, \
         {} frames to expire",
        machine.unit(),
        machine.draws().len(),
        machine.pc(),
        frames
    );
}

/// `0x40454e` evaluates two numeric operands and passes 0 where `0x52`
/// passes the string-table pointer: `0x53` deletes the sprite the slot holds
/// and runs `_AgsTerritoryChangeEffect`, without inventing a second node.
#[test]
fn test_opcode_53_clears_the_slot_and_runs_the_transition() {
    let mut code = vec![0x05];
    // `0x52 <text 0 "pic.iph"> <imm 4> <imm 5> <imm 12>`.
    code.push(0x52);
    code.extend_from_slice(&[0x04, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x05, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    // `0x53 <imm 4> <imm 12>`: the slot that draw filled.
    code.push(0x53);
    code.extend_from_slice(&[0x10, 0x04, 0x00, 0x00, 0x00]);
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    // `0x53 <absent> <absent>`: native defaults slot -1 and effect 0xa.
    code.extend_from_slice(&[0x53, 0x01, 0x01]);
    let (mount, dir) = mount_with("sprite-slot", &code, &["pic.iph"]);
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let outcome = machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect("the 0x53 forms run to the end");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::Halted, "0x53 advances like any decoded opcode");
    assert_eq!(
        machine.draws().len(),
        1,
        "only 0x52 creates a sprite"
    );
    assert_eq!(
        machine.sprite_visual(4),
        None,
        "0x53 deletes the slot's node"
    );
    assert!(
        machine.unmapped().is_empty(),
        "0x52/0x53 are handled; nothing stays open: {:?}",
        machine.unmapped()
    );
    let removed = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::RemoveVisual { .. }))
        .count();
    assert_eq!(removed, 1, "one delete for the one filled slot");
    let effect = machine.territory_effect().expect("the last 0x53 ran");
    assert_eq!(
        (effect.id, effect.family, effect.digit),
        (10, 1, 0),
        "absent operands take the native -1 / 0xa defaults"
    );
    assert!(
        !effect.modelled(),
        "family 1 has no decoded raster row; the id is carried, not invented"
    );
}

/// A string reference is not a legal `0x53` operand: `0x40454e` accepts only
/// tags `0x10`/`0x01`, so the adapter refuses by name instead of reading a
/// garbage slot.
#[test]
fn test_opcode_53_refuses_a_string_operand_by_name() {
    let mut code = vec![0x05, 0x53, 0x04, 0x00, 0x00];
    code.extend_from_slice(&[0x10, 0x0c, 0x00, 0x00, 0x00]);
    let (mount, dir) = mount_with("sprite-slot-bad", &code, &["pic.iph"]);
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("a string reference is not a sprite slot");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("0x53"), "{text}");
    assert!(text.contains("pc 0x0001"), "{text}");
    assert!(text.contains("Text(0)"), "{text}");
    assert!(text.contains("the sprite slot needs a number"), "{text}");
}

#[test]
fn test_unknown_opcode_fails_with_pc() {
    // `0x09` is one of the map entries 0x405476 leaves undefined.
    let script = synthetic(&[0x09], &[]);
    let (mount, dir) = mount("unknown");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("an undefined opcode must not be skipped");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("0x09"), "{text}");
    assert!(text.contains("pc 0x0000"), "{text}");
    assert!(text.contains("undefined"), "{text}");
}

#[test]
fn test_machine_restore_resumes_at_same_pc() {
    let (mount, dir) = mount("restore");
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script.clone()).expect("load");
    let mut host = RecordingHost::new();
    // One instruction: the leading `0x05`, so the snapshot is mid-script.
    let budget = machine
        .step(&mut host, NO_INPUT, 1, &mount, CLIENT)
        .expect("one instruction");
    assert_eq!(budget, VmYield::BudgetExhausted);
    let saved_pc = machine.pc();
    let saved_unit = machine.unit();
    let bytes = machine.snapshot();

    let mut restored = Machine::load(script).expect("load a second machine");
    restored.restore(&bytes).expect("restore the snapshot");
    assert_eq!(restored.pc(), saved_pc);
    assert_eq!(restored.unit(), saved_unit);

    let mut first_host = RecordingHost::new();
    let first = machine
        .step(&mut first_host, NO_INPUT, 64, &mount, CLIENT)
        .expect("resume the original");
    let mut second_host = RecordingHost::new();
    let second = restored
        .step(&mut second_host, NO_INPUT, 64, &mount, CLIENT)
        .expect("resume the restored machine");
    fs::remove_dir_all(&dir).ok();
    assert_eq!(first, second);
    assert_eq!(machine.pc(), restored.pc());
    assert_eq!(machine.draws().len(), restored.draws().len());
    eprintln!(
        "aoi vm: resumed at pc {saved_pc:#06x} (unit {saved_unit}) and reached {first:?} on both"
    );
}

#[test]
fn test_captured_instructions_publish_open_and_warn_once() {
    // The frozen contract vocabulary is Handled / Open / OriginalNoop; a
    // captured instruction is the captured form of Open, not a fourth status.
    use crysirror_aoi::syscalls::Status;
    assert_eq!(Status::Recorded.code(), "Open");
    assert_eq!(Status::Open.code(), "Open");
    assert_eq!(Status::Handled.code(), "Handled");
    assert_eq!(Status::OriginalNoop.code(), "OriginalNoop");

    // `0x65` (M2 defined-but-unused opcode) takes one operand; tag `0x01` is the absent default.
    // Two occurrences must warn once and still be recorded twice.
    let mut code = vec![0x65, 0x01, 0x65, 0x01];
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    let script = synthetic(&code, &[]);
    let (mount, dir) = mount("open-once");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let outcome = machine
        .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
        .expect("captured instructions advance to the wait");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(
        outcome,
        VmYield::WaitForInput,
        "0x07 installs the tick budget"
    );
    let captured: Vec<u8> = machine
        .unmapped()
        .iter()
        .filter(|entry| entry.opcode == 0x65)
        .map(|entry| entry.opcode)
        .collect();
    assert_eq!(captured, vec![0x65, 0x65], "both occurrences stay recorded");
    assert_eq!(
        machine
            .reported_unhandled()
            .iter()
            .copied()
            .collect::<Vec<u8>>(),
        vec![0x65],
        "the open opcode is named once, not once per execution"
    );
    eprintln!(
        "aoi vm: opcode 0x65 captured {} times, reported {} distinct opcode(s)",
        captured.len(),
        machine.reported_unhandled().len()
    );
}

/// The touch pointer's press reaches the title's confirmation trigger.
///
/// The host reports the pointer press as `MOUSE_LEFT` (`1 << 16`); the title
/// wait predicate and the button runner test AGS's `MK_LBUTTON` (`1`). The
/// pump moves the bit instead of passing it through, so a device tap wakes the
/// wait the same way a keyboard enter does.
#[test]
fn aoi_touch_press_maps_to_the_mouse_left_trigger() {
    use crysirror_aoi::vm::InputState;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: crysirror_core::service::buttons::MOUSE_LEFT,
        buttons_pressed: crysirror_core::service::buttons::MOUSE_LEFT,
        pointer_x: 1200,
        pointer_y: 540,
    });
    assert_eq!(input.trg() & 1, 1, "the press is the AGS left button");
    assert_eq!(
        input.trg() & crysirror_core::service::buttons::MOUSE_LEFT,
        0,
        "the host bit is not an AGS key"
    );
    assert_eq!(input.cnt() & 1, 1, "the hold is the AGS left button");
    assert_eq!(input.mouse(), (1200, 540));
}

/// The host arrows at bits 2..5 follow the AGS direction bits 4..7.
///
/// The AGS reader's table defines only bits 4..7 as directions (host bits
/// 2/3 have no row), so LEFT/RIGHT are moved onto their table bits instead
/// of being passed through; UP/DOWN already sit on their row bits.
#[test]
fn aoi_left_right_reach_the_ags_direction_bits() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    let frame = |buttons: u64| InputFrame {
        buttons_down: buttons,
        buttons_pressed: buttons,
        pointer_x: 0,
        pointer_y: 0,
    };

    input.pump(frame(buttons::LEFT));
    assert_eq!(input.trg(), 1 << 6, "LEFT is the table's left arrow");
    assert_eq!(input.cnt(), 1 << 6, "the hold carries the same bit");
    input.pump(frame(0));
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the word"
    );

    input.pump(frame(buttons::RIGHT));
    assert_eq!(input.trg(), 1 << 7, "RIGHT is the table's right arrow");
    input.pump(frame(0));
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the bit"
    );

    input.pump(frame(buttons::UP | buttons::DOWN));
    assert_eq!(
        input.trg(),
        (1 << 4) | (1 << 5),
        "UP/DOWN already sit on the table's row"
    );
}

/// The ESC key drives the AGS Esc bit (`0x1403`/`0x1002`), not host bit19.
#[test]
fn aoi_escape_reaches_the_ags_cancel_bit() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: buttons::ESCAPE,
        buttons_pressed: buttons::ESCAPE,
        pointer_x: 0,
        pointer_y: 0,
    });
    assert_eq!(input.trg(), 1 << 12, "Esc is the table's cancel bit");
    assert_eq!(input.cnt(), 1 << 12);
    input.pump(InputFrame::default());
    assert_eq!(
        (input.trg(), input.cnt()),
        (0, 0),
        "the release clears the bit"
    );
}

/// The template's CTRL carries the cancel alias (Esc) and the skip bit (Ctrl).
///
/// The save/system windows return only on `Trg & 0x1002` (no Ctrl row), and
/// the engine's only Ctrl reader is the held skip `Cnt & 0x2000`; one phone
/// key has to reach both.
#[test]
fn aoi_ctrl_carries_the_cancel_and_skip_bits() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    input.pump(InputFrame {
        buttons_down: buttons::CTRL,
        buttons_pressed: buttons::CTRL,
        pointer_x: 0,
        pointer_y: 0,
    });
    let both = (1 << 12) | (1 << 13);
    assert_eq!(input.trg(), both, "CTRL is the Esc edge and the Ctrl hold");
    assert_eq!(input.cnt(), both);
    input.pump(InputFrame::default());
    assert_eq!((input.trg(), input.cnt()), (0, 0));
}

/// Every template key follows its measured row; keys with no AGS row
/// (letters, Tab, the page keys) leave the word empty.
#[test]
fn aoi_template_keys_follow_the_measured_ags_table() {
    use crysirror_aoi::vm::InputState;
    use crysirror_core::service::buttons;
    let mut input = InputState::default();
    let frame = |buttons: u64| InputFrame {
        buttons_down: buttons,
        buttons_pressed: buttons,
        pointer_x: 0,
        pointer_y: 0,
    };
    let cases: &[(u64, u64)] = &[
        (buttons::ENTER, 1 << 10),
        (buttons::SPACE, 1 << 11),
        (buttons::SHIFT, 1 << 9),
        (buttons::ALT, 1 << 14),
        (buttons::MOUSE_LEFT, 1 << 0),
        (buttons::MOUSE_RIGHT, 1 << 1),
        (buttons::F1, 1 << 16),
        (buttons::F12, 1 << 27),
    ];
    for &(host_bit, ags_bit) in cases {
        input.pump(frame(host_bit));
        assert_eq!(
            input.trg(),
            ags_bit,
            "host {host_bit:#x} maps onto AGS {ags_bit:#x}"
        );
        assert_eq!(input.cnt(), ags_bit);
        input.pump(frame(0));
        assert_eq!(input.trg(), 0, "host {host_bit:#x} clears");
    }
    for host_bit in [
        buttons::TAB,
        buttons::KEY_E,
        buttons::KEY_W,
        buttons::PAGE_UP,
        buttons::PAGE_DOWN,
    ] {
        input.pump(frame(host_bit));
        assert_eq!(
            (input.trg(), input.cnt()),
            (0, 0),
            "host {host_bit:#x} has no AGS row"
        );
    }
}

// ---------------------------------------------------------------------------
// 03.3 / 03.4 synthetic coverage: UI menu, card/roster/status opcodes, the
// ten-slot sprite table and the calibrated `0x07` tick wait.
// ---------------------------------------------------------------------------

fn imm(code: &mut Vec<u8>, value: i32) {
    code.push(0x10);
    code.extend_from_slice(&(value as u32).to_le_bytes());
}

fn text(code: &mut Vec<u8>, index: u16) {
    code.push(0x04);
    code.extend_from_slice(&index.to_le_bytes());
}

fn counter(code: &mut Vec<u8>, raw: u16) {
    code.push(0x20);
    code.extend_from_slice(&raw.to_le_bytes());
}

fn flag_slot(code: &mut Vec<u8>, raw: u16) {
    code.push(0x80);
    code.extend_from_slice(&raw.to_le_bytes());
}

/// Load `code` into the one-entry BOX8 fixture and run it once.
fn run_script(tag: &str, code: &[u8], strings: &[&str]) -> (Machine, RecordingHost) {
    let (mount, dir) = mount_with(tag, code, strings);
    let script = mount
        .script("t.box", "t0.txt")
        .expect("open the fixture script");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect("the fixture script runs");
    fs::remove_dir_all(&dir).ok();
    (machine, host)
}

fn put_sprite_bounds(host: &RecordingHost) -> (u32, i32, i32) {
    host.commands()
        .iter()
        .find_map(|command| match command {
            Command::PutVisual { id, node } => match &node.visual {
                Visual::Sprite(sprite) => Some((*id, sprite.bounds.x, sprite.bounds.y)),
                _ => None,
            },
            _ => None,
        })
        .expect("a sprite node was published")
}

#[test]
fn test_opcode_52_places_the_slot_sprite_at_the_x_table() {
    let mut code = vec![0x05];
    code.push(0x52);
    text(&mut code, 0);
    imm(&mut code, 4);
    imm(&mut code, 5);
    imm(&mut code, 12);
    let (machine, host) = run_script("sprite-x", &code, &["pic.iph"]);

    assert!(machine.sprite_visual(4).is_some(), "slot 4 holds the node");
    let (id, x, y) = put_sprite_bounds(&host);
    assert_eq!(id, machine.sprite_visual(4).expect("slot 4"));
    assert_eq!(
        x,
        0x140 - 2,
        "`_AgsSpritePossSet` x is x_table[4] minus the decoded width"
    );
    assert_eq!(y, 0, "the decoded surface origin is the rect y");
    assert!(machine.unmapped().is_empty(), "0x52 is handled");
}

#[test]
fn test_opcode_52_refuses_slots_past_the_x_table() {
    let mut code = vec![0x05];
    code.push(0x52);
    text(&mut code, 0);
    imm(&mut code, 9);
    imm(&mut code, 5);
    imm(&mut code, 12);
    let (mount, dir) = mount_with("sprite-slot-nine", &code, &["pic.iph"]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("slot 9 is past the nine-entry x table");
    fs::remove_dir_all(&dir).ok();
    let msg = format!("{error:#}");
    assert!(msg.contains("sprite slot 9"), "{msg}");
    assert!(msg.contains("x table at 0x406009"), "{msg}");

    let mut code = vec![0x05];
    code.push(0x52);
    text(&mut code, 0);
    imm(&mut code, 10);
    imm(&mut code, 5);
    imm(&mut code, 12);
    let (mount, dir) = mount_with("sprite-slot-ten", &code, &["pic.iph"]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("0x405fec clamps the slot to -1..=9");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("_AoiMathLimit(v,-1,9)"), "{text}");
}

#[test]
fn test_opcode_53_runs_the_digit_two_transition() {
    let mut code = vec![0x05];
    code.push(0x52);
    text(&mut code, 0);
    imm(&mut code, 4);
    imm(&mut code, 5);
    imm(&mut code, 12);
    code.push(0x53);
    imm(&mut code, 4);
    imm(&mut code, 12);
    let (machine, host) = run_script("sprite-effect", &code, &["pic.iph"]);

    assert_eq!(machine.sprite_visual(4), None);
    let effect = machine.territory_effect().expect("0x53 ran");
    assert_eq!((effect.id, effect.family, effect.digit), (12, 1, 2));
    assert!(
        effect.modelled(),
        "retail 0x53 uses 12; the digit-2 row is the modelled sibling"
    );
    assert_eq!(effect.rate, 2);
    assert_eq!(effect.delay_ms, 30);
    let removed = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::RemoveVisual { .. }))
        .count();
    assert_eq!(removed, 1);
}

#[test]
fn test_opcode_53_negative_slot_clears_all_ten() {
    let mut code = vec![0x05];
    for slot in [2, 4] {
        code.push(0x52);
        text(&mut code, 0);
        imm(&mut code, slot);
        imm(&mut code, 5);
        imm(&mut code, 12);
    }
    code.extend_from_slice(&[0x53, 0x01, 0x01]);
    let (machine, host) = run_script("sprite-clear", &code, &["pic.iph"]);

    assert_eq!(machine.sprite_visual(2), None);
    assert_eq!(machine.sprite_visual(4), None);
    let removed = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::RemoveVisual { .. }))
        .count();
    assert_eq!(removed, 2, "`_AgsSpriteDeleteLump` clears every filled slot");
}

#[test]
fn test_opcode_53_refuses_a_negative_effect_id() {
    let mut code = vec![0x05, 0x53];
    imm(&mut code, 4);
    imm(&mut code, -1);
    let (mount, dir) = mount_with("sprite-effect-bad", &code, &["pic.iph"]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("0x10011ef4 splits a non-negative word");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("id -1 is negative"), "{text}");
    assert!(text.contains("10 * family + digit"), "{text}");
}

#[test]
fn test_opcode_60_to_66_card_points_and_visibility() {
    let mut code = vec![0x05];
    code.push(0x60);
    text(&mut code, 0);
    for value in [1, 2, 3, 4] {
        imm(&mut code, value);
    }
    code.push(0x61);
    text(&mut code, 1);
    code.push(0x66);
    text(&mut code, 1);
    flag_slot(&mut code, 0x8000 | 3);
    code.push(0x62);
    text(&mut code, 2);
    imm(&mut code, 3);
    imm(&mut code, 4);
    let (machine, host) = run_script("cards", &code, &["card", "card", "hero"]);

    assert_eq!(machine.ground().card_count(), 1, "0x60 registered one row");
    assert!(
        machine.ground().card_visible("card"),
        "0x61 marked the row in the 0x3ecc0 list"
    );
    assert_eq!(
        machine.flags().get(&(Area::Bank8, 3)),
        Some(&1),
        "0x66 sets the flag byte from the visibility list"
    );
    assert_eq!(
        machine.ground().points("hero"),
        Some(12),
        "0x62 adds the __allmul product to the named point row"
    );
    assert!(machine.unmapped().is_empty(), "all four opcodes are handled");
    assert!(
        host.commands().is_empty(),
        "the card and point tables publish no scene node"
    );
}

#[test]
fn test_roster_opcodes_publish_and_clear_one_node() {
    let mut code = vec![0x05, 0x72];
    code.push(0x74);
    counter(&mut code, 0x8000 | 1);
    text(&mut code, 0);
    code.push(0x78);
    counter(&mut code, 0x8000 | 2);
    counter(&mut code, 0x8000 | 3);
    code.push(0x01);
    code.extend_from_slice(&[0x75, 0x01, 0x80]);
    let (machine, host) = run_script("roster", &code, &["dragon"]);

    assert_eq!(
        machine.counters().get(&(Area::Bank8, 1)),
        Some(&0),
        "0x74 stores 0 for a name the empty table does not hold"
    );
    assert_eq!(
        machine.counters().get(&(Area::Bank8, 2)),
        Some(&0),
        "0x78 destination 1 gets the modelled +0x18 sum"
    );
    assert_eq!(
        machine.counters().get(&(Area::Bank8, 3)),
        Some(&0),
        "0x78 destination 2 gets the modelled +0x14 sum"
    );
    assert_eq!(
        machine.party_visual(),
        None,
        "0x80 removed the MonsterSucceed node"
    );
    let texts: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some(run.text.as_str()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        texts.contains(&""),
        "the empty roster publishes one shared text node: {texts:?}"
    );
    assert!(
        host.commands()
            .iter()
            .any(|command| matches!(command, Command::RemoveVisual { .. })),
        "0x80 removes the node it published"
    );
    assert!(machine.unmapped().is_empty());
}

#[test]
fn test_opcode_73_refuses_a_missing_ground_record() {
    let mut code = vec![0x05, 0x73];
    text(&mut code, 0);
    let (mount, dir) = mount_with("roster-missing", &code, &["ghost"]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("0x41ebb2 copies a row the table must hold");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("ground record `ghost`"), "{text}");
    assert!(text.contains("500-row table does not hold"), "{text}");
}

#[test]
fn test_opcode_75_refuses_a_number_operand() {
    let mut code = vec![0x05, 0x75];
    imm(&mut code, 3);
    let (mount, dir) = mount_with("roster-bad-operand", &code, &[]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("0x41ed84 takes a string or the absent tag");
    fs::remove_dir_all(&dir).ok();
    let text = format!("{error:#}");
    assert!(text.contains("Immediate(3)"), "{text}");
    assert!(text.contains("record name needs a string reference"), "{text}");
}

#[test]
fn test_opcode_50_e2_e3_carry_their_native_operands() {
    let mut code = vec![0x05, 0x50];
    text(&mut code, 0);
    imm(&mut code, 1);
    code.push(0xe2);
    imm(&mut code, 5);
    text(&mut code, 1);
    code.push(0xe3);
    imm(&mut code, 7);
    let (machine, host) = run_script("menu-data", &code, &["field", "who"]);

    assert_eq!(
        machine.ground().territory(),
        Some(("field", 1)),
        "0x50 carries the 0x402c9f name/value pair"
    );
    assert_eq!(machine.ground().lanking(), Some((5, "who")));
    assert_eq!(machine.ground().marry(), Some(7));
    assert!(machine.unmapped().is_empty());
    assert!(
        host.commands().is_empty(),
        "undecoded windows publish no invented art"
    );
}

#[test]
fn test_opcode_39_reopens_the_calling_script() {
    let (mount, dir) = mount_with("reopen", &[0x39], &[]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();
    let outcome = machine
        .step(&mut host, NO_INPUT, 1, &mount, CLIENT)
        .expect("0x401f90 resolves the caller and 0x402334 opens it");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(outcome, VmYield::BudgetExhausted);
    assert_eq!(machine.opened().len(), 1, "one reopened frame");
    assert!(machine.unmapped().is_empty(), "0x39 is handled");
    assert_eq!(machine.pc(), 0, "the reopened frame starts at pc 0");
}

#[test]
fn test_opcode_07_wait_is_an_engine_tick_budget() {
    let mut code = vec![0x07];
    imm(&mut code, 3);
    code.push(0x01);
    let (mount, dir) = mount_with("wait-ticks", &code, &[]);
    let script = mount.script("t.box", "t0.txt").expect("open the fixture");
    let mut machine = Machine::load(script).expect("load");
    let mut host = RecordingHost::new();

    let first = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("0x07 installs the tick budget");
    assert_eq!(first, VmYield::WaitForInput);
    assert!(machine.wait().is_some());
    for _ in 0..3 {
        assert_eq!(
            machine
                .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
                .expect("the wait counts engine ticks"),
            VmYield::WaitForInput,
            "three budget ticks must be consumed before the completing frame"
        );
    }
    let last = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the frame after the three budget ticks completes the wait");
    fs::remove_dir_all(&dir).ok();
    assert_eq!(last, VmYield::Halted, "the instruction after 0x07 ran");
    assert!(machine.wait().is_none());
}

#[test]
fn test_ground_roster_cards_and_points_tables() {
    let mut ground = Ground::default();
    assert_eq!(
        ground
            .insert("dragon".to_string(), [2, 1, 3], 0x70, 0, 0)
            .expect("one row"),
        0
    );
    let row = ground.record("dragon").expect("the row");
    assert_eq!(row.attributes, [2, 1, 3]);

    assert_eq!(
        ground.party_insert(row.clone(), 0x73, 0, 0).expect("slot"),
        0
    );
    assert!(ground.party_contains("dragon"));
    assert_eq!(ground.party().len(), 1);
    ground.party_insert(row, 0x73, 0, 0).expect("replace");
    assert_eq!(ground.party().len(), 1, "the name keys the copy");

    assert_eq!(
        ground
            .register_card("card".to_string(), [1, 2, 3, 4], 0x60, 0, 0)
            .expect("card row"),
        0
    );
    assert!(!ground.card_visible("card"));
    assert_eq!(ground.select_card("card"), Some(0));
    assert!(ground.card_visible("card"));

    assert_eq!(ground.add_points("hero", 12), 12);
    assert_eq!(ground.add_points("hero", -20), 0, "0x423315 clamps at 0");
    assert_eq!(ground.points("hero"), Some(0));

    assert!(ground.party_remove("dragon"));
    assert!(!ground.party_remove("dragon"));
    let row = ground.record("dragon").expect("row");
    ground.party_insert(row, 0x73, 0, 0).expect("insert again");
    ground.clear_ui_table();
    assert!(ground.party().is_empty());
    assert!(!ground.card_visible("card"));

    assert!(ground.remove_record("dragon"));
    assert!(!ground.remove_record("dragon"));

    let mut ground = Ground::default();
    for index in 0..5 {
        ground
            .register_card(format!("c{index}"), [0; 4], 0x60, 0, 0)
            .expect("card");
        ground
            .insert(format!("r{index}"), [0; 3], 0x70, 0, 0)
            .expect("row");
        let row = ground.record(&format!("r{index}")).expect("the row");
        ground.party_insert(row, 0x73, 0, 0).expect("slot");
    }
    ground.insert("r5".to_string(), [0; 3], 0x70, 0, 0).expect("row");
    let extra = ground.record("r5").expect("row");
    let error = ground
        .party_insert(extra, 0x73, 0, 0)
        .expect_err("the fifth slot is the last");
    assert!(format!("{error:#}").contains("is full"), "{error:#}");
}
