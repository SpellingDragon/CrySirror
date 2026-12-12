// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The per-patient examination flow (`docs/native-api/pasture.md` §4.4).
//!
//! The native screen is one game screen state (`0xb`) with one sub-state word,
//! `0xC4BCF94`, that selects the five submits:
//!
//! | step | update body | submit body | what the port calls it |
//! | --- | --- | --- | --- |
//! | 0 | `0xc060` | `0xed70` | the item list, body-part page/side and result confirm |
//! | 1 | `0xc940` | `0xfee0` | identity confirmation (the patient cells) |
//! | 2 | `0xd050` | `0x10f10` | the first test page, one bar |
//! | 3 | `0xd480` | `0x118c0` | the second test page, two counters |
//! | 4 | `0xd230` | `0x11430` | the third test page, two counters |
//!
//! The dispatch is measured twice: the draw side reads the sub-state at
//! `0x12915` and calls `0xed70`/`0xfee0`/`0x10f10`/`0x118c0`/`0x11430`; the
//! update side reaches `0xc060` through the controller `0xe2e0` from the game
//! screen state `0xb` (`0x42b578`), and the controller tail-jumps to it at
//! `0xe4a2` once the intro flag `0xc4bc338` is clear. The five inventory anchors
//! `0xf1bd`, `0x1000a`, `0x10f10`, `0x11430`, `0x11c93` are one site inside
//! each submit body; the first was transcribed as `0x10000a` in the old row,
//! which is past the `.text` end at `0x4b293`.
//!
//! The item list carries four bands (`0xC4BC3E0`..`0xC4BC3EC`, the count gate
//! `0xC4BD014` holds 3/4/5), the body-part page arrows (`0xc610`–`0xc6fb`,
//! page 1..3), the body-part side grid (`0xc4d5`–`0xc607`, side 1/2), a help
//! button (`0xc13d`–`0xc1c6`, which loads page `0x48b100`) and the confirm
//! button (`0xc705`–`0xc8e9`). The confirm computes the result from the
//! same words the native body reads:
//!
//! * `0xC4BCFF0` (`+0xb8`, the trap word: one `rand()%100 < 25` at `0x40ba4b`),
//! * `0xC4BD004` (`+0xcc`, the risk source: `< 65` at `0x40baf6`) and
//!   `0xC4BD268` (`+0x330`, the risk answer: `< 70` at `0x40deb8` when the
//!   source is set),
//! * `0xC4BD008`/`0xC4BD00C` (`+0xd0`/`+0xd4`, the two test answers: `< 30` at
//!   `0x40bb10`/`0x40bb32`),
//! * `0xC4BCFC0` (`+0x88`, the body-part page) and `0xC4BCFC4` (`+0x8c`, the
//!   side) for the branch, and `0xC4BD2C8` (`+0x390`) for the all-correct flag.
//!
//! The expression at `0xc88b`–`0xc8d2` is reproduced verbatim in
//! [`Examination::outcome`]. The result then leaves the screen (`0xc867`
//! stores game screen state `0xa`) and `0x422b10` plays the outcome cue
//! (`0x422b89`/`0x422c44`/`0x422cff` for outcomes 3/2/1). The end-of-examination
//! writeback is the scene body at `0x46162`–`0x4616b`: it stores `1` into the
//! selected record's duty word (`+0x50`) when that word is not already
//! positive.
//!
//! Port decisions, stated where they are used: the native screen draws coloured
//! quads and formatted text; the shared scene API has no quad family, so this
//! module draws the measured `%d` values through the shared text service and
//! leaves the quad art as the README's known difference. The patient cells use
//! the first measured position group of the `0x47be9c` table (five positions,
//! hit radius 50 px); the group selector `0xC4BD010` is written by the day
//! action menu outside this flow. The test pages' two-bar animations are
//! modelled as one progress counter at the measured 2%/4% per tick
//! (`0x4766f4`/`0x4766fc`, the day-counter gate).

use anyhow::{bail, ensure, Context, Result};
use crysirror_core::service::HostServices;
use crysirror_core::state::Rect;

use crate::render::{FormatArg, NativeDraw, Scene, TextStyle};
use crate::rules::{patient, GameState, RecordHook, Rolls, RECORD_COUNT};
use crate::title::DataPointer;

/// The game screen state the native exam runs under (`0xc4bcf38 == 0xb`).
///
/// The same word is the object base the five bodies address: `0xC4BCF94` is
/// `+0x5c`, `0xC4BCF3C` is `+0x04`, and the draw dispatch reads it at
/// `0x12915`.
pub const SCREEN_STATE: u32 = 0xb;
/// The sub-state word (`0xc4bcf94`) the five submits dispatch on.
pub const STEP_ADDR: u32 = 0xC4_BCF94;
/// The per-page phase word (`0xc4bcf3c`).
pub const PAGE_STEP_ADDR: u32 = 0xC4_BCF3C;
/// The four item-availability counts (`0xc4bc3e0`..`0xc4bc3ec`).
pub const ITEM_COUNTS_ADDR: u32 = 0xC4_BC3E0;
/// The item-count gate (`0xc4bd014`): 5, or 3/4 from `0xc4bc3e8`.
pub const ITEM_LIMIT_ADDR: u32 = 0xC4_BD014;
/// The result object's state word (`0xc4cf330`).
pub const RESULT_STATE_ADDR: u32 = 0xC4_CF330;
/// The result object's outcome word (`0xc4cf37c`).
pub const RESULT_OUTCOME_ADDR: u32 = 0xC4_CF37C;

/// Update body of the whole flow, reached through the controller `0xe2e0`.
pub const UPDATE_RVA: u32 = 0xC060;
/// The game-screen-state dispatch that tail-jumps to [`UPDATE_RVA`].
pub const CONTROLLER_RVA: u32 = 0xE2E0;
/// Result setup body (`0x422b10`): effect object plus the outcome cue.
pub const RESULT_SETUP_RVA: u32 = 0x22B10;
/// Result confirm (`0x422f37`): stores screen state 8 and reopens `0x4880a0`.
pub const RESULT_CONFIRM_RVA: u32 = 0x22F37;
/// End-of-examination record write (`0x46162`–`0x4616b`).
pub const RECORD_WRITE_RVA: u32 = 0x46162;

/// Update bodies of steps 1..4, in step order.
pub const PAGE_UPDATE_RVAS: [u32; 4] = [0xC940, 0xD050, 0xD480, 0xD230];
/// Submit bodies of steps 0..4, in step order.
pub const SUBMIT_RVAS: [u32; 5] = [0xED70, 0xFEE0, 0x10F10, 0x118C0, 0x11430];
/// The old row's five anchors, in the order [`SUBMIT_RVAS`] carries them; the
/// first is the corrected `0x1000a` (the jump target inside the step-1 body).
pub const INVENTORY_ANCHORS: [u32; 5] = [0xF1BD, 0x1000A, 0x10F10, 0x11C93, 0x11430];

/// One examination item band (`x 1123..1245`, rows `y = 162 + 120 i +- 51`).
pub const ITEM_BANDS: [Rect; ITEM_ROWS] = [
    Rect {
        x: 1123,
        y: 111,
        width: 122,
        height: 102,
    },
    Rect {
        x: 1123,
        y: 231,
        width: 122,
        height: 102,
    },
    Rect {
        x: 1123,
        y: 351,
        width: 122,
        height: 102,
    },
    Rect {
        x: 1123,
        y: 471,
        width: 122,
        height: 102,
    },
];
/// Items one examination offers (`0xC4BC3E0`..`0xC4BC3EC`).
pub const ITEM_ROWS: usize = 4;
/// Body-part page arrows: `x 226..248` and `x 356..378`, `y 543..565`
/// (`0xc610`–`0xc6fb`, `0x476d44`/`0x476c68` plus `0x476b0c` and the y pair
/// `0x476ec0`/`0x476ed0`).
pub const PART_PREV: Rect = Rect {
    x: 226,
    y: 543,
    width: 22,
    height: 22,
};
/// See [`PART_PREV`].
pub const PART_NEXT: Rect = Rect {
    x: 356,
    y: 543,
    width: 22,
    height: 22,
};
/// The 2 x 2 body-part side grid (`0xc4d5`–`0xc607`): centres `334 + 42 c`,
/// `346 + 40 r`, half side 16 (`0x476dd4`/`0x476b7c`).
pub const SIDE_CELLS: [Rect; 4] = [
    Rect {
        x: 318,
        y: 330,
        width: 32,
        height: 32,
    },
    Rect {
        x: 360,
        y: 330,
        width: 32,
        height: 32,
    },
    Rect {
        x: 318,
        y: 370,
        width: 32,
        height: 32,
    },
    Rect {
        x: 360,
        y: 370,
        width: 32,
        height: 32,
    },
];
/// The item screen's confirm button (`0xc705`–`0xc8e9`): `x 147..339`,
/// `y 584..654` (`0x476c84`/`0x476dd8`, `0x476ef0`/`0x476f40`).
pub const ITEM_CONFIRM: Rect = Rect {
    x: 147,
    y: 584,
    width: 192,
    height: 70,
};
/// The item screen's help button (`0xc13d`–`0xc1c6`): `x 731..851`,
/// `y 68..162` (`0x476f94`/`0x476fc8`, `0x476bd0`/`0x476ca0`). Its click loads
/// the script page `0x48b100` and stores script state 2; the page belongs to
/// the story seam, so the port reports the click instead of opening it here.
pub const ITEM_HELP: Rect = Rect {
    x: 731,
    y: 68,
    width: 120,
    height: 94,
};
/// The identity page's confirm button (`0xceb0`–`0xcf07`): `x 864..1056`,
/// `y 605..675` (`0x476fd0`/`0x477040`, `0x476efc`/`0x476f58`).
pub const PAGE_CONFIRM: Rect = Rect {
    x: 864,
    y: 605,
    width: 192,
    height: 70,
};
/// The result page's confirm button (`0x422f37`–`0x422f9a`): `x 517.5..762.5`,
/// `y 622..692` (`0x476e98`/`0x476fa4`, `0x476f10`/`0x476f6c`).
pub const RESULT_CONFIRM: Rect = Rect {
    x: 517,
    y: 622,
    width: 245,
    height: 70,
};

/// The five measured patient-cell positions (`0x47be9c`, first group of five;
/// the native table stores four groups selected by `0xC4BD010`).
pub const PATIENT_POSITIONS: [[i32; 2]; 5] =
    [[731, 285], [553, 365], [670, 489], [556, 567], [718, 642]];
/// Half side of one patient hit cell (`0x476b98` = 50.0).
pub const PATIENT_HALF_SIDE: i32 = 50;

/// `rand()%100 < 25` (`0x40ba4b`): the trap branch.
pub const TRAP_PERCENT: u32 = 25;
/// `rand()%100 < 65` (`0x40baf6`): the risk source.
pub const RISK_PERCENT: u32 = 65;
/// `rand()%100 < 30` (`0x40bb10`, `0x40bb32`): the test answers.
pub const ANSWER_PERCENT: u32 = 30;
/// `rand()%100 < 70` (`0x40deb8`): the risk answer.
pub const RISK_ANSWER_PERCENT: u32 = 70;

/// Outcome `1`: no abnormality (`0x422cff` cue).
pub const OUTCOME_NORMAL: u32 = 1;
/// Outcome `2`: negative (`0x422c44` cue).
pub const OUTCOME_NEGATIVE: u32 = 2;
/// Outcome `3`: positive (`0x422b89` cue).
pub const OUTCOME_POSITIVE: u32 = 3;

/// `se` site of an item-band click (`0xc29b`, se 1).
pub const SE_ITEM: u32 = 0xC29B;
/// `se` site of a patient-cell click (`0xc9ec`, se 1).
pub const SE_PATIENT: u32 = 0xC9EC;
/// `se` site of an identity confirm (`0xcba9`, se 1).
pub const SE_IDENTITY_CONFIRM: u32 = 0xCBA9;
/// `se` site of a body-part page or side click (`0xc69b`, se 1).
pub const SE_PART: u32 = 0xC69B;
/// `se` site of the item screen's confirm (`0xc78d`, se 1).
pub const SE_ITEM_CONFIRM: u32 = 0xC78D;
/// `se` site of the item screen's help button (`0xc1ab`, se 1).
pub const SE_ITEM_HELP: u32 = 0xC1AB;
/// `se` site of test page 1's bar completion (`0xd0dd`, se 9).
pub const SE_TEST1_PHASE: u32 = 0xD0DD;
/// `se` site of test page 1's confirm (`0xd1e7`, se 1).
pub const SE_TEST1_DONE: u32 = 0xD1E7;
/// `se` site of test page 2's counter completion (`0xd517`, se 16).
pub const SE_TEST2_PHASE: u32 = 0xD517;
/// `se` site of test page 2's confirm (`0xd768`, se 1).
pub const SE_TEST2_DONE: u32 = 0xD768;
/// `se` site of test page 3's counter completion (`0xd38f`, se 10).
pub const SE_TEST3_PHASE: u32 = 0xD38F;
/// `se` site of test page 3's confirm (`0xd423`, se 1).
pub const SE_TEST3_DONE: u32 = 0xD423;
/// `se` sites of the outcome cue, indexed by `outcome - 1`
/// (`0x422b89`/`0x422c44`/`0x422cff`).
pub const SE_OUTCOME: [u32; 3] = [0x22CFF, 0x22C44, 0x22B89];
/// `se` site of the result confirm (`0x22fbb`, se 1).
pub const SE_RESULT_CONFIRM: u32 = 0x22FBB;

/// Text site of the measured `%d` draws (`0x116b0`, format `%d`).
pub const VALUE_SITE: u32 = 0x116B0;
/// The port's step-value box (the native step marker is quad art).
pub const STEP_BOX: Rect = Rect {
    x: 8,
    y: 8,
    width: 200,
    height: 24,
};
/// The port's body-part page box.
pub const PART_BOX: Rect = Rect {
    x: 8,
    y: 40,
    width: 200,
    height: 24,
};
/// The port's body-part side box.
pub const SIDE_BOX: Rect = Rect {
    x: 8,
    y: 72,
    width: 200,
    height: 24,
};
/// The port's outcome box; the native `RESULT` literal is drawn at
/// `0x11753` and the value through `0x116b0`.
pub const RESULT_BOX: Rect = Rect {
    x: 518,
    y: 590,
    width: 245,
    height: 28,
};

/// One step of the flow, the value the native sub-state word holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `0`: the item list, body-part page/side and the result confirm.
    Items,
    /// `1`: identity confirmation.
    Identity,
    /// `2..=4`: test page 1..3.
    Test(usize),
}

impl Step {
    /// The native word.
    pub const fn code(self) -> u8 {
        match self {
            Step::Items => 0,
            Step::Identity => 1,
            Step::Test(item) => 2 + item as u8,
        }
    }

    /// Decode a stored word; `5` and above has no update or submit body in
    /// this build (`0xc923` compares with 4 and returns).
    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Step::Items),
            1 => Ok(Step::Identity),
            2..=4 => Ok(Step::Test(usize::from(code - 2))),
            other => bail!(
                "examination step {other} has no update or submit body: the dispatch covers \
                 0..=4 only (0xc8f0-0xc928, 0x12915-0x12a6f)"
            ),
        }
    }
}

/// What one update or tick changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExamUpdate {
    /// The left press landed on a screen rectangle; the caller consumes it
    /// before the dialogue advance, like every other screen's update.
    pub left_hit: bool,
    /// The `se` site this step fired, if any.
    pub se_site: Option<u32>,
    /// The `sound\se\%d.wav` index when the site's own block picks between
    /// files (test page 1 pushes se 10 for the risk answer and se 9 otherwise,
    /// `0xd0ba`/`0xd0be`); `None` means the site's registered file.
    pub se_index: Option<u32>,
    /// The item screen's help button was pressed; its script page `0x48b100`
    /// belongs to the story seam.
    pub help_opened: bool,
    /// The item index whose page opened this step.
    pub opened_page: Option<usize>,
    /// The item index whose page closed this step.
    pub closed_page: Option<usize>,
    /// The outcome the result confirm computed (`1`/`2`/`3`).
    pub outcome: Option<u32>,
    /// The result confirm ran; the caller writes the record and closes the
    /// screen.
    pub finished: bool,
}

/// The record write the end of the examination performs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExamReport {
    /// Record the examination was confirmed on.
    pub patient: usize,
    /// Outcome the result confirm computed.
    pub outcome: u32,
    /// Whether the duty word (`+0x50`) was written to `1`; a record already
    /// positive takes the other branch at `0x46162` and is left alone.
    pub wrote_duty: bool,
}

/// The per-patient examination flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Examination {
    available: [bool; ITEM_ROWS],
    patients: Vec<usize>,
    step: u8,
    page_step: u8,
    progress: u32,
    target: u32,
    patient: Option<usize>,
    checks: [u8; ITEM_ROWS],
    part: u8,
    side: u8,
    trap: bool,
    risk: bool,
    answers: [u8; 2],
    result: Option<u32>,
    finished: bool,
}

impl Examination {
    /// Start the flow on the session's roll stream.
    ///
    /// The draws are the native init order: the trap word (`0x40ba4b`), the
    /// risk source (`0x40baf6`), the two test answers (`0x40bb10`, `0x40bb32`)
    /// and the risk answer, which the identity page sets at `0x40deb8` when
    /// the source is one. A draw is consumed for a test answer only when that
    /// item is available, exactly as the native gate does.
    pub fn begin(
        rolls: &mut Rolls,
        available: [bool; ITEM_ROWS],
        patients: Vec<usize>,
    ) -> Result<Self> {
        ensure!(
            available.iter().any(|available| *available),
            "the examination item list is empty: the four bands at {ITEM_COUNTS_ADDR:#x} are all zero"
        );
        ensure!(
            !patients.is_empty(),
            "the examination needs at least one patient record: the list at 0x40bfc0 \
             carries the day's patients"
        );
        ensure!(
            patients.len() <= PATIENT_POSITIONS.len(),
            "the examination lists {} patients but the measured cell group carries {} \
             (0x47be9c)",
            patients.len(),
            PATIENT_POSITIONS.len()
        );
        for patient in &patients {
            ensure!(
                *patient < RECORD_COUNT,
                "examination patient {patient} is outside the {RECORD_COUNT}-record block \
                 (0xc4bc60c..0xc4bce2c)"
            );
        }
        let trap = rolls.outcome(TRAP_PERCENT)?.1;
        let risk_source = rolls.outcome(RISK_PERCENT)?.1;
        let answer_a = if available[2] {
            rolls.outcome(ANSWER_PERCENT)?.1
        } else {
            false
        };
        let answer_b = if available[3] {
            rolls.outcome(ANSWER_PERCENT)?.1
        } else {
            false
        };
        let risk = if risk_source {
            rolls.outcome(RISK_ANSWER_PERCENT)?.1
        } else {
            false
        };
        Ok(Self {
            available,
            patients,
            step: 0,
            page_step: 0,
            progress: 0,
            target: 0,
            patient: None,
            checks: [0; ITEM_ROWS],
            part: 1,
            side: 1,
            trap,
            risk,
            answers: [u8::from(answer_a), u8::from(answer_b)],
            result: None,
            finished: false,
        })
    }

    /// The current step.
    pub const fn step(&self) -> Step {
        match self.step {
            1 => Step::Identity,
            2..=4 => Step::Test(self.step as usize - 2),
            _ => Step::Items,
        }
    }

    /// The raw sub-state word (`0xc4bcf94`).
    pub const fn step_code(&self) -> u8 {
        self.step
    }

    /// The page phase (`0xc4bcf3c`): 0 not started, 1 running, 2 confirmable.
    pub const fn page_step(&self) -> u8 {
        self.page_step
    }

    /// The test pages' progress (`0..=target`).
    pub const fn progress(&self) -> u32 {
        self.progress
    }

    /// The current page's target (100).
    pub const fn target(&self) -> u32 {
        self.target
    }

    /// The confirmed patient record, if any.
    pub const fn patient(&self) -> Option<usize> {
        self.patient
    }

    /// The four per-item results (`0` not done, `1`/`2` the page branch).
    pub const fn checks(&self) -> [u8; ITEM_ROWS] {
        self.checks
    }

    /// The body-part page (`+0x88`, 1..=3).
    pub const fn part(&self) -> u8 {
        self.part
    }

    /// The body-part side (`+0x8c`, 1..=2).
    pub const fn side(&self) -> u8 {
        self.side
    }

    /// The trap word (`0xC4BCFB8`).
    pub const fn trap(&self) -> bool {
        self.trap
    }

    /// The risk answer (`0xC4BD330`).
    pub const fn risk(&self) -> bool {
        self.risk
    }

    /// The two test answers (`0xC4BD278`, `0xC4BD274`).
    pub const fn answers(&self) -> [u8; 2] {
        self.answers
    }

    /// The decided outcome, if the item screen was confirmed.
    pub const fn outcome(&self) -> Option<u32> {
        self.result
    }

    /// Whether the result confirm ran.
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// The availability the flow started with.
    pub const fn available(&self) -> [bool; ITEM_ROWS] {
        self.available
    }

    /// The patient records the flow lists.
    pub fn patients(&self) -> &[usize] {
        &self.patients
    }

    /// Select a record directly (the identity page's cell click also does
    /// this). A record outside the list is allowed: the native confirm then
    /// takes the "not in the list" branch at `0xc7c4`.
    pub fn select_patient(&mut self, slot: usize) -> Result<()> {
        ensure!(
            slot < RECORD_COUNT,
            "examination patient {slot} is outside the {RECORD_COUNT}-record block"
        );
        self.patient = Some(slot);
        Ok(())
    }

    /// Whether the selected record is one the flow lists; the native scan at
    /// `0xc799`–`0xc7d2` produces the identity expectation.
    fn patient_listed(&self) -> bool {
        self.patient
            .is_some_and(|slot| self.patients.contains(&slot))
    }

    /// The all-correct flag the native body computes at `0xc799`–`0xc867`.
    pub fn all_correct(&self) -> bool {
        let identity = if self.patient_listed() { 2 } else { 1 };
        if self.checks[0] != identity {
            return false;
        }
        let risk = if self.risk { 2 } else { 1 };
        if self.checks[1] != risk {
            return false;
        }
        if self.available[2] && self.checks[2] != self.answers[0] + 1 {
            return false;
        }
        if self.available[3] && self.checks[3] != self.answers[1] + 1 {
            return false;
        }
        true
    }

    /// The result expression at `0xc88b`–`0xc8d2`, in native order.
    ///
    /// The trap branch reads the body-part page and side only; the two normal
    /// branches require their own page (2 for the risk answer, 1 otherwise)
    /// and use the all-correct flag for the `2`/`3` split.
    pub fn compute_outcome(&self) -> u32 {
        if self.trap {
            if self.part == 3 {
                return OUTCOME_NEGATIVE + u32::from(self.side == 2);
            }
            return OUTCOME_NORMAL;
        }
        if self.risk {
            if self.part == 2 {
                return OUTCOME_NEGATIVE + u32::from(self.all_correct());
            }
            return OUTCOME_NORMAL;
        }
        if self.part == 1 {
            return OUTCOME_NEGATIVE + u32::from(self.all_correct());
        }
        OUTCOME_NORMAL
    }

    /// One tick of the test pages' animation.
    ///
    /// `fast` is the native day gate `0xc4bc320 > 5` (`0x40d061`–`0x40d084`):
    /// the bar steps 4% instead of 2%. Reaching the target is the page's phase
    /// 2 and plays the page's completion cue.
    pub fn tick(&mut self, fast: bool) -> ExamUpdate {
        let mut update = ExamUpdate::default();
        if self.result.is_some() || self.page_step != 1 || self.step < 2 {
            return update;
        }
        let step = if fast { 4 } else { 2 };
        self.progress = (self.progress + step).min(self.target);
        if self.progress >= self.target {
            self.page_step = 2;
            let (site, index) = match self.step {
                // `0xd0ba`/`0xd0be`: the risk answer plays se 10, otherwise 9.
                2 => (SE_TEST1_PHASE, if self.risk { 10 } else { 9 }),
                3 => (SE_TEST2_PHASE, 16),
                4 => (SE_TEST3_PHASE, 10),
                _ => unreachable!("the page step guard covers 2..=4"),
            };
            update.se_site = Some(site);
            update.se_index = Some(index);
        }
        update
    }

    /// Handle one host frame (the screens' shared pointer model).
    ///
    /// The native body checks the item bands, the page arrows, the side grid
    /// and the buttons in that order; a click outside every rectangle consumes
    /// nothing. A test page's confirm is only read in phase 2 (`0xcfa9` /
    /// `0xd8f4` / `0xd39d` gate on the page phase), so an early click leaves
    /// the page running.
    pub fn update(&mut self, input: &DataPointer) -> ExamUpdate {
        let mut update = ExamUpdate::default();
        if let Some(outcome) = self.result {
            if in_rect(RESULT_CONFIRM, input.x, input.y) {
                update.left_hit = true;
                if input.left_pressed {
                    update.se_site = Some(SE_RESULT_CONFIRM);
                    update.outcome = Some(outcome);
                    update.finished = true;
                }
            }
            return update;
        }
        match self.step {
            0 => self.update_items(input, &mut update),
            1 => self.update_identity(input, &mut update),
            2..=4 => self.update_test(input, &mut update),
            _ => unreachable!("the step word is 0..=4"),
        }
        update
    }

    fn update_items(&mut self, input: &DataPointer, update: &mut ExamUpdate) {
        if in_rect(ITEM_HELP, input.x, input.y) {
            update.left_hit = true;
            if input.left_pressed {
                update.se_site = Some(SE_ITEM_HELP);
                update.help_opened = true;
            }
            return;
        }
        for (index, band) in ITEM_BANDS.iter().enumerate() {
            if !self.available[index] || !in_rect(*band, input.x, input.y) {
                continue;
            }
            update.left_hit = true;
            if input.left_pressed {
                self.step = (index + 1) as u8;
                self.page_step = if index == 0 { 0 } else { 1 };
                self.progress = 0;
                self.target = if index == 0 { 0 } else { 100 };
                update.se_site = Some(SE_ITEM);
                update.opened_page = Some(index);
            }
            return;
        }
        for (index, cell) in SIDE_CELLS.iter().enumerate() {
            if !in_rect(*cell, input.x, input.y) {
                continue;
            }
            update.left_hit = true;
            if input.left_pressed {
                self.side = (index % 2) as u8 + 1;
                update.se_site = Some(SE_PART);
            }
            return;
        }
        if in_rect(PART_PREV, input.x, input.y) {
            update.left_hit = true;
            if input.left_pressed {
                self.part = if self.part == 1 { 3 } else { self.part - 1 };
                update.se_site = Some(SE_PART);
            }
            return;
        }
        if in_rect(PART_NEXT, input.x, input.y) {
            update.left_hit = true;
            if input.left_pressed {
                self.part = if self.part == 3 { 1 } else { self.part + 1 };
                update.se_site = Some(SE_PART);
            }
            return;
        }
        if in_rect(ITEM_CONFIRM, input.x, input.y) {
            update.left_hit = true;
            if input.left_pressed {
                let outcome = self.compute_outcome();
                self.result = Some(outcome);
                update.se_site = Some(SE_ITEM_CONFIRM);
                update.outcome = Some(outcome);
            }
        }
    }

    fn update_identity(&mut self, input: &DataPointer, update: &mut ExamUpdate) {
        for (index, position) in PATIENT_POSITIONS.iter().enumerate() {
            if index >= self.patients.len() {
                break;
            }
            if !in_rect(patient_cell(*position), input.x, input.y) {
                continue;
            }
            update.left_hit = true;
            if input.left_pressed {
                self.patient = Some(self.patients[index]);
                update.se_site = Some(SE_PATIENT);
            }
            return;
        }
        if !in_rect(PAGE_CONFIRM, input.x, input.y) {
            return;
        }
        update.left_hit = true;
        if !(input.left_pressed || input.right_pressed) {
            return;
        }
        self.checks[0] = if self.patient_listed() { 2 } else { 1 };
        self.step = 0;
        self.page_step = 0;
        update.se_site = Some(SE_IDENTITY_CONFIRM);
        update.closed_page = Some(0);
    }

    fn update_test(&mut self, input: &DataPointer, update: &mut ExamUpdate) {
        if !in_rect(PAGE_CONFIRM, input.x, input.y) {
            return;
        }
        update.left_hit = true;
        if !(input.left_pressed || input.right_pressed) || self.page_step < 2 {
            return;
        }
        let item = usize::from(self.step - 1);
        let value = match self.step {
            2 => {
                update.se_site = Some(SE_TEST1_DONE);
                u8::from(self.risk) + 1
            }
            3 => {
                update.se_site = Some(SE_TEST2_DONE);
                self.answers[0] + 1
            }
            4 => {
                update.se_site = Some(SE_TEST3_DONE);
                self.answers[1] + 1
            }
            _ => unreachable!("the step guard covers 2..=4"),
        };
        self.checks[item] = value;
        self.step = 0;
        self.page_step = 0;
        update.closed_page = Some(item);
    }

    /// Write the examination's result back into the patient record.
    ///
    /// This is the scene body's store at `0x46162`–`0x4616b`: the selected
    /// record's duty word (`+0x50`) becomes `1` when it is not already
    /// positive. The native body reaches it from the result chain's event word
    /// (`0xc4bc2f0 == 6`); the port runs it when the result confirm ends the
    /// screen because that scene body is not part of this leaf.
    pub fn finish<H: RecordHook>(&mut self, game: &mut GameState<H>) -> Result<ExamReport> {
        let outcome = self.result.context(
            "the examination has no result yet: confirm the item screen (0xc700-0xc8d9) first",
        )?;
        let patient = self.patient.context(
            "the examination has no patient record: confirm one on the identity page \
             (0xc940-0xcf07) first",
        )?;
        let record = game.records_mut().get_mut(patient)?;
        let duty = record.word(patient::HEAD)?;
        let wrote_duty = duty <= 0;
        if wrote_duty {
            record.set_word(patient::HEAD, 1)?;
        }
        self.finished = true;
        Ok(ExamReport {
            patient,
            outcome,
            wrote_duty,
        })
    }

    /// Draw the flow's measured values through the shared text service.
    ///
    /// The native submits draw coloured quads and the `%d` values the shared
    /// service can place; the quads are the README's known difference. Each
    /// value uses the measured site `0x116b0` and a box this module declares
    /// (the step/part/side markers have no measured text box; the item cells
    /// reuse their band's left edge).
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        style: &TextStyle,
    ) -> Result<()> {
        draw_value(scene, host, style, STEP_BOX, i32::from(self.step))?;
        for index in 0..ITEM_ROWS {
            if self.available[index] {
                draw_value(
                    scene,
                    host,
                    style,
                    item_value_box(index),
                    i32::from(self.checks[index]),
                )?;
            }
        }
        draw_value(scene, host, style, PART_BOX, i32::from(self.part))?;
        draw_value(scene, host, style, SIDE_BOX, i32::from(self.side))?;
        if let Some(outcome) = self.result {
            draw_value(scene, host, style, RESULT_BOX, outcome as i32)?;
        }
        Ok(())
    }
}

/// The port's value box of one item band.
fn item_value_box(index: usize) -> Rect {
    let band = ITEM_BANDS[index];
    Rect {
        x: band.x,
        y: band.y,
        width: band.width,
        height: 32,
    }
}

/// The hit box of one measured patient cell.
pub const fn patient_cell(position: [i32; 2]) -> Rect {
    Rect {
        x: position[0] - PATIENT_HALF_SIDE,
        y: position[1] - PATIENT_HALF_SIDE,
        width: (PATIENT_HALF_SIDE * 2) as u32,
        height: (PATIENT_HALF_SIDE * 2) as u32,
    }
}

/// The exam board's inclusive rectangle test, the `comiss` pairs the native
/// bodies use (`0xc4d5`–`0xc8d2`). Unlike `PtInRect`, a point on the right or
/// bottom edge is inside.
fn in_rect(rect: Rect, x: i32, y: i32) -> bool {
    let left = i64::from(rect.x);
    let top = i64::from(rect.y);
    let right = left + i64::from(rect.width);
    let bottom = top + i64::from(rect.height);
    let (x, y) = (i64::from(x), i64::from(y));
    x >= left && x <= right && y >= top && y <= bottom
}

/// One measured `%d` value through the shared text service.
fn draw_value(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    style: &TextStyle,
    bounds: Rect,
    value: i32,
) -> Result<()> {
    let value_style = TextStyle {
        bounds,
        ..*style
    };
    let args = [FormatArg::Int(value)];
    scene.draw(
        host,
        &NativeDraw::Text {
            site: VALUE_SITE,
            format: "%d",
            args: &args,
            style: &value_style,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_exam(trap: bool, risk: bool, part: u8, side: u8, all_correct: bool) -> Examination {
        let answers = [0, 0];
        let mut checks = [0; ITEM_ROWS];
        if all_correct {
            checks[0] = 2;
            checks[1] = u8::from(risk) + 1;
            checks[2] = answers[0] + 1;
            checks[3] = answers[1] + 1;
        }
        Examination {
            available: [true; ITEM_ROWS],
            patients: vec![3],
            step: 0,
            page_step: 0,
            progress: 0,
            target: 0,
            patient: Some(3),
            checks,
            part,
            side,
            trap,
            risk,
            answers,
            result: None,
            finished: false,
        }
    }

    #[test]
    fn outcome_expression_matches_the_native_branches() {
        // `0xc88b`-`0xc8d2`: trap reads part 3 and side 2; risk reads part 2
        // and the all-correct flag; the normal branch reads part 1.
        for trap in [false, true] {
            for risk in [false, true] {
                for part in 1..=3u8 {
                    for side in 1..=2u8 {
                        for all_correct in [false, true] {
                            let exam = test_exam(trap, risk, part, side, all_correct);
                            let expected = if trap {
                                if part == 3 {
                                    OUTCOME_NEGATIVE + u32::from(side == 2)
                                } else {
                                    OUTCOME_NORMAL
                                }
                            } else if risk {
                                if part == 2 {
                                    OUTCOME_NEGATIVE + u32::from(all_correct)
                                } else {
                                    OUTCOME_NORMAL
                                }
                            } else if part == 1 {
                                OUTCOME_NEGATIVE + u32::from(all_correct)
                            } else {
                                OUTCOME_NORMAL
                            };
                            assert_eq!(
                                exam.compute_outcome(),
                                expected,
                                "trap={trap} risk={risk} part={part} side={side} all={all_correct}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn step_decoder_covers_the_five_submits() {
        for code in 0..=4u8 {
            let step = Step::from_code(code).unwrap();
            assert_eq!(step.code(), code);
        }
        let text = format!("{:#}", Step::from_code(5).unwrap_err());
        assert!(text.contains("step 5"), "{text}");
        assert!(text.contains("0..=4"), "{text}");
    }
}
