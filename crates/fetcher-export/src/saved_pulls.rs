//! The pulls in the export a run is about to replace.
//!
//! HoYoverse forgets pulls after about six months, so the file is the only
//! place older ones exist. A run therefore carries them over, and a fetch only
//! asks for pulls the file doesn't have yet.

use live_import_contract::account_data::{
    ACCOUNT_DATA_VERSION, AccountData, AgentObtained, Pull, PullHistory, ReadChannel,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

const HOUR: i64 = 3600;
/// HoYoverse promises six months. A channel read this recently can't have lost
/// a pull from the list in the meantime.
const SURELY_LISTED: i64 = 150 * 24 * HOUR;
/// Pulls reach the list about an hour late. Ones this much older than the last
/// read had all arrived by then, so nothing can be missing before them.
const SURELY_ARRIVED: i64 = 6 * HOUR;

/// Every pull of one channel type up to a moment, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelPulls {
    pub read_at: i64,
    pub pulls: Vec<Pull>,
}

/// By channel type.
pub type Channels = BTreeMap<u32, ChannelPulls>;

pub fn to_history(channels: Channels) -> PullHistory {
    PullHistory {
        channels: channels
            .iter()
            .map(|(&kind, channel)| ReadChannel {
                kind,
                read_at: channel.read_at,
            })
            .collect(),
        pulls: channels.into_values().flat_map(|c| c.pulls).collect(),
    }
}

/// Only a completed channel has a read time. Repeated pages may overlap,
/// but the same pull ID cannot describe two different pulls.
pub fn complete_channels(history: PullHistory) -> Option<Channels> {
    let mut channels = Channels::new();
    for channel in history.channels {
        if channel.read_at < 0 || channels.contains_key(&channel.kind) {
            return None;
        }
        channels.insert(
            channel.kind,
            ChannelPulls {
                read_at: channel.read_at,
                pulls: Vec::new(),
            },
        );
    }
    let mut seen = HashMap::new();
    for pull in history.pulls {
        let channel = channels.get_mut(&pull.channel_type)?;
        let id = pull.id_number()?;
        if let Some(previous) = seen.insert(id, pull.clone()) {
            if previous != pull {
                return None;
            }
        } else {
            channel.pulls.push(pull);
        }
    }
    Some(channels)
}

#[derive(Debug)]
pub struct SavedPulls {
    loaded_at: i64,
    /// When each Agent joined, which tells accounts apart without an account ID.
    agents: BTreeMap<u32, i64>,
    channels: Channels,
    /// Every pull ID in the file; `None` if its history can't be read.
    ids: Option<HashSet<String>>,
}

impl SavedPulls {
    /// `None` when there are no pulls at `path` to lose.
    pub fn load(path: &Path, now: i64) -> Option<Self> {
        let unreadable = || {
            Some(Self {
                loaded_at: now,
                agents: BTreeMap::new(),
                channels: Channels::new(),
                ids: None,
            })
        };
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(_) => return unreadable(),
        };
        #[derive(Deserialize)]
        struct Export {
            #[serde(rename = "accountData")]
            account_data: Option<Value>,
        }
        let Ok(export) = serde_json::from_slice::<Export>(&bytes) else {
            // A truncated export can still contain irreplaceable pulls.
            return if bytes
                .windows(b"pullHistory".len())
                .any(|w| w == b"pullHistory")
            {
                unreadable()
            } else {
                None
            };
        };
        let mut data = export.account_data?;
        let raw = data.get("pullHistory")?;
        if data["version"] != ACCOUNT_DATA_VERSION {
            return unreadable();
        }
        let Ok(history) = PullHistory::deserialize(raw) else {
            return unreadable();
        };
        // Account data is open to additions. Do not silently drop fields a
        // newer writer put in the history when replacing its only copy.
        if serde_json::to_value(&history).as_ref().ok() != Some(raw) {
            return unreadable();
        }
        let Some(channels) = complete_channels(history) else {
            return unreadable();
        };
        let agents: Vec<AgentObtained> =
            serde_json::from_value(data["agents"].take()).unwrap_or_default();
        let ids: HashSet<_> = channels
            .values()
            .flat_map(|c| &c.pulls)
            .map(|p| p.id.clone())
            .collect();
        (!ids.is_empty()).then(|| Self {
            loaded_at: now,
            agents: agents.iter().map(|a| (a.id, a.obtained_at)).collect(),
            channels,
            ids: Some(ids),
        })
    }

    /// None means this version cannot read the previous history.
    pub fn pull_count(&self) -> Option<usize> {
        self.ids.as_ref().map(HashSet::len)
    }

    /// Apply the same account and continuity checks to a completed file backup.
    pub fn carry_over(&self, data: &mut AccountData) {
        let fresh = data
            .pull_history
            .take()
            .and_then(complete_channels)
            .unwrap_or_default();
        let agents = data
            .agents
            .as_ref()
            .map(|list| list.iter().map(|a| (a.id, a.obtained_at)).collect());
        let joined = self.join(&fresh, agents.as_ref());
        data.pull_history = (!joined.is_empty()).then(|| to_history(joined));
    }

    fn recent(&self, channel: &ChannelPulls) -> bool {
        (0..=SURELY_LISTED).contains(&self.loaded_at.saturating_sub(channel.read_at))
    }

    /// The pulls at which reading a channel from new to old may stop, because
    /// the file has everything before them.
    pub fn known(&self, channel_type: u32) -> HashSet<&Pull> {
        self.channels
            .get(&channel_type)
            .filter(|channel| self.recent(channel))
            .map(|channel| {
                let arrived = channel.read_at - SURELY_ARRIVED;
                let pulls = channel.pulls.iter();
                pulls.filter(|pull| pull.time <= arrived).collect()
            })
            .unwrap_or_default()
    }

    /// `fresh` completed with the saved pulls, where those are certain to be the
    /// same account's and nothing can be missing in between.
    pub fn join(&self, fresh: &Channels, agents: Option<&BTreeMap<u32, i64>>) -> Channels {
        let mut joined = fresh.clone();
        if !self.can_join(fresh, agents) {
            return joined;
        }
        let oldest_listed = fresh
            .values()
            .flat_map(|channel| &channel.pulls)
            .map(|pull| pull.time)
            .min();
        for (&channel_type, saved) in &self.channels {
            match joined.entry(channel_type) {
                Entry::Vacant(entry) => {
                    entry.insert(saved.clone());
                }
                Entry::Occupied(mut entry) => {
                    if self.recent(saved) || oldest_listed.is_some_and(|time| time <= saved.read_at)
                    {
                        entry.get_mut().add_older(&saved.pulls);
                    }
                }
            }
        }
        joined
    }

    /// Pull IDs are unique across channels. A conflict rules out joining even
    /// when other pulls or the Agents' dates identify the same account.
    fn can_join(&self, fresh: &Channels, agents: Option<&BTreeMap<u32, i64>>) -> bool {
        let saved: HashMap<_, _> = self
            .channels
            .values()
            .flat_map(|c| &c.pulls)
            .map(|pull| (pull.id_number(), pull))
            .collect();
        let mut overlap = false;
        for pull in fresh.values().flat_map(|c| &c.pulls) {
            if let Some(&previous) = saved.get(&pull.id_number()) {
                if previous != pull {
                    return false;
                }
                overlap = true;
            }
        }
        overlap
            || agents.is_some_and(|agents| {
                let mut shared = self
                    .agents
                    .iter()
                    .filter_map(|(id, saved)| Some(agents.get(id)? == saved))
                    .peekable();
                shared.peek().is_some() && shared.all(|same| same)
            })
    }

    /// How many of these the file doesn't have.
    pub fn count_new(&self, channels: &Channels) -> usize {
        channels
            .values()
            .flat_map(|channel| &channel.pulls)
            .filter(|pull| !self.ids.as_ref().is_some_and(|ids| ids.contains(&pull.id)))
            .count()
    }

    /// Before `path` is replaced by a file with `history`: if that would lose a
    /// pull, put a copy of the old file next to it.
    pub fn keep_file_unless_in(
        &self,
        history: Option<&PullHistory>,
        path: &Path,
    ) -> io::Result<Option<PathBuf>> {
        if self.ids.is_some() {
            let written: HashSet<_> = history
                .into_iter()
                .flat_map(|history| &history.pulls)
                .collect();
            if self
                .channels
                .values()
                .flat_map(|c| &c.pulls)
                .all(|p| written.contains(p))
            {
                return Ok(None);
            }
        }
        crate::persist::keep_previous(path, "old-pulls")
    }
}

impl ChannelPulls {
    /// Add those of `pulls` this doesn't have, keeping the order.
    fn add_older(&mut self, pulls: &[Pull]) {
        let have: HashSet<_> = self.pulls.iter().map(|pull| pull.id.clone()).collect();
        let missing = pulls.iter().filter(|pull| !have.contains(&pull.id));
        self.pulls.extend(missing.cloned());
        self.pulls
            .sort_by_key(|pull| std::cmp::Reverse(pull.id_number()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_766_000_000;
    const DAY: i64 = 24 * HOUR;

    fn pull(id: u64, channel_type: u32, time: i64) -> Pull {
        Pull {
            id: id.to_string(),
            channel_type,
            item_id: 1011,
            rank: 3,
            time,
        }
    }

    fn channel(read_at: i64, pulls: &[Pull]) -> ChannelPulls {
        ChannelPulls {
            read_at,
            pulls: pulls.to_vec(),
        }
    }

    fn ids(channels: &Channels, channel_type: u32) -> Vec<&str> {
        let pulls = &channels[&channel_type].pulls;
        pulls.iter().map(|pull| pull.id.as_str()).collect()
    }

    /// An export file in a directory of its own.
    struct Exported(PathBuf);

    impl Exported {
        fn new(name: &str, account_data: &Value) -> Self {
            let dir = std::env::temp_dir().join(format!("zzz-saved-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let export = json!({ "format": "ZOD", "discs": [], "accountData": account_data });
            std::fs::write(dir.join("export.json"), export.to_string()).unwrap();
            Self(dir)
        }

        fn with_pulls(name: &str, channels: Channels) -> Self {
            let history = serde_json::to_value(to_history(channels)).unwrap();
            let agents = json!([{ "id": 1011, "obtainedAt": 5 }, { "id": 1021, "obtainedAt": 9 }]);
            Self::new(
                name,
                &json!({ "version": 1, "agents": agents, "pullHistory": history }),
            )
        }

        fn path(&self) -> PathBuf {
            self.0.join("export.json")
        }

        fn load(&self) -> Option<SavedPulls> {
            SavedPulls::load(&self.path(), NOW)
        }
    }

    impl Drop for Exported {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_saved_history_comes_back_as_it_was() {
        let channels = Channels::from([
            (1, channel(NOW - DAY, &[])),
            (
                2,
                channel(NOW, &[pull(9, 2, NOW - DAY), pull(8, 2, NOW - DAY)]),
            ),
        ]);
        let file = Exported::with_pulls("round-trip", channels.clone());
        let saved = file.load().unwrap();
        assert_eq!(saved.channels, channels);
        assert_eq!(saved.join(&Channels::new(), Some(&saved.agents)), channels);
    }

    #[test]
    fn files_without_pulls_have_nothing_to_keep() {
        assert!(SavedPulls::load(Path::new("no-such-zzz-export.json"), NOW).is_none());
        let file = Exported::new("gear-only", &json!({ "version": 1 }));
        assert!(file.load().is_none());
        std::fs::write(file.path(), "not JSON").unwrap();
        assert!(file.load().is_none());
        std::fs::write(file.path(), r#"{"discs":[]}"#).unwrap();
        assert!(file.load().is_none());
    }

    #[test]
    fn reading_stops_only_at_pulls_the_file_has_everything_before() {
        let settled = pull(1, 2, NOW - 30 * DAY);
        let late = pull(2, 2, NOW - DAY - HOUR);
        let old = pull(3, 3, NOW - 400 * DAY);
        let file = Exported::with_pulls(
            "known",
            Channels::from([
                (2, channel(NOW - DAY, &[late, settled.clone()])),
                (3, channel(NOW - 200 * DAY, &[old])),
            ]),
        );
        let saved = file.load().unwrap();
        assert_eq!(saved.known(2), HashSet::from([&settled]));
        assert!(saved.known(3).is_empty() && saved.known(5).is_empty());
    }

    #[test]
    fn saved_pulls_join_the_same_account_only() {
        let shared = pull(5, 2, NOW - 20 * DAY);
        let file = Exported::with_pulls(
            "account",
            Channels::from([
                (
                    2,
                    channel(NOW - DAY, &[shared.clone(), pull(4, 2, NOW - 300 * DAY)]),
                ),
                (3, channel(NOW - DAY, &[pull(1, 3, NOW - 300 * DAY)])),
            ]),
        );
        let saved = file.load().unwrap();
        let new = pull(6, 2, NOW - HOUR);
        let fresh = |pulls: &[Pull]| Channels::from([(2, channel(NOW, pulls))]);
        let same = BTreeMap::from([(1011, 5), (1021, 9), (1031, 12)]);
        let other = BTreeMap::from([(1011, 5), (1021, 10)]);

        for (pulls, agents) in [
            (vec![new.clone()], Some(&same)),
            (vec![new.clone(), shared.clone()], None),
        ] {
            let joined = saved.join(&fresh(&pulls), agents);
            assert_eq!(ids(&joined, 2), ["6", "5", "4"]);
            assert_eq!(joined[&2].read_at, NOW);
            assert_eq!(ids(&joined, 3), ["1"]);
            assert_eq!(joined[&3].read_at, NOW - DAY);
            assert_eq!(saved.count_new(&joined), 1);
        }
        for agents in [Some(&other), Some(&BTreeMap::new()), None] {
            let alone = fresh(std::slice::from_ref(&new));
            assert_eq!(saved.join(&alone, agents), alone);
            assert!(saved.join(&Channels::new(), agents).is_empty());
        }
    }

    #[test]
    fn conflicting_pull_ids_across_channels_leave_only_the_fresh_history() {
        let file = Exported::with_pulls(
            "cross-channel",
            Channels::from([(3, channel(NOW - DAY, &[pull(7, 3, 10), pull(6, 3, 9)]))]),
        );
        let saved = file.load().unwrap();
        let agents = BTreeMap::from([(1011, 5)]);
        let fresh = Channels::from([(2, channel(NOW, &[pull(7, 2, 10)]))]);
        let joined = saved.join(&fresh, Some(&agents));
        assert_eq!(joined, fresh);
        let copy = saved
            .keep_file_unless_in(Some(&to_history(joined)), &file.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read(copy).unwrap(),
            std::fs::read(file.path()).unwrap()
        );
    }

    #[test]
    fn a_history_too_old_to_continue_is_joined_only_if_the_list_reaches_it() {
        let read_at = NOW - 170 * DAY;
        let file = Exported::with_pulls(
            "gap",
            Channels::from([(2, channel(read_at, &[pull(1, 2, read_at - DAY)]))]),
        );
        let saved = file.load().unwrap();
        let fresh = |oldest| Channels::from([(2, channel(NOW, &[pull(2, 2, oldest)]))]);
        let agents = saved.agents.clone();
        let reaching = saved.join(&fresh(read_at - HOUR), Some(&agents));
        assert_eq!(ids(&reaching, 2), ["2", "1"]);
        let gap = saved.join(&fresh(read_at + HOUR), Some(&agents));
        assert_eq!(ids(&gap, 2), ["2"]);
    }

    #[test]
    fn a_file_is_copied_aside_only_if_a_pull_would_be_lost() {
        let channels = Channels::from([(2, channel(NOW, &[pull(1, 2, NOW - DAY)]))]);
        let file = Exported::with_pulls("aside", channels.clone());
        let saved = file.load().unwrap();
        let path = file.path();
        let kept = to_history(channels);
        assert_eq!(saved.keep_file_unless_in(Some(&kept), &path).unwrap(), None);
        let before = std::fs::read(&path).unwrap();
        for name in ["export-old-pulls.json", "export-old-pulls-2.json"] {
            let copy = saved.keep_file_unless_in(None, &path).unwrap().unwrap();
            assert_eq!(copy.file_name().unwrap(), name);
            assert_eq!(std::fs::read(copy).unwrap(), before);
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_matching_id_does_not_authorize_replacing_a_different_saved_pull() {
        let file = Exported::with_pulls(
            "conflict",
            Channels::from([(2, channel(NOW, &[pull(7, 2, 10)]))]),
        );
        let replacement = to_history(Channels::from([(2, channel(NOW, &[pull(7, 2, 20)]))]));
        let copy = file
            .load()
            .unwrap()
            .keep_file_unless_in(Some(&replacement), &file.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read(copy).unwrap(),
            std::fs::read(file.path()).unwrap()
        );
    }

    #[test]
    fn interrupted_or_ambiguous_histories_are_kept_verbatim_instead_of_joined() {
        let file = Exported::new("interrupted", &json!({}));
        for raw in [
            r#"{"accountData":{"version":1,"pullHistory":{"pulls":["#,
            r#"{"accountData":{"version":1,"pullHistory":{"channels":[{"type":2,"readAt":99}],"pulls":[{"id":"7","channelType":2,"itemId":1011,"rank":3,"time":10,"newField":1}]}}}"#,
            r#"{"accountData":{"version":1,"pullHistory":{"channels":[{"type":2,"readAt":-9223372036854775808}],"pulls":[{"id":"7","channelType":2,"itemId":1011,"rank":3,"time":10}]}}}"#,
            r#"{"accountData":{"version":1,"pullHistory":{"channels":[{"type":2,"readAt":99}],"pulls":[{"id":"7","channelType":2,"itemId":1011,"rank":3,"time":10},{"id":"7","channelType":2,"itemId":1021,"rank":3,"time":10}]}}}"#,
        ] {
            std::fs::write(file.path(), raw).unwrap();
            let saved = file.load().unwrap();
            assert!(saved.known(2).is_empty());
            let replacement = to_history(Channels::from([(2, channel(NOW, &[pull(7, 2, 10)]))]));
            let copy = saved
                .keep_file_unless_in(Some(&replacement), &file.path())
                .unwrap()
                .unwrap();
            assert_eq!(std::fs::read_to_string(copy).unwrap(), raw);
        }
    }

    #[test]
    fn a_history_from_a_newer_version_is_never_overwritten() {
        let file = Exported::new("newer", &json!({ "version": 2, "pullHistory": {} }));
        let saved = file.load().unwrap();
        assert!(saved.known(2).is_empty());
        let copy = saved.keep_file_unless_in(None, &file.path()).unwrap();
        assert!(copy.unwrap().exists());
    }
}
