// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! `open-ledger.tsv` contract: the 13 `Status::Open` rows of
//! [`crysirror_pasture::rules::BEHAVIOURS`] carry a terminal adjudication
//! category with evidence, and no ledger row reopens `Open`.

use crysirror_pasture::rules::BEHAVIOURS;

const LEDGER: &str = include_str!("../open-ledger.tsv");
const HEADER: &str = "id\tsurface\tnative_status\tcategory\tevidence";
const TERMINAL_CATEGORIES: [&str; 5] = [
    "implemented",
    "unsupported",
    "host-substitute",
    "unreachable",
    "preprocess-substitute",
];

struct Row {
    id: String,
    surface: String,
    native_status: String,
    category: String,
    evidence: String,
}

fn ledger_rows() -> Vec<Row> {
    let mut lines = LEDGER.lines().filter(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty() && !trimmed.starts_with('#')
    });
    assert_eq!(
        lines.next().map(str::trim),
        Some(HEADER),
        "open-ledger.tsv must start with the five-column header"
    );
    let mut rows = Vec::new();
    for (index, line) in lines.enumerate() {
        let cells: Vec<&str> = line.split('\t').map(str::trim).collect();
        assert_eq!(
            cells.len(),
            5,
            "open-ledger.tsv line {} must carry five tab-separated cells: {cells:?}",
            index + 2
        );
        rows.push(Row {
            id: cells[0].to_owned(),
            surface: cells[1].to_owned(),
            native_status: cells[2].to_owned(),
            category: cells[3].to_owned(),
            evidence: cells[4].to_owned(),
        });
    }
    rows
}

#[test]
fn pasture_open_behaviours_are_adjudicated_in_the_ledger() {
    let rows = ledger_rows();
    let open: Vec<&str> = BEHAVIOURS
        .iter()
        .filter(|behaviour| behaviour.is_open())
        .map(|behaviour| behaviour.name)
        .collect();
    assert_eq!(open.len(), 13, "BEHAVIOURS keeps 13 Open source rows");

    let mut ids = std::collections::BTreeSet::new();
    let mut surfaces = std::collections::BTreeSet::new();
    for row in &rows {
        assert!(!row.id.is_empty(), "ledger row needs an id");
        assert!(
            ids.insert(row.id.clone()),
            "duplicate ledger id {}",
            row.id
        );
        assert!(!row.surface.is_empty(), "{} needs a surface", row.id);
        assert!(
            surfaces.insert(row.surface.clone()),
            "duplicate ledger surface {}",
            row.surface
        );
        assert!(
            !row.native_status.is_empty(),
            "{} needs a native_status",
            row.surface
        );
        assert!(
            !row.evidence.is_empty(),
            "{} needs evidence",
            row.surface
        );
        assert!(
            row.category != "open"
                && !row.category.eq_ignore_ascii_case("open")
                && row.category != "partial"
                && row.category != "deferred",
            "{} must resolve to a terminal category, got {}",
            row.surface,
            row.category
        );
        assert!(
            TERMINAL_CATEGORIES.contains(&row.category.as_str()),
            "{} carries non-canonical category {}",
            row.surface,
            row.category
        );
        let status = row.native_status.to_ascii_lowercase().replace('-', "_");
        assert_ne!(
            status, "tier_exempt",
            "{} must not carry a tier_exempt token",
            row.surface
        );
        match row.category.as_str() {
            "host-substitute" => assert!(
                row.evidence.contains("HostServices") || row.evidence.contains("crysirror-"),
                "{} host-substitute evidence must name the shared boundary: {}",
                row.surface,
                row.evidence
            ),
            "implemented" => assert!(
                row.evidence.contains("tests/"),
                "{} implemented evidence must cite a verification test: {}",
                row.surface,
                row.evidence
            ),
            _ => {}
        }
    }

    for name in &open {
        assert!(
            surfaces.contains(*name),
            "open-ledger.tsv is missing BEHAVIOURS Open row {name}"
        );
    }
    for row in &rows {
        assert!(
            open.contains(&row.surface.as_str()),
            "{} is not an Open row of BEHAVIOURS",
            row.surface
        );
        assert_eq!(
            row.native_status, "Open",
            "{} native_status must be the BEHAVIOURS source label",
            row.surface
        );
    }
    assert_eq!(
        rows.len(),
        open.len(),
        "the ledger adjudicates every Open row once and nothing else"
    );
}
