use std::sync::Arc;

pub type OnChange = Box<dyn Fn(Vec<String>) + Send + Sync>;

pub fn resolved(path: &str) -> String {
    std::fs::canonicalize(path)
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| path.trim_end_matches('/').to_owned())
}

pub fn touches(changed: &str, root: &str) -> bool {
    changed == root
        || changed
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
        || root
            .strip_prefix(changed)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Root {
    watched: String,
    real: String,
    stream: String,
}

impl Root {
    fn new(watched: String) -> Root {
        let (stream, real) = existing_ancestor(watched.trim_end_matches('/'));
        Root {
            stream,
            real,
            watched,
        }
    }
}

fn existing_ancestor(path: &str) -> (String, String) {
    let full = std::path::Path::new(path);
    let mut at = full;
    while std::fs::symlink_metadata(at).is_err() {
        match at.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => at = parent,
            _ => break,
        }
    }
    let stream = resolved(&at.to_string_lossy());
    let rest = full.strip_prefix(at).unwrap_or(std::path::Path::new(""));
    let real = if rest.as_os_str().is_empty() {
        stream.clone()
    } else {
        std::path::Path::new(&stream)
            .join(rest)
            .to_string_lossy()
            .into_owned()
    };
    (stream, real)
}

fn stream_paths(roots: &[Root]) -> Vec<String> {
    let mut paths: Vec<String> = roots.iter().map(|r| r.stream.clone()).collect();
    paths.sort();
    paths.dedup();
    paths
}

const MUST_SCAN_SUB_DIRS: u32 = 0x0000_0001;
const ROOT_CHANGED: u32 = 0x20;
const MOUNT: u32 = 0x40;
const UNMOUNT: u32 = 0x80;
const REANCHOR_FLAGS: u32 = ROOT_CHANGED | MOUNT | UNMOUNT;
const PASS_THROUGH_FLAGS: u32 = MUST_SCAN_SUB_DIRS | REANCHOR_FLAGS;

fn hits(roots: &[Root], changed: &[(String, u32)]) -> Vec<String> {
    roots
        .iter()
        .filter(|root| {
            let waiting_for_root = root.stream != root.real;
            changed.iter().any(|(path, flags)| {
                let path = path.trim_end_matches('/');
                if !touches(path, &root.real) {
                    return false;
                }
                if waiting_for_root
                    && root
                        .real
                        .strip_prefix(path)
                        .is_some_and(|rest| rest.starts_with('/'))
                {
                    return (flags & PASS_THROUGH_FLAGS) != 0
                        || std::fs::symlink_metadata(&root.real).is_ok();
                }
                true
            })
        })
        .map(|root| root.watched.clone())
        .collect()
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2_foundation::{NSArray, NSString};
    use parking_lot::Mutex;
    use std::ffi::{CStr, c_char, c_void};

    type Stream = *mut c_void;
    type Queue = *mut c_void;
    type Callback = extern "C" fn(Stream, *mut c_void, usize, *mut c_void, *const u32, *const u64);
    type Work = extern "C" fn(*mut c_void);

    #[repr(C)]
    struct DispatchQueue {
        _opaque: [u8; 0],
    }

    #[repr(C)]
    struct Context {
        version: isize,
        info: *mut c_void,
        retain: *const c_void,
        release: *const c_void,
        copy_description: *const c_void,
    }

    const SINCE_NOW: u64 = u64::MAX;
    const NO_DEFER: u32 = 0x02;
    const WATCH_ROOT: u32 = 0x04;
    const FILE_EVENTS: u32 = 0x10;
    const LATENCY: f64 = 0.2;

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSEventStreamCreate(
            allocator: *const c_void,
            callback: Callback,
            context: *mut Context,
            paths: *const c_void,
            since: u64,
            latency: f64,
            flags: u32,
        ) -> Stream;
        fn FSEventStreamSetDispatchQueue(stream: Stream, queue: Queue);
        fn FSEventStreamStart(stream: Stream) -> u8;
        fn FSEventStreamStop(stream: Stream);
        fn FSEventStreamInvalidate(stream: Stream);
        fn FSEventStreamRelease(stream: Stream);
        fn FSEventStreamGetLatestEventId(stream: Stream) -> u64;
    }

    unsafe extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> Queue;
        fn dispatch_async_f(queue: *const DispatchQueue, context: *mut c_void, work: Work);
        fn dispatch_sync_f(queue: *const DispatchQueue, context: *mut c_void, work: Work);
        fn dispatch_release(object: *mut c_void);
    }

    struct Inner {
        queue: usize,
        on_change: OnChange,
        state: Mutex<State>,
    }

    struct State {
        stream: usize,
        last_event: u64,
        roots: Vec<Root>,
    }

    pub struct FolderWatcher {
        inner: *const Inner,
    }

    unsafe impl Send for FolderWatcher {}
    unsafe impl Sync for FolderWatcher {}

    type Job = Box<dyn FnOnce(&Inner) + Send>;

    struct Posted {
        inner: *const Inner,
        job: Job,
    }

    thread_local! {
        static ON_QUEUE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn on_queue<T>(run: impl FnOnce() -> T) -> T {
        let was = ON_QUEUE.with(|q| q.replace(true));
        let out = run();
        ON_QUEUE.with(|q| q.set(was));
        out
    }

    extern "C" fn run_posted(context: *mut c_void) {
        let posted = unsafe { Box::from_raw(context as *mut Posted) };
        let inner = unsafe { &*posted.inner };
        on_queue(|| (posted.job)(inner));
    }

    extern "C" fn release_inner(context: *mut c_void) {
        drop(unsafe { Arc::from_raw(context as *const Inner) });
    }

    extern "C" fn changed(
        _stream: Stream,
        info: *mut c_void,
        count: usize,
        paths: *mut c_void,
        flags: *const u32,
        _ids: *const u64,
    ) {
        if info.is_null() || paths.is_null() {
            return;
        }
        let inner = unsafe { &*(info as *const Inner) };
        let paths = paths as *const *const c_char;
        let changed: Vec<(String, u32)> = (0..count)
            .filter_map(|i| {
                let path = unsafe { *paths.add(i) };
                (!path.is_null()).then(|| {
                    let flag = if flags.is_null() {
                        0
                    } else {
                        unsafe { *flags.add(i) }
                    };
                    (
                        unsafe { CStr::from_ptr(path) }
                            .to_string_lossy()
                            .into_owned(),
                        flag,
                    )
                })
            })
            .collect();
        let needs_reanchor = changed
            .iter()
            .any(|(_, flag)| (*flag & REANCHOR_FLAGS) != 0);
        let hit = {
            let mut state = inner.state.lock();
            let ancestor_moved = state.roots.iter().any(|root| {
                root.stream != root.real
                    && changed.iter().any(|(path, _)| {
                        let path = path.trim_end_matches('/');
                        root.real
                            .strip_prefix(path)
                            .is_some_and(|rest| rest.starts_with('/'))
                    })
            });
            let hit = hits(&state.roots, &changed);
            if (needs_reanchor || ancestor_moved) && !state.roots.is_empty() {
                let next: Vec<Root> = state
                    .roots
                    .iter()
                    .map(|r| Root::new(r.watched.clone()))
                    .collect();
                let same = next
                    .iter()
                    .map(|r| (&r.real, &r.stream))
                    .eq(state.roots.iter().map(|r| (&r.real, &r.stream)));
                if !same && restart(inner, &mut state, &next) {
                    state.roots = next;
                }
            }
            hit
        };
        if !hit.is_empty() {
            on_queue(|| (inner.on_change)(hit));
        }
    }

    fn stop_stream(state: &mut State) {
        if state.stream == 0 {
            return;
        }
        let stream = state.stream as Stream;
        unsafe {
            let latest = FSEventStreamGetLatestEventId(stream);
            if latest != 0 {
                state.last_event = latest;
            }
            FSEventStreamStop(stream);
            FSEventStreamInvalidate(stream);
            FSEventStreamRelease(stream);
        }
        state.stream = 0;
    }

    fn restart(inner: &Inner, state: &mut State, roots: &[Root]) -> bool {
        if roots.is_empty() {
            stop_stream(state);
            return true;
        }
        let since = if state.stream != 0 {
            let latest = unsafe { FSEventStreamGetLatestEventId(state.stream as Stream) };
            if latest != 0 {
                latest
            } else {
                state.last_event
            }
        } else {
            state.last_event
        };
        let names: Vec<_> = stream_paths(roots)
            .iter()
            .map(|path| NSString::from_str(path))
            .collect();
        let array = NSArray::from_retained_slice(&names);
        let mut context = Context {
            version: 0,
            info: inner as *const Inner as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let stream = unsafe {
            FSEventStreamCreate(
                std::ptr::null(),
                changed,
                &mut context,
                &*array as *const NSArray<NSString> as *const c_void,
                since,
                LATENCY,
                FILE_EVENTS | WATCH_ROOT | NO_DEFER,
            )
        };
        if stream.is_null() {
            return false;
        }
        unsafe {
            FSEventStreamSetDispatchQueue(stream, inner.queue as Queue);
            if FSEventStreamStart(stream) == 0 {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                return false;
            }
        }
        stop_stream(state);
        state.stream = stream as usize;
        true
    }

    impl FolderWatcher {
        pub fn new(on_change: OnChange) -> FolderWatcher {
            let queue = unsafe {
                dispatch_queue_create(c"ardia.shared-folders.watch".as_ptr(), std::ptr::null())
            };
            let inner = Arc::new(Inner {
                queue: queue as usize,
                on_change,
                state: Mutex::new(State {
                    stream: 0,
                    last_event: SINCE_NOW,
                    roots: Vec::new(),
                }),
            });
            FolderWatcher {
                inner: Arc::into_raw(inner),
            }
        }

        fn post(&self, wait: bool, job: impl FnOnce(&Inner) + Send + 'static) {
            let inner = unsafe { &*self.inner };
            if inner.queue == 0 {
                return;
            }
            let posted = Box::into_raw(Box::new(Posted {
                inner: self.inner,
                job: Box::new(job),
            })) as *mut c_void;
            unsafe {
                if wait {
                    dispatch_sync_f(inner.queue as *const DispatchQueue, posted, run_posted);
                } else {
                    dispatch_async_f(inner.queue as *const DispatchQueue, posted, run_posted);
                }
            }
        }

        pub fn watch(&self, paths: Vec<String>) {
            self.post(false, move |inner| {
                let next: Vec<Root> = paths.into_iter().map(Root::new).collect();
                let mut state = inner.state.lock();
                let same = next
                    .iter()
                    .map(|r| (&r.real, &r.stream))
                    .eq(state.roots.iter().map(|r| (&r.real, &r.stream)));
                let missing = state.stream == 0 && !next.is_empty();
                if (same && !missing) || restart(inner, &mut state, &next) {
                    state.roots = next;
                }
            });
        }

        pub fn stop(&self) {
            self.post(true, |inner| {
                let mut state = inner.state.lock();
                state.roots.clear();
                stop_stream(&mut state);
            });
        }

        pub fn flush(&self) {
            self.post(true, |_| {});
        }

        pub fn watching(&self) -> bool {
            let seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let out = seen.clone();
            self.post(true, move |inner| {
                out.store(
                    inner.state.lock().stream != 0,
                    std::sync::atomic::Ordering::Release,
                )
            });
            seen.load(std::sync::atomic::Ordering::Acquire)
        }
    }

    impl Drop for FolderWatcher {
        fn drop(&mut self) {
            let queue = unsafe { &*self.inner }.queue;
            if queue == 0 {
                drop(unsafe { Arc::from_raw(self.inner) });
                return;
            }
            if ON_QUEUE.with(|q| q.get()) {
                let inner = unsafe { &*self.inner };
                let mut state = inner.state.lock();
                state.roots.clear();
                stop_stream(&mut state);
                drop(state);
                unsafe {
                    dispatch_async_f(
                        queue as *const DispatchQueue,
                        self.inner as *mut c_void,
                        release_inner,
                    )
                };
            } else {
                self.stop();
                drop(unsafe { Arc::from_raw(self.inner) });
            }
            unsafe { dispatch_release(queue as *mut c_void) };
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    pub struct FolderWatcher;

    impl FolderWatcher {
        pub fn new(_on_change: OnChange) -> FolderWatcher {
            FolderWatcher
        }

        pub fn watch(&self, _paths: Vec<String>) {}

        pub fn stop(&self) {}

        pub fn flush(&self) {}

        pub fn watching(&self) -> bool {
            false
        }
    }
}

pub use platform::FolderWatcher;

#[cfg(test)]
pub(crate) const EVENT_CEILING: std::time::Duration = std::time::Duration::from_secs(90);

#[cfg(test)]
pub(crate) fn write_until_seen(
    mut write: impl FnMut(u64),
    mut seen: impl FnMut() -> bool,
    what: &str,
) {
    let started = std::time::Instant::now();
    let mut next_write = started;
    for touch in 0u64.. {
        if seen() {
            return;
        }
        assert!(
            started.elapsed() < EVENT_CEILING,
            "{what} within {EVENT_CEILING:?}"
        );
        if std::time::Instant::now() >= next_write {
            write(touch);
            next_write = std::time::Instant::now() + std::time::Duration::from_millis(250);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_change_matches_its_root_its_children_and_its_parents() {
        assert!(touches("/a/b", "/a/b"));
        assert!(touches("/a/b/c.webloc", "/a/b"));
        assert!(touches("/a", "/a/b"));
        assert!(!touches("/a/bc", "/a/b"));
        assert!(!touches("/a/b", "/a/bc"));
        let roots = vec![Root {
            watched: "/w/x".into(),
            real: "/r/x".into(),
            stream: "/r/x".into(),
        }];
        assert_eq!(
            hits(&roots, &[("/r/x/one".into(), 0)]),
            vec!["/w/x".to_owned()]
        );
        assert!(hits(&roots, &[("/r/y".into(), 0)]).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn writing_into_a_watched_folder_reports_that_folder() {
        let dir = std::env::temp_dir().join(format!("ardia-watch-{}", std::process::id()));
        let folder = dir.join("Shared");
        std::fs::create_dir_all(&folder).unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let watcher = FolderWatcher::new(Box::new(move |paths| {
            let _ = tx.lock().send(paths);
        }));
        let watched = folder.to_str().unwrap().to_owned();
        watcher.watch(vec![watched.clone()]);
        assert!(watcher.watching());
        let mut got = None;
        write_until_seen(
            |touch| std::fs::write(folder.join("a.webloc"), touch.to_string()).unwrap(),
            || {
                got = rx.try_recv().ok();
                got.is_some()
            },
            "an event for the watched folder",
        );
        assert_eq!(got, Some(vec![watched.clone()]));
        watcher.watch(vec![watched]);
        assert!(watcher.watching());
        watcher.stop();
        assert!(!watcher.watching());
        while rx.try_recv().is_ok() {}
        std::fs::write(folder.join("b.webloc"), "y").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_folder_streams_from_its_nearest_parent_but_matches_only_itself() {
        let dir = std::env::temp_dir().join(format!("ardia-watch-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("config/plugins");
        let root = Root::new(missing.to_str().unwrap().to_owned());
        assert_eq!(root.stream, resolved(dir.to_str().unwrap()));
        assert_eq!(
            root.real,
            format!("{}/config/plugins", resolved(dir.to_str().unwrap()))
        );
        assert_eq!(stream_paths(&[root.clone(), root.clone()]).len(), 1);
        let beside = (format!("{}/session.json", root.stream), 0);
        assert!(hits(std::slice::from_ref(&root), &[beside]).is_empty());
        assert!(hits(std::slice::from_ref(&root), &[(root.stream.clone(), 0)]).is_empty());
        assert_eq!(
            hits(
                std::slice::from_ref(&root),
                &[(root.stream.clone(), MUST_SCAN_SUB_DIRS)]
            ),
            vec![missing.to_str().unwrap().to_owned()]
        );
        assert_eq!(
            hits(
                std::slice::from_ref(&root),
                &[(root.stream.clone(), ROOT_CHANGED)]
            ),
            vec![missing.to_str().unwrap().to_owned()]
        );
        let inside = (format!("{}/agent-inbox/plugin.json", root.real), 0);
        assert_eq!(
            hits(std::slice::from_ref(&root), &[inside]),
            vec![missing.to_str().unwrap().to_owned()]
        );
        std::fs::create_dir_all(&missing).unwrap();
        assert_eq!(
            hits(std::slice::from_ref(&root), &[(root.stream.clone(), 0)]),
            vec![missing.to_str().unwrap().to_owned()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn renaming_a_watched_ancestor_reanchors_before_the_leaf_appears() {
        let dir = std::env::temp_dir().join(format!("ardia-watch-reanchor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let parent = dir.join("config");
        let moved = dir.join("config-old");
        let missing = parent.join("plugins");
        std::fs::create_dir_all(&parent).unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let watcher = FolderWatcher::new(Box::new(move |paths| {
            let _ = tx.lock().send(paths);
        }));
        let watched = missing.to_str().unwrap().to_owned();
        watcher.watch(vec![watched.clone()]);
        assert!(watcher.watching());
        std::thread::sleep(Duration::from_millis(300));
        std::fs::rename(&parent, &moved).unwrap();
        let root_changed = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("root event");
        assert_eq!(root_changed, vec![watched.clone()]);
        while rx.try_recv().is_ok() {}
        std::fs::create_dir_all(missing.join("demo")).unwrap();
        let got = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("leaf event");
        assert_eq!(got, vec![watched]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn writes_beside_a_missing_folder_are_ignored_until_it_appears() {
        let dir = std::env::temp_dir().join(format!("ardia-watch-appear-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("plugins");
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let watcher = FolderWatcher::new(Box::new(move |paths| {
            let _ = tx.lock().send(paths);
        }));
        let watched = missing.to_str().unwrap().to_owned();
        watcher.watch(vec![watched.clone()]);
        assert!(watcher.watching());
        std::thread::sleep(Duration::from_millis(300));
        for n in 0..5 {
            std::fs::write(dir.join(format!("session-{n}.json")), "{}").unwrap();
        }
        assert!(rx.recv_timeout(Duration::from_millis(1200)).is_err());
        std::fs::create_dir_all(missing.join("demo")).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(10)).expect("no event");
        assert_eq!(got, vec![watched]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn creating_a_missing_ancestor_as_a_symlink_reanchors_before_the_leaf_appears() {
        let dir = std::env::temp_dir().join(format!("ardia-watch-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let base = dir.join("base");
        let elsewhere = dir.join("elsewhere");
        let missing = base.join("config/plugins");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let watcher = FolderWatcher::new(Box::new(move |paths| {
            let _ = tx.lock().send(paths);
        }));
        let watched = missing.to_str().unwrap().to_owned();
        watcher.watch(vec![watched.clone()]);
        assert!(watcher.watching());
        std::thread::sleep(Duration::from_millis(300));
        std::os::unix::fs::symlink(&elsewhere, base.join("config")).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        while rx.try_recv().is_ok() {}
        std::fs::create_dir_all(elsewhere.join("plugins/demo")).unwrap();
        let got = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("leaf event through symlink");
        assert_eq!(got, vec![watched]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
