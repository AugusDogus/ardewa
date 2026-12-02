use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ardia_state::sync_engine::apply_batches::{
    ApplyBatch, batches_from_rest, start_applying, valid_batches,
};
use ardia_state::sync_engine::scope::{
    Adapter, ApplyRecords, ExtractContext, Extraction, Listing, ScopeOptions, ScopeState,
    SyncRecord, SyncScopeArgs, Transport, TransportError, sync_scope,
};
use ardia_state::sync_engine::{Clock, IndexMap, IndexSet, canonical};
use serde_json::{Value, json};

struct Empty;

impl Transport for Empty {
    fn write(&self, _scope: &str, _payload: &str) -> Result<String, TransportError> {
        Ok("zzzzzzzzzzzzzzzzzzzzzzzzzz".into())
    }

    fn read(&self, _scope: &str, _known: &[String]) -> Result<Listing, TransportError> {
        Ok(Listing::default())
    }

    fn remove(&self, _scope: &str, _ids: &[String]) -> Result<(), TransportError> {
        Ok(())
    }
}

struct Refusing {
    local: IndexMap<String, Value>,
}

impl Adapter for Refusing {
    fn prefix(&self) -> &str {
        "kv:"
    }

    fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
        Some(Extraction::of(self.local.clone()))
    }

    fn apply(
        &mut self,
        _visible: &IndexMap<String, Value>,
        _changed: &IndexSet<String>,
        _records: &ApplyRecords,
    ) -> bool {
        false
    }
}

const LAUNCH: &str = "this-launch";
const KEYS: usize = 20;

fn now() -> i64 {
    1_795_000_000_000
}

fn later() -> f64 {
    1_000_000.0
}

fn key(i: usize) -> String {
    format!("kv:{i:02}")
}

fn old(i: usize) -> Value {
    json!({ "n": i, "v": "old" })
}

fn new(i: usize) -> Value {
    json!({ "n": i, "v": "new" })
}

fn remote_changes_waiting() -> (ScopeState, IndexMap<String, Value>) {
    let mut state = ScopeState {
        joined: true,
        ..ScopeState::default()
    };
    let mut local = IndexMap::new();
    for i in 0..KEYS {
        state.put_record(
            &key(i),
            SyncRecord {
                h: "0mwwsalis.0000.REMOTE".into(),
                v: new(i),
                o: ("REMOTE".into(), 1),
            },
        );
        state.put_base(&key(i), canonical(&old(i)));
        local.insert(key(i), old(i));
    }
    state.unapplied = (0..KEYS).map(key).collect();
    (state, local)
}

fn cycle(state: &mut ScopeState, local: &IndexMap<String, Value>, persisted: &Rc<Cell<usize>>) {
    let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(Refusing {
        local: local.clone(),
    })];
    let mut clock = Clock::with_now("ME", None, now);
    let count = persisted.clone();
    let options = ScopeOptions {
        persist_applying: Some(Box::new(move |_batch: &ApplyBatch| {
            count.set(count.get() + 1);
            Ok(())
        })),
        launch: LAUNCH.to_owned(),
        monotonic: later,
        ..ScopeOptions::default()
    };
    sync_scope(SyncScopeArgs {
        scope: "app",
        state,
        transport: &Empty,
        adapters: &mut adapters,
        clock: &mut clock,
        device: "ME",
        now: &now,
        options,
    })
    .unwrap();
}

fn held_steps(state: &ScopeState) -> usize {
    state.applying.iter().flatten().map(|b| b.k.len()).sum()
}

#[test]
fn an_adapter_that_keeps_refusing_holds_one_copy_of_its_changes() {
    let (mut state, local) = remote_changes_waiting();
    let persisted = Rc::new(Cell::new(0));
    for _ in 0..50 {
        cycle(&mut state, &local, &persisted);
        assert!(
            held_steps(&state) <= 2 * KEYS,
            "{} batches hold {} steps for {KEYS} keys",
            state.applying.iter().flatten().count(),
            held_steps(&state)
        );
    }
    assert_eq!(
        persisted.get(),
        1,
        "a retry of the same changes reuses the batch already written ahead"
    );
    assert_eq!(
        state.unapplied.len(),
        KEYS,
        "the changes still wait to apply"
    );
}

fn failed_batch(id: i64, launch: &str, keys: &[usize], to: fn(usize) -> Value) -> Value {
    let k: serde_json::Map<String, Value> = keys
        .iter()
        .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&to(i))])))
        .collect();
    json!({ "id": id, "p": "kv:", "l": launch, "at": id, "done": 1.0, "f": 1, "k": k })
}

#[test]
fn a_store_already_holding_repeated_copies_drops_them_on_the_next_cycle() {
    let (mut state, local) = remote_changes_waiting();
    let all: Vec<usize> = (0..KEYS).collect();
    let repeated: Vec<Value> = (0..300)
        .map(|n| failed_batch(now() - 1_000 + n, "an-earlier-launch", &all, new))
        .collect();
    state.applying = Some(valid_batches(Some(&Value::Array(repeated))));
    let persisted = Rc::new(Cell::new(0));
    cycle(&mut state, &local, &persisted);
    assert!(
        held_steps(&state) <= 2 * KEYS,
        "{} steps held",
        held_steps(&state)
    );
}

#[test]
fn start_applying_keeps_every_distinct_step_and_only_drops_repeats() {
    let (mut state, _) = remote_changes_waiting();
    let earlier = "an-earlier-launch";
    let older = failed_batch(10, earlier, &[0, 1, 2], new);
    let repeated_older = failed_batch(11, earlier, &[0, 1, 2], new);
    let other_target = failed_batch(12, earlier, &[1], old);
    let newer = failed_batch(13, earlier, &[0, 1, 2, 3], new);
    let this_launch = failed_batch(14, LAUNCH, &[0, 1], new);
    state.applying = Some(valid_batches(Some(&json!([
        older,
        repeated_older,
        other_target,
        newer,
        this_launch
    ]))));
    let before = state.applying.clone();
    start_applying(
        &mut state,
        now(),
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let ids: Vec<(i64, Vec<String>)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect()))
        .collect();
    assert_eq!(
        ids,
        vec![
            (11, vec![key(0), key(1), key(2)]),
            (12, vec![key(1)]),
            (13, vec![key(0), key(1), key(2), key(3)]),
            (14, vec![key(0), key(1)]),
        ]
    );
    let mut rest = serde_json::Map::new();
    ardia_state::sync_engine::apply_batches::rest_with_applying(&state, &mut rest);
    assert_eq!(
        batches_from_rest(&rest, before.as_ref()),
        state.applying,
        "the saved step list reads back as the compacted batches"
    );
}

#[test]
fn a_new_batch_that_couldnt_be_written_ahead_leaves_older_copies_alone() {
    let (mut state, local) = remote_changes_waiting();
    let first_half: Vec<usize> = (0..KEYS / 2).collect();
    state.applying = Some(valid_batches(Some(&json!([failed_batch(
        now() - 1_000,
        LAUNCH,
        &first_half,
        new
    )]))));
    let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(Refusing { local })];
    let mut clock = Clock::with_now("ME", None, now);
    let refused = Rc::new(RefCell::new(0));
    let tries = refused.clone();
    let options = ScopeOptions {
        persist_applying: Some(Box::new(move |_batch: &ApplyBatch| {
            *tries.borrow_mut() += 1;
            Err(TransportError::Failed("the disk is full".into()))
        })),
        launch: LAUNCH.to_owned(),
        monotonic: later,
        ..ScopeOptions::default()
    };
    let result = sync_scope(SyncScopeArgs {
        scope: "app",
        state: &mut state,
        transport: &Empty,
        adapters: &mut adapters,
        clock: &mut clock,
        device: "ME",
        now: &now,
        options,
    });
    assert!(
        result.is_err(),
        "a write-ahead failure surfaces an error instead of succeeding"
    );
    assert_eq!(
        *refused.borrow(),
        1,
        "only the steps not yet journaled are written"
    );
    let batches: Vec<i64> = state.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(batches, vec![now() - 1_000]);
    assert_eq!(held_steps(&state), KEYS / 2);
    let mut unapplied = state.unapplied;
    unapplied.sort();
    let mut expected: Vec<String> = (0..KEYS).map(key).collect();
    expected.sort();
    assert_eq!(
        unapplied, expected,
        "both held and new keys remain queued in state.unapplied after write-ahead fails"
    );
}

struct CountingRefusals {
    local: IndexMap<String, Value>,
    tries: Rc<Cell<usize>>,
    accepts: Rc<Cell<bool>>,
    waits: Rc<Cell<bool>>,
}

impl Adapter for CountingRefusals {
    fn prefix(&self) -> &str {
        "kv:"
    }

    fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
        Some(Extraction::of(self.local.clone()))
    }

    fn apply_waits(&self) -> bool {
        self.waits.get()
    }

    fn apply(
        &mut self,
        _visible: &IndexMap<String, Value>,
        _changed: &IndexSet<String>,
        _records: &ApplyRecords,
    ) -> bool {
        self.tries.set(self.tries.get() + 1);
        self.accepts.get()
    }
}

struct Night {
    state: ScopeState,
    local: IndexMap<String, Value>,
    at: Rc<Cell<i64>>,
    tries: Rc<Cell<usize>>,
    written_ahead: Rc<Cell<usize>>,
    accepts: Rc<Cell<bool>>,
    waits: Rc<Cell<bool>>,
}

impl Night {
    fn new() -> Night {
        let (state, local) = remote_changes_waiting();
        Night {
            state,
            local,
            at: Rc::new(Cell::new(now())),
            tries: Rc::new(Cell::new(0)),
            written_ahead: Rc::new(Cell::new(0)),
            accepts: Rc::new(Cell::new(false)),
            waits: Rc::new(Cell::new(false)),
        }
    }

    fn cycle_after(&mut self, ms: i64) {
        self.at.set(self.at.get() + ms);
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(CountingRefusals {
            local: self.local.clone(),
            tries: self.tries.clone(),
            accepts: self.accepts.clone(),
            waits: self.waits.clone(),
        })];
        let mut clock = Clock::with_now("ME", None, now);
        let written = self.written_ahead.clone();
        let options = ScopeOptions {
            persist_applying: Some(Box::new(move |_batch: &ApplyBatch| {
                written.set(written.get() + 1);
                Ok(())
            })),
            launch: LAUNCH.to_owned(),
            monotonic: later,
            ..ScopeOptions::default()
        };
        let at = self.at.clone();
        let scope_now = move || at.get();
        sync_scope(SyncScopeArgs {
            scope: "app",
            state: &mut self.state,
            transport: &Empty,
            adapters: &mut adapters,
            clock: &mut clock,
            device: "ME",
            now: &scope_now,
            options,
        })
        .unwrap();
    }
}

const CYCLE_MS: i64 = 30_000;

#[test]
fn an_adapter_that_waits_for_its_native_side_is_neither_tried_nor_journaled_and_applies_once_ready()
{
    let mut night = Night::new();
    night.waits.set(true);
    for _ in 0..240 {
        night.cycle_after(CYCLE_MS);
    }
    assert_eq!(
        night.tries.get(),
        0,
        "a waiting adapter is never asked to apply"
    );
    assert_eq!(
        night.written_ahead.get(),
        0,
        "nothing is written ahead for it"
    );
    assert_eq!(held_steps(&night.state), 0);
    assert_eq!(night.state.unapplied.len(), KEYS, "its changes stay queued");
    night.waits.set(false);
    night.accepts.set(true);
    night.cycle_after(CYCLE_MS);
    assert_eq!(
        night.tries.get(),
        1,
        "waiting isn't counted as failing, so it applies at once"
    );
    assert!(night.state.unapplied.is_empty());
    assert_eq!(
        held_steps(&night.state),
        KEYS,
        "the applied batch waits out the native save"
    );
}

#[test]
fn a_held_batch_that_finally_applies_is_marked_applied_not_failed() {
    let mut night = Night::new();
    for _ in 0..3 {
        night.cycle_after(CYCLE_MS);
    }
    assert_eq!(night.written_ahead.get(), 1);
    night.accepts.set(true);
    night.cycle_after(CYCLE_MS);
    assert!(night.state.unapplied.is_empty());
    let batches: Vec<(bool, bool)> = night
        .state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.ok.is_some(), b.f.is_some()))
        .collect();
    assert_eq!(batches, vec![(true, false)]);
}

#[test]
fn a_reused_batch_that_succeeds_clears_its_failed_flag_across_a_journal_reload() {
    let mut night = Night::new();
    night.cycle_after(CYCLE_MS);
    let mut rest_failed = serde_json::Map::new();
    ardia_state::sync_engine::apply_batches::rest_with_applying(&night.state, &mut rest_failed);
    let after_fail =
        batches_from_rest(&rest_failed, night.state.applying.as_ref()).expect("failed batch");
    assert_eq!(after_fail.len(), 1);
    assert!(after_fail[0].f.is_some());
    assert!(after_fail[0].ok.is_none());
    night.accepts.set(true);
    night.cycle_after(CYCLE_MS);
    let mut rest_ok = serde_json::Map::new();
    ardia_state::sync_engine::apply_batches::rest_with_applying(&night.state, &mut rest_ok);
    let reloaded = batches_from_rest(&rest_ok, Some(&after_fail)).expect("reloaded batch");
    assert_eq!(reloaded.len(), 1);
    assert!(reloaded[0].ok.is_some());
    assert!(
        reloaded[0].f.is_none(),
        "reloading a succeeded batch must clear its earlier failed flag"
    );
}

#[test]
fn waiting_during_initial_sync_preserves_joining_mode_and_idle_waits_are_not_counted() {
    struct ModeProbe {
        local: IndexMap<String, Value>,
        waits: Rc<Cell<bool>>,
        wait_checks: Rc<Cell<usize>>,
        saw_joined: Rc<RefCell<Vec<bool>>>,
    }

    impl Adapter for ModeProbe {
        fn prefix(&self) -> &str {
            "kv:"
        }

        fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
            Some(Extraction::of(self.local.clone()))
        }

        fn apply_waits(&self) -> bool {
            self.wait_checks.set(self.wait_checks.get() + 1);
            self.waits.get()
        }

        fn apply(
            &mut self,
            _visible: &IndexMap<String, Value>,
            _changed: &IndexSet<String>,
            records: &ApplyRecords,
        ) -> bool {
            self.saw_joined.borrow_mut().push(records.joined);
            true
        }
    }

    let (mut state, local) = remote_changes_waiting();
    state.joined = false;
    let waits = Rc::new(Cell::new(true));
    let wait_checks = Rc::new(Cell::new(0));
    let saw_joined = Rc::new(RefCell::new(Vec::new()));
    let mut clock = Clock::with_now("ME", None, now);
    let run = |state: &mut ScopeState, clock: &mut Clock| {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(ModeProbe {
            local: local.clone(),
            waits: waits.clone(),
            wait_checks: wait_checks.clone(),
            saw_joined: saw_joined.clone(),
        })];
        sync_scope(SyncScopeArgs {
            scope: "app",
            state,
            transport: &Empty,
            adapters: &mut adapters,
            clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap()
    };
    let first = run(&mut state, &mut clock);
    assert_eq!(first.applies_waited, 1);
    assert!(state.joined);
    assert_eq!(
        state
            .apply_as
            .as_ref()
            .and_then(|m| m.get("kv:"))
            .map(String::as_str),
        Some("joining")
    );
    waits.set(false);
    let second = run(&mut state, &mut clock);
    assert_eq!(second.applies_waited, 0);
    assert_eq!(*saw_joined.borrow(), vec![false]);
    assert_eq!(
        state
            .apply_as
            .as_ref()
            .and_then(|m| m.get("kv:"))
            .map(String::as_str),
        Some("joined")
    );
    wait_checks.set(0);
    waits.set(true);
    let idle = run(&mut state, &mut clock);
    assert_eq!(idle.applies_waited, 0);
    assert_eq!(
        wait_checks.get(),
        0,
        "an adapter with no pending keys is not asked whether it waits"
    );
}

#[test]
fn start_applying_keeps_a_recent_recovered_batch_when_an_older_duplicate_expires() {
    let hour_ms: i64 = 3_600_000;
    let t = now();
    let recovered = |id: i64, at: i64| {
        let k: serde_json::Map<String, Value> = [0usize, 1]
            .iter()
            .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&new(i))])))
            .collect();
        json!({ "id": id, "p": "kv:", "l": "earlier", "at": at, "done": 1.0, "r": 1, "f": 1, "k": k })
    };
    let (mut state, _) = remote_changes_waiting();
    state.applying = Some(valid_batches(Some(&json!([
        recovered(1, t - 48 * hour_ms),
        recovered(2, t - hour_ms)
    ]))));
    start_applying(
        &mut state,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let ids: Vec<i64> = state.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(ids, vec![2]);

    let (mut state2, _) = remote_changes_waiting();
    state2.applying = Some(valid_batches(Some(&json!([
        recovered(1, t - 23 * hour_ms),
        recovered(2, t - hour_ms)
    ]))));
    start_applying(
        &mut state2,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let ids2: Vec<i64> = state2.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(ids2, vec![2]);
    start_applying(
        &mut state2,
        t + 2 * hour_ms,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let ids_later: Vec<i64> = state2.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(
        ids_later,
        vec![2],
        "keeping the newer recovered copy preserves its full 24h retention window"
    );
}

#[test]
fn finish_held_keeps_a_held_batch_failed_when_a_key_is_deferred_or_superseded() {
    struct Deferring {
        local: IndexMap<String, Value>,
        defer_key: Rc<RefCell<Option<String>>>,
        accepts: Rc<Cell<bool>>,
    }

    impl Adapter for Deferring {
        fn prefix(&self) -> &str {
            "kv:"
        }

        fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
            Some(Extraction::of(self.local.clone()))
        }

        fn apply(
            &mut self,
            _visible: &IndexMap<String, Value>,
            _changed: &IndexSet<String>,
            records: &ApplyRecords,
        ) -> bool {
            if !self.accepts.get() {
                return false;
            }
            if let Some(key) = self.defer_key.borrow().as_deref() {
                records.defer(key);
            }
            true
        }
    }

    let (mut state, local) = remote_changes_waiting();
    let defer_key = Rc::new(RefCell::new(None));
    let accepts = Rc::new(Cell::new(false));
    let mut clock = Clock::with_now("ME", None, now);
    let run = |state: &mut ScopeState, clock: &mut Clock| {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(Deferring {
            local: local.clone(),
            defer_key: defer_key.clone(),
            accepts: accepts.clone(),
        })];
        sync_scope(SyncScopeArgs {
            scope: "app",
            state,
            transport: &Empty,
            adapters: &mut adapters,
            clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                persist_applying: Some(Box::new(|_| Ok(()))),
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap();
    };
    run(&mut state, &mut clock);
    accepts.set(true);
    *defer_key.borrow_mut() = Some(key(0));
    run(&mut state, &mut clock);
    let batches: Vec<(bool, bool)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.ok.is_some(), b.f.is_some()))
        .collect();
    assert_eq!(
        batches,
        vec![(false, true)],
        "a held batch with a deferred key must not be marked ok"
    );

    let (mut state2, local2) = remote_changes_waiting();
    let accepts2 = Rc::new(Cell::new(false));
    let mut clock2 = Clock::with_now("ME", None, now);
    let run2 = |state: &mut ScopeState, clock: &mut Clock| {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(Deferring {
            local: local2.clone(),
            defer_key: Rc::new(RefCell::new(None)),
            accepts: accepts2.clone(),
        })];
        sync_scope(SyncScopeArgs {
            scope: "app",
            state,
            transport: &Empty,
            adapters: &mut adapters,
            clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                persist_applying: Some(Box::new(|_| Ok(()))),
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap();
    };
    run2(&mut state2, &mut clock2);
    let first_id = state2.applying.as_ref().unwrap()[0].id;
    state2.put_record(
        &key(0),
        SyncRecord {
            h: "0mwwsalit.0000.REMOTE".into(),
            v: json!({ "n": 0, "v": "newer" }),
            o: ("REMOTE".into(), 2),
        },
    );
    accepts2.set(true);
    run2(&mut state2, &mut clock2);
    let first_batch = state2
        .applying
        .iter()
        .flatten()
        .find(|b| b.id == first_id)
        .expect("original held batch");
    assert!(
        first_batch.ok.is_none() && first_batch.f.is_some(),
        "a held batch with a superseded step must not be marked ok"
    );
}

#[test]
fn a_held_only_retry_refreshes_and_publishes_a_concurrent_local_edit_before_apply() {
    struct RacingAdapter {
        local: Rc<RefCell<IndexMap<String, Value>>>,
        applied_keys: Rc<RefCell<Vec<String>>>,
        accepts: Rc<Cell<bool>>,
    }

    impl Adapter for RacingAdapter {
        fn prefix(&self) -> &str {
            "kv:"
        }

        fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
            Some(Extraction::of(self.local.borrow().clone()))
        }

        fn apply(
            &mut self,
            _visible: &IndexMap<String, Value>,
            changed: &IndexSet<String>,
            _records: &ApplyRecords,
        ) -> bool {
            if !self.accepts.get() {
                return false;
            }
            self.applied_keys
                .borrow_mut()
                .extend(changed.iter().cloned());
            true
        }
    }

    let (mut state, initial_local) = remote_changes_waiting();
    let local = Rc::new(RefCell::new(initial_local));
    let applied_keys = Rc::new(RefCell::new(Vec::new()));
    let accepts = Rc::new(Cell::new(false));
    let persisted = Rc::new(Cell::new(0usize));
    let refreshed = Rc::new(Cell::new(0usize));
    let mut clock = Clock::with_now("ME", Some("0mwwsalis.0000.REMOTE"), now);

    let run = |state: &mut ScopeState, clock: &mut Clock, mutate_on_refresh: bool| {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(RacingAdapter {
            local: local.clone(),
            applied_keys: applied_keys.clone(),
            accepts: accepts.clone(),
        })];
        let count = persisted.clone();
        let ref_count = refreshed.clone();
        let local_ref = local.clone();
        sync_scope(SyncScopeArgs {
            scope: "app",
            state,
            transport: &Empty,
            adapters: &mut adapters,
            clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                persist_applying: Some(Box::new(move |_| {
                    count.set(count.get() + 1);
                    Ok(())
                })),
                before_apply: Some(Box::new(move || {
                    ref_count.set(ref_count.get() + 1);
                    if mutate_on_refresh {
                        local_ref
                            .borrow_mut()
                            .insert(key(0), json!({ "n": 0, "v": "local-edit" }));
                    }
                })),
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap();
    };

    run(&mut state, &mut clock, false);
    assert_eq!(persisted.get(), 1);
    accepts.set(true);
    run(&mut state, &mut clock, true);
    assert_eq!(persisted.get(), 1, "held-only retry writes no new batch");
    assert_eq!(refreshed.get(), 1, "held-only retry refreshes before apply");
    let expected_applied: Vec<String> = (1..KEYS).map(key).collect();
    let mut actual_applied = applied_keys.borrow().clone();
    actual_applied.sort();
    let mut expected_sorted = expected_applied;
    expected_sorted.sort();
    assert_eq!(
        actual_applied, expected_sorted,
        "the concurrently edited key is excluded while every remaining queued key still applies"
    );
    assert_eq!(
        state.records.get(&key(0)).map(|r| &r.v),
        Some(&json!({ "n": 0, "v": "local-edit" }))
    );
}

#[test]
fn held_steps_do_not_reuse_a_failed_batch_across_intervening_succeeded_writes() {
    let (mut state, local) = remote_changes_waiting();
    let failed = failed_batch(10, LAUNCH, &[0, 1], new);
    let ok_mid = json!({
        "id": 11, "p": "kv:", "l": LAUNCH, "at": 11, "done": later(), "ok": 1,
        "k": { key(0): [canonical(&old(0)), canonical(&json!({"n": 0, "v": "mid"}))] }
    });
    state.applying = Some(valid_batches(Some(&json!([failed, ok_mid]))));
    let persisted = Rc::new(Cell::new(0));
    cycle(&mut state, &local, &persisted);
    assert_eq!(persisted.get(), 1);
    let newest = state
        .applying
        .iter()
        .flatten()
        .max_by_key(|b| b.id)
        .expect("new batch");
    assert!(
        newest.k.contains_key(&key(0)),
        "key 0 must be re-journaled after an intervening succeeded batch"
    );
    assert!(
        !newest.k.contains_key(&key(1)),
        "key 1 with no intervening write still reuses the failed batch"
    );
}

#[test]
fn drop_repeated_steps_preserves_interleaved_prefixes_and_unrecovered_retention() {
    let hour_ms: i64 = 3_600_000;
    let t = now();
    let batch = |id: i64, at: i64, keys: &[usize]| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&new(i))])))
            .collect();
        json!({ "id": id, "p": "kv:", "l": "earlier", "at": at, "done": 1.0, "f": 1, "k": k })
    };

    let (mut state_adj, _) = remote_changes_waiting();
    state_adj.applying = Some(valid_batches(Some(&json!([
        batch(1, t - 48 * hour_ms, &[0]),
        batch(2, t - hour_ms, &[0])
    ]))));
    start_applying(
        &mut state_adj,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let ids: Vec<i64> = state_adj.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(
        ids,
        vec![2],
        "adjacent unrecovered duplicates keep the newer timestamp"
    );

    let (mut state_interleaved, _) = remote_changes_waiting();
    state_interleaved.applying = Some(valid_batches(Some(&json!([
        batch(1, t - 2 * hour_ms, &[0]),
        batch(2, t - hour_ms, &[1]),
        batch(3, t - hour_ms + 1_000, &[0])
    ]))));
    start_applying(
        &mut state_interleaved,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let kept: Vec<(i64, Vec<String>)> = state_interleaved
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect()))
        .collect();
    assert_eq!(
        kept,
        vec![(1, vec![key(0)]), (2, vec![key(1)]), (3, vec![key(0)])],
        "interleaved same-prefix batches keep their order and original timestamps"
    );

    let (mut state_old_interleaved, _) = remote_changes_waiting();
    state_old_interleaved.applying = Some(valid_batches(Some(&json!([
        batch(1, t - 20 * hour_ms, &[0]),
        batch(2, t - 19 * hour_ms, &[1]),
        batch(3, t - hour_ms, &[0]),
        batch(4, t - hour_ms + 1_000, &[0])
    ]))));
    start_applying(
        &mut state_old_interleaved,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let kept_old: Vec<(i64, i64)> = state_old_interleaved
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.at))
        .collect();
    assert_eq!(
        kept_old,
        vec![
            (1, t - 20 * hour_ms),
            (2, t - 19 * hour_ms),
            (4, t - hour_ms + 1_000),
        ],
        "adjacent identical repeats after an intervening batch collapse to the newer copy without reordering across batch 2"
    );

    let (mut state_overlap, _) = remote_changes_waiting();
    state_overlap.applying = Some(valid_batches(Some(&json!([
        batch(1, t - 23 * hour_ms, &[0, 1]),
        batch(2, t - hour_ms, &[0, 2])
    ]))));
    start_applying(
        &mut state_overlap,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let overlap_kept: Vec<(i64, Vec<String>, i64)> = state_overlap
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect(), b.at))
        .collect();
    assert_eq!(
        overlap_kept,
        vec![
            (1, vec![key(0), key(1)], t - 23 * hour_ms),
            (2, vec![key(0), key(2)], t - hour_ms)
        ],
        "overlapping unrecovered batches keep their original deadlines so unrelated key 1 is not extended"
    );

    let (mut state_23_22, _) = remote_changes_waiting();
    let rec = |id: i64, p: &str, at: i64, keys: &[usize]| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| {
                (
                    format!("{p}{i:02}"),
                    json!([canonical(&old(i)), canonical(&new(i))]),
                )
            })
            .collect();
        json!({ "id": id, "p": p, "l": "earlier", "at": at, "done": 1.0, "r": 1, "f": 1, "k": k })
    };
    let before_23_22 = valid_batches(Some(&json!([
        rec(1, "kv:", t - 23 * hour_ms, &[0]),
        rec(2, "tab:", t - 22 * hour_ms - 600_000, &[1]),
        rec(3, "kv:", t - 22 * hour_ms, &[0])
    ])));
    state_23_22.applying = Some(before_23_22.clone());
    start_applying(
        &mut state_23_22,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let mut rest_bumped = serde_json::Map::new();
    ardia_state::sync_engine::apply_batches::rest_with_applying(&state_23_22, &mut rest_bumped);
    state_23_22.applying = batches_from_rest(&rest_bumped, Some(&before_23_22));
    start_applying(
        &mut state_23_22,
        t + 90 * 60_000,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let surviving: Vec<i64> = state_23_22
        .applying
        .iter()
        .flatten()
        .map(|b| b.id)
        .collect();
    assert_eq!(
        surviving,
        vec![2, 3],
        "interleaved-prefix 23h and 22h recovered copies keep the newer 22h copy and survive 90 minutes later even across journal reload"
    );
}

#[test]
fn failed_targets_clears_a_key_after_a_later_succeeded_batch_touches_it() {
    let (mut state, _) = remote_changes_waiting();
    let failed = failed_batch(10, LAUNCH, &[0, 1], new);
    let pending_later = json!({
        "id": 11, "p": "kv:", "l": LAUNCH, "at": 11,
        "k": { key(0): [canonical(&old(0)), canonical(&json!({"n": 0, "v": "c"}))] }
    });
    state.applying = Some(valid_batches(Some(&json!([failed, pending_later]))));
    let targets_pending =
        ardia_state::sync_engine::apply_batches::failed_targets(&state, "kv:", LAUNCH)
            .expect("pending batch keeps prior failed targets");
    assert!(
        targets_pending.contains_key(&key(0)),
        "an unconfirmed pending batch must not clear prior failed-target suppression"
    );

    let ok_later = json!({
        "id": 12, "p": "kv:", "l": LAUNCH, "at": 12, "done": later(), "ok": 1,
        "k": { key(0): [canonical(&new(0)), canonical(&json!({"n": 0, "v": "b"}))] }
    });
    state.applying = Some(valid_batches(Some(&json!([failed, ok_later]))));
    let targets = ardia_state::sync_engine::apply_batches::failed_targets(&state, "kv:", LAUNCH)
        .expect("key 1 still failed");
    assert!(
        !targets.contains_key(&key(0)),
        "key 0 was superseded by a later succeeded batch and must not suppress local edits"
    );
    assert!(targets.contains_key(&key(1)));
}

#[test]
fn drop_repeated_steps_preserves_a_strict_subset_batch_as_its_own_recovery_step() {
    let hour_ms: i64 = 3_600_000;
    let t = now();
    let ok_batch = |id: i64, at: i64, keys: &[usize]| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&new(i))])))
            .collect();
        json!({ "id": id, "p": "kv:", "l": "earlier", "at": at, "done": 1.0, "r": 1, "ok": 1, "k": k })
    };
    let (mut state, _) = remote_changes_waiting();
    state.applying = Some(valid_batches(Some(&json!([
        ok_batch(1, t - 23 * hour_ms, &[0, 1]),
        ok_batch(2, t - hour_ms, &[0, 1, 2])
    ]))));
    start_applying(
        &mut state,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let kept: Vec<(i64, Vec<String>, i64)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect(), b.at))
        .collect();
    assert_eq!(
        kept,
        vec![
            (1, vec![key(0), key(1)], t - 23 * hour_ms),
            (2, vec![key(0), key(1), key(2)], t - hour_ms)
        ],
        "a strict-subset batch keeps its own deadline and the superset batch stays intact"
    );
    start_applying(
        &mut state,
        t + 2 * hour_ms,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let after_expiry: Vec<(i64, Vec<String>, i64)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect(), b.at))
        .collect();
    assert_eq!(
        after_expiry,
        vec![(2, vec![key(0), key(1), key(2)], t - hour_ms)],
        "once the older subset batch expires, only the intact superset batch remains"
    );
}

#[test]
fn large_batch_ids_round_trip_without_f64_loss_and_i64_max_fails_write_ahead_instead_of_colliding()
{
    let big_id: i64 = (1i64 << 53) + 1;
    let (mut state, _) = remote_changes_waiting();
    let batch = failed_batch(big_id, LAUNCH, &[0], new);
    let before = valid_batches(Some(&json!([batch])));
    assert_eq!(before[0].id, big_id);
    state.applying = Some(before.clone());
    let mut rest = serde_json::Map::new();
    ardia_state::sync_engine::apply_batches::rest_with_applying(&state, &mut rest);
    let reloaded = batches_from_rest(&rest, Some(&before)).expect("big id survives reload");
    assert_eq!(reloaded[0].id, big_id);

    let (mut state_max, local_max) = remote_changes_waiting();
    state_max.applying = Some(valid_batches(Some(&json!([failed_batch(
        i64::MAX,
        LAUNCH,
        &[0],
        new
    )]))));
    let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(Refusing { local: local_max })];
    let mut clock = Clock::with_now("ME", None, now);
    let err = sync_scope(SyncScopeArgs {
        scope: "app",
        state: &mut state_max,
        transport: &Empty,
        adapters: &mut adapters,
        clock: &mut clock,
        device: "ME",
        now: &now,
        options: ScopeOptions {
            persist_applying: Some(Box::new(|_| Ok(()))),
            launch: LAUNCH.to_owned(),
            monotonic: later,
            ..ScopeOptions::default()
        },
    });
    assert!(
        err.is_err(),
        "exhausting i64::MAX fails write-ahead instead of colliding with an existing batch id"
    );
}

#[test]
fn a_fresh_batch_with_a_deferred_key_is_reused_instead_of_rewritten_every_cycle() {
    struct AlwaysDeferFirst {
        local: IndexMap<String, Value>,
    }

    impl Adapter for AlwaysDeferFirst {
        fn prefix(&self) -> &str {
            "kv:"
        }

        fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
            Some(Extraction::of(self.local.clone()))
        }

        fn apply(
            &mut self,
            _visible: &IndexMap<String, Value>,
            _changed: &IndexSet<String>,
            records: &ApplyRecords,
        ) -> bool {
            records.defer(&key(0));
            true
        }
    }

    let (mut state, local) = remote_changes_waiting();
    let persisted = Rc::new(Cell::new(0usize));
    let mut clock = Clock::with_now("ME", None, now);
    for _ in 0..10 {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(AlwaysDeferFirst {
            local: local.clone(),
        })];
        let count = persisted.clone();
        sync_scope(SyncScopeArgs {
            scope: "app",
            state: &mut state,
            transport: &Empty,
            adapters: &mut adapters,
            clock: &mut clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                persist_applying: Some(Box::new(move |_| {
                    count.set(count.get() + 1);
                    Ok(())
                })),
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap();
    }
    assert_eq!(
        persisted.get(),
        1,
        "a deferred key keeps its initial batch failed and reuses it on later cycles"
    );
    assert_eq!(state.unapplied, vec![key(0)]);
}

#[test]
fn non_integer_batch_ids_and_timestamps_are_rejected() {
    let valid = failed_batch(10, LAUNCH, &[0], new);
    assert!(ardia_state::sync_engine::apply_batches::is_apply_batch(
        &valid
    ));
    let mut frac_id = valid.clone();
    frac_id["id"] = json!(10.5);
    assert!(!ardia_state::sync_engine::apply_batches::is_apply_batch(
        &frac_id
    ));
    let mut frac_at = valid.clone();
    frac_at["at"] = json!(10.5);
    assert!(!ardia_state::sync_engine::apply_batches::is_apply_batch(
        &frac_at
    ));
    let mut huge_id = valid;
    huge_id["id"] = json!(1e30);
    assert!(!ardia_state::sync_engine::apply_batches::is_apply_batch(
        &huge_id
    ));
}

#[test]
fn partly_deferred_batch_does_not_suppress_edits_to_already_applied_keys() {
    struct DeferSecondThenApply {
        local: Rc<RefCell<IndexMap<String, Value>>>,
        defer_second: Rc<Cell<bool>>,
    }
    impl Adapter for DeferSecondThenApply {
        fn prefix(&self) -> &str {
            "kv:"
        }
        fn extract(&mut self, _cx: &ExtractContext) -> Option<Extraction> {
            Some(Extraction::of(self.local.borrow().clone()))
        }
        fn apply(
            &mut self,
            visible: &IndexMap<String, Value>,
            changed: &IndexSet<String>,
            records: &ApplyRecords,
        ) -> bool {
            let mut map = self.local.borrow_mut();
            for key in changed {
                if self.defer_second.get() && key == &self::key(1) {
                    records.defer(key);
                    continue;
                }
                if let Some(value) = visible.get(key) {
                    map.insert(key.clone(), value.clone());
                }
            }
            true
        }
    }

    let (mut state, initial_local) = remote_changes_waiting();
    let local = Rc::new(RefCell::new(initial_local));
    let defer_second = Rc::new(Cell::new(true));
    let persisted = Rc::new(Cell::new(0usize));
    let mut clock = Clock::with_now("ME", Some("0mwwsalis.0000.REMOTE"), now);

    let run_cycle = |state: &mut ScopeState, clock: &mut Clock| {
        let mut adapters: Vec<Box<dyn Adapter>> = vec![Box::new(DeferSecondThenApply {
            local: local.clone(),
            defer_second: defer_second.clone(),
        })];
        let count = persisted.clone();
        sync_scope(SyncScopeArgs {
            scope: "app",
            state,
            transport: &Empty,
            adapters: &mut adapters,
            clock,
            device: "ME",
            now: &now,
            options: ScopeOptions {
                persist_applying: Some(Box::new(move |_| {
                    count.set(count.get() + 1);
                    Ok(())
                })),
                launch: LAUNCH.to_owned(),
                monotonic: later,
                ..ScopeOptions::default()
            },
        })
        .unwrap()
    };

    run_cycle(&mut state, &mut clock);
    assert_eq!(state.unapplied, vec![key(1)]);
    let targets = ardia_state::sync_engine::apply_batches::failed_targets(&state, "kv:", LAUNCH)
        .expect("deferred key 1 remains suppressed");
    assert!(targets.contains_key(&key(1)));
    assert!(
        !targets.contains_key(&key(0)),
        "key 0 already applied and must not remain suppressed"
    );

    let edited_c = json!({"n": 0, "v": "c"});
    local.borrow_mut().insert(key(0), edited_c.clone());
    run_cycle(&mut state, &mut clock);
    assert_eq!(state.records.get(&key(0)).map(|r| &r.v), Some(&edited_c));

    local.borrow_mut().insert(key(0), new(0));
    run_cycle(&mut state, &mut clock);
    assert_eq!(
        state.records.get(&key(0)).map(|r| &r.v),
        Some(&new(0)),
        "editing key 0 back to B publishes instead of being suppressed by the deferred key 1 batch"
    );

    defer_second.set(false);
    run_cycle(&mut state, &mut clock);
    assert!(state.unapplied.is_empty());
    assert!(
        ardia_state::sync_engine::apply_batches::failed_targets(&state, "kv:", LAUNCH).is_none(),
        "once deferred key 1 applies, the held batch settles cleanly to ok"
    );
    assert_eq!(persisted.get(), 1);
}

#[test]
fn compact_earlier_applying_expires_old_recovered_batches_before_deduping() {
    let hour_ms = 3_600_000;
    let t = 200 * hour_ms;
    let rec = |id: i64, at: i64, keys: &[usize], recovered: bool| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&new(i))])))
            .collect();
        let mut obj = json!({
            "id": id, "p": "kv:", "l": "earlier", "at": at, "done": 1.0, "f": 1, "k": k
        });
        if recovered {
            obj["r"] = json!(1);
        }
        obj
    };
    let (mut state, _) = remote_changes_waiting();
    state.applying = Some(valid_batches(Some(&json!([
        rec(1, t - 25 * hour_ms, &[0], true),
        rec(2, t - 2 * hour_ms, &[1], true),
        rec(3, t - hour_ms, &[0], true),
        rec(4, t - 48 * hour_ms, &[2], false)
    ]))));
    let dropped = ardia_state::sync_engine::apply_batches::compact_earlier_applying(&mut state, t);
    assert_eq!(dropped, 0);
    let kept: Vec<(i64, i64)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.at))
        .collect();
    assert_eq!(
        kept,
        vec![
            (2, t - 2 * hour_ms),
            (3, t - hour_ms),
            (4, t - 48 * hour_ms)
        ],
        "expired recovered batch 1 is dropped before dedupe while recent recovered batch 3 and old unrecovered batch 4 stay"
    );
}

#[test]
fn drop_repeated_steps_does_not_extend_unrelated_recovered_step_deadline() {
    let hour_ms = 3_600_000;
    let t = 200 * hour_ms;
    let rec = |id: i64, p: &str, at: i64, keys: &[usize]| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| {
                (
                    format!("{p}{i:02}"),
                    json!([canonical(&old(i)), canonical(&new(i))]),
                )
            })
            .collect();
        json!({ "id": id, "p": p, "l": "earlier", "at": at, "done": 1.0, "r": 1, "f": 1, "k": k })
    };
    let (mut state, _) = remote_changes_waiting();
    state.applying = Some(valid_batches(Some(&json!([
        rec(1, "kv:", t - 23 * hour_ms, &[0, 1]),
        rec(2, "kv:", t - hour_ms, &[0]),
        rec(3, "tab:", t - 45 * 60_000, &[2]),
        rec(4, "kv:", t - 30 * 60_000, &[0])
    ]))));
    start_applying(
        &mut state,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let after_first: Vec<(i64, Vec<String>, i64)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect(), b.at))
        .collect();
    assert_eq!(
        after_first,
        vec![
            (1, vec![key(0), key(1)], t - 23 * hour_ms),
            (3, vec!["tab:02".to_owned()], t - 45 * 60_000),
            (4, vec![key(0)], t - 30 * 60_000),
        ],
        "batch 1 keeps its original 23h deadline so unrelated key 1 is not extended, while later repeats of key 0 still collapse"
    );

    start_applying(
        &mut state,
        t + 2 * hour_ms,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let surviving_keys: Vec<String> = state
        .applying
        .iter()
        .flatten()
        .flat_map(|b| b.k.keys().cloned())
        .collect();
    assert!(
        !surviving_keys.contains(&key(1)),
        "key 1 expires at its original 24h deadline"
    );
    assert!(
        surviving_keys.contains(&key(0)),
        "key 0 remains eligible under its newer batch deadline"
    );
}

#[test]
fn drop_repeated_steps_does_not_reorder_recovered_repeat_across_same_prefix_batch() {
    let hour_ms = 3_600_000;
    let t = 200 * hour_ms;
    let rec = |id: i64, at: i64, keys: &[usize]| {
        let k: serde_json::Map<String, Value> = keys
            .iter()
            .map(|&i| (key(i), json!([canonical(&old(i)), canonical(&new(i))])))
            .collect();
        json!({ "id": id, "p": "kv:", "l": "earlier", "at": at, "done": 1.0, "r": 1, "f": 1, "k": k })
    };
    let (mut state, _) = remote_changes_waiting();
    state.applying = Some(valid_batches(Some(&json!([
        rec(1, t - 23 * hour_ms, &[0]),
        rec(2, t - 20 * hour_ms, &[1]),
        rec(3, t - hour_ms, &[0])
    ]))));
    start_applying(
        &mut state,
        t,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    start_applying(
        &mut state,
        t + 2 * hour_ms,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: later(),
            native_save_ms: 30_000.0,
        },
    );
    let surviving: Vec<(i64, Vec<String>)> = state
        .applying
        .iter()
        .flatten()
        .map(|b| (b.id, b.k.keys().cloned().collect()))
        .collect();
    assert_eq!(
        surviving,
        vec![(2, vec![key(1)]), (3, vec![key(0)])],
        "after batch 1 expires, Y stays before X so a Y-landed, X-prior state remains a valid prefix hypothesis"
    );
}

#[test]
fn superseded_key_stays_out_of_failed_targets_after_newer_batch_expires() {
    let (mut state, _) = remote_changes_waiting();
    let failed = failed_batch(10, LAUNCH, &[0, 1], new);
    let newer_c = json!({
        "id": 11, "p": "kv:", "l": LAUNCH, "at": 11,
        "k": { key(0): [canonical(&old(0)), canonical(&json!({"n": 0, "v": "c"}))] }
    });
    state.applying = Some(valid_batches(Some(&json!([failed, newer_c]))));
    state.unapplied = vec![key(1)];
    ardia_state::sync_engine::apply_batches::finish_batch(&mut state, Some(11), true, 1_000.0);
    start_applying(
        &mut state,
        20_000,
        ardia_state::sync_engine::apply_batches::Launch {
            id: LAUNCH,
            monotonic: 100_000.0,
            native_save_ms: 30_000.0,
        },
    );
    let ids: Vec<i64> = state.applying.iter().flatten().map(|b| b.id).collect();
    assert_eq!(ids, vec![10], "batch 11 expires while batch 10 stays for Y");
    let batch10 = state.applying.as_ref().unwrap().first().unwrap();
    assert!(
        batch10.ok.is_none(),
        "superseded key X does not mark batch 10 applied"
    );
    let targets = ardia_state::sync_engine::apply_batches::failed_targets(&state, "kv:", LAUNCH)
        .expect("Y remains suppressed while waiting");
    assert!(targets.contains_key(&key(1)));
    assert!(
        !targets.contains_key(&key(0)),
        "superseded key X stays out of failed_targets even after batch 11 expires"
    );
}
