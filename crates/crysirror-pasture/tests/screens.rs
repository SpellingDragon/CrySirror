// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The four screens the adapter used to report as named `Open` rows, driven
//! through their own updates: the title gallery, the commission row's person
//! picker and execution, the network shop and live grid, and the skills
//! purchase. Every fixture here is synthetic; no game asset is read.

use crysirror_core::state::Rect;
use crysirror_pasture::{
    gallery::{
        self, GalleryMode, GalleryScreen, CASES, CELL_SE_SITE, GRID_CELLS, GRID_COLUMNS,
        GRID_LEFT, GRID_STEP, GRID_TOP, STRIP_SE_SITE, STRIP_STEP, STRIP_TOP, VIEWER_SE_SITE,
    },
    game::{
        self, SkillAction, SkillResources, SkillSettlement, SkillsScreen, SKILLS,
        SKILL_EXCHANGE, SKILL_EXCHANGE_SE_SITE, SKILL_LEARN_SE_SITE, SKILL_REFUSED_SE_SITE,
    },
    rooms::{
        self, AssignRoom, ExecutionRoom, LiveCell, LiveRoom, PersonPool, PersonSlot, ShopRoom,
        ShopSlot,
    },
    title::DataPointer,
};

fn pointer(x: i32, y: i32, left_pressed: bool) -> DataPointer {
    DataPointer {
        x,
        y,
        left_down: left_pressed,
        left_pressed,
        right_pressed: false,
        wheel_up: false,
        wheel_down: false,
    }
}

fn centre(rect: Rect) -> (i32, i32) {
    (
        rect.x + rect.width as i32 / 2,
        rect.y + rect.height as i32 / 2,
    )
}

#[test]
fn gallery_menu_viewer_cues_and_close() {
    let mut gallery = GalleryScreen::new();
    assert_eq!(gallery.mode(), GalleryMode::Menu);
    assert_eq!(gallery.category(), 1);

    // The strip click stores the selected category and plays its se.
    let strip = pointer(gallery::STRIP_LEFT + STRIP_STEP * 3 + 4, STRIP_TOP, true);
    let update = gallery.update(&strip);
    assert!(update.hit);
    assert_eq!(update.se_site, Some(STRIP_SE_SITE));
    assert_eq!(gallery.category(), 4);

    // A grid cell opens the viewer only for an unlocked case.
    let (index, case) = (0..GRID_CELLS)
        .map(|index| (index, gallery.cell(index)))
        .find(|(_, case)| *case != 0)
        .expect("the active category lists a case");
    gallery.unlock(case).unwrap();
    let cell = pointer(
        GRID_LEFT + GRID_STEP * (index % GRID_COLUMNS) as i32,
        GRID_TOP + GRID_STEP * (index / GRID_COLUMNS) as i32,
        true,
    );
    let update = gallery.update(&cell);
    assert!(update.hit);
    assert_eq!(update.open_case, Some(case));
    assert_eq!(update.se_site, Some(CELL_SE_SITE));
    assert_eq!(gallery.mode(), GalleryMode::Viewer);
    assert_eq!(gallery.case(), case);

    // The viewer's click advances the voice index and plays its se.
    let update = gallery.update(&pointer(0, 0, true));
    assert_eq!(update.se_site, Some(VIEWER_SE_SITE));
    assert_eq!(gallery.voice(), 1);

    // The viewer close returns to the menu; the menu close is the leaving edge.
    let close = centre(game::CLOSE_BOX);
    let update = gallery.update(&pointer(close.0, close.1, true));
    assert!(update.close);
    assert_eq!(gallery.mode(), GalleryMode::Menu);
    let update = gallery.update(&pointer(close.0, close.1, true));
    assert!(update.close);
    assert_eq!(gallery.mode(), GalleryMode::Menu);
    assert!(update.hit);

    // A locked case and an id past the unlocked array are refused by name.
    assert!(gallery.open_case(case.wrapping_add(1)).is_err());
    assert!(gallery.unlock(CASES as u32).is_err());
}

#[test]
fn assign_room_scan_confirm_close_and_invalid() {
    let mut pool = PersonPool::new();
    assert_eq!(pool.free(), None);
    pool.set(3, PersonSlot::ready(1)).unwrap();
    assert_eq!(pool.free(), Some(3));
    assert!(pool.executable(3));

    let mut room = AssignRoom::new(2, &pool).unwrap();
    assert_eq!(room.commission(), 2);
    assert_eq!(room.free_slots().to_vec(), vec![3]);

    // The confirm names the free slot the click picked.
    let cell = centre(room.cell_box(0));
    let update = room.update(&pointer(cell.0, cell.1, true));
    assert!(update.hit);
    assert_eq!(update.confirm, Some(3));

    // The cancel binding leaves the room.
    let close = centre(game::CLOSE_BOX);
    let update = room.update(&pointer(close.0, close.1, true));
    assert!(update.close);
    assert!(update.hit);

    // Commission ids outside 1..=5 and an empty scan fail by name.
    assert!(AssignRoom::new(0, &pool).is_err());
    assert!(AssignRoom::new(6, &pool).is_err());
    assert!(AssignRoom::new(1, &PersonPool::new()).is_err());
    assert!(pool.set(rooms::PERSONS, PersonSlot::ready(1)).is_err());
}

#[test]
fn execution_room_progress_cancel_and_invalid() {
    assert_eq!(game::GameScreen::Execution.native(), 0xa);
    assert_eq!(game::GameScreen::Execution.name(), "execution");
    assert!(ExecutionRoom::new(rooms::PERSONS).is_err());

    let mut room = ExecutionRoom::new(2).expect("slot 2");
    assert_eq!(room.slot(), 2);
    let mut done = None;
    let mut ticks = 0;
    while done.is_none() && ticks < 200 {
        done = room.update(&pointer(0, 0, true)).done;
        ticks += 1;
    }
    assert_eq!(done, Some(true));
    assert_eq!(room.progress(), 0xff);
    // The first phase needs 0xff / step presses, the hold 0x3c frames.
    assert!(ticks <= (0xff / rooms::EXECUTION_STEP) as usize + 2 + rooms::EXECUTION_HOLD as usize);
    assert!(ticks >= rooms::EXECUTION_HOLD as usize);

    // The cancel binding is the delivery frame's back edge; the native body
    // has no cancel of its own.
    let mut stuck = ExecutionRoom::new(1).expect("slot 1");
    let mut cancel = pointer(0, 0, false);
    cancel.right_pressed = true;
    let update = stuck.update(&cancel);
    assert!(update.cancel);
    assert!(update.hit);
    assert_eq!(stuck.progress(), 0);
}

#[test]
fn shop_rows_purchase_refusal_close_and_invalid() {
    let mut shop = ShopRoom::new();
    shop.set(
        0,
        ShopSlot {
            item: 3,
            price: 10,
            stock: 5,
            picked: 0,
        },
    )
    .unwrap();
    shop.set_funds(25);

    // The row band selects the row, the `+` button picks one unit.
    let row = pointer(rooms::SHOP_ROW_LEFT + 10, rooms::SHOP_ROW_Y, true);
    let update = shop.update(&row);
    assert!(update.hit);
    assert_eq!(shop.selected(), 0);
    let inc = (rooms::SHOP_INC.0 + rooms::SHOP_INC.1) / 2;
    shop.update(&pointer(inc, rooms::SHOP_ROW_Y, true));
    shop.update(&pointer(inc, rooms::SHOP_ROW_Y, true));
    assert_eq!(shop.slot(0).unwrap().picked, 2);
    assert_eq!(shop.total(), 20);

    // The buy button confirms; the receipt names the items and the spend.
    let buy = (rooms::SHOP_BUY.0 + rooms::SHOP_BUY.1) / 2;
    let update = shop.update(&pointer(buy, rooms::SHOP_ROW_Y, true));
    assert!(update.buy);
    match shop.purchase() {
        rooms::ShopPurchase::Bought { items, total } => {
            assert_eq!(items, vec![(3, 2)]);
            assert_eq!(total, 20);
        }
        other => panic!("expected a settled buy, got {other:?}"),
    }
    assert_eq!(shop.funds(), 5);
    assert_eq!(shop.total(), 0);

    // A total above the funds leaves the picked row in place (0x1b77f).
    shop.set_funds(0);
    shop.increase(0);
    match shop.purchase() {
        rooms::ShopPurchase::Short { total, funds } => assert_eq!((total, funds), (10, 0)),
        other => panic!("expected the refusal arm, got {other:?}"),
    }
    assert_eq!(shop.slot(0).unwrap().picked, 1);

    // The reset button and the `-` floor keep the row consistent.
    let reset = (rooms::SHOP_RESET.0 + rooms::SHOP_RESET.1) / 2;
    shop.update(&pointer(reset, rooms::SHOP_ROW_Y, true));
    assert_eq!(shop.slot(0).unwrap().picked, 0);
    shop.decrease(0);
    assert_eq!(shop.slot(0).unwrap().picked, 0);

    let close = centre(game::CLOSE_BOX);
    let update = shop.update(&pointer(close.0, close.1, true));
    assert!(update.close);

    // A row past the six-slot array is refused by name.
    assert!(shop.set(rooms::SHOP_SLOTS, ShopSlot::default()).is_err());
}

#[test]
fn live_grid_click_close_and_invalid() {
    let mut live = LiveRoom::with_catalog();
    let kind = live.cell(0).expect("the catalogue seeds cell 0").kind;
    assert_ne!(kind, 0);

    // A cell click names the page its kind loads.
    let page = rooms::LIVE_PAGES
        .iter()
        .find(|(kind_at, _)| *kind_at == kind)
        .map(|(_, page)| *page)
        .expect("the catalogue kind has a page row");
    let cell = centre(LiveRoom::cell_box(0));
    let update = live.update(&pointer(cell.0, cell.1, true));
    assert!(update.hit);
    assert_eq!(update.page, Some(page));

    let close = centre(game::CLOSE_BOX);
    let update = live.update(&pointer(close.0, close.1, true));
    assert!(update.close);

    // Records past the 36-cell array are refused by name.
    assert!(live.set(rooms::LIVE_CELLS, LiveCell::default()).is_err());
}

#[test]
fn skills_purchase_exchange_refusal_close_and_invalid() {
    let mut skills = SkillsScreen::new();
    assert!(skills.grant(SKILLS).is_err());
    assert!(!skills.learned(0));

    // The purchase spends both counters and stores the learned word.
    skills.set_resources(SkillResources {
        points: 5,
        funds: 0,
    });
    let receipt = skills.settle(SkillAction::Learn {
        skill: 0,
        points: 5,
        funds: 0,
        removes_commission: None,
        unlocks_service: None,
    });
    assert_eq!(
        receipt,
        SkillSettlement::Learned {
            skill: 0,
            points: 5,
            funds: 0,
            removes_commission: None,
            unlocks_service: None,
            site: SKILL_LEARN_SE_SITE,
        }
    );
    assert!(skills.learned(0));
    assert_eq!(skills.resources().points, 0);

    // The exchange converts every held point into funds and learns nothing.
    skills.set_resources(SkillResources {
        points: 100,
        funds: 0,
    });
    let receipt = skills.settle(SkillAction::Exchange {
        skill: SKILL_EXCHANGE,
        points: 100,
        funds: 100 * game::SKILL_POINT_VALUE,
    });
    assert_eq!(
        receipt,
        SkillSettlement::Exchanged {
            skill: SKILL_EXCHANGE,
            points: 100,
            funds: 100 * game::SKILL_POINT_VALUE,
            site: SKILL_EXCHANGE_SE_SITE,
        }
    );
    assert!(!skills.learned(SKILL_EXCHANGE));

    // A refused click changes nothing and plays the failure se.
    skills.set_resources(SkillResources {
        points: 0,
        funds: 0,
    });
    let receipt = skills.settle(SkillAction::Requires {
        skill: 1,
        prerequisite: 1,
    });
    assert_eq!(
        receipt,
        SkillSettlement::Refused {
            site: SKILL_REFUSED_SE_SITE,
        }
    );
    assert!(!skills.learned(1));

    // The close box leaves the page.
    let close = centre(game::CLOSE_BOX);
    let update = skills.update(&pointer(close.0, close.1, true));
    assert!(update.close);
    assert!(update.hit);
}
