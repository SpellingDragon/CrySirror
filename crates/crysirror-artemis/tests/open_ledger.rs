//! Policy-refusal whitelist contract tests for Artemis `host_map`.

use crysirror_artemis::host_map::{
    self, Entry, Inventory, Namespace, Route, Row, State, UNSUPPORTED_WHITELIST,
};

const REFERENCE_DOC: &str = include_str!("../../../docs/native-api/artemis.md");

#[test]
fn artemis_unsupported_whitelist_covers_all_refusals_bidirectionally() {
    let inventory = Inventory::build();
    host_map::validate_unsupported_whitelist(inventory.rows(), UNSUPPORTED_WHITELIST)
        .expect("live inventory and UNSUPPORTED_WHITELIST agree bidirectionally");

    assert_eq!(UNSUPPORTED_WHITELIST.len(), 19);
    assert_eq!(inventory.count(State::Unsupported), UNSUPPORTED_WHITELIST.len());
    assert!(
        REFERENCE_DOC.contains("<!-- BEGIN GENERATED DISPATCH TABLES -->"),
        "docs/native-api/artemis.md is missing generated dispatch projection marker"
    );

    for row in inventory
        .rows()
        .iter()
        .filter(|row| row.entry.route.state() == State::Unsupported)
    {
        let pinned = host_map::unsupported_policy(row.namespace, row.entry.name)
            .unwrap_or_else(|| panic!("missing whitelist entry for {}", row.entry.name));
        let reason = row.entry.route.reason().expect("Route::Unsupported reason");
        assert_eq!(pinned.rationale, reason);
        assert!(!pinned.policy.label().is_empty());
        assert!(
            REFERENCE_DOC.contains(row.entry.name),
            "docs/native-api/artemis.md missing {}",
            row.entry.name
        );
        assert!(
            REFERENCE_DOC.contains(pinned.policy.label()),
            "docs/native-api/artemis.md missing policy label {}",
            pinned.policy.label()
        );
        assert!(
            REFERENCE_DOC.contains(reason),
            "docs/native-api/artemis.md missing rationale for {}",
            row.entry.name
        );
    }
}

#[test]
fn artemis_unsupported_whitelist_rejects_unlisted_or_drifted_refusal() {
    let base_rows = Inventory::build().rows().to_vec();

    let mut with_unlisted = base_rows.clone();
    with_unlisted.push(Row {
        namespace: Namespace::Tag,
        entry: Entry {
            name: "unlisted_refusal_tag",
            route: Route::Unsupported("unlisted policy refusal"),
        },
    });
    let unlisted_err = host_map::validate_unsupported_whitelist(&with_unlisted, UNSUPPORTED_WHITELIST)
        .expect_err("unlisted Route::Unsupported entry is rejected");
    assert!(unlisted_err.contains("unlisted_refusal_tag"), "{unlisted_err}");

    let mut with_empty_reason = base_rows.clone();
    with_empty_reason.push(Row {
        namespace: Namespace::Tag,
        entry: Entry {
            name: "empty_reason_tag",
            route: Route::Unsupported("   "),
        },
    });
    let empty_err =
        host_map::validate_unsupported_whitelist(&with_empty_reason, UNSUPPORTED_WHITELIST)
            .expect_err("unreasoned Route::Unsupported entry is rejected");
    assert!(empty_err.contains("empty_reason_tag"), "{empty_err}");

    let mut with_drifted_reason = base_rows.clone();
    let idx = with_drifted_reason
        .iter()
        .position(|row| row.namespace == Namespace::Tag && row.entry.name == "openbrowser")
        .expect("openbrowser in inventory");
    with_drifted_reason[idx].entry.route = Route::Unsupported("drifted policy rationale");
    let drift_err =
        host_map::validate_unsupported_whitelist(&with_drifted_reason, UNSUPPORTED_WHITELIST)
            .expect_err("drifted rationale is rejected");
    assert!(drift_err.contains("openbrowser"), "{drift_err}");

    let mut extra_whitelist = UNSUPPORTED_WHITELIST.to_vec();
    extra_whitelist.push(host_map::UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "jump",
        policy: host_map::UnsupportedPolicy::HostContract,
        rationale: "not actually unsupported",
    });
    let state_err = host_map::validate_unsupported_whitelist(&base_rows, &extra_whitelist)
        .expect_err("non-Unsupported whitelist entry is rejected");
    assert!(state_err.contains("jump"), "{state_err}");
}

const LEDGER: &str = include_str!("../open-ledger.tsv");
const SATD: &str = include_str!("../SATD.md");

const TERMINAL_CATEGORIES: &[&str] = &[
    "implemented",
    "unsupported",
    "host-substitute",
    "unreachable",
    "preprocess-substitute",
];

struct LedgerRow {
    id: &'static str,
    surface: &'static str,
    native_status: &'static str,
    category: &'static str,
    evidence: &'static str,
}

fn ledger_rows() -> Vec<LedgerRow> {
    let mut lines = LEDGER
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'));
    let header = lines.next().expect("open-ledger.tsv header");
    assert_eq!(
        header, "id\tsurface\tnative_status\tcategory\tevidence",
        "open-ledger.tsv header"
    );
    let mut rows = Vec::new();
    for line in lines {
        let cells: Vec<&str> = line.split('\t').collect();
        assert_eq!(cells.len(), 5, "open-ledger.tsv column count: {line}");
        rows.push(LedgerRow {
            id: cells[0],
            surface: cells[1],
            native_status: cells[2],
            category: cells[3],
            evidence: cells[4],
        });
    }
    rows
}

fn ledger_id(namespace: Namespace, name: &str) -> String {
    let kind = match namespace {
        Namespace::Tag => "tag",
        Namespace::Method => "method",
        Namespace::AstCommand => "ast",
    };
    format!("artemis-{kind}-{name}")
}

#[test]
fn artemis_ledger_reconciles_with_host_map_routes() {
    let inventory = Inventory::build();
    let rows = ledger_rows();

    let mut ids = std::collections::BTreeSet::new();
    for row in &rows {
        assert!(
            TERMINAL_CATEGORIES.contains(&row.category),
            "non-terminal category {:?} in row {}",
            row.category,
            row.id
        );
        assert!(
            !row.evidence.trim().is_empty(),
            "empty evidence in row {}",
            row.id
        );
        assert!(ids.insert(row.id), "duplicate ledger id {}", row.id);
        assert!(
            row.id.starts_with("artemis-tag-")
                || row.id.starts_with("artemis-method-")
                || row.id.starts_with("artemis-drift-")
                || row.id.starts_with("artemis-satd-"),
            "unclassified ledger id {}",
            row.id
        );
    }

    let mut expected_non_handled = std::collections::BTreeSet::new();
    for row in inventory.rows() {
        let state = row.entry.route.state();
        let expected_status = match state {
            State::Handled => continue,
            State::Open => "Open",
            State::Unsupported => "Unsupported",
        };
        let id = ledger_id(row.namespace, row.entry.name);
        expected_non_handled.insert(id.clone());
        let ledger_row = rows
            .iter()
            .find(|ledger| ledger.id == id.as_str())
            .unwrap_or_else(|| panic!("open-ledger.tsv missing {id}"));
        assert_eq!(ledger_row.surface, row.entry.name, "{id} surface");
        assert_eq!(ledger_row.native_status, expected_status, "{id} status");
        if state == State::Unsupported {
            assert_eq!(ledger_row.category, "unsupported", "{id} category");
            let pinned = host_map::unsupported_policy(row.namespace, row.entry.name)
                .unwrap_or_else(|| panic!("no whitelist policy for {id}"));
            assert!(
                ledger_row.evidence.contains(pinned.policy.label()),
                "{id} policy label"
            );
            assert!(
                ledger_row.evidence.contains(pinned.rationale),
                "{id} rationale"
            );
        }
    }

    let ledger_non_handled: std::collections::BTreeSet<String> = rows
        .iter()
        .filter(|row| {
            row.id.starts_with("artemis-tag-") || row.id.starts_with("artemis-method-")
        })
        .map(|row| row.id.to_string())
        .collect();
    assert_eq!(
        ledger_non_handled, expected_non_handled,
        "ledger non-handled rows drifted from host_map"
    );

    for row in &rows {
        if row.id.starts_with("artemis-drift-") {
            let entry = inventory
                .rows()
                .iter()
                .find(|candidate| candidate.entry.name == row.surface)
                .unwrap_or_else(|| panic!("drift row {} names no host_map entry", row.id));
            assert_eq!(
                entry.entry.route.state(),
                State::Handled,
                "drift row {}",
                row.id
            );
            assert_eq!(row.native_status, "Handled", "drift row {}", row.id);
            assert_eq!(row.category, "implemented", "drift row {}", row.id);
        }
    }
}

#[test]
fn artemis_ledger_adjudicates_every_satd_section() {
    let rows = ledger_rows();
    let mut sections = Vec::new();
    for line in SATD.lines() {
        if let Some(heading) = line.strip_prefix("## SATD-") {
            let slug = heading
                .split_whitespace()
                .next()
                .expect("SATD heading slug");
            sections.push(format!("SATD-{slug}"));
        }
    }
    assert_eq!(sections.len(), 39, "SATD sections: {}", sections.len());
    for surface in &sections {
        let row = rows
            .iter()
            .find(|row| row.surface == surface.as_str())
            .unwrap_or_else(|| panic!("open-ledger.tsv missing {surface}"));
        assert!(
            TERMINAL_CATEGORIES.contains(&row.category),
            "non-terminal category for {surface}"
        );
        assert!(
            !row.evidence.trim().is_empty(),
            "empty evidence for {surface}"
        );
    }
    for row in &rows {
        if row.surface.starts_with("SATD-artemis-") {
            assert!(
                sections.iter().any(|surface| surface.as_str() == row.surface),
                "unknown SATD row {}",
                row.surface
            );
        }
    }
}
