//! Turns what a Run tracks into Live Import v1 messages, without a transport.
//!
//! Fetcher's WebSocket server and Zenless Companion's Windows service each
//! deliver these messages their own way, so what a message says is decided once, here.
use crate::crypto::session::{
    AccountIdentity as InternalAccount, UnverifiableReason as InternalUnverifiableReason,
    VerifiedAccount as InternalVerified,
};
use crate::export::{
    InventoryDelta, ValidatedAgent, ValidatedDisc, ValidatedInventory, ValidatedWengine,
};
use crate::inventory::{
    LiveEvent, LiveHealth, LiveTracker, OutOfDateReason as InternalOutOfDateReason,
};
use live_import_contract::account_data::AccountData;
use live_import_contract::{
    AccountDataMessage, AccountIdentity, DeltaMessage, OutOfDateReason, PROTOCOL_VERSION,
    SectionDelta, ServerMessage, SessionState, SnapshotMessage, StatusMessage, UnverifiableAccount,
    UnverifiableReason, VerifiedAccount, validate_server_message,
};
use std::collections::HashSet;

/// The state of one Run as Live Import consumers see it.
///
/// Feed it every [`LiveEvent`] in order. It numbers the updates, ignores events
/// from a login that has been replaced, and refuses a change that would not make
/// a valid message.
#[derive(Debug)]
pub struct Projection {
    run_id: String,
    capture_session: u64,
    seq: u64,
    verified_account: Option<InternalVerified>,
    inventory: Option<ValidatedInventory>,
    /// With the capture session it belongs to.
    account_data: Option<(u64, AccountData)>,
    status: StatusMessage,
    needs_update: bool,
}

impl Projection {
    #[must_use]
    pub fn new(run_id: String) -> Self {
        let status = waiting_for_login(&run_id);
        Self {
            run_id,
            capture_session: 0,
            seq: 0,
            verified_account: None,
            inventory: None,
            account_data: None,
            status,
            needs_update: false,
        }
    }

    /// Take in one event and return the validated messages it leads to, in the
    /// order they must be sent. Only `Status` messages are meant for consumers
    /// that don't hold the lease.
    pub fn apply(&mut self, event: LiveEvent) -> Vec<ServerMessage> {
        match event {
            LiveEvent::StatusChanged {
                capture_session,
                account,
                health,
            } => self
                .handle_status_changed(capture_session, account, health)
                .into_iter()
                .collect(),
            LiveEvent::Snapshot {
                capture_session,
                account,
                inventory,
            } => self.handle_snapshot(capture_session, account, inventory),
            LiveEvent::Delta {
                capture_session,
                delta,
            } => self
                .handle_delta(capture_session, delta)
                .into_iter()
                .collect(),
            LiveEvent::AccountData {
                capture_session,
                data,
            } => self
                .handle_account_data(capture_session, *data)
                .into_iter()
                .collect(),
        }
    }

    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    #[must_use]
    pub fn status(&self) -> &StatusMessage {
        &self.status
    }

    /// 0 before the first login.
    #[must_use]
    pub fn capture_session(&self) -> u64 {
        self.capture_session
    }

    /// The sequence number of the latest snapshot or delta, or 0.
    #[must_use]
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The latest out-of-date status came from items this version does not
    /// know, so logging in again won't help.
    #[must_use]
    pub fn needs_update(&self) -> bool {
        self.needs_update
    }

    /// The current inventory for a consumer that joins now, while it is ready.
    /// Every part of it was validated on arrival; the message as a whole was not.
    #[must_use]
    pub fn snapshot(&self) -> Option<ServerMessage> {
        if self.status.state != SessionState::Ready || self.capture_session == 0 || self.seq == 0 {
            return None;
        }
        self.wrap_inventory(self.inventory.as_ref()?)
            .map(ServerMessage::Snapshot)
    }

    /// Everything known about the current account, history included. Validate
    /// it before sending.
    #[must_use]
    pub fn account_data(&self) -> Option<ServerMessage> {
        let (capture_session, data) = self.account_data.as_ref()?;
        (*capture_session == self.capture_session)
            .then(|| self.wrap_account_data(data.clone()))
            .flatten()
    }

    /// The last complete, nonempty inventory of the current login, also after a
    /// gap ended its updates. `tracker` must be the one whose events, all of
    /// them, went through [`Self::apply`].
    #[must_use]
    pub fn backup(&self, tracker: &LiveTracker) -> Option<SnapshotMessage> {
        if self.seq == 0 {
            return None;
        }
        let snapshot = self.wrap_inventory(tracker.backup_candidate()?)?;
        match ServerMessage::Snapshot(snapshot) {
            message if !valid(&message) => None,
            ServerMessage::Snapshot(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    fn wrap_inventory(&self, inventory: &ValidatedInventory) -> Option<SnapshotMessage> {
        Some(snapshot_message(
            &self.run_id,
            self.capture_session,
            self.seq,
            self.verified_account.as_ref()?,
            inventory,
        ))
    }

    fn wrap_account_data(&self, data: AccountData) -> Option<ServerMessage> {
        let account = self.verified_account.as_ref()?;
        Some(ServerMessage::AccountData(AccountDataMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session: self.capture_session,
            account: AccountIdentity::Verified(to_contract_verified(account)),
            data,
        }))
    }

    /// Unlike gear, this can't leave the inventory out of date: each message
    /// has the current state of its parts.
    fn handle_account_data(
        &mut self,
        capture_session: u64,
        data: AccountData,
    ) -> Option<ServerMessage> {
        if capture_session != self.capture_session || self.verified_account.is_none() {
            return None;
        }
        let mut update = data.clone();
        let previous = self.account_data.replace((capture_session, data));
        // The history is most of the message and seldom changes.
        if previous.is_some_and(|(session, previous)| {
            session == capture_session && previous.pull_history == update.pull_history
        }) {
            update.pull_history = None;
        }
        self.wrap_account_data(update).filter(valid)
    }

    fn handle_status_changed(
        &mut self,
        capture_session: u64,
        account: Option<InternalAccount>,
        health: LiveHealth,
    ) -> Option<ServerMessage> {
        match health {
            LiveHealth::WaitingForLogin => {
                self.capture_session = 0;
                self.seq = 0;
                self.verified_account = None;
                self.inventory = None;
                self.change_status(waiting_for_login(&self.run_id))
            }
            LiveHealth::RecoveringKey | LiveHealth::CollectingInventory => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return None;
                }
                if capture_session > self.capture_session {
                    self.capture_session = capture_session;
                    self.seq = 0;
                    self.inventory = None;
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                } else if self.verified_account.is_none() {
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                }
                let contract_account = account
                    .as_ref()
                    .and_then(InternalAccount::verified)
                    .or(self.verified_account.as_ref())
                    .map(|acc| AccountIdentity::Verified(to_contract_verified(acc)));
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::CapturingInitialInventory,
                    account: contract_account,
                    latest_seq: None,
                    reason: None,
                    message: None,
                    requires_new_login: None,
                };
                self.change_status(next_status)
            }
            LiveHealth::Live => {
                // `Ready` is emitted only once `LiveEvent::Snapshot` assigns `seq >= 1`.
                None
            }
            LiveHealth::UnverifiableAccount => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return None;
                }
                self.capture_session = capture_session;
                self.seq = 0;
                self.verified_account = None;
                self.inventory = None;
                let contract_account = match account {
                    Some(InternalAccount::Unverifiable { reason, message }) => {
                        let non_empty = if message.trim().is_empty() {
                            "Login response could not be verified.".to_owned()
                        } else {
                            message
                        };
                        AccountIdentity::Unverifiable(UnverifiableAccount {
                            reason: map_unverifiable_reason(reason),
                            message: non_empty,
                        })
                    }
                    _ => AccountIdentity::Unverifiable(UnverifiableAccount {
                        reason: UnverifiableReason::MissingAccountUid,
                        message: "Login response did not contain a verified account UID."
                            .to_owned(),
                    }),
                };
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::UnverifiableAccount,
                    account: Some(contract_account),
                    latest_seq: None,
                    reason: None,
                    message: None,
                    requires_new_login: Some(true),
                };
                self.change_status(next_status)
            }
            LiveHealth::OutOfDate { reason, detail } => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return None;
                }
                if capture_session > self.capture_session {
                    self.capture_session = capture_session;
                    self.seq = 0;
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                }
                self.inventory = None;
                self.needs_update = matches!(reason, InternalOutOfDateReason::UnknownItems(_));
                let mapped_reason = match reason {
                    InternalOutOfDateReason::CaptureLoss => OutOfDateReason::PacketLoss,
                    InternalOutOfDateReason::DecodeError => OutOfDateReason::DecodeError,
                    // The contract has no reason for unknown items; the
                    // message names them.
                    InternalOutOfDateReason::ValidationError
                    | InternalOutOfDateReason::UnknownItems(_) => {
                        if self.seq > 0 {
                            OutOfDateReason::DecodeError
                        } else {
                            OutOfDateReason::IncompleteInitialInventory
                        }
                    }
                };
                let message = if detail.trim().is_empty() {
                    "Capture became out of date; log in again for a fresh validated snapshot."
                        .to_owned()
                } else {
                    detail
                };
                let contract_account = account
                    .as_ref()
                    .map(to_contract_account)
                    .or_else(|| self.status.account.clone());
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::OutOfDate,
                    account: contract_account,
                    latest_seq: (self.seq > 0).then_some(self.seq),
                    reason: Some(mapped_reason),
                    message: Some(message),
                    requires_new_login: Some(true),
                };
                self.change_status(next_status)
            }
        }
    }

    fn change_status(&mut self, next_status: StatusMessage) -> Option<ServerMessage> {
        if self.status == next_status {
            return None;
        }
        let message = ServerMessage::Status(next_status.clone());
        if !valid(&message) {
            return None;
        }
        self.status = next_status;
        Some(message)
    }

    fn handle_snapshot(
        &mut self,
        capture_session: u64,
        account: InternalVerified,
        inventory: ValidatedInventory,
    ) -> Vec<ServerMessage> {
        if capture_session == 0 || capture_session < self.capture_session {
            return Vec::new();
        }
        let next_seq = if capture_session > self.capture_session {
            1
        } else {
            self.seq + 1
        };
        let next_status = StatusMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session,
            state: SessionState::Ready,
            account: Some(AccountIdentity::Verified(to_contract_verified(&account))),
            latest_seq: Some(next_seq),
            reason: None,
            message: None,
            requires_new_login: None,
        };
        let status = ServerMessage::Status(next_status.clone());
        let snapshot = ServerMessage::Snapshot(snapshot_message(
            &self.run_id,
            capture_session,
            next_seq,
            &account,
            &inventory,
        ));
        if !valid(&status) || !valid(&snapshot) {
            return Vec::new();
        }

        self.capture_session = capture_session;
        self.seq = next_seq;
        self.verified_account = Some(account);
        self.inventory = Some(inventory);
        self.status = next_status;
        vec![status, snapshot]
    }

    fn handle_delta(
        &mut self,
        capture_session: u64,
        delta: InventoryDelta,
    ) -> Option<ServerMessage> {
        if capture_session != self.capture_session
            || self.status.state != SessionState::Ready
            || delta.is_empty()
        {
            return None;
        }
        let account = self.verified_account.as_ref()?;
        let current_inventory = self.inventory.as_mut()?;

        let base_seq = self.seq;
        if base_seq == 0 {
            return None;
        }
        let next_seq = base_seq + 1;

        let contract_account = AccountIdentity::Verified(to_contract_verified(account));
        let message = ServerMessage::Delta(DeltaMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session,
            base_seq,
            seq: next_seq,
            account: contract_account,
            discs: SectionDelta {
                upsert: delta
                    .upserted_discs
                    .iter()
                    .cloned()
                    .map(ValidatedDisc::into_live)
                    .collect(),
                remove: delta
                    .removed_discs
                    .iter()
                    .map(|uid| format!("disc:{uid}"))
                    .collect(),
            },
            wengines: SectionDelta {
                upsert: delta
                    .upserted_wengines
                    .iter()
                    .cloned()
                    .map(ValidatedWengine::into_live)
                    .collect(),
                remove: delta
                    .removed_wengines
                    .iter()
                    .map(|uid| format!("wengine:{uid}"))
                    .collect(),
            },
            agents: SectionDelta {
                upsert: delta
                    .upserted_agents
                    .iter()
                    .cloned()
                    .map(ValidatedAgent::into_live)
                    .collect(),
                remove: delta.removed_agents.clone(),
            },
        });
        if !valid(&message) {
            return None;
        }

        apply_delta(current_inventory, delta);
        self.seq = next_seq;
        self.status.latest_seq = Some(next_seq);
        Some(message)
    }
}

fn valid(message: &ServerMessage) -> bool {
    let result = validate_server_message(message);
    if result.is_err() {
        let kind = match message {
            ServerMessage::Status(_) => "status transition",
            ServerMessage::Snapshot(_) => "snapshot",
            ServerMessage::Delta(_) => "delta",
            _ => "message",
        };
        tracing::error!("invalid {kind} suppressed");
    }
    result.is_ok()
}

/// An inventory as the v1 message for one login and sequence number.
fn snapshot_message(
    run_id: &str,
    capture_session: u64,
    seq: u64,
    account: &InternalVerified,
    inventory: &ValidatedInventory,
) -> SnapshotMessage {
    SnapshotMessage {
        protocol_version: PROTOCOL_VERSION,
        run_id: run_id.to_owned(),
        capture_session,
        seq,
        account: AccountIdentity::Verified(to_contract_verified(account)),
        discs: inventory
            .discs
            .values()
            .cloned()
            .map(ValidatedDisc::into_live)
            .collect(),
        wengines: inventory
            .wengines
            .values()
            .cloned()
            .map(ValidatedWengine::into_live)
            .collect(),
        agents: inventory
            .agents
            .values()
            .cloned()
            .map(ValidatedAgent::into_live)
            .collect(),
    }
}

fn waiting_for_login(run_id: &str) -> StatusMessage {
    StatusMessage {
        protocol_version: PROTOCOL_VERSION,
        run_id: run_id.to_owned(),
        capture_session: 0,
        state: SessionState::WaitingForLogin,
        account: None,
        latest_seq: None,
        reason: None,
        message: None,
        requires_new_login: None,
    }
}

fn apply_delta(inventory: &mut ValidatedInventory, delta: InventoryDelta) {
    for disc in delta.upserted_discs {
        inventory.discs.insert(disc.uid, disc);
    }
    for uid in &delta.removed_discs {
        inventory.discs.remove(uid);
    }
    for wengine in delta.upserted_wengines {
        inventory.wengines.insert(wengine.uid, wengine);
    }
    for uid in &delta.removed_wengines {
        inventory.wengines.remove(uid);
    }
    for agent in delta.upserted_agents {
        inventory.agents.insert(agent.game_id, agent);
    }
    if !delta.removed_agents.is_empty() {
        let removed: HashSet<&str> = delta.removed_agents.iter().map(String::as_str).collect();
        inventory
            .agents
            .retain(|_, agent| !removed.contains(agent.key.as_str()));
    }
}

fn to_contract_verified(account: &InternalVerified) -> VerifiedAccount {
    VerifiedAccount {
        id: account.id(),
        region: account.region.clone(),
        uid: account.uid,
    }
}

fn map_unverifiable_reason(reason: InternalUnverifiableReason) -> UnverifiableReason {
    match reason {
        InternalUnverifiableReason::MissingAccountUid => UnverifiableReason::MissingAccountUid,
        InternalUnverifiableReason::FallbackLoginCommand => {
            UnverifiableReason::FallbackLoginCommand
        }
        InternalUnverifiableReason::ProtocolMismatch => UnverifiableReason::ProtocolMismatch,
    }
}

fn to_contract_account(account: &InternalAccount) -> AccountIdentity {
    match account {
        InternalAccount::Verified(verified) => {
            AccountIdentity::Verified(to_contract_verified(verified))
        }
        InternalAccount::Unverifiable { reason, message } => {
            AccountIdentity::Unverifiable(UnverifiableAccount {
                reason: map_unverifiable_reason(*reason),
                message: if message.trim().is_empty() {
                    "Account identity could not be verified.".to_owned()
                } else {
                    message.clone()
                },
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::IdMaps;
    use crate::data::SyncUpdate;
    use crate::inventory::InventoryEvent;
    use crate::testutil::{test_agent, test_disc, test_wengine};
    use live_import_contract::validate_server_message;

    /// A game whose tracker feeds a projection, as a Run does.
    struct Game {
        tracker: LiveTracker,
        projection: Projection,
    }

    impl Game {
        fn new() -> Self {
            Self {
                tracker: LiveTracker::default(),
                projection: Projection::new("run-1".into()),
            }
        }

        fn log_in(&mut self, capture_session: u64, uid: u32) -> Vec<ServerMessage> {
            self.tracker.on_login(
                capture_session,
                InternalAccount::Verified(InternalVerified {
                    region: "Europe".into(),
                    uid,
                }),
            );
            self.tracker.on_key_ready();
            self.publish()
        }

        fn receive_inventory(&mut self, agent: u32) -> Vec<ServerMessage> {
            for event in [
                InventoryEvent::Discs(vec![test_disc(10, 0), test_disc(11, 0)]),
                InventoryEvent::Wengines(vec![test_wengine(20, 60, 5)]),
                InventoryEvent::Agents(vec![test_agent(agent, 20, &[10])]),
            ] {
                self.tracker.on_inventory_event(event, IdMaps::get());
            }
            self.publish()
        }

        fn sync(&mut self, update: SyncUpdate) -> Vec<ServerMessage> {
            self.tracker
                .on_inventory_event(InventoryEvent::Sync(update), IdMaps::get());
            self.publish()
        }

        fn publish(&mut self) -> Vec<ServerMessage> {
            let messages: Vec<_> = self
                .tracker
                .drain_events()
                .into_iter()
                .flat_map(|event| self.projection.apply(event))
                .collect();
            for message in &messages {
                validate_server_message(message).unwrap();
            }
            messages
        }
    }

    fn disc_ids(snapshot: &SnapshotMessage) -> Vec<&str> {
        snapshot.discs.iter().map(|disc| disc.id.as_str()).collect()
    }

    #[test]
    fn a_login_becomes_a_ready_status_then_a_snapshot_then_numbered_deltas() {
        let mut game = Game::new();
        assert_eq!(
            game.projection.status().state,
            SessionState::WaitingForLogin
        );
        assert!(game.projection.snapshot().is_none());

        let messages = game.log_in(1, 100);
        assert!(messages.iter().all(|message| matches!(
            message,
            ServerMessage::Status(status)
                if status.state == SessionState::CapturingInitialInventory
        )));
        assert!(!messages.is_empty());

        let messages = game.receive_inventory(1021);
        let [
            ServerMessage::Status(status),
            ServerMessage::Snapshot(snapshot),
        ] = messages.as_slice()
        else {
            panic!("expected a status, then a snapshot: {messages:?}");
        };
        assert_eq!(
            (status.state, status.latest_seq),
            (SessionState::Ready, Some(1))
        );
        assert_eq!((snapshot.run_id.as_str(), snapshot.seq), ("run-1", 1));
        assert_eq!(disc_ids(snapshot), ["disc:10", "disc:11"]);

        let messages = game.sync(SyncUpdate {
            removed_discs: vec![11],
            ..SyncUpdate::default()
        });
        let [ServerMessage::Delta(delta)] = messages.as_slice() else {
            panic!("expected one delta: {messages:?}");
        };
        assert_eq!((delta.base_seq, delta.seq), (1, 2));
        assert_eq!(delta.discs.remove, ["disc:11"]);

        // A consumer that joins now gets the current state, not the first one.
        assert_eq!(game.projection.status().latest_seq, Some(2));
        let Some(ServerMessage::Snapshot(current)) = game.projection.snapshot() else {
            panic!("expected a current snapshot");
        };
        assert_eq!(current.seq, 2);
        assert_eq!(disc_ids(&current), ["disc:10"]);
    }

    #[test]
    fn a_new_login_restarts_the_sequence_and_late_events_from_the_old_one_are_ignored() {
        let mut game = Game::new();
        game.log_in(1, 100);
        game.receive_inventory(1021);
        game.tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                removed_discs: vec![11],
                ..SyncUpdate::default()
            }),
            IdMaps::get(),
        );
        let late = game.tracker.drain_events();
        assert!(!late.is_empty());

        game.log_in(2, 200);
        assert!(game.projection.snapshot().is_none());
        for event in late {
            assert_eq!(game.projection.apply(event), []);
        }
        let messages = game.receive_inventory(1021);
        let Some(ServerMessage::Snapshot(snapshot)) = messages.last() else {
            panic!("expected a snapshot: {messages:?}");
        };
        assert_eq!((snapshot.capture_session, snapshot.seq), (2, 1));
    }

    fn account_data(level: u32, pulls: bool) -> AccountData {
        let mut data = serde_json::json!({
            "version": live_import_contract::account_data::ACCOUNT_DATA_VERSION,
            "gameVersion": "3.4",
            "updatedAt": 1_766_000_000,
            "interKnotLevel": level,
        });
        if pulls {
            data["pullHistory"] = serde_json::json!({
                "channels": [{ "type": 1, "readAt": 1_766_000_000 }],
                "pulls": [],
            });
        }
        serde_json::from_value(data).unwrap()
    }

    #[test]
    fn account_data_belongs_to_one_verified_login_and_repeats_no_unchanged_history() {
        let mut game = Game::new();
        let event = |level| LiveEvent::AccountData {
            capture_session: 1,
            data: Box::new(account_data(level, true)),
        };
        assert_eq!(game.projection.apply(event(1)), []);
        assert!(game.projection.account_data().is_none());

        game.log_in(1, 100);
        let history = |messages: &[ServerMessage]| {
            let [ServerMessage::AccountData(message)] = messages else {
                panic!("expected account data: {messages:?}");
            };
            validate_server_message(&messages[0]).unwrap();
            (
                message.data.inter_knot_level,
                message.data.pull_history.is_some(),
            )
        };
        assert_eq!(history(&game.projection.apply(event(1))), (Some(1), true));
        assert_eq!(history(&game.projection.apply(event(2))), (Some(2), false));
        // A consumer that joins later still needs the whole history.
        let current = game.projection.account_data().unwrap();
        assert_eq!(history(&[current]), (Some(2), true));

        game.log_in(2, 200);
        assert!(game.projection.account_data().is_none());
        assert_eq!(game.projection.apply(event(3)), []);
    }

    #[test]
    fn a_gap_ends_updates_but_keeps_the_last_complete_inventory_as_a_backup() {
        let mut game = Game::new();
        game.log_in(1, 100);
        game.receive_inventory(1021);
        game.sync(SyncUpdate {
            removed_discs: vec![11],
            ..SyncUpdate::default()
        });

        game.tracker.note_capture_loss("missed packets");
        let messages = game.publish();
        let [ServerMessage::Status(status)] = messages.as_slice() else {
            panic!("expected one status: {messages:?}");
        };
        assert_eq!(status.state, SessionState::OutOfDate);
        assert_eq!(status.reason, Some(OutOfDateReason::PacketLoss));
        assert!(!game.projection.needs_update());
        assert!(game.projection.snapshot().is_none());

        let backup = game.projection.backup(&game.tracker).unwrap();
        assert_eq!((backup.capture_session, backup.seq), (1, 2));
        assert_eq!(disc_ids(&backup), ["disc:10"]);
        assert_eq!(Some(&backup.account), status.account.as_ref());

        // The next login must not offer the previous player's gear.
        game.log_in(2, 200);
        assert!(game.projection.backup(&game.tracker).is_none());
    }

    #[test]
    fn an_unknown_agent_asks_for_an_app_update_until_a_later_login_works() {
        let mut game = Game::new();
        game.log_in(1, 100);
        game.receive_inventory(9999);
        assert_eq!(game.projection.status().state, SessionState::OutOfDate);
        assert!(game.projection.needs_update());
        assert!(game.projection.backup(&game.tracker).is_none());

        game.log_in(2, 100);
        game.tracker.note_capture_loss("missed packets");
        game.publish();
        assert!(!game.projection.needs_update());
    }
}
