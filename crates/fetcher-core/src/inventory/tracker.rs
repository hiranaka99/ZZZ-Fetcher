//! Live Import inventory state machine: verified snapshots, change deltas, and staleness tracking.
use crate::assets::IdMaps;
use crate::crypto::session::{AccountIdentity, VerifiedAccount};
use crate::export::{
    InventoryDelta, UnknownItems, ValidatedInventory, ValidationError, validate_inventory,
};
use crate::inventory::{Inventory, InventoryEvent};

/// Why the current capture session's live inventory became unreliable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutOfDateReason {
    CaptureLoss,
    DecodeError,
    ValidationError,
    /// The game holds items this version has no data for. Unlike every other
    /// reason, a fresh login repeats it until the app is updated.
    UnknownItems(UnknownItems),
}

impl OutOfDateReason {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::CaptureLoss => "capture packet loss",
            Self::DecodeError => "message decode error",
            Self::ValidationError => "inventory validation error",
            Self::UnknownItems(_) => "unknown game items",
        }
    }
}

impl From<ValidationError> for OutOfDateReason {
    fn from(error: ValidationError) -> Self {
        match error {
            ValidationError::UnknownItems(items) => Self::UnknownItems(items),
            _ => Self::ValidationError,
        }
    }
}

/// Live Import readiness and health for the active capture session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LiveHealth {
    #[default]
    WaitingForLogin,
    RecoveringKey,
    UnverifiableAccount,
    CollectingInventory,
    Live,
    OutOfDate {
        reason: OutOfDateReason,
        detail: String,
    },
}

impl LiveHealth {
    /// The items that keep Live Import out of date until the app is updated.
    #[must_use]
    pub fn unknown_items(&self) -> Option<&UnknownItems> {
        match self {
            Self::OutOfDate {
                reason: OutOfDateReason::UnknownItems(items),
                ..
            } => Some(items),
            _ => None,
        }
    }
}

/// Ordered state transitions and inventory outputs emitted for Live Import consumers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    StatusChanged {
        capture_session: u64,
        account: Option<AccountIdentity>,
        health: LiveHealth,
    },
    Snapshot {
        capture_session: u64,
        account: VerifiedAccount,
        inventory: ValidatedInventory,
    },
    Delta {
        capture_session: u64,
        delta: InventoryDelta,
    },
    AccountData {
        capture_session: u64,
        data: Box<crate::account_data::Export>,
    },
}

/// Tracks verified live inventory state across logins, play updates, and capture gaps.
#[derive(Debug, Default)]
pub struct LiveTracker {
    capture_session: u64,
    account: Option<AccountIdentity>,
    health: LiveHealth,
    working: Inventory,
    last_good: Option<ValidatedInventory>,
    events: Vec<LiveEvent>,
}

impl LiveTracker {
    #[must_use]
    pub fn health(&self) -> &LiveHealth {
        &self.health
    }

    #[must_use]
    pub fn last_good(&self) -> Option<&ValidatedInventory> {
        self.last_good.as_ref()
    }

    /// An empty snapshot can sync, but it must never replace a backup file.
    pub fn backup_candidate(&self) -> Option<&ValidatedInventory> {
        self.last_good().filter(|inventory| !inventory.is_empty())
    }

    pub fn drain_events(&mut self) -> Vec<LiveEvent> {
        std::mem::take(&mut self.events)
    }

    /// Start tracking a new capture session, clearing any previous session's `last_good`.
    pub fn on_login(&mut self, capture_session: u64, account: AccountIdentity) {
        self.capture_session = capture_session;
        self.last_good = None;
        self.working = Inventory::default();
        let next_health = if account.verified().is_some() {
            LiveHealth::RecoveringKey
        } else {
            LiveHealth::UnverifiableAccount
        };
        self.account = Some(account);
        self.health = next_health.clone();
        self.events.push(LiveEvent::StatusChanged {
            capture_session: self.capture_session,
            account: self.account.clone(),
            health: next_health,
        });
    }

    /// Advance from key recovery to inventory collection for verified sessions.
    pub fn on_key_ready(&mut self) {
        if self.health == LiveHealth::RecoveringKey {
            self.set_health(LiveHealth::CollectingInventory);
        }
    }

    pub fn note_capture_loss(&mut self, detail: impl Into<String>) {
        self.mark_out_of_date(OutOfDateReason::CaptureLoss, detail);
    }

    pub fn note_decode_error(&mut self, detail: impl Into<String>) {
        self.mark_out_of_date(OutOfDateReason::DecodeError, detail);
    }

    pub fn on_inventory_event(&mut self, event: InventoryEvent, maps: &IdMaps) {
        let Some(verified_account) = self
            .account
            .as_ref()
            .and_then(AccountIdentity::verified)
            .cloned()
        else {
            return;
        };

        if let InventoryEvent::Sync(update) = &event {
            match self.working.sync_changes(update) {
                Ok(false) => return,
                Ok(true) => {}
                Err(section) => {
                    self.note_decode_error(format!(
                        "conflicting {} changes in one inventory update",
                        section.singular()
                    ));
                    return;
                }
            }
        }
        // Invalid input clears working and leaves the validated backup intact.
        self.working.apply(event);
        if self.working.complete() {
            match validate_inventory(&self.working, maps) {
                Ok(validated) => self.publish_validated(verified_account, validated),
                Err(err) => self.mark_invalid(err),
            }
        }
    }

    fn publish_validated(
        &mut self,
        verified_account: VerifiedAccount,
        validated: ValidatedInventory,
    ) {
        if self.health == LiveHealth::Live
            && let Some(prev) = &self.last_good
        {
            let delta = prev.diff(&validated);
            if !delta.is_empty() {
                for change in super::changes::describe(prev, &validated) {
                    tracing::info!(name: crate::INVENTORY_CHANGE, "{change}");
                }
                self.last_good = Some(validated);
                self.events.push(LiveEvent::Delta {
                    capture_session: self.capture_session,
                    delta,
                });
            }
            return;
        }

        self.last_good = Some(validated.clone());
        self.set_health(LiveHealth::Live);
        self.events.push(LiveEvent::Snapshot {
            capture_session: self.capture_session,
            account: verified_account,
            inventory: validated,
        });
    }

    fn mark_invalid(&mut self, error: ValidationError) {
        let detail = error.to_string();
        self.mark_out_of_date(error.into(), detail);
    }

    fn mark_out_of_date(&mut self, reason: OutOfDateReason, detail: impl Into<String>) {
        if matches!(
            self.health,
            LiveHealth::WaitingForLogin | LiveHealth::UnverifiableAccount
        ) {
            return;
        }
        // Require all three full sections since becoming stale before publishing again.
        self.working = Inventory::default();
        // Losing more data does not make unknown items known: asking for a new
        // login now would only bring the player back here.
        if self.health.unknown_items().is_some()
            && matches!(
                reason,
                OutOfDateReason::CaptureLoss | OutOfDateReason::DecodeError
            )
        {
            return;
        }
        self.set_health(LiveHealth::OutOfDate {
            reason,
            detail: detail.into(),
        });
    }

    fn set_health(&mut self, next: LiveHealth) {
        if self.health != next {
            self.health = next.clone();
            self.events.push(LiveEvent::StatusChanged {
                capture_session: self.capture_session,
                account: self.account.clone(),
                health: next,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{AgentInfo, DiscInfo, SyncUpdate, WeaponInfo};
    use crate::export::UnknownItem;
    use crate::testutil::{LogSink, test_agent, test_disc, test_wengine};

    fn verified(uid: u32) -> AccountIdentity {
        AccountIdentity::Verified(VerifiedAccount {
            region: "Europe".into(),
            uid,
        })
    }

    fn valid_disc(uid: u32) -> DiscInfo {
        test_disc(uid, 0)
    }
    fn valid_wengine(uid: u32) -> WeaponInfo {
        test_wengine(uid, 60, 5)
    }
    fn valid_agent(id: u32) -> AgentInfo {
        AgentInfo {
            mindscape: 0,
            ..test_agent(id, 0, &[])
        }
    }

    #[test]
    fn confirmed_removals_emit_delta_and_bad_initial_inventory_never_publishes_snapshot() {
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        // Invalid initial inventory marks OutOfDate and leaves last_good None.
        tracker.on_login(1, verified(100));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![valid_disc(10)]), maps);
        tracker.on_inventory_event(InventoryEvent::Wengines(vec![valid_wengine(20)]), maps);
        tracker.on_inventory_event(InventoryEvent::Agents(vec![valid_agent(9999)]), maps);
        assert!(matches!(
            tracker.health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::UnknownItems(_),
                ..
            }
        ));
        assert_eq!(tracker.last_good(), None);
        assert!(
            !tracker
                .drain_events()
                .iter()
                .any(|e| matches!(e, LiveEvent::Snapshot { .. }))
        );

        // Capture loss during RecoveringKey keeps OutOfDate even if key recovery finishes.
        tracker.on_login(2, verified(200));
        tracker.note_capture_loss("gap before key");
        tracker.on_key_ready();
        assert!(matches!(
            tracker.health(),
            LiveHealth::OutOfDate {
                reason: OutOfDateReason::CaptureLoss,
                ..
            }
        ));

        // Clean session publishes Snapshot, then SyncUpdate with confirmed removals emits Delta.
        tracker.on_login(3, verified(300));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![valid_disc(10)]), maps);
        tracker.on_inventory_event(InventoryEvent::Wengines(vec![valid_wengine(20)]), maps);
        tracker.on_inventory_event(InventoryEvent::Agents(vec![valid_agent(1021)]), maps);
        assert_eq!(tracker.health(), &LiveHealth::Live);
        tracker.drain_events();

        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                removed_discs: vec![10],
                removed_wengines: vec![20],
                ..Default::default()
            }),
            maps,
        );
        let events = tracker.drain_events();
        assert_eq!(events.len(), 1);
        let LiveEvent::Delta {
            capture_session: 3,
            delta,
        } = &events[0]
        else {
            panic!("expected Delta, got {events:?}");
        };
        assert_eq!(delta.removed_discs, vec![10]);
        assert_eq!(delta.removed_wengines, vec![20]);
        assert!(tracker.last_good().unwrap().discs.is_empty());
        assert!(tracker.last_good().unwrap().wengines.is_empty());
    }
    fn reason(tracker: &LiveTracker) -> OutOfDateReason {
        match tracker.health() {
            LiveHealth::OutOfDate { reason, .. } => reason.clone(),
            health => panic!("expected out of date, got {health:?}"),
        }
    }

    /// Log in and deliver the three full sections.
    fn login(
        tracker: &mut LiveTracker,
        discs: Vec<DiscInfo>,
        wengines: Vec<WeaponInfo>,
        agents: Vec<AgentInfo>,
    ) {
        let maps = IdMaps::get();
        tracker.on_login(1, verified(100));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(discs), maps);
        tracker.on_inventory_event(InventoryEvent::Wengines(wengines), maps);
        tracker.on_inventory_event(InventoryEvent::Agents(agents), maps);
    }

    #[test]
    fn ambiguous_updates_keep_the_last_validated_inventory() {
        for update in [
            SyncUpdate {
                discs: vec![valid_disc(10)],
                removed_discs: vec![10],
                ..Default::default()
            },
            SyncUpdate {
                discs: vec![valid_disc(11)],
                wengines: vec![valid_wengine(20)],
                removed_wengines: vec![20],
                ..Default::default()
            },
            SyncUpdate {
                discs: vec![test_disc(10, 3), valid_disc(10)],
                ..Default::default()
            },
            SyncUpdate {
                agents: vec![test_agent(1021, 20, &[]), valid_agent(1021)],
                ..Default::default()
            },
        ] {
            let mut tracker = LiveTracker::default();
            login(
                &mut tracker,
                vec![valid_disc(10)],
                vec![valid_wengine(20)],
                vec![valid_agent(1021)],
            );
            let good = tracker.last_good().unwrap().clone();
            tracker.drain_events();
            tracker.on_inventory_event(InventoryEvent::Sync(update), IdMaps::get());
            assert_eq!(reason(&tracker), OutOfDateReason::DecodeError);
            assert_eq!(tracker.backup_candidate(), Some(&good));
            assert!(matches!(
                tracker.drain_events().as_slice(),
                [LiveEvent::StatusChanged { .. }]
            ));
        }
    }

    #[test]
    fn a_change_during_play_is_logged_once_and_the_first_inventory_is_not() {
        let sink = LogSink::default();
        let writer = sink.clone();
        // With a single subscriber in the process, tracing lets whichever test
        // thread reaches an event first decide whether it is ever recorded.
        let _second = tracing::Dispatch::new(tracing_subscriber::registry());
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_target(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let agent = |level| AgentInfo {
                level,
                promotion: 1,
                ..valid_agent(1291)
            };
            let mut tracker = LiveTracker::default();
            login(&mut tracker, vec![], vec![], vec![agent(1)]);
            for _ in 0..2 {
                let update = SyncUpdate {
                    agents: vec![agent(10)],
                    ..Default::default()
                };
                tracker.on_inventory_event(InventoryEvent::Sync(update), IdMaps::get());
            }
        });
        let text = sink.text();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("INFO Hugo: Lv. 1 → 10"), "{text}");
    }

    #[test]
    fn repeated_identical_actions_are_unambiguous_and_emit_only_one_change() {
        let mut tracker = LiveTracker::default();
        login(
            &mut tracker,
            vec![valid_disc(10), valid_disc(11)],
            vec![],
            vec![],
        );
        tracker.drain_events();
        let event = InventoryEvent::Sync(SyncUpdate {
            discs: vec![test_disc(10, 3), test_disc(10, 3)],
            removed_discs: vec![11, 11],
            ..Default::default()
        });
        tracker.on_inventory_event(event.clone(), IdMaps::get());
        tracker.on_inventory_event(event, IdMaps::get());
        assert_eq!(tracker.health(), &LiveHealth::Live);
        let events = tracker.drain_events();
        let [LiveEvent::Delta { delta, .. }] = events.as_slice() else {
            panic!("expected one delta: {events:?}")
        };
        assert_eq!(delta.removed_discs, [11]);
        assert_eq!(delta.upserted_discs.len(), 1);
    }

    #[test]
    fn unknown_items_are_told_apart_at_login_and_during_play() {
        let maps = IdMaps::get();
        let new_disc = DiscInfo {
            id: 39941,
            ..valid_disc(11)
        };
        let new_wengine = WeaponInfo {
            id: 14999,
            ..valid_wengine(21)
        };
        let cases = [
            (
                UnknownItem::Agent(9999),
                SyncUpdate {
                    agents: vec![valid_agent(9999)],
                    ..Default::default()
                },
            ),
            (
                UnknownItem::Wengine(14999),
                SyncUpdate {
                    wengines: vec![new_wengine],
                    ..Default::default()
                },
            ),
            (
                UnknownItem::DiscSet(39900),
                SyncUpdate {
                    discs: vec![new_disc],
                    ..Default::default()
                },
            ),
        ];
        for (item, update) in cases {
            let assert_unknown = |tracker: &LiveTracker| {
                assert_eq!(
                    tracker.health(),
                    &LiveHealth::OutOfDate {
                        reason: OutOfDateReason::UnknownItems(UnknownItems::new([item]).unwrap()),
                        detail: format!("This version of ZZZ-Fetcher doesn't know {item} yet"),
                    }
                );
            };

            let mut tracker = LiveTracker::default();
            login(
                &mut tracker,
                update.discs.clone(),
                update.wengines.clone(),
                update.agents.clone(),
            );
            assert_unknown(&tracker);
            assert_eq!(tracker.last_good(), None);

            let mut tracker = LiveTracker::default();
            login(
                &mut tracker,
                vec![valid_disc(10)],
                vec![valid_wengine(20)],
                vec![valid_agent(1021)],
            );
            assert_eq!(tracker.health(), &LiveHealth::Live);
            let good = tracker.last_good().cloned();
            tracker.drain_events();
            tracker.on_inventory_event(InventoryEvent::Sync(update), maps);
            assert_unknown(&tracker);
            assert_eq!(tracker.last_good(), good.as_ref());
            assert!(matches!(
                tracker.drain_events().as_slice(),
                [LiveEvent::StatusChanged { .. }]
            ));

            // A later gap changes nothing the player can fix by logging in.
            tracker.note_capture_loss("gap");
            tracker.note_decode_error("glitch");
            assert_unknown(&tracker);
            assert!(tracker.drain_events().is_empty());
        }
    }

    #[test]
    fn other_causes_keep_their_own_reason() {
        let maps = IdMaps::get();
        let too_high = AgentInfo {
            level: 61,
            ..valid_agent(1021)
        };
        let mut tracker = LiveTracker::default();
        login(&mut tracker, vec![], vec![], vec![too_high.clone()]);
        assert_eq!(reason(&tracker), OutOfDateReason::ValidationError);

        let live = |tracker: &mut LiveTracker| {
            login(tracker, vec![], vec![], vec![valid_agent(1021)]);
            assert_eq!(tracker.health(), &LiveHealth::Live);
        };
        live(&mut tracker);
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                agents: vec![too_high],
                ..Default::default()
            }),
            maps,
        );
        assert_eq!(reason(&tracker), OutOfDateReason::ValidationError);

        live(&mut tracker);
        tracker.note_capture_loss("gap");
        assert_eq!(reason(&tracker), OutOfDateReason::CaptureLoss);
        // Full sections that turn out to hold an unknown item replace the
        // log-in-again advice.
        tracker.on_inventory_event(InventoryEvent::Discs(vec![]), maps);
        tracker.on_inventory_event(InventoryEvent::Wengines(vec![]), maps);
        tracker.on_inventory_event(InventoryEvent::Agents(vec![valid_agent(9999)]), maps);
        assert!(tracker.health().unknown_items().is_some());

        live(&mut tracker);
        tracker.note_decode_error("glitch");
        assert_eq!(reason(&tracker), OutOfDateReason::DecodeError);
    }
}
