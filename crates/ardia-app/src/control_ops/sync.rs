use std::time::Duration;

use ardia_ui::host_data::SyncStatus;
use ardia_ui::sync_api::{DeviceKind, SyncAction, SyncAnswer, SyncState};
use serde_json::{Map, Value, json};

use super::kit::{didnt, failed, later, now, profile_arg, refused, tab_of};
use super::old;
use super::table::{Done, Run, SocketMethod};
use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;
use crate::sync_engine::ui_bridge;

const ACKNOWLEDGED: Duration = Duration::from_secs(15);
const ACKNOWLEDGED_ANSWER: Duration = Duration::from_secs(20);

fn state_name(state: SyncState) -> &'static str {
    match state {
        SyncState::Off => "off",
        SyncState::Starting => "starting",
        SyncState::Updating => "updating",
        SyncState::Updated => "updated",
        SyncState::Stalled => "stalled",
        SyncState::Offline => "offline",
        SyncState::Locked => "locked",
        SyncState::Unavailable => "unavailable",
    }
}

fn kind_name(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Mac => "mac",
        DeviceKind::Phone => "phone",
    }
}

fn current(c: &AppCoordinator) -> SyncStatus {
    ui_bridge::status(c)
}

fn state_of(c: &AppCoordinator, s: &SyncStatus) -> SyncState {
    if ui_bridge::running(c).is_none() && !ui_bridge::can_build(c) {
        return SyncState::Unavailable;
    }
    if !s.enabled {
        return SyncState::Off;
    }
    s.engine.state
}

fn profiles_of(s: &SyncStatus) -> Value {
    Value::Object(
        s.profiles
            .iter()
            .map(|p| (p.profile_id.to_string(), json!({ "enabled": p.enabled })))
            .collect::<Map<String, Value>>(),
    )
}

fn summary(c: &AppCoordinator) -> Value {
    let s = current(c);
    json!({
        "status": state_name(state_of(c, &s)),
        "lastSyncedAt": s.last_synced_at,
        "pending": s.engine.pending,
        "error": s.engine.error.clone().or_else(|| s.errors.first().cloned()),
        "types": s.data_types,
        "profiles": profiles_of(&s),
    })
}

fn status(c: &AppCoordinator, _: u64, _: &Value) -> Result<Value, ControlError> {
    let s = current(c);
    let devices: Vec<Value> = s
        .engine
        .devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "kind": kind_name(d.kind),
                "receivesTabs": d.receives_tabs,
                "lastSeen": d.last_seen,
                "current": d.current,
                "version": d.version,
                "os": d.os,
            })
        })
        .collect();
    let remote_profiles: Vec<Value> = s
        .engine
        .remote_profiles
        .iter()
        .map(|p| {
            json!({
                "syncId": p.sync_id,
                "name": p.name,
                "color": p.color,
                "icon": p.icon,
                "waiting": p.waiting,
                "sharedByOthers": p.shared_by_others,
            })
        })
        .collect();
    let remote_tabs: Map<String, Value> = s
        .engine
        .remote_tabs
        .iter()
        .map(|(profile, devices)| {
            let rows: Vec<Value> = devices
                .iter()
                .map(|d| {
                    json!({
                        "deviceId": d.device_id,
                        "name": d.name,
                        "kind": kind_name(d.kind),
                        "tabs": d.tabs.iter().map(|t| json!({ "url": t.url, "title": t.title })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            (profile.to_string(), Value::Array(rows))
        })
        .collect();
    Ok(json!({
        "status": state_name(state_of(c, &s)),
        "enabled": s.enabled,
        "folder": s.folder,
        "types": s.data_types,
        "profiles": profiles_of(&s),
        "lastSyncedAt": s.last_synced_at,
        "error": s.engine.error.clone().or_else(|| s.errors.first().cloned()),
        "pending": s.engine.pending,
        "devices": devices,
        "remoteProfiles": remote_profiles,
        "remoteTabs": remote_tabs,
    }))
}

fn syncing(c: &AppCoordinator, what: &str) -> Result<SyncStatus, ControlError> {
    let s = current(c);
    match state_of(c, &s) {
        SyncState::Unavailable => Err(refused("Sync isn't available in this build of Ardia.")),
        _ if !s.enabled => Err(refused(format!(
            "Sync is off; turn it on in Settings › General before {what}."
        ))),
        SyncState::Locked => Err(refused(
            "Sync is locked; enter the recovery phrase in Settings › General first.",
        )),
        _ => Ok(s),
    }
}

fn writable(c: &AppCoordinator, what: &str) -> Result<SyncStatus, ControlError> {
    let s = syncing(c, what)?;
    let open = ui_bridge::running(c).is_some() && state_of(c, &s) != SyncState::Starting;
    if !open {
        let doing = if s.enabled && state_of(c, &s) != SyncState::Starting {
            "turning off"
        } else {
            "starting"
        };
        return Err(refused(format!(
            "Sync is {doing}; try again once Settings › General shows it running."
        )));
    }
    Ok(s)
}

fn acknowledgement() -> (
    ui_bridge::ChoiceAck,
    futures::channel::oneshot::Receiver<bool>,
) {
    let (sent, answered) = futures::channel::oneshot::channel();
    let ack = ui_bridge::ChoiceAck::new(move |landed| {
        let _ = sent.send(landed);
    });
    (ack, answered)
}

async fn answer_of(answered: futures::channel::oneshot::Receiver<bool>) -> Option<bool> {
    use futures::FutureExt as _;
    let timeout = crate::content_blocker::delay(ACKNOWLEDGED).fuse();
    let answered = answered.fuse();
    futures::pin_mut!(timeout, answered);
    futures::select! {
        landed = answered => Some(landed.unwrap_or(false)),
        _ = timeout => None,
    }
}

fn turned(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn still_saving(what: &str, on: bool) -> ControlError {
    didnt(format!(
        "{what} is still being saved and may still turn {}.",
        turned(on)
    ))
}

async fn landed(
    answered: futures::channel::oneshot::Receiver<bool>,
    what: String,
    on: bool,
) -> Result<(), ControlError> {
    match answer_of(answered).await {
        Some(true) => Ok(()),
        Some(false) => Err(didnt(format!("{what} didn't turn {}.", turned(on)))),
        None => Err(still_saving(&what, on)),
    }
}

fn upgraded(
    weak: &std::sync::Weak<AppCoordinator>,
) -> Result<std::sync::Arc<AppCoordinator>, ControlError> {
    weak.upgrade()
        .ok_or_else(|| failed(crate::ipc::LEFT_BEFORE_ANSWER))
}

fn now_(c: &AppCoordinator, connection: u64, _: Value, done: Done) {
    if let Err(e) = writable(c, "syncing now") {
        return done(Err(e));
    }
    let answer = ui_bridge::action(c, SyncAction::SyncNow);
    let weak = c.weak();
    later(c, done, async move {
        let answer = answer.await;
        let c = upgraded(&weak)?;
        if connection != 0 && (!c.program_control_on() || !c.control_connection_live(connection)) {
            return Err(failed(super::kit::STOPPED));
        }
        match answer {
            Ok(SyncAnswer::Failed(problem)) => Err(failed(problem)),
            Ok(_) => Ok(summary(&c)),
            Err(_) => Err(refused(
                "Sync turned off while the last cycle finished, so no new one started.",
            )),
        }
    });
}

fn on_param(p: &Value) -> bool {
    p.get("on").and_then(Value::as_bool).unwrap_or(false)
}

fn set_type(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    if let Err(e) = writable(c, "choosing what syncs") {
        return done(Err(e));
    }
    let kind = p["type"].as_str().unwrap_or_default().to_owned();
    let on = on_param(&p);
    let (ack, answered) = acknowledgement();
    c.write_sync_type_then(&kind, on, Some(ack));
    let weak = c.weak();
    later(c, done, async move {
        landed(answered, kind.clone(), on).await?;
        let c = upgraded(&weak)?;
        Ok(summary(&c))
    });
}

fn link_of(c: &AppCoordinator, profile: &ardia_state::ProfileId) -> Result<bool, ControlError> {
    let s = writable(c, "choosing which profiles sync")?;
    s.profiles
        .iter()
        .find(|p| p.profile_id == *profile)
        .map(|p| p.enabled)
        .ok_or_else(|| {
            refused(format!(
                "Profile {profile} isn't linked to sync yet; it links on the next sync after it opens."
            ))
        })
}

fn set_profile(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let profile = match profile_arg(&now(c), p.get("profile")) {
        Ok(profile) => profile,
        Err(e) => return done(Err(e)),
    };
    if let Err(e) = link_of(c, &profile) {
        return done(Err(e));
    }
    let on = on_param(&p);
    let (ack, answered) = acknowledgement();
    c.write_profile_synced_then(profile.clone(), on, Some(ack));
    let weak = c.weak();
    later(c, done, async move {
        landed(answered, format!("profile {profile}"), on).await?;
        let c = upgraded(&weak)?;
        Ok(summary(&c))
    });
}

fn set_open_tabs(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let profile = match profile_arg(&now(c), p.get("profile")) {
        Ok(profile) => profile,
        Err(e) => return done(Err(e)),
    };
    match link_of(c, &profile) {
        Ok(true) => {}
        Ok(false) => {
            return done(Err(refused(format!(
                "Profile {profile} doesn't sync; turn it on with sync.setProfile first."
            ))));
        }
        Err(e) => return done(Err(e)),
    }
    if current(c).data_types.get("tabs").copied() != Some(true) {
        return done(Err(refused(
            "Open Tabs don't sync; turn them on with sync.setType first.",
        )));
    }
    let on = on_param(&p);
    let (ack, answered) = acknowledgement();
    c.write_profile_tabs_synced_then(profile.clone(), on, Some(ack));
    let weak = c.weak();
    later(c, done, async move {
        match answer_of(answered).await {
            Some(true) => {}
            Some(false) => {
                return Err(didnt(format!(
                    "profile {profile}'s open tabs are {} on this Mac, but other devices weren't told yet because the change didn't save to sync.",
                    turned(on)
                )));
            }
            None => {
                return Err(didnt(format!(
                    "profile {profile}'s open tabs are {} on this Mac, and the sync commit is still waiting to finish.",
                    turned(on)
                )));
            }
        }
        let c = upgraded(&weak)?;
        Ok(summary(&c))
    });
}

fn targets_of(s: &SyncStatus, profile: &ardia_state::ProfileId) -> Vec<Value> {
    s.engine
        .send_targets
        .get(profile)
        .into_iter()
        .flatten()
        .map(|t| json!({ "id": t.id, "name": t.name, "kind": kind_name(t.kind) }))
        .collect()
}

fn devices(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let s = syncing(c, "listing devices")?;
    let profile = profile_arg(&now(c), p.get("profile"))?;
    Ok(Value::Array(targets_of(&s, &profile)))
}

fn send_tab(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let s = writable(c, "sending a tab")?;
    let t = tab_of(&now(c), p.get("tab"))?;
    let lower = t.url.to_ascii_lowercase();
    if !(lower.starts_with("http:") || lower.starts_with("https:")) {
        return Err(refused(
            "Only http and https pages can be sent to another device.",
        ));
    }
    let device = targets_of(&s, &t.profile_id)
        .into_iter()
        .find(|d| d.get("id") == p.get("device"));
    let Some(device) = device else {
        return Err(ControlError::new(
            "no_window",
            format!(
                "There's no device {} that takes tabs from this profile (sync.devices lists them).",
                super::kit::shown(p.get("device"))
            ),
        ));
    };
    let queued = ui_bridge::running(c)
        .is_some_and(|engine| engine.send_tab(&t.id, device["id"].as_str().unwrap_or_default()));
    if !queued {
        return Err(didnt("the tab wasn't queued for the device."));
    }
    Ok(json!({ "ok": true, "device": device }))
}
pub const METHODS: &[SocketMethod] = &[
    SocketMethod {
        name: "sync.status",
        mutates: false,
        description: "Sync: on or off, its folder, what syncs, devices and their tabs",
        params: || old::params("sync.status"),
        result: "{status, enabled, folder, types, profiles, devices, remoteTabs, …}",
        run: Run::Now(status),
        wait: None,
    },
    SocketMethod {
        name: "sync.now",
        mutates: true,
        description: "Sync now, as Settings › General › Advanced › Sync Now does; answers when the cycle ends",
        params: || old::params("sync.now"),
        result: "{status, lastSyncedAt, pending, error, types, profiles}",
        run: Run::Later(now_),
        wait: None,
    },
    SocketMethod {
        name: "sync.setType",
        mutates: true,
        description: "Choose whether a kind of data syncs, as the checklist in Settings › General does",
        params: || old::params("sync.setType"),
        result: "{status, types, profiles, …}",
        run: Run::Later(set_type),
        wait: Some(ACKNOWLEDGED_ANSWER),
    },
    SocketMethod {
        name: "sync.setProfile",
        mutates: true,
        description: "Choose whether a profile syncs, as Settings › Profiles › Sync This Profile does",
        params: || old::params("sync.setProfile"),
        result: "{status, types, profiles, …}",
        run: Run::Later(set_profile),
        wait: Some(ACKNOWLEDGED_ANSWER),
    },
    SocketMethod {
        name: "sync.setOpenTabs",
        mutates: true,
        description: "Sync every open tab of a profile, not just pinned ones",
        params: || old::params("sync.setOpenTabs"),
        result: "{status, types, profiles, …}",
        run: Run::Later(set_open_tabs),
        wait: Some(ACKNOWLEDGED_ANSWER),
    },
    SocketMethod {
        name: "sync.devices",
        mutates: false,
        description: "The devices a profile's tabs can be sent to",
        params: || old::params("sync.devices"),
        result: "[{id, name, kind}]",
        run: Run::Now(devices),
        wait: None,
    },
    SocketMethod {
        name: "sync.sendTab",
        mutates: true,
        description: "Send a tab to another device, as the tab menu's Send to Device does",
        params: || old::params("sync.sendTab"),
        result: "{ok, device}",
        run: Run::Now(send_tab),
        wait: None,
    },
];
