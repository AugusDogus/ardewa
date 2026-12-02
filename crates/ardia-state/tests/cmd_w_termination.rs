mod common;

use std::collections::HashSet;
use std::sync::Arc;

use ardia_state::actions::{Action, NewTab, PageUpdate};
use ardia_state::ids::{TabId, WindowId};
use ardia_state::model::{LiveItem, Orientation, PageKind, TabLayout, TabPage, TabPin, TileFolder};
use ardia_state::settings::{AfterClosingTab, SettingsPatch, TabStripMode};
use common::{World, check_invariants};

#[derive(Clone, Copy, Debug)]
enum Shape {
    TilesOnly,
    TilesAndRows,
    TilesAndPinnedGroup,
    RowsAndPinnedGroup,
    TileFolderAndPinnedGroup,
    TilesRowsAndReg,
    TilesPinnedGroupAndEmpty,
    TileSplitRowAndPinnedGroup,
    TileSplitRegAndPinnedGroup,
    CollapsedPinnedGroup,
    NestedPinnedGroups,
}

#[derive(Clone, Copy, Debug)]
enum PageMode {
    AllLoaded,
    IdleTiles,
    IdlePinned,
    IdleAll,
    MixedAsleep,
    DiscardedPins,
    TwoWindowShared,
    TwoWindowSharedIdleTiles,
}

const SHAPES: [Shape; 11] = [
    Shape::TilesOnly,
    Shape::TilesAndRows,
    Shape::TilesAndPinnedGroup,
    Shape::RowsAndPinnedGroup,
    Shape::TileFolderAndPinnedGroup,
    Shape::TilesRowsAndReg,
    Shape::TilesPinnedGroupAndEmpty,
    Shape::TileSplitRowAndPinnedGroup,
    Shape::TileSplitRegAndPinnedGroup,
    Shape::CollapsedPinnedGroup,
    Shape::NestedPinnedGroups,
];

const PAGE_MODES: [PageMode; 8] = [
    PageMode::AllLoaded,
    PageMode::IdleTiles,
    PageMode::IdlePinned,
    PageMode::IdleAll,
    PageMode::MixedAsleep,
    PageMode::DiscardedPins,
    PageMode::TwoWindowShared,
    PageMode::TwoWindowSharedIdleTiles,
];

const AFTER_MODES: [AfterClosingTab; 3] = [
    AfterClosingTab::PreviouslyActive,
    AfterClosingTab::TabAbove,
    AfterClosingTab::TabBelow,
];

fn set_loaded(w: &mut World, id: &TabId) {
    let url = w.state.tabs[id].url.clone();
    if !url.is_empty() {
        w.act(Action::UpdatePage {
            tab: id.clone(),
            update: PageUpdate {
                url: Some(url),
                ..PageUpdate::default()
            },
        });
    }
}

fn set_page_kind(w: &mut World, ids: &[TabId], kind: PageKind, discarded: bool) {
    let tabs = Arc::make_mut(&mut w.state.tabs);
    for id in ids {
        if let Some(tab) = tabs.get_mut(id) {
            let tab = Arc::make_mut(tab);
            if !tab.url.is_empty() {
                tab.page = TabPage {
                    kind: kind.clone(),
                    wake: None,
                    nav: None,
                    nav_seq: 0,
                    made_by: None,
                };
                tab.live.discarded = discarded;
            }
        }
    }
}

fn describe_tab(w: &World, id: &TabId) -> String {
    let Some(t) = w.state.tabs.get(id) else {
        return format!("gone({id})");
    };
    let role = match &t.pin {
        Some(TabPin::Tile { folder: Some(_) }) => "tfolder",
        Some(TabPin::Tile { folder: None }) => "tile",
        Some(TabPin::Row) => "row",
        None if w.state.in_pinned_container(id.as_str()) => "gpin",
        None if t.url.is_empty() => "empty",
        None => "reg",
    };
    let page = match &t.page.kind {
        PageKind::Idle => "idle",
        PageKind::Asleep if t.live.discarded => "discarded",
        PageKind::Asleep => "asleep",
        PageKind::Frozen { .. } => "frozen",
        PageKind::Loaded => "loaded",
        PageKind::Adopted => "adopted",
    };
    format!("{id}:{role}:{page}")
}

fn build_scenario(
    keep_top_apps: bool,
    after: AfterClosingTab,
    new_tab_opens: &str,
    share_windows: bool,
    shape: Shape,
    page_mode: PageMode,
) -> (World, WindowId) {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("keepTopAppsRunning", keep_top_apps)
            .set("afterClosingTab", after)
            .set("newTabOpens", new_tab_opens)
            .set("shareTabsAcrossWindows", share_windows)
            .set("closedTopAppTiles", true)
            .set("topAppFolders", true)
            .set("pinnedTabsReopenAtPinnedUrl", true),
        from_sync: false,
    });
    let win = w.open();
    let initial_blank = w.order(&win)[0].clone();
    let mut tiles = Vec::new();
    let mut rows = Vec::new();
    let mut gpins = Vec::new();
    let mut regs = Vec::new();

    match shape {
        Shape::TilesOnly => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
        }
        Shape::TilesAndRows => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let r1 = w.open_tab(&win, "https://r1.example/");
            let r2 = w.open_tab(&win, "https://r2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::PinTabs {
                tabs: vec![r1.clone(), r2.clone()],
                pin: Some(TabPin::Row),
            });
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
            rows.extend([r1, r2]);
        }
        Shape::TilesAndPinnedGroup => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
            gpins.extend([g1, g2]);
        }
        Shape::RowsAndPinnedGroup => {
            let r1 = w.open_tab(&win, "https://r1.example/");
            let r2 = w.open_tab(&win, "https://r2.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            w.act(Action::PinTabs {
                tabs: vec![r1.clone(), r2.clone()],
                pin: Some(TabPin::Row),
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.close(&[&initial_blank]);
            rows.extend([r1, r2]);
            gpins.extend([g1, g2]);
        }
        Shape::TileFolderAndPinnedGroup => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            let folder = TabPin::Tile {
                folder: Some(TileFolder {
                    id: "f-apps".into(),
                    name: "Apps".into(),
                    renamed_at: None,
                }),
            };
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(folder),
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
            gpins.extend([g1, g2]);
        }
        Shape::TilesRowsAndReg => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let r1 = w.open_tab(&win, "https://r1.example/");
            let u1 = w.open_tab(&win, "https://u1.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::PinTabs {
                tabs: vec![r1.clone()],
                pin: Some(TabPin::Row),
            });
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
            rows.push(r1);
            regs.push(u1);
        }
        Shape::TilesPinnedGroupAndEmpty => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.act(Action::ActivateTab {
                tab: initial_blank.clone(),
            });
            tiles.extend([t1, t2]);
            gpins.extend([g1, g2]);
            regs.push(initial_blank);
        }
        Shape::TileSplitRowAndPinnedGroup => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let r1 = w.open_tab(&win, "https://r1.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::PinTabs {
                tabs: vec![r1.clone()],
                pin: Some(TabPin::Row),
            });
            w.act(Action::SplitTabs {
                tabs: vec![t1.clone(), r1.clone()],
                orientation: Orientation::Horizontal,
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.close(&[&initial_blank]);
            tiles.push(t1);
            rows.push(r1);
            gpins.extend([g1, g2]);
        }
        Shape::TileSplitRegAndPinnedGroup => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let u1 = w.open_tab(&win, "https://u1.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone()],
                pin: Some(TabPin::TILE),
            });
            w.act(Action::SplitTabs {
                tabs: vec![t1.clone(), u1.clone()],
                orientation: Orientation::Horizontal,
            });
            w.act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            });
            w.close(&[&initial_blank]);
            w.act(Action::ActivateTab { tab: t1.clone() });
            tiles.push(t1);
            regs.push(u1);
            gpins.extend([g1, g2]);
        }
        Shape::CollapsedPinnedGroup => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let t2 = w.open_tab(&win, "https://t2.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            let u1 = w.open_tab(&win, "https://u1.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone(), t2.clone()],
                pin: Some(TabPin::TILE),
            });
            let gid = w
                .act(Action::GroupTabs {
                    tabs: vec![g1.clone(), g2.clone()],
                    name: "Bookmarks".into(),
                    pinned: true,
                })
                .group
                .unwrap();
            if let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&gid) {
                Arc::make_mut(g).collapsed = true;
            }
            w.close(&[&initial_blank]);
            tiles.extend([t1, t2]);
            gpins.extend([g1, g2]);
            regs.push(u1);
        }
        Shape::NestedPinnedGroups => {
            let t1 = w.open_tab(&win, "https://t1.example/");
            let g1 = w.open_tab(&win, "https://g1.example/");
            let g2 = w.open_tab(&win, "https://g2.example/");
            let g3 = w.open_tab(&win, "https://g3.example/");
            w.act(Action::PinTabs {
                tabs: vec![t1.clone()],
                pin: Some(TabPin::TILE),
            });
            let parent = w
                .act(Action::GroupTabs {
                    tabs: vec![g1.clone(), g2.clone(), g3.clone()],
                    name: "Root".into(),
                    pinned: true,
                })
                .group
                .unwrap();
            let child = w
                .act(Action::GroupTabs {
                    tabs: vec![g2.clone(), g3.clone()],
                    name: "Sub".into(),
                    pinned: true,
                })
                .group
                .unwrap();
            if let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&child) {
                Arc::make_mut(g).parent_id = Some(parent);
            }
            w.close(&[&initial_blank]);
            tiles.push(t1);
            gpins.extend([g1, g2, g3]);
        }
    }

    let all_pins: Vec<TabId> = tiles
        .iter()
        .chain(rows.iter())
        .chain(gpins.iter())
        .cloned()
        .collect();
    for id in all_pins.iter().chain(regs.iter()) {
        set_loaded(&mut w, id);
    }

    match page_mode {
        PageMode::AllLoaded => {}
        PageMode::IdleTiles => set_page_kind(&mut w, &tiles, PageKind::Idle, false),
        PageMode::IdlePinned => {
            let non_tiles: Vec<TabId> = rows.iter().chain(gpins.iter()).cloned().collect();
            set_page_kind(&mut w, &non_tiles, PageKind::Idle, false);
        }
        PageMode::IdleAll => {
            let all: Vec<TabId> = w.order(&win);
            set_page_kind(&mut w, &all, PageKind::Idle, false);
        }
        PageMode::MixedAsleep => {
            if all_pins.len() > 1 {
                set_page_kind(&mut w, &all_pins[1..], PageKind::Asleep, false);
            }
        }
        PageMode::DiscardedPins => {
            set_page_kind(&mut w, &all_pins, PageKind::Asleep, true);
        }
        PageMode::TwoWindowShared | PageMode::TwoWindowSharedIdleTiles => {
            let win2 = w.open();
            let w2_pins: Vec<TabId> = w
                .order(&win2)
                .into_iter()
                .filter(|t| w.state.in_pinned_container(t.as_str()))
                .collect();
            for p in w2_pins.iter().take(2) {
                w.act(Action::ActivateTab { tab: p.clone() });
                set_loaded(&mut w, p);
            }
            if matches!(page_mode, PageMode::TwoWindowSharedIdleTiles) {
                let w1_tiles: Vec<TabId> = w
                    .order(&win)
                    .into_iter()
                    .filter(|t| {
                        w.state
                            .tabs
                            .get(t)
                            .is_some_and(|t| t.pin.as_ref().is_some_and(TabPin::is_tile))
                    })
                    .collect();
                set_page_kind(&mut w, &w1_tiles, PageKind::Idle, false);
            }
        }
    }

    (w, win)
}

fn verify_cmd_w_terminates(w: &mut World, win: &WindowId, label: &str) -> Result<(), String> {
    let keep = w.state.settings.keep_top_apps_running;
    let mut trace = Vec::new();
    let initial_active = w.state.active_tab(win.as_str()).map(|t| t.id.clone());
    let mut unloaded: HashSet<TabId> = w
        .state
        .view_tabs(win.as_str(), None)
        .into_iter()
        .filter(|t| {
            initial_active.as_ref() != Some(&t.id)
                && w.state.in_pinned_container(t.id.as_str())
                && t.is_unloaded()
        })
        .map(|t| t.id.clone())
        .collect();
    let mut left_top_apps = HashSet::new();

    for step in 0..32 {
        if !w.state.windows.contains_key(win) {
            return Ok(());
        }
        let Some(active) = w.state.active_tab(win.as_str()).map(|t| t.id.clone()) else {
            return Err(format!(
                "{label}: lost active tab at step {step} | trace={trace:?}"
            ));
        };
        trace.push(describe_tab(w, &active));
        if unloaded.contains(&active) {
            return Err(format!(
                "{label}: woke unloaded pinned tab {active} at step {step} | trace={trace:?}"
            ));
        }
        if keep && left_top_apps.contains(&active) {
            return Err(format!(
                "{label}: bounced back to kept Top App {active} at step {step} | trace={trace:?}"
            ));
        }

        let was_pinned = w.state.in_pinned_container(active.as_str());
        let was_tile = w
            .state
            .tabs
            .get(&active)
            .is_some_and(|t| t.pin.as_ref().is_some_and(TabPin::is_tile));
        let was_empty_card = w
            .state
            .tabs
            .get(&active)
            .is_some_and(|t| w.state.is_empty_card_tab(t));
        let has_pinned_items = w
            .state
            .view_tabs(win.as_str(), None)
            .iter()
            .any(|t| t.id != active && w.state.in_pinned_container(t.id.as_str()));
        let leaves_empty = w.state.leaves_empty_window(&active);
        w.act(Action::CloseTabs {
            tabs: vec![active.clone()],
            last_closes_window: !leaves_empty,
        });
        check_invariants(&w.state);

        if !was_pinned && !was_empty_card && has_pinned_items && !w.state.windows.contains_key(win)
        {
            return Err(format!(
                "{label}: prematurely closed window on non-empty page {active} beside pinned items at step {step} | trace={trace:?}"
            ));
        }
        if w.state.windows.contains_key(win) {
            for t in w.state.view_tabs(win.as_str(), None) {
                if w.state.in_pinned_container(t.id.as_str()) && t.is_unloaded() {
                    unloaded.insert(t.id.clone());
                }
            }
        }
        if keep && was_tile {
            left_top_apps.insert(active);
        }
    }

    Err(format!(
        "{label}: Cmd+W did not terminate in 32 steps | trace={trace:?}"
    ))
}

#[test]
fn cmd_w_always_terminates_without_looping_across_all_configurations() {
    let mut failures = Vec::new();
    let mut total = 0usize;

    for keep in [true, false] {
        for after in AFTER_MODES {
            for new_tab_opens in ["page", "commandBar"] {
                for share in [true, false] {
                    for shape in SHAPES {
                        for page_mode in PAGE_MODES {
                            if !share
                                && matches!(
                                    page_mode,
                                    PageMode::TwoWindowShared | PageMode::TwoWindowSharedIdleTiles
                                )
                            {
                                continue;
                            }
                            let (mut w, win) =
                                build_scenario(keep, after, new_tab_opens, share, shape, page_mode);
                            let label = format!(
                                "keep={keep} after={after:?} newTab={new_tab_opens} share={share} shape={shape:?} pages={page_mode:?}"
                            );
                            total += 1;
                            if let Err(err) = verify_cmd_w_terminates(&mut w, &win, &label) {
                                failures.push(err);
                            }
                        }
                    }
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} / {total} Cmd+W configurations failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn cmd_w_never_loops_across_randomized_browser_states() {
    let mut seed: u64 = 0x005E_EDC0_DE42;
    let mut next_u64 = || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    for trial in 0..1000 {
        let keep = next_u64() % 2 == 0;
        let after = AFTER_MODES[(next_u64() % 3) as usize];
        let layout = if next_u64() % 2 == 0 {
            TabLayout::Sidebar
        } else {
            TabLayout::Top
        };
        let strip_mode = match next_u64() % 3 {
            0 => TabStripMode::Classic,
            1 => TabStripMode::Simple,
            _ => TabStripMode::Genius,
        };
        let new_tab_opens = if next_u64() % 2 == 0 {
            "page"
        } else {
            "commandBar"
        };
        let share = next_u64() % 2 == 0;
        let two_windows = share && next_u64() % 3 == 0;

        let mut w = World::new();
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("keepTopAppsRunning", keep)
                .set("afterClosingTab", after)
                .set("tabLayout", layout)
                .set("tabStripMode", strip_mode)
                .set("newTabOpens", new_tab_opens)
                .set("shareTabsAcrossWindows", share)
                .set("closedTopAppTiles", true)
                .set("topAppFolders", true),
            from_sync: false,
        });
        let win = w.open();
        let initial = w.order(&win)[0].clone();
        let mut tiles = Vec::new();
        let mut rows = Vec::new();
        let mut gpins = Vec::new();
        let mut regs = Vec::new();

        let count = 2 + (next_u64() % 6) as usize;
        for i in 0..count {
            let blank = next_u64() % 6 == 0;
            let tab = if blank {
                w.act(Action::NewTab {
                    window: win.clone(),
                    tab: NewTab::default(),
                })
                .tab
                .unwrap()
            } else {
                let id = w.open_tab(&win, &format!("https://site-{trial}-{i}.example/"));
                set_loaded(&mut w, &id);
                id
            };
            if blank {
                regs.push(tab);
                continue;
            }
            match next_u64() % 4 {
                0 => {
                    w.act(Action::PinTabs {
                        tabs: vec![tab.clone()],
                        pin: Some(TabPin::TILE),
                    });
                    tiles.push(tab);
                }
                1 => {
                    w.act(Action::PinTabs {
                        tabs: vec![tab.clone()],
                        pin: Some(TabPin::Row),
                    });
                    rows.push(tab);
                }
                2 => gpins.push(tab),
                _ => {
                    if next_u64() % 4 == 0
                        && let Some(t) = Arc::make_mut(&mut w.state.tabs).get_mut(&tab)
                    {
                        Arc::make_mut(t).live_item = Some(LiveItem {
                            folder_id: "live-1".into(),
                            item_id: format!("item-{i}"),
                            completed: false,
                        });
                    }
                    regs.push(tab);
                }
            }
        }
        if next_u64() % 2 == 0 {
            w.close(&[&initial]);
        }
        if !gpins.is_empty() {
            let gid = w
                .act(Action::GroupTabs {
                    tabs: gpins.clone(),
                    name: "Bookmarks".into(),
                    pinned: true,
                })
                .group
                .unwrap();
            if next_u64() % 2 == 0
                && let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&gid)
            {
                Arc::make_mut(g).collapsed = true;
            }
        }
        if tiles.len() >= 2 && next_u64() % 3 == 0 {
            let folder = TabPin::Tile {
                folder: Some(TileFolder {
                    id: "tf-1".into(),
                    name: "Folder".into(),
                    renamed_at: None,
                }),
            };
            w.act(Action::PinTabs {
                tabs: vec![tiles[0].clone(), tiles[1].clone()],
                pin: Some(folder),
            });
        }
        if !tiles.is_empty() && !rows.is_empty() && next_u64() % 3 == 0 {
            let _ = w.try_act(Action::SplitTabs {
                tabs: vec![tiles[0].clone(), rows[0].clone()],
                orientation: Orientation::Horizontal,
            });
        } else if !tiles.is_empty() && !regs.is_empty() && next_u64() % 4 == 0 {
            let _ = w.try_act(Action::SplitTabs {
                tabs: vec![tiles[0].clone(), regs[0].clone()],
                orientation: Orientation::Horizontal,
            });
        }
        if two_windows {
            let win2 = w.open();
            let w2_pins: Vec<TabId> = w
                .order(&win2)
                .into_iter()
                .filter(|t| w.state.in_pinned_container(t.as_str()))
                .collect();
            for p in w2_pins {
                if next_u64() % 2 == 0 {
                    w.act(Action::ActivateTab { tab: p.clone() });
                    set_loaded(&mut w, &p);
                }
            }
        }

        let order = w.order(&win);
        for id in &order {
            let frozen = w
                .state
                .tabs
                .get(id)
                .is_some_and(|t| matches!(t.page.kind, PageKind::Frozen { .. }));
            if frozen {
                continue;
            }
            let pinned = w.state.in_pinned_container(id.as_str());
            match next_u64() % 5 {
                0 => set_page_kind(&mut w, std::slice::from_ref(id), PageKind::Idle, false),
                1 if pinned => {
                    set_page_kind(&mut w, std::slice::from_ref(id), PageKind::Asleep, false)
                }
                2 => set_page_kind(&mut w, std::slice::from_ref(id), PageKind::Asleep, true),
                _ => {}
            }
        }

        let start_candidates: Vec<TabId> = w
            .order(&win)
            .into_iter()
            .filter(|id| w.state.tabs.get(id).is_some_and(|t| !t.is_unloaded()))
            .collect();
        if !start_candidates.is_empty() {
            let pick = &start_candidates[(next_u64() as usize) % start_candidates.len()];
            if let Some(win_mut) = Arc::make_mut(&mut w.state.windows).get_mut(&win) {
                let win_mut = Arc::make_mut(win_mut);
                let profile = win_mut.profile_id.clone();
                win_mut.active_tab_ids.insert(profile, pick.clone());
            }
        }

        let label = format!(
            "trial={trial} keep={keep} after={after:?} layout={layout:?} strip={strip_mode:?} newTab={new_tab_opens} twoWin={two_windows}"
        );
        if let Err(err) = verify_cmd_w_terminates(&mut w, &win, &label) {
            panic!("{err}");
        }
    }
}

#[test]
fn cmd_w_with_cold_top_apps_and_bookmarked_folder_never_wakes_unloaded_bookmarks() {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("keepTopAppsRunning", true)
            .set("afterClosingTab", AfterClosingTab::PreviouslyActive)
            .set("shareTabsAcrossWindows", true)
            .set("closedTopAppTiles", true)
            .set("topAppFolders", true)
            .set("pinnedTabsReopenAtPinnedUrl", true),
        from_sync: false,
    });
    let win = w.open();
    let blank = w.order(&win)[0].clone();
    let tiles: Vec<TabId> = (0..5)
        .map(|i| w.open_tab(&win, &format!("https://app{i}.example/")))
        .collect();
    w.act(Action::PinTabs {
        tabs: tiles.clone(),
        pin: Some(TabPin::TILE),
    });
    let rows: Vec<TabId> = (0..2)
        .map(|i| w.open_tab(&win, &format!("https://row{i}.example/")))
        .collect();
    w.act(Action::PinTabs {
        tabs: rows.clone(),
        pin: Some(TabPin::Row),
    });
    let bookmarks: Vec<TabId> = (0..10)
        .map(|i| w.open_tab(&win, &format!("https://bookmark{i}.example/")))
        .collect();
    let gid = w
        .act(Action::GroupTabs {
            tabs: bookmarks.clone(),
            name: "Bookmarks".into(),
            pinned: true,
        })
        .group
        .unwrap();
    if let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&gid) {
        Arc::make_mut(g).collapsed = true;
    }
    set_page_kind(&mut w, &tiles, PageKind::Idle, false);
    set_page_kind(&mut w, &rows, PageKind::Asleep, false);
    set_page_kind(&mut w, &bookmarks[..1], PageKind::Idle, false);
    set_page_kind(&mut w, &bookmarks[1..], PageKind::Asleep, false);
    w.act(Action::ActivateTab { tab: blank });

    verify_cmd_w_terminates(&mut w, &win, "owner_profile_shape").unwrap();
}

#[test]
fn cmd_w_on_top_app_split_with_regular_tab_dissolves_split_and_keeps_top_app_running() {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("keepTopAppsRunning", true),
        from_sync: false,
    });
    let win = w.open();
    let blank = w.order(&win)[0].clone();
    let app = w.open_tab(&win, "https://app.example/");
    let regular = w.open_tab(&win, "https://page.example/");
    w.act(Action::PinTabs {
        tabs: vec![app.clone()],
        pin: Some(TabPin::TILE),
    });
    set_loaded(&mut w, &app);
    set_loaded(&mut w, &regular);
    w.close(&[&blank]);
    w.act(Action::SplitTabs {
        tabs: vec![app.clone(), regular.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab { tab: app.clone() });
    w.act(Action::CloseTabs {
        tabs: vec![app.clone()],
        last_closes_window: true,
    });
    assert_eq!(w.state.tabs[&app].page.kind, PageKind::Loaded);
    assert!(w.state.splits.is_empty());
    assert_eq!(w.active(&win), regular);
    check_invariants(&w.state);
}

#[test]
fn cmd_w_on_top_app_split_prefers_surviving_split_partner_over_more_recent_regular_tab() {
    for keep in [true, false] {
        for after in AFTER_MODES {
            let mut w = World::new();
            w.act(Action::UpdateSettings {
                patch: SettingsPatch::new()
                    .set("keepTopAppsRunning", keep)
                    .set("afterClosingTab", after),
                from_sync: false,
            });
            let win = w.open();
            let blank = w.order(&win)[0].clone();
            let app = w.open_tab(&win, "https://app.example/");
            let other_app = w.open_tab(&win, "https://app2.example/");
            let partner = w.open_tab(&win, "https://partner.example/");
            let recent = w.open_tab(&win, "https://recent.example/");
            w.act(Action::PinTabs {
                tabs: vec![app.clone(), other_app.clone()],
                pin: Some(TabPin::TILE),
            });
            for id in [&app, &other_app, &partner, &recent] {
                set_loaded(&mut w, id);
            }
            w.close(&[&blank]);
            w.act(Action::SplitTabs {
                tabs: vec![app.clone(), partner.clone()],
                orientation: Orientation::Horizontal,
            });
            w.act(Action::ActivateTab {
                tab: partner.clone(),
            });
            w.act(Action::ActivateTab {
                tab: recent.clone(),
            });
            w.act(Action::ActivateTab { tab: app.clone() });
            w.act(Action::CloseTabs {
                tabs: vec![app.clone()],
                last_closes_window: true,
            });
            assert_eq!(
                w.active(&win),
                partner,
                "keep={keep} after={after:?}: split partner must be selected over more recent outside tab"
            );
            assert!(w.state.splits.is_empty());
            check_invariants(&w.state);
        }
    }
}

#[test]
fn cmd_w_with_command_bar_hidden_blank_card_never_wakes_unloaded_pin() {
    for after in AFTER_MODES {
        let mut w = World::new();
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("newTabOpens", "commandBar")
                .set("afterClosingTab", after),
            from_sync: false,
        });
        let win = w.open();
        let blank = w.order(&win)[0].clone();
        let row = w.open_tab(&win, "https://row.example/");
        let page = w.open_tab(&win, "https://page.example/");
        w.act(Action::PinTabs {
            tabs: vec![row.clone()],
            pin: Some(TabPin::Row),
        });
        set_loaded(&mut w, &page);
        set_page_kind(&mut w, std::slice::from_ref(&row), PageKind::Asleep, false);
        w.act(Action::ActivateTab { tab: page.clone() });
        assert!(w.state.tabs.contains_key(&blank));
        assert!(
            w.state.leaves_empty_window(&page),
            "after={after:?}: closing the only real page beside a hidden blank card and unloaded pin leaves an empty window"
        );
        verify_cmd_w_terminates(&mut w, &win, &format!("commandBar_hidden_blank_{after:?}"))
            .unwrap();
    }
}

#[test]
fn cmd_w_directional_close_on_pinned_rows_picks_adjacent_row_and_skips_collapsed_group() {
    for (after, expected_above) in [
        (AfterClosingTab::TabAbove, true),
        (AfterClosingTab::TabBelow, false),
    ] {
        let mut w = World::new();
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("afterClosingTab", after),
            from_sync: false,
        });
        let win = w.open();
        let blank = w.order(&win)[0].clone();
        let r1 = w.open_tab(&win, "https://r1.example/");
        let r2 = w.open_tab(&win, "https://r2.example/");
        let r3 = w.open_tab(&win, "https://r3.example/");
        let g1 = w.open_tab(&win, "https://g1.example/");
        let g2 = w.open_tab(&win, "https://g2.example/");
        w.act(Action::PinTabs {
            tabs: vec![r1.clone(), r2.clone(), r3.clone()],
            pin: Some(TabPin::Row),
        });
        let gid = w
            .act(Action::GroupTabs {
                tabs: vec![g1.clone(), g2.clone()],
                name: "Bookmarks".into(),
                pinned: true,
            })
            .group
            .unwrap();
        if let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&gid) {
            Arc::make_mut(g).collapsed = true;
        }
        for id in [&r1, &r2, &r3, &g1, &g2] {
            set_loaded(&mut w, id);
        }
        w.close(&[&blank]);
        if expected_above {
            w.act(Action::ActivateTab { tab: r1.clone() });
            w.act(Action::ActivateTab { tab: r3.clone() });
        } else {
            w.act(Action::ActivateTab { tab: r3.clone() });
            w.act(Action::ActivateTab { tab: r1.clone() });
        }
        w.act(Action::ActivateTab { tab: r2.clone() });
        w.act(Action::CloseTabs {
            tabs: vec![r2.clone()],
            last_closes_window: false,
        });
        let expected = if expected_above {
            r1.clone()
        } else {
            r3.clone()
        };
        assert_eq!(
            w.active(&win),
            expected,
            "after={after:?}: directional close on pinned rows selects adjacent row over more recent opposite row"
        );
        check_invariants(&w.state);
    }

    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("afterClosingTab", AfterClosingTab::TabBelow),
        from_sync: false,
    });
    let win = w.open();
    let blank = w.order(&win)[0].clone();
    let top = w.open_tab(&win, "https://top.example/");
    let hidden = w.open_tab(&win, "https://hidden.example/");
    let bottom = w.open_tab(&win, "https://bottom.example/");
    w.act(Action::PinTabs {
        tabs: vec![top.clone()],
        pin: Some(TabPin::Row),
    });
    let gid = w
        .act(Action::GroupTabs {
            tabs: vec![hidden.clone()],
            name: "Hidden".into(),
            pinned: true,
        })
        .group
        .unwrap();
    if let Some(g) = Arc::make_mut(&mut w.state.groups).get_mut(&gid) {
        Arc::make_mut(g).collapsed = true;
    }
    w.act(Action::PinTabs {
        tabs: vec![bottom.clone()],
        pin: Some(TabPin::Row),
    });
    for id in [&top, &hidden, &bottom] {
        set_loaded(&mut w, id);
    }
    w.close(&[&blank]);
    w.act(Action::ActivateTab { tab: top.clone() });
    w.act(Action::CloseTabs {
        tabs: vec![top.clone()],
        last_closes_window: false,
    });
    assert_eq!(
        w.active(&win),
        bottom,
        "directional close skips pinned tabs hidden inside collapsed groups"
    );
    check_invariants(&w.state);
}

#[test]
fn leaves_empty_window_matches_reducer_for_cold_top_app() {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("keepTopAppsRunning", true),
        from_sync: false,
    });
    let win = w.open();
    let blank = w.order(&win)[0].clone();
    let app = w.open_tab(&win, "https://app.example/");
    let page = w.open_tab(&win, "https://page.example/");
    w.act(Action::PinTabs {
        tabs: vec![app.clone()],
        pin: Some(TabPin::TILE),
    });
    set_loaded(&mut w, &page);
    set_page_kind(&mut w, std::slice::from_ref(&app), PageKind::Idle, false);
    w.close(&[&blank]);
    w.act(Action::ActivateTab { tab: page.clone() });
    assert!(w.state.leaves_empty_window(&page));
    let leaves = w.state.leaves_empty_window(&page);
    w.act(Action::CloseTabs {
        tabs: vec![page.clone()],
        last_closes_window: !leaves,
    });
    assert!(w.state.windows.contains_key(&win));
    let new_tab = w.active(&win);
    assert!(w.state.is_empty_card_tab(&w.state.tabs[&new_tab]));
    assert_eq!(w.state.tabs[&app].page.kind, PageKind::Idle);
    assert!(!w.state.leaves_empty_window(&new_tab));
    w.act(Action::CloseTabs {
        tabs: vec![new_tab],
        last_closes_window: true,
    });
    assert!(!w.state.windows.contains_key(&win));
    check_invariants(&w.state);
}

#[test]
fn cmd_w_on_top_app_split_with_asleep_regular_partner_selects_awake_regular_tab() {
    for keep in [true, false] {
        let mut w = World::new();
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("keepTopAppsRunning", keep),
            from_sync: false,
        });
        let win = w.open();
        let blank = w.order(&win)[0].clone();
        let app = w.open_tab(&win, "https://app.example/");
        let asleep_partner = w.open_tab(&win, "https://partner.example/");
        let awake = w.open_tab(&win, "https://awake.example/");
        w.act(Action::PinTabs {
            tabs: vec![app.clone()],
            pin: Some(TabPin::TILE),
        });
        for id in [&app, &asleep_partner, &awake] {
            set_loaded(&mut w, id);
        }
        w.close(&[&blank]);
        w.act(Action::SplitTabs {
            tabs: vec![app.clone(), asleep_partner.clone()],
            orientation: Orientation::Horizontal,
        });
        w.act(Action::ActivateTab { tab: awake.clone() });
        w.act(Action::ActivateTab {
            tab: asleep_partner.clone(),
        });
        w.act(Action::ActivateTab { tab: app.clone() });
        set_page_kind(
            &mut w,
            std::slice::from_ref(&asleep_partner),
            PageKind::Asleep,
            true,
        );
        w.act(Action::CloseTabs {
            tabs: vec![app.clone()],
            last_closes_window: true,
        });
        assert_eq!(
            w.active(&win),
            awake,
            "keep={keep}: closing a Top App split with an asleep regular partner selects an awake regular tab instead of waking the partner"
        );
        assert_eq!(w.state.tabs[&asleep_partner].page.kind, PageKind::Asleep);
        assert!(w.state.splits.is_empty());
        check_invariants(&w.state);
    }
}

#[test]
fn cmd_w_in_split_prefers_loaded_pane_over_more_recent_discarded_pane() {
    let mut w = World::new();
    let win = w.open();
    let blank = w.order(&win)[0].clone();
    let a = w.open_tab(&win, "https://a.example/");
    let discarded = w.open_tab(&win, "https://discarded.example/");
    let loaded = w.open_tab(&win, "https://loaded.example/");
    for id in [&a, &discarded, &loaded] {
        set_loaded(&mut w, id);
    }
    w.close(&[&blank]);
    w.act(Action::SplitTabs {
        tabs: vec![a.clone(), discarded.clone(), loaded.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab {
        tab: loaded.clone(),
    });
    w.act(Action::ActivateTab {
        tab: discarded.clone(),
    });
    w.act(Action::ActivateTab { tab: a.clone() });
    set_page_kind(
        &mut w,
        std::slice::from_ref(&discarded),
        PageKind::Asleep,
        true,
    );
    w.act(Action::CloseTabs {
        tabs: vec![a],
        last_closes_window: false,
    });
    assert_eq!(
        w.active(&win),
        loaded,
        "awake split survivor beats a more recently used discarded split survivor"
    );
    assert_eq!(w.state.tabs[&discarded].page.kind, PageKind::Asleep);
    check_invariants(&w.state);
}

#[test]
fn cmd_w_directional_pinned_close_prefers_awake_row_over_closer_discarded_row() {
    for b_discarded in [true, false] {
        let mut w = World::new();
        w.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("afterClosingTab", AfterClosingTab::TabBelow),
            from_sync: false,
        });
        let win = w.open();
        let blank = w.order(&win)[0].clone();
        let a = w.open_tab(&win, "https://a.example/");
        let b = w.open_tab(&win, "https://b.example/");
        let c = w.open_tab(&win, "https://c.example/");
        w.act(Action::PinTabs {
            tabs: vec![a.clone(), b.clone(), c.clone()],
            pin: Some(TabPin::Row),
        });
        for id in [&a, &b, &c] {
            set_loaded(&mut w, id);
        }
        w.close(&[&blank]);
        w.act(Action::ActivateTab { tab: a.clone() });
        if b_discarded {
            set_page_kind(&mut w, std::slice::from_ref(&b), PageKind::Asleep, true);
        }
        w.act(Action::CloseTabs {
            tabs: vec![a],
            last_closes_window: false,
        });
        let expected = if b_discarded { c.clone() } else { b.clone() };
        assert_eq!(
            w.active(&win),
            expected,
            "b_discarded={b_discarded}: awake directional match beats closer discarded row while loaded B still wins"
        );
        check_invariants(&w.state);
    }
}
