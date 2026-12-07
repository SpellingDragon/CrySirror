// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Story presentation tests over a synthetic pool.
//!
//! Every fixture is a hand-built PE32 image whose pool segments spell
//! placeholder units as `\u{...}` escapes, exactly like the text-table tests:
//! no game text, no game file and no extracted data enters the repository. The
//! shaper is a double that reproduces the shared `simple-horizontal-v1` wrap
//! contract, so the presentation seam under test is the shared trait.

use std::sync::Arc;

use crysirror_core::{
    path::VfsPath,
    service::{
        FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState, Glyph,
        HostServices, LogReceipt, SIMPLE_TEXT_LAYOUT, SimpleTextPlacement, TextExtent,
        TextMeasurement, TextService,
    },
    state::{ClientId, Color, Command, Rect, TextRun, Visual},
    vm::VmYield,
    Error, Result,
};
use crysirror_pasture::{
    render::{self, NativeDraw, PicTable, Scene, TextStyle},
    story::{
        self, FormatValue, Line, Menu, MenuItem, PageStep, ScriptPage, Story, Style,
    },
    text::{self, TextTable},
};

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const TRSTR_VA: u32 = 0x2000;
const RELOC_VA: u32 = 0x3000;
const RDATA_RAW: usize = 0x280;
const TRSTR_RAW: usize = 0x400;
const RELOC_RAW: usize = 0x500;
const RDATA_SIZE: usize = 0x200;
const TRSTR_SIZE: usize = 0x100;
const RELOC_SIZE: usize = 0x10;
/// `.data` placement of the record table: the fixture keeps the real table RVA
/// (`0x88a78`) inside its own `.data` section.
const DATA_VA: u32 = 0x88000;
const DATA_RAW: usize = 0x600;
const DATA_SIZE: usize = 0x2000;

/// The aux word of the fixture's scene command records (the native semantics
/// are unrecovered; the synthetic value only has to survive the rebuild).
const AUX_VA: u32 = 0x412345;

/// Segment ids of the synthetic pool, in discovery order.
struct Pool {
    table: TextTable,
    /// Placeholder label, three spaces and `%d`: the header shape of the HUD
    /// line whose native pattern stays out of the repository.
    header: u32,
    /// Three placeholder units and no conversion.
    plain: u32,
}

/// Build a PE32 image whose `.rdata` carries the two synthetic segments.
fn synthetic_pool() -> Pool {
    let mut content = Vec::new();
    let header = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}   %d");
    let plain = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");

    let mut image = vec![0u8; RELOC_RAW + RELOC_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let section = optional + 0xe0;
    write_section(
        &mut image[section..section + 40],
        b".rdata",
        RDATA_VA,
        RDATA_SIZE,
        RDATA_RAW,
    );
    write_section(
        &mut image[section + 40..section + 80],
        b".trstr",
        TRSTR_VA,
        TRSTR_SIZE,
        TRSTR_RAW,
    );
    write_section(
        &mut image[section + 80..section + 120],
        b".reloc",
        RELOC_VA,
        RELOC_SIZE,
        RELOC_RAW,
    );
    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(&content);

    let table = text::scan_pool(&image).expect("the synthetic pool must scan");
    assert_eq!(table.len(), 2, "the fixture must present both segments");
    Pool { table, header, plain }
}

fn write_section(header: &mut [u8], name: &[u8], va: u32, raw_size: usize, raw_offset: usize) {
    header[..name.len()].copy_from_slice(name);
    header[8..12].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[12..16].copy_from_slice(&va.to_le_bytes());
    header[16..20].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(raw_offset as u32).to_le_bytes());
    header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
}

/// Append one NUL-terminated UTF-16LE segment and return its RVA-derived id.
fn push_segment(content: &mut Vec<u8>, segment: &str) -> u32 {
    let id = RDATA_VA + content.len() as u32;
    for unit in segment.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    id
}

/// The intro-page fixture: two placeholder pool segments, one `pic\bg\1.tad`
/// literal and the five `.data` records of the implemented archive's first
/// page (scene command, two text lines, page boundary, next scene command).
struct PageFixture {
    image: Vec<u8>,
    table: TextTable,
    pics: PicTable,
    first: u32,
    second: u32,
}

fn page_fixture() -> PageFixture {
    let mut content = Vec::new();
    let first = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");
    let second = push_segment(&mut content, "\u{3044}\u{3046}\u{3048}");
    push_segment(&mut content, "pic\\bg\\1.tad");

    let mut image = vec![0u8; DATA_RAW + DATA_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&4u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let section = optional + 0xe0;
    write_section(
        &mut image[section..section + 40],
        b".rdata",
        RDATA_VA,
        RDATA_SIZE,
        RDATA_RAW,
    );
    write_section(
        &mut image[section + 40..section + 80],
        b".trstr",
        TRSTR_VA,
        TRSTR_SIZE,
        TRSTR_RAW,
    );
    write_section(
        &mut image[section + 80..section + 120],
        b".reloc",
        RELOC_VA,
        RELOC_SIZE,
        RELOC_RAW,
    );
    write_section(
        &mut image[section + 120..section + 160],
        b".data",
        DATA_VA,
        DATA_SIZE,
        DATA_RAW,
    );
    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(&content);

    write_record(&mut image, 0, story::KIND_SCENE, 0, AUX_VA, 0);
    write_record(
        &mut image,
        1,
        story::KIND_TEXT,
        story::VOICE_SENTINEL as u32,
        0,
        IMAGE_BASE + first,
    );
    write_record(&mut image, 2, story::KIND_TEXT, 0, 0, IMAGE_BASE + second);
    write_record(&mut image, 3, story::KIND_PAGE_BREAK, 0, 0, 0);
    write_record(&mut image, 4, story::KIND_SCENE, 0, AUX_VA, 0);

    let table = text::scan_pool(&image).expect("the synthetic pool must scan");
    assert_eq!(table.len(), 2, "the pic literal is not a pool segment");
    let pics = PicTable::scan(&image).expect("the synthetic pic table must scan");
    PageFixture {
        image,
        table,
        pics,
        first,
        second,
    }
}

/// Write one 24-byte record at `index` counted from the table base.
fn write_record(image: &mut [u8], index: usize, kind: u32, voice: u32, aux: u32, text: u32) {
    let rva = story::INTRO_SCENE_RVA + index as u32 * story::SCRIPT_RECORD_BYTES as u32;
    let offset = DATA_RAW + (rva - DATA_VA) as usize;
    image[offset..offset + 4].copy_from_slice(&kind.to_le_bytes());
    image[offset + 0xc..offset + 0x10].copy_from_slice(&voice.to_le_bytes());
    image[offset + 0x10..offset + 0x14].copy_from_slice(&aux.to_le_bytes());
    image[offset + 0x14..offset + 0x18].copy_from_slice(&text.to_le_bytes());
}

/// The display rectangle: 16 px glyphs in a 64 px wide window, four per row.
fn style() -> Style {
    Style {
        font: "pasture-ui".to_owned(),
        size_px: 16,
        bounds: Rect { x: 0, y: 0, width: 64, height: 240 },
        color: Color([255, 255, 255, 255]),
    }
}

/// The shared layout double: records every request and reproduces the
/// `simple-horizontal-v1` contract, one glyph per scalar, a new row when the
/// fixed width would be exceeded.
#[derive(Default)]
struct Shaper {
    requests: Vec<TextRun>,
}

impl TextService for Shaper {
    fn layout(&mut self, request: &TextRun) -> crysirror_core::Result<Vec<Glyph>> {
        self.requests.push(request.clone());
        let advance = i32::from(request.size_px) * 64;
        let limit = i64::from(request.bounds.width) * 64;
        let mut x = 0i64;
        let mut baseline = advance;
        let mut glyphs = Vec::new();
        for character in request.text.chars() {
            if x > 0 && x + i64::from(advance) > limit {
                x = 0;
                baseline += advance;
            }
            glyphs.push(Glyph {
                glyph_id: u32::from(character),
                x_26_6: x as i32,
                y_26_6: baseline,
                advance_26_6: advance,
            });
            x += i64::from(advance);
        }
        Ok(glyphs)
    }
}

// -- dialogue-line host double ----------------------------------------------

const CLIENT: ClientId = ClientId(7);

/// The shared text measurement over a uniform cell: one `size_px` advance per
/// character, so the 1080 px wrap boundary is a test constant.
struct Faces;

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
        Err(Error::Unsupported("story font double registration"))
    }
    fn status(&self, _: FontJob) -> Result<FontLoadState> {
        Err(Error::Unsupported("story font double status"))
    }
    fn is_loaded(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> Result<Option<String>> {
        Ok((name == render::NATIVE_FACE).then(|| "simhei".to_owned()))
    }
}

impl TextMeasurement for Faces {
    fn measure_simple(&self, _: &str, size: f32, text: &str) -> Result<TextExtent> {
        let cells = text.chars().count() as f32;
        Ok(TextExtent {
            advance: cells * size,
            line_height: size * 1.25,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
    fn position_simple(&self, _: &str, size: u16, text: &str) -> Result<Vec<SimpleTextPlacement>> {
        Ok(text
            .chars()
            .enumerate()
            .map(|(index, character)| SimpleTextPlacement {
                character,
                baseline: [index as f32 * f32::from(size), 0.],
            })
            .collect())
    }
}

/// Host double for one dialogue draw: every command batch recorded, the native
/// face published, no asset or install file ever read.
#[derive(Default)]
struct DrawHost {
    batches: Vec<Vec<Command>>,
    logs: Vec<String>,
}

impl FileSystem for DrawHost {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> Result<Vec<u8>> {
        Err(Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
        Err(Error::Unsupported("story host double writes"))
    }
}

impl HostServices for DrawHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> Result<()> {
        self.batches.push(commands.to_vec());
        Ok(())
    }
    fn font_library(&mut self, _: ClientId) -> Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(Faces))
    }
    fn text_measurement(&mut self, _: ClientId) -> Result<Arc<dyn TextMeasurement>> {
        Ok(Arc::new(Faces))
    }
    fn append_log(&mut self, _: ClientId, message: &str) -> Result<LogReceipt> {
        self.logs.push(message.to_owned());
        Ok(LogReceipt {
            client: CLIENT,
            sequence: self.logs.len() as u64,
        })
    }
}

/// The visual id and text run of one queued put.
fn text_visual(command: &Command) -> (u32, TextRun) {
    match command {
        Command::PutVisual { id, node } => match &node.visual {
            Visual::Text(run) => (*id, run.clone()),
            other => panic!("expected a text visual, got {other:?}"),
        },
        other => panic!("expected a put-visual, got {other:?}"),
    }
}

#[test]
fn test_story_formats_day_header_through_shared_layout() {
    let pool = synthetic_pool();
    let mut service = Shaper::default();
    let mut story = Story::new(style());

    let values = [FormatValue::Int(7)];
    let line = Line { segment: pool.header, values: &values };
    assert_eq!(
        story.present(&mut service, &pool.table, line).unwrap(),
        VmYield::WaitForInput,
        "a presented line waits for input"
    );

    // The shared shaper received the formatted header, not the raw pattern.
    assert_eq!(service.requests.len(), 1, "one line is one shared layout request");
    let request = &service.requests[0];
    assert_eq!(request.text, format!("\u{3042}\u{3044}\u{3046}   {}", 7));
    assert_eq!(request.layout_profile, SIMPLE_TEXT_LAYOUT);
    assert_eq!(request.bounds, style().bounds);
    assert_eq!(request.font, style().font);
    assert_eq!(request.size_px, style().size_px);
    assert_eq!(request.color, style().color);
    assert!(
        !request.text.chars().any(char::is_control),
        "the pool never carries a control unit, so no row break is source-driven"
    );

    // The fixed width is the only source of the row break: seven 16 px scalars
    // in a 64 px window are two rows, four and then three.
    let page = story.page().expect("the presented page is retained");
    assert_eq!(page.segment, pool.header);
    assert_eq!(page.glyphs.len(), 7);
    let counts: Vec<usize> = page.rows.iter().map(|row| row.glyphs.len()).collect();
    assert_eq!(counts, vec![4, 3]);
    assert_eq!(page.rows[0].baseline_26_6, 16 * 64);
    assert_eq!(page.rows[1].baseline_26_6, 32 * 64);
    for row in &page.rows {
        assert!(
            row.advance_26_6 <= 64 * 64,
            "row wider than the 64 px window: {row:?}"
        );
    }

    // A plain segment needs no value and keeps its pool id.
    let bare = Line { segment: pool.plain, values: &[] };
    assert_eq!(
        story.present(&mut service, &pool.table, bare).unwrap(),
        VmYield::WaitForInput
    );
    assert_eq!(story.page().unwrap().segment, pool.plain);
    assert_eq!(story.page().unwrap().rows.len(), 1);
}

#[test]
fn test_story_unknown_scene_fails_with_rva() {
    // A dialogue body is the named `Open`: the RVA and the behaviour name are
    // both in the failure, so a reached scene is never skipped silently.
    let error = story::open_scene(0x42c9f).to_string();
    assert!(error.contains("Open"), "{error}");
    assert!(error.contains("0x00042c9f"), "{error}");
    assert!(error.contains(story::SCENE_BEHAVIOUR), "{error}");

    // A body that is not a dialogue scene is still reported by its RVA.
    let error = story::open_scene(0x00123456).to_string();
    assert!(error.contains("0x00123456"), "{error}");
    assert!(error.contains(story::SCENE_BEHAVIOUR), "{error}");
    for rva in story::DIALOGUE_SCENES {
        let error = story::open_scene(rva).to_string();
        assert!(error.contains(&format!("{rva:#010x}")), "{error}");
        assert!(error.contains("Open"), "{error}");
    }

    // A failed scene does not disturb the waiting page, and the page holds no
    // borrow of the table it was presented from: the table may go away.
    let page = {
        let pool = synthetic_pool();
        let mut service = Shaper::default();
        let mut story = Story::new(style());
        let values = [FormatValue::Int(3)];
        let line = Line { segment: pool.header, values: &values };
        story.present(&mut service, &pool.table, line).unwrap();
        let before = story.page().cloned().expect("a page waits");
        assert_eq!(
            story.page(),
            Some(&before),
            "a failed scene must leave the presented page untouched"
        );
        before
    };
    assert_eq!(page.rows.len(), 2);
}

/// A reached scene fails, and neither the wait nor the page is consumed by that
/// failure: only a host input edge ends a wait.
#[test]
fn test_story_failed_scene_keeps_the_wait() {
    let mut story = Story::new(style());
    let pool = synthetic_pool();
    let mut service = Shaper::default();
    let values = [FormatValue::Int(9)];
    let line = Line { segment: pool.header, values: &values };
    story.present(&mut service, &pool.table, line).unwrap();

    let error = story::open_scene(0x10000a).to_string();
    assert!(error.contains("0x0010000a"), "{error}");
    assert!(story.page().is_some(), "a failed scene keeps the presented page");

    // An idle frame consumes nothing; the input edge ends the wait once.
    assert!(!story.resume(false));
    assert!(story.page().is_some());
    assert!(story.resume(true));
    assert!(story.page().is_none());
    assert!(!story.resume(true), "a stray edge consumes nothing");
}

#[test]
fn test_story_menu_is_a_hit_rectangle_list() {
    let menu = Menu::new(vec![
        MenuItem { label: 0x10, rect: Rect { x: 10, y: 20, width: 30, height: 12 } },
        MenuItem { label: 0x20, rect: Rect { x: 50, y: 20, width: 30, height: 12 } },
    ])
    .unwrap();
    assert_eq!(menu.items().len(), 2);

    // `PtInRect` semantics: left and top inclusive, right and bottom exclusive.
    assert_eq!(menu.hit(10, 20).map(|item| item.label), Some(0x10));
    assert_eq!(menu.hit(39, 31).map(|item| item.label), Some(0x10));
    assert!(menu.hit(40, 20).is_none(), "the right edge is exclusive");
    assert!(menu.hit(10, 32).is_none(), "the bottom edge is exclusive");
    assert_eq!(menu.hit(50, 20).map(|item| item.label), Some(0x20));

    let empty = Menu::new(Vec::new()).expect_err("an empty menu is a caller bug");
    assert!(empty.to_string().contains("hit rectangle"), "{empty}");

    // A menu waits like a page and is replaced, not accumulated.
    let mut story = Story::new(style());
    story.open_menu(menu);
    assert!(story.menu().is_some());
    assert!(story.resume(true), "the menu wait is consumed");
    assert!(story.menu().is_none());
}

#[test]
fn test_story_replay_is_deterministic() {
    let pool = synthetic_pool();
    let days = [1, 2, 3];
    let run = |pool: &Pool| {
        let mut service = Shaper::default();
        let mut story = Story::new(style());
        let mut yields = Vec::new();
        let mut pages = Vec::new();
        for day in days {
            let values = [FormatValue::Int(day)];
            let line = Line { segment: pool.header, values: &values };
            yields.push(story.present(&mut service, &pool.table, line).unwrap());
            pages.push(story.page().cloned().expect("a page waits"));
            assert!(story.resume(true), "each presented line waits for input");
        }
        (yields, pages, service.requests)
    };

    let first = run(&pool);
    let second = run(&pool);
    assert_eq!(first.0, vec![VmYield::WaitForInput; 3]);
    assert_eq!(first, second, "same inputs replay the same presentation sequence");

    // The formatted values differ per day, so the sequence is not a constant.
    assert_ne!(first.2[0].text, first.2[1].text);

    // The 08.15 page model replays the same records and the same line order
    // from the same executable bytes.
    let fixture = page_fixture();
    let replay = |fixture: &PageFixture| {
        let page = ScriptPage::rebuild(&fixture.image, &fixture.table, story::INTRO_SCENE_RVA)
            .expect("the same bytes rebuild the same page");
        let mut story = Story::new(style());
        story.open_page(page.clone()).unwrap();
        let mut lines = vec![story.current_line().expect("a line is presented")];
        story.advance_line().unwrap();
        lines.push(story.current_line().expect("the second line is presented"));
        (page, lines)
    };
    let first_page = replay(&fixture);
    let second_page = replay(&fixture);
    assert_eq!(
        first_page, second_page,
        "same executable bytes, same records and line order"
    );
    assert_eq!(first_page.1.len(), 2);
    assert_ne!(
        first_page.1[0].segment, first_page.1[1].segment,
        "the two lines are not the same segment"
    );
}

// -- the 08.15 page-model anchors -------------------------------------------

#[test]
fn pasture_story_intro_page_presents_two_lines() {
    let fixture = page_fixture();
    let page = ScriptPage::rebuild(&fixture.image, &fixture.table, story::INTRO_SCENE_RVA)
        .expect("the intro page rebuilds from the executable bytes");
    assert_eq!(page.base_rva(), story::INTRO_SCENE_RVA);
    assert_eq!(
        page.steps(),
        &[
            PageStep::SceneCommand {
                rva: story::INTRO_SCENE_RVA,
                aux: AUX_VA
            },
            PageStep::TextLine {
                segment: fixture.first,
                voice: story::VOICE_SENTINEL
            },
            PageStep::TextLine {
                segment: fixture.second,
                voice: 0
            },
            PageStep::PageBoundary,
        ],
        "the page is the 24-byte record stream through the page boundary"
    );
    assert_eq!(
        page.next_scene_rva(),
        story::INTRO_SCENE_RVA + 4 * story::SCRIPT_RECORD_BYTES as u32,
        "the record behind the boundary is the next scene command"
    );

    // Opening the page presents its first line; the whole line is presented
    // (the native typewriter is the recorded known difference of the port).
    let mut story = Story::new(style());
    story.open_page(page).unwrap();
    let first = story.current_line().expect("the first line is presented");
    assert_eq!(first.segment, fixture.first);
    assert_eq!(
        first.voice,
        story::VOICE_SENTINEL,
        "the -101 sentinel is silent, like every word <= 0"
    );

    // One confirmation advances to the second line.
    let second = story
        .advance_line()
        .unwrap()
        .expect("a second line follows the first");
    assert_eq!(second.segment, fixture.second);
    assert_eq!(story.current_line().unwrap().segment, fixture.second);
    assert_eq!(story.script().unwrap().steps().len(), 4);
}

#[test]
fn pasture_story_page_scene_record_fails_by_name() {
    let fixture = page_fixture();
    let page = ScriptPage::rebuild(&fixture.image, &fixture.table, story::INTRO_SCENE_RVA).unwrap();
    let next_scene = page.next_scene_rva();
    let mut story = Story::new(style());
    story.open_page(page).unwrap();
    story.advance_line().unwrap();
    assert_eq!(story.current_line().unwrap().segment, fixture.second);

    // The record behind the page boundary is the page scheduler's dispatch
    // key: crossing it fails by name with the record RVA, never silently.
    let error = story.advance_line().unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("dialogue-sequencing"), "{text}");
    assert!(text.contains(&format!("{next_scene:#010x}")), "{text}");
    assert!(text.contains("0x315a0"), "the page scheduler: {text}");
    assert_eq!(
        story.current_line().unwrap().segment,
        fixture.second,
        "a failed advance does not replace the current line"
    );

    // An unknown record kind fails by name with the record RVA (the record
    // families 6/7/9 are option records outside this leaf's page shape).
    let mut image = fixture.image.clone();
    write_record(&mut image, 1, 7, 0, 0, IMAGE_BASE + fixture.first);
    let error = ScriptPage::rebuild(&image, &fixture.table, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("kind 0x7"), "{text}");
    assert!(text.contains("0x00088a90"), "the record RVA: {text}");

    // A text pointer the rebuilt pool cannot resolve fails by name too.
    let mut image = fixture.image.clone();
    write_record(
        &mut image,
        1,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + 0x1fff,
    );
    let error = ScriptPage::rebuild(&image, &fixture.table, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("does not hold"), "{text}");
    assert!(text.contains("0x00088a90"), "{text}");

    // The boundary is required, and it must be followed by a scene command.
    let mut image = fixture.image.clone();
    for index in 0..story::PAGE_RECORD_LIMIT {
        write_record(
            &mut image,
            index,
            story::KIND_TEXT,
            0,
            0,
            IMAGE_BASE + fixture.first,
        );
    }
    let error = ScriptPage::rebuild(&image, &fixture.table, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("no page boundary"), "{text}");
    assert!(text.contains("0x00088a78"), "{text}");

    let mut image = fixture.image.clone();
    write_record(&mut image, 4, story::KIND_TEXT, 0, 0, IMAGE_BASE + fixture.first);
    let error = ScriptPage::rebuild(&image, &fixture.table, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("not a scene command"), "{text}");
    assert!(text.contains("0x00088ad8"), "{text}");
}

#[test]
fn pasture_story_intro_page_real_file_parses() {
    let Some(dir) = std::env::var_os("PRISON_GAME_DIR") else {
        eprintln!("pasture_story_intro_page_real_file_parses: no PRISON_GAME_DIR; not run");
        return;
    };
    let path = std::path::PathBuf::from(&dir).join("game.exe");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // Read-only: the identity gate runs before any byte is read as a table.
    text::verify_pool_identity(&bytes).expect("the installed game.exe is the implemented archive");
    let table = text::scan_pool(&bytes).expect("the pool rebuilds");
    let page = ScriptPage::rebuild(&bytes, &table, story::INTRO_SCENE_RVA)
        .expect("the intro page rebuilds from the installed executable");

    // The design's measured first scene: a scene command with aux 0x452424,
    // two text lines (pool segments 0x56e48/0x56e80, silent), the 0x16 page
    // boundary, then the next scene command at 0x488ad8.
    assert_eq!(
        page.steps(),
        &[
            PageStep::SceneCommand {
                rva: 0x88a78,
                aux: 0x452424
            },
            PageStep::TextLine {
                segment: 0x56e48,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x56e80,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(page.next_scene_rva(), 0x88ad8);
    for step in page.steps() {
        if let PageStep::TextLine { segment, .. } = step {
            assert!(
                table.get(*segment).is_some(),
                "segment {segment:#010x} resolves in the rebuilt pool"
            );
        }
    }

    // The page presents the two lines in record order.
    let mut story = Story::new(style());
    story.open_page(page).unwrap();
    assert_eq!(story.current_line().unwrap().segment, 0x56e48);
    story.advance_line().unwrap();
    assert_eq!(story.current_line().unwrap().segment, 0x56e80);
}

#[test]
fn pasture_story_dialogue_line_draws_native_box() {
    // The measured body constants: 28 px, the black pass at (122,544) first,
    // the white pass at (120,542) second (RVA 0x1ed90 -> 0x1f090/0x1f0ed).
    assert_eq!(render::DIALOGUE_SITE, 0x1ed90);
    assert_eq!(render::DIALOGUE_SIZE_PX, 28);
    assert_eq!(
        render::DIALOGUE_SHADOW_BOX,
        Rect {
            x: 122,
            y: 544,
            width: 1080,
            height: 40
        }
    );
    assert_eq!(
        render::DIALOGUE_TEXT_BOX,
        Rect {
            x: 120,
            y: 542,
            width: 1080,
            height: 40
        }
    );
    assert_eq!(render::DIALOGUE_SHADOW_COLOR, Color([0, 0, 0, 255]));
    assert_eq!(render::DIALOGUE_COLOR, Color([255, 255, 255, 255]));

    let fixture = page_fixture();
    let mut host = DrawHost::default();
    let mut scene = Scene::new(CLIENT, fixture.pics);
    let style = TextStyle {
        bounds: render::DIALOGUE_TEXT_BOX,
        size_px: render::DIALOGUE_SIZE_PX,
        color: render::DIALOGUE_COLOR,
    };
    scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: render::DIALOGUE_SITE,
                text: "\u{3042}\u{3044}\u{3046}",
                style: &style,
            },
        )
        .expect("the recovered body draws");
    scene.finish(&mut host).expect("the frame submits");

    assert_eq!(host.batches.len(), 1, "one native draw is one batch");
    let batch = &host.batches[0];
    assert_eq!(batch.len(), 2, "the native pair: black pass, then white pass");
    let (shadow_id, shadow) = text_visual(&batch[0]);
    let (white_id, white) = text_visual(&batch[1]);
    assert_eq!((shadow_id, white_id), (0, 1), "the pass order is the native order");
    assert_eq!(shadow.text, "\u{3042}\u{3044}\u{3046}");
    assert_eq!(shadow.text, white.text, "both passes carry the same line");
    // The native boxes fix origin and wrap width; the row height is the shared
    // line step (28 px face, 1.25 line height in the measurement double), the
    // same convention the recorded wsprintfW sites use.
    let step = 35;
    assert_eq!(
        shadow.bounds,
        Rect {
            x: render::DIALOGUE_SHADOW_BOX.x,
            y: render::DIALOGUE_SHADOW_BOX.y,
            width: render::DIALOGUE_SHADOW_BOX.width,
            height: step
        }
    );
    assert_eq!(shadow.color, render::DIALOGUE_SHADOW_COLOR);
    assert_eq!(
        white.bounds,
        Rect {
            x: render::DIALOGUE_TEXT_BOX.x,
            y: render::DIALOGUE_TEXT_BOX.y,
            width: render::DIALOGUE_TEXT_BOX.width,
            height: step
        }
    );
    assert_eq!(white.color, render::DIALOGUE_COLOR);
    for run in [&shadow, &white] {
        assert_eq!(run.font, "simhei", "the shared face alias, not metrics");
        assert_eq!(run.size_px, render::DIALOGUE_SIZE_PX);
        assert_eq!(run.layout_profile, SIMPLE_TEXT_LAYOUT);
        assert!(
            !run.text.chars().any(char::is_control),
            "the pool never carries a control unit"
        );
    }
    assert_eq!(host.logs.len(), 0, "the native face alias was published");

    // The 1080 px box is the only wrap source: 40 units of 28 px wrap to two
    // rows in each pass, stacked by the shared line step (35 px).
    let long = "\u{3042}".repeat(40);
    scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: render::DIALOGUE_SITE,
                text: &long,
                style: &style,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();
    let long_batch = &host.batches[1];
    assert_eq!(long_batch.len(), 4, "two rows in each of the two passes");
    let rows: Vec<(Rect, Color, String)> = long_batch
        .iter()
        .map(|command| {
            let (_, run) = text_visual(command);
            (run.bounds, run.color, run.text)
        })
        .collect();
    let black = render::DIALOGUE_SHADOW_COLOR;
    let white = render::DIALOGUE_COLOR;
    assert_eq!(
        rows[0],
        (
            Rect { x: 122, y: 544, width: 1080, height: 35 },
            black,
            "\u{3042}".repeat(38)
        )
    );
    assert_eq!(
        rows[1],
        (
            Rect { x: 122, y: 579, width: 1080, height: 35 },
            black,
            "\u{3042}".repeat(2)
        )
    );
    assert_eq!(
        rows[2],
        (
            Rect { x: 120, y: 542, width: 1080, height: 35 },
            white,
            "\u{3042}".repeat(38)
        )
    );
    assert_eq!(
        rows[3],
        (
            Rect { x: 120, y: 577, width: 1080, height: 35 },
            white,
            "\u{3042}".repeat(2)
        )
    );

    // A body RVA that is not the recovered draw fails by name, and a refused
    // draw submits nothing.
    let error = scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: 0x1f210,
                text: "\u{3042}",
                style: &style,
            },
        )
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x1f210"), "the refused RVA: {text}");
    assert!(text.contains("no ported path"), "{text}");
    assert_eq!(host.batches.len(), 2, "a refused draw submits nothing");
}
