// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The five-screen examination flow (`0xc060` update, `0xb` screen state) over
//! the synthetic rules state. Every fixture is synthetic; the native geometry
//! and RVAs are the ones `src/examination.rs` cites.

use crysirror_core::state::Rect;
use crysirror_pasture::{
    data::{self, SystemTable},
    examination::{
        self, Examination, ExamReport, Step, ITEM_BANDS, ITEM_CONFIRM, ITEM_ROWS, PAGE_CONFIRM,
        PART_NEXT, PART_PREV, PATIENT_POSITIONS, RESULT_CONFIRM, SIDE_CELLS,
    },
    rules::{
        patient, GameState, PatientUpdateHook, Rolls, RECORD_COUNT,
    },
    title::DataPointer,
};

const SEED: u32 = 0x0BAD_5EED;

fn system() -> SystemTable {
    SystemTable::parse(&vec![0u8; data::BLOB_BYTES]).expect("a zeroed system.dat table")
}

fn game() -> GameState<PatientUpdateHook> {
    GameState::new(
        system(),
        PatientUpdateHook::with_rolls(Rolls::with_seed(SEED)),
    )
}

fn begin(
    game: &mut GameState<PatientUpdateHook>,
    available: [bool; ITEM_ROWS],
    patients: Vec<usize>,
) -> Examination {
    let rolls = game
        .hook_mut()
        .rolls_mut()
        .expect("the fixture hook carries the session stream");
    Examination::begin(rolls, available, patients).expect("the examination starts")
}

fn pointer(rect: Rect) -> DataPointer {
    DataPointer {
        x: rect.x + (rect.width as i32) / 2,
        y: rect.y + (rect.height as i32) / 2,
        left_down: true,
        left_pressed: true,
        right_pressed: false,
        wheel_up: false,
        wheel_down: false,
    }
}

fn click(examination: &mut Examination, rect: Rect) -> examination::ExamUpdate {
    examination.update(&pointer(rect))
}

fn hover(rect: Rect) -> DataPointer {
    DataPointer {
        left_down: false,
        left_pressed: false,
        ..pointer(rect)
    }
}

fn run_page(examination: &mut Examination) {
    assert_eq!(examination.page_step(), 1, "the page starts running");
    let mut completion = None;
    for _ in 0..50 {
        let update = examination.tick(false);
        if update.se_site.is_some() {
            completion = Some(update);
            break;
        }
    }
    let update = completion.expect("the bar reaches its target");
    assert_eq!(examination.page_step(), 2);
    assert_eq!(update.se_index.is_some(), true);
    let confirm = click(examination, PAGE_CONFIRM);
    assert_eq!(confirm.left_hit, true);
    assert_eq!(examination.step(), Step::Items);
}

fn set_part(examination: &mut Examination, part: u8) {
    for _ in 0..3 {
        if examination.part() == part {
            return;
        }
        let update = click(examination, PART_NEXT);
        assert_eq!(update.left_hit, true);
    }
    panic!("part {part} is not reachable from 1..=3");
}

fn set_side(examination: &mut Examination, side: u8) {
    let cell = if side == 1 { SIDE_CELLS[0] } else { SIDE_CELLS[1] };
    let update = click(examination, cell);
    assert_eq!(update.left_hit, true);
    assert_eq!(examination.side(), side);
}

#[test]
fn examination_begin_refuses_an_empty_flow() {
    let mut game = game();
    let rolls = game.hook_mut().rolls_mut().unwrap();
    let text = format!(
        "{:#}",
        Examination::begin(rolls, [false; ITEM_ROWS], vec![0]).unwrap_err()
    );
    assert!(text.contains("item list is empty"), "{text}");

    let rolls = game.hook_mut().rolls_mut().unwrap();
    let text = format!(
        "{:#}",
        Examination::begin(rolls, [true; ITEM_ROWS], Vec::new()).unwrap_err()
    );
    assert!(text.contains("at least one patient record"), "{text}");

    let rolls = game.hook_mut().rolls_mut().unwrap();
    let text = format!(
        "{:#}",
        Examination::begin(
            rolls,
            [true; ITEM_ROWS],
            vec![0; PATIENT_POSITIONS.len() + 1]
        )
        .unwrap_err()
    );
    assert!(text.contains("measured cell group"), "{text}");

    let rolls = game.hook_mut().rolls_mut().unwrap();
    let text = format!(
        "{:#}",
        Examination::begin(rolls, [true; ITEM_ROWS], vec![RECORD_COUNT]).unwrap_err()
    );
    assert!(text.contains("outside the"), "{text}");
}

#[test]
fn examination_runs_the_five_screens_and_writes_the_record() {
    let mut game = game();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![2]);
    assert_eq!(examination.step(), Step::Items);

    // Items -> identity (band 0): the patient cell stores the record and the
    // page confirm writes `checks[0] = 2` because the record is listed.
    let opened = click(&mut examination, ITEM_BANDS[0]);
    assert_eq!(opened.opened_page, Some(0));
    assert_eq!(examination.step(), Step::Identity);
    let selected = click(
        &mut examination,
        examination::patient_cell(PATIENT_POSITIONS[0]),
    );
    assert_eq!(selected.se_site, Some(examination::SE_PATIENT));
    assert_eq!(examination.patient(), Some(2));
    let identity = click(&mut examination, PAGE_CONFIRM);
    assert_eq!(identity.se_site, Some(examination::SE_IDENTITY_CONFIRM));
    assert_eq!(examination.checks()[0], 2);

    // Test page 1 -> `checks[1] = risk + 1`; page 2 -> answer A + 1; page 3 ->
    // answer B + 1.
    let risk = examination.risk();
    let answers = examination.answers();
    click(&mut examination, ITEM_BANDS[1]);
    assert_eq!(examination.step(), Step::Test(0));
    let mut completion = None;
    for _ in 0..50 {
        let update = examination.tick(false);
        if update.se_site.is_some() {
            completion = Some(update);
            break;
        }
    }
    let completion = completion.expect("page 1 completes");
    assert_eq!(completion.se_site, Some(examination::SE_TEST1_PHASE));
    assert_eq!(
        completion.se_index,
        Some(if risk { 10 } else { 9 }),
        "0xd0ba/0xd0be"
    );
    let done = click(&mut examination, PAGE_CONFIRM);
    assert_eq!(done.se_site, Some(examination::SE_TEST1_DONE));
    assert_eq!(examination.checks()[1], u8::from(risk) + 1);

    click(&mut examination, ITEM_BANDS[2]);
    assert_eq!(examination.step(), Step::Test(1));
    run_page(&mut examination);
    assert_eq!(examination.checks()[2], answers[0] + 1);

    click(&mut examination, ITEM_BANDS[3]);
    assert_eq!(examination.step(), Step::Test(2));
    run_page(&mut examination);
    assert_eq!(examination.checks()[3], answers[1] + 1);

    // All four checks now match the native expectation; part 1/2/3 selects the
    // result branch and side 2 turns the trap branch positive.
    let part = if examination.trap() {
        set_side(&mut examination, 2);
        3
    } else if risk {
        2
    } else {
        1
    };
    set_part(&mut examination, part);
    assert_eq!(examination.part(), part);
    assert!(examination.all_correct(), "all four checks match");

    let confirm = click(&mut examination, ITEM_CONFIRM);
    assert_eq!(confirm.se_site, Some(examination::SE_ITEM_CONFIRM));
    let outcome = confirm.outcome.expect("the confirm computes an outcome");
    assert_eq!(outcome, examination.compute_outcome());
    assert_eq!(examination.outcome(), Some(outcome));
    assert_eq!(outcome, 3, "all-correct plus the branch page is positive");

    // The result page's confirm ends the screen; the record write is the
    // scene body at 0x46162.
    let result = click(&mut examination, RESULT_CONFIRM);
    assert_eq!(result.se_site, Some(examination::SE_RESULT_CONFIRM));
    assert!(result.finished);
    let report = examination.finish(&mut game).expect("the writeback runs");
    assert_eq!(
        report,
        ExamReport {
            patient: 2,
            outcome,
            wrote_duty: true,
        }
    );
    assert_eq!(
        game.records()
            .get(2)
            .unwrap()
            .word(patient::HEAD)
            .unwrap(),
        1
    );
}

#[test]
fn examination_cancel_and_partial_flow_leave_the_record_untouched() {
    let mut game = game();
    let before = game.port_bytes();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![1]);
    click(&mut examination, ITEM_BANDS[0]);
    click(
        &mut examination,
        examination::patient_cell(PATIENT_POSITIONS[0]),
    );
    click(&mut examination, PAGE_CONFIRM);
    click(&mut examination, ITEM_BANDS[1]);
    examination.tick(true);

    // The flow owns no GameState handle; only `finish` writes. Dropping a
    // partial or cancelled flow therefore leaves the port section unchanged.
    drop(examination);
    assert_eq!(game.port_bytes(), before, "no record write on cancel");
    assert_eq!(
        game.records().get(1).unwrap().word(patient::HEAD).unwrap(),
        0
    );
}

#[test]
fn examination_keeps_a_positive_duty_word() {
    let mut game = game();
    game.records_mut()
        .get_mut(2)
        .unwrap()
        .set_word(patient::HEAD, 2)
        .unwrap();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![2]);
    click(&mut examination, ITEM_BANDS[0]);
    click(
        &mut examination,
        examination::patient_cell(PATIENT_POSITIONS[0]),
    );
    click(&mut examination, PAGE_CONFIRM);
    click(&mut examination, ITEM_CONFIRM);
    click(&mut examination, RESULT_CONFIRM);
    let report = examination.finish(&mut game).unwrap();
    assert!(!report.wrote_duty, "0x46162 leaves a positive word alone");
    assert_eq!(
        game.records()
            .get(2)
            .unwrap()
            .word(patient::HEAD)
            .unwrap(),
        2
    );
}

#[test]
fn examination_same_seed_same_day_replays_identically() {
    fn play() -> (ExamReport, Vec<u8>, [u8; ITEM_ROWS], u32) {
        let mut game = game();
        let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![0]);
        click(&mut examination, ITEM_BANDS[0]);
        click(
            &mut examination,
            examination::patient_cell(PATIENT_POSITIONS[0]),
        );
        click(&mut examination, PAGE_CONFIRM);
        for band in 1..=3 {
            click(&mut examination, ITEM_BANDS[band]);
            run_page(&mut examination);
        }
        if examination.trap() {
            set_side(&mut examination, 2);
            set_part(&mut examination, 3);
        } else if examination.risk() {
            set_part(&mut examination, 2);
        }
        let confirm = click(&mut examination, ITEM_CONFIRM);
        let outcome = confirm.outcome.unwrap();
        click(&mut examination, RESULT_CONFIRM);
        let report = examination.finish(&mut game).unwrap();
        (report, game.port_bytes(), examination.checks(), outcome)
    }

    let first = play();
    let second = play();
    assert_eq!(first, second, "same seed, same day, same transcript");
}

#[test]
fn examination_hover_does_not_consume_a_click() {
    let mut game = game();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![0]);
    let update = examination.update(&hover(ITEM_BANDS[1]));
    assert!(update.left_hit, "the band owns the hover");
    assert_eq!(update.opened_page, None, "a hover opens nothing");
    assert_eq!(examination.step(), Step::Items);
    let update = examination.update(&hover(PART_NEXT));
    assert!(update.left_hit);
    assert_eq!(examination.part(), 1);
}

#[test]
fn examination_part_arrows_wrap_and_side_grid_stores_the_column() {
    let mut game = game();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![0]);
    assert_eq!(examination.part(), 1);
    set_part(&mut examination, 3);
    let next = click(&mut examination, PART_NEXT);
    assert_eq!(next.se_site, Some(examination::SE_PART));
    assert_eq!(examination.part(), 1, "3 -> 1");
    let previous = click(&mut examination, PART_PREV);
    assert_eq!(previous.se_site, Some(examination::SE_PART));
    assert_eq!(examination.part(), 3, "1 -> 3");

    set_side(&mut examination, 2);
    assert_eq!(examination.side(), 2);
    set_side(&mut examination, 1);
    assert_eq!(examination.side(), 1);
}

#[test]
fn examination_help_and_out_of_order_confirms_are_named() {
    let mut game = game();
    let mut examination = begin(&mut game, [true; ITEM_ROWS], vec![0]);
    let help = click(&mut examination, examination::ITEM_HELP);
    assert!(help.help_opened);
    assert_eq!(help.se_site, Some(examination::SE_ITEM_HELP));

    // The identity confirm before a patient is selected writes the "not in
    // the list" expectation; the result confirm before the item confirm is
    // ignored.
    let identity = click(&mut examination, PAGE_CONFIRM);
    assert_eq!(identity.left_hit, false, "the item screen has no page confirm");
    let result = click(&mut examination, RESULT_CONFIRM);
    assert_eq!(result.finished, false);
}
