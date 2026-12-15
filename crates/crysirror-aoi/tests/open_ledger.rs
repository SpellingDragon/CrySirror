//! Reconciliation between the Aoi open-ledger and the syscall inventory.
//!
//! `open-ledger.tsv` is the single terminal-adjudication truth for the rows
//! that are not `Handled`; this test pins it against [`INVENTORY`] and the
//! hand-maintained counts in the docs and README.

use std::collections::BTreeSet;

use crysirror_aoi::syscalls::{INVENTORY, Status};

const LEDGER: &str = include_str!("../open-ledger.tsv");
const README: &str = include_str!("../README.md");
const DOC: &str = include_str!("../../../docs/native-api/aoi.md");

const CATEGORIES: [&str; 5] = [
    "implemented",
    "unsupported",
    "host-substitute",
    "unreachable",
    "preprocess-substitute",
];

fn rows() -> Vec<Vec<&'static str>> {
    let mut lines = LEDGER
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    let header: Vec<&str> = lines
        .next()
        .expect("open-ledger.tsv has a header")
        .split('\t')
        .collect();
    assert_eq!(
        header,
        vec!["id", "surface", "native_status", "category", "evidence"],
        "open-ledger.tsv header"
    );
    lines
        .map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            assert_eq!(cells.len(), 5, "row column count: {line:?}");
            cells
        })
        .collect()
}

#[test]
fn aoi_open_ledger_adjudicates_every_recorded_syscall() {
    let rows = rows();
    let mut ids = BTreeSet::new();
    for row in &rows {
        assert!(ids.insert(row[0]), "duplicate ledger id {}", row[0]);
        assert!(!row[0].trim().is_empty(), "empty id in {row:?}");
        assert!(!row[1].trim().is_empty(), "empty surface in {row:?}");
        assert!(!row[2].trim().is_empty(), "empty native_status in {row:?}");
        assert!(
            CATEGORIES.contains(&row[3].trim()),
            "non-terminal category {:?} in {row:?}",
            row[3]
        );
        assert!(!row[4].trim().is_empty(), "empty evidence in {row:?}");
    }

    let recorded: BTreeSet<&str> = INVENTORY
        .iter()
        .filter(|call| call.status == Status::Recorded)
        .map(|call| call.id)
        .collect();
    assert_eq!(recorded.len(), 42, "42 Recorded syscalls expected");
    let surfaces: BTreeSet<&str> = rows.iter().map(|row| row[1].trim()).collect();
    for id in &recorded {
        assert!(
            surfaces.contains(id),
            "ledger missing Recorded syscall {id}"
        );
    }
    let inventory_ids: BTreeSet<&str> = INVENTORY.iter().map(|call| call.id).collect();
    let ledger_syscall_ids: BTreeSet<&str> = rows
        .iter()
        .map(|row| row[0])
        .filter(|id| inventory_ids.contains(id))
        .collect();
    assert_eq!(
        ledger_syscall_ids, recorded,
        "ledger syscall rows must match the Recorded set bidirectionally"
    );
    assert_eq!(INVENTORY.len(), 63, "INVENTORY holds 63 reachable exports");
    let handled = INVENTORY
        .iter()
        .filter(|call| call.status == Status::Handled)
        .count();
    let noop = INVENTORY
        .iter()
        .filter(|call| call.status == Status::OriginalNoop)
        .count();
    let open = INVENTORY
        .iter()
        .filter(|call| matches!(call.status, Status::Open | Status::Recorded))
        .count();
    assert_eq!((handled, open, noop), (16, 42, 5));
}

#[test]
fn aoi_open_ledger_covers_opcodes_unreached_exports_and_satd() {
    let rows = rows();
    for (id, surface) in [
        ("opcode-0x63", "0x63"),
        ("opcode-0x64", "0x64"),
        ("opcode-0x65", "0x65"),
    ] {
        let row = rows
            .iter()
            .find(|row| row[0] == id)
            .unwrap_or_else(|| panic!("ledger missing {id}"));
        assert_eq!(row[1], surface);
        assert_eq!(row[3], "unreachable", "{id} terminal category");
    }
    for id in [
        "satd-2-dragon-payload",
        "satd-6-unreached-exports",
        "satd-7-inventory-profile",
        "satd-9-console-hosts",
        "media-iv50-cutscenes",
    ] {
        assert!(rows.iter().any(|row| row[0] == id), "ledger missing {id}");
    }
    let iv50 = rows
        .iter()
        .find(|row| row[0] == "media-iv50-cutscenes")
        .expect("iv50 row");
    assert_eq!(iv50[3], "preprocess-substitute");
    assert!(
        iv50[4].contains("transcode_aoi_iv50_movies"),
        "preprocess-substitute evidence must bind the real converter"
    );
}

#[test]
fn aoi_docs_state_the_inventory_tally_and_movie_path() {
    assert!(
        DOC.contains("Status tally: 16 handled, 42 open (all captured), 5 original-noop = 63."),
        "docs/native-api/aoi.md syscall tally must match INVENTORY (16/42/5)"
    );
    assert!(
        !DOC.contains("15 handled, 43 open"),
        "stale syscall tally remains in docs/native-api/aoi.md"
    );
    assert!(
        README.contains("transcode_aoi_iv50_movies"),
        "README must state the 0xe1 cutscene path through the staged ogv companion"
    );
    assert!(
        !README.contains("Machine::degraded()"),
        "README must not describe the retired 0xe1 Indeo 5 degradation"
    );
    assert!(
        README.contains("open-ledger.tsv"),
        "README must point at the open-ledger adjudication ledger"
    );
}
