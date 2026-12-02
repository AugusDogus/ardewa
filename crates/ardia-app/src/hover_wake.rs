use std::collections::HashMap;

use ardia_state::model::{Millis, PageEngine};
use ardia_state::tabs::Tab;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, TabId};
use ardia_telemetry::Consent;

use crate::coordinator::AppCoordinator;
use crate::system_state::MemoryPressure;

pub const HOVER_WAKE_OPENED_WITHIN_MS: Millis = 10_000;
pub const HOVER_WAKE_KEPT_MS: Millis = 2 * 60_000;
pub const HOVER_WAKE_PUT_BACK_FOR_MS: Millis = 10 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoverWake {
    Discarded,
    Unloaded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HoverWakeFacts {
    pub exists: bool,
    pub shown: bool,
    pub memory_saver: bool,
    pub discarded: bool,
    pub slept_by_hand: bool,
    pub has_view: bool,
    pub restored_lazily: bool,
    pub web_page: bool,
    pub chromium: bool,
    pub private_profile: bool,
    pub held: bool,
    pub under_pressure: bool,
    pub battery_saver: bool,
}

pub fn hover_wake_of(f: &HoverWakeFacts) -> Option<HoverWake> {
    if !f.exists
        || f.shown
        || !f.memory_saver
        || f.under_pressure
        || f.battery_saver
        || !f.chromium
        || f.private_profile
    {
        return None;
    }
    if f.discarded {
        return (f.has_view && !f.slept_by_hand).then_some(HoverWake::Discarded);
    }
    (f.restored_lazily && f.web_page && !f.held).then_some(HoverWake::Unloaded)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wake {
    pub at: Millis,
    pub consent: Option<Consent>,
    pub kind: HoverWake,
    pub refused: Option<&'static str>,
}

impl Wake {
    pub fn new(at: Millis, consent: Option<Consent>, kind: HoverWake) -> Wake {
        Wake {
            at,
            consent,
            kind,
            refused: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutBack {
    Slept,
    Later(&'static str),
    Never(&'static str),
}

#[derive(Debug, Default)]
pub struct HoverWakes {
    woken: HashMap<TabId, Wake>,
}

impl HoverWakes {
    pub fn is_empty(&self) -> bool {
        self.woken.is_empty()
    }

    pub fn has(&self, tab: &TabId) -> bool {
        self.woken.contains_key(tab)
    }

    pub fn note_woken(&mut self, tab: &TabId, wake: Wake) {
        self.woken.insert(tab.clone(), wake);
    }

    pub fn note_opened(&mut self, tab: &TabId, now: Millis) -> bool {
        let Some(wake) = self.woken.remove(tab) else {
            return false;
        };
        if now - wake.at > HOVER_WAKE_OPENED_WITHIN_MS {
            return false;
        }
        ardia_telemetry::counts::add_for(wake.consent.as_ref(), "hover_woken_tabs_opened", 1);
        true
    }

    pub fn take_due(&mut self, now: Millis) -> Vec<(TabId, Wake)> {
        let (due, kept) = std::mem::take(&mut self.woken)
            .into_iter()
            .partition(|(_, wake)| now - wake.at >= HOVER_WAKE_KEPT_MS);
        self.woken = kept;
        due.into_iter().collect()
    }

    pub fn try_again(
        &mut self,
        tab: &TabId,
        mut wake: Wake,
        now: Millis,
        why: &'static str,
    ) -> bool {
        if now - wake.at >= HOVER_WAKE_PUT_BACK_FOR_MS {
            return false;
        }
        wake.refused = Some(why);
        self.woken.insert(tab.clone(), wake);
        true
    }

    pub fn forget_missing(&mut self, state: &BrowserState) {
        self.woken
            .retain(|tab, _| state.tab(tab.as_str()).is_some());
    }
}

#[cfg(target_os = "macos")]
pub fn live_pointer_in(window: &mut gpui::Window) -> Option<gpui::Point<gpui::Pixels>> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSPoint, NSRect};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    let view = appkit.ns_view.as_ptr().cast::<AnyObject>();
    let ns_window: *mut AnyObject = unsafe { msg_send![view, window] };
    if ns_window.is_null() {
        return None;
    }
    let at: NSPoint = unsafe { msg_send![ns_window, mouseLocationOutsideOfEventStream] };
    let bounds: NSRect = unsafe { msg_send![view, bounds] };
    let frame: NSRect =
        unsafe { msg_send![view, convertRect: bounds, toView: std::ptr::null_mut::<AnyObject>()] };
    Some(gpui::point(
        gpui::px((at.x - frame.origin.x) as f32),
        gpui::px((frame.origin.y + frame.size.height - at.y) as f32),
    ))
}

#[cfg(not(target_os = "macos"))]
pub fn live_pointer_in(_window: &mut gpui::Window) -> Option<gpui::Point<gpui::Pixels>> {
    None
}

pub fn is_web_page_url(url: &str) -> bool {
    crate::history_sync::is_web_page_url(url)
}

fn private_tab(state: &BrowserState, tab: &Tab) -> bool {
    tab.is_incognito()
        || state
            .window(tab.window_id.as_str())
            .is_some_and(|window| window.kind == WindowKind::Incognito)
}

impl AppCoordinator {
    pub(crate) fn hover_wake_facts(&self, state: &BrowserState, tab: &TabId) -> HoverWakeFacts {
        let Some(listed) = state.tab(tab.as_str()) else {
            return HoverWakeFacts::default();
        };
        let shown = crate::tab_lifecycle::shown_everywhere(state).contains(tab);
        let has_view = self.engine_tab(tab).is_some();
        let bridge = self.bridge.lock();
        let book = &bridge.lifecycle;
        let engine_slept = bridge
            .applied
            .get(tab)
            .is_some_and(|applied| applied.asleep);
        HoverWakeFacts {
            exists: true,
            shown,
            memory_saver: state.settings.memory_saver,
            discarded: listed.page.is_asleep() && engine_slept,
            slept_by_hand: book.slept_by_hand(tab),
            has_view,
            restored_lazily: crate::tab_lifecycle::restored_lazily(listed),
            web_page: is_web_page_url(&listed.url),
            chromium: ardia_state::engines::tab_engine(state, tab.as_str()) == PageEngine::Chromium,
            private_profile: private_tab(state, listed),
            held: ardia_state::pin_share::holder_of(state, tab).is_some(),
            under_pressure: book
                .system
                .is_some_and(|system| system.memory_pressure != MemoryPressure::Normal),
            battery_saver: book.battery_saver == Some(true),
        }
    }

    pub(crate) fn wake_on_hover(
        &self,
        tab: &TabId,
        consent: Option<Consent>,
        now: Millis,
    ) -> Option<HoverWake> {
        if self.bridge.lock().lifecycle.hover_wakes.has(tab) {
            return None;
        }
        let state = self.store().snapshot();
        let kind = hover_wake_of(&self.hover_wake_facts(&state, tab))?;
        let listed = state.tab(tab.as_str())?;
        match kind {
            HoverWake::Discarded => {
                let engine = self.engine()?;
                let engine_tab = self.engine_tab(tab)?;
                if !engine.wake_if_sleeping(engine_tab).unwrap_or(false) {
                    return None;
                }
                if let Some(applied) = self.bridge.lock().applied.get_mut(tab) {
                    applied.asleep = false;
                }
            }
            HoverWake::Unloaded => {}
        }
        self.mark_page_awake(listed);
        self.bridge
            .lock()
            .lifecycle
            .hover_wakes
            .note_woken(tab, Wake::new(now, consent.clone(), kind));
        ardia_telemetry::counts::add_for(consent.as_ref(), "tabs_woken_on_hover", 1);
        log::info!("{tab} started waking: the pointer rested on it ({kind:?})");
        Some(kind)
    }

    pub(crate) fn tend_hover_wakes(&self, state: &BrowserState, now: Millis) -> usize {
        let due = {
            let mut bridge = self.bridge.lock();
            let wakes = &mut bridge.lifecycle.hover_wakes;
            wakes.forget_missing(state);
            wakes.take_due(now)
        };
        let mut slept = 0;
        for (tab, wake) in due {
            match self.put_back_hover_wake(&tab, &wake) {
                PutBack::Slept => slept += 1,
                PutBack::Never(why) => {
                    log::info!("{tab} stays awake after waking on hover: {why}");
                }
                PutBack::Later(why) => {
                    let first = wake.refused.is_none();
                    let kept = self
                        .bridge
                        .lock()
                        .lifecycle
                        .hover_wakes
                        .try_again(&tab, wake, now, why);
                    if !kept {
                        log::info!("{tab} stays awake after waking on hover: still {why}");
                    } else if first {
                        log::info!("{tab} goes back to sleep once it isn't {why}");
                    }
                }
            }
        }
        slept
    }

    fn put_back_hover_wake(&self, tab: &TabId, wake: &Wake) -> PutBack {
        let state = self.store().snapshot();
        let Some(listed) = state.tab(tab.as_str()) else {
            return PutBack::Never("it closed");
        };
        let Some(engine) = self.engine() else {
            return PutBack::Never("there's no engine");
        };
        let engine_slept = self
            .bridge
            .lock()
            .applied
            .get(tab)
            .is_some_and(|applied| applied.asleep);
        if engine_slept || listed.page.is_asleep() {
            return PutBack::Never("it's already asleep");
        }
        if self.shown_family(&state).contains(tab) {
            return PutBack::Never("it's on screen");
        }
        let Some(engine_tab) = self.engine_tab(tab) else {
            return PutBack::Later("without its page yet");
        };
        let busy = if !listed.page.has_page() || listed.live.loading {
            Some("loading")
        } else if self.tab_in_use(listed) {
            Some("in use")
        } else if crate::control_tabs::held_by_cli(tab) {
            Some("held by the ardia command")
        } else {
            None
        };
        if let Some(why) = busy {
            return PutBack::Later(why);
        }
        match engine.sleep_if_hidden(engine_tab, 0.0) {
            Ok(kept_by) if kept_by.is_empty() => {}
            Ok(_) => return PutBack::Later("kept by the engine"),
            Err(_) => return PutBack::Later("refused by the engine"),
        }
        self.mark_slept(tab);
        ardia_telemetry::counts::add_for(wake.consent.as_ref(), "hover_wakes_put_back", 1);
        log::info!("{tab} went back to sleep: it wasn't opened after waking on hover");
        PutBack::Slept
    }

    pub(crate) fn note_shown_tabs(&self, state: &BrowserState, now: Millis) {
        let shown = crate::tab_lifecycle::shown_everywhere(state);
        let mut bridge = self.bridge.lock();
        let book = &mut bridge.lifecycle;
        let left: Vec<TabId> = book.on_screen_now().difference(&shown).cloned().collect();
        for tab in left {
            book.note_off_screen(&tab, now);
        }
        for tab in &shown {
            if book.note_on_screen(tab, now) {
                book.hover_wakes.note_opened(tab, now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeping() -> HoverWakeFacts {
        HoverWakeFacts {
            exists: true,
            memory_saver: true,
            chromium: true,
            web_page: true,
            ..HoverWakeFacts::default()
        }
    }

    #[test]
    fn only_a_hidden_chromium_tab_that_slept_on_its_own_or_was_restored_without_its_page_wakes_on_hover()
     {
        let with = |f: fn(&mut HoverWakeFacts)| {
            let mut facts = sleeping();
            f(&mut facts);
            hover_wake_of(&facts)
        };
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = true
            }),
            Some(HoverWake::Discarded)
        );
        assert_eq!(
            with(|f| f.restored_lazily = true),
            Some(HoverWake::Unloaded)
        );
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = true;
                f.slept_by_hand = true
            }),
            None,
            "a tab you put to sleep yourself stays asleep"
        );
        assert_eq!(
            with(|_| {}),
            None,
            "a loaded tab, or a pinned tab you closed, needs nothing"
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.private_profile = true
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.chromium = false
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.memory_saver = false
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = false
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.web_page = false
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.held = true
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = true;
                f.shown = true
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = true;
                f.exists = false
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.discarded = true;
                f.has_view = true;
                f.under_pressure = true
            }),
            None
        );
        assert_eq!(
            with(|f| {
                f.restored_lazily = true;
                f.battery_saver = true
            }),
            None
        );
    }

    #[test]
    fn an_open_pairs_with_its_wake_once_and_only_within_ten_seconds() {
        let mut wakes = HoverWakes::default();
        let tab = TabId::new("t");
        let wake = Wake::new(1_000_000, None, HoverWake::Discarded);
        wakes.note_woken(&tab, wake.clone());
        assert!(wakes.note_opened(&tab, 1_000_000 + HOVER_WAKE_OPENED_WITHIN_MS));
        assert!(!wakes.note_opened(&tab, 1_000_000 + HOVER_WAKE_OPENED_WITHIN_MS));
        wakes.note_woken(&tab, wake.clone());
        assert!(!wakes.note_opened(&tab, 1_000_000 + HOVER_WAKE_OPENED_WITHIN_MS + 1));
        assert!(!wakes.has(&tab), "a late open still ends the wake");
        wakes.note_woken(&tab, wake);
        assert!(
            wakes
                .take_due(1_000_000 + HOVER_WAKE_KEPT_MS - 1)
                .is_empty()
        );
        assert_eq!(wakes.take_due(1_000_000 + HOVER_WAKE_KEPT_MS).len(), 1);
        assert!(!wakes.has(&tab));
    }
}
