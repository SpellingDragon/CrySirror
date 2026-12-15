//! Real picture resolution and draw-list tests. Every fixture is built here
//! from hand-written container bytes and synthetic PNGs; no game data is read
//! or stored.

use std::cell::RefCell;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    FileSystem, HostServices, UploadedImage,
};
use crysirror_core::state::{ClientId, Command, Limits, Rect, SceneState};
use crysirror_image::{DecoderRegistry, ImageSurface};

use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET, VERSION,
    read_header,
};
use crysirror_srpgstudio::archive::srts::PoolSet;
use crysirror_srpgstudio::crypto::{KeySchedule, decrypt_record, derive_record_schedule};
use crysirror_srpgstudio::draw;
use crysirror_srpgstudio::event::DataSection;
use crysirror_srpgstudio::picture::{
    self, Picture, PictureLibrary,
};
use crysirror_srpgstudio::project::{
    SceneBackgroundRecord, SceneBackgrounds, TextUiRecord, UiRecord, decode_scene_backgrounds,
};
use crysirror_srpgstudio::script_js::{self, NewGameStart};

const MATERIAL: [u8; 16] = [0x5A; 16];

fn surface(width: u32, height: u32, seed: u8) -> ImageSurface {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            rgba.push(seed.wrapping_add((x * 3 + y * 5) as u8));
            rgba.push(seed.wrapping_add((x * 7) as u8));
            rgba.push(seed.wrapping_add((y * 11) as u8));
            rgba.push(0xFF);
        }
    }
    ImageSurface {
        width,
        height,
        rgba,
    }
}

fn png(width: u32, height: u32, seed: u8) -> Vec<u8> {
    crysirror_image::encode_png_uncompressed(&surface(width, height, seed)).expect("png")
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn header_bytes(groups: [u64; GROUP_TABLE_LEN], payload_end: u64) -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    bytes[0x14..0x18].copy_from_slice(&((payload_end - DATA_BASE) as u32).to_le_bytes());
    for (index, start) in groups.iter().enumerate() {
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((*start - DATA_BASE) as u32).to_le_bytes());
    }
    let name = utf16z("genndai32W");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// One offset-indexed group with one record: `{name, index, parts}` with every
/// part RC4-encrypted under its own keystream (the writer is the same
/// self-inverse record transform).
fn group_bytes(schedule: &KeySchedule, name: &str, index: u32, parts: &[Vec<u8>]) -> Vec<u8> {
    let stored: Vec<Vec<u8>> = parts
        .iter()
        .map(|part| decrypt_record(schedule, part).expect("seal synthetic part"))
        .collect();
    let name = utf16z(name);
    let mut record = (name.len() as u32).to_le_bytes().to_vec();
    record.extend_from_slice(&name);
    record.extend_from_slice(&index.to_le_bytes());
    record.extend_from_slice(&0u32.to_le_bytes());
    record.extend_from_slice(&(stored.len() as u32).to_le_bytes());
    for part in &stored {
        record.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
    for part in &stored {
        record.extend_from_slice(part);
    }
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&8u32.to_le_bytes());
    bytes.extend_from_slice(&record);
    bytes
}

/// A synthetic `data.dts`: bulk group 15 carries record 0 (`窗口`, two
/// divisions: 32x24 and 16x16) and record 1; groups 16..=34 are empty/end.
fn write_data_dts(path: &Path) -> anyhow::Result<KeySchedule> {
    let schedule = derive_record_schedule(&MATERIAL);
    let group = group_bytes(
        &schedule,
        "窗口",
        0,
        &[png(32, 24, 10), png(16, 16, 20)],
    );
    let mut groups = [0u64; GROUP_TABLE_LEN];
    let group_at = HEADER_LEN;
    let end = group_at + group.len() as u64;
    for (index, slot) in groups.iter_mut().enumerate() {
        *slot = if index <= 15 { group_at } else { end };
    }
    let mut bytes = header_bytes(groups, end);
    bytes.extend_from_slice(&group);
    std::fs::write(path, bytes)?;
    Ok(schedule)
}

fn push_runtime_record(out: &mut Vec<u8>, name: &str, id: u32, parts: &[Vec<u8>]) {
    let name = utf16z(name);
    out.extend_from_slice(&(name.len() as u32).to_le_bytes());
    out.extend_from_slice(&name);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for part in parts {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
    for part in parts {
        out.extend_from_slice(part);
    }
}

/// A minimal v10 `runtime.rts`: pool set C slot 10 record 0 (`手型光标`) and
/// pool set A slot 11 records 0/1/2 (`风景`, `游戏终结`, `片尾`); every other
/// slot points at an empty table.
fn runtime_fixture() -> Vec<u8> {
    let header = 0x90usize;
    let mut bytes = vec![0u8; header];
    bytes[..4].copy_from_slice(b"SRTS");
    bytes[4..8].copy_from_slice(&10u32.to_le_bytes());

    let empty_at = bytes.len() as u32;
    bytes.extend_from_slice(&0u32.to_le_bytes());

    let build_pool = |bytes: &mut Vec<u8>, records: &[(&str, u32, Vec<Vec<u8>>)]| -> u32 {
        let at = bytes.len() as u32;
        let mut table = (records.len() as u32).to_le_bytes().to_vec();
        let mut payload = Vec::new();
        let mut offset = 4 + 4 * records.len() as u32;
        for (name, id, parts) in records {
            table.extend_from_slice(&offset.to_le_bytes());
            let before = payload.len();
            push_runtime_record(&mut payload, name, *id, parts);
            offset += (payload.len() - before) as u32;
        }
        table.extend_from_slice(&payload);
        bytes.extend_from_slice(&table);
        at
    };

    let c_pool = build_pool(
        &mut bytes,
        &[("手型光标", 0, vec![png(48, 32, 30)])],
    );
    let a_pool = build_pool(
        &mut bytes,
        &[
            ("风景", 0, vec![png(64, 48, 40)]),
            ("游戏终结", 1, vec![png(64, 48, 50)]),
            ("片尾", 2, vec![png(64, 48, 60)]),
        ],
    );

    for set in PoolSet::ALL {
        for slot in 0..set.slots() {
            let field = set.header_offset() + 4 * usize::from(slot);
            let target = match (set, slot) {
                (PoolSet::C, 10) => c_pool,
                (PoolSet::A, 11) => a_pool,
                _ => empty_at,
            };
            bytes[field..field + 4].copy_from_slice(&target.to_le_bytes());
        }
    }
    let logical = bytes.len() as u32;
    bytes[8..12].copy_from_slice(&logical.to_le_bytes());
    bytes
}

struct Fixture {
    dir: PathBuf,
    data: PathBuf,
    runtime: Vec<u8>,
}

impl Fixture {
    fn new(name: &str) -> anyhow::Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "srpg-picture-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let data = dir.join("data.dts");
        write_data_dts(&data)?;
        Ok(Self {
            dir,
            data,
            runtime: runtime_fixture(),
        })
    }

    fn install(&self) -> anyhow::Result<()> {
        let mut file = File::open(&self.data)?;
        let header = read_header(&mut file)?;
        let schedule = derive_record_schedule(&MATERIAL);
        let mut library = PictureLibrary::new();
        library.install_data(self.data.clone(), header, schedule);
        library.install_runtime(Arc::from(self.runtime.clone().into_boxed_slice()))?;
        picture::install(Some(library));
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}


fn set_global(
    ctx: &mut boa_engine::Context,
    name: &str,
    value: boa_engine::JsValue,
) -> anyhow::Result<()> {
    ctx.global_object()
        .set(boa_engine::JsString::from(name), value, false, ctx)
        .map(|_| ())
        .map_err(|error| anyhow::anyhow!("{error}"))
}

struct PictureHost {
    uploads: Vec<(u32, String, Vec<u8>, VfsPath, ImageSurface)>,
    submitted: Vec<Vec<Command>>,
    scene: SceneState,
}

impl Default for PictureHost {
    fn default() -> Self {
        Self {
            uploads: Vec::new(),
            submitted: Vec::new(),
            scene: SceneState::default(),
        }
    }
}

impl FileSystem for PictureHost {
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

impl HostServices for PictureHost {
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
        0
    }
    fn upload_encoded_image(
        &mut self,
        _client: ClientId,
        id: u32,
        name: &str,
        bytes: &[u8],
    ) -> crysirror_core::Result<UploadedImage> {
        let surface = crysirror_srpgstudio::media::decode_image(&DecoderRegistry::default(), bytes)
            .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))?;
        let path = VfsPath::new(
            Mount::Asset,
            &format!("__crysirror/{id}-{}-{}.png", surface.width, surface.height),
        )?;
        let opaque = surface.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        self.uploads
            .push((id, name.to_string(), bytes.to_vec(), path.clone(), surface.clone()));
        Ok(UploadedImage {
            path,
            size: [surface.width, surface.height],
            opaque,
        })
    }
}

#[test]
fn srpg_picture_resolves_selector_zero_and_one_sources() -> anyhow::Result<()> {
    let fixture = Fixture::new("sources")?;
    fixture.install()?;

    let ui = UiRecord {
        id: 0,
        image: 0,
        graphics: 0,
        group: 0,
        display: String::new(),
        key: "default_window".to_string(),
    };
    let window = picture::resolve_ui_record(&ui)?.expect("selector 0 resolves");
    assert_eq!(window.name, "窗口");
    assert_eq!((window.width, window.height), (32, 24));
    assert_eq!(window.encoded.len(), png(32, 24, 10).len());

    let second = UiRecord {
        image: 0x0001_0000,
        ..ui.clone()
    };
    let crop = picture::resolve_ui_record(&second)?.expect("division 1 resolves");
    assert_eq!((crop.width, crop.height), (16, 16));
    assert_ne!(window.id, crop.id);

    let missing = UiRecord {
        graphics: 9,
        ..ui.clone()
    };
    assert!(picture::resolve_ui_record(&missing)?.is_none(), "missing index answers null");

    let bad_division = UiRecord {
        image: 0x0002_0000,
        ..ui.clone()
    };
    let error = picture::resolve_ui_record(&bad_division)
        .expect_err("division past the record's parts is named");
    assert!(format!("{error:#}").contains("division 2"), "{error:#}");

    let cursor = UiRecord {
        id: 3,
        image: 0,
        graphics: 0x0001_0000,
        group: 10,
        display: String::new(),
        key: "menu_selectCursor".to_string(),
    };
    let cursor = picture::resolve_ui_record(&cursor)?.expect("selector 1 resolves");
    assert_eq!(cursor.name, "手型光标");
    assert_eq!((cursor.width, cursor.height), (48, 32));

    let logo = UiRecord {
        graphics: 0x0002_0000,
        group: 14,
        ..ui.clone()
    };
    assert!(picture::resolve_ui_record(&logo)?.is_none(), "selector 2 answers null");

    let text_ui = TextUiRecord {
        id: 0,
        font: 0,
        color: 0,
        image_group: 0,
        image: 0,
        option: 0,
        display: String::new(),
        key: "default_window".to_string(),
    };
    let text_window = picture::resolve_text_ui_record(&text_ui)?.expect("text UI resolves");
    assert_eq!(text_window.name, "窗口");

    let text_selector_two = TextUiRecord {
        image: 0x0002_0000,
        ..text_ui.clone()
    };
    assert!(picture::resolve_text_ui_record(&text_selector_two)?.is_none());

    let tables = SceneBackgrounds {
        structure_offset: 0,
        records: vec![
            SceneBackgroundRecord {
                id: 0,
                image: 0,
                graphics: 2,
                group: 11,
                display: "タイトル背景".to_string(),
                key: "titleback".to_string(),
            },
            SceneBackgroundRecord {
                id: 1,
                image: 0,
                graphics: 0x0001_0001,
                group: 11,
                display: "ゲームオーバー背景".to_string(),
                key: "gameoverback".to_string(),
            },
            SceneBackgroundRecord {
                id: 2,
                image: 0,
                graphics: 0x0001_0002,
                group: 11,
                display: "エンディング背景".to_string(),
                key: "endingback".to_string(),
            },
        ],
    };
    script_js::install_scene_backgrounds(Some(tables));
    let mut ctx = boa_engine::Context::default();
    let controller = script_js::scene_controller(0, NewGameStart::default(), &mut ctx)?;
    set_global(&mut ctx, "__controller", controller)?;
    let name = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__controller.getSceneBackgroundImage(0).getName()",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(
        name.as_string().map(|s| s.to_std_string_escaped()),
        Some("风景".to_string())
    );
    let one = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__controller.getSceneBackgroundImage(1).getName()",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(
        one.as_string().map(|s| s.to_std_string_escaped()),
        Some("游戏终结".to_string())
    );
    let two = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__controller.getSceneBackgroundImage(2).getHeight()",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(two.as_number(), Some(48.0));
    let unknown = ctx
        .eval(boa_engine::Source::from_bytes(
            b"__controller.getSceneBackgroundImage(9) === null",
        ))
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(unknown.as_boolean(), Some(true));

    picture::install(None);
    script_js::install_scene_backgrounds(None);
    Ok(())
}

/// Evaluate one statement against a Boa context holding `__pic`.
fn with_picture_ctx<T>(
    picture: &Picture,
    f: impl FnOnce(&mut boa_engine::Context) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut ctx = boa_engine::Context::default();
    let value = draw::resolved_picture_object(&mut ctx, picture)?;
    set_global(&mut ctx, "__pic", value)?;
    let manager = draw::graphics_manager(&mut ctx)?;
    set_global(&mut ctx, "__gm", manager)?;
    f(&mut ctx)
}

fn eval(ctx: &mut boa_engine::Context, source: &str) -> anyhow::Result<boa_engine::JsValue> {
    ctx.eval(boa_engine::Source::from_bytes(source.as_bytes()))
        .map_err(|error| anyhow::anyhow!("{error}"))
}

#[test]
fn srpg_picture_draw_ops_commit_sprites_and_clear_empty_frames() -> anyhow::Result<()> {
    let fixture = Fixture::new("draw")?;
    fixture.install()?;
    let window = picture::with_library(|library| {
        library.resolve(picture::PictureSource::BulkGroup { group: 15 }, 0, 0)
    })?
    .expect("picture resolves");

    let draw = Rc::new(RefCell::new(draw::DrawState::new([640, 480])));
    let _scope = draw::lend(Rc::clone(&draw));
    let mut host = PictureHost::default();

    with_picture_ctx(&window, |ctx| {
        draw.borrow_mut().begin_frame();
        eval(ctx, "__pic.draw(5, 7)")?;
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let visuals = draw.borrow().visuals().clone();
        assert_eq!(visuals.len(), 1);
        let node = visuals.values().next().expect("one visual");
        match &node.visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                assert_eq!(
                    sprite.bounds,
                    Rect {
                        x: 5,
                        y: 7,
                        width: 32,
                        height: 24
                    }
                );
                assert_eq!(sprite.tint, crysirror_core::state::Color([255, 255, 255, 255]));
                assert_eq!(host.uploads.len(), 1);
                assert_eq!(host.uploads[0].3, sprite.asset);
                assert_eq!(host.uploads[0].4.width, 32);
                assert_eq!(host.uploads[0].4.height, 24);
                assert_eq!(host.uploads[0].2, window.encoded.as_ref());
            }
            other => panic!("expected a sprite, got {other:?}"),
        }

        // An empty frame after a committed frame submits RemoveVisual and
        // clears the visual set; the following empty frame is a no-op.
        draw.borrow_mut().begin_frame();
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        assert!(draw.borrow().visuals().is_empty());
        assert!(matches!(
            host.submitted.last().map(Vec::as_slice),
            Some([Command::RemoveVisual { .. }])
        ));
        draw.borrow_mut().begin_frame();
        assert!(!draw.borrow_mut().commit(&mut host, ClientId(1))?);

        // setAlpha stores the alpha and the sprite tint carries it.
        draw.borrow_mut().begin_frame();
        eval(ctx, "__pic.setAlpha(128); __pic.draw(0, 0)")?;
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let visuals = draw.borrow().visuals().clone();
        match &visuals.values().next().expect("one visual").visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                assert_eq!(sprite.tint, crysirror_core::state::Color([255, 255, 255, 128]));
            }
            other => panic!("expected a sprite, got {other:?}"),
        }
        eval(ctx, "__pic.setAlpha(255)")?;

        // drawParts crops the source rect out of the decoded picture.
        draw.borrow_mut().begin_frame();
        eval(ctx, "__pic.drawParts(10, 20, 8, 4, 16, 12)")?;
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let visuals = draw.borrow().visuals().clone();
        let crop_upload = host.uploads.last().expect("crop upload");
        assert_eq!((crop_upload.4.width, crop_upload.4.height), (16, 12));
        let source = surface(32, 24, 10);
        let pixel_at = |surface: &ImageSurface, x: u32, y: u32| -> Vec<u8> {
            let start = ((y * surface.width + x) * 4) as usize;
            surface.rgba[start..start + 4].to_vec()
        };
        assert_eq!(pixel_at(&crop_upload.4, 0, 0), pixel_at(&source, 8, 4));
        assert_eq!(pixel_at(&crop_upload.4, 15, 11), pixel_at(&source, 23, 15));
        match &visuals.values().next().expect("one visual").visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                assert_eq!(
                    sprite.bounds,
                    Rect {
                        x: 10,
                        y: 20,
                        width: 16,
                        height: 12
                    }
                );
            }
            other => panic!("expected a sprite, got {other:?}"),
        }

        // drawStretch / drawStretchParts scale the target and crop the source.
        draw.borrow_mut().begin_frame();
        eval(ctx, "__pic.drawStretch(0, 0, 64, 48)")?;
        eval(
            ctx,
            "__pic.drawStretchParts(0, 0, 64, 48, 8, 4, 16, 12)",
        )?;
        assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
        let bounds: Vec<Rect> = draw
            .borrow()
            .visuals()
            .values()
            .filter_map(|node| match &node.visual {
                crysirror_core::state::Visual::Sprite(sprite) => Some(sprite.bounds),
                _ => None,
            })
            .collect();
        assert_eq!(bounds.len(), 2);
        assert!(bounds.iter().all(|rect| *rect == Rect { x: 0, y: 0, width: 64, height: 48 }));
        assert!(host.uploads.iter().any(|upload| upload.4.width == 16 && upload.4.height == 12));
        Ok(())
    })?;
    picture::install(None);
    Ok(())
}

#[test]
fn srpg_scroll_background_cache_stretch_fills_game_area() -> anyhow::Result<()> {
    let fixture = Fixture::new("scroll")?;
    fixture.install()?;
    script_js::install_scene_backgrounds(Some(SceneBackgrounds {
        structure_offset: 0,
        records: vec![SceneBackgroundRecord {
            id: 0,
            image: 0,
            graphics: 2,
            group: 11,
            display: "タイトル背景".to_string(),
            key: "titleback".to_string(),
        }],
    }));
    let mut ctx = boa_engine::Context::default();
    let controller = script_js::scene_controller(0, NewGameStart::default(), &mut ctx)?;
    set_global(&mut ctx, "__controller", controller)?;
    let picture = eval(
        &mut ctx,
        "__controller.getSceneBackgroundImage(0)",
    )?;
    set_global(&mut ctx, "__titlePic", picture)?;
    let manager = draw::graphics_manager(&mut ctx)?;
    set_global(&mut ctx, "__gm", manager)?;

    let draw = Rc::new(RefCell::new(draw::DrawState::new([640, 480])));
    let _scope = draw::lend(Rc::clone(&draw));
    let mut host = PictureHost::default();
    draw.borrow_mut().begin_frame();
    eval(
        &mut ctx,
        "var cache = __gm.createCacheGraphics(__titlePic.getWidth(), __titlePic.getHeight()); \
         __gm.setRenderCache(cache); \
         __titlePic.draw(0, 0); \
         __gm.resetRenderCache(); \
         __cache = cache;",
    )?;
    assert!(
        draw.borrow().visuals().is_empty(),
        "the cached picture draw stays inside the cache"
    );
    eval(
        &mut ctx,
        "__cache.drawStretchParts(0, 0, 640, 480, 0, 0, __titlePic.getWidth(), __titlePic.getHeight())",
    )?;
    assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
    let visuals = draw.borrow().visuals().clone();
    assert_eq!(visuals.len(), 1);
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Sprite(sprite) => {
            assert_eq!(
                sprite.bounds,
                Rect {
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480
                }
            );
            let upload = host.uploads.last().expect("picture upload");
            assert_eq!((upload.4.width, upload.4.height), (64, 48));
            assert_eq!(upload.3, sprite.asset);
        }
        other => panic!("expected a sprite, got {other:?}"),
    }

    // cache.draw shifts a picture op by its arguments.
    draw.borrow_mut().begin_frame();
    eval(&mut ctx, "__cache.draw(12, 14)")?;
    assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
    let visuals = draw.borrow().visuals().clone();
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Sprite(sprite) => {
            assert_eq!(
                sprite.bounds,
                Rect {
                    x: 12,
                    y: 14,
                    width: 64,
                    height: 48
                }
            );
        }
        other => panic!("expected a sprite, got {other:?}"),
    }
    picture::install(None);
    script_js::install_scene_backgrounds(None);
    Ok(())
}

/// One scene background table record in the section grammar:
/// `{id, image, graphics, group, display text, key text}`.
fn scene_record(id: u32, graphics: u32, group: u32, display: &str, key: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [id, 0, graphics, group] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    for text in [display, key] {
        let unit: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        bytes.extend_from_slice(&(unit.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&unit);
    }
    bytes
}

#[test]
fn srpg_scene_background_table_decodes_synthetic_section() -> anyhow::Result<()> {
    let mut body = MATERIAL.to_vec();
    body.extend_from_slice(&238u32.to_le_bytes());
    body.extend_from_slice(&[0u8; 8]);
    let records = [
        scene_record(0, 2, 11, "タイトル背景", "titleback"),
        scene_record(1, 0x0001_0001, 11, "ゲームオーバー背景", "gameoverback"),
        scene_record(2, 0x0001_0002, 11, "エンディング背景", "endingback"),
    ];
    body.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for record in &records {
        body.extend_from_slice(record);
    }
    let section = DataSection::open(body, &MATERIAL)?;
    let table = decode_scene_backgrounds(&section)?;
    assert_eq!(table.records.len(), 3);
    assert_eq!(table.record_for_scene(0).map(|r| r.key.as_str()), Some("titleback"));
    assert_eq!(table.record_for_scene(1).map(|r| r.key.as_str()), Some("gameoverback"));
    assert_eq!(table.record_for_scene(2).map(|r| r.key.as_str()), Some("endingback"));
    assert!(table.record_for_scene(3).is_none());

    let empty = DataSection::open({
        let mut bytes = MATERIAL.to_vec();
        bytes.extend_from_slice(&238u32.to_le_bytes());
        bytes
    }, &MATERIAL)?;
    let error = decode_scene_backgrounds(&empty).expect_err("a section without the table is named");
    assert!(
        format!("{error:#}").contains("SATD-srpgstudio-scene-table"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn srpg_picture_selector_two_answers_null() -> anyhow::Result<()> {
    let fixture = Fixture::new("selector-two")?;
    fixture.install()?;
    let ui = UiRecord {
        id: 29,
        image: 0,
        graphics: 0x0002_0000,
        group: 14,
        display: "ゲームロゴ".to_string(),
        key: "gamelogo_frame".to_string(),
    };
    assert!(picture::resolve_ui_record(&ui)?.is_none());
    let text_ui = TextUiRecord {
        id: 0,
        font: 0,
        color: 0,
        image_group: 0,
        image: 0x0002_0000,
        option: 2,
        display: "見出し".to_string(),
        key: "openingcommand_title".to_string(),
    };
    assert!(picture::resolve_text_ui_record(&text_ui)?.is_none());
    Ok(())
}

#[test]
fn srpg_picture_out_of_range_division_rejected() -> anyhow::Result<()> {
    let fixture = Fixture::new("division-range")?;
    fixture.install()?;
    let ui = UiRecord {
        id: 0,
        image: 0x0002_0000,
        graphics: 0,
        group: 0,
        display: String::new(),
        key: "default_window".to_string(),
    };
    let error = picture::resolve_ui_record(&ui)
        .expect_err("an out-of-range picture division is a named error");
    assert!(format!("{error:#}").contains("division 2"), "{error:#}");
    Ok(())
}
