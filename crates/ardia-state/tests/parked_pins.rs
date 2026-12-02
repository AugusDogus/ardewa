mod common;

use ardia_state::actions::{Action, PageUpdate};
use ardia_state::model::{Orientation, TabPin};
use ardia_state::{TabId, WindowId};
use common::{World, check_invariants};

fn folder(w: &mut World, tabs: &[&TabId], name: &str) -> ardia_state::GroupId {
    let group = w
        .act(Action::GroupTabs {
            tabs: tabs.iter().map(|t| (*t).clone()).collect(),
            name: name.into(),
            pinned: true,
        })
        .group
        .expect("a group");
    assert!(w.state.groups[&group].pinned);
    group
}

fn hosts(w: &World, tabs: &[TabId]) -> Vec<String> {
    tabs.iter()
        .map(|t| {
            let url = &w.state.tabs[t].url;
            url.trim_start_matches("https://")
                .trim_end_matches('/')
                .to_owned()
        })
        .collect()
}

fn group_named(
    w: &World,
    win: &WindowId,
    name: &str,
) -> std::sync::Arc<ardia_state::groups::TabGroup> {
    w.state
        .groups
        .values()
        .find(|g| g.window_id == *win && g.name == name)
        .cloned()
        .unwrap_or_else(|| panic!("no group {name}"))
}

fn commit(w: &mut World, tab: &TabId, url: &str, title: &str) {
    w.act(Action::UpdatePage {
        tab: tab.clone(),
        update: PageUpdate {
            url: Some(url.into()),
            title: Some(title.into()),
            loading: Some(false),
            ..PageUpdate::default()
        },
    });
}

#[test]
fn a_pinned_folder_alone_is_parked_with_the_last_window_and_comes_back() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "https://a.com/");
    let b = w.open_tab(&win, "https://b.com/");
    folder(&mut w, &[&a, &b], "Work");
    w.act(Action::CloseWindow {
        window: win.clone(),
    });
    let profile = w.default_profile();
    let park = &w.state.persisted.parked_pins[&profile];
    assert_eq!(park.groups.len(), 1, "the folder is parked");
    assert_eq!(park.tabs.len(), 2);
    let next = w.open();
    let work = group_named(&w, &next, "Work");
    assert!(work.pinned);
    assert_eq!(hosts(&w, &work.tab_ids), ["a.com", "b.com"]);
    assert!(w.state.persisted.parked_pins.is_empty());
    check_invariants(&w.state);
}

#[test]
fn a_parked_pin_comes_back_at_its_home_not_where_it_wandered() {
    let mut w = World::new();
    let win = w.open();
    let pin = w.open_tab(&win, "https://home.com/");
    commit(&mut w, &pin, "https://home.com/", "Home Page");
    w.act(Action::SetPin {
        tab: pin.clone(),
        pin: Some(TabPin::Row),
    });
    w.act(Action::RecordVisit {
        profile: w.default_profile(),
        url: "https://home.com/".into(),
        title: "Home Page".into(),
        favicon: None,
    });
    commit(&mut w, &pin, "https://home.com/away", "Away");
    w.act(Action::CloseWindow {
        window: win.clone(),
    });
    let profile = w.default_profile();
    let parked = &w.state.persisted.parked_pins[&profile].tabs[0];
    assert_eq!(parked.snapshot.url, "https://home.com/");
    assert_eq!(parked.snapshot.title, "Home Page");
    assert_eq!(
        parked.restore_from, None,
        "the page it was on isn't restored"
    );
    let next = w.open();
    let back = w
        .order(&next)
        .into_iter()
        .find(|t| w.state.tabs[t].is_pinned())
        .unwrap();
    assert_eq!(w.state.tabs[&back].url, "https://home.com/");
    check_invariants(&w.state);
}

#[test]
fn a_pinned_split_is_parked_with_its_window_and_comes_back_a_split() {
    let mut w = World::new();
    let win = w.open();
    let _a = w.open_tab(&win, "https://a.com/");
    let b = w.open_tab(&win, "https://b.com/");
    let c = w.open_tab(&win, "https://c.com/");
    w.act(Action::SplitTabs {
        tabs: vec![b.clone(), c.clone()],
        orientation: Orientation::Vertical,
    });
    for t in [&b, &c] {
        if !w.state.tabs[t].is_pinned() {
            w.act(Action::SetPin {
                tab: t.clone(),
                pin: Some(TabPin::Row),
            });
        }
    }
    assert!(w.state.split_of(b.as_str()).is_some());
    w.act(Action::CloseWindow {
        window: win.clone(),
    });
    let profile = w.default_profile();
    let park = &w.state.persisted.parked_pins[&profile];
    assert_eq!(park.splits.as_ref().map(Vec::len), Some(1));
    let next = w.open();
    let split = w
        .state
        .splits
        .values()
        .find(|s| s.window_id == next)
        .expect("the split came back");
    assert_eq!(split.orientation, Orientation::Vertical);
    let panes = split.tab_ids();
    assert_eq!(hosts(&w, &panes), ["b.com", "c.com"]);
    let order = w.order(&next);
    let at = |t: &TabId| order.iter().position(|x| x == t).unwrap();
    assert_eq!(
        at(&panes[0]).abs_diff(at(&panes[1])),
        1,
        "its panes sit together"
    );
    check_invariants(&w.state);
}

#[test]
fn closing_the_last_window_parks_the_pinned_tree_and_the_next_window_takes_it_back_nested() {
    let mut w = World::new();
    let win = w.open();
    let o1 = w.open_tab(&win, "https://o1.com/");
    let i1 = w.open_tab(&win, "https://i1.com/");
    let i2 = w.open_tab(&win, "https://i2.com/");
    let o2 = w.open_tab(&win, "https://o2.com/");
    let outer = folder(&mut w, &[&o1, &i1, &i2, &o2], "Outer");
    let inner = folder(&mut w, &[&i1, &i2], "Inner");
    w.act(Action::MoveGroup {
        group: inner.clone(),
        before: Some(o2.clone()),
        pinned: true,
        parent: Some(outer.clone()),
    });
    assert_eq!(w.state.groups[&inner].parent_id.as_ref(), Some(&outer));
    w.act(Action::CloseWindow {
        window: win.clone(),
    });
    let profile = w.default_profile();
    let park = &w.state.persisted.parked_pins[&profile];
    let by_name = |n: &str| park.groups.iter().find(|g| g.name == n).unwrap();
    assert_eq!(
        by_name("Inner").parent_id.as_deref(),
        Some(by_name("Outer").id.as_str())
    );
    assert_eq!(by_name("Outer").parent_id, None);
    let next = w.open();
    let outer = group_named(&w, &next, "Outer");
    let inner = group_named(&w, &next, "Inner");
    assert_eq!(inner.parent_id.as_ref(), Some(&outer.id));
    assert_eq!(hosts(&w, &inner.tab_ids), ["i1.com", "i2.com"]);
    assert_eq!(
        hosts(&w, &outer.tab_ids),
        ["o1.com", "i1.com", "i2.com", "o2.com"]
    );
    assert!(w.state.persisted.parked_pins.is_empty(), "the park empties");
    check_invariants(&w.state);
}

#[test]
fn a_parked_split_naming_one_pin_twice_does_not_come_back() {
    let mut w = World::new();
    let profile = w.default_profile();
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "p1", "url": "https://a.com/", "profileId": profile.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "p2", "url": "https://b.com/", "profileId": profile.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": [],
        "splits": [{"orientation": "horizontal", "slots": [{"size": 0.5, "tabId": "p1"}, {"size": 0.5, "tabId": "p1"}]}]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(profile, park);
    let next = w.open();
    assert!(
        w.state.splits.values().all(|s| s.window_id != next),
        "a split needs distinct panes"
    );
    check_invariants(&w.state);
}

#[test]
fn switch_profile_adopts_parked_pins_even_when_an_unpinned_tab_exists() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let loose = w
        .act(Action::NewTab {
            window: win.clone(),
            tab: ardia_state::actions::NewTab {
                url: Some("https://loose.work/".into()),
                profile: Some(work.clone()),
                background: true,
                ..Default::default()
            },
        })
        .tab
        .expect("unpinned work tab");
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "tile1", "url": "https://mail.work/", "pinnedUrl": "https://mail.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null},
            {"id": "row1", "url": "https://docs.work/", "pinnedUrl": "https://docs.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "g1t1", "url": "https://in-folder.work/", "pinnedUrl": "https://in-folder.work/", "profileId": work.as_str(), "pin": null, "groupId": "grp1"}
        ],
        "groups": [
            {"id": "grp1", "name": "Projects", "icon": null, "color": "blue", "collapsed": false, "parentId": null}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });

    assert!(
        !w.state.persisted.parked_pins.contains_key(&work),
        "switching to work must drain parked_pins even when an unpinned tab already exists"
    );
    let work_tabs: Vec<_> = w.state.windows[&win]
        .tab_ids
        .iter()
        .map(|id| &w.state.tabs[id])
        .filter(|t| t.profile_id == work)
        .collect();
    assert!(work_tabs.iter().any(|t| t.id == loose && t.pin.is_none()));
    assert!(
        work_tabs
            .iter()
            .any(|t| t.pin == Some(TabPin::TILE) && t.url == "https://mail.work/"),
        "parked top app tile must be adopted"
    );
    assert!(
        work_tabs
            .iter()
            .any(|t| t.pin == Some(TabPin::Row) && t.url == "https://docs.work/"),
        "parked pinned row must be adopted"
    );
    let grp = group_named(&w, &win, "Projects");
    assert!(grp.pinned);
    assert_eq!(hosts(&w, &grp.tab_ids), ["in-folder.work"]);
    check_invariants(&w.state);
}

#[test]
fn closing_window_with_pins_then_opening_unpinned_tab_in_other_window_recovers_on_switch() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win_a = w.open();
    let win_b = w
        .act(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(work.clone()),
            url: Some("https://app.work/".into()),
            frame: None,
        })
        .window
        .expect("win_b");
    let pin = w.state.windows[&win_b].tab_ids[0].clone();
    w.act(Action::SetPin {
        tab: pin,
        pin: Some(TabPin::TILE),
    });
    w.act(Action::CloseWindow { window: win_b });
    assert!(
        w.state.persisted.parked_pins.contains_key(&work),
        "closing win_b parks work's pins when win_a has no work tabs"
    );
    w.act(Action::NewTab {
        window: win_a.clone(),
        tab: ardia_state::actions::NewTab {
            url: Some("https://loose.work/".into()),
            profile: Some(work.clone()),
            background: true,
            ..Default::default()
        },
    });
    assert!(
        w.state.persisted.parked_pins.contains_key(&work),
        "opening a background unpinned work tab leaves work's pins parked"
    );

    w.act(Action::SwitchProfile {
        window: win_a.clone(),
        profile: work.clone(),
    });
    assert!(
        !w.state.persisted.parked_pins.contains_key(&work),
        "switching to work in win_a adopts the parked pins even with the unpinned work tab"
    );
    assert!(
        w.state.windows[&win_a].tab_ids.iter().any(|id| {
            let t = &w.state.tabs[id];
            t.profile_id == work && t.pin == Some(TabPin::TILE) && t.url == "https://app.work/"
        }),
        "the top app tile is materialized in win_a"
    );
    check_invariants(&w.state);
}

#[test]
fn move_tabs_to_profile_adopts_parked_pins_even_when_unpinned_tab_exists() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let moving = w.open_tab(&win, "https://moving.example/");
    w.act(Action::NewTab {
        window: win.clone(),
        tab: ardia_state::actions::NewTab {
            url: Some("https://existing-loose.work/".into()),
            profile: Some(work.clone()),
            background: true,
            ..Default::default()
        },
    });
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "row1", "url": "https://pinned.work/", "pinnedUrl": "https://pinned.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::MoveTabsToProfile {
        tabs: vec![moving],
        profile: work.clone(),
        before: None,
        background: false,
    });
    assert!(
        !w.state.persisted.parked_pins.contains_key(&work),
        "moving a tab into work adopts parked pins even when an unpinned work tab existed"
    );
    assert!(w.state.windows[&win].tab_ids.iter().any(|id| {
        let t = &w.state.tabs[id];
        t.profile_id == work && t.pin == Some(TabPin::Row) && t.url == "https://pinned.work/"
    }));
    check_invariants(&w.state);
}

#[test]
fn hydrate_adopts_parked_pins_for_an_active_window_profile_with_only_an_unpinned_tab() {
    let doc = serde_json::json!({
        "version": 11,
        "profiles": {
            "default": {"id": "default", "name": "Personal", "color": "plum", "icon": null, "createdAt": 0},
            "work": {"id": "work", "name": "Work", "color": "blue", "icon": null, "createdAt": 1}
        },
        "profileOrder": ["default", "work"],
        "settings": {},
        "settingsMeta": {"chosen": [], "inferred": []},
        "windows": [{
            "id": "w1",
            "kind": "main",
            "profileId": "work",
            "tabIds": ["t1"],
            "activeTabIds": {"work": "t1"},
            "frame": [0, 0, 800, 600],
            "createdAt": 1
        }],
        "windowOrder": ["w1"],
        "focusedWindowId": "w1",
        "lastProfileId": "work",
        "tabs": [{
            "id": "t1",
            "windowId": "w1",
            "profileId": "work",
            "url": "https://loose.work/",
            "title": "Loose",
            "page": {"kind": "idle"},
            "createdAt": 1,
            "lastActiveAt": 2
        }],
        "groups": [],
        "splits": [],
        "closedTabs": [],
        "closedWindows": [],
        "closedGroups": [],
        "deletedGroups": [],
        "cleanedTabs": [],
        "parkedPins": {
            "work": {
                "tabs": [
                    {"id": "p1", "url": "https://mail.work/", "pinnedUrl": "https://mail.work/", "profileId": "work", "pin": {"as": "tile"}, "groupId": null}
                ],
                "groups": []
            }
        },
        "pinChoices": {},
        "pinSync": {},
        "topAppsMerged": "",
        "orphanedProfileData": []
    });
    let (data, dropped) = ardia_state::persistence::session::session_from_doc(
        doc.as_object().unwrap().clone(),
        ardia_state::persistence::session::LoadOptions::default(),
    );
    assert_eq!(dropped, 0);
    let (state, discarded) = ardia_state::BrowserState::hydrate(data, 1_795_000_000_000);
    assert_eq!(discarded, 0);
    let work = ardia_state::ProfileId::new("work");
    assert!(
        !state.persisted.parked_pins.contains_key(&work),
        "loading a session already showing work must adopt stranded parked_pins"
    );
    assert!(
        state.windows[&WindowId::new("w1")]
            .tab_ids
            .iter()
            .any(|id| {
                let t = &state.tabs[id];
                t.profile_id == work && t.pin == Some(TabPin::TILE) && t.url == "https://mail.work/"
            })
    );
    check_invariants(&state);
}

#[test]
fn adopt_parked_pins_skips_pin_keys_already_held_in_the_window() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let existing = w
        .act(Action::NewTab {
            window: win.clone(),
            tab: ardia_state::actions::NewTab {
                url: Some("https://mail.work/".into()),
                profile: Some(work.clone()),
                background: true,
                pin: Some(TabPin::TILE),
                ..Default::default()
            },
        })
        .tab
        .expect("existing tile");
    let existing_key = w.state.tabs[&existing].pin_key().to_owned();
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": existing_key, "url": "https://mail.work/", "pinnedUrl": "https://mail.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null},
            {"id": "other-pin", "url": "https://cal.work/", "pinnedUrl": "https://cal.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    assert!(!w.state.persisted.parked_pins.contains_key(&work));
    let mut tiles: Vec<_> = w.state.windows[&win]
        .tab_ids
        .iter()
        .map(|id| &w.state.tabs[id])
        .filter(|t| t.profile_id == work && t.pin == Some(TabPin::TILE))
        .map(|t| t.url.as_str())
        .collect();
    tiles.sort();
    assert_eq!(tiles, ["https://cal.work/", "https://mail.work/"]);
    check_invariants(&w.state);
}

#[test]
fn activating_an_unpinned_tab_in_another_profile_adopts_its_parked_pins() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let loose = w
        .act(Action::NewTab {
            window: win.clone(),
            tab: ardia_state::actions::NewTab {
                url: Some("https://loose.work/".into()),
                profile: Some(work.clone()),
                background: true,
                ..Default::default()
            },
        })
        .tab
        .expect("unpinned work tab");
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "tile1", "url": "https://mail.work/", "pinnedUrl": "https://mail.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::ActivateTab { tab: loose });
    assert!(!w.state.persisted.parked_pins.contains_key(&work));
    assert!(w.state.windows[&win].tab_ids.iter().any(|id| {
        let t = &w.state.tabs[id];
        t.profile_id == work && t.pin == Some(TabPin::TILE) && t.url == "https://mail.work/"
    }));
    check_invariants(&w.state);
}

#[test]
fn adopting_into_a_partly_populated_nested_folder_preserves_parent_and_split() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let held_member = w
        .act(Action::NewTab {
            window: win.clone(),
            tab: ardia_state::actions::NewTab {
                url: Some("https://a.work/".into()),
                profile: Some(work.clone()),
                background: true,
                ..Default::default()
            },
        })
        .tab
        .expect("held member");
    let child_group = w
        .act(Action::GroupTabs {
            tabs: vec![held_member.clone()],
            name: "Child".into(),
            pinned: true,
        })
        .group
        .expect("child group");
    let child_key = w.state.groups[&child_group].pin_key().to_owned();
    let member_key = w.state.tabs[&held_member].pin_key().to_owned();
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": member_key, "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": child_key},
            {"id": "partner", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": null, "groupId": child_key}
        ],
        "groups": [
            {"id": "parent-grp", "name": "Parent", "icon": null, "color": "blue", "collapsed": false, "parentId": null},
            {"id": child_key, "name": "Child", "icon": null, "color": "green", "collapsed": false, "parentId": "parent-grp"}
        ],
        "splits": [
            {"orientation": "vertical", "slots": [{"size": 0.5, "tabId": member_key}, {"size": 0.5, "tabId": "partner"}]}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    assert!(!w.state.persisted.parked_pins.contains_key(&work));
    let parent = group_named(&w, &win, "Parent");
    let child = group_named(&w, &win, "Child");
    assert_eq!(child.parent_id.as_ref(), Some(&parent.id));
    assert_eq!(hosts(&w, &child.tab_ids), ["a.work", "b.work"]);
    assert_eq!(hosts(&w, &parent.tab_ids), ["a.work", "b.work"]);
    let split = w
        .state
        .splits
        .values()
        .find(|s| s.window_id == win)
        .expect("split referencing the held member is restored");
    assert_eq!(hosts(&w, &split.tab_ids()), ["a.work", "b.work"]);
    check_invariants(&w.state);
}

#[test]
fn park_pins_merges_with_existing_parked_pins_instead_of_clobbering_them() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w
        .act(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(work.clone()),
            url: Some("https://live.work/".into()),
            frame: None,
        })
        .window
        .expect("work window");
    let live_pin = w.state.windows[&win].tab_ids[0].clone();
    w.act(Action::SetPin {
        tab: live_pin,
        pin: Some(TabPin::TILE),
    });
    let stranded: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "stranded-pin", "url": "https://stranded.work/", "pinnedUrl": "https://stranded.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), stranded);

    w.act(Action::CloseWindow { window: win });
    let parked = &w.state.persisted.parked_pins[&work];
    let urls: Vec<&str> = parked
        .tabs
        .iter()
        .map(|t| t.snapshot.url.as_str())
        .collect();
    assert!(urls.contains(&"https://live.work/"), "{urls:?}");
    assert!(urls.contains(&"https://stranded.work/"), "{urls:?}");
    check_invariants(&w.state);
}

#[test]
fn closed_for_launch_with_two_windows_holding_distinct_pins_keeps_both() {
    let doc = serde_json::json!({
        "version": 11,
        "profiles": {
            "default": {"id": "default", "name": "Personal", "color": "plum", "icon": null, "createdAt": 0}
        },
        "profileOrder": ["default"],
        "settings": {"restoreSession": false},
        "settingsMeta": {"chosen": ["restoreSession"], "inferred": []},
        "windows": [
            {"id": "w1", "kind": "main", "profileId": "default", "tabIds": ["t1"], "activeTabIds": {"default": "t1"}, "frame": [0, 0, 800, 600], "createdAt": 1},
            {"id": "w2", "kind": "main", "profileId": "default", "tabIds": ["t2"], "activeTabIds": {"default": "t2"}, "frame": [0, 0, 800, 600], "createdAt": 2}
        ],
        "windowOrder": ["w1", "w2"],
        "focusedWindowId": "w1",
        "lastProfileId": "default",
        "tabs": [
            {"id": "t1", "windowId": "w1", "profileId": "default", "url": "https://one.example/", "title": "One", "pin": {"as": "tile"}, "pinnedUrl": "https://one.example/", "page": {"kind": "idle"}, "createdAt": 1, "lastActiveAt": 2},
            {"id": "t2", "windowId": "w2", "profileId": "default", "url": "https://two.example/", "title": "Two", "pin": {"as": "row"}, "pinnedUrl": "https://two.example/", "page": {"kind": "idle"}, "createdAt": 1, "lastActiveAt": 2}
        ],
        "groups": [],
        "splits": [],
        "closedTabs": [],
        "closedWindows": [],
        "closedGroups": [],
        "deletedGroups": [],
        "cleanedTabs": [],
        "parkedPins": {},
        "pinChoices": {},
        "pinSync": {},
        "topAppsMerged": "",
        "orphanedProfileData": []
    });
    let (data, dropped) = ardia_state::persistence::session::session_from_doc(
        doc.as_object().unwrap().clone(),
        ardia_state::persistence::session::LoadOptions::default(),
    );
    assert_eq!(dropped, 0);
    let (state, discarded) = ardia_state::BrowserState::hydrate(data, 1_795_000_000_000);
    assert_eq!(discarded, 0);
    let parked = &state.persisted.parked_pins[&ardia_state::ProfileId::new("default")];
    let urls: Vec<&str> = parked
        .tabs
        .iter()
        .map(|t| t.snapshot.url.as_str())
        .collect();
    assert!(urls.contains(&"https://one.example/"), "{urls:?}");
    assert!(urls.contains(&"https://two.example/"), "{urls:?}");
    check_invariants(&state);
}

#[test]
fn adopt_parked_pins_preserves_folder_order_when_held_member_comes_last() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let held = w.open_tab(&win, "https://b.work/");
    let group_id = folder(&mut w, &[&held], "Folder");
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&held)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("tab-b".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_id)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("folder-1".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "tab-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": "folder-1"},
            {"id": "tab-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": null, "groupId": "folder-1"}
        ],
        "groups": [
            {"id": "folder-1", "name": "Folder", "icon": null, "color": null, "collapsed": false}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    let folder = &w.state.groups[&group_id];
    let folder_urls: Vec<&str> = folder
        .tab_ids
        .iter()
        .map(|id| w.state.tabs[id].url.as_str())
        .collect();
    assert_eq!(folder_urls, vec!["https://a.work/", "https://b.work/"]);
    let window_folder_urls: Vec<&str> = w.state.windows[&win]
        .tab_ids
        .iter()
        .filter(|id| folder.tab_ids.contains(id))
        .map(|id| w.state.tabs[id].url.as_str())
        .collect();
    assert_eq!(
        window_folder_urls,
        vec!["https://a.work/", "https://b.work/"]
    );
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_updates_parked_root_parent_without_cycle() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_a = w.open_tab(&win, "https://a.work/");
    let tab_b = w.open_tab(&win, "https://b.work/");
    let group_a = folder(&mut w, &[&tab_a], "A");
    let group_b = folder(&mut w, &[&tab_b], "B");
    w.act(Action::MoveGroup {
        group: group_b.clone(),
        before: None,
        pinned: true,
        parent: Some(group_a.clone()),
    });
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("tab-a".into());
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_b)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("tab-b".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("ga".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_b)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("gb".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "tab-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": null, "groupId": "gb"},
            {"id": "tab-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": "ga"}
        ],
        "groups": [
            {"id": "gb", "name": "B", "icon": null, "color": null, "collapsed": false, "parentId": null},
            {"id": "ga", "name": "A", "icon": null, "color": null, "collapsed": false, "parentId": "gb"}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    assert!(w.state.groups.contains_key(&group_a), "group A survives");
    assert!(w.state.groups.contains_key(&group_b), "group B survives");
    assert_eq!(w.state.groups[&group_b].parent_id, None);
    assert_eq!(w.state.groups[&group_a].parent_id, Some(group_b));
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_reuses_held_pin_moved_between_folders_without_duplicating() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_a = w.open_tab(&win, "https://a.work/");
    let tab_keep = w.open_tab(&win, "https://keep.work/");
    let live_folder = folder(&mut w, &[&tab_a, &tab_keep], "LiveOnly");
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-a".into());
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_keep)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-keep".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "pin-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": "parked-folder"},
            {"id": "pin-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": null, "groupId": "parked-folder"}
        ],
        "groups": [
            {"id": "parked-folder", "name": "Target", "icon": null, "color": null, "collapsed": false}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    let matching_a: Vec<&TabId> = w.state.windows[&win]
        .tab_ids
        .iter()
        .filter(|id| w.state.tabs[*id].pin_key() == "pin-a")
        .collect();
    assert_eq!(
        matching_a,
        vec![&tab_a],
        "the held tab is reused instead of duplicated"
    );
    let target = group_named(&w, &win, "Target");
    assert_eq!(hosts(&w, &target.tab_ids), vec!["a.work", "b.work"]);
    assert_eq!(
        hosts(&w, &w.state.groups[&live_folder].tab_ids),
        vec!["keep.work"]
    );
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_restores_standalone_top_app_when_held_in_a_pinned_folder() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_a = w.open_tab(&win, "https://app.work/");
    let tab_keep = w.open_tab(&win, "https://keep.work/");
    let live_folder = folder(&mut w, &[&tab_a, &tab_keep], "Folder");
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("top-app-a".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "top-app-a", "url": "https://app.work/", "pinnedUrl": "https://app.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    assert_eq!(
        w.state.tabs[&tab_a].pin,
        Some(TabPin::TILE),
        "standalone parked Top App must restore TabPin::TILE on the reused tab"
    );
    assert!(
        !w.state.groups[&live_folder].tab_ids.contains(&tab_a),
        "standalone parked Top App must be removed from its previous pinned folder"
    );
    assert_eq!(
        hosts(&w, &w.state.groups[&live_folder].tab_ids),
        vec!["keep.work"]
    );
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_moves_reused_tab_out_of_stale_parked_folder_regardless_of_group_order() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_target = w.open_tab(&win, "https://target.work/");
    let tab_a = w.open_tab(&win, "https://a.work/");
    let tab_stale = w.open_tab(&win, "https://stale.work/");
    let target_folder = folder(&mut w, &[&tab_target], "Target");
    let stale_folder = folder(&mut w, &[&tab_a, &tab_stale], "Stale");
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_target)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-target".into());
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-a".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&target_folder)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("g-target".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&stale_folder)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("g-stale".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "pin-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": "g-target"},
            {"id": "pin-target", "url": "https://target.work/", "pinnedUrl": "https://target.work/", "profileId": work.as_str(), "pin": null, "groupId": "g-target"}
        ],
        "groups": [
            {"id": "g-target", "name": "Target", "icon": null, "color": null, "collapsed": false},
            {"id": "g-stale", "name": "Stale", "icon": null, "color": null, "collapsed": false}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    assert_eq!(
        hosts(&w, &w.state.groups[&target_folder].tab_ids),
        vec!["a.work", "target.work"],
        "reused tab must move into Target even when Stale appears later in groups order"
    );
    assert_eq!(
        hosts(&w, &w.state.groups[&stale_folder].tab_ids),
        vec!["stale.work"],
        "reused tab must be removed from Stale even when Stale has zero parked members"
    );
    check_invariants(&w.state);
}

#[test]
fn park_pins_does_not_resurrect_old_split_when_current_window_unsplit_both_panes() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let a = w.open_tab(&win, "https://a.work/");
    let b = w.open_tab(&win, "https://b.work/");
    w.act(Action::SetPin {
        tab: a.clone(),
        pin: Some(TabPin::Row),
    });
    w.act(Action::SetPin {
        tab: b.clone(),
        pin: Some(TabPin::Row),
    });
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("row-a".into());
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&b)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("row-b".into());

    let old_park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "row-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "row-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "row-c", "url": "https://c.work/", "pinnedUrl": "https://c.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "row-d", "url": "https://d.work/", "pinnedUrl": "https://d.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": [],
        "splits": [
            {"orientation": "horizontal", "slots": [{"size": 0.5, "tabId": "row-a"}, {"size": 0.5, "tabId": "row-b"}]},
            {"orientation": "horizontal", "slots": [{"size": 0.5, "tabId": "row-c"}, {"size": 0.5, "tabId": "row-d"}]}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), old_park);

    w.act(Action::CloseWindow { window: win });

    let parked = &w.state.persisted.parked_pins[&work];
    let splits = parked
        .splits
        .as_ref()
        .expect("stranded split (c, d) is kept");
    assert_eq!(
        splits.len(),
        1,
        "old split (a, b) covered by the unsplit closing window is dropped while (c, d) stays"
    );
    let kept_panes: Vec<String> = splits[0]
        .slots
        .iter()
        .flat_map(|slot| slot.tab_ids().into_iter().map(|id| id.as_str().to_owned()))
        .collect();
    assert_eq!(kept_panes, vec!["row-c", "row-d"]);
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_keeps_explicit_row_pin_when_parked_group_is_missing() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "row-1", "url": "https://row.work/", "pinnedUrl": "https://row.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": "missing-group"}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });

    let restored = w.state.windows[&win]
        .tab_ids
        .iter()
        .map(|id| &w.state.tabs[id])
        .find(|t| t.profile_id == work && t.url == "https://row.work/")
        .expect("restored tab");
    assert_eq!(
        restored.pin,
        Some(TabPin::Row),
        "explicit row pin must survive when its parked groupId is missing"
    );
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_preserves_parked_row_order_when_window_already_holds_tiles() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let t1 = w.open_tab(&win, "https://t1.work/");
    let t2 = w.open_tab(&win, "https://t2.work/");
    w.act(Action::SetPin {
        tab: t1,
        pin: Some(TabPin::TILE),
    });
    w.act(Action::SetPin {
        tab: t2,
        pin: Some(TabPin::TILE),
    });

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "row-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null},
            {"id": "row-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });

    let row_urls: Vec<&str> = w.state.windows[&win]
        .tab_ids
        .iter()
        .map(|id| &w.state.tabs[id])
        .filter(|t| t.profile_id == work && t.pin == Some(TabPin::Row))
        .map(|t| t.url.as_str())
        .collect();
    assert_eq!(row_urls, vec!["https://a.work/", "https://b.work/"]);
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_parent_only_update_triggers_group_settlement() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_a = w.open_tab(&win, "https://a.work/");
    let tab_b = w.open_tab(&win, "https://b.work/");
    let group_a = folder(&mut w, &[&tab_a], "A");
    let group_b = folder(&mut w, &[&tab_b], "B");
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("ga".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_b)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("gb".into());

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [],
        "groups": [
            {"id": "gb", "name": "B", "icon": null, "color": null, "collapsed": false, "parentId": null},
            {"id": "ga", "name": "A", "icon": null, "color": null, "collapsed": false, "parentId": "gb"}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win,
        profile: work,
    });

    assert_eq!(w.state.groups[&group_a].parent_id, Some(group_b.clone()));
    assert!(
        w.state.groups[&group_b].tab_ids.contains(&tab_a),
        "settling a parent-only update must propagate child tabs into the parent group"
    );
    check_invariants(&w.state);
}

#[test]
fn adopt_parked_pins_keeps_folder_contiguous_and_ordered_with_cross_lane_split() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab_b = w.open_tab(&win, "https://b.work/");
    let tab_a = w.open_tab(&win, "https://a.work/");
    let tab_x = w.open_tab(&win, "https://x.work/");
    let group_id = folder(&mut w, &[&tab_b, &tab_a], "Folder");
    w.act(Action::SetPin {
        tab: tab_x.clone(),
        pin: Some(TabPin::Row),
    });
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_a)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-a".into());
    std::sync::Arc::make_mut(&mut w.state.tabs)
        .get_mut(&tab_b)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("pin-b".into());
    std::sync::Arc::make_mut(&mut w.state.groups)
        .get_mut(&group_id)
        .map(std::sync::Arc::make_mut)
        .unwrap()
        .pin_key = Some("folder-1".into());
    let split = ardia_state::splits::SplitView::new(
        ardia_state::ids::SplitId::new("sp-ax"),
        win.clone(),
        Orientation::Horizontal,
        vec![
            ardia_state::splits::SplitSlot::Pane {
                size: 0.5,
                tab_id: tab_a.clone(),
            },
            ardia_state::splits::SplitSlot::Pane {
                size: 0.5,
                tab_id: tab_x.clone(),
            },
        ],
    );
    std::sync::Arc::make_mut(&mut w.state.splits)
        .insert(split.id.clone(), std::sync::Arc::new(split));
    if let Some(window) = std::sync::Arc::make_mut(&mut w.state.windows).get_mut(&win) {
        let window = std::sync::Arc::make_mut(window);
        window.tab_ids.retain(|id| id != &tab_x);
        let after_a = window
            .tab_ids
            .iter()
            .position(|id| id == &tab_a)
            .expect("tab_a in window")
            + 1;
        window.tab_ids.insert(after_a, tab_x.clone());
    }
    let before_strip: Vec<&str> = w.state.windows[&win]
        .tab_ids
        .iter()
        .filter(|id| {
            [*id == &tab_a, *id == &tab_b, *id == &tab_x]
                .into_iter()
                .any(|b| b)
        })
        .map(|id| w.state.tabs[id].url.as_str())
        .collect();
    assert_eq!(
        before_strip,
        vec!["https://b.work/", "https://a.work/", "https://x.work/"]
    );

    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "pin-a", "url": "https://a.work/", "pinnedUrl": "https://a.work/", "profileId": work.as_str(), "pin": null, "groupId": "folder-1"},
            {"id": "pin-b", "url": "https://b.work/", "pinnedUrl": "https://b.work/", "profileId": work.as_str(), "pin": null, "groupId": "folder-1"}
        ],
        "groups": [
            {"id": "folder-1", "name": "Folder", "icon": null, "color": null, "collapsed": false}
        ]
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work,
    });

    let strip: Vec<&str> = w.state.windows[&win]
        .tab_ids
        .iter()
        .filter(|id| {
            [*id == &tab_a, *id == &tab_b, *id == &tab_x]
                .into_iter()
                .any(|b| b)
        })
        .map(|id| w.state.tabs[id].url.as_str())
        .collect();
    assert_eq!(
        strip,
        vec!["https://x.work/", "https://a.work/", "https://b.work/"],
        "split stays adjacent, folder stays contiguous, and parked order [A, B] holds"
    );
    assert_eq!(
        hosts(&w, &w.state.groups[&group_id].tab_ids),
        vec!["a.work", "b.work"]
    );
    check_invariants(&w.state);
}

#[test]
fn switch_profile_counts_adopted_parked_pins() {
    let mut w = World::new();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .expect("work profile");
    let win = w.open();
    let park: ardia_state::closed::ParkedPins = serde_json::from_value(serde_json::json!({
        "tabs": [
            {"id": "tile-1", "url": "https://one.work/", "pinnedUrl": "https://one.work/", "profileId": work.as_str(), "pin": {"as": "tile"}, "groupId": null},
            {"id": "row-1", "url": "https://two.work/", "pinnedUrl": "https://two.work/", "profileId": work.as_str(), "pin": {"as": "row"}, "groupId": null}
        ],
        "groups": []
    }))
    .unwrap();
    std::sync::Arc::make_mut(&mut w.state.persisted)
        .parked_pins
        .insert(work.clone(), park);

    let first = w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let count_of = |out: &ardia_state::actions::Outcome| -> u64 {
        out.counts
            .iter()
            .filter(|(k, _)| *k == "profile_switch_parked_pins_adopted")
            .map(|(_, v)| *v)
            .sum()
    };
    assert_eq!(count_of(&first), 2);
    let second = w.act(Action::SwitchProfile {
        window: win,
        profile: work,
    });
    assert_eq!(count_of(&second), 0);
    check_invariants(&w.state);
}
