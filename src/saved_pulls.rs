//! The pulls in the export a run is about to replace.
//!
//! HoYoverse forgets pulls after about six months, so the file is the only
//! place older ones exist. A run therefore carries them over, and a fetch only
//! asks for pulls the file doesn't have yet.

use crate::account_data::{ACCOUNT_DATA_VERSION, AgentObtained, PullHistory, ReadChannel};
use crate::pull_history::Pull;
use serde::Deserialize;
use serde_json::Value;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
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

fn from_history(history: PullHistory) -> Channels {
    let mut channels: Channels = history
        .channels
        .iter()
        .map(|channel| {
            let pulls = ChannelPulls {
                read_at: channel.read_at,
                pulls: Vec::new(),
            };
            (channel.kind, pulls)
        })
        .collect();
    for pull in history.pulls {
        if let Some(channel) = channels.get_mut(&pull.channel_type) {
            channel.pulls.push(pull);
        }
    }
    channels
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
            tracing::info!("the pulls in the previous export can't be read by this version");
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
        let export: Export = serde_json::from_slice(&bytes).ok()?;
        let mut data = export.account_data?;
        let history = data.get_mut("pullHistory").map(Value::take)?;
        if data["version"] != ACCOUNT_DATA_VERSION {
            return unreadable();
        }
        let Ok(history) = serde_json::from_value::<PullHistory>(history) else {
            return unreadable();
        };
        if history.pulls.iter().any(|pull| pull.id_number().is_none()) {
            return unreadable();
        }
        let agents: Vec<AgentObtained> =
            serde_json::from_value(data["agents"].take()).unwrap_or_default();
        let ids: HashSet<_> = history.pulls.iter().map(|pull| pull.id.clone()).collect();
        tracing::info!("the previous export has {} pulls", ids.len());
        (!ids.is_empty()).then(|| Self {
            loaded_at: now,
            agents: agents.iter().map(|a| (a.id, a.obtained_at)).collect(),
            channels: from_history(history),
            ids: Some(ids),
        })
    }

    fn recent(&self, channel: &ChannelPulls) -> bool {
        self.loaded_at - channel.read_at <= SURELY_LISTED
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
        if !self.same_account(fresh, agents) {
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

    /// One pull or the Agents' dates in common. A pull's ID is never reused, and
    /// two accounts don't get the same Agents in the same seconds.
    fn same_account(&self, fresh: &Channels, agents: Option<&BTreeMap<u32, i64>>) -> bool {
        let same_agents = agents.is_some_and(|agents| {
            let mut shared = self
                .agents
                .iter()
                .filter_map(|(id, saved)| Some(agents.get(id)? == saved))
                .peekable();
            shared.peek().is_some() && shared.all(|same| same)
        });
        same_agents || {
            let saved: HashSet<_> = self.channels.values().flat_map(|c| &c.pulls).collect();
            fresh
                .values()
                .flat_map(|channel| &channel.pulls)
                .any(|pull| saved.contains(pull))
        }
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
        if let Some(ids) = &self.ids {
            let written: HashSet<_> = history
                .into_iter()
                .flat_map(|history| &history.pulls)
                .map(|pull| pull.id.as_str())
                .collect();
            if ids.iter().all(|id| written.contains(id.as_str())) {
                return Ok(None);
            }
        }
        let mut old = match File::open(path) {
            Ok(file) => file,
            // Moved away during the capture, so nothing is replaced.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        for number in 1_u32.. {
            let suffix = if number == 1 {
                String::new()
            } else {
                format!("-{number}")
            };
            let copy = path.with_file_name(format!("{stem}-old-pulls{suffix}.json"));
            match File::create_new(&copy) {
                Ok(mut file) => {
                    let copied = io::copy(&mut old, &mut file).and_then(|_| file.sync_all());
                    drop(file);
                    if let Err(error) = copied {
                        let _ = std::fs::remove_file(&copy);
                        return Err(error);
                    }
                    return Ok(Some(copy));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        unreachable!("a free number exists")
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
    fn a_history_from_a_newer_version_is_never_overwritten() {
        let file = Exported::new("newer", &json!({ "version": 2, "pullHistory": {} }));
        let saved = file.load().unwrap();
        assert!(saved.known(2).is_empty());
        let copy = saved.keep_file_unless_in(None, &file.path()).unwrap();
        assert!(copy.unwrap().exists());
    }
}
