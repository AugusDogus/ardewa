use std::sync::Arc;

use ardia_state::windows::{Popover, Toast, ToastKind, WindowKind};
use ardia_state::{Action, ProfileId};
use gpui::{TestAppContext, WindowHandle};
use serde_json::json;

use crate::host::{UiHost, UtilityWindowKind};
use crate::host_data::ExtensionItem;
use crate::live::feed;
use crate::live::menus::live_folder_menu;
use crate::mock::{HostCall, MockUiHost};
use crate::msg::Msg;
use crate::popovers::context_menu::{MenuEntry, MenuItem};
use crate::popovers::extension_menus::{extension_entries, overflow_entries};
use crate::popovers::toast::{ENGINE_VIDEO_SETTINGS_ACTION, open_settings_action};
use crate::settings::data::SettingsQuery;
use crate::settings::destination::EXTENSIONS_ROW;
use crate::settings::rows::Pane;
use crate::settings::subpages::Detail;
use crate::settings::{SettingsDestination, SettingsWindowView};
use crate::sidebar::live_folders::LiveCommand;
use crate::site::SitePanel;
use crate::tests::support::Browser;
use crate::window::chrome::Chrome;
use crate::{OpenWindowTarget, open_browser_window, open_settings_window};

fn send(browser: &Browser, cx: &mut TestAppContext, msg: Msg) {
    browser
        .handle
        .update(cx, |view, window, cx| view.handle(msg, window, cx))
        .expect("open");
    cx.run_until_parked();
}

fn open_settings_for(
    host: &Arc<MockUiHost>,
    cx: &mut TestAppContext,
) -> WindowHandle<SettingsWindowView> {
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings opens")
        .downcast::<SettingsWindowView>()
        .expect("settings view");
    cx.run_until_parked();
    handle
}

fn shown_profile(
    cx: &mut TestAppContext,
    handle: WindowHandle<SettingsWindowView>,
) -> Option<ProfileId> {
    handle
        .read_with(cx, |view, _| crate::settings::panes::selected_profile(view))
        .expect("open")
}

fn second_profile_browser(cx: &mut TestAppContext) -> (Browser, ProfileId) {
    let browser = Browser::open(cx);
    let work = browser
        .host
        .store()
        .dispatch(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .expect("profile created")
        .profile
        .expect("profile id");
    browser.act(
        cx,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: work.clone(),
        },
    );
    (browser, work)
}

fn find_menu_item<'a>(entries: &'a [MenuEntry], id: &str) -> &'a MenuItem {
    fn search<'a>(entries: &'a [MenuEntry], id: &str) -> Option<&'a MenuItem> {
        for entry in entries {
            match entry {
                MenuEntry::Item(item) if item.key.as_ref() == id => return Some(item),
                MenuEntry::Submenu(submenu) => {
                    if let Some(found) = search(&submenu.children, id) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    search(entries, id).expect("menu item exists")
}

#[gpui::test]
fn clicking_site_settings_in_site_controls_opens_that_sites_page_on_its_profile(
    cx: &mut TestAppContext,
) {
    let (browser, work) = second_profile_browser(cx);
    let tab = browser.new_tab(cx, "https://docs.example/guide?x=1");
    browser.host.set_site_panel(tab, SitePanel::default());
    browser.host.set_settings_value(
        SettingsQuery::Site(work.clone(), "https://docs.example".into()),
        json!({"location": {"value": "ask", "isDefault": true}}),
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    assert!(browser.bounds(cx, "site-settings").is_some());
    browser.click(cx, "site-settings");
    assert!(
        browser
            .host
            .calls()
            .contains(&HostCall::Utility(UtilityWindowKind::Settings))
    );
    let settings = open_settings_for(&browser.host, cx);
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work.clone()));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://docs.example".into()))
    );
    assert!(
        settings
            .read_with(cx, |v, _| v.can_go_back())
            .expect("open")
    );

    let other_tab = browser.new_tab(cx, "https://other.example/page");
    browser.host.set_site_panel(other_tab, SitePanel::default());
    browser.host.set_settings_value(
        SettingsQuery::Site(work, "https://other.example".into()),
        json!({"camera": {"value": "ask", "isDefault": true}}),
    );
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    browser.click(cx, "site-more");
    browser.click(cx, "site-settings");
    cx.run_until_parked();
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://other.example".into()))
    );
    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("settings:back"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://docs.example".into()))
    );
}

#[gpui::test]
fn clicking_site_settings_from_incognito_opens_the_original_profiles_site_page(
    cx: &mut TestAppContext,
) {
    let (browser, work) = second_profile_browser(cx);
    let incognito_window = browser
        .host
        .store()
        .dispatch(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: Some(work.clone()),
            url: Some("https://private.example/secret".into()),
            frame: None,
        })
        .expect("incognito opens")
        .window
        .expect("incognito id");
    let shared: Arc<dyn UiHost> = browser.host.clone();
    let handle = cx
        .update(|cx| {
            open_browser_window(
                shared,
                OpenWindowTarget {
                    window_id: incognito_window.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("window opens")
        .downcast::<crate::window::browser_window::BrowserWindowView>()
        .expect("browser view");
    cx.run_until_parked();
    let incognito = Browser {
        host: browser.host,
        window: incognito_window,
        handle,
    };
    let tab = incognito
        .state()
        .active_tab(incognito.window.as_str())
        .expect("tab")
        .id
        .clone();
    incognito.host.set_site_panel(tab, SitePanel::default());
    send(&incognito, cx, Msg::TogglePopover(Popover::SiteControls));
    incognito.click(cx, "site-more");
    incognito.click(cx, "site-settings");
    let settings = open_settings_for(&incognito.host, cx);
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://private.example".into()))
    );
}

#[gpui::test]
fn clicking_manage_extensions_in_site_controls_reveals_that_profiles_extensions(
    cx: &mut TestAppContext,
) {
    let (browser, work) = second_profile_browser(cx);
    let tab = browser.new_tab(cx, "https://docs.example/guide");
    browser.host.set_site_panel(tab, SitePanel::default());
    send(&browser, cx, Msg::TogglePopover(Popover::SiteControls));
    assert!(browser.bounds(cx, "site-extensions-manage").is_some());
    browser.click(cx, "site-extensions-manage");
    let settings = open_settings_for(&browser.host, cx);
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        None
    );
    assert_eq!(
        settings.read_with(cx, |v, _| v.flashed()).expect("open"),
        Some(EXTENSIONS_ROW)
    );
}

#[gpui::test]
fn extension_menus_open_the_extension_detail_and_profile_extensions_section(
    cx: &mut TestAppContext,
) {
    let (browser, work) = second_profile_browser(cx);
    browser.host.set_extensions(vec![ExtensionItem {
        id: "ext-42".into(),
        name: "Reader".into(),
        enabled: true,
        may_modify: true,
        ..ExtensionItem::default()
    }]);
    browser.redraw(cx);
    let settings = open_settings_for(&browser.host, cx);
    let (manage_ext_msgs, manage_all_msgs) = browser
        .handle
        .read_with(cx, |view, _| {
            let state = browser.state();
            let window = state.window(browser.window.as_str()).expect("window");
            let layout = view.layout.as_ref().expect("layout");
            let sections = crate::sidebar::model::Sections::default();
            let c = Chrome {
                state: &state,
                window,
                active: None,
                look: &view.look,
                p: &view.look.p,
                layout,
                emit: &view.emit,
                host: &view.host,
                ui: &view.ui,
                rename_input: &view.rename_input,
                sections: &sections,
                toast_focus: None,
            };
            let ext_entries = extension_entries(&c, "ext-42");
            let ext_item = find_menu_item(&ext_entries, "manage");
            let overflow = overflow_entries(&c);
            let overflow_item = find_menu_item(&overflow, "manage");
            (ext_item.msgs.clone(), overflow_item.msgs.clone())
        })
        .expect("open");
    for msg in manage_ext_msgs {
        send(&browser, cx, msg);
    }
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work.clone()));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Extension("ext-42".into()))
    );
    for msg in manage_all_msgs {
        send(&browser, cx, msg);
    }
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        None
    );
    assert_eq!(
        settings.read_with(cx, |v, _| v.flashed()).expect("open"),
        Some(EXTENSIONS_ROW)
    );
}

#[gpui::test]
fn autofill_and_settings_commands_open_their_target_subpages(cx: &mut TestAppContext) {
    let (browser, work) = second_profile_browser(cx);
    let settings = open_settings_for(&browser.host, cx);

    for (command, expected_pane, expected_detail) in [
        (
            "autofill:passwords",
            Pane::Profiles,
            Some(Detail::Passwords),
        ),
        ("autofill:contact", Pane::Profiles, Some(Detail::Addresses)),
        ("autofill:creditCard", Pane::Profiles, Some(Detail::Cards)),
        ("keyboardShortcuts", Pane::Shortcuts, None),
        ("managePlugins", Pane::Plugins, None),
        ("openSettings:engines", Pane::Advanced, None),
    ] {
        send(&browser, cx, Msg::command(command));
        cx.run_until_parked();
        assert_eq!(
            settings.read_with(cx, |v, _| v.pane()).expect("open"),
            expected_pane,
            "{command}"
        );
        assert_eq!(
            settings
                .read_with(cx, |v, _| v.detail().cloned())
                .expect("open"),
            expected_detail,
            "{command}"
        );
        if expected_pane == Pane::Profiles {
            assert_eq!(shown_profile(cx, settings), Some(work.clone()), "{command}");
        }
    }
}

#[gpui::test]
fn clicking_settings_toasts_routes_to_their_panes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let settings = open_settings_for(&browser.host, cx);
    let now = ardia_state::store::now_ms();

    let battery = Toast {
        id: 101,
        kind: ToastKind::Info,
        message: "Battery Saver Mode Activated\nBusy background tabs are paused.".into(),
        action: Some(open_settings_action("advanced")),
        icon: Some("battery.25".into()),
        created_at: now,
        expires_at: Some(now + 6_000),
    };
    browser.act(
        cx,
        Action::PushToast {
            window: browser.window.clone(),
            toast: battery,
        },
    );
    browser.redraw(cx);
    browser.click(cx, "toast-action");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Advanced
    );

    let telemetry = Toast {
        id: 102,
        kind: ToastKind::Info,
        message: "Sharing is off again".into(),
        action: Some(open_settings_action("general")),
        icon: Some("checkmark.shield".into()),
        created_at: now,
        expires_at: Some(now + 6_000),
    };
    browser.act(
        cx,
        Action::PushToast {
            window: browser.window.clone(),
            toast: telemetry,
        },
    );
    browser.redraw(cx);
    browser.click(cx, "toast-action");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::General
    );

    let video = Toast {
        id: 999,
        kind: ToastKind::Info,
        message: "Protected video won't play in Chromium".into(),
        action: Some(ENGINE_VIDEO_SETTINGS_ACTION.into()),
        icon: Some("play.rectangle".into()),
        created_at: now,
        expires_at: None,
    };
    browser.act(
        cx,
        Action::PushToast {
            window: browser.window.clone(),
            toast: video,
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "toast-action").is_some());
}

#[gpui::test]
fn typing_ardia_settings_urls_opens_settings_without_changing_tabs(cx: &mut TestAppContext) {
    let (browser, work) = second_profile_browser(cx);
    let tab = browser.new_tab(cx, "https://keep.example/article");
    let settings = open_settings_for(&browser.host, cx);
    let before_tabs = browser.state().tabs.len();

    browser
        .handle
        .update(cx, |view, window, cx| {
            view.open_input("ardia://settings/passwords".into(), false, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.state().tabs.len(), before_tabs);
    assert_eq!(
        browser.state().tab(tab.as_str()).map(|t| t.url.as_str()),
        Some("https://keep.example/article")
    );
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Passwords)
    );

    browser
        .handle
        .update(cx, |view, window, cx| {
            view.open_input("ARDIA://settings/shortcuts".into(), true, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.state().tabs.len(), before_tabs);
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Shortcuts
    );
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        None
    );

    browser
        .handle
        .update(cx, |view, window, cx| {
            view.open_input("chrome://settings/appearance".into(), false, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Shortcuts,
        "chrome://settings stays in the browser tab instead of opening Ardia Settings"
    );
    assert_eq!(
        browser
            .state()
            .active_tab(browser.window.as_str())
            .map(|tab| tab.url.as_str()),
        Some("ardia://settings/appearance")
    );
}

#[gpui::test]
fn settings_extension_commands_opens_shortcuts_page(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let settings = open_settings_for(&browser.host, cx);
    let before = browser.state().tabs.len();
    settings
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Command(gpui::SharedString::new_static(
                    "settings:openUrl:chrome://extensions/shortcuts",
                )),
                window,
                cx,
            );
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(browser.state().tabs.len(), before + 1);
    assert_eq!(
        browser
            .state()
            .active_tab(browser.window.as_str())
            .map(|tab| tab.url.as_str()),
        Some("ardia://extensions/shortcuts")
    );
}

#[gpui::test]
fn history_back_and_forward_restore_profile_across_deep_links(cx: &mut TestAppContext) {
    let (browser, work) = second_profile_browser(cx);
    let personal = ProfileId::new("default");
    let settings = open_settings_for(&browser.host, cx);

    cx.update(|cx| {
        crate::settings::destination::request(
            SettingsDestination::site(personal.clone(), "https://alpha.example"),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(shown_profile(cx, settings), Some(personal.clone()));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://alpha.example".into()))
    );

    cx.update(|cx| {
        crate::settings::destination::request(
            SettingsDestination::site(work.clone(), "https://beta.example"),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(shown_profile(cx, settings), Some(work.clone()));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://beta.example".into()))
    );

    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("settings:back"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(shown_profile(cx, settings), Some(personal));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://alpha.example".into()))
    );

    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("settings:forward"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Site("https://beta.example".into()))
    );
}

#[gpui::test]
fn destination_arrival_dismisses_clean_up_sheet(cx: &mut TestAppContext) {
    let (browser, _) = second_profile_browser(cx);
    let settings = open_settings_for(&browser.host, cx);
    settings
        .update(cx, |view, window, cx| {
            view.open_clean_up_sheet(window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert!(
        settings
            .read_with(cx, |v, _| v.clean_up_sheet.is_some())
            .expect("open")
    );

    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("openSettings:advanced"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Advanced
    );
    assert!(
        settings
            .read_with(cx, |v, _| v.clean_up_sheet.is_none())
            .expect("open")
    );
}

#[gpui::test]
fn destination_arrival_stops_shortcut_recording(cx: &mut TestAppContext) {
    let (browser, _) = second_profile_browser(cx);
    let settings = open_settings_for(&browser.host, cx);
    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("keyboardShortcuts"), window, cx);
            view.handle(
                Msg::Recording(Some(gpui::SharedString::from("newTab"))),
                window,
                cx,
            );
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.recording().cloned())
            .expect("open"),
        Some(gpui::SharedString::from("newTab"))
    );

    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("openSettings:advanced"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Advanced
    );
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.recording().cloned())
            .expect("open"),
        None
    );
}

#[gpui::test]
fn settings_window_handles_targeted_commands_in_place(cx: &mut TestAppContext) {
    let (browser, work) = second_profile_browser(cx);
    let settings = open_settings_for(&browser.host, cx);
    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("openSettings:advanced"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Advanced
    );
    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("autofill:passwords"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Profiles
    );
    assert_eq!(shown_profile(cx, settings), Some(work));
    assert_eq!(
        settings
            .read_with(cx, |v, _| v.detail().cloned())
            .expect("open"),
        Some(Detail::Passwords)
    );
    settings
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("keyboardShortcuts"), window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |v, _| v.pane()).expect("open"),
        Pane::Shortcuts
    );
}

#[test]
fn live_folder_settings_and_warnings_open_automations() {
    let mut state = ardia_state::live::LiveState::default();
    let folder = state.create_folder(
        "pr-1".into(),
        "p",
        ardia_state::live::LiveFolderKind::PullRequests,
        None,
        0,
    );
    let entries = live_folder_menu(&state, &folder, false);
    let item = find_menu_item(&entries, "live-settings");
    assert_eq!(item.msgs, vec![Msg::SettingsAt(Pane::Automations)]);
    assert_eq!(
        feed::command(
            &ardia_state::WindowId::new("w1"),
            LiveCommand::FixError { folder },
        ),
        Some(Msg::SettingsAt(Pane::Automations))
    );
    assert_eq!(
        SettingsDestination::from_section("livefolders", None),
        Some(SettingsDestination::pane(Pane::Automations))
    );
}
