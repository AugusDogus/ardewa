use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use ardia_state::ntp_extras::{self, NtpExtras, NtpExtrasChange};
use ardia_state::persistence::DataDir;
use ardia_state::store::now_ms;
use ardia_state::{ProfileId, ntp_extras::TelemetryChoice};
use parking_lot::Mutex;
use serde_json::{Value, json};

use ardia_telemetry::{AskPlacement, SharingSource};

use crate::coordinator::AppCoordinator;

const SESSION_DOC: &str = "session.json";
const BLOCKED_STATUS: [u64; 2] = [403, 429];
const MAX_SUGGEST_URL: usize = 2048;

struct Store {
    dir: PathBuf,
    extras: Mutex<NtpExtras>,
}

static STORE: OnceLock<Store> = OnceLock::new();
static NEXT_SUGGEST: AtomicU64 = AtomicU64::new(1);

fn store(dir: &Path) -> &'static Store {
    STORE.get_or_init(|| {
        let has_session = dir.join(SESSION_DOC).exists();
        let version = crate::cli::current_app_version();
        Store {
            dir: dir.to_path_buf(),
            extras: Mutex::new(ntp_extras::load_ntp_extras(
                &DataDir::new(dir),
                &version,
                has_session,
                now_ms(),
            )),
        }
    })
}

pub fn inspect_for_launch_with_version(
    dir: &Path,
    version: &str,
    has_saved_session: bool,
) -> ntp_extras::InspectedNtpExtras {
    ntp_extras::inspect_ntp_extras(&DataDir::new(dir), version, has_saved_session, now_ms())
}

pub fn load_for_launch(dir: &Path, has_saved_session: bool) -> ntp_extras::InspectedNtpExtras {
    let inspected =
        inspect_for_launch_with_version(dir, &crate::cli::current_app_version(), has_saved_session);
    let _ = STORE.set(Store {
        dir: dir.to_path_buf(),
        extras: Mutex::new(inspected.extras),
    });
    inspected
}

pub fn extras(dir: &Path) -> NtpExtras {
    *store(dir).extras.lock()
}

pub fn change(dir: &Path, change: NtpExtrasChange) {
    let shown = store(dir);
    shown.extras.lock().apply(change);
    let handled = match change {
        NtpExtrasChange::TelemetryShare => {
            crate::telemetry::set_sharing(&shown.dir, true, SharingSource::Ask, None)
        }
        NtpExtrasChange::TelemetryNotNow => {
            crate::telemetry::set_sharing(&shown.dir, false, SharingSource::Ask, None)
        }
        NtpExtrasChange::TelemetryAskDismissed => crate::telemetry::dismiss_ask(&shown.dir),
        _ => false,
    };
    if handled {
        return;
    }
    let folder = shown.dir.clone();
    let version = crate::cli::current_app_version();
    std::thread::spawn(move || {
        ntp_extras::persist_change(&DataDir::new(&folder), change, now_ms(), &version, || {
            uuid::Uuid::new_v4().to_string()
        });
    });
}

pub fn sharing(dir: &Path) -> bool {
    extras(dir).telemetry.sharing
}

pub fn set_sharing(dir: &Path, on: bool, source: SharingSource, placement: Option<AskPlacement>) {
    let shown = store(dir);
    {
        let mut extras = shown.extras.lock();
        extras.telemetry = TelemetryChoice {
            sharing: on,
            decided: true,
            ask_done: true,
        };
    }
    if crate::telemetry::set_sharing(&shown.dir, on, source, placement) {
        return;
    }
    let folder = shown.dir.clone();
    let version = crate::cli::current_app_version();
    std::thread::spawn(move || {
        ntp_extras::set_sharing(&DataDir::new(&folder), on, now_ms(), &version, || {
            uuid::Uuid::new_v4().to_string()
        });
    });
}

pub fn suggestion_body(reply: &Value) -> Option<String> {
    let status = reply.get("status").and_then(Value::as_u64)?;
    if reply.get("stopped").and_then(Value::as_bool) == Some(true)
        || status != 200
        || BLOCKED_STATUS.contains(&status)
    {
        return None;
    }
    reply
        .get("body")
        .and_then(Value::as_str)
        .filter(|body| !body.is_empty())
        .map(str::to_owned)
}

pub fn suggest_url_allowed(url: &str) -> bool {
    url.len() <= MAX_SUGGEST_URL && (url.starts_with("https://") || url.starts_with("http://"))
}

impl AppCoordinator {
    pub fn fetch_search_suggestions(
        &self,
        profile: &ProfileId,
        url: String,
    ) -> futures::channel::oneshot::Receiver<Option<String>> {
        let (mut answer, reply) = futures::channel::oneshot::channel();
        if !suggest_url_allowed(&url) {
            let _ = answer.send(None);
            return reply;
        }
        let Some(engine) = self.engine() else {
            let _ = answer.send(None);
            return reply;
        };
        let Some(folder) = self.service_profile_dir(profile) else {
            let _ = self.resolve_profile(profile);
            let _ = answer.send(None);
            return reply;
        };
        let engine_profile = self.engine_profile(profile);
        let profile = profile.clone();
        let me = self.weak();
        let id = NEXT_SUGGEST.fetch_add(1, Ordering::Relaxed);
        let call = engine.call_service(
            "ac_search_suggest",
            &folder,
            &json!({ "url": url, "id": id }).to_string(),
        );
        let consent = crate::counted::token();
        self.spawn(async move {
            let finished = {
                let dropped = answer.cancellation();
                match futures::future::select(Box::pin(dropped), Box::pin(call)).await {
                    futures::future::Either::Left(_) => None,
                    futures::future::Either::Right((reply, _)) => Some(reply),
                }
            };
            let Some(reply) = finished else {
                drop(engine.call_service(
                    "ac_search_suggest_stop",
                    &folder,
                    &json!({ "id": id }).to_string(),
                ));
                ardia_telemetry::counts::add_for(consent.as_ref(), "search_suggest_stops", 1);
                return;
            };
            let reply = match reply {
                Ok(reply) => Some(reply),
                Err(problem) => {
                    if let (Some(me), Some(engine_profile)) = (me.upgrade(), engine_profile)
                        && (problem.is_gone()
                            || problem
                                .to_string()
                                .to_ascii_lowercase()
                                .contains("not loaded")
                            || !crate::reconcile::engine_profile_live(
                                engine.as_ref(),
                                engine_profile,
                            ))
                    {
                        me.recover_stale_engine_profile(engine_profile, &profile);
                        let _ = me.resolve_profile(&profile);
                    }
                    None
                }
            };
            if let Some(status) = reply
                .as_ref()
                .filter(|r| r.get("stopped").and_then(Value::as_bool) != Some(true))
                .and_then(|r| r.get("status").and_then(Value::as_u64))
            {
                crate::telemetry_events::note_search_suggest(
                    crate::telemetry_events::suggest_outcome(
                        status,
                        BLOCKED_STATUS.contains(&status),
                    ),
                    consent.as_ref(),
                );
            }
            let body = reply.as_ref().and_then(suggestion_body);
            let _ = answer.send(body);
        });
        reply
    }
}

pub fn start_dictation() {
    #[cfg(target_os = "macos")]
    {
        use objc2::runtime::AnyObject;
        use objc2::sel;

        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            static NSApp: *mut AnyObject;
        }

        if unsafe { libc::pthread_main_np() } == 0 {
            return;
        }
        let app = unsafe { NSApp };
        if app.is_null() {
            return;
        }
        let none: *mut AnyObject = std::ptr::null_mut();
        let _: bool = unsafe {
            objc2::msg_send![app, sendAction: sel!(startDictation:), to: none, from: none]
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ok_replies_with_a_body_become_suggestions() {
        assert_eq!(
            suggestion_body(&json!({ "status": 200, "body": "[\"a\",[\"ab\"]]" })).as_deref(),
            Some("[\"a\",[\"ab\"]]")
        );
        assert_eq!(
            suggestion_body(&json!({ "status": 429, "body": "x" })),
            None
        );
        assert_eq!(suggestion_body(&json!({ "status": 200, "body": "" })), None);
        assert_eq!(
            suggestion_body(&json!({ "status": 200, "body": "x", "stopped": true })),
            None
        );
        assert!(suggest_url_allowed("https://suggest.example/?q=a"));
        assert!(!suggest_url_allowed("file:///etc/passwd"));
    }

    #[test]
    fn launch_version_inspection_tracks_bundle_version_without_touching_global_store() {
        let dir = tempfile::tempdir().expect("dir");
        let data = DataDir::new(dir.path());
        assert!(ntp_extras::save_release_notes(
            &data,
            &ntp_extras::ReleaseNotesDoc {
                last_version: env!("CARGO_PKG_VERSION").to_owned(),
                pending: None,
                version_tracked: false,
            },
        ));
        let first = inspect_for_launch_with_version(dir.path(), "0.2.50-nightly.4", true);
        assert!(first.updated);
        assert!(first.needs_save);
        assert!(ntp_extras::save_release_notes(&data, &first.doc));
        assert_eq!(
            ntp_extras::load_release_notes(&data)
                .map(|doc| (doc.last_version, doc.version_tracked)),
            Some(("0.2.50-nightly.4".into(), true))
        );
        let same = inspect_for_launch_with_version(dir.path(), "0.2.50-nightly.4", true);
        assert!(!same.updated);
        let next = inspect_for_launch_with_version(dir.path(), "0.2.50-nightly.5", true);
        assert!(next.updated);
        assert!(ntp_extras::save_release_notes(&data, &next.doc));
        assert_eq!(
            ntp_extras::load_release_notes(&data).map(|doc| doc.last_version),
            Some("0.2.50-nightly.5".into())
        );
        assert!(
            STORE.get().is_none_or(|store| store.dir != dir.path()),
            "isolated test inspection never binds the process-wide store to a temporary folder"
        );
    }
}
