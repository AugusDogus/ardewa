#[cfg(target_os = "macos")]
pub mod native;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_engine::{EngineTabId, Services};
use ardia_state::TabId;
use ardia_state::engines::tab_engine;
use ardia_state::model::PageEngine;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::site_sync::WebKitStoreBinding;
use super::telemetry::{self, SiteDataCarry, SiteDataChromiumWrites, SiteDataSkip};
use crate::coordinator::AppCoordinator;

pub const DOC: &str = "site-data-carry.json";
pub const DOC_VERSION: u64 = 1;
pub const CARRY_DEADLINE: Duration = Duration::from_millis(1500);
pub const LOOKUP_DEADLINE: Duration = Duration::from_millis(400);
pub const SAVE_DELAY: Duration = Duration::from_secs(5);
pub const MAX_SITES: usize = 400;
pub const MAX_ORIGINS: usize = 6;
pub const MAX_HOPS: usize = 6;
pub const MAX_COOKIE_KEYS: usize = 20_000;
pub const MAX_STORAGE_ORIGINS: usize = 400;
pub const TOUCH_STEP_MS: f64 = 5_000.0;
pub const HOP_WINDOW_MS: f64 = 3.0 * 60_000.0;
pub const MAX_READ_DOMAINS: usize = 64;
pub const MAX_WEBKIT_COOKIES: usize = 4000;
pub const MAX_EXPORTED: usize = 500;
pub const RECENT_LIMIT: usize = 30;

pub type Base = BTreeMap<String, String>;
type DomainGroup = (Vec<String>, Vec<String>, HashSet<String>);
pub type StillWanted = std::rc::Rc<dyn Fn() -> bool>;
type ChromiumWritten = (u64, u64, u64, HashSet<String>, u64, u64);
pub type StorageItems = Vec<(String, String)>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub expires: f64,
    #[serde(default)]
    pub session: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_key: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_key_opaque: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StorageChange {
    pub set: StorageItems,
    pub remove: Vec<String>,
}

pub fn fingerprint_of(text: &str) -> String {
    let mut low: u32 = 0x811c9dc5;
    let mut high: u32 = 0x050c5d1f;
    let mut length = 0u32;
    for code in text.encode_utf16() {
        let code = code as u32;
        low = (low ^ code).wrapping_mul(0x01000193);
        high = (high ^ code).wrapping_mul(0x01000193);
        high ^= low >> 15;
        length += 1;
    }
    format!("{}.{}.{}", base36(high), base36(low), base36(length))
}

fn base36(mut value: u32) -> String {
    if value == 0 {
        return "0".into();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while value > 0 {
        out.push(digits[(value % 36) as usize]);
        value /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

pub fn cookie_key(cookie: &PageCookie) -> String {
    let path = if cookie.path.is_empty() {
        "/"
    } else {
        &cookie.path
    };
    format!(
        "{}\u{1}{}\u{1}{path}",
        cookie.name,
        cookie.domain.to_lowercase()
    )
}

pub fn domain_of_key(key: &str) -> &str {
    key.split('\u{1}').nth(1).unwrap_or("")
}

pub fn cookie_fingerprint(cookie: &PageCookie) -> String {
    let expiry = if cookie.session || cookie.expires <= 0.0 || !cookie.expires.is_finite() {
        "s".to_owned()
    } else {
        format!("{}", (cookie.expires / 60.0).floor() as i64)
    };
    format!("{}|{expiry}", fingerprint_of(&cookie.value))
}

pub(super) fn merge_site_cookies(
    source: &[PageCookie],
    dest: &[PageCookie],
    base: &Base,
    now_seconds: f64,
    source_wins: bool,
    to: PageEngine,
    webkit_drops_count: impl Fn(&str) -> bool,
) -> Merged<PageCookie> {
    merge_into(
        &cookie_map(source, now_seconds),
        &cookie_map(dest, now_seconds),
        base,
        cookie_fingerprint,
        |source, dest| source_wins && (source.is_none() || dest.is_none()),
        |key| to == PageEngine::Webkit || webkit_drops_count(key),
        |key| to == PageEngine::Chromium || webkit_drops_count(key),
    )
}

pub(crate) fn cookie_reaches_host(domain: &str, host: &str) -> bool {
    let bare = domain.trim_start_matches('.');
    !bare.is_empty()
        && (host == bare
            || (domain.starts_with('.')
                && host
                    .strip_suffix(bare)
                    .is_some_and(|prefix| prefix.ends_with('.'))))
}

pub fn storage_fingerprint(value: &str) -> String {
    fingerprint_of(value)
}

pub fn usable_cookie(cookie: &PageCookie, now_seconds: f64) -> bool {
    !cookie.name.is_empty()
        && !cookie.domain.is_empty()
        && cookie.partition_key.as_ref().is_none_or(Value::is_null)
        && cookie.partition_key_opaque != Some(true)
        && (cookie.session || cookie.expires <= 0.0 || cookie.expires > now_seconds)
}

pub fn cookie_map(cookies: &[PageCookie], now_seconds: f64) -> BTreeMap<String, PageCookie> {
    cookies
        .iter()
        .filter(|c| usable_cookie(c, now_seconds))
        .map(|c| (cookie_key(c), c.clone()))
        .collect()
}

pub fn storage_map(items: &StorageItems) -> BTreeMap<String, String> {
    items.iter().cloned().collect()
}

pub fn bare_domain(domain: &str) -> String {
    domain.trim_matches('.').to_lowercase()
}

pub fn covered_by(domain: &str, domains: &[String]) -> bool {
    let bare = domain.to_lowercase();
    let bare = bare.trim_start_matches('.');
    !bare.is_empty()
        && domains
            .iter()
            .any(|d| bare == d || bare.ends_with(&format!(".{d}")))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Merged<T> {
    pub put: Vec<(String, T)>,
    pub drop: Vec<(String, T)>,
    pub base: Base,
    pub conflicts: u64,
    pub held: u64,
}

pub fn merge_into<T: Clone>(
    source: &BTreeMap<String, T>,
    dest: &BTreeMap<String, T>,
    base: &Base,
    fingerprint: impl Fn(&T) -> String,
    source_wins: impl Fn(Option<&T>, Option<&T>) -> bool,
    source_drops_count: impl Fn(&str) -> bool,
    dest_drops_count: impl Fn(&str) -> bool,
) -> Merged<T> {
    let mut merged = Merged {
        put: Vec::new(),
        drop: Vec::new(),
        base: base.clone(),
        conflicts: 0,
        held: 0,
    };
    let mut keys: Vec<&String> = Vec::new();
    let mut seen: HashSet<&String> = HashSet::new();
    for key in source.keys().chain(dest.keys()).chain(base.keys()) {
        if seen.insert(key) {
            keys.push(key);
        }
    }
    for key in keys {
        let s = source.get(key);
        let d = dest.get(key);
        let sf = s.map(&fingerprint);
        let df = d.map(&fingerprint);
        let bf = base.get(key).cloned();
        if sf == df {
            match sf {
                None => {
                    merged.base.remove(key);
                }
                Some(f) => {
                    merged.base.insert(key.clone(), f);
                }
            }
            continue;
        }
        let restore_dest = s.is_some() && d.is_none() && bf.is_some() && !dest_drops_count(key);
        if !restore_dest && sf == bf {
            continue;
        }
        if s.is_none() && !source_drops_count(key) {
            merged.held += 1;
            continue;
        }
        if restore_dest {
            merged.held += 1;
        } else if df != bf {
            merged.conflicts += 1;
            if !source_wins(s, d) {
                continue;
            }
        }
        if let Some(s) = s {
            merged.put.push((key.clone(), s.clone()));
        } else if let Some(d) = d {
            merged.drop.push((key.clone(), d.clone()));
        }
        match sf {
            None => {
                merged.base.remove(key);
            }
            Some(f) => {
                merged.base.insert(key.clone(), f);
            }
        }
    }
    merged
}

pub(super) fn merge_site_storage(
    source: &StorageItems,
    dest: &StorageItems,
    base: &Base,
    wins: bool,
    to: PageEngine,
    webkit_can_drop: bool,
) -> Merged<String> {
    merge_into(
        &storage_map(source),
        &storage_map(dest),
        base,
        |value| storage_fingerprint(value),
        |_, _| wins,
        |_| to == PageEngine::Webkit || webkit_can_drop,
        |_| to == PageEngine::Chromium || webkit_can_drop,
    )
}

pub fn settled_base(before: &Base, merged: &Base, moved: &[String], landed: bool) -> Base {
    if landed {
        return merged.clone();
    }
    let mut next = merged.clone();
    for key in moved {
        match before.get(key) {
            None => {
                next.remove(key);
            }
            Some(value) => {
                next.insert(key.clone(), value.clone());
            }
        }
    }
    next
}

pub fn scoped_base(base: &Base, domains: &[String]) -> Base {
    base.iter()
        .filter(|(key, _)| covered_by(domain_of_key(key), domains))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub fn chromium_cookie(cookie: &PageCookie) -> Value {
    let path = if cookie.path.is_empty() {
        "/".to_owned()
    } else {
        cookie.path.clone()
    };
    let host_only = !cookie.domain.starts_with('.');
    let host = if cookie.domain.contains(':') && !cookie.domain.starts_with('[') {
        format!("[{}]", cookie.domain)
    } else {
        cookie.domain.clone()
    };
    let mut out = json!({
        "name": cookie.name,
        "value": cookie.value,
        "path": path,
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
    });
    if host_only {
        out["url"] = json!(format!(
            "{}://{host}{path}",
            if cookie.secure { "https" } else { "http" }
        ));
    } else {
        out["domain"] = json!(cookie.domain);
    }
    let same_site = cookie
        .same_site
        .clone()
        .filter(|s| !(s == "None" && !cookie.secure));
    if let Some(same_site) = same_site {
        out["sameSite"] = json!(same_site);
    }
    if !(cookie.session || cookie.expires <= 0.0) {
        out["expires"] = json!(cookie.expires);
    }
    out
}

pub fn removal(cookie: &PageCookie) -> Value {
    json!({
        "name": cookie.name,
        "domain": cookie.domain,
        "path": if cookie.path.is_empty() { "/" } else { &cookie.path },
    })
}

pub fn keep_chromium_same_site(carried: &PageCookie, present: Option<&PageCookie>) -> PageCookie {
    let Some(present) = present else {
        return carried.clone();
    };
    let carried_same_site = carried.same_site.as_deref();
    match present.same_site.as_deref() {
        None if carried_same_site == Some("Lax") => PageCookie {
            same_site: None,
            ..carried.clone()
        },
        Some("None") if carried_same_site.is_none() && carried.secure => PageCookie {
            same_site: Some("None".into()),
            ..carried.clone()
        },
        _ => carried.clone(),
    }
}

pub fn cookie_from_devtools(value: &Value) -> Option<PageCookie> {
    let name = value.get("name")?.as_str()?.to_owned();
    let expires = value.get("expires").and_then(Value::as_f64).unwrap_or(-1.0);
    let session = value
        .get("session")
        .and_then(Value::as_bool)
        .unwrap_or(expires <= 0.0);
    Some(PageCookie {
        name,
        value: value.get("value")?.as_str()?.to_owned(),
        domain: value.get("domain")?.as_str()?.to_owned(),
        path: value
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("/")
            .to_owned(),
        expires,
        session,
        http_only: value
            .get("httpOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        secure: value
            .get("secure")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        same_site: value
            .get("sameSite")
            .and_then(Value::as_str)
            .map(str::to_owned),
        partition_key: value.get("partitionKey").cloned().filter(|v| !v.is_null()),
        partition_key_opaque: value.get("partitionKeyOpaque").and_then(Value::as_bool),
    })
}

pub fn export_wire(cookie: &PageCookie) -> Value {
    let same_site = cookie
        .same_site
        .as_deref()
        .map(str::to_lowercase)
        .unwrap_or_else(|| "unspecified".into());
    let mut entry = json!({
        "name": cookie.name,
        "value": cookie.value,
        "domain": cookie.domain,
        "path": if cookie.path.is_empty() { "/" } else { &cookie.path },
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
        "sameSite": same_site,
        "sourceScheme": if cookie.secure { "secure" } else { "nonSecure" },
    });
    if !cookie.session && cookie.expires > 0.0 {
        entry["expires"] = json!(cookie.expires * 1000.0);
    }
    entry
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineTimes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chromium: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webkit: Option<f64>,
}

impl EngineTimes {
    pub fn get(&self, engine: PageEngine) -> Option<f64> {
        match engine {
            PageEngine::Chromium => self.chromium,
            PageEngine::Webkit => self.webkit,
        }
    }

    pub fn set(&mut self, engine: PageEngine, at: f64) {
        match engine {
            PageEngine::Chromium => self.chromium = Some(at),
            PageEngine::Webkit => self.webkit = Some(at),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SiteEntry {
    #[serde(default)]
    pub at: EngineTimes,
    #[serde(default)]
    pub carried: EngineTimes,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default)]
    pub hops: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileLedger {
    #[serde(default)]
    pub sites: BTreeMap<String, SiteEntry>,
    #[serde(default)]
    pub cookies: Base,
    #[serde(default)]
    pub storage: BTreeMap<String, Base>,
}

pub type Ledger = BTreeMap<String, ProfileLedger>;

fn other(engine: PageEngine) -> PageEngine {
    ardia_state::engines::other_engine(engine)
}

fn push_capped(list: &mut Vec<String>, value: &str, cap: usize) -> bool {
    if list.iter().any(|v| v == value) {
        return false;
    }
    list.push(value.to_owned());
    if list.len() > cap {
        let extra = list.len() - cap;
        list.drain(..extra);
    }
    true
}

pub fn site_entry<'a>(ledger: &'a mut Ledger, profile: &str, site: &str) -> &'a mut SiteEntry {
    ledger
        .entry(profile.to_owned())
        .or_default()
        .sites
        .entry(site.to_owned())
        .or_default()
}

fn recent(entry: &SiteEntry) -> f64 {
    [
        entry.at.chromium,
        entry.at.webkit,
        entry.carried.chromium,
        entry.carried.webkit,
    ]
    .into_iter()
    .flatten()
    .fold(0.0, f64::max)
}

pub fn trim_sites(profile: &mut ProfileLedger) {
    if profile.sites.len() <= MAX_SITES {
        return;
    }
    let mut names: Vec<(String, f64)> = profile
        .sites
        .iter()
        .map(|(name, entry)| (name.clone(), recent(entry)))
        .collect();
    names.sort_by(|a, b| a.1.total_cmp(&b.1));
    let extra = names.len() - MAX_SITES;
    for (name, _) in names.into_iter().take(extra) {
        profile.sites.remove(&name);
    }
}

pub fn touch(
    ledger: &mut Ledger,
    profile: &str,
    site: &str,
    engine: PageEngine,
    now: f64,
    origin: Option<&str>,
) -> bool {
    let entry = site_entry(ledger, profile, site);
    let mut changed = false;
    let last = entry.at.get(engine).unwrap_or(0.0);
    if now - last >= TOUCH_STEP_MS || now < last {
        entry.at.set(engine, now);
        changed = true;
    }
    if let Some(origin) = origin
        && push_capped(&mut entry.origins, origin, MAX_ORIGINS)
    {
        changed = true;
    }
    if changed && let Some(profile) = ledger.get_mut(profile) {
        trim_sites(profile);
    }
    changed
}

pub fn note_origin(ledger: &mut Ledger, profile: &str, site: &str, origin: &str) -> bool {
    push_capped(
        &mut site_entry(ledger, profile, site).origins,
        origin,
        MAX_ORIGINS,
    )
}

pub fn add_hop(ledger: &mut Ledger, profile: &str, site: &str, hop: &str) -> bool {
    site != hop && push_capped(&mut site_entry(ledger, profile, site).hops, hop, MAX_HOPS)
}

fn webkit_time_recorded(data_dir: Option<&Path>, profile: &str, site: &str) -> bool {
    with_ledger(data_dir, |ledger| {
        ledger
            .get(profile)
            .and_then(|p| p.sites.get(site))
            .and_then(|entry| entry.at.get(PageEngine::Webkit))
            .is_some_and(|at| at > 0.0)
    })
}

pub fn needs_carry(entry: Option<&SiteEntry>, to: PageEngine, open_in_source: bool) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    let Some(carried) = entry.carried.get(to) else {
        return true;
    };
    open_in_source || entry.at.get(other(to)).unwrap_or(0.0) > carried
}

pub fn source_is_newer(
    entry: Option<&SiteEntry>,
    to: PageEngine,
    open_in_source: bool,
    open_in_dest: bool,
) -> bool {
    if open_in_source != open_in_dest {
        return open_in_source;
    }
    let source = entry.and_then(|e| e.at.get(other(to))).unwrap_or(0.0);
    let dest = entry.and_then(|e| e.at.get(to)).unwrap_or(0.0);
    source >= dest
}

fn reach_owners(profile: &ProfileLedger) -> HashMap<String, Vec<String>> {
    let mut owners: HashMap<String, Vec<String>> = HashMap::new();
    for (site, entry) in &profile.sites {
        let mut domains: Vec<&String> = vec![site];
        domains.extend(entry.hops.iter());
        let mut seen = HashSet::new();
        for domain in domains {
            if seen.insert(domain) {
                owners.entry(domain.clone()).or_default().push(site.clone());
            }
        }
    }
    owners
}

fn owners_of(domain: &str, owners: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = domain.to_lowercase().trim_start_matches('.').to_owned();
    while !rest.is_empty() {
        if let Some(list) = owners.get(&rest) {
            found.extend(list.iter().cloned());
        }
        rest = match rest.find('.') {
            Some(dot) => rest[dot + 1..].to_owned(),
            None => String::new(),
        };
    }
    found
}

fn over_cap(cookies: usize, origins: usize) -> bool {
    cookies > MAX_COOKIE_KEYS || origins > MAX_STORAGE_ORIGINS
}

pub fn cap_bases(profile: &mut ProfileLedger) {
    if !over_cap(profile.cookies.len(), profile.storage.len()) {
        return;
    }
    let owners = reach_owners(profile);
    let mut groups: BTreeMap<String, DomainGroup> = BTreeMap::new();
    for key in profile.cookies.keys() {
        let domain = domain_of_key(key).to_owned();
        let group = groups.entry(domain.clone()).or_insert_with(|| {
            (
                Vec::new(),
                Vec::new(),
                owners_of(&domain, &owners).into_iter().collect(),
            )
        });
        group.0.push(key.clone());
    }
    for origin in profile.storage.keys() {
        let host = url::Url::parse(origin)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let group = groups.entry(host.clone()).or_insert_with(|| {
            (
                Vec::new(),
                Vec::new(),
                owners_of(&host, &owners).into_iter().collect(),
            )
        });
        group.1.push(origin.clone());
    }
    let mut live: HashMap<String, usize> = HashMap::new();
    let mut by_site: HashMap<String, Vec<String>> = HashMap::new();
    let mut doomed: Vec<String> = Vec::new();
    for (domain, (_, _, owners)) in &groups {
        if owners.is_empty() {
            doomed.push(domain.clone());
            continue;
        }
        live.insert(domain.clone(), owners.len());
        for site in owners {
            by_site
                .entry(site.clone())
                .or_default()
                .push(domain.clone());
        }
    }
    let drop = |profile: &mut ProfileLedger, domain: &str| {
        if let Some((cookies, origins, _)) = groups.get(domain) {
            for key in cookies {
                profile.cookies.remove(key);
            }
            for origin in origins {
                profile.storage.remove(origin);
            }
        }
    };
    for domain in &doomed {
        drop(profile, domain);
    }
    let mut names: Vec<(String, f64)> = profile
        .sites
        .iter()
        .map(|(name, entry)| (name.clone(), recent(entry)))
        .collect();
    names.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (name, _) in names {
        if !over_cap(profile.cookies.len(), profile.storage.len()) {
            return;
        }
        profile.sites.remove(&name);
        for domain in by_site.get(&name).cloned().unwrap_or_default() {
            let left = live.get(&domain).copied().unwrap_or(1).saturating_sub(1);
            live.insert(domain.clone(), left);
            if left == 0 {
                drop(profile, &domain);
            }
        }
    }
}

pub fn forget_session_cookies(ledger: &mut Ledger) {
    for profile in ledger.values_mut() {
        profile
            .cookies
            .retain(|_, fingerprint| !fingerprint.ends_with("|s"));
    }
}

pub fn read_ledger(text: &str) -> Ledger {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Ledger::new();
    };
    let Some(profiles) = value.get("profiles").and_then(Value::as_object) else {
        return Ledger::new();
    };
    let mut ledger = Ledger::new();
    for (name, value) in profiles {
        let Ok(mut profile) = serde_json::from_value::<ProfileLedger>(value.clone()) else {
            continue;
        };
        for entry in profile.sites.values_mut() {
            let keep = |list: &mut Vec<String>, cap: usize| {
                if list.len() > cap {
                    let extra = list.len() - cap;
                    list.drain(..extra);
                }
            };
            keep(&mut entry.origins, MAX_ORIGINS);
            keep(&mut entry.hops, MAX_HOPS);
        }
        trim_sites(&mut profile);
        cap_bases(&mut profile);
        ledger.insert(name.clone(), profile);
    }
    forget_session_cookies(&mut ledger);
    ledger
}

pub fn ledger_json(ledger: &Ledger) -> String {
    json!({ "profiles": ledger, "version": DOC_VERSION }).to_string()
}

pub fn web_origin(url: &str) -> Option<String> {
    super::site_settings::origin_of(url)
}

pub fn host_of_origin(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_lowercase))
        .unwrap_or_default()
}

pub async fn with_deadline<T: 'static>(
    work: impl Future<Output = T> + 'static,
    limit: Duration,
    fallback: T,
) -> T {
    let timeout = crate::counted::sleep_under("ardia-site-data-deadline", limit);
    let work = work.fuse();
    let timeout = timeout.fuse();
    futures::pin_mut!(work, timeout);
    futures::select! {
        answer = work => answer,
        _ = timeout => fallback,
    }
}

#[derive(Default)]
struct Book {
    ledger: Option<Ledger>,
    path: Option<PathBuf>,
    domains: HashMap<String, String>,
    save_pending: bool,
    trails: HashMap<TabId, Vec<(String, f64)>>,
    under_way: HashMap<String, u64>,
    next_carry: u64,
    commits: HashMap<String, CommitLog>,
    clears: HashMap<String, u64>,
    clearing: HashMap<String, usize>,
    writing: HashMap<String, usize>,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn with_book<T>(run: impl FnOnce(&mut Book) -> T) -> T {
    let mut guard = BOOK.lock();
    run(guard.get_or_insert_with(Book::default))
}

pub(crate) fn carry_under_way(key: &str) -> bool {
    with_book(|book| book.under_way.contains_key(key))
}

#[derive(Clone)]
struct RunningCarry {
    generation: u64,
    liveness: Rc<CarryLiveness>,
    claim: std::rc::Weak<CarryClaim>,
    result: CarryResult,
}

struct CarryLiveness {
    store: Option<StillWanted>,
    participants: std::cell::RefCell<Vec<Option<StillWanted>>>,
}

impl CarryLiveness {
    fn is_current(&self) -> bool {
        self.store.as_ref().is_none_or(|still| still())
            && self
                .participants
                .borrow()
                .iter()
                .any(|still| still.as_ref().is_none_or(|still| still()))
    }
}

type CarryResult = Rc<Settlement>;

#[derive(Default)]
struct Settlement {
    carry: std::cell::Cell<Option<SiteDataCarry>>,
    waiting: std::cell::RefCell<Vec<oneshot::Sender<()>>>,
}

impl Settlement {
    fn get(&self) -> Option<SiteDataCarry> {
        self.carry.get()
    }

    fn settle(&self, carry: SiteDataCarry) {
        if self.carry.get().is_none() {
            self.carry.set(Some(carry));
        }
        self.wake();
    }

    fn wake(&self) {
        for waiting in self.waiting.borrow_mut().drain(..) {
            let _ = waiting.send(());
        }
    }

    fn signal(&self) -> oneshot::Receiver<()> {
        let (wake, signal) = oneshot::channel();
        self.waiting.borrow_mut().push(wake);
        signal
    }
}

thread_local! {
    static RUNNING_CARRIES: std::cell::RefCell<HashMap<String, RunningCarry>> =
        std::cell::RefCell::new(HashMap::new());
}

fn running_carry(key: &str) -> Option<RunningCarry> {
    let generation = with_book(|book| book.under_way.get(key).copied())?;
    RUNNING_CARRIES.with(|running| {
        running
            .borrow()
            .get(key)
            .filter(|carry| carry.generation == generation)
            .cloned()
    })
}

#[cfg(test)]
fn running_carry_wanted(key: &str) -> Option<bool> {
    running_carry(key).map(|current| current.liveness.is_current())
}

fn until_settled(
    claim: std::rc::Weak<CarryClaim>,
    result: CarryResult,
) -> LocalBoxFuture<'static, SiteDataCarry> {
    async move {
        if result.get().is_none() && claim.strong_count() > 0 {
            let signal = result.signal();
            let _ = with_deadline(signal, CARRY_DEADLINE, Ok(())).await;
        }
        result.get().unwrap_or_default()
    }
    .boxed_local()
}

fn claimed_carry<F: Future<Output = SiteDataCarry> + 'static>(
    key: String,
    store: Option<StillWanted>,
    still: Option<StillWanted>,
    work: impl FnOnce(Rc<CarryClaim>, StillWanted) -> F,
) -> LocalBoxFuture<'static, SiteDataCarry> {
    let running = running_carry(&key);
    if let Some(current) = running.as_ref().filter(|carry| carry.liveness.is_current()) {
        current.liveness.participants.borrow_mut().push(still);
        return until_settled(current.claim.clone(), current.result.clone());
    }
    if running.is_none() && carry_under_way(&key) {
        return super::site_sync::until_carried(key);
    }
    let generation = with_book(|book| {
        book.next_carry += 1;
        book.under_way.insert(key.clone(), book.next_carry);
        book.next_carry
    });
    let liveness = Rc::new(CarryLiveness {
        store,
        participants: std::cell::RefCell::new(vec![still]),
    });
    let result: CarryResult = Rc::default();
    let claim = Rc::new(CarryClaim {
        key: key.clone(),
        generation,
        result: Rc::clone(&result),
    });
    RUNNING_CARRIES.with(|running| {
        running.borrow_mut().insert(
            key,
            RunningCarry {
                generation,
                liveness: liveness.clone(),
                claim: Rc::downgrade(&claim),
                result,
            },
        )
    });
    let work = work(Rc::clone(&claim), Rc::new(move || liveness.is_current()));
    async move {
        let carry = work.await;
        claim.settle(carry);
        drop(claim);
        carry
    }
    .boxed_local()
}

pub const CLEAR_WAIT: Duration = Duration::from_millis(1500);

pub fn clear_epoch(profile: &str) -> u64 {
    with_book(|book| book.clears.get(profile).copied().unwrap_or(0))
}

pub(super) fn invalidate_profile_epoch(profile: &str) {
    with_book(|book| *book.clears.entry(profile.to_owned()).or_default() += 1);
}

fn clearing_now(profile: &str) -> bool {
    with_book(|book| book.clearing.contains_key(profile))
}

fn writes_in_flight(profile: &str) -> usize {
    with_book(|book| book.writing.get(profile).copied().unwrap_or(0))
}

pub fn write_allowed(profile: &str, epoch: u64) -> bool {
    with_book(|book| {
        book.clears.get(profile).copied().unwrap_or(0) == epoch
            && !book.clearing.contains_key(profile)
    })
}

fn claim_write(profile: &str, epoch: u64) -> Option<WriteClaim> {
    with_book(|book| {
        let current = book.clears.get(profile).copied().unwrap_or(0);
        if current != epoch || book.clearing.contains_key(profile) {
            return None;
        }
        *book.writing.entry(profile.to_owned()).or_insert(0) += 1;
        Some(WriteClaim(profile.to_owned()))
    })
}

struct WriteClaim(String);

impl Drop for WriteClaim {
    fn drop(&mut self) {
        with_book(|book| {
            if let Some(count) = book.writing.get_mut(&self.0) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    book.writing.remove(&self.0);
                }
            }
        });
    }
}

async fn settle_clears(profile: &str) {
    let began = Instant::now();
    while clearing_now(profile) && began.elapsed() < CLEAR_WAIT {
        let _ = super::site_sync::sleeper(super::site_sync::UNDER_WAY_POLL).await;
    }
}

pub fn begin_site_data_clear(profile: &str) -> LocalBoxFuture<'static, bool> {
    let consent = ardia_telemetry::counts::consent_in_scope();
    with_book(|book| {
        *book.clears.entry(profile.to_owned()).or_insert(0) += 1;
        *book.clearing.entry(profile.to_owned()).or_insert(0) += 1;
    });
    #[cfg(target_os = "macos")]
    {
        let cancelled = native::cancel_queued_writes(profile);
        if cancelled > 0 {
            ardia_telemetry::counts::add_for(
                consent.as_ref(),
                "site_data_writes_cancelled_by_clear",
                cancelled as u64,
            );
        }
    }
    let profile = profile.to_owned();
    ardia_telemetry::counts::counting_in(consent, async move {
        let began = Instant::now();
        while writes_in_flight(&profile) > 0 {
            if began.elapsed() >= CLEAR_WAIT {
                telemetry::note_site_data_skip(SiteDataSkip::ClearWaitTimeout);
                return false;
            }
            let _ = super::site_sync::sleeper(super::site_sync::UNDER_WAY_POLL).await;
        }
        true
    })
    .boxed_local()
}

struct SiteClearGuard(Option<String>);

impl Drop for SiteClearGuard {
    fn drop(&mut self) {
        if let Some(profile) = self.0.take() {
            end_site_data_clear(None, &profile, false, false);
        }
    }
}

pub(super) fn suffix_subdomain_of(host: &str, target_site: &str) -> Option<String> {
    let bare = bare_domain(host);
    let target = bare_domain(target_site);
    if bare.is_empty() || target.is_empty() || bare == target {
        return None;
    }
    bare.ends_with(&format!(".{target}")).then_some(bare)
}

pub fn same_registrable_site_in(
    candidate_host: &str,
    target_site: &str,
    resolved: &HashMap<String, String>,
) -> bool {
    let bare = bare_domain(candidate_host);
    let target = bare_domain(target_site);
    if bare.is_empty() || target.is_empty() {
        return false;
    }
    if bare == target {
        return true;
    }
    bare.ends_with(&format!(".{target}")) && resolved.get(&bare).is_some_and(|site| site == &target)
}

fn ledger_site_clear_candidates(
    data_dir: Option<&Path>,
    profile: &str,
    target_site: &str,
) -> Vec<String> {
    with_ledger(data_dir, |ledger| {
        let Some(p) = ledger.get(profile) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for key in p.cookies.keys() {
            if let Some(host) = suffix_subdomain_of(domain_of_key(key), target_site) {
                out.push(host);
            }
        }
        for origin in p.storage.keys() {
            if let Some(host) = suffix_subdomain_of(&host_of_origin(origin), target_site) {
                out.push(host);
            }
        }
        out
    })
}

pub fn forget_site_bases(
    data_dir: Option<&Path>,
    profile: &str,
    target_site: &str,
    resolved: &HashMap<String, String>,
    cookies: bool,
    storage: bool,
) {
    let target = bare_domain(target_site);
    if target.is_empty() || (!cookies && !storage) {
        return;
    }
    let changed = with_ledger(data_dir, |ledger| {
        let Some(p) = ledger.get_mut(profile) else {
            return false;
        };
        let cookies_before = p.cookies.len();
        let storage_before = p.storage.len();
        if cookies {
            p.cookies
                .retain(|key, _| !same_registrable_site_in(domain_of_key(key), &target, resolved));
        }
        if storage {
            p.storage.retain(|origin, _| {
                !same_registrable_site_in(&host_of_origin(origin), &target, resolved)
            });
        }
        p.cookies.len() != cookies_before || p.storage.len() != storage_before
    });
    if changed {
        save_now();
    }
}

#[cfg(target_os = "macos")]
type WebKitClearSnapshot = native::SiteClearSnapshot;

#[cfg(not(target_os = "macos"))]
struct WebKitClearSnapshot;

fn snapshot_webkit_site_clear(
    profile: &str,
    target_site: &str,
) -> LocalBoxFuture<'static, (WebKitClearSnapshot, Vec<String>, bool)> {
    #[cfg(target_os = "macos")]
    {
        native::snapshot_site_clear(profile, target_site)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (profile, target_site);
        futures::future::ready((WebKitClearSnapshot, Vec::new(), true)).boxed_local()
    }
}

fn execute_webkit_site_clear(
    snapshot: WebKitClearSnapshot,
    target_site: &str,
    resolved: &HashMap<String, String>,
) -> LocalBoxFuture<'static, (u64, bool)> {
    #[cfg(target_os = "macos")]
    {
        native::execute_site_clear(snapshot, target_site, resolved)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (snapshot, target_site, resolved);
        futures::future::ready((0, true)).boxed_local()
    }
}

fn resolve_domains_with_engine(
    engine: Arc<dyn ardia_engine::BrowserEngine>,
    hosts: Vec<String>,
) -> LocalBoxFuture<'static, HashMap<String, String>> {
    let mut resolved = HashMap::new();
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    with_book(|book| {
        for host in hosts {
            let bare = bare_domain(&host);
            if bare.is_empty() || !seen.insert(bare.clone()) {
                continue;
            }
            if let Some(site) = book.domains.get(&bare) {
                resolved.insert(bare, site.clone());
            } else {
                missing.push(bare);
            }
        }
    });
    if missing.is_empty() {
        return futures::future::ready(resolved).boxed_local();
    }
    async move {
        for chunk in missing.chunks(256) {
            let chunk_vec = chunk.to_vec();
            let reply = Services::new(engine.as_ref(), "")
                .sites()
                .registrable_domains(&chunk_vec);
            let work = async move {
                let mut batch = Vec::new();
                if let Ok(value) = reply.await
                    && let Some(domains) = value.get("domains").and_then(Value::as_array)
                {
                    for (host, domain) in chunk_vec.iter().zip(domains) {
                        if let Some(domain) = domain.as_str() {
                            let site = bare_domain(domain);
                            if !site.is_empty()
                                && (host == &site || host.ends_with(&format!(".{site}")))
                            {
                                remember_domain(host, &site);
                                batch.push((host.clone(), site));
                            }
                        }
                    }
                }
                batch
            };
            for (host, site) in with_deadline(work, LOOKUP_DEADLINE, Vec::new()).await {
                resolved.insert(host, site);
            }
        }
        resolved
    }
    .boxed_local()
}

pub fn end_site_data_clear(data_dir: Option<&Path>, profile: &str, site_data: bool, history: bool) {
    with_book(|book| {
        *book.clears.entry(profile.to_owned()).or_insert(0) += 1;
        if let Some(count) = book.clearing.get_mut(profile) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                book.clearing.remove(profile);
            }
        }
    });
    if !site_data && !history {
        return;
    }
    with_ledger(data_dir, |ledger| {
        if let Some(p) = ledger.get_mut(profile) {
            if site_data {
                p.cookies.clear();
                p.storage.clear();
            }
            if history {
                p.sites.clear();
            }
        }
    });
    save_now();
}

const MAX_RECENT_COMMITS: usize = 64;

#[derive(Default)]
struct CommitLog {
    count: u64,
    recent: std::collections::VecDeque<(u64, Vec<String>, Vec<String>)>,
}

fn commit_count(profile: &str) -> u64 {
    with_book(|book| book.commits.get(profile).map_or(0, |log| log.count))
}

fn note_commit(profile: &str, domains: &[String], origins: &[String]) {
    with_book(|book| {
        let log = book.commits.entry(profile.to_owned()).or_default();
        log.count += 1;
        let at = log.count;
        log.recent
            .push_back((at, domains.to_vec(), origins.to_vec()));
        if log.recent.len() > MAX_RECENT_COMMITS {
            log.recent.pop_front();
        }
    });
}

fn shares_domain(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| covered_by(x, b)) || b.iter().any(|y| covered_by(y, a))
}

fn committed_since(profile: &str, seen: u64, domains: &[String], origins: &[String]) -> bool {
    with_book(|book| {
        let Some(log) = book.commits.get(profile) else {
            return false;
        };
        if log.count == seen {
            return false;
        }
        let since: Vec<_> = log.recent.iter().filter(|(at, _, _)| *at > seen).collect();
        if (since.len() as u64) < log.count - seen {
            return true;
        }
        since
            .iter()
            .any(|(_, committed_domains, committed_origins)| {
                shares_domain(committed_domains, domains)
                    || committed_origins.iter().any(|o| origins.contains(o))
            })
    })
}

#[derive(Default)]
struct Lane {
    busy: bool,
    waiting: std::collections::VecDeque<oneshot::Sender<()>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LaneKey {
    profile: String,
    origin: Option<String>,
}

thread_local! {
    static CARRY_LANES: std::cell::RefCell<HashMap<LaneKey, Lane>> =
        std::cell::RefCell::new(HashMap::new());
}

pub(super) struct LaneTurn(LaneKey);

impl Drop for LaneTurn {
    fn drop(&mut self) {
        let _ = CARRY_LANES.try_with(|lanes| {
            let mut lanes = lanes.borrow_mut();
            let Some(lane) = lanes.get_mut(&self.0) else {
                return;
            };
            while let Some(next) = lane.waiting.pop_front() {
                if next.send(()).is_ok() {
                    return;
                }
            }
            lanes.remove(&self.0);
        });
    }
}

fn enter_commit_lane(profile: &str) -> LocalBoxFuture<'static, LaneTurn> {
    enter_lane(LaneKey {
        profile: profile.to_owned(),
        origin: None,
    })
}

pub(super) fn enter_storage_write_lane(
    profile: &str,
    origin: &str,
) -> LocalBoxFuture<'static, LaneTurn> {
    enter_lane(LaneKey {
        profile: profile.to_owned(),
        origin: Some(origin.to_owned()),
    })
}

fn enter_lane(key: LaneKey) -> LocalBoxFuture<'static, LaneTurn> {
    async move {
        let wait = CARRY_LANES.with(|lanes| {
            let mut lanes = lanes.borrow_mut();
            let lane = lanes.entry(key.clone()).or_default();
            if !lane.busy {
                lane.busy = true;
                return None;
            }
            let (turn, wait) = oneshot::channel();
            lane.waiting.push_back(turn);
            Some(wait)
        });
        let mut queued = QueuedForLane {
            key: Some(key),
            wait,
        };
        if let Some(wait) = queued.wait.as_mut() {
            let _ = wait.await;
        }
        queued.wait = None;
        LaneTurn(queued.key.take().expect("a lane waiter has a key"))
    }
    .boxed_local()
}

struct QueuedForLane {
    key: Option<LaneKey>,
    wait: Option<oneshot::Receiver<()>>,
}

impl Drop for QueuedForLane {
    fn drop(&mut self) {
        if let Some(mut wait) = self.wait.take()
            && matches!(wait.try_recv(), Ok(Some(())))
        {
            drop(LaneTurn(self.key.take().expect("a lane waiter has a key")));
        }
    }
}

struct CarryClaim {
    key: String,
    generation: u64,
    result: CarryResult,
}

impl CarryClaim {
    fn settle(&self, carry: SiteDataCarry) {
        self.result.settle(carry);
    }
}

impl Drop for CarryClaim {
    fn drop(&mut self) {
        self.result.wake();
        with_book(|book| {
            if book.under_way.get(&self.key) == Some(&self.generation) {
                book.under_way.remove(&self.key);
            }
        });
        let _ = RUNNING_CARRIES.try_with(|running| {
            let mut running = running.borrow_mut();
            if running
                .get(&self.key)
                .is_some_and(|carry| carry.generation == self.generation)
            {
                running.remove(&self.key);
            }
        });
    }
}

pub(crate) fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

pub(crate) fn with_ledger<T>(data_dir: Option<&Path>, run: impl FnOnce(&mut Ledger) -> T) -> T {
    with_book(|book| {
        if book.ledger.is_none() {
            let path = data_dir.map(|dir| dir.join(DOC));
            let text = path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            book.ledger = Some(read_ledger(&text));
            book.path = path;
        }
        run(book.ledger.get_or_insert_with(Ledger::new))
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static SAVES_ASKED: std::cell::RefCell<Vec<Option<ardia_telemetry::Consent>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn save_now() {
    let consent = ardia_telemetry::counts::consent_in_scope();
    #[cfg(test)]
    SAVES_ASKED.with(|asked| asked.borrow_mut().push(consent.clone()));
    save_now_under(consent);
}

fn save_now_under(consent: Option<ardia_telemetry::Consent>) {
    let (path, text) = with_book(|book| {
        book.save_pending = false;
        (
            book.path.clone(),
            book.ledger.as_ref().map(ledger_json).unwrap_or_default(),
        )
    });
    let Some(path) = path else {
        return;
    };
    let saving = consent.clone();
    let started = crate::counted::thread_under("ardia-site-data-save", consent, move || {
        write_ledger_file(&path, &text, saving)
    });
    if let Err(problem) = started {
        log::debug!("the site data ledger save didn't start: {problem}");
    }
}

fn write_ledger_file(path: &Path, text: &str, consent: Option<ardia_telemetry::Consent>) {
    let staging = path.with_extension("json.tmp");
    if std::fs::write(&staging, text).is_ok() {
        let _ = std::fs::rename(&staging, path);
    } else {
        ardia_telemetry::counts::counting_under(consent, || {
            telemetry::note_site_data_skip(SiteDataSkip::Failure);
        });
    }
}

pub(crate) fn save_soon() {
    let start = with_book(|book| !std::mem::replace(&mut book.save_pending, true));
    if start {
        let consent = ardia_telemetry::counts::consent_in_scope();
        let saving = consent.clone();
        let started =
            crate::counted::thread_under("ardia-site-data-save-soon", consent, move || {
                std::thread::sleep(SAVE_DELAY);
                save_now_under(saving);
            });
        if let Err(problem) = started {
            log::debug!("the site data ledger save didn't start: {problem}");
        }
    }
}

pub fn site_of_host(host: &str) -> String {
    let bare = bare_domain(host);
    with_book(|book| book.domains.get(&bare).cloned()).unwrap_or(bare)
}

pub fn knows_host(host: &str) -> bool {
    with_book(|book| book.domains.contains_key(&bare_domain(host)))
}

pub fn remember_domain(host: &str, domain: &str) {
    let bare = bare_domain(host);
    let site = bare_domain(domain);
    if bare.is_empty() || site.is_empty() || !(bare == site || bare.ends_with(&format!(".{site}")))
    {
        return;
    }
    with_book(|book| {
        if book.domains.len() >= 4000
            && let Some(first) = book.domains.keys().next().cloned()
        {
            book.domains.remove(&first);
        }
        book.domains.insert(bare, site);
    });
}

#[derive(Clone, Debug, Default)]
struct ChromiumRead {
    cookies: Vec<PageCookie>,
    storage: BTreeMap<String, Option<StorageItems>>,
    page: Option<EngineTabId>,
}

#[derive(Clone, Debug, Default)]
pub struct WebKitRead {
    pub cookies: Vec<PageCookie>,
    pub storage: BTreeMap<String, Option<StorageItems>>,
}

#[cfg(any(target_os = "macos", test))]
async fn finish_webkit_read<F: Future<Output = Option<StorageItems>>>(
    cookies: Vec<PageCookie>,
    origins: impl IntoIterator<Item = (String, String)>,
    still: &StillWanted,
    mut read_storage: impl FnMut(String) -> F,
) -> Option<WebKitRead> {
    if !still() {
        return None;
    }
    let mut storage = BTreeMap::new();
    for (origin, root) in origins {
        let items = read_storage(root).await;
        if !still() {
            return None;
        }
        storage.insert(origin, items);
    }
    Some(WebKitRead { cookies, storage })
}

type CookieReadCompleted = Box<dyn FnOnce()>;

#[derive(Default)]
struct WebKitReadGrants {
    cookies: HashMap<String, u64>,
    storage: HashMap<String, u64>,
}

#[cfg(test)]
type WebKitReadFixture = Box<
    dyn FnOnce(CookieReadCompleted, StillWanted) -> LocalBoxFuture<'static, Option<WebKitRead>>,
>;

#[cfg(test)]
type WebKitWriteFixture = Box<
    dyn FnOnce(
        Vec<PageCookie>,
        BTreeMap<String, StorageChange>,
        Option<StillWanted>,
    ) -> LocalBoxFuture<'static, Option<WebKitWritten>>,
>;

#[cfg(test)]
thread_local! {
    static WEBKIT_WRITE_FIXTURE: std::cell::RefCell<Option<WebKitWriteFixture>> = const { std::cell::RefCell::new(None) };
    static WEBKIT_READ_FIXTURE: std::cell::RefCell<Option<WebKitReadFixture>> = const { std::cell::RefCell::new(None) };
}

struct ChromiumDeletionProof {
    read: WebKitReadGrants,
    observed: HashMap<String, Arc<HashMap<String, u64>>>,
}

fn restore_base_key(before: &Base, merged: &mut Base, key: &str) {
    if let Some(value) = before.get(key) {
        merged.insert(key.to_owned(), value.clone());
    } else {
        merged.remove(key);
    }
}

struct CarryWrite {
    webkit_restore: Option<(u64, Vec<String>)>,
    chromium_deletions: Option<ChromiumDeletionProof>,
    binding: WebKitStoreBinding,
    site: String,
    to: PageEngine,
    data_dir: Option<PathBuf>,
    put: Vec<PageCookie>,
    drop: Vec<PageCookie>,
    storage: BTreeMap<String, StorageChange>,
    page: Option<EngineTabId>,
    cookie_base: Base,
    cookies: Merged<PageCookie>,
    storage_merges: Vec<(String, Base, Merged<String>)>,
    conflicts: u64,
    writing: bool,
    present: Vec<PageCookie>,
    still: Option<StillWanted>,
    carrying: Option<Rc<CarryClaim>>,
    turn: Option<LaneTurn>,
    domains: Vec<String>,
    origins: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebKitWritten {
    pub cookies: u64,
    pub removed: u64,
    pub storage: u64,
    storage_origins: HashSet<String>,
}

#[cfg(any(target_os = "macos", test))]
async fn write_webkit_storage<F: Future<Output = u64>>(
    mut result: WebKitWritten,
    storage: BTreeMap<String, StorageChange>,
    still: impl Fn() -> bool,
    mut write: impl FnMut(&str, &StorageChange) -> F,
) -> WebKitWritten {
    for (origin, change) in storage {
        if !still() {
            break;
        }
        let wanted = (change.set.len() + change.remove.len()) as u64;
        if wanted == 0 {
            continue;
        }
        let written = write(&origin, &change).await;
        result.storage += written;
        if written >= wanted {
            result.storage_origins.insert(origin);
        }
    }
    result
}

fn parse_items(value: &Value) -> Option<StorageItems> {
    let list = value
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())?;
    Some(
        list.iter()
            .filter_map(|pair| {
                let pair = pair.as_array()?;
                Some((
                    pair.first()?.as_str()?.to_owned(),
                    pair.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect(),
    )
}

impl AppCoordinator {
    pub fn clear_one_site(
        &self,
        engine: Arc<dyn ardia_engine::BrowserEngine>,
        dir: String,
        carry_profile: String,
        origin: String,
    ) -> oneshot::Receiver<ardia_engine::EngineResult<Value>> {
        let (answer, reply) = oneshot::channel();
        let settled = begin_site_data_clear(&carry_profile);
        let guard = SiteClearGuard(Some(carry_profile.clone()));
        let data_dir = self.config().data_dir.clone();
        let host = web_origin(&origin)
            .map(|o| host_of_origin(&o))
            .unwrap_or_default();
        let consent = ardia_telemetry::counts::consent_in_scope();
        self.spawn_under(consent, async move {
            let _guard = guard;
            let drained = settled.await;
            let off_the_record = carry_profile.contains('@');
            let mut cleared = Services::new(engine.as_ref(), &dir)
                .sites()
                .clear_data_in(&origin, off_the_record)
                .await;
            let mut wk_cookies = 0u64;
            let mut local_ok = drained;
            if let Ok(value) = cleared.as_mut() {
                let engine_domain = value
                    .as_object_mut()
                    .and_then(|obj| obj.remove("domain"))
                    .and_then(|d| d.as_str().map(bare_domain))
                    .filter(|d| !d.is_empty());
                if !host.is_empty() {
                    let (target_site, site_resolved) = if let Some(domain) = engine_domain {
                        remember_domain(&host, &domain);
                        (domain, true)
                    } else {
                        let looked_up =
                            resolve_domains_with_engine(Arc::clone(&engine), vec![host.clone()])
                                .await;
                        if let Some(site) = looked_up.get(&host) {
                            (site.clone(), true)
                        } else {
                            (host.clone(), false)
                        }
                    };
                    let mut all_candidates = ledger_site_clear_candidates(
                        data_dir.as_deref(),
                        &carry_profile,
                        &target_site,
                    );
                    let (wk_snapshot, wk_candidates, listed_ok) =
                        snapshot_webkit_site_clear(&carry_profile, &target_site).await;
                    all_candidates.extend(wk_candidates);
                    let mut resolved =
                        resolve_domains_with_engine(Arc::clone(&engine), all_candidates.clone())
                            .await;
                    if site_resolved {
                        resolved.insert(host.clone(), target_site.clone());
                    }
                    let all_candidates_resolved = all_candidates
                        .iter()
                        .all(|h| resolved.contains_key(&bare_domain(h)));
                    let (deleted, webkit_ok) =
                        execute_webkit_site_clear(wk_snapshot, &target_site, &resolved).await;
                    wk_cookies = deleted;
                    let chromium_cookies_ok =
                        value.get("cookies").and_then(Value::as_u64).is_some();
                    let chromium_storage_ok = value
                        .get("storage")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let scope_ok =
                        site_resolved && listed_ok && all_candidates_resolved && webkit_ok;
                    forget_site_bases(
                        data_dir.as_deref(),
                        &carry_profile,
                        &target_site,
                        &resolved,
                        chromium_cookies_ok && scope_ok,
                        chromium_storage_ok && scope_ok,
                    );
                    local_ok = drained && scope_ok;
                }
                if let Some(obj) = value.as_object_mut() {
                    if let Some(n) = obj.get("cookies").and_then(Value::as_u64) {
                        obj.insert("cookies".into(), json!(n + wk_cookies));
                    }
                    let chromium_storage =
                        obj.get("storage").and_then(Value::as_bool).unwrap_or(false);
                    obj.insert("storage".into(), json!(chromium_storage && local_ok));
                }
            }
            drop(_guard);
            let _ = answer.send(cleared);
        });
        reply
    }

    pub fn carries_site_data(&self) -> bool {
        self.store()
            .snapshot()
            .settings
            .engine_switch_carries_site_data
    }

    pub(crate) fn note_site_visit(&self, tab: &TabId, engine: PageEngine, url: &str) {
        let state = self.store().snapshot();
        let Some(listed) = state.tab(tab.as_str()) else {
            return;
        };
        if listed.is_incognito() {
            return;
        }
        let Some(origin) = web_origin(url) else {
            return;
        };
        let host = host_of_origin(&origin);
        let learn = self.learn_domains(vec![host.clone()]);
        self.spawn_under(crate::counted::token(), learn);
        let profile = state.engine_profile(&listed.profile_id);
        let site = site_of_host(&host);
        let now = now_ms();
        let data_dir = self.config().data_dir.clone();
        let mut changed = with_ledger(data_dir.as_deref(), |ledger| {
            touch(ledger, &profile, &site, engine, now, Some(&origin))
        });
        let hop = with_book(|book| {
            let trail = book.trails.entry(tab.clone()).or_default();
            if trail.last().map(|(s, _)| s.as_str()) != Some(site.as_str()) {
                trail.push((site.clone(), now));
                if trail.len() > 3 {
                    trail.remove(0);
                }
            }
            match trail.as_slice() {
                [(a, at), (b, _), (c, _)] if a == c && b != c && now - at < HOP_WINDOW_MS => {
                    Some((c.clone(), b.clone()))
                }
                _ => None,
            }
        });
        if let Some((site, hop)) = hop {
            changed |= with_ledger(data_dir.as_deref(), |ledger| {
                add_hop(ledger, &profile, &site, &hop)
            });
        }
        if changed {
            save_soon();
        }
        let gone: Vec<TabId> = with_book(|book| {
            book.trails
                .keys()
                .filter(|t| state.tab(t.as_str()).is_none())
                .cloned()
                .collect()
        });
        if !gone.is_empty() {
            with_book(|book| {
                for tab in gone {
                    book.trails.remove(&tab);
                }
            });
        }
    }

    pub(crate) fn learn_domains(&self, hosts: Vec<String>) -> LocalBoxFuture<'static, ()> {
        let wanted: Vec<String> = hosts
            .into_iter()
            .map(|h| bare_domain(&h))
            .filter(|h| !h.is_empty() && !knows_host(h))
            .take(256)
            .collect();
        let Some(engine) = self.engine().filter(|_| !wanted.is_empty()) else {
            return futures::future::ready(()).boxed_local();
        };
        let reply = Services::new(engine.as_ref(), "")
            .sites()
            .registrable_domains(&wanted);
        let work = async move {
            if let Ok(value) = reply.await
                && let Some(domains) = value.get("domains").and_then(Value::as_array)
            {
                for (host, domain) in wanted.iter().zip(domains) {
                    if let Some(domain) = domain.as_str() {
                        remember_domain(host, domain);
                    }
                }
            }
        };
        with_deadline(work, LOOKUP_DEADLINE, ()).boxed_local()
    }

    fn live_chromium_pages(&self, profile: &str) -> Vec<(EngineTabId, Option<String>)> {
        let state = self.store().snapshot();
        #[expect(
            clippy::needless_collect,
            reason = "the collect releases the bridge lock before the state lookups"
        )]
        let bound: Vec<(TabId, EngineTabId)> = self
            .bridge
            .lock()
            .tabs
            .iter()
            .map(|(tab, engine_tab)| (tab.clone(), *engine_tab))
            .collect();
        bound
            .into_iter()
            .filter_map(|(tab, engine_tab)| {
                let listed = state.tab(tab.as_str())?;
                (!listed.is_incognito()
                    && state.engine_profile(&listed.profile_id) == profile
                    && tab_engine(&state, tab.as_str()) == PageEngine::Chromium)
                    .then(|| (engine_tab, web_origin(&listed.url)))
            })
            .collect()
    }

    pub(crate) fn open_in(&self, profile: &str, site: &str, engine: PageEngine) -> bool {
        let state = self.store().snapshot();
        state.tabs.values().any(|tab| {
            !tab.is_incognito()
                && state.engine_profile(&tab.profile_id) == profile
                && web_origin(&tab.url).is_some_and(|o| site_of_host(&host_of_origin(&o)) == site)
                && tab_engine(&state, tab.id.as_str()) == engine
                && (super::page::has(&tab.id) || self.engine_tab(&tab.id).is_some())
        })
    }

    fn profile_dir_of(&self, profile: &str) -> Option<String> {
        let state = self.store().snapshot();
        let id = state
            .profiles
            .values()
            .find(|p| p.engine_profile() == profile)
            .map(|p| p.id.clone())?;
        self.service_profile_dir(&id)
    }

    fn cookies_blocked(&self, profile: &str, origin: &str) -> LocalBoxFuture<'static, bool> {
        let (Some(engine), Some(dir)) = (self.engine(), self.profile_dir_of(profile)) else {
            return futures::future::ready(false).boxed_local();
        };
        let reply = Services::new(engine.as_ref(), &dir)
            .sites()
            .settings(origin);
        async move {
            reply
                .await
                .ok()
                .and_then(|v| {
                    v.get("cookies")?
                        .get("value")?
                        .as_str()
                        .map(|s| s == "block")
                })
                .unwrap_or(false)
        }
        .boxed_local()
    }

    fn read_chromium(
        &self,
        profile: &str,
        domains: &[String],
        origins: &[String],
        still: StillWanted,
    ) -> LocalBoxFuture<'static, Option<ChromiumRead>> {
        let Some(engine) = self.engine() else {
            return futures::future::ready(None).boxed_local();
        };
        let pages: Vec<EngineTabId> = self
            .live_chromium_pages(profile)
            .into_iter()
            .take(3)
            .map(|(tab, _)| tab)
            .collect();
        let dir = self.profile_dir_of(profile);
        let wanted: Vec<String> = domains
            .iter()
            .map(|d| d.to_lowercase())
            .filter(|d| !d.is_empty())
            .take(MAX_READ_DOMAINS)
            .collect();
        let origins = origins.to_vec();
        async move {
            let began = Instant::now();
            let mut read: Option<(EngineTabId, Vec<PageCookie>)> = None;
            for page in &pages {
                if !still() {
                    return None;
                }
                let answer = engine
                    .devtools_call(
                        *page,
                        "Network.getAllCookies",
                        None,
                        Duration::from_millis(1000),
                    )
                    .await;
                if let Ok(answer) = answer
                    && let Some(list) = answer.get("cookies").and_then(Value::as_array)
                {
                    let cookies = list
                        .iter()
                        .filter_map(cookie_from_devtools)
                        .filter(|c| covered_by(&bare_domain(&c.domain), &wanted))
                        .collect();
                    read = Some((*page, cookies));
                    break;
                }
            }
            if !wanted.is_empty() && !pages.is_empty() {
                telemetry::note_cookie_jar_read(
                    read.is_some(),
                    began.elapsed().as_secs_f64() * 1000.0,
                );
            }
            let (page, cookies) = read?;
            let mut storage = BTreeMap::new();
            if let Some(dir) = dir {
                for origin in origins {
                    if !still() {
                        return None;
                    }
                    let reply = Services::new(engine.as_ref(), &dir)
                        .sites()
                        .read_storage(&origin)
                        .await;
                    storage.insert(origin, reply.ok().as_ref().and_then(parse_items));
                }
            }
            Some(ChromiumRead {
                cookies,
                storage,
                page: Some(page),
            })
        }
        .boxed_local()
    }

    fn read_webkit(
        &self,
        profile: &str,
        domains: &[String],
        origins: &[String],
        completed: CookieReadCompleted,
        still: StillWanted,
    ) -> LocalBoxFuture<'static, Option<WebKitRead>> {
        #[cfg(test)]
        if let Some(read) = WEBKIT_READ_FIXTURE.with(|fixture| fixture.borrow_mut().take()) {
            return read(completed, still);
        }
        #[cfg(target_os = "macos")]
        {
            native::read_with_cookie_completion(profile, domains, origins, completed, still)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (profile, domains, origins, completed, still);
            futures::future::ready(None).boxed_local()
        }
    }

    async fn read_webkit_with_grants(
        &self,
        profile: &str,
        domains: &[String],
        origins: &[String],
        still: StillWanted,
    ) -> (Option<WebKitRead>, WebKitReadGrants) {
        let mut cookies = self.active_webkit_origins_with_checked_data(profile);
        let cookie_grants = Rc::new(std::cell::Cell::new(None));
        let completed = {
            let cookie_grants = cookie_grants.clone();
            let coordinator = self.weak();
            let profile = profile.to_owned();
            Box::new(move || {
                if let Some(coordinator) = coordinator.upgrade() {
                    super::site_sync::retain_unchanged_grants(
                        &mut cookies,
                        &coordinator.active_webkit_origins_with_checked_data(&profile),
                    );
                    cookie_grants.set(Some(cookies));
                }
            })
        };
        let read = self
            .read_webkit(profile, domains, origins, completed, still)
            .await;
        let mut storage = cookie_grants.take().unwrap_or_default();
        let cookies = storage.clone();
        super::site_sync::retain_unchanged_grants(
            &mut storage,
            &self.active_webkit_origins_with_checked_data(profile),
        );
        (read, WebKitReadGrants { cookies, storage })
    }

    fn write_webkit(
        &self,
        profile: &str,
        epoch: u64,
        set: Vec<PageCookie>,
        remove: Vec<PageCookie>,
        storage: BTreeMap<String, StorageChange>,
        still: Option<StillWanted>,
    ) -> LocalBoxFuture<'static, Option<WebKitWritten>> {
        #[cfg(test)]
        if let Some(write) = WEBKIT_WRITE_FIXTURE.with(|fixture| fixture.borrow_mut().take()) {
            return write(set, storage, still);
        }
        #[cfg(target_os = "macos")]
        {
            native::write(profile, epoch, set, remove, storage, still)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (profile, epoch, set, remove, storage, still);
            futures::future::ready(None).boxed_local()
        }
    }

    async fn write_chromium(&self, plan: &mut CarryWrite) -> Option<ChromiumWritten> {
        let engine = self.engine()?;
        let CarryWrite {
            binding,
            page,
            put: set,
            drop: remove,
            storage,
            present,
            still,
            cookie_base,
            cookies: cookie_merge,
            storage_merges,
            chromium_deletions,
            ..
        } = plan;
        let profile = binding.store.as_str();
        let epoch = binding.epoch;
        let dir = self.profile_dir_of(profile);
        let allowed =
            || write_allowed(profile, epoch) && still.as_ref().is_none_or(|still| still());
        let mut cookies = 0;
        let mut removed = 0;
        let mut same_site_kept = 0;
        let mut replaced = 0;
        if let Some(proof) = chromium_deletions
            && !remove.is_empty()
        {
            let current = self.webkit_origins_with_checked_data(profile);
            let observed = self.observed_cookie_deletions(profile, epoch, cookie_base, &current);
            let hosts: Vec<_> = proof
                .read
                .cookies
                .iter()
                .filter(|(origin, grant)| current.get(*origin) == Some(*grant))
                .map(|(origin, _)| host_of_origin(origin))
                .collect();
            let mut rejected = HashSet::new();
            cookie_merge.drop.retain(|(key, _)| {
                let directly_authorized = hosts
                    .iter()
                    .any(|host| cookie_reaches_host(domain_of_key(key), host));
                let observed_authorized = proof
                    .observed
                    .get(key)
                    .zip(observed.get(key))
                    .is_some_and(|(captured, live)| {
                        captured.iter().any(|(origin, grant)| {
                            live.get(origin) == Some(grant)
                                && current.get(origin) == Some(grant)
                                && cookie_reaches_host(domain_of_key(key), &host_of_origin(origin))
                        })
                    });
                if !directly_authorized && !observed_authorized {
                    restore_base_key(cookie_base, &mut cookie_merge.base, key);
                    rejected.insert(key.clone());
                    return false;
                }
                true
            });
            remove.retain(|cookie| !rejected.contains(&cookie_key(cookie)));
        }
        if let Some(page) = *page {
            if !set.is_empty() || !remove.is_empty() {
                if !allowed() {
                    return None;
                }
                let now_seconds = now_ms() / 1000.0;
                let present: HashMap<String, &PageCookie> = present
                    .iter()
                    .filter(|c| usable_cookie(c, now_seconds))
                    .map(|c| (cookie_key(c), c))
                    .collect();
                let sent: Vec<PageCookie> = set
                    .iter()
                    .map(|c| keep_chromium_same_site(c, present.get(&cookie_key(c)).copied()))
                    .collect();
                let sets: Vec<_> = sent
                    .iter()
                    .map(|cookie| {
                        engine.devtools_call(
                            page,
                            "Network.setCookie",
                            Some(chromium_cookie(cookie)),
                            Duration::from_millis(1000),
                        )
                    })
                    .collect();
                let removals: Vec<_> = remove
                    .iter()
                    .map(|cookie| {
                        engine.devtools_call(
                            page,
                            "Network.deleteCookies",
                            Some(removal(cookie)),
                            Duration::from_millis(1000),
                        )
                    })
                    .collect();
                let (answers, removed_answers) = futures::future::join(
                    futures::future::join_all(sets),
                    futures::future::join_all(removals),
                )
                .await;
                if answers.iter().chain(&removed_answers).all(Result::is_err) {
                    return None;
                }
                cookies = answers
                    .iter()
                    .filter(|answer| {
                        answer
                            .as_ref()
                            .is_ok_and(|a| a.get("success") == Some(&Value::Bool(true)))
                    })
                    .count() as u64;
                removed = removed_answers.iter().filter(|a| a.is_ok()).count() as u64;
                if cookies >= sent.len() as u64 {
                    same_site_kept =
                        sent.iter().zip(set.iter()).filter(|(s, c)| s != c).count() as u64;
                    replaced = set
                        .iter()
                        .filter(|c| {
                            present
                                .get(&cookie_key(c))
                                .is_some_and(|p| p.value != c.value)
                        })
                        .count() as u64;
                }
            }
        } else if !set.is_empty() || !remove.is_empty() {
            return None;
        }
        let mut stored = 0;
        let mut landed = HashSet::new();
        if let Some(dir) = dir {
            for (origin, change) in storage.iter_mut() {
                let _turn = if change.remove.is_empty() {
                    None
                } else {
                    Some(enter_storage_write_lane(profile, origin).await)
                };
                if !allowed() {
                    break;
                }
                if let Some(proof) = chromium_deletions.as_ref()
                    && !change.remove.is_empty()
                    && proof.read.storage.get(origin).is_none_or(|grant| {
                        self.webkit_origins_with_checked_data(profile).get(origin) != Some(grant)
                    })
                {
                    change.remove.clear();
                    if let Some((_, before, merged)) =
                        storage_merges.iter_mut().find(|(key, _, _)| key == origin)
                    {
                        for (key, _) in merged.drop.drain(..) {
                            restore_base_key(before, &mut merged.base, &key);
                        }
                    }
                }
                if change.set.is_empty() && change.remove.is_empty() {
                    landed.insert(origin.clone());
                    continue;
                }
                let wanted = (change.set.len() + change.remove.len()) as u64;
                let set = Value::Array(change.set.iter().map(|(k, v)| json!([k, v])).collect());
                let reply = Services::new(engine.as_ref(), &dir)
                    .sites()
                    .write_storage(origin, set, &change.remove)
                    .await;
                let reply = reply.ok();
                let stopped = reply
                    .as_ref()
                    .and_then(|v| v.get("stoppedByClear").and_then(Value::as_bool))
                    == Some(true);
                let written = reply
                    .and_then(|v| v.get("written").and_then(Value::as_u64))
                    .unwrap_or(0);
                stored += written;
                if stopped {
                    ardia_telemetry::counts::count("site_data_writes_stopped_by_engine_clear");
                    break;
                }
                if written >= wanted {
                    landed.insert(origin.clone());
                }
            }
        }
        Some((cookies, removed, stored, landed, same_site_kept, replaced))
    }

    fn export_webkit_cookies(
        &self,
        profile: &str,
        cookies: Vec<PageCookie>,
    ) -> LocalBoxFuture<'static, u64> {
        let (Some(engine), Some(dir)) = (self.engine(), self.profile_dir_of(profile)) else {
            return futures::future::ready(0).boxed_local();
        };
        let wire: Vec<Value> = cookies.iter().take(MAX_EXPORTED).map(export_wire).collect();
        if wire.is_empty() {
            return futures::future::ready(0).boxed_local();
        }
        let reply = Services::new(engine.as_ref(), &dir).call_secret(
            "ac_cookies_import",
            json!({ "cookies": wire, "replaceOlder": true }),
        );
        async move {
            let Ok(value) = reply.await else {
                return 0;
            };
            let imported = value.get("imported").and_then(Value::as_u64).unwrap_or(0);
            let replaced = value.get("replaced").and_then(Value::as_u64).unwrap_or(0);
            let same_site_kept = value
                .get("sameSiteKept")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let stopped = value
                .get("stoppedByClear")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if stopped > 0 {
                ardia_telemetry::counts::add("site_data_writes_stopped_by_engine_clear", stopped);
            }
            for _ in 0..replaced.min(MAX_EXPORTED as u64) {
                telemetry::note_webkit_count("cookieReplaced");
            }
            for _ in 0..same_site_kept.min(replaced).min(MAX_EXPORTED as u64) {
                telemetry::note_webkit_count("cookieSameSiteKept");
            }
            imported + replaced
        }
        .boxed_local()
    }

    pub fn carry_site(
        self: &Arc<Self>,
        profile: String,
        site: String,
        to: PageEngine,
        origin: Option<String>,
    ) -> LocalBoxFuture<'static, SiteDataCarry> {
        let binding = WebKitStoreBinding::new(self, profile, None);
        self.carry_site_while(binding, site, to, origin, None)
    }

    pub(super) fn carry_site_while(
        self: &Arc<Self>,
        binding: WebKitStoreBinding,
        site: String,
        to: PageEngine,
        origin: Option<String>,
        still: Option<StillWanted>,
    ) -> LocalBoxFuture<'static, SiteDataCarry> {
        if !self.carries_site_data() {
            return futures::future::ready(SiteDataCarry::default()).boxed_local();
        }
        let key = format!("{}|{site}|{to:?}", binding.store);
        let me = Arc::clone(self);
        let consent = ardia_telemetry::counts::consent_in_scope();
        let store: StillWanted = {
            let weak = self.weak();
            let binding = binding.clone();
            Rc::new(move || {
                weak.upgrade()
                    .is_some_and(|app| binding.store_is_current(&app))
            })
        };
        let participant: StillWanted = {
            let weak = self.weak();
            let binding = binding.clone();
            Rc::new(move || {
                weak.upgrade().is_some_and(|app| binding.is_current(&app))
                    && still.as_ref().is_none_or(|still| still())
            })
        };
        claimed_carry(
            key,
            Some(store),
            Some(participant),
            move |carrying, wanted| {
                ardia_telemetry::counts::counting_in(consent, async move {
                    me.carry_now(binding, &site, to, origin.as_deref(), wanted, carrying)
                        .await
                })
            },
        )
    }

    async fn carry_now(
        self: &Arc<Self>,
        binding: WebKitStoreBinding,
        site: &str,
        to: PageEngine,
        origin: Option<&str>,
        wanted: StillWanted,
        carrying: Rc<CarryClaim>,
    ) -> SiteDataCarry {
        let profile = binding.store.as_str();
        let epoch = binding.epoch;
        let data_dir = self.config().data_dir.clone();
        settle_clears(profile).await;
        if !wanted() {
            return SiteDataCarry::default();
        }
        let entry = with_ledger(data_dir.as_deref(), |ledger| {
            if let Some(origin) = origin {
                note_origin(ledger, profile, site, origin);
            }
            site_entry(ledger, profile, site).clone()
        });
        let mut known: Vec<String> = origin.map(str::to_owned).into_iter().collect();
        for o in &entry.origins {
            if !known.contains(o) {
                known.push(o.clone());
            }
        }
        let mut candidates: Vec<String> = vec![site.to_owned()];
        for hop in &entry.hops {
            if !candidates.contains(hop) {
                candidates.push(hop.clone());
            }
        }
        let mut origins = Vec::new();
        let mut blocked_hosts = Vec::new();
        for (i, o) in known.iter().enumerate() {
            let blocked = self.cookies_blocked(profile, o).await;
            if !wanted() {
                return SiteDataCarry::default();
            }
            if blocked {
                if i == 0 && origin.is_some() {
                    telemetry::note_site_data_skip(SiteDataSkip::Blocked);
                    return SiteDataCarry::default();
                }
                blocked_hosts.push(host_of_origin(o));
            } else {
                origins.push(o.clone());
            }
        }
        let mut domains = Vec::new();
        for d in &candidates {
            let blocked = self.cookies_blocked(profile, &format!("https://{d}")).await;
            if !wanted() {
                return SiteDataCarry::default();
            }
            let blocked = blocked || self.cookies_blocked(profile, &format!("http://{d}")).await;
            if !wanted() {
                return SiteDataCarry::default();
            }
            if blocked {
                blocked_hosts.push(d.clone());
            } else {
                domains.push(d.clone());
            }
        }
        let restore_revision = self.webkit_restore_revision(profile);
        let seen = commit_count(profile);
        let mut chromium = self
            .read_chromium(profile, &domains, &origins, wanted.clone())
            .await;
        if !wanted() {
            return SiteDataCarry::default();
        }
        let (mut webkit, mut webkit_origins) = self
            .read_webkit_with_grants(profile, &domains, &origins, wanted.clone())
            .await;
        if !wanted() {
            return SiteDataCarry::default();
        }
        let turn = enter_commit_lane(profile).await;
        if !wanted() {
            return SiteDataCarry::default();
        }
        if committed_since(profile, seen, &domains, &origins) {
            chromium = self
                .read_chromium(profile, &domains, &origins, wanted.clone())
                .await;
            if !wanted() {
                return SiteDataCarry::default();
            }
            (webkit, webkit_origins) = self
                .read_webkit_with_grants(profile, &domains, &origins, wanted.clone())
                .await;
        }
        if !wanted() {
            return SiteDataCarry::default();
        }
        let Some(mut webkit) = webkit else {
            return SiteDataCarry::default();
        };
        let mut chromium = chromium;
        let reaches = |cookie: &PageCookie, host: &str| {
            let domain = bare_domain(&cookie.domain);
            domain == host
                || domain.ends_with(&format!(".{host}"))
                || (cookie.domain.starts_with('.')
                    && (host == domain || host.ends_with(&format!(".{domain}"))))
        };
        let jar_before = webkit.cookies.len() + chromium.as_ref().map_or(0, |c| c.cookies.len());
        if !blocked_hosts.is_empty() {
            webkit
                .cookies
                .retain(|c| !blocked_hosts.iter().any(|h| reaches(c, h)));
            if let Some(chromium) = &mut chromium {
                chromium
                    .cookies
                    .retain(|c| !blocked_hosts.iter().any(|h| reaches(c, h)));
            }
        }
        let jar_after = webkit.cookies.len() + chromium.as_ref().map_or(0, |c| c.cookies.len());
        telemetry::note_site_data_blocked_cookies((jar_before - jar_after) as u64);
        let from = other(to);
        let now = now_ms();
        let now_seconds = now / 1000.0;
        let cookie_base = with_ledger(data_dir.as_deref(), |ledger| {
            let p = ledger.entry(profile.to_owned()).or_default();
            let scoped = scoped_base(&p.cookies, &domains);
            scoped
                .into_iter()
                .filter(|(key, _)| {
                    !blocked_hosts
                        .iter()
                        .any(|h| covered_by(domain_of_key(key), std::slice::from_ref(h)))
                })
                .collect::<Base>()
        });
        let Some(chromium) = chromium else {
            if from == PageEngine::Chromium {
                telemetry::note_site_data_skip(SiteDataSkip::ChromiumUnreadable);
                return SiteDataCarry::default();
            }
            let changed: Vec<PageCookie> = cookie_map(&webkit.cookies, now_seconds)
                .into_iter()
                .filter(|(key, c)| cookie_base.get(key) != Some(&cookie_fingerprint(c)))
                .map(|(_, c)| c)
                .collect();
            if !wanted() {
                return SiteDataCarry::default();
            }
            let Some(claim) = claim_write(profile, epoch) else {
                ardia_telemetry::counts::count("site_data_carries_dropped_by_clear");
                return SiteDataCarry::default();
            };
            let export_app = self.clone();
            let export_profile = profile.to_owned();
            let can_export = wanted.clone();
            let export_binding = binding.clone();
            let (finished, exported) = oneshot::channel();
            let consent = ardia_telemetry::counts::consent_in_scope();
            self.spawn_under(consent, async move {
                let cookies = if can_export() {
                    export_app
                        .export_webkit_cookies(&export_profile, changed)
                        .await
                } else {
                    0
                };
                if cookies > 0 && export_binding.store_is_current(&export_app) {
                    note_commit(&export_profile, &domains, &origins);
                }
                std::mem::drop(turn);
                std::mem::drop(claim);
                carrying.settle(SiteDataCarry {
                    cookies,
                    ..SiteDataCarry::default()
                });
                std::mem::drop(carrying);
                let _ = finished.send(cookies);
            });
            let cookies = exported.await.unwrap_or(0);
            if cookies > 0 && wanted() && !webkit_time_recorded(data_dir.as_deref(), profile, site)
            {
                telemetry::note_site_data_chromium_writes(SiteDataChromiumWrites {
                    no_webkit_record: cookies,
                    ..SiteDataChromiumWrites::default()
                });
            }
            telemetry::note_site_data_skip(SiteDataSkip::CookieOnlyFallback);
            let carry = SiteDataCarry {
                cookies,
                ..SiteDataCarry::default()
            };
            telemetry::note_site_data_carry(PageEngine::Chromium, carry);
            return carry;
        };
        let open_source = self.open_in(profile, site, from);
        let open_dest = self.open_in(profile, site, to);
        let wins = source_is_newer(Some(&entry), to, open_source, open_dest);
        let current_origins = self.webkit_origins_with_checked_data(profile);
        super::site_sync::retain_unchanged_grants(&mut webkit_origins.cookies, &current_origins);
        super::site_sync::retain_unchanged_grants(&mut webkit_origins.storage, &current_origins);
        let observed_deletions =
            self.observed_cookie_deletions(profile, epoch, &cookie_base, &current_origins);
        let webkit_hosts: HashSet<String> = webkit_origins
            .cookies
            .keys()
            .map(|origin| host_of_origin(origin))
            .collect();
        let (source_cookies, dest_cookies, source_storage, dest_storage) =
            if from == PageEngine::Chromium {
                (
                    &chromium.cookies,
                    &webkit.cookies,
                    &chromium.storage,
                    &webkit.storage,
                )
            } else {
                (
                    &webkit.cookies,
                    &chromium.cookies,
                    &webkit.storage,
                    &chromium.storage,
                )
            };
        let cookies = merge_site_cookies(
            source_cookies,
            dest_cookies,
            &cookie_base,
            now_seconds,
            wins,
            to,
            |key| {
                let domain = domain_of_key(key);
                observed_deletions.contains_key(key)
                    || webkit_hosts
                        .iter()
                        .any(|host| cookie_reaches_host(domain, host))
            },
        );
        let mut conflicts = cookies.conflicts;
        let mut held = cookies.held;
        let mut storage: BTreeMap<String, StorageChange> = BTreeMap::new();
        let mut storage_merges: Vec<(String, Base, Merged<String>)> = Vec::new();
        let storage_bases = with_ledger(data_dir.as_deref(), |ledger| {
            ledger
                .entry(profile.to_owned())
                .or_default()
                .storage
                .clone()
        });
        let mut checked_origins = Vec::new();
        for o in &origins {
            let has_storage_base = storage_bases.get(o).is_some_and(|base| !base.is_empty());
            let storage_readable = matches!(
                (source_storage.get(o), dest_storage.get(o)),
                (Some(Some(_)), Some(Some(_)))
            );
            if to == PageEngine::Webkit
                && covered_by(&host_of_origin(o), &domains)
                && (storage_readable || !has_storage_base)
            {
                checked_origins.push(o.clone());
            }
            let (Some(Some(s)), Some(Some(d))) = (source_storage.get(o), dest_storage.get(o))
            else {
                continue;
            };
            let before = storage_bases.get(o).cloned().unwrap_or_default();
            let merged = merge_site_storage(
                s,
                d,
                &before,
                wins,
                to,
                webkit_origins.storage.contains_key(o),
            );
            conflicts += merged.conflicts;
            held += merged.held;
            if !merged.put.is_empty() || !merged.drop.is_empty() {
                storage.insert(
                    o.clone(),
                    StorageChange {
                        set: merged.put.clone(),
                        remove: merged.drop.iter().map(|(k, _)| k.clone()).collect(),
                    },
                );
            }
            storage_merges.push((o.clone(), before, merged));
        }
        if held > 0 {
            telemetry::note_site_data_skip(SiteDataSkip::UntrustedDrops);
        }
        let put: Vec<PageCookie> = cookies.put.iter().map(|(_, c)| c.clone()).collect();
        let drop: Vec<PageCookie> = cookies.drop.iter().map(|(_, c)| c.clone()).collect();
        let writing = !put.is_empty() || !drop.is_empty() || !storage.is_empty();
        if !wanted() {
            return SiteDataCarry::default();
        }
        let Some(claim) = claim_write(profile, epoch) else {
            ardia_telemetry::counts::count("site_data_carries_dropped_by_clear");
            return SiteDataCarry::default();
        };
        let plan = CarryWrite {
            webkit_restore: (!checked_origins.is_empty())
                .then_some((restore_revision, checked_origins)),
            chromium_deletions: (to == PageEngine::Chromium).then_some(ChromiumDeletionProof {
                read: webkit_origins,
                observed: observed_deletions,
            }),
            binding,
            site: site.to_owned(),
            to,
            data_dir,
            put,
            drop,
            storage,
            page: chromium.page,
            cookie_base,
            cookies,
            storage_merges,
            conflicts,
            writing,
            present: chromium.cookies.clone(),
            still: Some(wanted),
            carrying: Some(carrying),
            turn: Some(turn),
            domains: domains.clone(),
            origins: origins.clone(),
        };
        let (finished, settled) = oneshot::channel();
        let me = Arc::clone(self);
        let consent = ardia_telemetry::counts::consent_in_scope();
        self.spawn_under(consent, async move {
            let carry = me.write_carry(plan, claim).await;
            let _ = finished.send(carry);
        });
        settled.await.unwrap_or_default()
    }

    async fn write_carry(self: Arc<Self>, plan: CarryWrite, claim: WriteClaim) -> SiteDataCarry {
        let carrying = plan.carrying.clone();
        let carry = self.write_carry_now(plan, claim).await;
        if let Some(carrying) = carrying {
            carrying.settle(carry);
        }
        carry
    }

    async fn write_carry_now(
        self: Arc<Self>,
        mut plan: CarryWrite,
        claim: WriteClaim,
    ) -> SiteDataCarry {
        if !write_allowed(&plan.binding.store, plan.binding.epoch) {
            ardia_telemetry::counts::count("site_data_carries_dropped_by_clear");
            return SiteDataCarry::default();
        }
        if plan.still.as_ref().is_some_and(|still| !still()) {
            return SiteDataCarry::default();
        }
        let chromium_written = if plan.writing && plan.to == PageEngine::Chromium {
            let Some(written) = self.write_chromium(&mut plan).await else {
                telemetry::note_site_data_skip(SiteDataSkip::Failure);
                return SiteDataCarry::default();
            };
            Some(written)
        } else {
            None
        };
        let CarryWrite {
            webkit_restore,
            binding,
            site,
            to,
            data_dir,
            put,
            drop,
            storage,
            cookie_base,
            cookies,
            storage_merges,
            conflicts,
            writing,
            still,
            carrying,
            turn,
            domains,
            origins,
            ..
        } = plan;
        let _carrying = carrying;
        let _turn = turn;
        let profile = binding.store.as_str();
        let epoch = binding.epoch;
        let site = site.as_str();
        let (written_cookies, written_removed, written_storage, landed, same_site_kept, replaced) =
            if let Some(written) = chromium_written {
                written
            } else if writing {
                match self
                    .write_webkit(
                        profile,
                        epoch,
                        put.clone(),
                        drop.clone(),
                        storage.clone(),
                        still.clone(),
                    )
                    .await
                {
                    Some(w) => (w.cookies, w.removed, w.storage, w.storage_origins, 0, 0),
                    None => {
                        telemetry::note_site_data_skip(SiteDataSkip::Failure);
                        return SiteDataCarry::default();
                    }
                }
            } else {
                (0, 0, 0, HashSet::new(), 0, 0)
            };
        let cookies_landed =
            written_cookies >= put.len() as u64 && written_removed >= drop.len() as u64;
        let moved: Vec<String> = cookies
            .put
            .iter()
            .chain(cookies.drop.iter())
            .map(|(k, _)| k.clone())
            .collect();
        let carry = SiteDataCarry {
            cookies: written_cookies,
            removed: written_removed,
            storage: written_storage,
            conflicts,
        };
        if clear_epoch(profile) != epoch {
            std::mem::drop(claim);
            ardia_telemetry::counts::count("site_data_carries_dropped_by_clear");
            return carry;
        }
        if !binding.store_is_current(&self) {
            return carry;
        }
        if writing {
            note_commit(profile, &domains, &origins);
        }
        if to == PageEngine::Chromium {
            telemetry::note_site_data_chromium_writes(SiteDataChromiumWrites {
                same_site_kept,
                replaced,
                no_webkit_record: if webkit_time_recorded(data_dir.as_deref(), profile, site) {
                    0
                } else {
                    written_cookies + written_removed
                },
            });
        }
        let reconciled = cookies_landed && storage.keys().all(|o| landed.contains(o));
        if reconciled
            && still.as_ref().is_none_or(|still| still())
            && let Some((revision, checked_origins)) = webkit_restore
        {
            self.note_webkit_restored(profile, checked_origins, revision);
        }
        with_ledger(data_dir.as_deref(), |ledger| {
            let p = ledger.entry(profile.to_owned()).or_default();
            for key in cookie_base.keys() {
                p.cookies.remove(key);
            }
            p.cookies.extend(settled_base(
                &cookie_base,
                &cookies.base,
                &moved,
                cookies_landed,
            ));
            for (o, before, merged) in &storage_merges {
                let keys: Vec<String> = merged
                    .put
                    .iter()
                    .map(|(k, _)| k.clone())
                    .chain(merged.drop.iter().map(|(k, _)| k.clone()))
                    .collect();
                let landed_here = !storage.contains_key(o) || landed.contains(o);
                p.storage.insert(
                    o.clone(),
                    settled_base(before, &merged.base, &keys, landed_here),
                );
            }
            if reconciled {
                site_entry(ledger, profile, site).carried.set(to, now_ms());
            }
            if let Some(p) = ledger.get_mut(profile) {
                cap_bases(p);
            }
        });
        std::mem::drop(claim);
        if writing {
            save_now();
        } else {
            save_soon();
        }
        telemetry::note_site_data_carry(to, carry);
        carry
    }

    pub fn carry_for_tab(
        self: &Arc<Self>,
        tab: &TabId,
        url: &str,
        to: PageEngine,
        still: Option<StillWanted>,
    ) -> LocalBoxFuture<'static, u64> {
        let state = self.store().snapshot();
        let Some(listed) = state.tab(tab.as_str()) else {
            return futures::future::ready(0).boxed_local();
        };
        let Some(origin) = web_origin(url).filter(|_| !listed.is_incognito()) else {
            return futures::future::ready(0).boxed_local();
        };
        let owner = listed.profile_id.clone();
        let profile_generation = listed.profile_generation;
        let profile = state.engine_profile(&owner);
        let binding = WebKitStoreBinding::new(self, profile, Some(owner.clone()));
        let tab = tab.clone();
        let weak = self.weak();
        let tab_is_current: StillWanted = Rc::new(move || {
            weak.upgrade().is_some_and(|app| {
                app.store().read(|state| {
                    state.tab(tab.as_str()).is_some_and(|tab| {
                        tab.profile_id == owner && tab.profile_generation == profile_generation
                    })
                })
            }) && still.as_ref().is_none_or(|still| still())
        });
        self.carry_origin_while(binding, origin, to, tab_is_current)
    }

    fn carry_origin_while(
        self: &Arc<Self>,
        binding: WebKitStoreBinding,
        origin: String,
        to: PageEngine,
        still: StillWanted,
    ) -> LocalBoxFuture<'static, u64> {
        let me = Arc::clone(self);
        async move {
            if !binding.is_current(&me) || !still() {
                return 0;
            }
            let host = host_of_origin(&origin);
            me.learn_domains(vec![host.clone()]).await;
            if !binding.is_current(&me) || !still() {
                return 0;
            }
            let site = site_of_host(&host);
            if site.is_empty() {
                return 0;
            }
            me.carry_site_while(binding, site, to, Some(origin), Some(still))
                .await
                .cookies
        }
        .boxed_local()
    }

    pub(super) fn carry_sign_in_for_origin(
        self: &Arc<Self>,
        binding: WebKitStoreBinding,
        origin: String,
        to: PageEngine,
        still: StillWanted,
    ) -> LocalBoxFuture<'static, u64> {
        finish_sign_in_carry(self.carry_origin_while(binding, origin, to, still), to)
    }

    pub fn carry_sign_in(
        self: &Arc<Self>,
        tab: &TabId,
        url: &str,
        to: PageEngine,
        still: Option<StillWanted>,
    ) -> LocalBoxFuture<'static, u64> {
        finish_sign_in_carry(self.carry_for_tab(tab, url, to, still), to)
    }

    pub fn carry_recent_sites(self: &Arc<Self>, to: PageEngine) -> LocalBoxFuture<'static, ()> {
        let from = other(to);
        let data_dir = self.config().data_dir.clone();
        let mut jobs: Vec<(String, String, f64)> = with_ledger(data_dir.as_deref(), |ledger| {
            ledger
                .iter()
                .flat_map(|(profile, p)| {
                    p.sites.iter().filter_map(move |(site, entry)| {
                        let at = entry.at.get(from).unwrap_or(0.0);
                        (needs_carry(Some(entry), to, false) && at > 0.0)
                            .then(|| (profile.clone(), site.clone(), at))
                    })
                })
                .collect()
        });
        jobs.sort_by(|a, b| b.2.total_cmp(&a.2));
        jobs.truncate(RECENT_LIMIT);
        let me = Arc::clone(self);
        let work = async move {
            for (profile, site, _) in jobs {
                me.carry_site(profile, site, to, None).await;
            }
        };
        with_deadline(work, CARRY_DEADLINE, ()).boxed_local()
    }
}

fn finish_sign_in_carry(
    work: LocalBoxFuture<'static, u64>,
    to: PageEngine,
) -> LocalBoxFuture<'static, u64> {
    async move {
        let count = with_deadline(work, CARRY_DEADLINE, 0).await;
        telemetry::note_cookies_carried(to, count);
        count
    }
    .boxed_local()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_state::ProfileId;

    #[test]
    fn clearing_site_data_turns_away_carries_read_before_it() {
        let profile = "clear-coordination";
        with_ledger(None, |ledger| {
            ledger
                .entry(profile.to_owned())
                .or_default()
                .cookies
                .insert("a.com|/|sid".into(), "print".into());
        });
        let before = clear_epoch(profile);
        let running = claim_write(profile, before).expect("a carry before any clear writes");
        let mut settled = begin_site_data_clear(profile);
        assert!((&mut settled).now_or_never().is_none());
        assert!(claim_write(profile, before).is_none());
        assert!(claim_write(profile, clear_epoch(profile)).is_none());
        drop(running);
        futures::executor::block_on(settled);
        end_site_data_clear(None, profile, true, false);
        assert!(claim_write(profile, before).is_none());
        assert!(with_ledger(None, |ledger| ledger[profile]
            .cookies
            .is_empty()));
        let after = clear_epoch(profile);
        assert!(after > before);
        assert!(claim_write(profile, after).is_some());
        assert_eq!(writes_in_flight(profile), 0);
    }

    #[test]
    fn webkit_cookies_reach_chromium_only_through_the_secret_call() {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("secret-cookies"),
        ));
        let mock = Arc::new(ardia_engine::MockBrowserEngine::started());
        mock.set_service_handler("ac_cookies_import", |_, args| {
            let sent = args["cookies"].as_array().map_or(0, Vec::len) as u64;
            Ok(json!({ "imported": sent, "replaced": 0 }))
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock.clone();
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.start();
        app.pump();
        let profile = app
            .store()
            .snapshot()
            .profiles
            .values()
            .next()
            .map(|p| p.engine_profile())
            .expect("a profile");
        let carried = futures::executor::block_on(
            app.export_webkit_cookies(&profile, vec![cookie("sid", "hunter2-cookie")]),
        );
        assert_eq!(carried, 1);
        let calls = mock.calls();
        let imports: Vec<&ardia_engine::mock::MockCall> = calls
            .iter()
            .filter(|call| {
                matches!(call, ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_cookies_import")
            })
            .collect();
        assert_eq!(imports.len(), 1);
        assert!(matches!(
            imports[0],
            ardia_engine::mock::MockCall::Service { args, .. } if args == &json!("<secret>")
        ));
        assert!(!format!("{calls:?}").contains("hunter2-cookie"));
        assert!(
            ardia_engine::ServiceName::new("ac_cookies_import")
                .unwrap()
                .is_secret()
        );
    }

    #[test]
    fn cookies_webkit_hands_back_count_the_ones_that_kept_chromiums_same_site() {
        let _started = crate::telemetry::test_client::start(true);
        crate::webkit::telemetry::set_allowed(true);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("same-site-kept-export"),
        ));
        let mock = Arc::new(ardia_engine::MockBrowserEngine::started());
        mock.set_service_handler("ac_cookies_import", |_, _| {
            Ok(json!({ "imported": 1, "replaced": 2, "sameSiteKept": 3 }))
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.start();
        app.pump();
        let profile = app
            .store()
            .snapshot()
            .profiles
            .values()
            .next()
            .map(|p| p.engine_profile())
            .expect("a profile");
        let _ = take();
        let carried = futures::executor::block_on(app.export_webkit_cookies(
            &profile,
            vec![cookie("a", "1"), cookie("b", "2"), cookie("c", "3")],
        ));
        assert_eq!(carried, 3);
        let counts = take();
        crate::webkit::telemetry::set_allowed(false);
        assert_eq!(counts["webkit_cookies_replaced"], 2);
        assert_eq!(counts["webkit_cookies_same_site_kept"], 2);
    }

    #[test]
    fn a_clear_reports_failure_when_a_carry_write_is_still_running() {
        let profile = "clear-still-writing";
        let epoch = clear_epoch(profile);
        let running = claim_write(profile, epoch).expect("a carry claims its write");
        let began = Instant::now();
        let drained = futures::executor::block_on(begin_site_data_clear(profile));
        assert!(
            !drained,
            "the clear can't say it finished while a write still runs"
        );
        assert!(began.elapsed() >= CLEAR_WAIT);
        assert!(!write_allowed(profile, epoch));
        drop(running);
        end_site_data_clear(None, profile, false, false);
        assert!(!write_allowed(profile, epoch));
        assert!(write_allowed(profile, clear_epoch(profile)));
        let settled = futures::executor::block_on(begin_site_data_clear(profile));
        assert!(settled, "a clear with nothing writing finishes");
        end_site_data_clear(None, profile, false, false);
    }

    #[test]
    fn a_clear_begun_with_sharing_off_never_counts_its_wait_after_sharing_turns_on() {
        let started = crate::telemetry::test_client::start(false);
        crate::webkit::telemetry::set_allowed(true);
        let profile = "clear-consent";
        let epoch = clear_epoch(profile);
        let running = claim_write(profile, epoch).expect("a carry claims its write");
        let waiting = begin_site_data_clear(profile);
        started
            .client
            .set_sharing(true, ardia_telemetry::SharingSource::Settings, None);
        let on = ardia_telemetry::consent_now();
        assert!(on.is_some());
        assert!(!futures::executor::block_on(waiting));
        let fields = crate::webkit::telemetry::take_for(on.as_ref());
        drop(running);
        end_site_data_clear(None, profile, false, false);
        crate::webkit::telemetry::set_allowed(false);
        assert_eq!(
            fields
                .get("site_data_clear_wait_timeouts")
                .and_then(serde_json::Value::as_u64),
            Some(0),
            "a clear begun with sharing off was counted after it turned on"
        );
    }

    fn carry_app(
        launch: &str,
    ) -> (
        Arc<AppCoordinator>,
        Arc<ardia_engine::MockBrowserEngine>,
        String,
        EngineTabId,
    ) {
        carry_app_at(launch, "https://app.test/home")
    }

    fn carry_app_at(
        launch: &str,
        url: &str,
    ) -> (
        Arc<AppCoordinator>,
        Arc<ardia_engine::MockBrowserEngine>,
        String,
        EngineTabId,
    ) {
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch(launch),
        ));
        let mock = Arc::new(ardia_engine::MockBrowserEngine::started());
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock.clone();
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.start();
        let own_profile = app
            .dispatch_action(ardia_state::Action::CreateProfile {
                name: format!("carry {launch}"),
                color: None,
                icon: None,
            })
            .expect("a profile of this test's own")
            .profile
            .expect("its id");
        let window = app
            .dispatch_action(ardia_state::Action::OpenWindow {
                kind: ardia_state::windows::WindowKind::Main,
                profile: Some(own_profile),
                url: None,
                frame: None,
            })
            .expect("a window in it")
            .window
            .expect("its id");
        let tab = app
            .dispatch_action(ardia_state::Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some(url.into()),
                    ..ardia_state::actions::NewTab::default()
                },
            })
            .expect("a new tab")
            .tab
            .expect("its id");
        app.pump();
        let page = app.engine_tab(&tab).expect("a live Chromium page");
        let state = app.store().snapshot();
        let profile = state.engine_profile(&state.tab(tab.as_str()).expect("listed").profile_id);
        assert!(
            !profile.is_empty(),
            "a carry test keeps its clears and writes off the default profile other tests clear"
        );
        (app, mock, profile, page)
    }

    fn signed_in(name: &str, value: &str, same_site: Option<&str>, secure: bool) -> PageCookie {
        PageCookie {
            name: name.into(),
            value: value.into(),
            domain: "app.test".into(),
            path: "/".into(),
            expires: now_ms() / 1000.0 + 30.0 * 86_400.0,
            secure,
            same_site: same_site.map(str::to_owned),
            ..PageCookie::default()
        }
    }

    #[derive(Debug)]
    enum CookieReadTiming {
        ObservedBeforeRedirect,
        RedirectedDuringObservation,
        CoalescedSharedCookieLogout,
        ObservedAfterDeparture,
        DepartedDuringStorage,
        DepartedDuringCookies,
        ReturnedFromAnotherOrigin,
    }

    #[test]
    fn site_data_carry_honors_cookie_completion_and_observed_logout() {
        use CookieReadTiming::*;

        for (timing, deleted) in [
            (ObservedBeforeRedirect, vec!["login"]),
            (RedirectedDuringObservation, vec!["login"]),
            (CoalescedSharedCookieLogout, vec!["login"]),
            (ObservedAfterDeparture, Vec::new()),
            (DepartedDuringStorage, vec!["login", "remember"]),
            (DepartedDuringCookies, Vec::new()),
            (ReturnedFromAnotherOrigin, Vec::new()),
        ] {
            let (app, mock, profile, _) = carry_app(&format!("carry-boundary-{timing:?}"));
            let tab = TabId::new("observed-webkit");
            let shared = matches!(timing, CoalescedSharedCookieLogout);
            let origin = if shared {
                "https://first.app.test"
            } else {
                "https://app.test"
            };
            let site = "app.test";
            let mut login = signed_in("login", "fake-session", None, true);
            if shared {
                login.domain = ".app.test".into();
            }
            let remember = signed_in("remember", "fake-preference", None, true);
            let baseline = [login, remember];
            let base = baseline
                .iter()
                .map(|cookie| (cookie_key(cookie), cookie_fingerprint(cookie)))
                .collect::<Base>();
            with_ledger(None, |ledger| {
                ledger
                    .entry(profile.clone())
                    .or_default()
                    .cookies
                    .extend(base);
                touch(
                    ledger,
                    &profile,
                    site,
                    PageEngine::Webkit,
                    now_ms(),
                    Some(origin),
                );
            });
            let chromium = json!({"cookies": baseline});
            mock.set_devtools_handler("Network.getAllCookies", move |_, _| Ok(chromium.clone()));
            let removed = Arc::new(parking_lot::Mutex::new(Vec::new()));
            let requests = removed.clone();
            mock.set_devtools_handler("Network.deleteCookies", move |_, params| {
                requests
                    .lock()
                    .push(params["name"].as_str().unwrap().to_owned());
                Ok(json!({}))
            });
            app.note_webkit_commit(&tab, &profile, origin);
            app.note_webkit_restored(
                &profile,
                vec![origin.into()],
                app.webkit_restore_revision(&profile),
            );
            if matches!(
                timing,
                ObservedBeforeRedirect
                    | RedirectedDuringObservation
                    | CoalescedSharedCookieLogout
                    | ObservedAfterDeparture
            ) {
                app.hold_cookie_observation(&profile)(&baseline);
                if matches!(timing, ObservedAfterDeparture) {
                    app.leave_webkit_site(&tab);
                }
                let observed = app.hold_cookie_observation(&profile);
                if matches!(timing, RedirectedDuringObservation) {
                    app.note_webkit_commit(&tab, &profile, "https://signed-out.test");
                }
                if shared {
                    app.leave_webkit_site(&tab);
                    let second = TabId::new("second-origin");
                    let second_origin = "https://second.app.test";
                    app.note_webkit_commit(&second, &profile, second_origin);
                    app.note_webkit_restored(
                        &profile,
                        vec![second_origin.into()],
                        app.webkit_restore_revision(&profile),
                    );
                    app.queue_cookie_observation(profile.clone(), true);
                    app.note_webkit_commit(&second, &profile, "https://signed-out.test");
                    observed(&baseline[1..]);
                    app.note_webkit_commit(&tab, &profile, origin);
                    let grants = app.webkit_origins_with_checked_data(&profile);
                    assert!(!grants.contains_key(origin));
                    assert!(grants.contains_key(second_origin));
                } else {
                    observed(&baseline[1..]);
                }
                if matches!(timing, ObservedBeforeRedirect) {
                    app.note_webkit_commit(&tab, &profile, "https://signed-out.test");
                }
            }

            let (resume, suspended) = futures::channel::oneshot::channel();
            let waiting_for = Rc::new(std::cell::Cell::new(None));
            let reached_wait = waiting_for.clone();
            let during_storage = matches!(timing, DepartedDuringStorage);
            WEBKIT_READ_FIXTURE.with(|fixture| {
                fixture.replace(Some(Box::new(move |completed, _| {
                    async move {
                        if during_storage {
                            completed();
                            reached_wait.set(Some("storage"));
                            suspended.await.unwrap();
                        } else {
                            reached_wait.set(Some("cookies"));
                            suspended.await.unwrap();
                            completed();
                        }
                        Some(WebKitRead::default())
                    }
                    .boxed_local()
                })));
            });
            let mut carry =
                app.carry_site(profile.clone(), site.to_owned(), PageEngine::Chromium, None);
            let mut cx = std::task::Context::from_waker(futures::task::noop_waker_ref());
            assert!(carry.as_mut().poll(&mut cx).is_pending(), "{timing:?}");
            let expected_wait = if during_storage { "storage" } else { "cookies" };
            assert_eq!(waiting_for.get(), Some(expected_wait), "{timing:?}");
            match timing {
                DepartedDuringStorage | DepartedDuringCookies => app.leave_webkit_site(&tab),
                ReturnedFromAnotherOrigin => {
                    app.note_webkit_commit(&tab, &profile, "https://app.test:8443");
                    app.note_webkit_commit(&tab, &profile, origin);
                    app.note_webkit_restored(
                        &profile,
                        vec![origin.into()],
                        app.webkit_restore_revision(&profile),
                    );
                }
                ObservedBeforeRedirect
                | RedirectedDuringObservation
                | CoalescedSharedCookieLogout
                | ObservedAfterDeparture => {}
            }
            resume.send(()).unwrap();
            futures::executor::block_on(carry);
            let mut removed = removed.lock();
            removed.sort();
            assert_eq!(removed.as_slice(), deleted, "{timing:?}");
        }
    }

    #[test]
    fn site_data_carry_rechecks_deletion_grants_in_the_foreground_writer() {
        for revoke in [false, true] {
            let (app, mock, profile, _) = carry_app(&format!("carry-writer-revoke-{revoke}"));
            let tab = TabId::new("writer-origin");
            let origin = "https://app.test";
            let login = signed_in("login", "fake-session", None, true);
            let key = cookie_key(&login);
            let fingerprint = cookie_fingerprint(&login);
            let before = Base::from([("login".into(), storage_fingerprint("fake-storage"))]);
            with_ledger(None, |ledger| {
                let entry = ledger.entry(profile.clone()).or_default();
                entry.cookies.insert(key.clone(), fingerprint.clone());
                entry.storage.insert(origin.into(), before.clone());
                touch(
                    ledger,
                    &profile,
                    "app.test",
                    PageEngine::Webkit,
                    now_ms(),
                    Some(origin),
                );
            });
            mock.set_devtools_handler("Network.getAllCookies", move |_, _| {
                Ok(json!({"cookies": [login]}))
            });
            mock.set_service_handler("ac_local_storage_read", |_, _| {
                Ok(json!({"items": [["login", "fake-storage"]]}))
            });
            let cookie_writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let storage_writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let deleted = cookie_writes.clone();
            mock.set_devtools_handler("Network.deleteCookies", move |_, _| {
                deleted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(json!({}))
            });
            let deleted = storage_writes.clone();
            mock.set_service_handler("ac_local_storage_write", move |_, _| {
                deleted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(json!({"written": 1}))
            });

            app.note_webkit_commit(&tab, &profile, origin);
            app.note_webkit_restored(
                &profile,
                vec![origin.into()],
                app.webkit_restore_revision(&profile),
            );
            WEBKIT_READ_FIXTURE.with(|fixture| {
                fixture.replace(Some(Box::new(|completed, _| {
                    completed();
                    futures::future::ready(Some(WebKitRead {
                        cookies: Vec::new(),
                        storage: BTreeMap::from([("https://app.test".into(), Some(Vec::new()))]),
                    }))
                    .boxed_local()
                })));
            });
            let foreground = Rc::new(std::cell::RefCell::new(Vec::new()));
            let queued = foreground.clone();
            app.attach_spawner(move |task| queued.borrow_mut().push(task));
            let previous_tasks = foreground.borrow().len();
            let mut carry = app.carry_site(
                profile.clone(),
                "app.test".into(),
                PageEngine::Chromium,
                None,
            );
            let mut cx = std::task::Context::from_waker(futures::task::noop_waker_ref());
            assert!(carry.as_mut().poll(&mut cx).is_pending());
            assert_eq!(writes_in_flight(&profile), 1);
            assert_eq!(foreground.borrow().len(), previous_tasks + 1);
            let writer = foreground.borrow_mut().pop().unwrap();
            assert_eq!(cookie_writes.load(std::sync::atomic::Ordering::Relaxed), 0);
            assert_eq!(storage_writes.load(std::sync::atomic::Ordering::Relaxed), 0);
            if revoke {
                app.leave_webkit_site(&tab);
                app.note_webkit_commit(&tab, &profile, origin);
                assert!(
                    !app.webkit_origins_with_checked_data(&profile)
                        .contains_key(origin)
                );
            }
            futures::executor::block_on(writer);
            let result = futures::executor::block_on(carry);
            let expected = usize::from(!revoke);
            assert_eq!(
                cookie_writes.load(std::sync::atomic::Ordering::Relaxed),
                expected
            );
            assert_eq!(
                storage_writes.load(std::sync::atomic::Ordering::Relaxed),
                expected
            );
            assert_eq!(result.removed, expected as u64);
            with_ledger(None, |ledger| {
                let entry = &ledger[&profile];
                assert_eq!(entry.cookies.get(&key), revoke.then_some(&fingerprint));
                let storage = &entry.storage[origin];
                if revoke {
                    assert_eq!(storage, &before);
                } else {
                    assert!(storage.is_empty());
                }
            });
        }
    }

    #[test]
    fn site_data_carry_serializes_a_same_origin_preflight_with_chromium_deletes() {
        let (app, mock, profile, _) = carry_app("carry-storage-preflight");
        let origin = "https://app.test";
        let tab = TabId::new("storage-delete-visit");
        let binding = WebKitStoreBinding::new(&app, profile.clone(), None);
        with_ledger(None, |ledger| {
            let entry = ledger.entry(profile.clone()).or_default();
            entry.storage.insert(
                origin.into(),
                Base::from([("login".into(), storage_fingerprint("fake-storage"))]),
            );
            note_origin(ledger, &profile, "app.test", origin);
        });
        mock.set_devtools_handler("Network.getAllCookies", |_, _| Ok(json!({"cookies": []})));
        mock.set_service_handler("ac_local_storage_read", |_, _| {
            Ok(json!({"items": [["login", "fake-storage"]]}))
        });
        mock.set_service_handler("ac_local_storage_write", move |_, data| {
            assert_eq!(data["origin"], origin);
            assert_eq!(data["remove"], json!(["login"]));
            Ok(json!({"written": 1}))
        });
        mock.gate().hold_services(&["ac_local_storage_write"]);
        app.note_webkit_commit(&tab, &profile, origin);
        app.note_webkit_restored(
            &profile,
            vec![origin.into()],
            app.webkit_restore_revision(&profile),
        );
        let grant = app.webkit_origins_with_checked_data(&profile)[origin];
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(move |completed, _| {
                completed();
                futures::future::ready(Some(WebKitRead {
                    cookies: Vec::new(),
                    storage: BTreeMap::from([(origin.into(), Some(Vec::new()))]),
                }))
                .boxed_local()
            })));
        });

        let foreground = Rc::new(std::cell::RefCell::new(Vec::new()));
        let spawned = foreground.clone();
        app.attach_spawner(move |task| spawned.borrow_mut().push(task));
        let mut carry = app.carry_site(
            profile.clone(),
            "app.test".into(),
            PageEngine::Chromium,
            None,
        );
        assert!((&mut carry).now_or_never().is_none());
        let mut writer = foreground.borrow_mut().pop().unwrap();
        assert!((&mut writer).now_or_never().is_none());
        let [deletion] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| {
                panic!("expected one Chromium deletion batch, got {held:?}")
            });

        app.leave_webkit_site(&tab);
        let expires = Instant::now() + Duration::from_secs(60);
        let mut preflight = Box::pin(app.begin_webkit_preflight(&binding, origin, expires));
        assert!((&mut preflight).now_or_never().is_none());
        assert_eq!(
            app.webkit_origins_with_checked_data(&profile).get(origin),
            Some(&grant)
        );
        assert_eq!(
            app.begin_webkit_preflight(&binding, "https://unrelated.test", expires)
                .now_or_never(),
            Some(true)
        );
        assert!(mock.gate().release(deletion.id));
        futures::executor::block_on(writer);
        assert_eq!(futures::executor::block_on(carry).storage, 1);
        assert_eq!(preflight.now_or_never(), Some(true));
        assert!(
            !app.webkit_origins_with_checked_data(&profile)
                .contains_key(origin)
        );
    }

    #[test]
    fn site_data_carry_releases_a_timed_out_gate_without_revoking_an_active_batch() {
        let (app, _, profile, _) = carry_app("carry-gate-deadline");
        let origin = "https://app.test";
        let tab = TabId::new("gate-deadline-visit");
        app.note_webkit_commit(&tab, &profile, origin);
        app.note_webkit_restored(
            &profile,
            vec![origin.into()],
            app.webkit_restore_revision(&profile),
        );
        let grant = app.webkit_origins_with_checked_data(&profile)[origin];
        app.leave_webkit_site(&tab);

        let deletion = futures::executor::block_on(enter_storage_write_lane(&profile, origin));
        let binding = WebKitStoreBinding::new(&app, profile.clone(), None);
        let (expire, timeout) = oneshot::channel::<()>();
        let released = std::cell::Cell::new(0);
        let mut gate = Box::pin(app.run_site_gate(
            binding.clone(),
            origin.into(),
            Instant::now(),
            timeout,
            || released.set(released.get() + 1),
        ));
        assert!((&mut gate).now_or_never().is_none());
        assert_eq!(released.get(), 0);
        expire.send(()).unwrap();
        assert_eq!(gate.now_or_never(), Some(()));
        assert_eq!(released.get(), 1);
        assert_eq!(
            app.webkit_origins_with_checked_data(&profile).get(origin),
            Some(&grant)
        );
        drop(deletion);
        assert_eq!(
            app.begin_webkit_preflight(&binding, origin, Instant::now())
                .now_or_never(),
            Some(false)
        );
        assert_eq!(
            app.webkit_origins_with_checked_data(&profile).get(origin),
            Some(&grant)
        );
        assert!(
            enter_storage_write_lane(&profile, origin)
                .now_or_never()
                .is_some()
        );
    }

    #[test]
    fn site_data_carry_bulk_switch_carries_once_for_a_surviving_tab() {
        use ardia_state::Action;
        use ardia_state::settings::{EngineMode, SettingsPatch};

        let host = "bulk-switch-survivor.test";
        let origin = format!("https://{host}");
        let (app, mock, profile, page) = carry_app_at("bulk-switch-survivor", &origin);
        let original = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let window = app
            .store()
            .read(|state| state.tabs[&original].window_id.clone());
        app.dispatch_action(Action::NewTab {
            window,
            tab: ardia_state::actions::NewTab {
                url: Some(format!("{origin}/second")),
                ..ardia_state::actions::NewTab::default()
            },
        })
        .unwrap();
        app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("engineMode", "webkit")
                .set("engineSwitchAsksAboutUnsavedWork", false),
            from_sync: false,
        })
        .unwrap();
        let [first, survivor] = app.store().read(|state| {
            state
                .tabs
                .values()
                .filter(|tab| {
                    tab.profile_id.as_str() == profile
                        && web_origin(&tab.url).as_deref() == Some(origin.as_str())
                })
                .map(|tab| {
                    assert_eq!(tab_engine(state, tab.id.as_str()), PageEngine::Webkit);
                    tab.id.clone()
                })
                .collect::<Vec<_>>()
                .try_into()
                .expect("two tabs on the same site")
        });
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.set_service_handler("ac_cookies_import", |_, data| {
            assert_eq!(data["cookies"].as_array().unwrap().len(), 1);
            Ok(json!({"imported": 1}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(move |completed, _| {
                completed();
                futures::future::ready(Some(WebKitRead {
                    cookies: vec![PageCookie {
                        domain: host.into(),
                        ..signed_in("login", "fake-session", None, true)
                    }],
                    ..WebKitRead::default()
                }))
                .boxed_local()
            })));
        });
        app.change_engine_mode(EngineMode::Automatic);
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| {
                panic!("expected a deduplicated site lookup, got {held:?}")
            });
        app.dispatch_quietly(Action::CloseTabs {
            tabs: vec![first],
            last_closes_window: false,
        })
        .unwrap();
        assert!(mock.gate().release(lookup.id));
        app.poll_parked();
        WEBKIT_READ_FIXTURE.with(|fixture| fixture.borrow_mut().take());
        app.store().read(|state| {
            assert_eq!(state.settings.engine_mode, EngineMode::Automatic);
            assert!(state.tabs.contains_key(&survivor));
            assert_eq!(tab_engine(state, survivor.as_str()), PageEngine::Chromium);
        });
        let imports = mock.calls().iter().filter(|call| {
            matches!(call, ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_cookies_import")
        }).count();
        assert_eq!(imports, 1, "the surviving tab still gets a single carry");
    }

    #[test]
    fn site_data_carry_bulk_switch_keeps_the_joining_origin_alive() {
        use ardia_state::Action;
        use ardia_state::settings::{EngineMode, SettingsPatch};

        let site = "joined-bulk-carry.test";
        let first_url = format!("https://a.{site}");
        let second_url = format!("https://b.{site}");
        for origin in [&first_url, &second_url] {
            remember_domain(&host_of_origin(origin), site);
        }
        let (app, mock, profile, page) = carry_app_at("joined-bulk-carry", &first_url);
        let first = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let window = app
            .store()
            .read(|state| state.tabs[&first].window_id.clone());
        let second = app
            .dispatch_action(Action::NewTab {
                window,
                tab: ardia_state::actions::NewTab {
                    url: Some(second_url.clone()),
                    ..Default::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("engineMode", "webkit")
                .set("engineSwitchAsksAboutUnsavedWork", false),
            from_sync: false,
        })
        .unwrap();
        let (release, read) = oneshot::channel();
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(move |completed, _| {
                async move {
                    read.await.unwrap();
                    completed();
                    Some(WebKitRead {
                        cookies: vec![PageCookie {
                            domain: site.into(),
                            ..signed_in("login", "fake-session", None, true)
                        }],
                        ..Default::default()
                    })
                }
                .boxed_local()
            })));
        });
        mock.set_service_handler("ac_cookies_import", |_, data| {
            assert_eq!(data["cookies"].as_array().unwrap().len(), 1);
            Ok(json!({"imported": 1}))
        });

        app.change_engine_mode(EngineMode::Automatic);
        assert_eq!(app.engine_mode_pending(), Some(EngineMode::Automatic));
        let (starter, survivor) = with_ledger(None, |ledger| {
            let origins = &ledger[&profile].sites[site].origins;
            assert_eq!(
                origins.len(),
                1,
                "both origins must join one in-flight carry"
            );
            if origins[0] == first_url {
                (first, second)
            } else {
                assert_eq!(origins[0], second_url);
                (second, first)
            }
        });
        app.dispatch_quietly(Action::CloseTabs {
            tabs: vec![starter],
            last_closes_window: false,
        })
        .unwrap();
        release.send(()).unwrap();
        app.poll_parked();
        app.store().read(|state| {
            assert_eq!(state.settings.engine_mode, EngineMode::Automatic);
            assert_eq!(tab_engine(state, survivor.as_str()), PageEngine::Chromium);
        });
        let imports = mock.calls().iter().filter(|call| {
            matches!(call, ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_cookies_import")
        }).count();
        assert_eq!(
            imports, 1,
            "the joined origin survives closure of the starter"
        );
    }

    #[test]
    fn site_data_carry_bulk_switch_ignores_fragment_changes() {
        use ardia_state::Action;
        use ardia_state::settings::{EngineMode, SettingsPatch};

        let host = "bulk-switch-fragment.test";
        let (app, mock, profile, page) =
            carry_app_at("bulk-switch-fragment", &format!("https://{host}/home#one"));
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new().set("engineMode", "webkit"),
            from_sync: false,
        })
        .unwrap();
        mock.set_evaluator(|_, _| Ok(Some(Value::Bool(false))));
        mock.gate().hold(|kind| matches!(kind, ardia_engine::mock_gate::HeldKind::Evaluate { code, .. } if code.contains("defaultValue")));
        app.change_engine_mode(EngineMode::Automatic);
        let [check] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| {
                panic!("expected a held unsaved-work check, got {held:?}")
            });
        app.dispatch_quietly(Action::UpdatePage {
            tab,
            update: ardia_state::actions::PageUpdate {
                url: Some(format!("https://{host}/home#two")),
                ..Default::default()
            },
        })
        .unwrap();
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        assert!(mock.gate().release(check.id));
        app.poll_parked();
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| {
                panic!("a fragment change must still allow the site lookup, got {held:?}")
            });
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(|_, _| {
                futures::future::ready(None).boxed_local()
            })));
        });
        assert!(mock.gate().release(lookup.id));
        app.poll_parked();
        assert_eq!(
            app.store().snapshot().settings.engine_mode,
            EngineMode::Automatic
        );
        with_ledger(None, |ledger| {
            assert_eq!(
                ledger[&profile].sites[host].origins,
                [format!("https://{host}")]
            );
        });
    }

    #[test]
    fn site_data_carry_rejects_a_top_app_that_returns_to_its_original_profile() {
        use ardia_state::Action;

        let (app, mock, profile, page) = carry_app("top-app-carry-round-trip");
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let original = ProfileId::new(&profile);
        let other = app
            .dispatch_action(Action::CreateProfile {
                name: "Top App carry destination".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_action(Action::ShareProfileData {
            profile: other.clone(),
            with: original.clone(),
        })
        .unwrap();
        for id in [&original, &other] {
            app.dispatch_action(Action::UpdateProfile {
                profile: id.clone(),
                patch: ardia_state::actions::ProfilePatch {
                    share_top_apps: Some(true),
                    ..Default::default()
                },
            })
            .unwrap();
        }
        app.dispatch_action(Action::PinTabs {
            tabs: vec![tab.clone()],
            pin: Some(ardia_state::model::TabPin::TILE),
        })
        .unwrap();
        app.pump();

        let host = "top-app-carry-round-trip.test";
        let url = format!("https://{host}/");
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        let mut carry = app.carry_sign_in(&tab, &url, PageEngine::Webkit, None);
        assert!((&mut carry).now_or_never().is_none());
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| panic!("expected one suspended lookup, got {held:?}"));
        let window = app.store().read(|state| state.tabs[&tab].window_id.clone());
        for profile in [other, original] {
            app.dispatch_quietly(Action::SwitchProfile {
                window: window.clone(),
                profile: profile.clone(),
            })
            .unwrap();
            if app
                .store()
                .read(|state| state.tabs[&tab].profile_id != profile)
            {
                let mirror = app.store().read(|state| {
                    state
                        .tabs
                        .values()
                        .find(|candidate| {
                            candidate.profile_id == profile
                                && candidate.pin.as_ref().is_some_and(|pin| pin.is_tile())
                                && candidate.id != tab
                        })
                        .unwrap()
                        .id
                        .clone()
                });
                app.dispatch_quietly(Action::ActivateTab { tab: mirror })
                    .unwrap();
            }
            assert_eq!(app.store().snapshot().tabs[&tab].profile_id, profile);
            assert_eq!(app.engine_tab(&tab), Some(page));
        }
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(|_, _| {
                futures::future::ready(None).boxed_local()
            })));
        });
        assert!(mock.gate().release(lookup.id));
        assert_eq!(futures::executor::block_on(carry), 0);
        WEBKIT_READ_FIXTURE.with(|fixture| fixture.borrow_mut().take());
        assert!(knows_host(host));
        with_ledger(None, |ledger| {
            assert!(
                !ledger
                    .get(&profile)
                    .is_some_and(|entry| entry.sites.contains_key(host)),
                "the round trip must not revive the old carry"
            );
        });
    }

    #[test]
    fn site_data_carry_bulk_switch_skips_a_page_moved_during_unsaved_check() {
        use ardia_state::Action;
        use ardia_state::settings::{EngineMode, SettingsPatch};

        let host = "bulk-switch-old-site.test";
        let (app, mock, profile, page) =
            carry_app_at("bulk-switch-moved", &format!("https://{host}/"));
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let target = app
            .dispatch_quietly(Action::CreateProfile {
                name: "Bulk switch destination".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new().set("engineMode", "webkit"),
            from_sync: false,
        })
        .unwrap();
        mock.set_evaluator(|_, _| Ok(Some(Value::Bool(false))));
        mock.gate().hold(|kind| matches!(kind, ardia_engine::mock_gate::HeldKind::Evaluate { code, .. } if code.contains("defaultValue")));
        app.change_engine_mode(EngineMode::Automatic);
        let [check] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| {
                panic!("expected a held unsaved-work check, got {held:?}")
            });
        app.dispatch_quietly(Action::MoveTabsToProfile {
            tabs: vec![tab.clone()],
            profile: target.clone(),
            before: None,
            background: true,
        })
        .unwrap();
        let new_url = "https://bulk-switch-new-site.test/";
        app.dispatch_quietly(Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::actions::PageUpdate {
                url: Some(new_url.into()),
                ..Default::default()
            },
        })
        .unwrap();
        app.store().read(|state| {
            assert_eq!(state.tabs[&tab].profile_id, target);
            assert_eq!(state.tabs[&tab].url, new_url);
        });
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        assert!(mock.gate().release(check.id));
        app.poll_parked();
        assert!(
            mock.gate().held().is_empty(),
            "the original site must never be looked up for the new profile"
        );
        assert_eq!(
            app.store().snapshot().settings.engine_mode,
            EngineMode::Automatic
        );
        with_ledger(None, |ledger| {
            for key in [&profile, target.as_str()] {
                assert!(
                    !ledger
                        .get(key)
                        .is_some_and(|entry| entry.sites.contains_key(host))
                );
            }
        });
    }

    #[test]
    fn site_data_carry_rejects_a_tab_that_returns_to_its_original_profile() {
        use ardia_state::Action;

        let (app, mock, profile, page) = carry_app("carry-profile-round-trip");
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let original = ProfileId::new(&profile);
        let other = app
            .dispatch_quietly(Action::CreateProfile {
                name: "Carry round trip".into(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap();
        let host = "carry-profile-round-trip.test";
        let url = format!("https://{host}/");
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        let mut carry = app.carry_sign_in(&tab, &url, PageEngine::Webkit, None);
        assert!((&mut carry).now_or_never().is_none());
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| panic!("expected one suspended lookup, got {held:?}"));
        for profile in [other, original.clone()] {
            app.dispatch_quietly(Action::MoveTabsToProfile {
                tabs: vec![tab.clone()],
                profile,
                before: None,
                background: true,
            })
            .unwrap();
        }
        assert_eq!(app.store().snapshot().tabs[&tab].profile_id, original);
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(|_, _| {
                futures::future::ready(None).boxed_local()
            })));
        });
        assert!(mock.gate().release(lookup.id));
        assert_eq!(futures::executor::block_on(carry), 0);
        WEBKIT_READ_FIXTURE.with(|fixture| fixture.borrow_mut().take());
        assert!(knows_host(host));
        with_ledger(None, |ledger| {
            assert!(
                !ledger
                    .get(&profile)
                    .is_some_and(|entry| entry.sites.contains_key(host))
            );
        });
    }

    #[test]
    fn site_data_carry_mode_switch_abandons_a_tab_moved_during_lookup() {
        let (app, mock, profile, page) = carry_app("carry-mode-switch-moved");
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let host = "moved-carry-mode-switch.test";
        let url = format!("https://{host}/");
        let target = app.store().read(|state| {
            state
                .profiles
                .keys()
                .find(|id| id.as_str() != profile)
                .cloned()
                .unwrap()
        });
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        let mut carry = app.carry_sign_in(&tab, &url, PageEngine::Webkit, None);
        assert!((&mut carry).now_or_never().is_none());
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| panic!("expected one mode-switch lookup, got {held:?}"));
        let binding =
            WebKitStoreBinding::new(&app, profile.clone(), Some(ProfileId::new(&profile)));
        app.dispatch_quietly(ardia_state::Action::MoveTabsToProfile {
            tabs: vec![tab.clone()],
            profile: target.clone(),
            before: None,
            background: true,
        })
        .unwrap();
        assert!(binding.store_is_current(&app));
        assert!(
            app.store()
                .read(|state| state.tabs[&tab].profile_id == target)
        );
        assert!(mock.gate().release(lookup.id));
        assert_eq!(futures::executor::block_on(carry), 0);
        assert!(knows_host(host));
        with_ledger(None, |ledger| {
            assert!(
                !ledger
                    .get(&profile)
                    .is_some_and(|entry| entry.sites.contains_key(host))
            );
        });
    }

    #[test]
    fn site_data_carry_stops_chromium_storage_reads_after_its_binding_retires() {
        for during_storage in [false, true] {
            let (app, mock, profile, _) =
                carry_app(&format!("carry-chromium-retired-{during_storage}"));
            let site = "app.test";
            let first = "https://app.test";
            let second = "https://later.app.test";
            with_ledger(None, |ledger| {
                note_origin(ledger, &profile, site, first);
                note_origin(ledger, &profile, site, second);
            });
            mock.set_devtools_handler("Network.getAllCookies", |_, _| Ok(json!({"cookies": []})));
            let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let calls = reads.clone();
            mock.set_service_handler("ac_local_storage_read", move |_, _| {
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(json!({"items": []}))
            });
            if during_storage {
                mock.gate().hold_services(&["ac_local_storage_read"]);
            } else {
                mock.gate()
                    .hold(|kind| kind.label().starts_with("Network.getAllCookies"));
            }
            let mut carry = app.carry_site(
                profile.clone(),
                site.into(),
                PageEngine::Webkit,
                Some(first.into()),
            );
            assert!((&mut carry).now_or_never().is_none());
            let [read] = mock
                .gate()
                .held()
                .try_into()
                .unwrap_or_else(|held: Vec<_>| panic!("expected one Chromium read, got {held:?}"));
            let expected = usize::from(during_storage);
            assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), expected);
            let epoch = clear_epoch(&profile);
            app.dispatch_action(ardia_state::Action::DeleteProfile {
                profile: ProfileId::new(&profile),
            })
            .unwrap();
            assert!(clear_epoch(&profile) > epoch);
            mock.gate().stop_holding();
            assert!(mock.gate().release(read.id));
            assert_eq!(futures::executor::block_on(carry), SiteDataCarry::default());
            assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), expected);
        }
    }

    #[test]
    fn site_data_carry_mode_switch_abandons_a_profile_deleted_during_lookup() {
        let (app, mock, profile, page) = carry_app("carry-mode-switch-deleted");
        let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
        let host = "deleted-carry-mode-switch.test";
        let url = format!("https://{host}/");
        assert!(!knows_host(host));
        mock.set_service_handler("ac_registrable_domains", move |_, _| {
            Ok(json!({"domains": [host]}))
        });
        mock.gate().hold_services(&["ac_registrable_domains"]);
        let mut carry = app.carry_sign_in(&tab, &url, PageEngine::Webkit, None);
        assert!((&mut carry).now_or_never().is_none());
        let [lookup] = mock
            .gate()
            .held()
            .try_into()
            .unwrap_or_else(|held: Vec<_>| panic!("expected one domain lookup, got {held:?}"));
        let epoch = clear_epoch(&profile);
        app.dispatch_action(ardia_state::Action::DeleteProfile {
            profile: ProfileId::new(&profile),
        })
        .unwrap();
        assert!(clear_epoch(&profile) > epoch);
        let webkit_read = Rc::new(std::cell::Cell::new(false));
        let did_read = webkit_read.clone();
        WEBKIT_READ_FIXTURE.with(|fixture| {
            fixture.replace(Some(Box::new(move |_, _| {
                did_read.set(true);
                futures::future::ready(None).boxed_local()
            })));
        });
        assert!(mock.gate().release(lookup.id));
        assert_eq!(futures::executor::block_on(carry), 0);
        WEBKIT_READ_FIXTURE.with(|fixture| fixture.borrow_mut().take());
        assert!(knows_host(host));
        assert!(!webkit_read.get());
        with_ledger(None, |ledger| {
            assert!(
                !ledger
                    .get(&profile)
                    .is_some_and(|entry| entry.sites.contains_key(host))
            );
        });
    }

    #[test]
    fn site_data_carry_records_a_landed_webkit_write_after_its_owner_retires() {
        for partial in [false, true] {
            let (app, mock, profile, page) =
                carry_app(&format!("carry-record-after-retire-{partial}"));
            let tab = app.bridge.lock().tabs.by_right(&page).cloned().unwrap();
            let site = "app.test";
            let origin = "https://app.test";
            let later = "https://later.app.test";
            remember_domain(site, site);
            with_ledger(None, |ledger| {
                note_origin(ledger, &profile, site, later);
            });
            let login = signed_in("login", "fake-session", None, true);
            let login_key = cookie_key(&login);
            let fingerprint = cookie_fingerprint(&login);
            mock.set_devtools_handler("Network.getAllCookies", move |_, _| {
                Ok(json!({"cookies": [login]}))
            });
            mock.set_service_handler("ac_local_storage_read", |_, _| {
                Ok(json!({"items": [["login", "fake-storage"]]}))
            });
            let witness = TabId::new("write-retirement-active-visit");
            app.note_webkit_commit(&witness, &profile, origin);
            assert!(
                !app.webkit_origins_with_checked_data(&profile)
                    .contains_key(origin)
            );
            let seen = commit_count(&profile);
            WEBKIT_READ_FIXTURE.with(|fixture| {
                fixture.replace(Some(Box::new(|completed, _| {
                    completed();
                    futures::future::ready(Some(WebKitRead {
                        cookies: Vec::new(),
                        storage: BTreeMap::from([
                            (origin.into(), Some(Vec::new())),
                            (later.into(), Some(Vec::new())),
                        ]),
                    }))
                    .boxed_local()
                })));
            });
            let (complete, completion) = oneshot::channel::<()>();
            let submitted = Rc::new(std::cell::RefCell::new(Vec::new()));
            let started = submitted.clone();
            WEBKIT_WRITE_FIXTURE.with(|fixture| {
                fixture.replace(Some(Box::new(move |cookies, storage, still| {
                    assert_eq!(cookies.len(), 1);
                    assert_eq!(storage.len(), 2);
                    let mut completion = Some(completion);
                    async move {
                        let written = write_webkit_storage(
                            WebKitWritten {
                                cookies: 1,
                                ..WebKitWritten::default()
                            },
                            storage,
                            still.expect("the tab guards the native writer").as_ref(),
                            |next, change| {
                                assert_eq!(change.set.len(), 1);
                                started.borrow_mut().push(next.to_owned());
                                let hold = if (next == origin) == partial {
                                    completion.take()
                                } else {
                                    None
                                };
                                async move {
                                    if let Some(hold) = hold {
                                        hold.await.unwrap();
                                    }
                                    1
                                }
                            },
                        )
                        .await;
                        Some(written)
                    }
                    .boxed_local()
                })));
            });
            let foreground = Rc::new(std::cell::RefCell::new(Vec::new()));
            let spawned = foreground.clone();
            app.attach_spawner(move |task| spawned.borrow_mut().push(task));
            let binding =
                WebKitStoreBinding::new(&app, profile.clone(), Some(ProfileId::new(&profile)));
            let mut carry = app.carry_sign_in(&tab, origin, PageEngine::Webkit, None);
            assert!((&mut carry).now_or_never().is_none());
            let mut writer = foreground.borrow_mut().pop().unwrap();
            assert!((&mut writer).now_or_never().is_none());
            let expected = [origin, later];
            let expected = &expected[..if partial { 1 } else { 2 }];
            assert_eq!(submitted.borrow().as_slice(), expected);
            let domains = [site.into()];
            let origins = [origin.into(), later.into()];
            let mut waiter = enter_commit_lane(&profile);
            assert!((&mut waiter).now_or_never().is_none());
            assert!(!committed_since(&profile, seen, &domains, &origins));

            app.dispatch_action(ardia_state::Action::CloseTabs {
                tabs: vec![tab.clone()],
                last_closes_window: false,
            })
            .unwrap();
            assert!(app.store().read(|state| state.tab(tab.as_str()).is_none()));
            assert!(binding.store_is_current(&app));
            complete.send(()).unwrap();
            futures::executor::block_on(writer);
            assert_eq!(futures::executor::block_on(carry), 1);
            assert_eq!(submitted.borrow().as_slice(), expected);
            let _turn = waiter
                .now_or_never()
                .expect("the overlapping carry can proceed");
            assert!(committed_since(&profile, seen, &domains, &origins));
            with_ledger(None, |ledger| {
                let entry = &ledger[&profile];
                assert_eq!(entry.cookies.get(&login_key), Some(&fingerprint));
                let storage_fingerprint = storage_fingerprint("fake-storage");
                assert_eq!(
                    entry.storage[origin].get("login"),
                    Some(&storage_fingerprint)
                );
                assert_eq!(
                    entry.storage[later].get("login"),
                    (!partial).then_some(&storage_fingerprint)
                );
                assert_eq!(
                    entry.sites[site].carried.get(PageEngine::Webkit).is_some(),
                    !partial
                );
            });
            assert!(
                !app.webkit_origins_with_checked_data(&profile)
                    .contains_key(origin)
            );
        }
    }

    #[test]
    fn site_data_carry_stops_webkit_reads_when_a_profile_is_deleted() {
        use ardia_state::{Action, ProfileId};

        for waiting_for_storage in [false, true] {
            let (app, mock, profile, _) =
                carry_app(&format!("carry-deleted-profile-{waiting_for_storage}"));
            let origin = "https://app.test";
            with_ledger(None, |ledger| {
                touch(
                    ledger,
                    &profile,
                    "app.test",
                    PageEngine::Webkit,
                    now_ms(),
                    Some(origin),
                );
            });
            mock.set_devtools_handler("Network.getAllCookies", |_, _| Ok(json!({"cookies": []})));
            let (release, suspended) = oneshot::channel();
            let reached = Rc::new(std::cell::Cell::new(false));
            let waiting = reached.clone();
            let storage_reads = Rc::new(std::cell::Cell::new(0));
            let started = storage_reads.clone();
            WEBKIT_READ_FIXTURE.with(|fixture| {
                fixture.replace(Some(Box::new(move |completed, still| {
                    async move {
                        let mut suspended = Some(suspended);
                        if !waiting_for_storage {
                            waiting.set(true);
                            suspended.take().unwrap().await.unwrap();
                        }
                        completed();
                        finish_webkit_read(
                            Vec::new(),
                            [
                                (origin.into(), format!("{origin}/")),
                                (
                                    "https://second.app.test".into(),
                                    "https://second.app.test/".into(),
                                ),
                            ],
                            &still,
                            |_| {
                                started.set(started.get() + 1);
                                waiting.set(true);
                                let reply = suspended.take();
                                async move {
                                    if let Some(reply) = reply {
                                        reply.await.unwrap();
                                    }
                                    Some(Vec::new())
                                }
                            },
                        )
                        .await
                    }
                    .boxed_local()
                })));
            });
            let mut carry = app.carry_site(
                profile.clone(),
                "app.test".into(),
                PageEngine::Chromium,
                None,
            );
            let mut cx = std::task::Context::from_waker(futures::task::noop_waker_ref());
            assert!(carry.as_mut().poll(&mut cx).is_pending());
            assert!(reached.get());
            let epoch = clear_epoch(&profile);
            app.dispatch_action(Action::DeleteProfile {
                profile: ProfileId::new(&profile),
            })
            .unwrap();
            assert!(clear_epoch(&profile) > epoch);
            release.send(()).unwrap();
            assert_eq!(futures::executor::block_on(carry), SiteDataCarry::default());
            assert_eq!(storage_reads.get(), usize::from(waiting_for_storage));
            assert_eq!(writes_in_flight(&profile), 0);
        }
    }

    fn carry_back(
        app: &Arc<AppCoordinator>,
        profile: &str,
        page: EngineTabId,
        chromium: Vec<PageCookie>,
        webkit: Vec<PageCookie>,
        site: &str,
        webkit_recorded: bool,
    ) -> impl Future<Output = SiteDataCarry> + use<> {
        carry_back_while(
            app,
            profile,
            page,
            chromium,
            webkit,
            site,
            webkit_recorded,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn carry_back_while(
        app: &Arc<AppCoordinator>,
        profile: &str,
        page: EngineTabId,
        chromium: Vec<PageCookie>,
        webkit: Vec<PageCookie>,
        site: &str,
        webkit_recorded: bool,
        still: Option<StillWanted>,
    ) -> impl Future<Output = SiteDataCarry> + use<> {
        let now = now_ms() / 1000.0;
        let cookies = merge_into(
            &cookie_map(&webkit, now),
            &cookie_map(&chromium, now),
            &Base::new(),
            cookie_fingerprint,
            |_, _| true,
            |_| false,
            |_| true,
        );
        let epoch = clear_epoch(profile);
        let claim = claim_write(profile, epoch).expect("no clear is running");
        let plan = CarryWrite {
            webkit_restore: None,
            chromium_deletions: None,
            binding: WebKitStoreBinding::new(app, profile.to_owned(), None),
            site: site.to_owned(),
            to: PageEngine::Chromium,
            data_dir: None,
            put: cookies.put.iter().map(|(_, c)| c.clone()).collect(),
            drop: Vec::new(),
            storage: BTreeMap::new(),
            page: Some(page),
            cookie_base: Base::new(),
            cookies,
            storage_merges: Vec::new(),
            conflicts: 0,
            writing: true,
            present: chromium,
            still,
            carrying: None,
            turn: None,
            domains: vec![site.to_owned()],
            origins: Vec::new(),
        };
        if webkit_recorded {
            with_ledger(None, |ledger| {
                touch(ledger, profile, site, PageEngine::Webkit, now_ms(), None)
            });
        }
        Arc::clone(app).write_carry(plan, claim)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_plan(
        app: &Arc<AppCoordinator>,
        profile: &str,
        page: EngineTabId,
        site: &str,
        put: Vec<PageCookie>,
        drop: Vec<PageCookie>,
        carrying: Option<Rc<CarryClaim>>,
    ) -> impl Future<Output = SiteDataCarry> + use<> {
        write_plan_with(
            app,
            profile,
            page,
            site,
            put,
            drop,
            carrying,
            BTreeMap::new(),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn write_plan_with(
        app: &Arc<AppCoordinator>,
        profile: &str,
        page: EngineTabId,
        site: &str,
        put: Vec<PageCookie>,
        drop: Vec<PageCookie>,
        carrying: Option<Rc<CarryClaim>>,
        storage: BTreeMap<String, StorageChange>,
        still: Option<StillWanted>,
    ) -> impl Future<Output = SiteDataCarry> + use<> {
        let keyed = |cookies: &[PageCookie]| -> Vec<(String, PageCookie)> {
            cookies.iter().map(|c| (cookie_key(c), c.clone())).collect()
        };
        let base: Base = put
            .iter()
            .map(|c| (cookie_key(c), cookie_fingerprint(c)))
            .collect();
        let cookies = Merged {
            put: keyed(&put),
            drop: keyed(&drop),
            base,
            conflicts: 0,
            held: 0,
        };
        let epoch = clear_epoch(profile);
        let claim = claim_write(profile, epoch).expect("no clear is running");
        let plan = CarryWrite {
            webkit_restore: None,
            chromium_deletions: None,
            binding: WebKitStoreBinding::new(app, profile.to_owned(), None),
            site: site.to_owned(),
            to: PageEngine::Chromium,
            data_dir: None,
            put,
            drop,
            storage,
            page: Some(page),
            cookie_base: Base::new(),
            cookies,
            storage_merges: Vec::new(),
            conflicts: 0,
            writing: true,
            present: Vec::new(),
            still,
            carrying,
            turn: None,
            domains: vec![site.to_owned()],
            origins: Vec::new(),
        };
        Arc::clone(app).write_carry(plan, claim)
    }

    fn chromium_accepts(mock: &ardia_engine::MockBrowserEngine, refused: &'static [&'static str]) {
        mock.set_devtools_handler("Network.setCookie", move |_, params| {
            let name = params["name"].as_str().unwrap_or_default();
            Ok(json!({ "success": !refused.contains(&name) }))
        });
    }

    fn sent_same_sites(
        mock: &ardia_engine::MockBrowserEngine,
    ) -> BTreeMap<String, (String, Option<String>)> {
        mock.calls()
            .iter()
            .filter_map(|call| match call {
                ardia_engine::mock::MockCall::DevTools(_, method, Some(c))
                    if method == "Network.setCookie" =>
                {
                    Some((
                        c["name"].as_str().unwrap_or_default().to_owned(),
                        (
                            c["value"].as_str().unwrap_or_default().to_owned(),
                            c["sameSite"].as_str().map(str::to_owned),
                        ),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_cookie_carried_back_into_chromium_keeps_the_same_site_webkit_cannot_tell_apart() {
        let _started = crate::telemetry::test_client::start_isolated(true);
        crate::webkit::telemetry::set_allowed(true);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let (app, mock, profile, page) = carry_app("same-site-kept");
        chromium_accepts(&mock, &[]);
        let chromium = vec![
            signed_in("__Secure-3PSID", "c1", Some("None"), true),
            signed_in("lax_default", "c1", None, true),
            signed_in("explicit_lax", "c1", Some("Lax"), true),
            signed_in("now_strict", "c1", Some("Lax"), true),
            signed_in("now_lax", "c1", Some("None"), true),
            signed_in("now_insecure", "c1", Some("None"), true),
        ];
        let webkit = vec![
            signed_in("__Secure-3PSID", "w2", None, true),
            signed_in("lax_default", "w2", Some("Lax"), true),
            signed_in("explicit_lax", "w2", Some("Lax"), true),
            signed_in("now_strict", "w2", Some("Strict"), true),
            signed_in("now_lax", "w2", Some("Lax"), true),
            signed_in("now_insecure", "w2", None, false),
        ];
        let _ = take();
        let carry = futures::executor::block_on(carry_back(
            &app,
            &profile,
            page,
            chromium,
            webkit,
            "kept.test",
            false,
        ));
        assert_eq!(carry.cookies, 6);
        let sent = sent_same_sites(&mock);
        let expect =
            |value: &str, same_site: Option<&str>| (value.to_owned(), same_site.map(str::to_owned));
        assert_eq!(sent["__Secure-3PSID"], expect("w2", Some("None")));
        assert_eq!(sent["lax_default"], expect("w2", None));
        assert_eq!(sent["explicit_lax"], expect("w2", Some("Lax")));
        assert_eq!(sent["now_strict"], expect("w2", Some("Strict")));
        assert_eq!(sent["now_lax"], expect("w2", Some("Lax")));
        assert_eq!(sent["now_insecure"], expect("w2", None));
        let counts = take();
        assert_eq!(counts["site_data_same_site_kept"], 2);
        assert_eq!(counts["site_data_chromium_values_replaced"], 6);
        assert_eq!(counts["site_data_chromium_writes_no_webkit_record"], 6);
        crate::webkit::telemetry::set_allowed(false);
    }

    #[test]
    fn same_site_and_replaced_counts_need_chromium_to_accept_every_cookie() {
        let _started = crate::telemetry::test_client::start_isolated(true);
        crate::webkit::telemetry::set_allowed(true);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let (app, mock, profile, page) = carry_app("same-site-refused");
        let chromium = vec![signed_in("sid", "c1", Some("None"), true)];
        let webkit = vec![
            signed_in("sid", "w2", None, true),
            PageCookie {
                session: true,
                ..signed_in("fresh", "new", None, true)
            },
        ];
        chromium_accepts(&mock, &["fresh"]);
        let _ = take();
        let carry = futures::executor::block_on(carry_back(
            &app,
            &profile,
            page,
            chromium.clone(),
            webkit.clone(),
            "refused.test",
            false,
        ));
        assert_eq!(
            carry.cookies, 1,
            "only the cookie Chromium stored counts as carried"
        );
        let counts = take();
        assert_eq!(counts["site_data_same_site_kept"], 0);
        assert_eq!(counts["site_data_chromium_values_replaced"], 0);
        assert_eq!(counts["site_data_chromium_writes_no_webkit_record"], 1);
        let carried = with_ledger(None, |ledger| {
            ledger
                .get(&profile)
                .and_then(|p| p.sites.get("refused.test"))
                .and_then(|entry| entry.carried.get(PageEngine::Chromium))
        });
        assert_eq!(
            carried, None,
            "a carry Chromium refused part of isn't marked done"
        );
        chromium_accepts(&mock, &[]);
        let carry = futures::executor::block_on(carry_back(
            &app,
            &profile,
            page,
            chromium,
            webkit,
            "recorded.test",
            true,
        ));
        assert_eq!(carry.cookies, 2);
        let counts = take();
        assert_eq!(counts["site_data_same_site_kept"], 1);
        assert_eq!(counts["site_data_chromium_values_replaced"], 1);
        assert_eq!(
            counts["site_data_chromium_writes_no_webkit_record"], 0,
            "a site with WebKit time recorded"
        );
        crate::webkit::telemetry::set_allowed(false);
    }

    #[test]
    fn a_partitioned_chromium_cookie_never_lends_its_same_site_to_an_unpartitioned_one() {
        let carried = PageCookie {
            same_site: None,
            ..signed_in("sid", "w2", None, true)
        };
        let partitioned = PageCookie {
            partition_key: Some(json!({ "topLevelSite": "https://top.test" })),
            ..signed_in("sid", "p1", Some("None"), true)
        };
        let _started = crate::telemetry::test_client::start_isolated(true);
        crate::webkit::telemetry::set_allowed(true);
        let (app, mock, profile, page) = carry_app("same-site-partitioned");
        chromium_accepts(&mock, &[]);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let _ = take();
        futures::executor::block_on(carry_back(
            &app,
            &profile,
            page,
            vec![partitioned],
            vec![carried],
            "partitioned.test",
            false,
        ));
        assert_eq!(sent_same_sites(&mock)["sid"], ("w2".to_owned(), None));
        let counts = take();
        assert_eq!(counts["site_data_same_site_kept"], 0);
        assert_eq!(counts["site_data_chromium_values_replaced"], 0);
        crate::webkit::telemetry::set_allowed(false);
    }

    #[test]
    fn an_opaque_partition_never_lends_its_same_site_to_an_unpartitioned_cookie() {
        let _started = crate::telemetry::test_client::start_isolated(true);
        crate::webkit::telemetry::set_allowed(true);
        let (app, mock, profile, page) = carry_app("same-site-opaque");
        chromium_accepts(&mock, &[]);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let opaque = PageCookie {
            partition_key_opaque: Some(true),
            ..signed_in("sid", "p1", Some("None"), true)
        };
        let _ = take();
        futures::executor::block_on(carry_back(
            &app,
            &profile,
            page,
            vec![opaque],
            vec![signed_in("sid", "w2", None, true)],
            "opaque.test",
            false,
        ));
        assert_eq!(sent_same_sites(&mock)["sid"], ("w2".to_owned(), None));
        let counts = take();
        assert_eq!(counts["site_data_same_site_kept"], 0);
        assert_eq!(counts["site_data_chromium_values_replaced"], 0);
        crate::webkit::telemetry::set_allowed(false);
    }

    #[test]
    fn every_cookie_of_a_carry_goes_to_chromium_at_once() {
        let (app, mock, profile, page) = carry_app("same-site-together");
        chromium_accepts(&mock, &[]);
        mock.gate().hold(|kind| {
            matches!(kind, ardia_engine::mock_gate::HeldKind::DevTools { method, .. } if method == "Network.setCookie")
        });
        let mut writing = Box::pin(carry_back(
            &app,
            &profile,
            page,
            Vec::new(),
            vec![
                signed_in("a", "1", None, true),
                signed_in("b", "2", None, true),
                signed_in("c", "3", None, true),
            ],
            "together.test",
            false,
        ));
        assert!((&mut writing).now_or_never().is_none());
        assert_eq!(
            mock.gate().held().len(),
            3,
            "one slow cookie doesn't hold back the others"
        );
        mock.gate().stop_holding();
        mock.gate().release_all();
        assert_eq!(futures::executor::block_on(writing).cookies, 3);
    }

    #[test]
    fn a_carry_whose_move_went_stale_writes_nothing() {
        let (app, mock, profile, page) = carry_app("same-site-stale");
        chromium_accepts(&mock, &[]);
        let stale: StillWanted = Rc::new(|| false);
        let carry = futures::executor::block_on(carry_back_while(
            &app,
            &profile,
            page,
            Vec::new(),
            vec![signed_in("sid", "w2", None, true)],
            "stale-write.test",
            false,
            Some(stale),
        ));
        assert_eq!(carry, SiteDataCarry::default());
        assert!(
            sent_same_sites(&mock).is_empty(),
            "nothing reaches Chromium once the hold or close made the move stale"
        );
    }

    #[test]
    fn sets_and_removals_go_to_chromium_in_one_submission() {
        let (app, mock, profile, page) = carry_app("carry-one-submission");
        chromium_accepts(&mock, &[]);
        mock.gate().hold(|kind| {
            matches!(kind, ardia_engine::mock_gate::HeldKind::DevTools { method, .. }
                if method == "Network.setCookie" || method == "Network.deleteCookies")
        });
        let mut writing = Box::pin(write_plan(
            &app,
            &profile,
            page,
            "one-submission.test",
            vec![signed_in("set-me", "1", None, true)],
            vec![signed_in("drop-me", "1", None, true)],
            None,
        ));
        assert!((&mut writing).now_or_never().is_none());
        let methods: Vec<String> = mock
            .gate()
            .held()
            .into_iter()
            .map(|held| held.kind.label())
            .collect();
        assert!(
            methods.iter().any(|m| m.starts_with("Network.setCookie"))
                && methods
                    .iter()
                    .any(|m| m.starts_with("Network.deleteCookies")),
            "a removal never waits behind the sets: {methods:?}"
        );
        mock.gate().stop_holding();
        mock.gate().release_all();
        let carry = futures::executor::block_on(writing);
        assert_eq!((carry.cookies, carry.removed), (1, 1));
    }

    #[test]
    fn carries_of_one_profile_commit_one_at_a_time_and_skip_a_waiter_that_left() {
        let profile = "lane-turns";
        let first = futures::executor::block_on(enter_commit_lane(profile));
        let mut left = enter_commit_lane(profile);
        assert!(
            (&mut left).now_or_never().is_none(),
            "the second waits its turn"
        );
        let mut next = enter_commit_lane(profile);
        assert!((&mut next).now_or_never().is_none());
        drop(left);
        drop(first);
        let turn = (&mut next)
            .now_or_never()
            .expect("a waiter that left doesn't hold up the one behind it");
        let mut other = enter_commit_lane("lane-other-profile");
        assert!(
            (&mut other).now_or_never().is_some(),
            "another profile's commits don't wait"
        );
        let mut after = enter_commit_lane(profile);
        assert!((&mut after).now_or_never().is_none());
        drop(turn);
        assert!((&mut after).now_or_never().is_some());
    }

    #[test]
    fn a_turn_granted_to_a_waiter_that_then_left_passes_on() {
        let profile = "lane-granted";
        let first = futures::executor::block_on(enter_commit_lane(profile));
        let mut granted = enter_commit_lane(profile);
        assert!((&mut granted).now_or_never().is_none());
        let mut behind = enter_commit_lane(profile);
        assert!((&mut behind).now_or_never().is_none());
        drop(first);
        drop(granted);
        assert!(
            (&mut behind).now_or_never().is_some(),
            "the turn the leaving waiter was handed reaches the next one"
        );
    }

    #[test]
    fn a_carry_reads_again_when_an_overlapping_commit_landed_after_its_read() {
        let profile = "lane-commits";
        let seen = commit_count(profile);
        assert!(!committed_since(profile, seen, &["a.example".into()], &[]));
        note_commit(profile, &["a.example".into()], &[]);
        assert!(committed_since(
            profile,
            seen,
            &["login.a.example".into()],
            &[]
        ));
        assert!(!committed_since(profile, seen, &["b.example".into()], &[]));
        note_commit(profile, &[], &["https://c.example".into()]);
        assert!(committed_since(
            profile,
            seen,
            &[],
            &["https://c.example".into()]
        ));
        let now = commit_count(profile);
        for i in 0..(MAX_RECENT_COMMITS + 1) {
            note_commit(profile, &[format!("z{i}.example")], &[]);
        }
        assert!(
            committed_since(profile, now, &["b.example".into()], &[]),
            "a log that dropped commits since the read can't rule out an overlap"
        );
    }

    #[test]
    fn a_move_gone_stale_before_the_storage_writes_keeps_the_cookies_it_already_carried() {
        let (app, mock, profile, page) = carry_app("stale-before-storage");
        chromium_accepts(&mock, &[]);
        mock.set_service_handler("ac_local_storage_write", |_, _| Ok(json!({ "written": 1 })));
        let asked = Rc::new(std::cell::Cell::new(0u32));
        let counted = Rc::clone(&asked);
        let still: StillWanted = Rc::new(move || {
            counted.set(counted.get() + 1);
            counted.get() <= 2
        });
        let mut storage = BTreeMap::new();
        storage.insert(
            "https://storage.test".to_owned(),
            StorageChange {
                set: vec![("k".into(), "v".into())],
                remove: Vec::new(),
            },
        );
        let carry = futures::executor::block_on(write_plan_with(
            &app,
            &profile,
            page,
            "storage.test",
            vec![signed_in("written-first", "1", None, true)],
            Vec::new(),
            None,
            storage,
            Some(still),
        ));
        assert!(asked.get() >= 3, "the storage loop checked the move again");
        assert_eq!(
            (carry.cookies, carry.storage),
            (1, 0),
            "the cookies already in Chromium stay on the receipt; the storage stops"
        );
    }

    fn two_origins_of_one_site() -> BTreeMap<String, StorageChange> {
        let mut storage = BTreeMap::new();
        for origin in ["https://app.example.com", "https://login.example.com"] {
            storage.insert(
                origin.to_owned(),
                StorageChange {
                    set: vec![("k".into(), "v".into())],
                    remove: Vec::new(),
                },
            );
        }
        storage
    }

    fn storage_writes(mock: &ardia_engine::MockBrowserEngine) -> usize {
        mock.calls()
            .iter()
            .filter(|call| {
                matches!(call, ardia_engine::mock::MockCall::Service { name, .. } if name == "ac_local_storage_write")
            })
            .count()
    }

    #[test]
    fn clearing_a_site_turns_away_a_carry_planned_before_it() {
        let (app, mock, profile, page) = carry_app("site-clear-fence");
        chromium_accepts(&mock, &[]);
        remember_domain("app.example.com", "example.com");
        remember_domain("example.com", "example.com");
        with_ledger(None, |ledger| {
            let p = ledger.entry(profile.clone()).or_default();
            p.cookies
                .insert("sid\u{1}.example.com\u{1}/".into(), "f|1".into());
            p.cookies
                .insert("other\u{1}.other.net\u{1}/".into(), "f|2".into());
            p.storage.insert(
                "https://app.example.com".into(),
                [("k".into(), "v".into())].into(),
            );
            p.storage.insert(
                "https://other.net".into(),
                [("k".into(), "v".into())].into(),
            );
        });
        mock.set_service_handler("ac_local_storage_write", |_, _| Ok(json!({ "written": 1 })));
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 0, "storage": true }))
        });
        let carry = write_plan_with(
            &app,
            &profile,
            page,
            "example.com",
            Vec::new(),
            Vec::new(),
            None,
            two_origins_of_one_site(),
            None,
        );
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock.clone();
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let mut clear = app.clear_one_site(
            engine,
            dir,
            profile.clone(),
            "https://app.example.com".into(),
        );
        let carried = futures::executor::block_on(carry);
        assert_eq!(
            (storage_writes(&mock), carried.storage),
            (0, 0),
            "neither origin of the cleared site is written once the clear has begun"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        outcome.expect("the clear succeeds");
        assert!(
            write_allowed(&profile, clear_epoch(&profile)),
            "carries planned after the clear write again"
        );
        with_ledger(None, |ledger| {
            let p = &ledger[&profile];
            assert!(!p.cookies.contains_key("sid\u{1}.example.com\u{1}/"));
            assert!(p.cookies.contains_key("other\u{1}.other.net\u{1}/"));
            assert!(!p.storage.contains_key("https://app.example.com"));
            assert!(p.storage.contains_key("https://other.net"));
        });
    }

    #[test]
    fn dropping_a_submitted_site_clear_keeps_its_fence_until_the_engine_finishes() {
        let (app, mock, profile, _page) = carry_app("site-clear-drop");
        remember_domain("example.com", "example.com");
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 1, "storage": true }))
        });
        mock.gate().hold(|kind| {
            matches!(
                kind,
                ardia_engine::mock_gate::HeldKind::Service { name, .. }
                    if name == "ac_site_data_clear"
            )
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock.clone();
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let before = clear_epoch(&profile);
        let clear = app.clear_one_site(engine, dir, profile.clone(), "https://example.com".into());
        let deadline = Instant::now() + Duration::from_secs(5);
        while mock.gate().held().is_empty() {
            assert!(Instant::now() < deadline, "ac_site_data_clear never ran");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(clear);
        app.pump();
        app.poll_parked();
        assert!(
            !write_allowed(&profile, clear_epoch(&profile)),
            "dropping the caller receiver does not release the fence while deletion is still running"
        );
        mock.gate().stop_holding();
        mock.gate().release_all();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !write_allowed(&profile, clear_epoch(&profile)) {
            assert!(Instant::now() < deadline, "the fence never released");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(clear_epoch(&profile) > before);
    }

    #[test]
    fn stopped_by_clear_from_cookie_import_is_counted() {
        let _started = crate::telemetry::test_client::start_isolated(true);
        let (app, mock, profile, _page) = carry_app("cookie-import-stopped");
        mock.set_service_handler("ac_cookies_import", |_, _| {
            Ok(json!({ "imported": 0, "replaced": 0, "sameSiteKept": 0, "stoppedByClear": 2 }))
        });
        let take = || ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref());
        let _ = take();
        let carried = futures::executor::block_on(ardia_telemetry::counts::counting_in(
            ardia_telemetry::consent_now(),
            app.export_webkit_cookies(&profile, vec![cookie("a", "1"), cookie("b", "2")]),
        ));
        assert_eq!(carried, 0);
        let counts = take();
        assert_eq!(counts["site_data_writes_stopped_by_engine_clear"], 2);
    }

    #[test]
    fn clearing_a_private_suffix_leaves_sibling_tenants_alone() {
        let (app, mock, profile, _page) = carry_app("private-suffix-clear");
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 1, "storage": true, "domain": "github.io" }))
        });
        mock.set_service_handler("ac_registrable_domains", |_, args| {
            let hosts = args["hosts"].as_array().cloned().unwrap_or_default();
            let domains: Vec<Value> = hosts
                .into_iter()
                .map(|host| {
                    let name = host.as_str().unwrap_or_default();
                    if name == "alice.github.io" || name.ends_with(".alice.github.io") {
                        json!("alice.github.io")
                    } else {
                        json!(name)
                    }
                })
                .collect();
            Ok(json!({ "domains": domains }))
        });
        with_ledger(None, |ledger| {
            let p = ledger.entry(profile.clone()).or_default();
            p.cookies
                .insert("root\u{1}.github.io\u{1}/".into(), "f|1".into());
            p.cookies
                .insert("tenant\u{1}.alice.github.io\u{1}/".into(), "f|2".into());
            p.storage.insert(
                "https://github.io".into(),
                [("k".into(), "v".into())].into(),
            );
            p.storage.insert(
                "https://alice.github.io".into(),
                [("k".into(), "v".into())].into(),
            );
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let mut clear =
            app.clear_one_site(engine, dir, profile.clone(), "https://github.io".into());
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        let value = outcome.expect("the clear succeeds");
        assert_eq!(value["storage"], json!(true));
        with_ledger(None, |ledger| {
            let p = &ledger[&profile];
            assert!(!p.cookies.contains_key("root\u{1}.github.io\u{1}/"));
            assert!(p.cookies.contains_key("tenant\u{1}.alice.github.io\u{1}/"));
            assert!(!p.storage.contains_key("https://github.io"));
            assert!(p.storage.contains_key("https://alice.github.io"));
        });
    }

    #[test]
    fn clearing_an_uncached_subdomain_uses_engine_domain_for_ledger() {
        let (app, mock, profile, _page) = carry_app("uncached-engine-domain-clear");
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 1, "storage": true, "domain": "uncached-engine.test" }))
        });
        mock.set_service_handler("ac_registrable_domains", |_, _| {
            Err(ardia_engine::EngineError::failed("lookup failed"))
        });
        with_ledger(None, |ledger| {
            let p = ledger.entry(profile.clone()).or_default();
            p.cookies
                .insert("sid\u{1}.uncached-engine.test\u{1}/".into(), "f|1".into());
            p.storage.insert(
                "https://uncached-engine.test".into(),
                [("k".into(), "v".into())].into(),
            );
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let mut clear = app.clear_one_site(
            engine,
            dir,
            profile.clone(),
            "https://sub.uncached-engine.test".into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        let value = outcome.expect("the clear succeeds");
        assert_eq!(value["storage"], json!(true));
        assert!(value.get("domain").is_none());
        with_ledger(None, |ledger| {
            let p = &ledger[&profile];
            assert!(
                !p.cookies
                    .contains_key("sid\u{1}.uncached-engine.test\u{1}/")
            );
            assert!(!p.storage.contains_key("https://uncached-engine.test"));
        });
    }

    #[test]
    fn clearing_an_uncached_subdomain_reports_failure_when_domain_unresolved() {
        let (app, mock, profile, _page) = carry_app("uncached-unresolved-clear");
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 1, "storage": true }))
        });
        mock.set_service_handler("ac_registrable_domains", |_, _| {
            Err(ardia_engine::EngineError::failed("lookup failed"))
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let mut clear = app.clear_one_site(
            engine,
            dir,
            profile,
            "https://sub.unresolved-clear.test".into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        let value = outcome.expect("the clear answers");
        assert_eq!(value["storage"], json!(false));
    }

    #[test]
    fn clearing_a_site_preserves_chromium_storage_failure() {
        let (app, mock, profile, _page) = carry_app("chromium-storage-false");
        mock.set_service_handler("ac_site_data_clear", |_, _| {
            Ok(json!({ "cookies": 0, "storage": false, "domain": "failed-clear.test" }))
        });
        with_ledger(None, |ledger| {
            let p = ledger.entry(profile.clone()).or_default();
            p.cookies
                .insert("sid\u{1}.failed-clear.test\u{1}/".into(), "f|1".into());
            p.storage.insert(
                "https://failed-clear.test".into(),
                [("k".into(), "v".into())].into(),
            );
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let mut clear = app.clear_one_site(
            engine,
            dir,
            profile.clone(),
            "https://failed-clear.test".into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        let value = outcome.expect("the clear answers");
        assert_eq!(value["storage"], json!(false));
        with_ledger(None, |ledger| {
            let p = &ledger[&profile];
            assert!(
                !p.cookies.contains_key("sid\u{1}.failed-clear.test\u{1}/"),
                "cookie baseline is cleared when cookies succeeded"
            );
            assert!(
                p.storage.contains_key("https://failed-clear.test"),
                "storage baseline must stay intact when Chromium reported storage: false"
            );
        });
    }

    #[test]
    fn clearing_a_private_tab_routes_off_the_record() {
        let (app, mock, profile, _page) = carry_app("private-clear-otr");
        let saw_otr = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&saw_otr);
        mock.set_service_handler("ac_site_data_clear", move |_, args| {
            flag.store(
                args.get("offTheRecord").and_then(Value::as_bool) == Some(true),
                std::sync::atomic::Ordering::SeqCst,
            );
            Ok(json!({ "cookies": 1, "storage": true, "domain": "private-clear.test" }))
        });
        with_ledger(None, |ledger| {
            let p = ledger.entry(profile.clone()).or_default();
            p.cookies
                .insert("regular\u{1}.private-clear.test\u{1}/".into(), "f|1".into());
        });
        let engine: Arc<dyn ardia_engine::BrowserEngine> = mock;
        let dir = app.profile_dir_of(&profile).expect("the profile's folder");
        let private_profile = format!("incognito@{profile}");
        let mut clear = app.clear_one_site(
            engine,
            dir,
            private_profile,
            "https://private-clear.test".into(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let outcome = loop {
            if let Some(answer) = (&mut clear).now_or_never() {
                break answer.expect("the clear answers");
            }
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        };
        let value = outcome.expect("the clear succeeds");
        assert_eq!(value["storage"], json!(true));
        assert!(
            saw_otr.load(std::sync::atomic::Ordering::SeqCst),
            "private site clear must send offTheRecord: true to Chromium"
        );
        with_ledger(None, |ledger| {
            assert!(
                ledger[&profile]
                    .cookies
                    .contains_key("regular\u{1}.private-clear.test\u{1}/"),
                "clearing a private tab must not remove regular-profile ledger data"
            );
        });
    }

    #[test]
    fn a_write_the_engine_stopped_for_a_clear_ends_the_carry() {
        let (app, mock, profile, page) = carry_app("engine-stopped-write");
        chromium_accepts(&mock, &[]);
        mock.set_service_handler("ac_local_storage_write", |_, _| {
            Ok(json!({ "written": 0, "stoppedByClear": true }))
        });
        let carried = futures::executor::block_on(write_plan_with(
            &app,
            &profile,
            page,
            "example.com",
            Vec::new(),
            Vec::new(),
            None,
            two_origins_of_one_site(),
            None,
        ));
        assert_eq!(
            (storage_writes(&mock), carried.storage),
            (1, 0),
            "the second origin isn't written after the engine said a clear stopped the first"
        );
    }

    #[test]
    fn a_carry_that_writes_records_its_commit() {
        let (app, mock, profile, page) = carry_app("lane-records");
        chromium_accepts(&mock, &[]);
        let before = commit_count(&profile);
        futures::executor::block_on(write_plan(
            &app,
            &profile,
            page,
            "records.test",
            vec![signed_in("recorded", "1", None, true)],
            Vec::new(),
            None,
        ));
        assert!(commit_count(&profile) > before);
        assert!(committed_since(
            &profile,
            before,
            &["records.test".into()],
            &[]
        ));
    }

    #[test]
    fn a_carry_that_joins_another_gets_its_receipt() {
        let key = "p|joined.example|Webkit".to_owned();
        let (finish, finished) = futures::channel::oneshot::channel::<()>();
        let wanted: StillWanted = Rc::new(|| true);
        let running = claimed_carry(key.clone(), None, Some(wanted), move |_, _| async move {
            let _ = finished.await;
            SiteDataCarry {
                cookies: 5,
                ..SiteDataCarry::default()
            }
        });
        let mut joined = claimed_carry(key, None, None, |_, _| async { SiteDataCarry::default() });
        assert!((&mut joined).now_or_never().is_none());
        let _ = finish.send(());
        assert_eq!(futures::executor::block_on(running).cookies, 5);
        assert_eq!(
            futures::executor::block_on(joined).cookies,
            5,
            "the joiner reports what the carry it joined did"
        );
    }

    #[test]
    fn a_ledger_save_failure_counts_under_the_consent_it_was_asked_under() {
        let _started = crate::telemetry::test_client::start(true);
        crate::webkit::telemetry::set_allowed(true);
        let unwritable = std::env::temp_dir()
            .join(format!("ardia-no-such-dir-{}", std::process::id()))
            .join("missing")
            .join(DOC);
        let take = || crate::webkit::telemetry::take_for(ardia_telemetry::consent_now().as_ref());
        let failures = |counts: serde_json::Map<String, Value>| {
            counts["site_data_failures"].as_u64().unwrap_or(0)
        };
        let _ = take();
        write_ledger_file(&unwritable, "{}", None);
        let before_opt_in = failures(take());
        write_ledger_file(&unwritable, "{}", ardia_telemetry::consent_now());
        let after_opt_in = failures(take());
        crate::webkit::telemetry::set_allowed(false);
        assert_eq!(
            before_opt_in, 0,
            "a save asked for while sharing was off counts nothing once it's on"
        );
        assert_eq!(
            after_opt_in, 1,
            "a save asked for while sharing is on counts"
        );
    }

    #[test]
    fn a_clear_saves_its_ledger_under_the_consent_it_began_under() {
        let started = crate::telemetry::test_client::start(true);
        let sharing = |on: bool| {
            started
                .client
                .set_sharing(on, ardia_telemetry::SharingSource::Settings, None);
            let deadline = Instant::now() + Duration::from_secs(3);
            while ardia_telemetry::consent_now().is_some() != on {
                assert!(Instant::now() < deadline, "sharing never changed");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let (app, _mock, profile, _page) = carry_app("clear-consent");
        let profile_id = app
            .store()
            .snapshot()
            .profiles
            .values()
            .find(|p| p.engine_profile() == profile)
            .map(|p| p.id.clone())
            .expect("the tab's profile");
        let writing = claim_write(&profile, clear_epoch(&profile)).expect("a write starts");
        sharing(false);
        let mut cleared = app.clear_browsing_data_for(
            profile_id,
            ardia_ui::host::ClearBrowsingData {
                history: false,
                site_data: true,
                since: None,
                started_at: 0,
            },
        );
        app.pump();
        app.poll_parked();
        sharing(true);
        SAVES_ASKED.with(|asked| asked.borrow_mut().clear());
        drop(writing);
        let deadline = Instant::now() + Duration::from_secs(5);
        while (&mut cleared).now_or_never().is_none() {
            assert!(Instant::now() < deadline, "the clear never finished");
            app.pump();
            app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        let asked = SAVES_ASKED.with(|asked| asked.borrow().clone());
        assert!(!asked.is_empty(), "the clear saved its ledger");
        assert!(
            asked.iter().all(Option::is_none),
            "the save was asked for under the clear's own consent, from before sharing turned on"
        );
    }

    #[test]
    fn a_carry_dropped_at_its_deadline_frees_its_key() {
        let key = "p|dropped.example|Webkit".to_owned();
        let carry = claimed_carry(key.clone(), None, None, |_, _| futures::future::pending());
        assert!(carry_under_way(&key));
        drop(carry);
        assert!(!carry_under_way(&key));
        let again = claimed_carry(key.clone(), None, None, |_, _| async {
            SiteDataCarry::default()
        });
        assert!(carry_under_way(&key));
        assert!(futures::executor::block_on(again) == SiteDataCarry::default());
        assert!(!carry_under_way(&key));
    }

    #[test]
    fn a_carry_cut_off_at_its_deadline_keeps_its_key_while_its_writer_runs() {
        let key = "p|writing.example|Chromium".to_owned();
        let writer: Rc<std::cell::RefCell<Option<Rc<CarryClaim>>>> = Rc::default();
        let held = Rc::clone(&writer);
        let carry = claimed_carry(key.clone(), None, None, move |carrying, _| {
            held.replace(Some(carrying));
            futures::future::pending()
        });
        drop(carry);
        assert!(
            carry_under_way(&key),
            "the writer still runs, so another carry of the same site waits for it"
        );
        writer.replace(None);
        assert!(!carry_under_way(&key));
    }

    #[test]
    fn a_fresh_carry_never_joins_one_whose_caller_has_gone_stale() {
        let key = "p|stale.example|Webkit".to_owned();
        let stale: StillWanted = Rc::new(|| false);
        let running = claimed_carry(key.clone(), None, Some(stale), |_, _| {
            futures::future::pending()
        });
        let fresh: StillWanted = Rc::new(|| true);
        let joined = claimed_carry(key.clone(), None, Some(fresh.clone()), |_, _| async {
            SiteDataCarry {
                cookies: 7,
                ..SiteDataCarry::default()
            }
        });
        assert_eq!(
            futures::executor::block_on(joined).cookies,
            7,
            "the live caller runs its own carry"
        );
        assert!(
            !carry_under_way(&key),
            "the newer carry's key is freed when it ends"
        );
        drop(running);
        let wanted = claimed_carry(key.clone(), None, Some(fresh), |_, _| {
            futures::future::pending()
        });
        assert_eq!(running_carry_wanted(&key), Some(true));
        let waits = claimed_carry(key.clone(), None, None, |_, _| async {
            SiteDataCarry {
                cookies: 9,
                ..SiteDataCarry::default()
            }
        });
        assert!(
            waits.now_or_never().is_none(),
            "a carry still wanted is joined, not run twice"
        );
        drop(wanted);
        assert!(!carry_under_way(&key));
    }

    fn cookie(name: &str, value: &str) -> PageCookie {
        PageCookie {
            name: name.into(),
            value: value.into(),
            domain: ".a.com".into(),
            path: "/".into(),
            session: true,
            ..PageCookie::default()
        }
    }

    #[test]
    fn fingerprints_match_the_old_hash() {
        assert_eq!(fingerprint_of(""), "1efc4f.ztntfp.0");
        assert_eq!(fingerprint_of("abc"), "gr5f8k.7aigaz.3");
        assert_eq!(fingerprint_of("h\u{e9}llo\u{1f600}"), "sgty4o.1w0v1v6.7");
        assert_ne!(fingerprint_of("abc"), fingerprint_of("abd"));
        let c = cookie("sid", "1");
        assert_eq!(cookie_key(&c), "sid\u{1}.a.com\u{1}/");
        assert!(cookie_fingerprint(&c).ends_with("|s"));
    }

    #[test]
    fn three_way_merge_follows_the_old_rules() {
        let a = cookie("a", "1");
        let b = cookie("b", "2");
        let source: BTreeMap<String, PageCookie> =
            [(cookie_key(&a), a.clone()), (cookie_key(&b), b.clone())].into();
        let dest: BTreeMap<String, PageCookie> = [(cookie_key(&b), b.clone())].into();
        let merged = merge_into(
            &source,
            &dest,
            &Base::new(),
            cookie_fingerprint,
            |_, _| true,
            |_| true,
            |_| true,
        );
        assert_eq!(merged.put.len(), 1);
        assert_eq!(merged.put[0].1.name, "a");
        assert_eq!(merged.base.len(), 2);
        let base: Base = [(cookie_key(&a), cookie_fingerprint(&a))].into();
        let gone = merge_into(
            &dest,
            &source,
            &base,
            cookie_fingerprint,
            |_, _| true,
            |_| false,
            |_| true,
        );
        assert_eq!(gone.held, 1);
        assert!(gone.drop.is_empty());
        let gone = merge_into(
            &dest,
            &source,
            &base,
            cookie_fingerprint,
            |_, _| true,
            |_| true,
            |_| true,
        );
        assert_eq!(gone.drop.len(), 1);
        let changed = cookie("a", "9");
        let mine: BTreeMap<String, PageCookie> = [(cookie_key(&changed), changed)].into();
        let theirs: BTreeMap<String, PageCookie> = [(cookie_key(&a), cookie("a", "7"))].into();
        let conflict = merge_into(
            &mine,
            &theirs,
            &base,
            cookie_fingerprint,
            |_, _| false,
            |_| true,
            |_| true,
        );
        assert_eq!(conflict.conflicts, 1);
        assert!(conflict.put.is_empty());
    }

    #[test]
    fn a_webkit_purge_of_a_closed_sign_in_hop_cannot_delete_its_chromium_cookie() {
        let mut account = cookie("__Secure-3PSIDTS", "signed-in");
        account.domain = ".google.com".into();
        let app = cookie("app-session", "signed-in");
        let cookies = [account.clone(), app.clone()];
        let base = cookies
            .iter()
            .map(|cookie| (cookie_key(cookie), cookie_fingerprint(cookie)))
            .collect();

        let is_open_in_webkit = |key: &str| cookie_reaches_host(domain_of_key(key), "auth.a.com");
        let gone = merge_site_cookies(
            &[],
            &cookies,
            &base,
            1.0,
            true,
            PageEngine::Chromium,
            is_open_in_webkit,
        );

        let app_key = cookie_key(&app);
        assert_eq!(gone.drop, vec![(app_key.clone(), app)]);
        assert!(!gone.base.contains_key(&app_key));
        assert_eq!(
            gone.base[&cookie_key(&account)],
            cookie_fingerprint(&account)
        );
        assert_eq!(gone.held, 1);
    }

    #[test]
    fn a_sibling_webkit_host_cannot_delete_a_host_only_cookie() {
        assert!(cookie_reaches_host(".google.com", "mail.google.com"));
        assert!(cookie_reaches_host(
            "accounts.google.com",
            "accounts.google.com"
        ));
        assert!(!cookie_reaches_host(
            "accounts.google.com",
            "mail.google.com"
        ));
        assert!(!cookie_reaches_host(".google.com", "notgoogle.com"));
        assert!(!cookie_reaches_host(".google.com", "google.com.example"));
    }

    #[test]
    fn a_first_copy_into_webkit_does_not_count_as_a_repaired_deletion() {
        let first = cookie("account", "new");
        let merged = merge_site_cookies(
            std::slice::from_ref(&first),
            &[],
            &Base::new(),
            1.0,
            false,
            PageEngine::Webkit,
            |_| false,
        );
        assert_eq!(merged.put, vec![(cookie_key(&first), first)]);
        assert_eq!(merged.held, 0);
        assert_eq!(merged.conflicts, 0);
    }

    #[test]
    fn a_carry_into_inactive_webkit_restores_a_purged_cookie_from_chromium() {
        let kept = cookie("account", "seed");
        let refreshed = cookie("account", "refreshed");
        let key = cookie_key(&kept);
        let base = Base::from([(key.clone(), cookie_fingerprint(&kept))]);
        for latest in [kept, refreshed] {
            let chromium = std::slice::from_ref(&latest);
            let restore =
                merge_site_cookies(chromium, &[], &base, 1.0, false, PageEngine::Webkit, |_| {
                    false
                });
            assert_eq!(restore.put, vec![(key.clone(), latest)]);
            assert_eq!(restore.held, 1);
        }
    }

    #[test]
    fn a_more_recent_visit_cannot_roll_back_a_cookie_both_engines_rotated() {
        let original = cookie("__Secure-3PSIDTS", "shared");
        let chromium = cookie("__Secure-3PSIDTS", "fresh-in-chromium");
        let webkit = cookie("__Secure-3PSIDTS", "older-in-webkit");
        let key = cookie_key(&original);
        let base = Base::from([(key, cookie_fingerprint(&original))]);
        let cases = [&base, &Base::new()];
        for base in cases {
            for (source, dest, to) in [
                (&webkit, &chromium, PageEngine::Chromium),
                (&chromium, &webkit, PageEngine::Webkit),
            ] {
                let merged = merge_site_cookies(
                    std::slice::from_ref(source),
                    std::slice::from_ref(dest),
                    base,
                    1.0,
                    true,
                    to,
                    |_| false,
                );
                assert!(merged.put.is_empty());
                assert!(merged.drop.is_empty());
                assert_eq!(merged.base, *base);
                assert_eq!(merged.conflicts, 1);
            }
        }
    }

    #[test]
    fn a_cookie_only_one_engine_rotated_still_carries() {
        let original = cookie("LOGIN_INFO", "shared");
        let refreshed = cookie("LOGIN_INFO", "refreshed");
        let key = cookie_key(&original);
        let base = Base::from([(key.clone(), cookie_fingerprint(&original))]);
        let merged = merge_site_cookies(
            std::slice::from_ref(&refreshed),
            &[original],
            &base,
            1.0,
            false,
            PageEngine::Chromium,
            |_| false,
        );
        assert_eq!(merged.put, vec![(key.clone(), refreshed.clone())]);
        assert_eq!(merged.base[&key], cookie_fingerprint(&refreshed));
        assert_eq!(merged.conflicts, 0);
    }

    #[test]
    fn the_ledger_tracks_sites_and_round_trips() {
        let mut ledger = Ledger::new();
        assert!(touch(
            &mut ledger,
            "",
            "a.com",
            PageEngine::Chromium,
            10_000.0,
            Some("https://a.com")
        ));
        assert!(!touch(
            &mut ledger,
            "",
            "a.com",
            PageEngine::Chromium,
            11_000.0,
            None
        ));
        assert!(add_hop(&mut ledger, "", "a.com", "login.b.com"));
        let entry = ledger[""].sites["a.com"].clone();
        assert!(needs_carry(Some(&entry), PageEngine::Webkit, false));
        site_entry(&mut ledger, "", "a.com")
            .carried
            .set(PageEngine::Webkit, 20_000.0);
        let entry = ledger[""].sites["a.com"].clone();
        assert!(!needs_carry(Some(&entry), PageEngine::Webkit, false));
        assert!(needs_carry(Some(&entry), PageEngine::Webkit, true));
        ledger
            .get_mut("")
            .unwrap()
            .cookies
            .insert("x\u{1}a.com\u{1}/".into(), "f|s".into());
        let back = read_ledger(&ledger_json(&ledger));
        assert_eq!(back[""].sites["a.com"].hops, vec!["login.b.com"]);
        assert!(back[""].cookies.is_empty());
        assert!(source_is_newer(
            Some(&entry),
            PageEngine::Webkit,
            false,
            false
        ));
        assert!(!source_is_newer(
            Some(&entry),
            PageEngine::Chromium,
            false,
            false
        ));
    }

    #[test]
    fn cookies_convert_for_chromium() {
        let mut c = cookie("sid", "v");
        c.domain = "a.com".into();
        c.secure = true;
        c.same_site = Some("None".into());
        let wire = chromium_cookie(&c);
        assert_eq!(wire["url"], "https://a.com/");
        assert_eq!(wire["sameSite"], "None");
        c.secure = false;
        assert!(chromium_cookie(&c).get("sameSite").is_none());
        let read = cookie_from_devtools(&json!({ "name": "n", "value": "v", "domain": ".x.com", "path": "/", "expires": -1, "session": true })).unwrap();
        assert!(read.session);
        assert!(covered_by(".x.com", &["x.com".into()]));
        assert!(!covered_by("evilx.com", &["x.com".into()]));
    }
}
