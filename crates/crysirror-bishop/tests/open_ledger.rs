// SPDX-License-Identifier: MIT
//! M2 open-ledger reconciliation for the Bishop crate.
//!
//! The ledger (`open-ledger.tsv`) is the terminal adjudication projection of
//! the `system::API` source rows: every `Open` row must carry one of the five
//! canonical terminal categories and non-empty evidence, and the snapshot debt
//! must stay the named `unsupported` ruling.

use crysirror_bishop::system::{API, Status};
use std::collections::BTreeSet;

const LEDGER: &str = include_str!("../open-ledger.tsv");
const SATD: &str = include_str!("../SATD.md");

const TERMINAL_CATEGORIES: [&str; 5] = [
    "implemented",
    "unsupported",
    "host-substitute",
    "unreachable",
    "preprocess-substitute",
];

type Row = [String; 5];

fn ledger_rows() -> Vec<Row> {
    let mut lines = LEDGER.lines().filter(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with('#')
    });
    let header = lines.next().expect("open-ledger.tsv header");
    assert_eq!(
        header, "id\tsurface\tnative_status\tcategory\tevidence",
        "open-ledger.tsv header must be id/surface/native_status/category/evidence"
    );
    lines
        .map(|line| {
            let cells: Vec<String> = line
                .split('\t')
                .map(|cell| cell.trim().to_owned())
                .collect();
            assert_eq!(
                cells.len(),
                5,
                "open-ledger.tsv row must carry five columns: {line}"
            );
            [
                cells[0].clone(),
                cells[1].clone(),
                cells[2].clone(),
                cells[3].clone(),
                cells[4].clone(),
            ]
        })
        .collect()
}

#[test]
fn bishop_open_ledger_covers_every_api_open_row() {
    let rows = ledger_rows();
    let surfaces: BTreeSet<&str> = rows.iter().map(|row| row[1].as_str()).collect();
    let ids: BTreeSet<&str> = rows.iter().map(|row| row[0].as_str()).collect();

    let open_rows: Vec<_> = API.iter().filter(|row| row.status == Status::Open).collect();
    assert_eq!(open_rows.len(), 633, "the API denominator has 633 Open rows");
    for row in &open_rows {
        assert!(
            surfaces.contains(row.id) || ids.contains(row.id),
            "open-ledger.tsv is missing API Open row {}",
            row.id
        );
        let ledger = rows
            .iter()
            .find(|ledger| ledger[0].as_str() == row.id || ledger[1].as_str() == row.id)
            .unwrap_or_else(|| panic!("open-ledger.tsv is missing {}", row.id));
        assert_eq!(ledger[2], "Open", "{} must keep its source status", row.id);
        assert!(
            !ledger[4].is_empty() && ledger[4].contains(row.gap),
            "{} evidence must cite its SATD key {}",
            row.id,
            row.gap
        );
    }
}

#[test]
fn bishop_open_ledger_rows_are_terminal_and_carry_evidence() {
    let rows = ledger_rows();
    let mut seen_ids = BTreeSet::new();
    for row in &rows {
        let [id, surface, native_status, category, evidence] = row;
        assert!(!id.is_empty(), "row without id: {row:?}");
        assert!(seen_ids.insert(id.as_str()), "duplicate ledger id {id}");
        assert!(!surface.is_empty(), "row without surface: {row:?}");
        assert!(!native_status.is_empty(), "row without native_status: {row:?}");
        assert!(
            !native_status.eq_ignore_ascii_case("tier_exempt"),
            "tier_exempt is forbidden in {id}"
        );
        assert!(
            TERMINAL_CATEGORIES.contains(&category.as_str()),
            "row {id} carries non-terminal category {category}"
        );
        assert!(
            !category.eq_ignore_ascii_case("open"),
            "Open is never a terminal category ({id})"
        );
        assert!(!evidence.is_empty(), "row {id} carries no evidence");
    }
    assert!(
        rows.len() >= 633 + 47,
        "open-ledger.tsv must cover 633 API Open + 47 Lua native Open rows"
    );
}

#[test]
fn bishop_open_ledger_covers_lua_native_open_rows_and_snapshot() {
    let rows = ledger_rows();

    let lua_rows: Vec<_> = rows
        .iter()
        .filter(|row| row[0].starts_with("bishop-lua/"))
        .collect();
    assert_eq!(lua_rows.len(), 47, "47 Lua native Open rows are adjudicated");
    for row in &lua_rows {
        assert!(
            row[4].contains("SATD-bishop-lua-native"),
            "{} must cite SATD-bishop-lua-native",
            row[0]
        );
    }

    let snapshot_rows: Vec<_> = rows
        .iter()
        .filter(|row| row[1] == "SATD-bishop-snapshot")
        .collect();
    assert_eq!(snapshot_rows.len(), 1, "one snapshot debt row");
    let snapshot = snapshot_rows[0];
    assert_eq!(snapshot[3], "unsupported", "snapshot debt is unsupported");
    assert!(
        snapshot[4].contains("SATD-bishop-snapshot") && snapshot[4].contains("adapter.rs"),
        "snapshot evidence must name the refusal site"
    );

    let section_rows: Vec<_> = rows
        .iter()
        .filter(|row| row[1].starts_with("SATD-bishop-"))
        .filter(|row| row[0].starts_with("bishop-satd/"))
        .collect();
    assert_eq!(section_rows.len(), 16, "non-API SATD sections are archived");
    for row in &section_rows {
        let heading = format!("## {}", row[1]);
        assert!(
            SATD.contains(heading.as_str()),
            "SATD.md has no `{heading}` section for archived debt"
        );
    }
}
