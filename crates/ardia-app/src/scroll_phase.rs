use gpui::ScrollPhase;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollEventKind {
    MayBegin,
    Began,
    Changed,
    Stationary,
    Ended,
    Cancelled,
    Momentum,
    Discrete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveScroll {
    pub view: u64,
    pub window: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseAction {
    Pass,
    CancelBeforeForward(ActiveScroll),
}

pub fn classify_phases(phase: ScrollPhase, momentum: ScrollPhase) -> ScrollEventKind {
    match phase {
        ScrollPhase::MayBegin => ScrollEventKind::MayBegin,
        ScrollPhase::Began => ScrollEventKind::Began,
        ScrollPhase::Changed => ScrollEventKind::Changed,
        ScrollPhase::Stationary => ScrollEventKind::Stationary,
        ScrollPhase::Ended => ScrollEventKind::Ended,
        ScrollPhase::Cancelled => ScrollEventKind::Cancelled,
        ScrollPhase::None => {
            if momentum == ScrollPhase::None {
                ScrollEventKind::Discrete
            } else {
                ScrollEventKind::Momentum
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollPhaseGuard {
    active: Option<ActiveScroll>,
}

impl ScrollPhaseGuard {
    pub fn active(&self) -> Option<ActiveScroll> {
        self.active
    }

    pub fn needs_target_lookup(&self, kind: ScrollEventKind) -> bool {
        match kind {
            ScrollEventKind::Began => true,
            ScrollEventKind::Changed | ScrollEventKind::Stationary => self.active.is_none(),
            ScrollEventKind::MayBegin
            | ScrollEventKind::Ended
            | ScrollEventKind::Cancelled
            | ScrollEventKind::Momentum
            | ScrollEventKind::Discrete => false,
        }
    }

    pub fn on_scroll(
        &mut self,
        kind: ScrollEventKind,
        target: Option<ActiveScroll>,
    ) -> PhaseAction {
        match kind {
            ScrollEventKind::MayBegin => match self.active.take() {
                Some(previous) => PhaseAction::CancelBeforeForward(previous),
                None => PhaseAction::Pass,
            },
            ScrollEventKind::Began => {
                let previous = self.active.take();
                self.active = target;
                match previous {
                    Some(previous) => PhaseAction::CancelBeforeForward(previous),
                    None => PhaseAction::Pass,
                }
            }
            ScrollEventKind::Changed | ScrollEventKind::Stationary => {
                if self.active.is_none() {
                    self.active = target;
                }
                PhaseAction::Pass
            }
            ScrollEventKind::Ended | ScrollEventKind::Cancelled => {
                self.active = None;
                PhaseAction::Pass
            }
            ScrollEventKind::Momentum | ScrollEventKind::Discrete => match self.active.take() {
                Some(previous) => PhaseAction::CancelBeforeForward(previous),
                None => PhaseAction::Pass,
            },
        }
    }

    pub fn on_mouse_down(&mut self) -> PhaseAction {
        match self.active.take() {
            Some(previous) => PhaseAction::CancelBeforeForward(previous),
            None => PhaseAction::Pass,
        }
    }

    pub fn on_window_inactive(&mut self, window: u64) -> PhaseAction {
        if self.active.is_some_and(|active| active.window == window) {
            return match self.active.take() {
                Some(previous) => PhaseAction::CancelBeforeForward(previous),
                None => PhaseAction::Pass,
            };
        }
        PhaseAction::Pass
    }

    pub fn on_cancel_active(&mut self) -> PhaseAction {
        match self.active.take() {
            Some(previous) => PhaseAction::CancelBeforeForward(previous),
            None => PhaseAction::Pass,
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};
    use std::sync::OnceLock;

    use block2::RcBlock;
    use objc2::rc::{Retained, Weak as ObjcWeak};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};
    use objc2_app_kit::{NSEvent, NSEventPhase, NSEventType};
    use objc2_core_foundation::CGPoint;
    use objc2_core_graphics::{CGEvent, CGEventField, CGScrollEventUnit};
    use objc2_foundation::{NSPoint, NSRect, NSString};

    use super::{ActiveScroll, PhaseAction, ScrollPhaseGuard, classify_phases};
    use crate::page_swipe::phase_of;

    const CG_SCROLL_PHASE_CANCELLED: i64 = 8;
    const CG_MOMENTUM_PHASE_NONE: i64 = 0;
    const CG_EVENT_WINDOW_NUMBER_FIELD: u32 = 51;

    struct TrackedView {
        id: ActiveScroll,
        view: ObjcWeak<AnyObject>,
        location: NSPoint,
    }

    #[derive(Default)]
    struct State {
        guard: ScrollPhaseGuard,
        tracked: Option<TrackedView>,
        sending_cancel: Cell<bool>,
    }

    thread_local! {
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    struct CancelDepthGuard;

    impl Drop for CancelDepthGuard {
        fn drop(&mut self) {
            STATE.with(|state| {
                state.borrow().sending_cancel.set(false);
            });
        }
    }

    fn set_window_location(event: &CGEvent, location: CGPoint) {
        type SetWindowLocationFn = unsafe extern "C" fn(*const c_void, CGPoint);
        static SYMBOL: OnceLock<Option<SetWindowLocationFn>> = OnceLock::new();
        let func = *SYMBOL.get_or_init(|| unsafe {
            let ptr = libc::dlsym(libc::RTLD_DEFAULT, c"CGEventSetWindowLocation".as_ptr());
            if ptr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, SetWindowLocationFn>(ptr))
            }
        });
        if let Some(func) = func {
            unsafe {
                func(std::ptr::from_ref(event).cast(), location);
            }
        }
    }

    fn primary_screen_height() -> Option<f64> {
        unsafe {
            let screens: Option<Retained<AnyObject>> = msg_send![class!(NSScreen), screens];
            let first: Option<Retained<AnyObject>> = msg_send![&*screens?, firstObject];
            let frame: NSRect = msg_send![&*first?, frame];
            Some(frame.size.height)
        }
    }

    fn is_main_thread() -> bool {
        unsafe { msg_send![class!(NSThread), isMainThread] }
    }

    pub(super) fn build_cancel_scroll_cgevent(
        window_number: isize,
        screen_point: NSPoint,
        window_top_left: CGPoint,
    ) -> Option<Retained<NSEvent>> {
        let cg = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, 0, 0, 0)?;
        let flipped_y = primary_screen_height()
            .map(|height| height - screen_point.y)
            .unwrap_or(screen_point.y);
        CGEvent::set_location(Some(&cg), CGPoint::new(screen_point.x, flipped_y));
        CGEvent::set_integer_value_field(Some(&cg), CGEventField::ScrollWheelEventIsContinuous, 1);
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::ScrollWheelEventScrollPhase,
            CG_SCROLL_PHASE_CANCELLED,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::ScrollWheelEventMomentumPhase,
            CG_MOMENTUM_PHASE_NONE,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::ScrollWheelEventPointDeltaAxis1,
            0,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::ScrollWheelEventPointDeltaAxis2,
            0,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField(CG_EVENT_WINDOW_NUMBER_FIELD),
            window_number as i64,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::MouseEventWindowUnderMousePointer,
            window_number as i64,
        );
        CGEvent::set_integer_value_field(
            Some(&cg),
            CGEventField::MouseEventWindowUnderMousePointerThatCanHandleThisEvent,
            window_number as i64,
        );
        set_window_location(&cg, window_top_left);
        let event = NSEvent::eventWithCGEvent(&cg)?;
        if event.phase() != NSEventPhase::Cancelled
            || event.momentumPhase() != NSEventPhase::empty()
        {
            return None;
        }
        Some(event)
    }

    pub(super) fn build_cancel_scroll_event(
        window: &AnyObject,
        location_in_window: NSPoint,
    ) -> Option<Retained<NSEvent>> {
        let window_number: isize = unsafe { msg_send![window, windowNumber] };
        let screen_point: NSPoint =
            unsafe { msg_send![window, convertPointToScreen: location_in_window] };
        let frame: NSRect = unsafe { msg_send![window, frame] };
        let window_top_left = CGPoint::new(
            location_in_window.x,
            (frame.size.height - location_in_window.y).max(0.0),
        );
        build_cancel_scroll_cgevent(window_number, screen_point, window_top_left)
    }

    fn deliver_cancel(tracked: TrackedView) {
        if !is_main_thread() {
            return;
        }
        let Some(view) = tracked.view.load() else {
            return;
        };
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
        let Some(window) = window else {
            return;
        };
        let Some(cancel_event) = build_cancel_scroll_event(&window, tracked.location) else {
            return;
        };
        let already_sending = STATE.with(|state| state.borrow().sending_cancel.replace(true));
        if already_sending {
            return;
        }
        let _depth = CancelDepthGuard;
        unsafe {
            let _: () = msg_send![&*view, scrollWheel: &*cancel_event];
        }
    }

    fn chromium_page_view_under(
        event: &NSEvent,
    ) -> Option<(Retained<AnyObject>, Retained<AnyObject>, NSPoint)> {
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![event, window] };
        let window = window?;
        let location = event.locationInWindow();
        unsafe {
            let content: Option<Retained<AnyObject>> = msg_send![&*window, contentView];
            let content = content?;
            let frame: Option<Retained<AnyObject>> = msg_send![&*content, superview];
            let local: NSPoint = match frame {
                Some(frame) => {
                    let nothing: *const AnyObject = ptr::null();
                    msg_send![&*frame, convertPoint: location, fromView: nothing]
                }
                None => location,
            };
            let mut view: Option<Retained<AnyObject>> = msg_send![&*content, hitTest: local];
            while let Some(current) = view {
                let class = (*current).class().name().to_string_lossy();
                if class.contains("RenderWidgetHostView") {
                    return Some((current, window, location));
                }
                let responds: Bool = msg_send![&*current, respondsToSelector: sel!(superview)];
                if !responds.as_bool() {
                    return None;
                }
                view = msg_send![&*current, superview];
            }
            None
        }
    }

    fn handle_event(event: &NSEvent) {
        let sending = STATE.with(|state| state.borrow().sending_cancel.get());
        if sending {
            return;
        }
        let kind = event.r#type();
        if matches!(
            kind,
            NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown
        ) {
            let pending = STATE.with(|state| {
                let mut state = state.borrow_mut();
                match state.guard.on_mouse_down() {
                    PhaseAction::CancelBeforeForward(_) => state.tracked.take(),
                    PhaseAction::Pass => None,
                }
            });
            if let Some(tracked) = pending {
                deliver_cancel(tracked);
            }
            return;
        }
        if kind != NSEventType::ScrollWheel {
            return;
        }
        let scroll_kind =
            classify_phases(phase_of(event.phase().0), phase_of(event.momentumPhase().0));
        let needs_lookup =
            STATE.with(|state| state.borrow().guard.needs_target_lookup(scroll_kind));
        let found = if needs_lookup {
            chromium_page_view_under(event)
        } else {
            None
        };
        let event_window: Option<Retained<AnyObject>> = unsafe { msg_send![event, window] };
        let event_window_id = event_window
            .as_deref()
            .map(|window| std::ptr::from_ref(window) as usize as u64);
        let event_location = event.locationInWindow();
        let pending = STATE.with(|state| {
            let mut state = state.borrow_mut();
            let target = found.as_ref().map(|(view, window, _)| ActiveScroll {
                view: std::ptr::from_ref(&**view) as usize as u64,
                window: std::ptr::from_ref(&**window) as usize as u64,
            });
            let mut previous_tracked = state.tracked.take();
            let action = state.guard.on_scroll(scroll_kind, target);
            match state.guard.active() {
                Some(active_id) => {
                    if let Some((view, _, location)) = found
                        && target == Some(active_id)
                    {
                        state.tracked = Some(TrackedView {
                            id: active_id,
                            view: ObjcWeak::new(&*view),
                            location,
                        });
                    } else if previous_tracked
                        .as_ref()
                        .is_some_and(|kept| kept.id == active_id)
                        && let Some(mut kept) = previous_tracked.take()
                    {
                        if event_window_id == Some(kept.id.window) {
                            kept.location = event_location;
                        }
                        state.tracked = Some(kept);
                    }
                }
                None => {
                    state.tracked = None;
                }
            }
            match action {
                PhaseAction::CancelBeforeForward(expected) => {
                    previous_tracked.filter(|tracked| tracked.id == expected)
                }
                PhaseAction::Pass => None,
            }
        });
        if let Some(tracked) = pending {
            deliver_cancel(tracked);
        }
    }

    pub(super) fn cancel_active() {
        let sending = STATE.with(|state| state.borrow().sending_cancel.get());
        if sending {
            return;
        }
        let pending = STATE.with(|state| {
            let mut state = state.borrow_mut();
            match state.guard.on_cancel_active() {
                PhaseAction::CancelBeforeForward(_) => state.tracked.take(),
                PhaseAction::Pass => None,
            }
        });
        if let Some(tracked) = pending {
            deliver_cancel(tracked);
        }
    }

    fn cancel_for_window(window: *mut AnyObject) {
        if window.is_null() {
            return;
        }
        let window_id = window as usize as u64;
        let pending = STATE.with(|state| {
            let mut state = state.borrow_mut();
            match state.guard.on_window_inactive(window_id) {
                PhaseAction::CancelBeforeForward(_) => state.tracked.take(),
                PhaseAction::Pass => None,
            }
        });
        if let Some(tracked) = pending {
            deliver_cancel(tracked);
        }
    }

    fn observe_notification(name: &str, block: RcBlock<dyn Fn(*mut AnyObject)>) {
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];
            let name = NSString::from_str(name);
            let nothing: *mut AnyObject = ptr::null_mut();
            let observer: Option<Retained<AnyObject>> = msg_send![
                center,
                addObserverForName: &*name,
                object: nothing,
                queue: queue,
                usingBlock: &*block
            ];
            std::mem::forget(observer);
            std::mem::forget(block);
        }
    }

    pub(super) fn install() {
        static INSTALLED: OnceLock<()> = OnceLock::new();
        if INSTALLED.set(()).is_err() {
            return;
        }
        let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
            handle_event(unsafe { event.as_ref() });
            event.as_ptr()
        });
        let mask: u64 = (1 << NSEventType::ScrollWheel.0)
            | (1 << NSEventType::LeftMouseDown.0)
            | (1 << NSEventType::RightMouseDown.0)
            | (1 << NSEventType::OtherMouseDown.0);
        let monitor: Option<Retained<AnyObject>> = unsafe {
            msg_send![class!(NSEvent), addLocalMonitorForEventsMatchingMask: mask, handler: &*handler]
        };
        std::mem::forget(monitor);
        std::mem::forget(handler);

        for name in [
            "NSApplicationDidResignActiveNotification",
            "NSApplicationDidHideNotification",
        ] {
            observe_notification(name, RcBlock::new(|_note: *mut AnyObject| cancel_active()));
        }
        for name in [
            "NSWindowDidResignKeyNotification",
            "NSWindowWillCloseNotification",
        ] {
            observe_notification(
                name,
                RcBlock::new(|note: *mut AnyObject| {
                    if note.is_null() {
                        return;
                    }
                    let window: *mut AnyObject = unsafe { msg_send![note, object] };
                    cancel_for_window(window);
                }),
            );
        }
    }
}

pub fn install() {
    #[cfg(target_os = "macos")]
    mac::install();
}

pub fn cancel_active() {
    #[cfg(target_os = "macos")]
    mac::cancel_active();
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_A: ActiveScroll = ActiveScroll {
        view: 0x1000,
        window: 0xA,
    };
    const PAGE_B: ActiveScroll = ActiveScroll {
        view: 0x2000,
        window: 0xB,
    };

    #[test]
    fn normal_trackpad_gesture_passes_without_synthetic_cancel() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::MayBegin, None),
            PhaseAction::Pass
        );
        assert!(guard.needs_target_lookup(ScrollEventKind::Began));
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(guard.active(), Some(PAGE_A));
        assert!(!guard.needs_target_lookup(ScrollEventKind::Changed));
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Changed, None),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Ended, None),
            PhaseAction::Pass
        );
        assert_eq!(guard.active(), None);
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Momentum, None),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::Pass
        );
    }

    #[test]
    fn discrete_wheel_during_active_trackpad_scroll_cancels_first() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Changed, None),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), None);
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Ended, None),
            PhaseAction::Pass
        );
    }

    #[test]
    fn late_trackpad_changed_after_cancel_rearms_for_subsequent_discrete_wheel() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert!(guard.needs_target_lookup(ScrollEventKind::Changed));
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Changed, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(guard.active(), Some(PAGE_A));
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), None);
    }

    #[test]
    fn replacement_began_or_may_begin_cancels_unended_trackpad_scroll() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_B)),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), Some(PAGE_B));
        assert_eq!(
            guard.on_scroll(ScrollEventKind::MayBegin, None),
            PhaseAction::CancelBeforeForward(PAGE_B)
        );
        assert_eq!(guard.active(), None);
    }

    #[test]
    fn orphaned_momentum_cancels_unended_trackpad_scroll() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Momentum, None),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), None);
    }

    #[test]
    fn mouse_down_and_window_deactivation_cancel_active_trackpad_scroll() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(
            guard.on_mouse_down(),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), None);

        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, Some(PAGE_A)),
            PhaseAction::Pass
        );
        assert_eq!(guard.on_window_inactive(PAGE_B.window), PhaseAction::Pass);
        assert_eq!(guard.active(), Some(PAGE_A));
        assert_eq!(
            guard.on_window_inactive(PAGE_A.window),
            PhaseAction::CancelBeforeForward(PAGE_A)
        );
        assert_eq!(guard.active(), None);
    }

    #[test]
    fn chrome_scroll_does_not_arm_page_cancel() {
        let mut guard = ScrollPhaseGuard::default();
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Began, None),
            PhaseAction::Pass
        );
        assert_eq!(guard.active(), None);
        assert_eq!(
            guard.on_scroll(ScrollEventKind::Discrete, None),
            PhaseAction::Pass
        );
        assert_eq!(guard.on_mouse_down(), PhaseAction::Pass);
        assert_eq!(guard.on_cancel_active(), PhaseAction::Pass);
    }

    #[test]
    fn phase_classification_distinguishes_discrete_momentum_and_trackpad() {
        assert_eq!(
            classify_phases(ScrollPhase::None, ScrollPhase::None),
            ScrollEventKind::Discrete
        );
        assert_eq!(
            classify_phases(ScrollPhase::None, ScrollPhase::Changed),
            ScrollEventKind::Momentum
        );
        assert_eq!(
            classify_phases(ScrollPhase::Began, ScrollPhase::None),
            ScrollEventKind::Began
        );
        assert_eq!(
            classify_phases(ScrollPhase::Ended, ScrollPhase::None),
            ScrollEventKind::Ended
        );
        assert_eq!(
            classify_phases(ScrollPhase::Cancelled, ScrollPhase::None),
            ScrollEventKind::Cancelled
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cancel_event_has_continuous_cancelled_phase_and_zero_deltas() {
        use objc2_app_kit::{NSEventPhase, NSEventType};
        use objc2_core_foundation::CGPoint;
        use objc2_foundation::NSPoint;

        let event = mac::build_cancel_scroll_cgevent(
            42,
            NSPoint::new(300.0, 400.0),
            CGPoint::new(120.0, 240.0),
        )
        .expect("cancel scroll NSEvent");
        assert_eq!(event.r#type(), NSEventType::ScrollWheel);
        assert_eq!(event.phase(), NSEventPhase::Cancelled);
        assert_eq!(event.momentumPhase(), NSEventPhase::empty());
        assert!(event.hasPreciseScrollingDeltas());
        assert_eq!(event.scrollingDeltaX(), 0.0);
        assert_eq!(event.scrollingDeltaY(), 0.0);
        assert_eq!(event.windowNumber(), 42);
    }
}
