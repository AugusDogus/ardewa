use std::sync::Arc;
use std::time::Duration;

use ardia_state::actions::ProfilePatch;
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, ProfileId};
use gpui::{
    AppContext as _, Bounds, Hsla, Modifiers, MouseButton, Pixels, Quad, TestAppContext,
    VisualTestContext, WindowHandle,
};

use super::support::Browser;
use crate::mock::MockUiHost;
use crate::settings::SettingsWindowView;
use crate::{UiHost, bind_global_keybindings, open_settings_window};

const FRAME: Duration = Duration::from_micros(16_667);

fn reported_theme(mode: &str) -> Arc<ardia_theme::ProfileTheme> {
    let green = serde_json::json!({"a": 1, "r": 0.239, "g": 0.741, "b": 0.471});
    Arc::new(
        serde_json::from_value(serde_json::json!({
            "angle": 135, "grain": 0, "intensity": 1, "mode": mode, "texture": "grain", "translucency": 0,
            "stops": [
                {"color": green, "x": 0.3, "y": 0.3},
                {"color": green, "x": 0.7, "y": 0.7}
            ]
        }))
        .expect("a profile theme"),
    )
}

fn seed(host: &MockUiHost, appearance: &str, mode: &str) {
    host.dispatch(Action::UpdateSettings {
        patch: SettingsPatch::new()
            .set("appearance", appearance)
            .set("interfaceStyle", "classic")
            .set("spacesFollowAppearance", false),
        from_sync: false,
    });
    let profiles: Vec<ProfileId> = host.store().snapshot().profile_order.to_vec();
    for profile in profiles {
        host.dispatch(Action::UpdateProfile {
            profile,
            patch: ProfilePatch {
                theme: Some(Some(reported_theme(mode))),
                ..Default::default()
            },
        });
    }
}

fn settle(browser: &Browser, cx: &mut TestAppContext) {
    for _ in 0..30 {
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        browser.redraw(cx);
    }
}

fn painted_fill(browser: &Browser, cx: &mut TestAppContext, selector: &'static str) -> Hsla {
    let bounds: Bounds<Pixels> = browser
        .bounds(cx, selector)
        .unwrap_or_else(|| panic!("{selector} is laid out"));
    let visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.run_until_parked();
    let (quads, scale): (Vec<Quad>, f32) = browser
        .handle
        .update(cx, |_, window, _| {
            (window.painted_quads(), window.scale_factor())
        })
        .expect("open");
    let near = |a: gpui::ScaledPixels, b: Pixels| (a.0 / scale - f32::from(b)).abs() < 0.75;
    quads
        .iter()
        .find(|quad| {
            near(quad.bounds.origin.x, bounds.origin.x)
                && near(quad.bounds.origin.y, bounds.origin.y)
                && near(quad.bounds.size.width, bounds.size.width)
                && (quad.bounds.size.height.0 / scale - f32::from(bounds.size.height)).abs() <= 1.5
                && quad.background.as_solid().is_some_and(|fill| fill.a > 0.5)
        })
        .and_then(|quad| quad.background.as_solid())
        .unwrap_or_else(|| {
            let inside: Vec<_> = quads
                .iter()
                .filter(|quad| {
                    near(quad.bounds.origin.x, bounds.origin.x)
                        || near(quad.bounds.origin.y, bounds.origin.y)
                })
                .map(|quad| (quad.bounds, quad.background.as_solid()))
                .collect();
            panic!("{selector} at {bounds:?} paints a fill; quads on its edges: {inside:?}")
        })
}

fn settings_window(
    cx: &mut TestAppContext,
    appearance: &str,
    mode: &str,
) -> WindowHandle<SettingsWindowView> {
    cx.update(bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.open_window(WindowKind::Main, Some("https://example.com"))
        .expect("a main window");
    seed(&host, appearance, mode);
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings open")
        .downcast::<SettingsWindowView>()
        .expect("a settings window");
    cx.run_until_parked();
    handle
}

#[gpui::test]
fn a_bright_dark_mode_theme_keeps_the_new_tab_bar_dark(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| seed(host, "dark", "dark"));
    browser.redraw(cx);
    browser.keys(cx, "cmd-t");
    settle(&browser, cx);
    assert!(
        browser.view(cx, |view| view.panel.is_open()),
        "command T opens the new tab bar"
    );
    let bar = painted_fill(&browser, cx, "ntp-bar");
    assert!(
        bar.l < 0.3,
        "the new tab bar paints in the dark theme the profile asks for, as 0.2.49 does: {bar:?}"
    );
    let (window_text, window_dark) =
        browser.view(cx, |view| (view.look().p.text, view.look().dark));
    assert!(window_dark, "the window keeps the dark appearance");
    assert!(
        window_text.l > 0.9,
        "card and bar text stays light on dark: {window_text:?}"
    );
}

#[gpui::test]
fn settings_follow_the_app_appearance_whatever_the_profile_theme(cx: &mut TestAppContext) {
    for (mode, label) in [
        ("dark", "a dark mode theme"),
        ("light", "a light mode theme"),
    ] {
        let handle = settings_window(cx, "dark", mode);
        let (dark, text) = handle
            .read_with(cx, |view, _| (view.look.dark, view.look.p.text))
            .expect("settings open");
        assert!(
            dark && text.l > 0.9,
            "{label}: Settings stays dark with the app set to dark, as 0.2.49's utility look does: dark {dark}, text {text:?}"
        );
        handle
            .update(cx, |_, window, _| window.remove_window())
            .expect("settings open");
        cx.run_until_parked();
    }
}

#[gpui::test]
fn renaming_a_sidebar_row_types_in_the_sidebar_ink(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| seed(host, "dark", "dark"));
    let tab = browser.new_tab(cx, "https://example.org/");
    let selector: &'static str = Box::leak(format!("tab-row:{}", tab.as_str()).into_boxed_str());
    let row = browser.bounds(cx, selector).expect("the row");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: row.center(),
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    visual.run_until_parked();
    let (typed, label) = browser
        .handle
        .read_with(cx, |view, app| {
            (
                view.rename_input.read(app).style().text,
                view.look().ink().p.text,
            )
        })
        .expect("open");
    assert_eq!(
        typed, label,
        "the name being edited uses the row's dark ink on the bright green, not the window's light text"
    );
}

fn painted_text_colors(
    browser: &Browser,
    cx: &mut TestAppContext,
    selector: &'static str,
) -> Vec<Hsla> {
    let bounds: Bounds<Pixels> = browser
        .bounds(cx, selector)
        .unwrap_or_else(|| panic!("{selector} is laid out"));
    let _ = crate::primitives::fade_label::take_painted_labels();
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .expect("open");
    crate::primitives::fade_label::take_painted_labels()
        .into_iter()
        .filter(|(label_bounds, _)| label_bounds.intersects(&bounds))
        .map(|(_, color)| color)
        .collect()
}

#[gpui::test]
fn cached_sidebar_rows_paint_with_the_sidebar_ink(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| seed(host, "dark", "dark"));
    let first = browser.active();
    let second = browser.new_tab(cx, "https://two.example");
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: vec![first, second],
            name: "Folder".into(),
        },
    );
    let inactive = browser.new_tab(cx, "");
    let active = browser.new_tab(cx, "");
    settle(&browser, cx);

    let inactive: &'static str =
        Box::leak(format!("tab-row:{}", inactive.as_str()).into_boxed_str());
    let active: &'static str = Box::leak(format!("tab-row:{}", active.as_str()).into_boxed_str());
    for selector in ["folder-title", inactive, active] {
        let colors: Vec<_> = painted_text_colors(&browser, cx, selector)
            .into_iter()
            .filter(|color| color.a > 0.)
            .collect();
        assert!(
            !colors.is_empty() && colors.iter().all(|color| color.l < 0.1),
            "{selector} paints with the dark sidebar ink: {colors:?}"
        );
    }
}

#[gpui::test]
fn an_active_strip_chip_and_split_chip_keep_readable_titles_on_a_bright_dark_theme(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| {
        seed(host, "dark", "dark");
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new().set("tabLayout", "top"),
            from_sync: false,
        });
    });
    let first = browser.new_tab(cx, "https://example.org/");
    settle(&browser, cx);
    let chip_selector: &'static str =
        Box::leak(format!("strip-title:{}", first.as_str()).into_boxed_str());
    let chip_colors = painted_text_colors(&browser, cx, chip_selector);
    assert!(
        !chip_colors.is_empty() && chip_colors.iter().all(|c| c.l > 0.9),
        "active strip chip title stays light on the dark card: {chip_colors:?}"
    );
    let second = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first.clone(), second],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    settle(&browser, cx);
    let split_selector: &'static str =
        Box::leak(format!("strip-split-title:{}", first.as_str()).into_boxed_str());
    let split_colors = painted_text_colors(&browser, cx, split_selector);
    assert!(
        !split_colors.is_empty() && split_colors.iter().all(|c| c.l > 0.9),
        "active split chip title stays light on the dark card: {split_colors:?}"
    );
}
