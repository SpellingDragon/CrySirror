//! Title/menu frames: the scene the port enters at start-up, the draw calls its
//! scripts make, and the one `host.submit` per frame (task 06.10).
//!
//! The synthetic side drives the port's own frame driver through hand-written
//! script units and a hand-built data section; the gated side reads one retail
//! copy only through `SRPG_CENSUS_GAME` and never writes or copies anything
//! under it. Every fixture byte here is built from the grammar the port
//! documents, not from game data.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command, Limits, SceneState, VisualNode};
use crysirror_core::vm::VmYield;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory};
use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET,
    VERSION,
};
use crysirror_srpgstudio::crypto::{decrypt_record, derive_data_schedule};

/// The 16-byte key copy a fixture section starts with. The real section carries
/// `system.dat[8..24]`; a fixture only has to be self-consistent.
const MATERIAL: [u8; 16] = [
    0x53, 0x52, 0x50, 0x47, 0x2D, 0x74, 0x69, 0x74, 0x6C, 0x65, 0x2D, 0x66, 0x69, 0x78, 0x74, 0x75,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = utf16(text);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// One name-indexed store: `u32 count`, then `{name_len, UTF-16LE name+NUL,
/// data_len, data}` per record.
fn store(records: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for (name, data) in records {
        let name = utf16z(name);
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
    }
    bytes
}

/// Header with the store run at `HEADER_LEN`, all 35 group entries pointing at
/// the same run.
fn header() -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    for index in 0..GROUP_TABLE_LEN {
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((HEADER_LEN - DATA_BASE) as u32).to_le_bytes());
    }
    let name = utf16z("genndai32W");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// One event command record of type 0 (`MessageShow`, `0x486A60`): the stored
/// index, the type tag, the flag word, the condition flag, the command word,
/// then four words and one text.
fn command(index: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, 0, 0, 0, 0]);
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

/// One event page (data class 501): the list index, the condition flag, then
/// the tagged command list.
fn page(index: u32, commands: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, 0]);
    bytes.extend_from_slice(&(commands.len() as u32).to_le_bytes());
    for command in commands {
        bytes.extend_from_slice(command);
    }
    bytes
}

/// The event record tail after the pages: name text, eight bytes, the event
/// name, one more text, then the word the structural scan requires next.
fn page_list(pages: &[Vec<u8>], event_name: &str) -> Vec<u8> {
    let mut bytes = (pages.len() as u32).to_le_bytes().to_vec();
    for page in pages {
        bytes.extend_from_slice(page);
    }
    bytes.extend_from_slice(&text("record-name"));
    bytes.extend_from_slice(&words(&[1, 2]));
    bytes.extend_from_slice(&text(event_name));
    bytes.extend_from_slice(&text("tail"));
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes
}

/// A plaintext data section: key copy, leading word, then the page list.
fn section() -> Vec<u8> {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&238u32.to_le_bytes());
    let copy = vec![words(&[1, 2, 3, 4]), text("title fixture")];
    bytes.extend_from_slice(&page_list(&[page(0, &[command(0, &copy)])], "fixture-event"));
    bytes
}

/// A whole `data.dts`: header, one store run of script units, then the
/// encrypted section.
fn container(units: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = header();
    bytes.extend_from_slice(&store(units));
    let end = (bytes.len() as u64 - DATA_BASE) as u32;
    bytes[0x14..0x18].copy_from_slice(&end.to_le_bytes());
    let stored = decrypt_record(&derive_data_schedule(), &section()).expect("RC4 is symmetric");
    bytes.extend_from_slice(&stored);
    bytes
}

/// `SDAT` + version + the section's key material.
fn system() -> Vec<u8> {
    let mut bytes = b"SDAT".to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&MATERIAL);
    bytes
}

/// A synthetic installed copy, removed on drop.
struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str, units: &[(&str, &[u8])]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "srpg-title-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("fixture directory");
        std::fs::write(dir.join("data.dts"), container(units)).expect("fixture data.dts");
        std::fs::write(dir.join("system.dat"), system()).expect("fixture system.dat");
        Self { dir }
    }

    fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("data.dts"));
        let _ = std::fs::remove_file(self.dir.join("system.dat"));
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// A host that applies submitted commands to a shared `SceneState` and records
/// the arrival order, so the title frame is measured on what was submitted.
#[derive(Default)]
struct TitleHost {
    clock: u64,
    scene: SceneState,
    submitted: Vec<Vec<Command>>,
}

impl FileSystem for TitleHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for TitleHost {
    fn submit(
        &mut self,
        client: ClientId,
        commands: &[Command],
    ) -> crysirror_core::Result<()> {
        self.scene
            .apply_batch(client, commands, Limits::default())?;
        self.submitted.push(commands.to_vec());
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
}

impl TitleHost {
    /// Visuals the scene holds and the number of `PutVisual` commands received.
    fn visuals(&self) -> (&BTreeMap<crysirror_core::state::ObjectId, VisualNode>, usize) {
        let puts = self
            .submitted
            .iter()
            .flatten()
            .filter(|command| matches!(command, Command::PutVisual { .. }))
            .count();
        (self.scene.visuals(), puts)
    }
}

fn spec(dir: &Path) -> ClientSpec {
    serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": dir, "screen": [640, 480]},
    }))
    .expect("client spec")
}

fn empty_input() -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    }
}

/// The unit the synthetic title draws with: Enter/Move/Draw as the engine's
/// `executive-scriptcall.js` declares them, drawing one title line through the
/// graphics manager.
const TITLE_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        manager.drawTextRange(20, 30, 220, 24, 1, 'TITLE', -1, 0xffffff, 255,
            { name: 'srpg-ui', size: 16 });
    }
}
"#;

#[test]
fn srpg_title_scene_draws_after_enter_and_move() -> anyhow::Result<()> {
    // `store` carries UTF-16LE units (the container's own grammar), so the
    // synthetic script is encoded the same way the retail store is.
    let unit = utf16(TITLE_UNIT);
    let fixture = Fixture::new("scene", &[("base\\base-top.js", &unit)]);
    let mut vm = Factory.create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut yields = Vec::new();
    for _ in 0..64 {
        let yielded = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        yields.push(yielded);
        if yielded == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    assert_eq!(
        yields.last(),
        Some(&VmYield::WaitForInput),
        "the title settles and waits for the player: {yields:?}"
    );
    assert!(
        yields.iter().any(|yielded| matches!(yielded, VmYield::WaitUntil(_))),
        "the frame driver hands the host a boundary: {yields:?}"
    );

    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    assert_eq!(diagnostics["scene"], 0, "the stack top is the title: {diagnostics}");
    assert_eq!(diagnostics["scene_entered"], true, "{diagnostics}");

    let (visuals, puts) = host.visuals();
    assert_eq!(visuals.len(), 1, "the title line is on screen: {visuals:?}");
    assert!(puts >= 1, "at least one PutVisual arrived");
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Text(run) => {
            assert_eq!(run.text, "TITLE");
            assert_eq!(run.bounds.x, 20);
            assert_eq!(run.bounds.y, 30);
            assert_eq!(run.bounds.width, 220);
            assert_eq!(run.font, "srpg-ui");
            assert_eq!(run.size_px, 16);
        }
        other => panic!("the title line is text, got {other:?}"),
    }
    println!("title_scene=0");
    println!("title_draws={}", visuals.len());
    Ok(())
}

/// The negative anchor: a title hook that reaches an `Open` member stops the
/// frame by name instead of drawing an empty object or empty text.
const OPEN_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        manager.drawTextRange(0, 0, 64, 16, 0, root.queryUI('gamelogo_frame').getName(),
            -1, 0xffffff, 255, { name: 'srpg-ui', size: 16 });
        manager.drawTextRange(0, 0, 64, 16, 0, 'after', -1, 0xffffff, 255,
            { name: 'srpg-ui', size: 16 });
    }
}
"#;

#[test]
fn srpg_title_unanswered_member_fails_with_name() -> anyhow::Result<()> {
    let unit = utf16(OPEN_UNIT);
    let fixture = Fixture::new("open", &[("base\\base-top.js", &unit)]);
    let mut vm = Factory.create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..64 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    let error = last.expect_err("the Open member stops the frame");
    let message = error.to_string();
    assert!(
        message.contains("queryUI"),
        "the failure names the unanswered member: {message}"
    );
    let (visuals, _) = host.visuals();
    assert!(visuals.is_empty(), "no visual was fabricated: {visuals:?}");
    println!("title_unanswered=queryUI");
    Ok(())
}

#[test]
fn srpg_title_real_copy_commits_title_frame() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SRPG_CENSUS_GAME") else {
        anyhow::bail!(
            "SRPG_CENSUS_GAME is not set; the title frame needs the retail copy and this run \
             must not report green without it"
        );
    };
    let dir = PathBuf::from(dir);
    let mut vm = Factory.create(ClientId(1), &spec(&dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..512 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    if let Err(error) = &last {
        anyhow::bail!(
            "the retail title path stops before a frame: {error} (stage C decodes the project \
             UI/text UI/command layout tables and the remaining title members)"
        );
    }
    let (visuals, _) = host.visuals();
    anyhow::ensure!(!visuals.is_empty(), "the retail title frame is empty");
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    anyhow::ensure!(
        diagnostics["scene"] == 0,
        "the session is on the title: {diagnostics}"
    );
    println!("title_scene=0");
    println!("title_draws={}", visuals.len());
    Ok(())
}

/// Run one VM on `dir` until the title settles, with the step count and the
/// submitted command batches it took to get there.
fn run_title(
    dir: &Path,
) -> anyhow::Result<(Vec<VmYield>, Vec<Vec<Command>>, BTreeMap<crysirror_core::state::ObjectId, VisualNode>)> {
    let mut vm = Factory
        .create(ClientId(1), &spec(dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut yields = Vec::new();
    for _ in 0..64 {
        let yielded = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        yields.push(yielded);
        if yielded == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    let visuals = host.scene.visuals().clone();
    Ok((yields, host.submitted, visuals))
}

#[test]
fn srpg_title_reboot_reaches_same_frame() -> anyhow::Result<()> {
    // The synthetic copy: the same container opened twice runs the same
    // deterministic frame driver, so the submitted batches and the visual set
    // must agree item by item.
    let unit = utf16(TITLE_UNIT);
    let fixture = Fixture::new("reboot", &[("base\\base-top.js", &unit)]);
    let (yields_a, batches_a, visuals_a) = run_title(fixture.dir())?;
    let (yields_b, batches_b, visuals_b) = run_title(fixture.dir())?;
    // Boot slicing is measured in wall time, so the two boots may hand the
    // host a different number of `BudgetExhausted` boundaries; the frame after
    // boot is what has to agree.
    assert_eq!(
        yields_a.last(),
        Some(&VmYield::WaitForInput),
        "the first boot settles at the title: {yields_a:?}"
    );
    assert_eq!(
        yields_b.last(),
        Some(&VmYield::WaitForInput),
        "the second boot settles at the title: {yields_b:?}"
    );
    assert_eq!(
        batches_a, batches_b,
        "the two boots submit the same command batches"
    );
    assert!(!visuals_a.is_empty(), "the title frame drew {visuals_a:?}");
    assert_eq!(
        visuals_a, visuals_b,
        "the two boots commit the same visual set"
    );
    println!("title_scene=0");
    println!("title_draws={}", visuals_a.len());
    Ok(())
}
