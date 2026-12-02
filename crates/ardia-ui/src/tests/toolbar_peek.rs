use std::time::Instant;

use ardia_state::Action;
use ardia_state::settings::SettingsPatch;
use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px};

use super::support::Browser;
use crate::UiHost;
use crate::content::auto_hide::{GLIDE, PEEK_DELAY, STRIP_HEIGHT, UNPEEK_DELAY, with_motion};

#[gpui::test]
fn the_hovered_toolbar_paints_and_takes_input_above_the_page(cx: &mut TestAppContext) {
    assert_toolbar_peek(cx, false);
}

#[gpui::test]
fn the_hovered_compact_toolbar_paints_and_takes_input_above_the_page(cx: &mut TestAppContext) {
    assert_toolbar_peek(cx, true);
}

fn assert_toolbar_peek(cx: &mut TestAppContext, compact: bool) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.set_native_views(
        tab.clone(),
        Some(ardia_engine::NativeViewHandle(
            0x4200_0100 as *mut std::ffi::c_void,
        )),
        None,
    );
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("hideToolbarWhileScrolling", true)
                .set("compactToolbar", compact),
            from_sync: false,
        },
    );
    let full = browser.bounds(cx, "toolbar").expect("the full toolbar");
    browser.host.scroll_toolbar_down(&tab);
    browser.redraw(cx);
    with_motion(&browser.window, |motion| {
        assert!(motion.collapsed);
        motion.start = Some(Instant::now() - GLIDE);
    });
    browser.redraw(cx);

    let page = browser.bounds(cx, "page").expect("the page");
    assert_eq!(page.top(), full.top() + px(STRIP_HEIGHT));
    assert!(browser.bounds(cx, "toolbar").is_none());
    let overlap = point(full.center().x, (page.top() + full.bottom()) / 2.0);
    assert!(
        cx.hit_test_native_view(browser.handle.into(), overlap)
            .is_some()
    );

    VisualTestContext::from_window(browser.handle.into(), cx).simulate_mouse_move(
        point(full.center().x, full.top() + px(5.0)),
        None,
        Modifiers::none(),
    );
    with_motion(&browser.window, |motion| {
        assert!(motion.hover_since.is_some());
        motion.hover_since = Some(Instant::now() - PEEK_DELAY);
    });
    browser.redraw(cx);
    assert_eq!(browser.bounds(cx, "toolbar"), Some(full));
    assert_eq!(browser.bounds(cx, "page"), Some(page));

    cx.update_window(browser.handle.into(), |_, window, _| {
        let scene = window.rendered_scene().flatten_groups();
        let native = scene
            .attached_native_views()
            .next()
            .expect("the native page");
        let at = overlap.scale(window.scale_factor());
        assert!(
            scene.quads.iter().any(|quad| {
                quad.order > native.order
                    && quad.bounds.contains(&at)
                    && quad.content_mask.bounds.contains(&at)
                    && quad
                        .background
                        .as_solid()
                        .is_some_and(|color| color.is_opaque())
            }),
            "the toolbar should paint an opaque background over the page at {at:?}"
        );
    })
    .expect("the window is open");
    assert!(
        cx.hit_test_native_view(browser.handle.into(), overlap)
            .is_none()
    );
    assert!(
        cx.hit_test_native_view(browser.handle.into(), page.center())
            .is_some()
    );

    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(overlap, None, Modifiers::none());
    assert!(with_motion(&browser.window, |motion| motion
        .leave_at
        .is_none()));
    visual.simulate_mouse_move(page.center(), None, Modifiers::none());
    with_motion(&browser.window, |motion| {
        assert!(motion.leave_at.is_some());
        motion.leave_at = Some(Instant::now() - UNPEEK_DELAY);
    });
    browser.redraw(cx);
    assert!(browser.bounds(cx, "toolbar").is_none());
    assert_eq!(browser.bounds(cx, "page"), Some(page));
    assert!(
        cx.hit_test_native_view(browser.handle.into(), overlap)
            .is_some()
    );
}

#[gpui::test]
fn the_toolbar_can_shrink_above_a_bookmarks_bar(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("hideToolbarWhileScrolling", true)
                .set("bookmarksBar", "always"),
            from_sync: false,
        },
    );
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("the window")
        .profile_id
        .clone();
    crate::pages::bookmarks::edits::add_url_to_bar(
        browser.host.store(),
        &profile,
        "Example",
        "https://example.com",
    )
    .expect("a bookmark");
    browser.redraw(cx);
    let toolbar = browser.bounds(cx, "toolbar").expect("the full toolbar");
    let bookmarks = browser
        .bounds(cx, "bookmarks-bar")
        .expect("the bookmarks bar");
    browser.host.scroll_toolbar_down(&browser.active());
    browser.redraw(cx);
    with_motion(&browser.window, |motion| {
        motion.start = Some(Instant::now() - GLIDE);
    });
    browser.redraw(cx);

    assert!(browser.bounds(cx, "toolbar").is_none());
    let collapsed = browser
        .bounds(cx, "toolbar-collapsed")
        .expect("the collapsed toolbar");
    assert_eq!(collapsed.size.height, px(STRIP_HEIGHT));
    assert_eq!(collapsed.top(), toolbar.top());
    let shrunk_bookmarks = browser
        .bounds(cx, "bookmarks-bar")
        .expect("the bookmarks bar");
    assert_eq!(shrunk_bookmarks.top(), collapsed.bottom());
    assert_eq!(shrunk_bookmarks.size, bookmarks.size);
}
