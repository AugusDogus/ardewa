use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use sha2::{Digest, Sha256};

pub const WRITTEN_KEY: &str = "ACAppIconWritten";
pub const CUSTOM_ICON_FILE: &str = "Icon\r";
pub const WRITTEN_LIMIT: usize = 32;

const ICON_RESOURCE_TYPES: [[u8; 4]; 11] = [
    *b"icns", *b"ICN#", *b"icl8", *b"icl4", *b"il32", *b"ics#", *b"ics8", *b"ics4", *b"is32",
    *b"it32", *b"ih32",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconProbe {
    None,
    Valid(String),
    Damaged,
    Foreign,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disk {
    None,
    Ours(String),
    Foreign,
    Damaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Keep,
    Write,
    Clear,
}

pub fn step(shown: &str, disk: &Disk, chosen: bool) -> Step {
    match (shown, disk) {
        ("default", Disk::Ours(_) | Disk::Damaged) => Step::Clear,
        ("default", _) => Step::Keep,
        (_, Disk::Ours(id)) if id == shown => Step::Keep,
        (_, Disk::Ours(_) | Disk::None | Disk::Damaged) => Step::Write,
        (_, Disk::Foreign) if chosen => Step::Write,
        (_, Disk::Foreign) => Step::Keep,
    }
}

pub fn state(shown: &str, disk: &Disk) -> &'static str {
    match (shown, disk) {
        ("default", Disk::Ours(_) | Disk::Damaged) => "missing",
        (_, Disk::Foreign) => "other",
        ("default", _) => "default",
        (_, Disk::Ours(id)) if id == shown => "picked",
        _ => "missing",
    }
}

pub const ENGINE_HELPERS: &str =
    "Contents/Frameworks/Chromium Framework.framework/Versions/Current/Helpers";

pub fn alert_helpers(app: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(app.join(ENGINE_HELPERS)) else {
        return Vec::new();
    };
    let mut helpers: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with("Alerts).app"))
                && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
        })
        .collect();
    helpers.sort();
    helpers
}

pub fn helper_written_key(helper: &Path) -> String {
    let name = helper
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("helper");
    let slug: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("{WRITTEN_KEY}.{slug}")
}

pub fn custom_icon_path(bundle: &Path) -> PathBuf {
    bundle.join(CUSTOM_ICON_FILE)
}

pub fn has_custom_icon(bundle: &Path) -> bool {
    std::fs::symlink_metadata(custom_icon_path(bundle)).is_ok()
}

pub fn has_regular_custom_icon(bundle: &Path) -> bool {
    std::fs::symlink_metadata(custom_icon_path(bundle)).is_ok_and(|meta| meta.file_type().is_file())
}

fn min_legacy_icon_len(tag: &[u8]) -> Option<usize> {
    match tag {
        b"ICN#" => Some(256),
        b"icl8" => Some(1024),
        b"icl4" => Some(512),
        b"ics#" => Some(64),
        b"ics8" => Some(256),
        b"ics4" => Some(128),
        b"is32" | b"il32" | b"ih32" | b"it32" => Some(1),
        _ => None,
    }
}

const ICNS_METADATA_TYPES: [[u8; 4]; 4] = [*b"TOC ", *b"icnV", *b"name", *b"info"];

fn has_icns_image_entry(payload: &[u8]) -> bool {
    if payload.len() < 16 || !payload.starts_with(b"icns") {
        return false;
    }
    let declared = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
    if declared < 16 || declared > payload.len() {
        return false;
    }
    let icns = &payload[..declared];
    let mut offset = 8usize;
    let mut has_image = false;
    while offset + 8 <= icns.len() {
        let elem_len = u32::from_be_bytes([
            icns[offset + 4],
            icns[offset + 5],
            icns[offset + 6],
            icns[offset + 7],
        ]) as usize;
        if elem_len < 8 {
            return false;
        }
        let Some(next) = offset.checked_add(elem_len) else {
            return false;
        };
        if next > icns.len() {
            return false;
        }
        let tag = &icns[offset..offset + 4];
        if elem_len > 8 && !ICNS_METADATA_TYPES.iter().any(|meta| meta == tag) {
            has_image = true;
        }
        offset = next;
    }
    offset == icns.len() && has_image
}

const CUSTOM_ICON_RESOURCE_ID: i16 = -16455;

pub fn has_icon_resource(rsrc: &[u8]) -> bool {
    if rsrc.len() < 16 {
        return false;
    }
    let read_u32 = |at: usize| -> Option<usize> {
        let slice: [u8; 4] = rsrc.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(slice) as usize)
    };
    let read_u16 = |at: usize| -> Option<usize> {
        let slice: [u8; 2] = rsrc.get(at..at + 2)?.try_into().ok()?;
        Some(u16::from_be_bytes(slice) as usize)
    };
    let read_i16 = |at: usize| -> Option<i16> {
        let slice: [u8; 2] = rsrc.get(at..at + 2)?.try_into().ok()?;
        Some(i16::from_be_bytes(slice))
    };

    let (Some(data_off), Some(map_off), Some(data_len), Some(map_len)) =
        (read_u32(0), read_u32(4), read_u32(8), read_u32(12))
    else {
        return false;
    };
    if data_off < 16 || map_off < 16 || data_len == 0 || map_len < 30 {
        return false;
    }
    let Some(data_end) = data_off.checked_add(data_len) else {
        return false;
    };
    let Some(map_end) = map_off.checked_add(map_len) else {
        return false;
    };
    if data_end > rsrc.len() || map_end > rsrc.len() {
        return false;
    }
    if !(data_end <= map_off || map_end <= data_off) {
        return false;
    }

    let Some(type_list_rel) = read_u16(map_off + 24) else {
        return false;
    };
    let Some(name_list_rel) = read_u16(map_off + 26) else {
        return false;
    };
    if type_list_rel < 28 || name_list_rel < 28 {
        return false;
    }
    let Some(type_list_off) = map_off.checked_add(type_list_rel) else {
        return false;
    };
    let Some(name_list_off) = map_off.checked_add(name_list_rel) else {
        return false;
    };
    if name_list_off > map_end {
        return false;
    }
    let Some(num_types_minus_1) = read_i16(type_list_off) else {
        return false;
    };
    if num_types_minus_1 < 0 {
        return false;
    }
    let num_types = (num_types_minus_1 as usize) + 1;
    let Some(entries_end) = type_list_off
        .checked_add(2)
        .and_then(|start| start.checked_add(num_types.checked_mul(8)?))
    else {
        return false;
    };
    if entries_end > name_list_off {
        return false;
    }

    for i in 0..num_types {
        let entry = type_list_off + 2 + i * 8;
        let Some(tag) = rsrc.get(entry..entry + 4) else {
            return false;
        };
        if !ICON_RESOURCE_TYPES.iter().any(|known| known == tag) {
            continue;
        }
        let Some(count_minus_1) = read_i16(entry + 4) else {
            return false;
        };
        if count_minus_1 < 0 {
            continue;
        }
        let count = (count_minus_1 as usize) + 1;
        let Some(ref_list_rel) = read_u16(entry + 6) else {
            return false;
        };
        let Some(ref_list_off) = type_list_off.checked_add(ref_list_rel) else {
            return false;
        };
        let Some(refs_end) = count
            .checked_mul(12)
            .and_then(|len| ref_list_off.checked_add(len))
        else {
            return false;
        };
        if ref_list_off < entries_end || refs_end > name_list_off {
            continue;
        }
        for j in 0..count {
            let ref_entry = ref_list_off + j * 12;
            if read_i16(ref_entry) != Some(CUSTOM_ICON_RESOURCE_ID) {
                continue;
            }
            let Some(off_bytes) = rsrc.get(ref_entry + 5..ref_entry + 8) else {
                continue;
            };
            let rel_data_off = ((off_bytes[0] as usize) << 16)
                | ((off_bytes[1] as usize) << 8)
                | (off_bytes[2] as usize);
            let Some(res_len_off) = data_off.checked_add(rel_data_off) else {
                continue;
            };
            let Some(res_len) = read_u32(res_len_off) else {
                continue;
            };
            let Some(res_end) = res_len_off
                .checked_add(4)
                .and_then(|start| start.checked_add(res_len))
            else {
                continue;
            };
            if res_len == 0 || res_end > data_end {
                continue;
            }
            let payload = &rsrc[res_len_off + 4..res_end];
            if tag == b"icns" {
                if has_icns_image_entry(payload) {
                    return true;
                }
            } else if min_legacy_icon_len(tag).is_some_and(|min| payload.len() >= min) {
                return true;
            }
        }
    }
    false
}

pub fn probe_icon(bundle: &Path) -> IconProbe {
    let file = custom_icon_path(bundle);
    let meta = match std::fs::symlink_metadata(&file) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return IconProbe::None,
        Err(_) => return IconProbe::Foreign,
    };
    if !meta.file_type().is_file() {
        return IconProbe::Foreign;
    }
    let mut fork = file.into_os_string();
    fork.push("/..namedfork/rsrc");
    let bytes = match std::fs::read(fork) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return IconProbe::Damaged,
        Err(_) => return IconProbe::Foreign,
    };
    if !has_icon_resource(&bytes) {
        return IconProbe::Damaged;
    }
    let digest = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    IconProbe::Valid(digest)
}

pub fn fingerprint(bundle: &Path) -> Option<String> {
    match probe_icon(bundle) {
        IconProbe::Valid(digest) => Some(digest),
        _ => None,
    }
}

pub fn disk_of_probe(probe: &IconProbe, written: &[(String, String)]) -> Disk {
    match probe {
        IconProbe::None => Disk::None,
        IconProbe::Damaged => Disk::Damaged,
        IconProbe::Foreign => Disk::Foreign,
        IconProbe::Valid(current) => disk_of(Some(current.as_str()), written),
    }
}

pub fn disk_of(fingerprint: Option<&str>, written: &[(String, String)]) -> Disk {
    let Some(current) = fingerprint else {
        return Disk::None;
    };
    match written.iter().rev().find(|(fp, _)| fp == current) {
        Some((_, id)) => Disk::Ours(id.clone()),
        None => Disk::Foreign,
    }
}

pub fn remembered(
    written: &[(String, String)],
    fingerprint: &str,
    id: &str,
) -> Vec<(String, String)> {
    let mut kept: Vec<(String, String)> = written
        .iter()
        .filter(|(fp, _)| fp != fingerprint)
        .cloned()
        .collect();
    kept.push((fingerprint.to_owned(), id.to_owned()));
    let extra = kept.len().saturating_sub(WRITTEN_LIMIT);
    kept.drain(..extra);
    kept
}

pub trait IconDisk: Send + Sync {
    fn written(&self) -> Vec<(String, String)>;
    fn remember(&self, written: Vec<(String, String)>);
    fn fingerprint(&self) -> Option<String>;
    fn probe(&self) -> IconProbe {
        match self.fingerprint() {
            Some(digest) => IconProbe::Valid(digest),
            None => IconProbe::None,
        }
    }
    fn writable(&self) -> bool;
    fn set_icon(&self, id: Option<&str>) -> bool;
}

#[derive(Default)]
struct Queue {
    latest: u64,
    pending_chosen: bool,
}

pub struct BundleIconWriter {
    disk: Arc<dyn IconDisk>,
    queue: Mutex<Queue>,
    work: Mutex<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Synced {
    pub step: Step,
    pub ok: bool,
}

struct SyncJob {
    writer: Arc<BundleIconWriter>,
    ticket: u64,
    shown: String,
}

struct QueueState {
    running: bool,
    pending: VecDeque<crate::counted::Counted<SyncJob>>,
}

struct SyncQueue {
    state: Mutex<QueueState>,
}

struct DrainGuard<'a> {
    queue: &'a SyncQueue,
    armed: bool,
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.queue.state.lock().unwrap_or_else(|p| p.into_inner());
            state.running = false;
        }
    }
}

impl SyncQueue {
    fn new() -> Arc<Self> {
        Arc::new(SyncQueue {
            state: Mutex::new(QueueState {
                running: false,
                pending: VecDeque::new(),
            }),
        })
    }

    fn shared() -> &'static Arc<Self> {
        static WORKER: OnceLock<Arc<SyncQueue>> = OnceLock::new();
        WORKER.get_or_init(Self::new)
    }

    fn spawn_drain(self: Arc<Self>) -> std::io::Result<()> {
        let carried = crate::counted::carried();
        std::thread::Builder::new()
            .name("ardia-bundle-icon".into())
            .spawn(move || {
                let _counting = carried.enter();
                self.drain();
            })
            .map(|_| ())
    }

    fn drain(self: Arc<Self>) {
        let mut guard = DrainGuard {
            queue: &self,
            armed: true,
        };
        loop {
            let next = {
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let next = state.pending.pop_front();
                if next.is_none() {
                    state.running = false;
                    guard.armed = false;
                }
                next
            };
            let Some(job) = next else {
                return;
            };
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                job.run(|job| {
                    job.writer.sync_now(job.ticket, &job.shown);
                });
            }));
            if outcome.is_err() {
                log::warn!("bundle icon sync panicked; continuing with remaining jobs");
            }
        }
    }

    fn enqueue_with(
        self: &Arc<Self>,
        job: SyncJob,
        spawn: impl FnOnce(Arc<Self>) -> std::io::Result<()>,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = state
            .pending
            .iter_mut()
            .find(|queued| Arc::ptr_eq(&queued.get().writer, &job.writer))
        {
            if job.ticket >= existing.get().ticket {
                *existing = crate::counted::Counted::new(job);
            }
        } else {
            state.pending.push_back(crate::counted::Counted::new(job));
        }
        if state.running {
            return true;
        }
        match spawn(Arc::clone(self)) {
            Ok(()) => {
                state.running = true;
                true
            }
            Err(problem) => {
                log::warn!("the bundle icon worker didn't start: {problem}");
                false
            }
        }
    }

    fn enqueue(self: &Arc<Self>, job: SyncJob) {
        self.enqueue_with(job, Self::spawn_drain);
    }
}

impl BundleIconWriter {
    pub fn new(disk: Arc<dyn IconDisk>) -> Arc<Self> {
        Arc::new(BundleIconWriter {
            disk,
            queue: Mutex::new(Queue::default()),
            work: Mutex::new(()),
        })
    }

    fn disk_now(&self) -> Disk {
        disk_of_probe(&self.disk.probe(), &self.disk.written())
    }

    pub fn state_now(&self, shown: &str) -> &'static str {
        let _turn = self.work.lock().unwrap_or_else(|p| p.into_inner());
        state(shown, &self.disk_now())
    }

    fn ticket(&self, chosen: bool) -> u64 {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        queue.latest += 1;
        queue.pending_chosen |= chosen;
        queue.latest
    }

    fn claim(&self, ticket: u64) -> Option<bool> {
        let mut queue = self.queue.lock().unwrap_or_else(|p| p.into_inner());
        if ticket != queue.latest {
            return None;
        }
        Some(std::mem::take(&mut queue.pending_chosen))
    }

    pub fn sync_now(&self, ticket: u64, shown: &str) -> Option<Synced> {
        let _turn = self.work.lock().unwrap_or_else(|p| p.into_inner());
        let chosen = self.claim(ticket)?;
        let disk = self.disk_now();
        let step = step(shown, &disk, chosen);
        let can_write = step == Step::Keep || self.disk.writable();
        let mut cleared_damaged = false;
        let ok = match step {
            Step::Keep => true,
            Step::Write => {
                if !can_write {
                    false
                } else {
                    if disk == Disk::Damaged {
                        cleared_damaged = self.disk.set_icon(None);
                    }
                    let ok = self.disk.set_icon(Some(shown));
                    if ok && let Some(written) = self.disk.fingerprint() {
                        self.disk
                            .remember(remembered(&self.disk.written(), &written, shown));
                    }
                    ok
                }
            }
            Step::Clear => can_write && self.disk.set_icon(None),
        };
        if !ok && can_write {
            if cleared_damaged {
                log::warn!(
                    "cleared the damaged app icon on the bundle, but couldn't set {shown}; Finder shows the default icon"
                );
            } else {
                log::warn!(
                    "couldn't {} the {shown} app icon on the bundle; Finder keeps the one it shows",
                    if step == Step::Clear { "remove" } else { "set" }
                );
            }
        }
        Some(Synced { step, ok })
    }

    pub fn sync(self: &Arc<Self>, shown: &str, chosen: bool) {
        let ticket = self.ticket(chosen);
        SyncQueue::shared().enqueue(SyncJob {
            writer: Arc::clone(self),
            ticket,
            shown: shown.to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_states_match_the_old_writer() {
        let ours = |id: &str| Disk::Ours(id.into());
        assert_eq!(step("default", &ours("plum"), false), Step::Clear);
        assert_eq!(step("default", &Disk::None, true), Step::Keep);
        assert_eq!(step("default", &Disk::Foreign, true), Step::Keep);
        assert_eq!(step("plum", &ours("plum"), false), Step::Keep);
        assert_eq!(step("plum", &ours("noir"), false), Step::Write);
        assert_eq!(step("plum", &Disk::None, false), Step::Write);
        assert_eq!(step("plum", &Disk::Foreign, false), Step::Keep);
        assert_eq!(step("plum", &Disk::Foreign, true), Step::Write);
        assert_eq!(state("default", &ours("plum")), "missing");
        assert_eq!(state("default", &Disk::Foreign), "other");
        assert_eq!(state("plum", &Disk::Foreign), "other");
        assert_eq!(state("default", &Disk::None), "default");
        assert_eq!(state("plum", &ours("plum")), "picked");
        assert_eq!(state("plum", &ours("noir")), "missing");
        assert_eq!(state("plum", &Disk::None), "missing");
    }

    #[test]
    fn the_engines_alert_helpers_are_found_and_keep_their_own_records() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Ardia.app");
        let helpers = app.join(ENGINE_HELPERS);
        for name in [
            "Chromium Helper.app",
            "Chromium Helper (Alerts).app",
            "Chromium Helper (Aperitif Alerts).app",
            "Chromium Helper (GPU).app",
        ] {
            std::fs::create_dir_all(helpers.join(name)).unwrap();
        }
        std::fs::write(helpers.join("Fake (Alerts).app"), b"").unwrap();
        let found = alert_helpers(&app);
        assert_eq!(
            found,
            vec![
                helpers.join("Chromium Helper (Alerts).app"),
                helpers.join("Chromium Helper (Aperitif Alerts).app"),
            ]
        );
        assert_eq!(
            helper_written_key(&found[0]),
            "ACAppIconWritten.ChromiumHelperAlerts"
        );
        assert_ne!(helper_written_key(&found[0]), helper_written_key(&found[1]));
        assert!(alert_helpers(&dir.path().join("Missing.app")).is_empty());
    }

    #[test]
    fn remembered_fingerprints_keep_the_newest_32() {
        let mut written = Vec::new();
        for n in 0..40 {
            written = remembered(&written, &format!("fp{n}"), "plum");
        }
        assert_eq!(written.len(), WRITTEN_LIMIT);
        assert_eq!(written[0].0, "fp8");
        let again = remembered(&written, "fp8", "noir");
        assert_eq!(again.last(), Some(&("fp8".to_owned(), "noir".to_owned())));
        assert_eq!(again.len(), WRITTEN_LIMIT);
        assert_eq!(disk_of(Some("fp8"), &again), Disk::Ours("noir".into()));
        assert_eq!(disk_of(Some("zz"), &again), Disk::Foreign);
        assert_eq!(disk_of(None, &again), Disk::None);
    }

    struct FakeDisk {
        icon: Mutex<Option<String>>,
        written: Mutex<Vec<(String, String)>>,
        writable: bool,
    }

    impl IconDisk for FakeDisk {
        fn written(&self) -> Vec<(String, String)> {
            self.written.lock().unwrap().clone()
        }
        fn remember(&self, written: Vec<(String, String)>) {
            *self.written.lock().unwrap() = written;
        }
        fn fingerprint(&self) -> Option<String> {
            self.icon
                .lock()
                .unwrap()
                .as_ref()
                .map(|id| format!("fp-{id}"))
        }
        fn writable(&self) -> bool {
            self.writable
        }
        fn set_icon(&self, id: Option<&str>) -> bool {
            *self.icon.lock().unwrap() = id.map(str::to_owned);
            true
        }
    }

    fn fake(icon: Option<&str>, writable: bool) -> Arc<FakeDisk> {
        Arc::new(FakeDisk {
            icon: Mutex::new(icon.map(str::to_owned)),
            written: Mutex::new(Vec::new()),
            writable,
        })
    }

    #[test]
    fn a_pick_writes_owns_and_clears_only_its_own_icon() {
        let disk = fake(None, true);
        let writer = BundleIconWriter::new(disk.clone());
        let t = writer.ticket(true);
        assert_eq!(
            writer.sync_now(t, "plum"),
            Some(Synced {
                step: Step::Write,
                ok: true
            })
        );
        assert_eq!(writer.state_now("plum"), "picked");
        let t = writer.ticket(false);
        assert_eq!(
            writer.sync_now(t, "default").map(|s| s.step),
            Some(Step::Clear)
        );
        assert_eq!(*disk.icon.lock().unwrap(), None);
        assert_eq!(writer.state_now("default"), "default");
    }

    #[test]
    fn a_users_finder_icon_is_replaced_only_by_a_pick() {
        let disk = fake(Some("mine"), true);
        let writer = BundleIconWriter::new(disk);
        let t = writer.ticket(false);
        assert_eq!(writer.sync_now(t, "plum").map(|s| s.step), Some(Step::Keep));
        assert_eq!(writer.state_now("plum"), "other");
        let picked = writer.ticket(true);
        let launch = writer.ticket(false);
        assert_eq!(writer.sync_now(picked, "plum"), None, "a later sync wins");
        assert_eq!(
            writer.sync_now(launch, "plum").map(|s| s.step),
            Some(Step::Write),
            "the later sync keeps the pick's right to replace"
        );
    }

    #[test]
    fn a_read_only_install_is_left_alone() {
        let disk = fake(None, false);
        let writer = BundleIconWriter::new(disk.clone());
        let t = writer.ticket(true);
        assert_eq!(
            writer.sync_now(t, "plum"),
            Some(Synced {
                step: Step::Write,
                ok: false
            })
        );
        assert_eq!(*disk.icon.lock().unwrap(), None);
    }

    #[test]
    fn concurrent_writers_serialize_disk_writes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        struct SerialDisk {
            icon: Mutex<Option<String>>,
            written: Mutex<Vec<(String, String)>>,
            active: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
        }

        impl IconDisk for SerialDisk {
            fn written(&self) -> Vec<(String, String)> {
                self.written.lock().unwrap().clone()
            }
            fn remember(&self, written: Vec<(String, String)>) {
                *self.written.lock().unwrap() = written;
            }
            fn fingerprint(&self) -> Option<String> {
                self.icon
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|id| format!("fp-{id}"))
            }
            fn writable(&self) -> bool {
                true
            }
            fn set_icon(&self, id: Option<&str>) -> bool {
                let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
                *self.icon.lock().unwrap() = id.map(str::to_owned);
                self.active.fetch_sub(1, Ordering::SeqCst);
                true
            }
        }

        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let disks: Vec<Arc<SerialDisk>> = (0..3)
            .map(|_| {
                Arc::new(SerialDisk {
                    icon: Mutex::new(None),
                    written: Mutex::new(Vec::new()),
                    active: Arc::clone(&active),
                    peak: Arc::clone(&peak),
                })
            })
            .collect();
        let writers: Vec<Arc<BundleIconWriter>> = disks
            .iter()
            .map(|disk| BundleIconWriter::new(Arc::clone(disk) as Arc<dyn IconDisk>))
            .collect();

        for id in ["midnight", "daylight", "plum", "ocean", "noir", "amber"] {
            for writer in &writers {
                writer.sync(id, true);
            }
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if disks
                .iter()
                .all(|disk| disk.icon.lock().unwrap().as_deref() == Some("amber"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        for disk in &disks {
            assert_eq!(disk.icon.lock().unwrap().as_deref(), Some("amber"));
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    fn empty_carbon_resource_fork() -> Vec<u8> {
        let mut fork = vec![0u8; 286];
        fork[0..4].copy_from_slice(&256u32.to_be_bytes());
        fork[4..8].copy_from_slice(&256u32.to_be_bytes());
        fork[8..12].copy_from_slice(&0u32.to_be_bytes());
        fork[12..16].copy_from_slice(&30u32.to_be_bytes());
        fork[256 + 24..256 + 26].copy_from_slice(&28u16.to_be_bytes());
        fork[256 + 26..256 + 28].copy_from_slice(&30u16.to_be_bytes());
        fork[256 + 28..256 + 30].copy_from_slice(&(-1i16).to_be_bytes());
        fork
    }

    fn resource_fork_at(data_off: usize, tag: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let data_len = 4 + payload.len();
        let map_off = data_off + data_len;
        let map_len = 50usize;
        let mut fork = vec![0u8; map_off + map_len];
        fork[0..4].copy_from_slice(&(data_off as u32).to_be_bytes());
        fork[4..8].copy_from_slice(&(map_off as u32).to_be_bytes());
        fork[8..12].copy_from_slice(&(data_len as u32).to_be_bytes());
        fork[12..16].copy_from_slice(&(map_len as u32).to_be_bytes());
        fork[data_off..data_off + 4].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        fork[data_off + 4..data_off + 4 + payload.len()].copy_from_slice(payload);
        fork[map_off + 24..map_off + 26].copy_from_slice(&28u16.to_be_bytes());
        fork[map_off + 26..map_off + 28].copy_from_slice(&50u16.to_be_bytes());
        let type_list = map_off + 28;
        fork[type_list..type_list + 2].copy_from_slice(&0i16.to_be_bytes());
        fork[type_list + 2..type_list + 6].copy_from_slice(&tag);
        fork[type_list + 6..type_list + 8].copy_from_slice(&0i16.to_be_bytes());
        fork[type_list + 8..type_list + 10].copy_from_slice(&10u16.to_be_bytes());
        let ref_entry = type_list + 10;
        fork[ref_entry..ref_entry + 2].copy_from_slice(&(-16455i16).to_be_bytes());
        fork[ref_entry + 2..ref_entry + 4].copy_from_slice(&(-1i16).to_be_bytes());
        fork
    }

    fn resource_fork_with(tag: [u8; 4], payload: &[u8]) -> Vec<u8> {
        resource_fork_at(256, tag, payload)
    }

    fn encode_png(img: &image::RgbaImage) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn solid_png(width: u32, height: u32) -> Vec<u8> {
        encode_png(&image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([0x80, 0x20, 0xc0, 0xff]),
        ))
    }

    fn icns_resource_fork(chunks: &[([u8; 4], &[u8])]) -> Vec<u8> {
        let body_len: usize = chunks.iter().map(|(_, body)| 8 + body.len()).sum();
        let total = (8 + body_len) as u32;
        let mut icns = Vec::with_capacity(total as usize);
        icns.extend_from_slice(b"icns");
        icns.extend_from_slice(&total.to_be_bytes());
        for (tag, body) in chunks {
            let elem = (8 + body.len()) as u32;
            icns.extend_from_slice(tag);
            icns.extend_from_slice(&elem.to_be_bytes());
            icns.extend_from_slice(body);
        }
        resource_fork_with(*b"icns", &icns)
    }

    fn single_chunk_icns_resource_fork(tag: [u8; 4], body: &[u8]) -> Vec<u8> {
        icns_resource_fork(&[(tag, body)])
    }

    fn header_only_icns_resource_fork() -> Vec<u8> {
        icns_resource_fork(&[])
    }

    fn minimal_icns_resource_fork() -> Vec<u8> {
        let png = solid_png(128, 128);
        single_chunk_icns_resource_fork(*b"ic07", &png)
    }

    #[test]
    fn damaged_icon_self_heals_on_relaunch_and_default_pick() {
        let png128 = solid_png(128, 128);
        let png36 = solid_png(36, 36);
        let png24 = solid_png(24, 24);
        let png48 = solid_png(48, 48);

        assert!(!has_icon_resource(&empty_carbon_resource_fork()));
        assert!(!has_icon_resource(&header_only_icns_resource_fork()));
        assert!(!has_icon_resource(&resource_fork_with(*b"icns", &png128)));
        assert!(!has_icon_resource(&resource_fork_with(*b"ICN#", &[0u8; 1])));
        assert!(!has_icon_resource(&resource_fork_with(*b"is32", &[])));
        assert!(!has_icon_resource(&vec![0u8; 286]));
        assert!(!has_icon_resource(&[]));
        assert!(!has_icon_resource(&single_chunk_icns_resource_fork(
            *b"ic07",
            &[]
        )));
        assert!(!has_icon_resource(&single_chunk_icns_resource_fork(
            *b"TOC ",
            &[]
        )));
        assert!(!has_icon_resource(&single_chunk_icns_resource_fork(
            *b"icnV",
            &[0x41, 0x20, 0x00, 0x00]
        )));

        let mut truncated_map = minimal_icns_resource_fork();
        truncated_map.truncate(truncated_map.len() - 4);
        assert!(!has_icon_resource(&truncated_map));

        let mut wrong_id_fork = minimal_icns_resource_fork();
        let wrong_id_map_off = u32::from_be_bytes(wrong_id_fork[4..8].try_into().unwrap()) as usize;
        let wrong_id_ref = wrong_id_map_off + 28 + 10;
        wrong_id_fork[wrong_id_ref..wrong_id_ref + 2].copy_from_slice(&128i16.to_be_bytes());
        assert!(!has_icon_resource(&wrong_id_fork));

        let mut overlapping_ref_fork = minimal_icns_resource_fork();
        let overlap_map_off =
            u32::from_be_bytes(overlapping_ref_fork[4..8].try_into().unwrap()) as usize;
        let overlap_type_list = overlap_map_off + 28;
        overlapping_ref_fork[overlap_type_list + 8..overlap_type_list + 10]
            .copy_from_slice(&2u16.to_be_bytes());
        assert!(!has_icon_resource(&overlapping_ref_fork));

        let mut map_overlaps_header = minimal_icns_resource_fork();
        let valid_map_off =
            u32::from_be_bytes(map_overlaps_header[4..8].try_into().unwrap()) as usize;
        let map_copy = map_overlaps_header[valid_map_off..valid_map_off + 50].to_vec();
        map_overlaps_header[16..50].copy_from_slice(&map_copy[16..50]);
        map_overlaps_header[0..4].copy_from_slice(&256u32.to_be_bytes());
        map_overlaps_header[4..8].copy_from_slice(&0u32.to_be_bytes());
        map_overlaps_header[12..16].copy_from_slice(&50u32.to_be_bytes());
        assert!(!has_icon_resource(&map_overlaps_header));

        let data_src = minimal_icns_resource_fork();
        let valid_data_len = u32::from_be_bytes(data_src[8..12].try_into().unwrap()) as usize;
        let data_copy = data_src[256..256 + valid_data_len].to_vec();
        let data_header_map_off = 16 + valid_data_len;
        let mut data_overlaps_header = vec![0u8; data_header_map_off + 50];
        data_overlaps_header[16..16 + valid_data_len].copy_from_slice(&data_copy);
        data_overlaps_header[data_header_map_off..data_header_map_off + 50]
            .copy_from_slice(&map_copy);
        let doh_ref = data_header_map_off + 28 + 10;
        data_overlaps_header[doh_ref + 5..doh_ref + 8].copy_from_slice(&[0, 0, 16]);
        data_overlaps_header[0..4].copy_from_slice(&0u32.to_be_bytes());
        data_overlaps_header[4..8].copy_from_slice(&(data_header_map_off as u32).to_be_bytes());
        data_overlaps_header[8..12].copy_from_slice(&((16 + valid_data_len) as u32).to_be_bytes());
        data_overlaps_header[12..16].copy_from_slice(&50u32.to_be_bytes());
        assert!(!has_icon_resource(&data_overlaps_header));

        let mut type_list_in_map_header = minimal_icns_resource_fork();
        let tlm_map_off =
            u32::from_be_bytes(type_list_in_map_header[4..8].try_into().unwrap()) as usize;
        let tlm_type = type_list_in_map_header[tlm_map_off + 28..tlm_map_off + 38].to_vec();
        type_list_in_map_header[tlm_map_off + 14..tlm_map_off + 24].copy_from_slice(&tlm_type);
        type_list_in_map_header[tlm_map_off + 14 + 8..tlm_map_off + 14 + 10]
            .copy_from_slice(&24u16.to_be_bytes());
        type_list_in_map_header[tlm_map_off + 24..tlm_map_off + 26]
            .copy_from_slice(&14u16.to_be_bytes());
        assert!(!has_icon_resource(&type_list_in_map_header));

        let mut trailing_bad_chunk = Vec::new();
        let valid_elem = (8 + png128.len()) as u32;
        let bad_total = (8 + valid_elem as usize + 8) as u32;
        trailing_bad_chunk.extend_from_slice(b"icns");
        trailing_bad_chunk.extend_from_slice(&bad_total.to_be_bytes());
        trailing_bad_chunk.extend_from_slice(b"ic07");
        trailing_bad_chunk.extend_from_slice(&valid_elem.to_be_bytes());
        trailing_bad_chunk.extend_from_slice(&png128);
        trailing_bad_chunk.extend_from_slice(b"ic08");
        trailing_bad_chunk.extend_from_slice(&64u32.to_be_bytes());
        assert!(!has_icon_resource(&resource_fork_with(
            *b"icns",
            &trailing_bad_chunk
        )));

        let mut truncated_icns = Vec::new();
        truncated_icns.extend_from_slice(b"icns");
        truncated_icns.extend_from_slice(&((16 + png128.len() + 64) as u32).to_be_bytes());
        truncated_icns.extend_from_slice(b"ic07");
        truncated_icns.extend_from_slice(&((8 + png128.len()) as u32).to_be_bytes());
        truncated_icns.extend_from_slice(&png128);
        assert!(!has_icon_resource(&resource_fork_with(
            *b"icns",
            &truncated_icns
        )));

        assert!(has_icon_resource(&minimal_icns_resource_fork()));
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"icsB", &png36
        )));
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"sb24", &png24
        )));
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"SB24", &png48
        )));
        assert!(has_icon_resource(&icns_resource_fork(&[
            (*b"TOC ", &[]),
            (*b"ic07", &png128),
        ])));
        let mut toc_entry = Vec::with_capacity(8);
        toc_entry.extend_from_slice(b"ic07");
        toc_entry.extend_from_slice(&((8 + png128.len()) as u32).to_be_bytes());
        assert!(has_icon_resource(&icns_resource_fork(&[
            (*b"TOC ", &toc_entry),
            (*b"ic07", &png128),
        ])));
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"ic08",
            &[
                0x00, 0x00, 0x00, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a
            ]
        )));

        let transparent_png = encode_png(&image::RgbaImage::new(128, 128));
        let transparent_fork = single_chunk_icns_resource_fork(*b"ic07", &transparent_png);
        assert!(has_icon_resource(&transparent_fork));

        let mut dot_1024 = image::RgbaImage::new(1024, 1024);
        dot_1024.put_pixel(0, 0, image::Rgba([0xff, 0x00, 0x00, 0xff]));
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"ic10",
            &encode_png(&dot_1024)
        )));

        let mut large_metadata_png = png128.clone();
        large_metadata_png.extend_from_slice(&vec![b'x'; 128 * 1024]);
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"ic07",
            &large_metadata_png
        )));

        let mut png_prefixed_icn = [0u8; 256];
        png_prefixed_icn[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        assert!(has_icon_resource(&single_chunk_icns_resource_fork(
            *b"ICN#",
            &png_prefixed_icn
        )));
        assert!(has_icon_resource(&resource_fork_with(
            *b"ICN#",
            &png_prefixed_icn
        )));
        assert!(has_icon_resource(&resource_fork_with(*b"is32", &[1u8; 4])));
        assert!(has_icon_resource(&resource_fork_with(*b"il32", &[1u8; 4])));
        assert!(has_icon_resource(&resource_fork_with(*b"ih32", &[1u8; 4])));
        assert!(has_icon_resource(&resource_fork_with(*b"it32", &[1u8; 4])));

        let png16 = solid_png(16, 16);
        let mut compact_icns = Vec::with_capacity(16 + png16.len());
        compact_icns.extend_from_slice(b"icns");
        compact_icns.extend_from_slice(&((16 + png16.len()) as u32).to_be_bytes());
        compact_icns.extend_from_slice(b"icp4");
        compact_icns.extend_from_slice(&((8 + png16.len()) as u32).to_be_bytes());
        compact_icns.extend_from_slice(&png16);
        let compact_fork = resource_fork_at(16, *b"icns", &compact_icns);
        assert!(compact_fork.len() < 286);
        assert!(has_icon_resource(&compact_fork));

        #[cfg(target_os = "macos")]
        {
            let dir = tempfile::tempdir().unwrap();
            let missing_fork_bundle = dir.path().join("MissingFork.app");
            std::fs::create_dir_all(&missing_fork_bundle).unwrap();
            std::fs::write(custom_icon_path(&missing_fork_bundle), []).unwrap();
            assert_eq!(probe_icon(&missing_fork_bundle), IconProbe::Damaged);

            let compact_bundle = dir.path().join("Compact.app");
            std::fs::create_dir_all(&compact_bundle).unwrap();
            let compact_icon_file = custom_icon_path(&compact_bundle);
            std::fs::write(&compact_icon_file, []).unwrap();
            let mut compact_fork_path = compact_icon_file.into_os_string();
            compact_fork_path.push("/..namedfork/rsrc");
            std::fs::write(&compact_fork_path, &compact_fork).unwrap();
            let compact_probe = probe_icon(&compact_bundle);
            assert!(matches!(compact_probe, IconProbe::Valid(_)));
            let compact_disk = disk_of_probe(&compact_probe, &[]);
            assert_eq!(compact_disk, Disk::Foreign);
            assert_eq!(step("default", &compact_disk, false), Step::Keep);

            let bundle = dir.path().join("Transparent.app");
            std::fs::create_dir_all(&bundle).unwrap();
            let icon_file = custom_icon_path(&bundle);
            std::fs::write(&icon_file, []).unwrap();
            let mut fork_path = icon_file.into_os_string();
            fork_path.push("/..namedfork/rsrc");
            std::fs::write(&fork_path, &transparent_fork).unwrap();
            let probe = probe_icon(&bundle);
            assert!(matches!(probe, IconProbe::Valid(_)));
            let disk = disk_of_probe(&probe, &[]);
            assert_eq!(disk, Disk::Foreign);
            assert_eq!(step("default", &disk, false), Step::Keep);
        }

        assert_eq!(step("default", &Disk::Damaged, false), Step::Clear);
        assert_eq!(step("default", &Disk::Damaged, true), Step::Clear);
        assert_eq!(step("plum", &Disk::Damaged, false), Step::Write);
        assert_eq!(step("plum", &Disk::Damaged, true), Step::Write);
        assert_eq!(state("default", &Disk::Damaged), "missing");
        assert_eq!(state("plum", &Disk::Damaged), "missing");

        struct DamagedDisk {
            probe: Mutex<IconProbe>,
            written: Mutex<Vec<(String, String)>>,
            calls: Mutex<Vec<Option<String>>>,
        }

        impl IconDisk for DamagedDisk {
            fn written(&self) -> Vec<(String, String)> {
                self.written.lock().unwrap().clone()
            }
            fn remember(&self, written: Vec<(String, String)>) {
                *self.written.lock().unwrap() = written;
            }
            fn fingerprint(&self) -> Option<String> {
                match self.probe.lock().unwrap().clone() {
                    IconProbe::Valid(fp) => Some(fp),
                    _ => None,
                }
            }
            fn probe(&self) -> IconProbe {
                self.probe.lock().unwrap().clone()
            }
            fn writable(&self) -> bool {
                true
            }
            fn set_icon(&self, id: Option<&str>) -> bool {
                self.calls.lock().unwrap().push(id.map(str::to_owned));
                *self.probe.lock().unwrap() = match id {
                    Some(id) => IconProbe::Valid(format!("fp-{id}")),
                    None => IconProbe::None,
                };
                true
            }
        }

        let disk = Arc::new(DamagedDisk {
            probe: Mutex::new(IconProbe::Damaged),
            written: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
        });
        let writer = BundleIconWriter::new(Arc::clone(&disk) as Arc<dyn IconDisk>);
        let t = writer.ticket(false);
        assert_eq!(
            writer.sync_now(t, "default"),
            Some(Synced {
                step: Step::Clear,
                ok: true
            })
        );
        assert_eq!(*disk.probe.lock().unwrap(), IconProbe::None);
        assert_eq!(writer.state_now("default"), "default");

        *disk.probe.lock().unwrap() = IconProbe::Damaged;
        disk.calls.lock().unwrap().clear();
        let t = writer.ticket(false);
        assert_eq!(
            writer.sync_now(t, "plum"),
            Some(Synced {
                step: Step::Write,
                ok: true
            })
        );
        assert_eq!(
            *disk.calls.lock().unwrap(),
            vec![None, Some("plum".to_owned())]
        );
        assert_eq!(writer.state_now("plum"), "picked");
    }

    #[test]
    fn healthy_foreign_icon_is_never_cleared_when_replacement_fails() {
        struct FailingForeignDisk {
            clears: Mutex<usize>,
        }

        impl IconDisk for FailingForeignDisk {
            fn written(&self) -> Vec<(String, String)> {
                Vec::new()
            }
            fn remember(&self, _written: Vec<(String, String)>) {}
            fn fingerprint(&self) -> Option<String> {
                Some("fp-user-custom".to_owned())
            }
            fn writable(&self) -> bool {
                true
            }
            fn set_icon(&self, id: Option<&str>) -> bool {
                if id.is_none() {
                    *self.clears.lock().unwrap() += 1;
                }
                false
            }
        }

        let disk = Arc::new(FailingForeignDisk {
            clears: Mutex::new(0),
        });
        let writer = BundleIconWriter::new(Arc::clone(&disk) as Arc<dyn IconDisk>);
        let t = writer.ticket(true);
        assert_eq!(
            writer.sync_now(t, "plum"),
            Some(Synced {
                step: Step::Write,
                ok: false
            })
        );
        assert_eq!(*disk.clears.lock().unwrap(), 0);
        assert_eq!(writer.state_now("plum"), "other");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_icon_file_is_treated_as_foreign_and_not_regular() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("outside");
        std::fs::write(&target, b"not-an-icon").unwrap();
        let bundle = dir.path().join("Ardia.app");
        std::fs::create_dir_all(&bundle).unwrap();
        std::os::unix::fs::symlink(&target, custom_icon_path(&bundle)).unwrap();
        assert!(has_custom_icon(&bundle));
        assert!(!has_regular_custom_icon(&bundle));
        assert_eq!(probe_icon(&bundle), IconProbe::Foreign);
    }

    #[test]
    fn queue_recovers_after_spawn_failure_and_job_panic() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        struct PanickingDisk {
            should_panic: AtomicBool,
            icon: Mutex<Option<String>>,
            written: Mutex<Vec<(String, String)>>,
        }

        impl IconDisk for PanickingDisk {
            fn written(&self) -> Vec<(String, String)> {
                self.written.lock().unwrap().clone()
            }
            fn remember(&self, written: Vec<(String, String)>) {
                *self.written.lock().unwrap() = written;
            }
            fn fingerprint(&self) -> Option<String> {
                self.icon
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|id| format!("fp-{id}"))
            }
            fn writable(&self) -> bool {
                true
            }
            fn set_icon(&self, id: Option<&str>) -> bool {
                if self.should_panic.swap(false, Ordering::SeqCst) {
                    panic!("simulated bundle icon panic");
                }
                *self.icon.lock().unwrap() = id.map(str::to_owned);
                true
            }
        }

        let queue = SyncQueue::new();
        let disk_a = fake(None, true);
        let writer_a = BundleIconWriter::new(disk_a.clone());

        let t1 = writer_a.ticket(true);
        let started = queue.enqueue_with(
            SyncJob {
                writer: Arc::clone(&writer_a),
                ticket: t1,
                shown: "midnight".to_owned(),
            },
            |_| Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "boom")),
        );
        assert!(!started);
        assert!(!queue.state.lock().unwrap().running);

        let t2 = writer_a.ticket(true);
        let started = queue.enqueue_with(
            SyncJob {
                writer: Arc::clone(&writer_a),
                ticket: t2,
                shown: "plum".to_owned(),
            },
            SyncQueue::spawn_drain,
        );
        assert!(started);

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if disk_a.icon.lock().unwrap().as_deref() == Some("plum")
                && !queue.state.lock().unwrap().running
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(disk_a.icon.lock().unwrap().as_deref(), Some("plum"));
        assert!(!queue.state.lock().unwrap().running);

        let panic_disk = Arc::new(PanickingDisk {
            should_panic: AtomicBool::new(true),
            icon: Mutex::new(None),
            written: Mutex::new(Vec::new()),
        });
        let panic_writer = BundleIconWriter::new(Arc::clone(&panic_disk) as Arc<dyn IconDisk>);
        let t_panic = panic_writer.ticket(true);
        let t_after = writer_a.ticket(true);

        {
            let mut state = queue.state.lock().unwrap();
            state
                .pending
                .push_back(crate::counted::Counted::new(SyncJob {
                    writer: Arc::clone(&panic_writer),
                    ticket: t_panic,
                    shown: "ocean".to_owned(),
                }));
            state
                .pending
                .push_back(crate::counted::Counted::new(SyncJob {
                    writer: Arc::clone(&writer_a),
                    ticket: t_after,
                    shown: "noir".to_owned(),
                }));
            state.running = true;
        }
        Arc::clone(&queue).drain();

        assert_eq!(disk_a.icon.lock().unwrap().as_deref(), Some("noir"));
        assert!(!queue.state.lock().unwrap().running);

        let t_final = panic_writer.ticket(true);
        queue.enqueue(SyncJob {
            writer: Arc::clone(&panic_writer),
            ticket: t_final,
            shown: "daylight".to_owned(),
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if panic_disk.icon.lock().unwrap().as_deref() == Some("daylight") {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(panic_disk.icon.lock().unwrap().as_deref(), Some("daylight"));
    }

    #[test]
    fn failed_spawn_does_not_strand_concurrent_enqueue() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let queue = SyncQueue::new();
        let disk_a = fake(None, true);
        let disk_b = fake(None, true);
        let writer_a = BundleIconWriter::new(disk_a.clone());
        let writer_b = BundleIconWriter::new(disk_b.clone());

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();

        let q1 = Arc::clone(&queue);
        let wa = Arc::clone(&writer_a);
        let t1 = std::thread::spawn(move || {
            let ticket = wa.ticket(true);
            q1.enqueue_with(
                SyncJob {
                    writer: wa,
                    ticket,
                    shown: "midnight".to_owned(),
                },
                move |_| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "boom"))
                },
            )
        });

        entered_rx.recv().unwrap();
        assert!(queue.state.try_lock().is_err());

        let (t2_ready_tx, t2_ready_rx) = mpsc::channel();
        let q2 = Arc::clone(&queue);
        let wb = Arc::clone(&writer_b);
        let t2 = std::thread::spawn(move || {
            let ticket = wb.ticket(true);
            t2_ready_tx.send(()).unwrap();
            q2.enqueue_with(
                SyncJob {
                    writer: wb,
                    ticket,
                    shown: "plum".to_owned(),
                },
                SyncQueue::spawn_drain,
            )
        });

        t2_ready_rx.recv().unwrap();
        release_tx.send(()).unwrap();

        assert!(!t1.join().unwrap());
        assert!(t2.join().unwrap());

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if disk_a.icon.lock().unwrap().as_deref() == Some("midnight")
                && disk_b.icon.lock().unwrap().as_deref() == Some("plum")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(disk_a.icon.lock().unwrap().as_deref(), Some("midnight"));
        assert_eq!(disk_b.icon.lock().unwrap().as_deref(), Some("plum"));
    }

    #[test]
    fn out_of_order_enqueue_keeps_newer_ticket() {
        let queue = SyncQueue::new();
        let disk = fake(None, true);
        let writer = BundleIconWriter::new(disk.clone());

        let t1 = writer.ticket(true);
        let t2 = writer.ticket(false);

        {
            let mut state = queue.state.lock().unwrap();
            state.running = true;
        }
        assert!(queue.enqueue_with(
            SyncJob {
                writer: Arc::clone(&writer),
                ticket: t2,
                shown: "plum".to_owned(),
            },
            |_| unreachable!(),
        ));
        assert!(queue.enqueue_with(
            SyncJob {
                writer: Arc::clone(&writer),
                ticket: t1,
                shown: "midnight".to_owned(),
            },
            |_| unreachable!(),
        ));

        Arc::clone(&queue).drain();
        assert_eq!(disk.icon.lock().unwrap().as_deref(), Some("plum"));
    }
}
