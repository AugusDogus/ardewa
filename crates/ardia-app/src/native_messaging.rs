use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

pub const CHROME_SYSTEM_DIR: &str = "/Library/Google/Chrome/NativeMessagingHosts";
pub const HOSTS_DIR: &str = "NativeMessagingHosts";
pub const MANAGED_LIST: &str = ".ardia-managed.json";
pub const MANAGED_DIGESTS: &str = ".ardia-managed-digests.json";
pub const ACTIVATION_RESYNC_DELAY: Duration = Duration::from_secs(2);
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_COUNTED: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownHost {
    pub name: String,
    pub description: String,
    pub path: String,
    pub origins: Vec<String>,
}

fn known(name: &str, description: &str, path: &str, ids: &[&str]) -> KnownHost {
    KnownHost {
        name: name.into(),
        description: description.into(),
        path: path.into(),
        origins: ids
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect(),
    }
}

pub fn known_hosts() -> Vec<KnownHost> {
    vec![
        known(
            "com.1password.1password",
            "1Password BrowserSupport",
            "/Applications/1Password.app/Contents/Library/LoginItems/1Password Browser Helper.app/Contents/MacOS/1Password-BrowserSupport",
            &[
                "hjlinigoblmkhjejkmbegnoaljkphmgo",
                "gejiddohjgogedgjnonbofjigllpkmbf",
                "khgocmkkpikpnmmkgmdnfckapcdkgfaf",
                "aeblfdkhhhdcdjpifhhbdiojplfjncoa",
                "dppgmdbiimibapkepcbdbmkaabgiofem",
            ],
        ),
        known(
            "com.8bit.bitwarden",
            "Bitwarden desktop <-> browser bridge",
            "/Applications/Bitwarden.app/Contents/MacOS/desktop_proxy",
            &[
                "nngceckbapebfimnlniiiahkandclblb",
                "hccnnhgbibccigepcmlgppchkpfdophk",
                "jbkfoedolllekgbhcbcoahefnbanhhlh",
                "ccnckbpmaceehanjmeomladnmlffdjgn",
            ],
        ),
        known(
            "org.keepassxc.keepassxc_browser",
            "KeePassXC integration with native messaging support",
            "/Applications/KeePassXC.app/Contents/MacOS/keepassxc-proxy",
            &[
                "pdffhmdngciaglkoonimfcmckehcpafo",
                "oboonakemofpalcgghocfoadofidjkkk",
            ],
        ),
        known(
            "me.proton.pass.nm",
            "Proton Pass host for native messaging with the desktop app",
            "/Applications/Proton Pass.app/Contents/Resources/assets/proton_pass_nm_host",
            &[
                "ghmbeldphafepmbegfdlkpapadhbakde",
                "hlaiofkbmjenhgeinjlmkafaipackfjh",
                "gcllgfdnfnllodcaambdaknbipemelie",
            ],
        ),
        known(
            "com.adguard.browser_extension_host.nm",
            "AdGuard Native message connector",
            "/Applications/Adguard.app/Contents/MacOS/adguard-nm",
            &[
                "fbohpolgemkbfphodcfgnpjcmedcjhpn",
                "hhaeiccdiaojoofohjiennalnphobkaf",
                "mkphddcgnalfkgjbklbepofehokofiek",
                "lcelghcpbepaoamjahfegdgocagfgpdi",
                "calilkfbhgibagenlbchfbiafnacldki",
            ],
        ),
    ]
}

pub const SYSTEM_REGISTERED: &[&str] = &["com.apple.passwordmanager"];

#[derive(Clone, Debug)]
pub struct Places {
    pub system_dir: PathBuf,
    pub known: Vec<KnownHost>,
    pub system_registered: Vec<String>,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            system_dir: PathBuf::from(CHROME_SYSTEM_DIR),
            known: known_hosts(),
            system_registered: SYSTEM_REGISTERED.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    pub found: usize,
    pub registered: usize,
    pub kept_theirs: usize,
    pub missing: usize,
    pub unusable: usize,
}

impl Probe {
    pub fn props(&self) -> Map<String, Value> {
        let count = |n: usize| json!(n.min(MAX_COUNTED));
        Map::from_iter([
            ("native_messaging_hosts".to_owned(), count(self.found)),
            (
                "native_messaging_registered".to_owned(),
                count(self.registered),
            ),
            (
                "native_messaging_kept_theirs".to_owned(),
                count(self.kept_theirs),
            ),
            ("native_messaging_missing".to_owned(), count(self.missing)),
            ("native_messaging_unusable".to_owned(), count(self.unusable)),
        ])
    }
}

pub fn host_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

fn manifest_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

fn is_executable(path: &str) -> bool {
    let Ok(c_path) = std::ffi::CString::new(path) else {
        return false;
    };
    Path::new(path).is_file() && unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
}

pub fn is_usable(manifest: &Value, name: &str) -> bool {
    let Some(fields) = manifest.as_object() else {
        return false;
    };
    let path = fields.get("path").and_then(Value::as_str);
    fields.get("name").and_then(Value::as_str) == Some(name)
        && fields.get("type").and_then(Value::as_str) == Some("stdio")
        && fields.get("allowed_origins").is_some_and(Value::is_array)
        && path.is_some_and(|path| Path::new(path).is_absolute() && is_executable(path))
}

fn read_capped_with(path: &Path, follow: bool) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    options.custom_flags(if follow {
        libc::O_NONBLOCK
    } else {
        libc::O_NONBLOCK | libc::O_NOFOLLOW
    });
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_MANIFEST_BYTES).then_some(bytes)
}

fn read_capped(path: &Path) -> Option<Vec<u8>> {
    read_capped_with(path, true)
}

fn read_own(path: &Path) -> Option<Vec<u8>> {
    read_capped_with(path, false)
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

type Digests = BTreeMap<String, BTreeSet<String>>;

fn read_digests(dir: &Path) -> Digests {
    let Some(doc) = read_own(&dir.join(MANAGED_DIGESTS))
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
    else {
        return Digests::new();
    };
    doc.into_iter()
        .filter(|(name, _)| host_name_is_valid(name))
        .filter_map(|(name, value)| {
            let accepted: BTreeSet<String> = match value {
                Value::String(one) => BTreeSet::from([one]),
                Value::Array(many) => many
                    .into_iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                _ => return None,
            };
            (!accepted.is_empty()).then_some((name, accepted))
        })
        .collect()
}

fn save_digests(dir: &Path, digests: &Digests) -> bool {
    serde_json::to_vec(digests)
        .is_ok_and(|bytes| write_atomically(&dir.join(MANAGED_DIGESTS), &bytes))
}

#[cfg(not(target_os = "linux"))]
fn private_folder(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let _ = std::fs::create_dir_all(dir);
    std::fs::symlink_metadata(dir).is_ok_and(|meta| {
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0
    })
}

#[cfg(any(target_os = "linux", test))]
fn open_private_folder(path: &Path) -> std::io::Result<std::fs::File> {
    use std::io::{Error, ErrorKind};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected an absolute path",
        ));
    }
    let uid = unsafe { libc::geteuid() };
    let mut dir = std::fs::File::open("/")?;
    for component in components {
        let meta = dir.metadata()?;
        let sticky_root = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if (meta.uid() != uid && meta.uid() != 0) || (!sticky_root && meta.mode() & 0o022 != 0) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "unsafe parent directory",
            ));
        }
        let Component::Normal(name) = component else {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "unexpected path component",
            ));
        };
        let name = std::ffi::CString::new(name.as_bytes())?;
        let open = || unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        let mut fd = open();
        if fd < 0 && Error::last_os_error().kind() == ErrorKind::NotFound {
            let made = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
            if made < 0 && Error::last_os_error().kind() != ErrorKind::AlreadyExists {
                return Err(Error::last_os_error());
            }
            fd = open();
        }
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        dir = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    let meta = dir.metadata()?;
    if meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "unsafe native messaging directory",
        ));
    }
    Ok(dir)
}

fn usable_system_manifest(system_dir: &Path, name: &str) -> Option<Vec<u8>> {
    let bytes = read_capped(&manifest_path(system_dir, name))?;
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    is_usable(&manifest, name).then_some(bytes)
}

fn app_bundle_of(path: &str) -> Option<&str> {
    path.find(".app/").map(|at| &path[..at + 4])
}

pub fn built_in_manifest(host: &KnownHost) -> Value {
    json!({
        "name": host.name,
        "description": host.description,
        "path": host.path,
        "type": "stdio",
        "allowed_origins": host.origins,
    })
}

pub fn installed_hosts(places: &Places) -> (BTreeMap<String, Vec<u8>>, usize) {
    let mut hosts = BTreeMap::new();
    let mut unusable = 0;
    for host in &places.known {
        let built_in = built_in_manifest(host);
        if let Some(system) = usable_system_manifest(&places.system_dir, &host.name) {
            hosts.insert(host.name.clone(), system);
        } else if is_usable(&built_in, &host.name) {
            if let Ok(bytes) = serde_json::to_vec_pretty(&built_in) {
                hosts.insert(host.name.clone(), bytes);
            }
        } else if app_bundle_of(&host.path).is_some_and(|bundle| Path::new(bundle).exists()) {
            unusable += 1;
        }
    }
    for name in &places.system_registered {
        if let Some(system) = usable_system_manifest(&places.system_dir, name) {
            hosts.insert(name.clone(), system);
        }
    }
    (hosts, unusable)
}

fn read_managed(dir: &Path) -> BTreeSet<String> {
    read_own(&dir.join(MANAGED_LIST))
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|list| {
            list.as_array().map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|name| host_name_is_valid(name))
                    .map(str::to_owned)
                    .collect()
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    static FAILING_DIGEST_SAVES: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    static FAILING_MANIFEST_CHANGES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn write_atomically(path: &Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(test)]
    if FAILING_MANIFEST_CHANGES.with(std::cell::Cell::get)
        && path
            .file_name()
            .is_some_and(|n| n != MANAGED_DIGESTS && n != MANAGED_LIST)
    {
        return false;
    }
    #[cfg(test)]
    if path.file_name().is_some_and(|n| n == MANAGED_DIGESTS)
        && FAILING_DIGEST_SAVES.with(|plan| {
            let mut plan = plan.borrow_mut();
            (!plan.is_empty()) && plan.remove(0)
        })
    {
        return false;
    }
    let temp = path.with_file_name(format!(
        ".nm-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temp);
    let Ok(mut file) = created else {
        return false;
    };
    let written = file.write_all(bytes).is_ok() && std::fs::rename(&temp, path).is_ok();
    if !written {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

pub fn hosts_dir(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join(HOSTS_DIR)
}

fn remove_own(path: &Path) -> bool {
    #[cfg(test)]
    if FAILING_MANIFEST_CHANGES.with(std::cell::Cell::get) {
        return false;
    }
    std::fs::remove_file(path).is_ok() || std::fs::symlink_metadata(path).is_err()
}

fn current_digests(path: &Path, recorded: Option<&BTreeSet<String>>) -> BTreeSet<String> {
    let mut kept = recorded.cloned().unwrap_or_default();
    if let Some(current) = read_own(path) {
        kept.insert(digest(&current));
    }
    kept
}

fn still_ours(path: &Path, recorded: Option<&BTreeSet<String>>, legacy: bool) -> bool {
    match std::fs::symlink_metadata(path) {
        Err(_) => true,
        Ok(meta) if !meta.file_type().is_file() => false,
        Ok(_) => match recorded {
            Some(recorded) => {
                read_own(path).is_some_and(|current| recorded.contains(&digest(&current)))
            }
            None => legacy,
        },
    }
}

pub fn sync_hosts(user_data_dir: &Path, places: &Places) -> Probe {
    let (hosts, unusable) = installed_hosts(places);
    sync_manifests(user_data_dir, hosts, unusable)
}

fn sync_manifests(
    user_data_dir: &Path,
    hosts: BTreeMap<String, Vec<u8>>,
    unusable: usize,
) -> Probe {
    let dir = hosts_dir(user_data_dir);
    #[cfg(target_os = "linux")]
    let dir_fd = {
        match open_private_folder(&dir) {
            Ok(dir_fd) => dir_fd,
            Err(error) => {
                log::warn!("Couldn't open Ardia's native messaging directory: {error}");
                return Probe {
                    found: hosts.len(),
                    missing: hosts.len(),
                    unusable,
                    ..Probe::default()
                };
            }
        }
    };
    #[cfg(target_os = "linux")]
    let dir = {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", dir_fd.as_raw_fd()))
    };
    #[cfg(not(target_os = "linux"))]
    if !private_folder(&dir) {
        return probe(&dir, &hosts, unusable);
    }
    let managed = read_managed(&dir);
    let digests = read_digests(&dir);
    let legacy = std::fs::symlink_metadata(dir.join(MANAGED_DIGESTS)).is_err();
    let mut now_managed = BTreeSet::new();
    let mut now_digests = Digests::new();
    let mut to_write: Vec<(&String, &Vec<u8>, bool)> = Vec::new();
    for (name, bytes) in &hosts {
        let path = manifest_path(&dir, name);
        let recorded = digests.get(name);
        let ours = (managed.contains(name) || recorded.is_some())
            && (still_ours(&path, recorded, legacy)
                || (recorded.is_none()
                    && read_own(&path).is_some_and(|current| current == *bytes)));
        if !ours && std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        if read_own(&path).is_some_and(|current| current == *bytes) {
            now_managed.insert(name.clone());
            now_digests.insert(name.clone(), BTreeSet::from([digest(bytes)]));
        } else {
            to_write.push((name, bytes, ours));
        }
    }
    let mut ahead = digests.clone();
    for (name, bytes, ours) in &to_write {
        let accepted = ahead.entry((*name).clone()).or_default();
        if *ours && let Some(current) = read_own(&manifest_path(&dir, name)) {
            accepted.insert(digest(&current));
        }
        accepted.insert(digest(bytes));
    }
    let saved_ahead = !to_write.is_empty() && ahead != digests && save_digests(&dir, &ahead);
    let recorded_ahead = to_write.is_empty() || ahead == digests || saved_ahead;
    let on_disk = if saved_ahead { &ahead } else { &digests };
    for (name, bytes, ours) in to_write {
        if recorded_ahead && write_atomically(&manifest_path(&dir, name), bytes) {
            now_managed.insert(name.clone());
            now_digests.insert(name.clone(), BTreeSet::from([digest(bytes)]));
        } else if ours {
            now_managed.insert(name.clone());
            let kept = current_digests(&manifest_path(&dir, name), digests.get(name));
            if !kept.is_empty() {
                now_digests.insert(name.clone(), kept);
            }
        }
    }
    let listed: BTreeSet<String> = managed
        .union(&digests.keys().cloned().collect::<BTreeSet<String>>())
        .cloned()
        .collect();
    let gone: Vec<String> = listed.difference(&now_managed).cloned().collect();
    for name in gone {
        let path = manifest_path(&dir, &name);
        if !hosts.contains_key(&name)
            && still_ours(&path, digests.get(&name), legacy)
            && !remove_own(&path)
        {
            let kept = current_digests(&path, digests.get(&name));
            now_managed.insert(name.clone());
            if !kept.is_empty() {
                now_digests.insert(name, kept);
            }
        }
    }
    let digests_saved = now_digests == *on_disk || save_digests(&dir, &now_digests);
    if digests_saved && now_managed != managed {
        let names: Vec<&String> = now_managed.iter().collect();
        if let Ok(bytes) = serde_json::to_vec(&names) {
            write_atomically(&dir.join(MANAGED_LIST), &bytes);
        }
    }
    probe(&dir, &hosts, unusable)
}

fn probe(dir: &Path, hosts: &BTreeMap<String, Vec<u8>>, unusable: usize) -> Probe {
    let managed = read_managed(dir);
    let mut probe = Probe {
        found: hosts.len(),
        unusable,
        ..Probe::default()
    };
    for name in hosts.keys() {
        let present = manifest_path(dir, name).exists();
        if present && managed.contains(name) {
            probe.registered += 1;
        } else if present {
            probe.kept_theirs += 1;
        } else {
            probe.missing += 1;
        }
    }
    probe
}

static LAUNCH_PROBE: Mutex<Option<Probe>> = Mutex::new(None);

pub fn launch_props() -> Map<String, Value> {
    LAUNCH_PROBE
        .lock()
        .map(|probe| probe.props())
        .unwrap_or_default()
}

#[cfg(any(target_os = "linux", test))]
fn linux_config_root(
    mut environment: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    ["CHROME_CONFIG_HOME", "XDG_CONFIG_HOME"]
        .into_iter()
        .find_map(|name| {
            environment(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        })
        .or_else(|| environment("HOME").map(|home| PathBuf::from(home).join(".config")))
        .filter(|root| root.is_absolute())
}

#[cfg(any(target_os = "linux", test))]
fn sync_linux_hosts(user_data_dir: &Path, config_root: Option<&Path>) -> Probe {
    let mut hosts = BTreeMap::new();
    let mut unusable = 0;
    if let Some(config_root) = config_root {
        let chromium = config_root.join("chromium").join(HOSTS_DIR);
        let chrome = config_root.join("google-chrome").join(HOSTS_DIR);
        match std::fs::read_dir(&chromium) {
            Ok(entries) => {
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            log::warn!("Couldn't list Chromium's native messaging hosts: {error}");
                            return Probe::default();
                        }
                    };
                    let filename = entry.file_name();
                    let Some(name) = filename
                        .to_str()
                        .and_then(|name| name.strip_suffix(".json"))
                    else {
                        continue;
                    };
                    if !host_name_is_valid(name) || chrome.join(&filename).exists() {
                        continue;
                    }
                    if let Some(bytes) = usable_system_manifest(&chromium, name) {
                        hosts.insert(name.to_owned(), bytes);
                    } else {
                        unusable += 1;
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!("Couldn't read Chromium's native messaging hosts: {error}");
                return Probe::default();
            }
        }
    }
    sync_manifests(user_data_dir, hosts, unusable)
}

#[cfg(target_os = "linux")]
pub struct LinuxHostWatch {
    watcher: crate::folder_watch::FolderWatcher,
    active: std::sync::Arc<Mutex<bool>>,
}

#[cfg(target_os = "linux")]
impl Drop for LinuxHostWatch {
    fn drop(&mut self) {
        *self.active.lock() = false;
        self.watcher.stop();
    }
}

#[cfg(target_os = "linux")]
pub fn sync_at_launch(user_data_dir: &Path) -> Option<LinuxHostWatch> {
    let root = linux_config_root(|name| std::env::var_os(name));
    let Some(root) = root else {
        *LAUNCH_PROBE.lock() = Some(sync_linux_hosts(user_data_dir, None));
        return None;
    };
    let paths = ["chromium", "google-chrome"]
        .into_iter()
        .map(|browser| {
            root.join(browser)
                .join(HOSTS_DIR)
                .to_str()
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>();
    let active = std::sync::Arc::new(Mutex::new(true));
    let initial = active.lock();
    let watcher = paths.map(|paths| {
        let running = active.clone();
        let root = root.clone();
        let user_data_dir = user_data_dir.to_path_buf();
        let watcher = crate::folder_watch::FolderWatcher::new(Box::new(move |_| {
            let running = running.lock();
            if !*running {
                return;
            }
            sync_linux_hosts(&user_data_dir, Some(&root));
            ardia_telemetry::counts::count("native_messaging_live_resyncs");
        }));
        watcher.watch(paths);
        LinuxHostWatch {
            watcher,
            active: active.clone(),
        }
    });
    *LAUNCH_PROBE.lock() = Some(sync_linux_hosts(user_data_dir, Some(&root)));
    drop(initial);
    watcher
}

#[cfg(target_os = "macos")]
static SYNCING: Mutex<()> = Mutex::new(());
#[cfg(target_os = "macos")]
static RESYNC_QUEUED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "macos")]
static WATCHED: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(target_os = "macos")]
pub fn sync_at_launch(user_data_dir: &Path) {
    let probe = {
        let _one_at_a_time = SYNCING.lock();
        sync_hosts(user_data_dir, &Places::default())
    };
    *LAUNCH_PROBE.lock() = Some(probe);
    let first = WATCHED
        .lock()
        .replace(user_data_dir.to_path_buf())
        .is_none();
    if first {
        platform::observe_activation(resync_after_activation);
    }
}

#[cfg(target_os = "macos")]
fn resync_after_activation() {
    if RESYNC_QUEUED.swap(true, Ordering::AcqRel) {
        return;
    }
    let carried = crate::counted::carried();
    let spawned = std::thread::Builder::new()
        .name("ardia-native-messaging".into())
        .spawn(move || {
            let _counting = carried.enter();
            std::thread::sleep(ACTIVATION_RESYNC_DELAY);
            RESYNC_QUEUED.store(false, Ordering::Release);
            let Some(dir) = WATCHED.lock().clone() else {
                return;
            };
            let _one_at_a_time = SYNCING.lock();
            sync_hosts(&dir, &Places::default());
        });
    if spawned.is_err() {
        RESYNC_QUEUED.store(false, Ordering::Release);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    pub fn observe_activation(run: fn()) {
        unsafe {
            let center: Option<Retained<AnyObject>> =
                msg_send![class!(NSNotificationCenter), defaultCenter];
            let queue: Option<Retained<AnyObject>> = msg_send![class!(NSOperationQueue), mainQueue];
            let (Some(center), Some(queue)) = (center, queue) else {
                return;
            };
            let block = RcBlock::new(move |_: NonNull<AnyObject>| run());
            let name = NSString::from_str("NSApplicationDidBecomeActiveNotification");
            let nothing: *const AnyObject = std::ptr::null();
            let observer: Option<Retained<AnyObject>> = msg_send![
                &*center,
                addObserverForName: &*name,
                object: nothing,
                queue: &*queue,
                usingBlock: &*block
            ];
            std::mem::forget(observer);
            std::mem::forget(block);
        }
    }
}

#[cfg(test)]
mod tests;
