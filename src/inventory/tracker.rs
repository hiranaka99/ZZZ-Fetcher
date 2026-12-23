//! Live Import inventory state machine: verified snapshots, change deltas, and staleness tracking.
use crate::assets::IdMaps;
use crate::crypto::session::{AccountIdentity, VerifiedAccount};
use crate::export::{InventoryDelta, ValidatedInventory, validate_inventory};
use crate::inventory::{Inventory, InventoryEvent};
use std::collections::VecDeque;

/// Why the current capture session's live inventory became unreliable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfDateReason {
    CaptureLoss,
    DecodeError,
    ValidationError,
}

impl OutOfDateReason {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CaptureLoss => "capture packet loss",
            Self::DecodeError => "message decode error",
            Self::ValidationError => "inventory validation error",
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
        requires_new_login: bool,
    },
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
}

/// Tracks verified live inventory state across logins, play updates, and capture gaps.
#[derive(Debug, Default)]
pub struct LiveTracker {
    capture_session: u64,
    account: Option<AccountIdentity>,
    health: LiveHealth,
    working: Inventory,
    last_good: Option<ValidatedInventory>,
    events: VecDeque<LiveEvent>,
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

    pub fn drain_events(&mut self) -> Vec<LiveEvent> {
        self.events.drain(..).collect()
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
        self.events.push_back(LiveEvent::StatusChanged {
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

        match event {
            InventoryEvent::Sync(update) => {
                let mut next_working = self.working.clone();
                next_working.apply(InventoryEvent::Sync(update));
                if next_working == self.working {
                    return;
                }
                if !next_working.complete() {
                    self.working = next_working;
                    return;
                }
                match validate_inventory(&next_working, maps) {
                    Ok(validated) => {
                        self.working = next_working;
                        self.publish_validated(verified_account, validated);
                    }
                    Err(err) => {
                        self.mark_out_of_date(OutOfDateReason::ValidationError, err.to_string());
                    }
                }
            }
            section_event @ (InventoryEvent::Discs(_)
            | InventoryEvent::Agents(_)
            | InventoryEvent::Wengines(_)) => {
                self.working.apply(section_event);
                if !self.working.complete() {
                    return;
                }
                match validate_inventory(&self.working, maps) {
                    Ok(validated) => self.publish_validated(verified_account, validated),
                    Err(err) => {
                        self.mark_out_of_date(OutOfDateReason::ValidationError, err.to_string());
                    }
                }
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
                self.last_good = Some(validated);
                self.events.push_back(LiveEvent::Delta {
                    capture_session: self.capture_session,
                    delta,
                });
            }
            return;
        }

        self.last_good = Some(validated.clone());
        self.set_health(LiveHealth::Live);
        self.events.push_back(LiveEvent::Snapshot {
            capture_session: self.capture_session,
            account: verified_account,
            inventory: validated,
        });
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
        self.set_health(LiveHealth::OutOfDate {
            reason,
            detail: detail.into(),
            requires_new_login: true,
        });
    }

    fn set_health(&mut self, next: LiveHealth) {
        if self.health != next {
            self.health = next.clone();
            self.events.push_back(LiveEvent::StatusChanged {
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
    use crate::data::{AgentInfo, AgentSkill, DiscInfo, DiscStat, SyncUpdate, WeaponInfo};

    fn verified(uid: u32) -> AccountIdentity {
        AccountIdentity::Verified(VerifiedAccount {
            region: "Europe".into(),
            uid,
        })
    }

    fn valid_disc(uid: u32) -> DiscInfo {
        DiscInfo {
            lock: None,
            trash: None,
            uid,
            id: 31041,
            level: 0,
            main_stat: DiscStat {
                key: 11103,
                add_value: 0,
            },
            sub_stats: vec![20103, 21103, 12102]
                .into_iter()
                .map(|key| DiscStat { key, add_value: 1 })
                .collect(),
        }
    }

    fn valid_wengine(uid: u32) -> WeaponInfo {
        WeaponInfo {
            lock: None,
            id: 12001,
            uid,
            level: 60,
            phase: 1,
            modification: 5,
        }
    }

    fn valid_agent(id: u32) -> AgentInfo {
        AgentInfo {
            id,
            level: 60,
            promotion: 6,
            weapon_uid: 0,
            mindscape: 0,
            potential: None,
            skills: [0, 1, 2, 3, 5, 6]
                .into_iter()
                .map(|skill_type| AgentSkill {
                    skill_type,
                    level: 1,
                })
                .collect(),
            dressed_equips: vec![],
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
                reason: OutOfDateReason::ValidationError,
                requires_new_login: true,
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
}
