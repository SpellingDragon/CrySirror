//! Open-census ledger reconciliation for SRPG Studio (M2 adjudication).
//!
//! `open-ledger.tsv` is the single truth for the terminal adjudication of the
//! long-tail rows; `ROOT_MEMBERS` and `SATD.md` remain the source inventories.
//! This test keeps the two sides in agreement without parsing prose: every
//! `Status::Open` row, every declared-but-uncalled member, every `SATD.md`
//! heading and every dangling id must have a ledger row with a canonical
//! category and evidence.

use crysirror_srpgstudio::host_api::{ROOT_MEMBERS, Status};

const LEDGER: &str = include_str!("../open-ledger.tsv");
const SATD: &str = include_str!("../SATD.md");
const CATEGORIES: [&str; 5] = [
    "implemented",
    "unsupported",
    "host-substitute",
    "unreachable",
    "preprocess-substitute",
];

/// The 33 `IRootItem` members the retail copy's 255 script units never call
/// (`SATD-srpgstudio-host-denominator`, `DENOMINATOR = 131` vs 98 reached).
const UNEXERCISED: [&str; 33] = [
    "setAppScreenMode",
    "setAppSoftScreenSize",
    "getFullScreenModeFromGameIni",
    "setSoftwareFullScreenInterpolationMode",
    "getLanguageCode",
    "getLocalizationFolder",
    "setSystemSettings",
    "watchTime",
    "getElapsedTime",
    "getCycleTime",
    "getFPS",
    "resetConsole",
    "saveScreenShot",
    "createStateInvocation",
    "setRandomNumberSeed",
    "setGlobalCustomRenderer",
    "setMaxParameter",
    "getWindowWidth",
    "getWindowHeight",
    "getSteamManager",
    "getModManager",
    "getUserFileManager",
    "getCustomizationOptionsManager",
    "getEventCommandIndex",
    "appendBacklogCommand",
    "changeInputDevice",
    "getInputDeviceType",
    "getKeyBinding",
    "setKeyBinding",
    "getGamepadBinding",
    "setGamepadBinding",
    "readTestFile",
    "writeTestFile",
];

/// Ids named by code or the reference without a `SATD.md` register entry.
const DANGLING: [&str; 14] = [
    "SATD-srpgstudio-class-custom",
    "SATD-srpgstudio-class-list",
    "SATD-srpgstudio-sound-table",
    "SATD-srpgstudio-unit-chip",
    "SATD-srpgstudio-map-scene",
    "SATD-srpgstudio-material-voice",
    "SATD-srpgstudio-user-data",
    "SATD-srpgstudio-unit-custom",
    "SATD-srpgstudio-skill-reference-list",
    "SATD-srpgstudio-scenario-driver",
    "SATD-srpgstudio-battle-setup",
    "SATD-srpgstudio-map-info",
    "SATD-srpgstudio-map-list",
    "SATD-srpgstudio-title-surface",
];

fn ledger_rows() -> Vec<[&'static str; 5]> {
    let mut lines = LEDGER
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'));
    assert_eq!(
        lines.next(),
        Some("id\tsurface\tnative_status\tcategory\tevidence"),
        "open-ledger.tsv header"
    );
    lines
        .map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            assert_eq!(cells.len(), 5, "row must carry five columns: {line}");
            let row = [cells[0], cells[1], cells[2], cells[3], cells[4]];
            for cell in [row[0], row[1], row[2], row[4]] {
                assert!(!cell.trim().is_empty(), "empty field in row: {line}");
            }
            assert!(
                CATEGORIES.contains(&row[3]),
                "non-terminal category {:?} in row: {line}",
                row[3]
            );
            row
        })
        .collect()
}

#[test]
fn ledger_adjudicates_every_open_root_member() {
    let rows = ledger_rows();
    let open: Vec<_> = ROOT_MEMBERS
        .iter()
        .filter(|member| member.status == Status::Open)
        .collect();
    assert_eq!(open.len(), 5, "ROOT_MEMBERS keeps 5 Status::Open rows");
    for member in open {
        let row = rows
            .iter()
            .find(|row| row[1] == member.name)
            .unwrap_or_else(|| panic!("missing ledger row for {}", member.name));
        assert_eq!(row[2], "Open", "{}", member.name);
        assert_eq!(row[3], "unsupported", "{}", member.name);
        assert!(!member.satd.is_empty(), "{}", member.name);
    }
}

#[test]
fn ledger_lists_the_33_uncalled_declared_members_as_unreachable() {
    let rows = ledger_rows();
    for name in UNEXERCISED {
        let row = rows
            .iter()
            .find(|row| row[1] == name)
            .unwrap_or_else(|| panic!("missing ledger row for uncalled member {name}"));
        assert_eq!(row[3], "unreachable", "{name}");
        assert!(
            row[4].contains("callsite-census"),
            "{name} must cite the callsite census"
        );
    }
    assert_eq!(
        rows.iter()
            .filter(|row| row[0].starts_with("srpg-root-unexercised-"))
            .count(),
        UNEXERCISED.len(),
        "one row per uncalled declared member"
    );
}

#[test]
fn ledger_covers_every_satd_heading_and_dangling_id() {
    let rows = ledger_rows();
    let surfaces: Vec<&str> = rows.iter().map(|row| row[1]).collect();

    let mut headings = 0usize;
    for line in SATD.lines() {
        let Some(heading) = line.strip_prefix("## ") else {
            continue;
        };
        if !heading.starts_with("SATD-srpgstudio-") {
            continue;
        }
        let id = heading
            .split_whitespace()
            .next()
            .expect("SATD heading carries an id");
        assert!(
            surfaces.contains(&id),
            "SATD.md entry {id} is missing from open-ledger.tsv"
        );
        headings += 1;
    }
    assert!(
        headings >= 19,
        "expected the 19 SATD-srpgstudio-* entries, found {headings}"
    );

    for id in DANGLING {
        assert!(
            surfaces.contains(&id),
            "dangling id {id} is missing from open-ledger.tsv"
        );
    }
}
