use super::{FrameSource, MacWindowState, frame_drawable, gesture_present, native_views};
use crate::renderer::{DeferredPresent, DeferredPresentReady};
use dispatch2::{
    _dispatch_source_type_data_add, DispatchObject, DispatchQueue, DispatchRetained, DispatchSource,
};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    ffi::c_void,
    mem,
    rc::{Rc, Weak},
    sync::Arc,
};

pub(super) trait Pending {
    fn is_ready(&self) -> bool;
}

pub(super) trait Supersedes {
    fn over(self, older: Self) -> Self;
}

impl Pending for DeferredPresent {
    fn is_ready(&self) -> bool {
        DeferredPresent::is_ready(self)
    }
}

pub(super) struct DeferredPresents<P, L> {
    pending: VecDeque<(P, L)>,
    presented: u64,
    superseded: u64,
}

impl<P, L> Default for DeferredPresents<P, L> {
    fn default() -> Self {
        Self {
            pending: VecDeque::new(),
            presented: 0,
            superseded: 0,
        }
    }
}

impl<P: Pending, L: Supersedes> DeferredPresents<P, L> {
    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn presented(&self) -> u64 {
        self.presented
    }

    pub(super) fn superseded(&self) -> u64 {
        self.superseded
    }

    pub(super) fn push(&mut self, present: P, layout: L) {
        self.pending.push_back((present, layout));
    }

    pub(super) fn take_ready(&mut self) -> Option<(P, L)> {
        let newest = self
            .pending
            .iter()
            .rposition(|(present, _)| present.is_ready())?;
        let mut taken = self.pending.drain(..=newest);
        let (mut present, mut layout) = taken.next()?;
        for (newer_present, newer_layout) in taken {
            drop(mem::replace(&mut present, newer_present));
            layout = newer_layout.over(layout);
            self.superseded += 1;
        }
        self.presented += 1;
        Some((present, layout))
    }

    pub(super) fn supersede_all(&mut self, layout: L) -> L {
        let mut older: Option<L> = None;
        for (present, pending_layout) in self.pending.drain(..) {
            drop(present);
            older = Some(match older {
                Some(older) => pending_layout.over(older),
                None => pending_layout,
            });
            self.superseded += 1;
        }
        match older {
            Some(older) => layout.over(older),
            None => layout,
        }
    }

    pub(super) fn clear(&mut self) {
        self.pending.clear();
    }
}

pub(super) struct DeferredPresentDelivery {
    source: DispatchRetained<DispatchSource>,
    window_state: *const Mutex<MacWindowState>,
}

impl DeferredPresentDelivery {
    pub(super) fn new(window_state: Weak<Mutex<MacWindowState>>) -> Self {
        let window_state = Weak::into_raw(window_state);
        let source = unsafe {
            let source = DispatchSource::new(
                &raw const _dispatch_source_type_data_add as *mut _,
                0,
                0,
                Some(DispatchQueue::main()),
            );
            source.set_context(window_state as *mut c_void);
            source.set_event_handler_f(present_ready_frame);
            source.resume();
            source
        };
        Self {
            source,
            window_state,
        }
    }

    pub(super) fn ready(&self) -> DeferredPresentReady {
        let source = self.source.clone();
        Arc::new(move || source.merge_data(1))
    }
}

impl Drop for DeferredPresentDelivery {
    fn drop(&mut self) {
        self.source.cancel();
        drop(unsafe { Weak::from_raw(self.window_state) });
    }
}

extern "C" fn present_ready_frame(context: *mut c_void) {
    let window_state =
        mem::ManuallyDrop::new(unsafe { Weak::from_raw(context as *const Mutex<MacWindowState>) });
    if let Some(window_state) = window_state.upgrade() {
        present_ready(&window_state);
    }
}

fn present_ready(window_state: &Rc<Mutex<MacWindowState>>) {
    let mut lock = window_state.lock();
    let Some((present, layout)) = lock.deferred_presents.take_ready() else {
        return;
    };
    let gesture_started = layout.gesture_started;
    let presented_with_transaction = lock.renderer.presents_with_transaction();
    lock.renderer.set_presents_with_transaction(true);
    drop(lock);
    frame_drawable::in_transaction(|| {
        present.present();
        native_views::apply_layout(window_state, layout);
    });
    frame_drawable::flush_transaction();
    let (metal_frames, in_gesture, wake_non_gesture) = {
        let mut lock = window_state.lock();
        let metal_frames = match &lock.frame_source {
            FrameSource::Metal(metal_frames) => Some(metal_frames.clone()),
            FrameSource::DisplayLink(_) => None,
        };
        let in_gesture = metal_frames
            .as_ref()
            .is_some_and(|frames| frames.is_in_gesture_mode());
        let keep_transactional = presented_with_transaction || in_gesture;
        lock.renderer
            .set_presents_with_transaction(keep_transactional);
        let wake_non_gesture = !in_gesture
            && lock.unpresented_frames > 0
            && !lock.closed.load(std::sync::atomic::Ordering::Acquire)
            && !lock.keeps_drawables_parked();
        let executor = wake_non_gesture.then(|| {
            lock.unpresented_frames = 1;
            lock.foreground_executor.clone()
        });
        (metal_frames, in_gesture, executor)
    };
    if let (Some(metal_frames), Some(started)) = (&metal_frames, gesture_started) {
        metal_frames.record_deferred_gesture_present(started);
    }
    if in_gesture && let Some(metal_frames) = &metal_frames {
        gesture_present::present_if_due(window_state, metal_frames);
    } else if let Some(executor) = wake_non_gesture {
        let weak = Rc::downgrade(window_state);
        executor
            .spawn(async move {
                if let Some(window_state) = weak.upgrade() {
                    let mut lock = window_state.lock();
                    if let Some(mut callback) = lock.request_frame_callback.take() {
                        drop(lock);
                        callback(gpui::RequestFrameOptions {
                            require_presentation: true,
                            signal_source: gpui::FrameRequestSource::NativeCallback,
                            ..Default::default()
                        });
                        window_state.lock().request_frame_callback = Some(callback);
                        native_views::check_pointer_after_frame(&window_state);
                    }
                }
            })
            .detach();
    }
    native_views::check_pointer_after_frame(window_state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Frame {
        number: u32,
        ready: Rc<Cell<bool>>,
        presented: Rc<Cell<Vec<u32>>>,
    }

    impl Frame {
        fn present(self) {
            let mut presented = self.presented.take();
            presented.push(self.number);
            self.presented.set(presented);
        }
    }

    impl Pending for Frame {
        fn is_ready(&self) -> bool {
            self.ready.get()
        }
    }

    #[derive(Debug, PartialEq)]
    struct Placements(Vec<u32>);

    impl Supersedes for Placements {
        fn over(self, older: Self) -> Self {
            let mut placements = older.0;
            placements.extend(self.0);
            Placements(placements)
        }
    }

    type Readies = Vec<Rc<Cell<bool>>>;
    type Presented = Rc<Cell<Vec<u32>>>;

    fn frames(count: u32) -> (Vec<Frame>, Readies, Presented) {
        let presented = Rc::new(Cell::new(Vec::new()));
        let readies = (0..count)
            .map(|_| Rc::new(Cell::new(false)))
            .collect::<Vec<_>>();
        let frames = readies
            .iter()
            .enumerate()
            .map(|(index, ready)| Frame {
                number: index as u32 + 1,
                ready: ready.clone(),
                presented: presented.clone(),
            })
            .collect();
        (frames, readies, presented)
    }

    #[test]
    fn each_layout_presents_with_its_own_frame_in_order() {
        let (frames, readies, presented) = frames(3);
        let mut queue = DeferredPresents::default();
        for frame in frames {
            let number = frame.number;
            queue.push(frame, Placements(vec![number]));
        }
        assert!(
            queue.take_ready().is_none(),
            "nothing presents before the GPU schedules it"
        );
        for (ready, expected) in readies.iter().zip(1..) {
            ready.set(true);
            let (frame, layout) = queue.take_ready().expect("the scheduled frame");
            assert_eq!(layout, Placements(vec![expected]));
            frame.present();
            assert!(queue.take_ready().is_none());
        }
        assert_eq!(presented.take(), vec![1, 2, 3]);
        assert_eq!((queue.presented(), queue.superseded()), (3, 0));
        assert!(queue.is_empty());
    }

    #[test]
    fn a_newer_ready_frame_drops_the_older_ones_and_keeps_their_layouts() {
        let (frames, readies, presented) = frames(3);
        let mut queue = DeferredPresents::default();
        for frame in frames {
            let number = frame.number;
            queue.push(frame, Placements(vec![number]));
        }
        readies[0].set(true);
        readies[1].set(true);
        let (frame, layout) = queue.take_ready().expect("the newest scheduled frame");
        assert_eq!(frame.number, 2);
        assert_eq!(layout, Placements(vec![1, 2]));
        frame.present();
        assert_eq!(queue.len(), 1);
        assert_eq!((queue.presented(), queue.superseded()), (1, 1));
        let layout = queue.supersede_all(Placements(vec![4]));
        assert_eq!(layout, Placements(vec![3, 4]));
        assert!(queue.is_empty());
        readies[2].set(true);
        assert!(queue.take_ready().is_none());
        assert_eq!(presented.take(), vec![2]);
        assert_eq!((queue.presented(), queue.superseded()), (1, 2));
    }

    #[test]
    fn a_cleared_queue_presents_nothing_once_its_frames_are_scheduled() {
        let (frames, readies, presented) = frames(2);
        let mut queue = DeferredPresents::default();
        for frame in frames {
            queue.push(frame, Placements(Vec::new()));
        }
        queue.clear();
        for ready in &readies {
            ready.set(true);
        }
        assert!(queue.take_ready().is_none());
        assert!(presented.take().is_empty());
    }
}
