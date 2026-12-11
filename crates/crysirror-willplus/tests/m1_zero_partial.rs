// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Regressions for the eight WillPlus entries that were previously `Partial`:
//! the text-style `lua_Layers:add`, 0x42 attributes, 0x46 groups 10/11, the
//! 0x01/0x09 operator sets, 0x1B system screens and 0x56/0x5C streak weather.
//! Every case drives the production entry point; the negative anchors keep
//! invalid operands on a named error.

use crysirror_core::{
    path::VfsPath,
    service::{FileSystem, HostServices},
    state::{ClientId, Command},
};
use crysirror_lua::Value;
use crysirror_willplus::{
    layers::{Geometry, Item, Kind, Layers, Params, Set},
    program::{Profile, Program},
    vm::{
        arithmetic, compare, screen_action, system_screen, Layer, Machine, Quake, ScreenAction, Source,
        SystemScreen, ATTRIBUTE_ADDITIVE, ATTRIBUTE_SCREEN_FIXED, ATTRIBUTE_SNAPSHOT_EXCLUDED,
    },
};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const CLIENT: ClientId = ClientId(1);

struct Host {
    now: u64,
    submitted: Vec<Json>,
}

impl FileSystem for Host {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("test host read"))
    }
    fn write_atomic(&mut self, _client: ClientId, _path: &VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("test host write"))
    }
}

impl HostServices for Host {
    fn submit(&mut self, _client: ClientId, _commands: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn submit_engine(&mut self, _client: ClientId, _schema: u32, data: &[u8]) -> crysirror_core::Result<()> {
        self.submitted.push(serde_json::from_slice(data).expect("engine payload is JSON"));
        Ok(())
    }
    fn image_size(&mut self, _client: ClientId, _asset: &str) -> crysirror_core::Result<[u32; 2]> {
        Ok([64, 32])
    }
}

impl Host {
    fn new() -> Self {
        Self { now: 0, submitted: Vec::new() }
    }
    /// Layer puts of the last flush keyed by layer id.
    fn layers(&self) -> BTreeMap<u64, Json> {
        let data = self.submitted.last().expect("a flush was submitted");
        data["layers"]
            .as_array()
            .expect("layer commands")
            .iter()
            .filter_map(|op| Some((op["layer"]["id"].as_u64()?, op["layer"].clone())))
            .collect()
    }
}

// ---- synthetic WS2 programs (V3 layouts from tables.rs) ----

#[derive(Default)]
struct Script(Vec<u8>);

impl Script {
    fn byte(&mut self, value: u8) -> &mut Self {
        self.0.push(value);
        self
    }
    fn short(&mut self, value: i16) -> &mut Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }
    fn float(&mut self, value: f32) -> &mut Self {
        self.0.extend_from_slice(&value.to_bits().to_le_bytes());
        self
    }
    fn address(&mut self, value: u32) -> &mut Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }
    fn string(&mut self, value: &str) -> &mut Self {
        self.0.extend_from_slice(value.as_bytes());
        self.0.push(0);
        self
    }
    fn end(&self) -> Program {
        let mut bytes = self.0.clone();
        //The decoder retains the final eight bytes uninterpreted.
        bytes.extend_from_slice(&[0; 8]);
        Program::parse(Profile::V3, Arc::from(bytes), || Ok(())).expect("synthetic V3 script")
    }
}

fn machine() -> Machine {
    Machine::new(CLIENT, Vec::new(), "TEST")
}

fn seed_layer(machine: &mut Machine, name: &str, id: u32, position: [f32; 4]) {
    machine.state.layers.insert(
        name.to_owned(),
        Layer {
            id,
            source: Source::Image("synthetic.png".into()),
            position,
            offset: [0.; 4],
            mask: None,
            attributes: BTreeSet::new(),
            clip: None,
            source_crop: None,
            rotation: [0.; 4],
            scale: [1., 1., 1., 0.],
            color: [1.; 4],
        },
    );
}

// ---- 02.1 lua_Layers:add text-style form ----

struct GeometryOf;
impl Geometry for GeometryOf {
    fn records(&mut self, _path: &str) -> anyhow::Result<Vec<Option<([i32; 2], [u32; 2])>>> {
        Ok(Vec::new())
    }
    fn image_size(&mut self, _path: &str) -> anyhow::Result<[u32; 2]> {
        Ok([320, 240])
    }
}

fn add_args(values: Vec<Value>) -> Vec<Value> {
    let mut args = vec![Value::UserData(1)];
    args.extend(values);
    args
}

#[test]
fn layers_add_applies_text_style() {
    let mut layers = Layers::default();
    let out = layers
        .call(
            "add",
            &add_args(vec![
                Value::str("config"),
                Value::str("Caption"),
                Value::str("synthetic line"),
                Value::str("font"),
                Value::Int(32),
                Value::Int(1),
                Value::Int(0),
                Value::Int(0x2a19_53ff),
                Value::Int(0x0010_2030),
            ]),
            0,
            [0., 0.],
            &mut GeometryOf,
        )
        .expect("text-style add");
    assert!(matches!(out.as_slice(), [Value::Bool(true)]));
    let set = layers.sets.iter().find(|s| s.name == "config").expect("set");
    let item = set.items.iter().find(|i| i.key == "Caption").expect("item");
    assert!(item.visible);
    let Kind::Text { text, font_size, color, edge, .. } = &item.kind else { panic!("text layer expected") };
    assert_eq!(std::str::from_utf8(text).unwrap(), "synthetic line");
    assert_eq!(*font_size, 32.);
    assert_eq!(*color, [0x2a, 0x19, 0x53, 0xff]);
    assert_eq!(*edge, Some(0x0010_2030));
}

#[test]
fn layers_add_rejects_partial_arity() {
    let mut layers = Layers::default();
    let error = layers
        .call("add", &add_args(vec![Value::str("config"), Value::str("Caption")]), 0, [0., 0.], &mut GeometryOf)
        .expect_err("two values do not describe a text style");
    assert!(format!("{error:#}").contains("needs a key and text-style values"), "{error:#}");
}

#[test]
fn layers_add_without_style_still_creates_the_set() {
    let mut layers = Layers::default();
    let created = layers.call("add", &add_args(vec![Value::str("plain")]), 0, [0., 0.], &mut GeometryOf).unwrap();
    assert!(matches!(created.as_slice(), [Value::Bool(true)]));
    let again = layers.call("add", &add_args(vec![Value::str("plain")]), 0, [0., 0.], &mut GeometryOf).unwrap();
    assert!(matches!(again.as_slice(), [Value::Bool(false)]));
}

// ---- 02.1 0x42 attributes ----

#[test]
fn layer_attributes_reach_composition() {
    let mut host = Host::new();
    let mut machine = machine();
    seed_layer(&mut machine, "sprite", 1, [0.; 4]);

    let program = Script::default().byte(0x42).string("sprite").short(ATTRIBUTE_ADDITIVE).byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    assert!(machine.state.layers["sprite"].attributes.contains(&ATTRIBUTE_ADDITIVE));

    machine.flush(&mut host).unwrap();
    let layers = host.layers();
    let root = 0x5710_0000u64 + 64;
    assert_eq!(layers[&root]["blend"], json!("add"), "the additive attribute publishes a blend mode");

    //Unknown ids are recorded and publish no property.
    let program = Script::default().byte(0x42).string("sprite").short(99).byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    machine.flush(&mut host).unwrap();
    assert!(machine.state.layers["sprite"].attributes.contains(&99));
    assert!(host.layers().get(&root).is_some(), "an unknown attribute keeps the layer");
}

#[test]
fn screen_fixed_attribute_cancels_the_quake() {
    let mut host = Host::new();
    let mut machine = machine();
    seed_layer(&mut machine, "fixed", 1, [40.; 4]);
    seed_layer(&mut machine, "moving", 2, [40.; 4]);
    machine.state.quake = Some(Quake { kind: 3, amplitude: [10., 0.], period: 1., start: 0 });

    let program = Script::default().byte(0x42).string("fixed").short(ATTRIBUTE_SCREEN_FIXED).byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    machine.flush(&mut host).unwrap();

    let layers = host.layers();
    let fixed = layers[&(0x5710_0000u64 + 64)]["rect"][0].as_f64().unwrap();
    let moving = layers[&(0x5710_0000u64 + 128)]["rect"][0].as_f64().unwrap();
    assert_eq!(moving, 40.);
    assert_eq!(fixed, 30., "the screen-fixed layer cancels the quake offset");
}

#[test]
fn snapshot_excluded_attribute_keeps_the_layer_out_of_previews() {
    for exclude in [false, true] {
        let mut host = Host::new();
        let mut machine = machine();
        seed_layer(&mut machine, "sprite", 1, [0.; 4]);
        machine.state.ui.sets.push(Set {
            name: "config".into(),
            items: vec![Item {
                key: "Preview".into(),
                kind: Kind::Preview { size: [320., 180.] },
                visible: true,
                params: Params::default(),
                effects: BTreeMap::new(),
                subs: BTreeMap::new(),
                animations: BTreeMap::new(),
            }],
            opacity: 1.,
            transition: None,
        });
        let attribute = if exclude { ATTRIBUTE_SNAPSHOT_EXCLUDED } else { ATTRIBUTE_ADDITIVE };
        let program = Script::default().byte(0x42).string("sprite").short(attribute).byte(0xff).end();
        let instruction = program.instructions()[0].clone();
        machine.execute(&mut host, &program, &instruction, 0).unwrap();
        machine.flush(&mut host).unwrap();

        let nested = host
            .layers()
            .keys()
            .filter(|id| (0x5b00_0000..0x5c00_0000).contains(&**id))
            .count();
        if exclude {
            assert_eq!(nested, 0, "an excluded layer stays out of the preview composition");
        } else {
            assert!(nested > 0, "the preview composes the scene layers");
        }
    }
}

// ---- 02.1 0x46 groups 10/11 ----

#[test]
fn property_groups_10_11_set_clip_and_source_crop() {
    let mut host = Host::new();
    let mut machine = machine();
    seed_layer(&mut machine, "sprite", 1, [0.; 4]);
    let root = 0x5710_0000u64 + 64;

    let program = Script::default().byte(0x46).string("sprite").short(10).byte(0)
        .float(1.).float(2.).float(30.).float(40.)
        .byte(0x46).string("sprite").short(11).byte(0)
        .float(5.).float(6.).float(20.).float(10.)
        .byte(0xff).end();
    for instruction in program.instructions().iter().take(2) {
        machine.execute(&mut host, &program, instruction, 0).unwrap();
    }
    let layer = &machine.state.layers["sprite"];
    assert_eq!(layer.clip, Some([1., 2., 30., 40.]));
    assert_eq!(layer.source_crop, Some([5., 6., 20., 10.]));

    machine.flush(&mut host).unwrap();
    let layers = host.layers();
    assert_eq!(layers[&root]["clip"], json!([1., 2., 30., 40.]));
    assert_eq!(layers[&root]["source_crop"], json!([5., 6., 20., 10.]));

    //An empty extent clears the property again.
    let program = Script::default().byte(0x46).string("sprite").short(10).byte(0)
        .float(0.).float(0.).float(0.).float(0.)
        .byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    machine.flush(&mut host).unwrap();
    assert_eq!(machine.state.layers["sprite"].clip, None);
    assert!(host.layers()[&root].get("clip").is_none());
}

#[test]
fn property_group_readback_includes_the_new_rects() {
    let mut host = Host::new();
    let mut machine = machine();
    seed_layer(&mut machine, "sprite", 1, [0.; 4]);
    machine.state.layers.get_mut("sprite").unwrap().clip = Some([1., 2., 3., 4.]);

    //0x45 (layer, 10, v1..v4) reads the clip back into variables 10..13.
    let program = Script::default().byte(0x45).string("sprite").short(10)
        .float(10.).float(11.).float(12.).float(13.)
        .byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    assert_eq!(machine.state.vars[&10], 1.);
    assert_eq!(machine.state.vars[&13], 4.);
}

// ---- 02.2 0x01 comparison operators ----

#[test]
fn comparison_operators_cover_the_native_set() {
    //0 >=, 1 <=, 2 ==, 3 !=, 4 >, 5 <
    assert!(compare(0, 2., 2.).unwrap() && compare(0, 3., 2.).unwrap() && !compare(0, 1., 2.).unwrap());
    assert!(compare(1, 2., 2.).unwrap() && !compare(1, 3., 2.).unwrap());
    assert!(compare(2, 2., 2.).unwrap() && !compare(2, 2.5, 2.).unwrap());
    assert!(compare(3, 2.5, 2.).unwrap() && !compare(3, 2., 2.).unwrap());
    assert!(compare(4, 3., 2.).unwrap() && !compare(4, 2., 2.).unwrap());
    assert!(compare(5, 1., 2.).unwrap() && !compare(5, 2., 2.).unwrap());
    //The variable bit is not part of the operator.
    assert!(compare(0x80 | 4, 3., 2.).unwrap());
}

#[test]
fn comparison_operator_unknown_is_named() {
    let error = compare(6, 1., 1.).expect_err("6 is not a comparison operator");
    assert!(format!("{error:#}").contains("0x01 comparison operator 6"), "{error:#}");
}

#[test]
fn conditional_branch_takes_the_else_target() {
    //0x09 var 7 += 5; 0x01 var 7 > 100 ? else 23; 0xff; 0xff.
    let mut host = Host::new();
    let mut machine = machine();
    let program = Script::default()
        .byte(0x09).byte(2).short(7).float(5.)
        .byte(0x01).byte(0x80 | 4).short(7).float(100.).address(23).address(0)
        .byte(0xff)
        .byte(0xff)
        .end();
    let assignment = program.instructions()[0].clone();
    let branch = program.instructions()[1].clone();
    machine.execute(&mut host, &program, &assignment, 0).unwrap();
    assert_eq!(machine.state.vars[&7], 5.);
    machine.execute(&mut host, &program, &branch, 0).unwrap();
    assert_eq!(machine.state.pc, 23, "a false comparison jumps to the else target");

    //The same branch is true above the threshold and falls through.
    machine.state.vars.insert(7, 500.);
    machine.execute(&mut host, &program, &branch, 0).unwrap();
    assert_eq!(machine.state.pc, branch.next);
}

// ---- 02.2 0x09 variable operators ----

#[test]
fn arithmetic_operators_cover_the_native_set() {
    assert_eq!(arithmetic(0, 9., 3.).unwrap(), 3.);
    assert_eq!(arithmetic(1, 9., 3.).unwrap(), 6.);
    assert_eq!(arithmetic(2, 9., 3.).unwrap(), 12.);
    assert_eq!(arithmetic(3, 9., 3.).unwrap(), 27.);
    assert_eq!(arithmetic(4, 9., 3.).unwrap(), 3.);
    assert_eq!(arithmetic(5, 9., 4.).unwrap(), 1.);
    assert_eq!(arithmetic(6, 6., 3.).unwrap(), 2.);
    assert_eq!(arithmetic(7, 6., 3.).unwrap(), 7.);
    assert_eq!(arithmetic(8, 6., 3.).unwrap(), 5.);
    assert_eq!(arithmetic(9, 1., 4.).unwrap(), 16.);
    assert_eq!(arithmetic(10, 16., 4.).unwrap(), 1.);
    assert_eq!(arithmetic(11, 7., 0.).unwrap(), -7.);
    //Bit 7 marks a variable operand and is not part of the operator.
    assert_eq!(arithmetic(0x80 | 2, 1., 2.).unwrap(), 3.);
}

#[test]
fn arithmetic_invalid_operands_are_named() {
    let divide = arithmetic(4, 1., 0.).expect_err("division by zero");
    assert!(format!("{divide:#}").contains("division by zero"), "{divide:#}");
    let modulo = arithmetic(5, 1., 0.).expect_err("modulo by zero");
    assert!(format!("{modulo:#}").contains("modulo by zero"), "{modulo:#}");
    let shift = arithmetic(9, 1., 64.).expect_err("shift out of range");
    assert!(format!("{shift:#}").contains("shift count 64"), "{shift:#}");
    let unknown = arithmetic(12, 1., 1.).expect_err("12 is not an operator");
    assert!(format!("{unknown:#}").contains("0x09 operator 12"), "{unknown:#}");
}

#[test]
fn variable_operator_updates_the_variable_and_reads_a_variable_operand() {
    let mut host = Host::new();
    let mut machine = machine();
    machine.state.vars.insert(3, 9.);
    machine.state.vars.insert(4, 4.);
    //var 3 *= var 4 (bit 7 = the operand is variable 4).
    let program = Script::default().byte(0x09).byte(0x80 | 3).short(3).float(4.).byte(0xff).end();
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    assert_eq!(machine.state.vars[&3], 36.);
}

// ---- 02.2 0x1B system screens ----

#[test]
fn system_screens_cover_the_native_ids() {
    for (code, screen) in [
        (1, SystemScreen::Config),
        (2, SystemScreen::Sound),
        (3, SystemScreen::Text),
        (4, SystemScreen::Save),
        (5, SystemScreen::Load),
        (6, SystemScreen::Backlog),
        (7, SystemScreen::Gallery),
        (8, SystemScreen::Title),
        (9, SystemScreen::Quit),
    ] {
        assert_eq!(system_screen(code).unwrap(), screen, "screen id {code}");
    }
}

#[test]
fn system_screen_actions_open_the_expected_surfaces() {
    //The config window's page ids and the adapter's own screens.
    assert_eq!(screen_action(SystemScreen::Config), ScreenAction::OpenConfig(0));
    assert_eq!(screen_action(SystemScreen::Sound), ScreenAction::OpenConfig(1));
    assert_eq!(screen_action(SystemScreen::Text), ScreenAction::OpenConfig(2));
    assert_eq!(screen_action(SystemScreen::Save), ScreenAction::OpenConfig(4));
    assert_eq!(screen_action(SystemScreen::Load), ScreenAction::OpenConfig(5));
    assert_eq!(screen_action(SystemScreen::Backlog), ScreenAction::OpenBacklog);
    assert_eq!(screen_action(SystemScreen::Gallery), ScreenAction::OpenGallery);
    assert_eq!(screen_action(SystemScreen::Title), ScreenAction::ReturnToTitle);
    assert_eq!(screen_action(SystemScreen::Quit), ScreenAction::Quit);
}

#[test]
fn system_screen_unknown_is_named() {
    let error = system_screen(20).expect_err("20 is not a system screen");
    assert!(format!("{error:#}").contains("0x1B system screen 20"), "{error:#}");
} 

// ---- 02.3 0x56/0x5C streak weather ----

fn weather(effect: &str, layer: &str, count: f32, enabled: u8) -> Program {
    let mut script = Script::default();
    script.byte(0x56).string(effect).byte(0).short(0);
    //o3..o6 region
    script.float(100.).float(0.).float(400.).float(200.);
    //o7..o10 unused
    for _ in 0..4 {
        script.float(0.);
    }
    //o11..o13 colour
    script.float(0.5).float(0.25).float(0.125);
    script.byte(1);
    //o15..o18 speed, angle, count, length
    script.float(0.5).float(30.).float(count).float(2.);
    script.byte(enabled).short(0).string(layer).short(0).string("").string("");
    //o25 unused
    script.float(0.);
    script.byte(0xff).end()
}

#[test]
fn weather_reads_its_operand_block() {
    let mut host = Host::new();
    let mut machine = machine();
    let program = weather("AMEFURU", "overlay", 40., 1);
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    let Some(Source::Streaks { effect, count, speed, length, slant, color, region, .. }) = machine.state.layers.get("overlay").map(|l| l.source.clone()) else {
        panic!("weather layer expected")
    };
    assert_eq!(effect, "AMEFURU");
    assert_eq!(count, 40);
    assert!((speed - 600.).abs() < 0.001);
    assert!((length - 16.).abs() < 0.001);
    assert!((slant - 30f32.to_radians().tan()).abs() < 0.001);
    assert_eq!(color, Some([0.5, 0.25, 0.125]));
    assert_eq!(region, Some([100., 0., 400., 200.]));

    machine.flush(&mut host).unwrap();
    let streaks = host.layers().keys().filter(|id| (0x5c00_0000..0x5d00_0000).contains(&**id)).count();
    assert_eq!(streaks, 40, "one composed streak per particle");

    //The same operand block at another instant moves the streaks. An unknown
    //0x42 attribute marks the retained state dirty without changing it.
    let mark = Script::default().byte(0x42).string("overlay").short(99).byte(0xff).end();
    let instruction = mark.instructions()[0].clone();
    host.now = 500;
    machine.execute(&mut host, &mark, &instruction, 500).unwrap();
    machine.flush(&mut host).unwrap();
    let first = host.layers();
    host.now = 1000;
    machine.execute(&mut host, &mark, &instruction, 1000).unwrap();
    machine.flush(&mut host).unwrap();
    let later = host.layers();
    let mut moved = 0;
    for (id, layer) in &first {
        if *id >= 0x5c00_0000 && later[id]["rect"][1] != layer["rect"][1] {
            moved += 1;
        }
    }
    assert!(moved > 32, "{moved} streaks advanced with the clock");
}

#[test]
fn weather_stop_removes_the_overlay() {
    let mut host = Host::new();
    let mut machine = machine();
    let program = weather("YUKI", "overlay", 8., 1);
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    machine.flush(&mut host).unwrap();
    assert!(host.layers().keys().any(|id| *id >= 0x5c00_0000), "the weather publishes streak layers");

    //0x5C stops the named effect.
    let stop = Script::default().byte(0x5c).string("YUKI").byte(0xff).end();
    let instruction = stop.instructions()[0].clone();
    machine.execute(&mut host, &stop, &instruction, 0).unwrap();
    assert!(machine.state.layers.get("overlay").is_none(), "0x5C removes the weather layer");
    machine.flush(&mut host).unwrap();
    assert!(host.layers().keys().all(|id| *id < 0x5c00_0000), "the stopped streaks leave the frame");
}

#[test]
fn weather_disable_byte_stops_the_effect_too() {
    let mut host = Host::new();
    let mut machine = machine();
    let program = weather("YUKI", "overlay", 8., 1);
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    assert!(machine.state.layers.contains_key("overlay"));

    let program = weather("YUKI", "overlay", 8., 0);
    let instruction = program.instructions()[0].clone();
    machine.execute(&mut host, &program, &instruction, 0).unwrap();
    assert!(machine.state.layers.get("overlay").is_none(), "the disabled effect is removed");
}
