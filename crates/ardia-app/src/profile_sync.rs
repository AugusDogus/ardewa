use ardia_state::actions::ProfilePatch;
use ardia_state::sync::SyncDoc;
use ardia_state::{Action, ProfileId};
use serde_json::Value;

use crate::coordinator::AppCoordinator;
use crate::sync_engine::ui_bridge::{ChoiceAck, SyncChoice, choose_then};

const RETIRE: &str = "retire";
const TABS_RETIRE: &str = "tabsRetire";

pub fn mark_profile_synced(doc: &mut SyncDoc, profile: &ProfileId, on: bool) -> bool {
    let Some(link) = doc.profiles.get_mut(profile.as_str()) else {
        return false;
    };
    link.enabled = on;
    if on {
        link.extra.remove(RETIRE);
    } else {
        link.extra.insert(RETIRE.to_owned(), Value::Bool(true));
    }
    true
}

pub fn mark_open_tabs_synced(doc: &mut SyncDoc, profile: &ProfileId, on: bool) -> bool {
    let enabled = doc.enabled;
    let Some(link) = doc.profiles.get_mut(profile.as_str()) else {
        return false;
    };
    if on {
        link.extra.remove(TABS_RETIRE).is_some()
    } else if enabled {
        link.extra
            .insert(TABS_RETIRE.to_owned(), Value::Bool(true))
            .is_none()
    } else {
        false
    }
}

impl AppCoordinator {
    pub(crate) fn write_profile_synced(&self, profile: ProfileId, on: bool) {
        self.write_profile_synced_then(profile, on, None);
    }

    pub(crate) fn write_profile_synced_then(
        &self,
        profile: ProfileId,
        on: bool,
        ack: Option<ChoiceAck>,
    ) {
        choose_then(self, SyncChoice::Profile(profile, on), ack);
    }

    pub(crate) fn write_profile_tabs_synced(&self, profile: ProfileId, on: bool) {
        self.write_profile_tabs_synced_then(profile, on, None);
    }

    pub(crate) fn write_profile_tabs_synced_then(
        &self,
        profile: ProfileId,
        on: bool,
        ack: Option<ChoiceAck>,
    ) {
        keep_profile_tabs_pref(&self.store, &profile, on);
        choose_then(self, SyncChoice::OpenTabs(profile, on), ack);
    }
}

fn keep_profile_tabs_pref(store: &ardia_state::BrowserStore, profile: &ProfileId, on: bool) {
    let differs = store
        .snapshot()
        .profiles
        .get(profile)
        .is_some_and(|found| found.sync_tabs != on);
    if differs {
        let _ = store.dispatch(Action::UpdateProfile {
            profile: profile.clone(),
            patch: ProfilePatch {
                sync_tabs: Some(on),
                ..ProfilePatch::default()
            },
        });
    }
}

pub fn haptic_alignment() {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject};
        const ALIGNMENT: isize = 1;
        const NOW: usize = 1;
        let Some(class) = AnyClass::get(c"NSHapticFeedbackManager") else {
            return;
        };
        let performer: *mut AnyObject = unsafe { msg_send![class, defaultPerformer] };
        if performer.is_null() {
            return;
        }
        let _: () = unsafe {
            msg_send![performer, performFeedbackPattern: ALIGNMENT, performanceTime: NOW]
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> SyncDoc {
        serde_json::from_value(serde_json::json!({
            "enabled": true,
            "profiles": {"work": {"syncId": "s", "enabled": true}}
        }))
        .unwrap()
    }

    #[test]
    fn turning_a_profile_off_retires_it_like_the_old_engine() {
        let mut doc = doc();
        let work = ProfileId::new("work");
        assert!(mark_profile_synced(&mut doc, &work, false));
        let link = &doc.profiles["work"];
        assert!(!link.enabled);
        assert_eq!(link.extra.get(RETIRE), Some(&Value::Bool(true)));
        assert!(mark_profile_synced(&mut doc, &work, true));
        assert!(doc.profiles["work"].extra.get(RETIRE).is_none());
        assert!(!mark_profile_synced(
            &mut doc,
            &ProfileId::new("home"),
            true
        ));
    }

    #[test]
    fn an_open_tabs_choice_moves_the_profile_the_cycle_reads_and_answers_from_its_commit() {
        let _quiet = crate::telemetry::test_client::quiet_unless_counting();
        let _scope = crate::control_scope::ControlScope::isolated();
        let store = std::sync::Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                ardia_state::persistence::session::SessionData::fresh(
                    ardia_state::persistence::session::LoadOptions::default(),
                ),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("open-tabs-refused"),
        ));
        let engine: std::sync::Arc<dyn ardia_engine::BrowserEngine> =
            std::sync::Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(
            store.clone(),
            engine,
            crate::coordinator::CoordinatorConfig::default(),
        );
        let (profile, before) = {
            let state = store.snapshot();
            let (id, found) = state
                .profiles
                .iter()
                .find(|(id, _)| !id.is_incognito())
                .unwrap();
            (id.clone(), found.sync_tabs)
        };
        let (sent, answered) = std::sync::mpsc::channel();
        app.write_profile_tabs_synced_then(
            profile.clone(),
            !before,
            Some(ChoiceAck::new(move |landed| {
                let _ = sent.send(landed);
            })),
        );
        assert_eq!(
            store.snapshot().profiles[&profile].sync_tabs,
            !before,
            "the switch answers on the press"
        );
        assert_eq!(
            answered.try_recv(),
            Ok(false),
            "the socket hears that nothing saved the retirement marker"
        );
    }

    #[test]
    fn open_tabs_retire_only_while_sync_is_on() {
        let mut doc = doc();
        let work = ProfileId::new("work");
        assert!(mark_open_tabs_synced(&mut doc, &work, false));
        assert_eq!(
            doc.profiles["work"].extra.get(TABS_RETIRE),
            Some(&Value::Bool(true))
        );
        assert!(mark_open_tabs_synced(&mut doc, &work, true));
        assert!(doc.profiles["work"].extra.get(TABS_RETIRE).is_none());
        doc.enabled = false;
        assert!(!mark_open_tabs_synced(&mut doc, &work, false));
    }
}
