use std::collections::HashMap;

use ardia_engine::{ServiceEvent, Services};
use ardia_state::actions::Action;
use ardia_state::history::{HistoryEntry, MAX_ENTRIES, MAX_VISIT_TIMES};
use ardia_state::{BrowserState, ProfileId};
use serde_json::Value;

use crate::coordinator::AppCoordinator;

pub fn is_web_page_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("file:")
}

fn text(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub fn engine_entries(answer: &Value) -> Vec<HistoryEntry> {
    let Some(rows) = answer.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .take(MAX_ENTRIES)
        .filter_map(|row| {
            let url = text(row, "u");
            if url.is_empty() || !is_web_page_url(&url) {
                return None;
            }
            let mut visit_times: Vec<i64> = row
                .get("v")
                .and_then(Value::as_array)
                .map(|times| {
                    times
                        .iter()
                        .filter_map(Value::as_f64)
                        .filter(|at| at.is_finite() && *at > 0.0)
                        .map(|at| at as i64)
                        .collect()
                })
                .unwrap_or_default();
            if visit_times.len() > MAX_VISIT_TIMES {
                visit_times.drain(..visit_times.len() - MAX_VISIT_TIMES);
            }
            let visits = row
                .get("n")
                .and_then(Value::as_u64)
                .map_or(visit_times.len() as u32, |n| {
                    n.min(u64::from(u32::MAX)) as u32
                });
            Some(HistoryEntry {
                title: text(row, "t"),
                favicon: None,
                visits,
                last_visit: visit_times.last().copied().unwrap_or(0),
                visit_times,
                url,
            })
        })
        .collect()
}

fn merge_history_entry(existing: &mut HistoryEntry, incoming: HistoryEntry) {
    let mut visit_times = std::mem::take(&mut existing.visit_times);
    visit_times.extend(incoming.visit_times);
    visit_times.sort_unstable();
    visit_times.dedup();
    let over = visit_times.len().saturating_sub(MAX_VISIT_TIMES);
    visit_times.drain(..over);
    existing.visits = existing
        .visits
        .max(incoming.visits)
        .max(u32::try_from(visit_times.len()).unwrap_or(u32::MAX));
    existing.visit_times = visit_times;
    if incoming.last_visit > existing.last_visit {
        existing.url = incoming.url;
        existing.last_visit = incoming.last_visit;
        if !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if incoming.favicon.is_some() {
            existing.favicon = incoming.favicon;
        }
    } else {
        if existing.title.is_empty() && !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if existing.favicon.is_none() && incoming.favicon.is_some() {
            existing.favicon = incoming.favicon;
        }
    }
}

pub fn merged_history(engine: Vec<HistoryEntry>, kept: &[HistoryEntry]) -> Vec<HistoryEntry> {
    let mut by_page: HashMap<String, HistoryEntry> = HashMap::new();
    for entry in engine.into_iter().chain(kept.iter().cloned()) {
        let key = ardia_state::omnibox::suggest::page_key(&entry.url);
        match by_page.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut occupied) => {
                merge_history_entry(occupied.get_mut(), entry);
            }
            std::collections::hash_map::Entry::Vacant(vacant) => {
                vacant.insert(entry);
            }
        }
    }
    let mut list: Vec<HistoryEntry> = by_page.into_values().collect();
    list.sort_by_key(|entry| std::cmp::Reverse(entry.last_visit));
    list
}

pub(crate) fn event_profile_folder(event: &ServiceEvent) -> &str {
    let named = event
        .payload
        .get("profile")
        .and_then(Value::as_str)
        .or(event.profile.as_deref())
        .unwrap_or_default();
    let trimmed = named.trim_end_matches(['/', '\\']);
    let folder = trimmed
        .rsplit_once(['/', '\\'])
        .map_or(trimmed, |(_, folder)| folder);
    if folder.is_empty() { "Default" } else { folder }
}

fn owners_of(state: &BrowserState, event_folder: &str) -> Vec<ProfileId> {
    let canonical = crate::reconcile::chromium_profile_folder(event_folder);
    state
        .profile_order
        .iter()
        .filter(|profile| {
            !profile.is_incognito()
                && crate::reconcile::canonical_profile_folder(state, profile) == canonical
        })
        .cloned()
        .collect()
}

#[cfg(test)]
fn owner_of(state: &BrowserState, event_folder: &str) -> Option<ProfileId> {
    owners_of(state, event_folder).into_iter().next()
}

impl AppCoordinator {
    pub(crate) fn load_engine_history(&self) {
        let state = self.store.snapshot();
        for profile in state.profile_order.iter() {
            if profile.is_incognito() || self.engine_profile(profile).is_none() {
                continue;
            }
            let started = self.bridge.lock().history_loaded.insert(profile.clone());
            if !started {
                continue;
            }
            let (Some(engine), Some(profile_dir)) =
                (self.engine(), self.service_profile_dir(profile))
            else {
                self.bridge.lock().history_loaded.remove(profile);
                continue;
            };
            let expected_folder = crate::reconcile::canonical_profile_folder(&state, profile);
            let expected_gen = self.bridge.lock().profile_generation(profile);
            let watch = Services::new(engine.as_ref(), &profile_dir)
                .history()
                .watch();
            let query = Services::new(engine.as_ref(), &profile_dir)
                .history()
                .query(MAX_ENTRIES as u32, MAX_VISIT_TIMES as u32);
            let me = self.weak();
            let profile = profile.clone();
            self.spawn(async move {
                let _ = watch.await;
                let answer = query.await;
                let Some(me) = me.upgrade() else {
                    return;
                };
                let current_state = me.store.snapshot();
                if !current_state.profiles.contains_key(&profile)
                    || crate::reconcile::canonical_profile_folder(&current_state, &profile)
                        != expected_folder
                    || me.bridge.lock().profile_generation(&profile) != expected_gen
                {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        let engine = engine_entries(&answer);
                        let kept: Vec<HistoryEntry> = current_state
                            .history_of(&profile)
                            .map(|history| history.entries().cloned().collect())
                            .unwrap_or_default();
                        me.dispatch_quietly(Action::ReplaceHistory {
                            entries: merged_history(engine, &kept),
                            profile,
                        });
                    }
                    Err(problem) => {
                        log::warn!("{profile}'s history couldn't be read: {problem}");
                    }
                }
            });
        }
    }

    pub(crate) fn engine_history_changed(&self, event: &ServiceEvent) {
        let state = self.store.snapshot();
        let event_folder = event_profile_folder(event);
        let owners = owners_of(&state, event_folder);
        if owners.is_empty() {
            return;
        }
        let Some(changes) = event.payload.get("changes").and_then(Value::as_array) else {
            return;
        };
        let mut distinct_owners: Vec<ProfileId> = Vec::new();
        let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        for profile in &owners {
            if seen_keys.insert(state.engine_profile(profile)) {
                distinct_owners.push(profile.clone());
            }
        }
        for change in changes {
            if change.get("kind").and_then(Value::as_str) != Some("deleted") {
                continue;
            }
            if change.get("all").and_then(Value::as_bool) == Some(true) {
                let mut bridge = self.bridge.lock();
                for profile in &owners {
                    bridge.history_loaded.remove(profile);
                }
                continue;
            }
            let urls: Vec<String> = change
                .get("urls")
                .and_then(Value::as_array)
                .map(|urls| {
                    urls.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if !urls.is_empty() {
                for profile in &distinct_owners {
                    self.dispatch_quietly(Action::RemoveHistoryPages {
                        profile: profile.clone(),
                        urls: urls.clone(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_engine_event_names_its_profile_by_folder_and_finds_its_owner() {
        let state = BrowserState::from_session(
            ardia_state::persistence::session::SessionData::fresh(
                ardia_state::persistence::session::LoadOptions::default(),
            ),
            1_795_000_000_000,
        );
        let default = state.profile_order[0].clone();
        let folder = "/Users/me/Library/Application Support/com.ardia.browser/Chromium/Default";
        let event = ServiceEvent {
            topic: "history.changed".into(),
            profile: Some(folder.into()),
            off_the_record: false,
            payload: json!({ "profile": folder, "changes": [] }),
        };
        assert_eq!(event_profile_folder(&event), "Default");
        assert_eq!(
            owner_of(&state, event_profile_folder(&event)),
            Some(default)
        );
        let prefixed_default = ServiceEvent {
            topic: "history.changed".into(),
            profile: Some("/data/Chromium/Profile Default".into()),
            off_the_record: false,
            payload: json!({ "profile": "/data/Chromium/Profile Default", "changes": [] }),
        };
        assert_eq!(event_profile_folder(&prefixed_default), "Profile Default");
        assert_eq!(
            owner_of(&state, event_profile_folder(&prefixed_default)),
            None
        );
    }

    #[test]
    fn engine_rows_become_history_entries() {
        let answer = json!({ "entries": [
            { "u": "https://a.example/", "t": "A", "n": 3, "v": [10, 20, 30] },
            { "u": "chrome://settings", "t": "Settings", "n": 1, "v": [5] },
            { "u": "file:///tmp/x.html", "t": "", "n": 1, "v": [7] },
            { "t": "no url" }
        ]});
        let entries = engine_entries(&answer);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].last_visit, 30);
        assert_eq!(entries[0].visits, 3);
        assert!(engine_entries(&json!({})).is_empty());
    }

    #[test]
    fn newer_app_visits_win_the_merge() {
        let engine = vec![HistoryEntry {
            url: "https://a.example/".into(),
            title: "Old".into(),
            favicon: None,
            visits: 1,
            last_visit: 10,
            visit_times: vec![10],
        }];
        let kept = vec![HistoryEntry {
            url: "https://a.example/".into(),
            title: "New".into(),
            favicon: None,
            visits: 2,
            last_visit: 20,
            visit_times: vec![10, 20],
        }];
        let merged = merged_history(engine, &kept);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "New");

        let fragment_newer = vec![HistoryEntry {
            url: "https://example.com/docs#intro".into(),
            title: "Intro".into(),
            favicon: None,
            visits: 1,
            last_visit: 30,
            visit_times: vec![30],
        }];
        let base_older = vec![HistoryEntry {
            url: "https://example.com/docs".into(),
            title: "Docs".into(),
            favicon: Some("https://example.com/fav.ico".into()),
            visits: 1,
            last_visit: 10,
            visit_times: vec![10],
        }];
        let combined = merged_history(fragment_newer.clone(), &base_older);
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].url, "https://example.com/docs#intro");
        assert_eq!(combined[0].title, "Intro");
        assert_eq!(
            combined[0].favicon.as_deref(),
            Some("https://example.com/fav.ico")
        );
        assert_eq!(combined[0].visit_times, vec![10, 30]);
        assert_eq!(combined[0].visits, 2);

        let replaced = merged_history(base_older, &fragment_newer);
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].url, "https://example.com/docs#intro");
        assert_eq!(replaced[0].title, "Intro");
        assert_eq!(
            replaced[0].favicon.as_deref(),
            Some("https://example.com/fav.ico")
        );
        assert_eq!(replaced[0].visit_times, vec![10, 30]);
        assert_eq!(replaced[0].visits, 2);
    }
}
