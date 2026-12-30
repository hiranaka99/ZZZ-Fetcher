//! What a live update changed, in words for the log.
use crate::assets::display_name;
use crate::export::{
    RarityCounts, ValidatedAgent, ValidatedDisc, ValidatedInventory, ValidatedWengine,
};
use live_import_contract::{Rarity, Slot};
use std::collections::{BTreeMap, BTreeSet};

/// More new or removed items than this share one line.
const NAMED: usize = 3;

/// One line for each thing that happened between two inventories of the same
/// login. Lock and discard marks are left out: they are bookkeeping.
pub fn describe(before: &ValidatedInventory, after: &ValidatedInventory) -> Vec<String> {
    let mut lines = Vec::new();
    for (id, agent) in &after.agents {
        let name = display_name(&agent.key);
        match before.agents.get(id) {
            None => lines.push(format!("New Agent: {name}")),
            Some(old) => line(&mut lines, &name, agent_steps(old, agent)),
        }
    }

    let engine_item =
        |engine: &ValidatedWengine| (display_name(&engine.key).into_owned(), engine.rarity);
    let gained = only_in(&after.wengines, &before.wengines).map(engine_item);
    let removed = only_in(&before.wengines, &after.wengines).map(engine_item);
    items(&mut lines, "New", "W-Engine", gained.collect());
    for (uid, engine) in &after.wengines {
        if let Some(old) = before.wengines.get(uid) {
            let mut steps = Vec::new();
            step(&mut steps, "Lv.", old.level, engine.level);
            step(
                &mut steps,
                "level cap",
                level_cap(old.modification),
                level_cap(engine.modification),
            );
            step(&mut steps, "Phase", old.phase, engine.phase);
            line(&mut lines, &display_name(&engine.key), steps);
        }
    }
    items(&mut lines, "Removed", "W-Engine", removed.collect());

    let disc_item = |disc: &ValidatedDisc| (disc_name(disc), Some(disc.rarity));
    let gained = only_in(&after.discs, &before.discs).map(disc_item);
    let removed = only_in(&before.discs, &after.discs).map(disc_item);
    items(&mut lines, "New", "Drive Disc", gained.collect());
    for (uid, disc) in &after.discs {
        if let Some(old) = before.discs.get(uid) {
            let mut steps = Vec::new();
            step(&mut steps, "Lv.", old.level, disc.level);
            if steps.is_empty()
                && (old.main_stat_key != disc.main_stat_key || old.substats != disc.substats)
            {
                steps.push("stats changed".to_owned());
            }
            line(&mut lines, &disc_name(disc), steps);
        }
    }
    items(&mut lines, "Removed", "Drive Disc", removed.collect());

    equipment(&mut lines, before, after);
    lines
}

fn only_in<'a, T>(
    these: &'a BTreeMap<u32, T>,
    those: &'a BTreeMap<u32, T>,
) -> impl Iterator<Item = &'a T> {
    these
        .iter()
        .filter(|(uid, _)| !those.contains_key(uid))
        .map(|(_, item)| item)
}

fn line(lines: &mut Vec<String>, name: &str, steps: Vec<String>) {
    if !steps.is_empty() {
        lines.push(format!("{name}: {}", steps.join(", ")));
    }
}

fn step(steps: &mut Vec<String>, what: &str, old: u8, new: u8) {
    if old != new {
        steps.push(format!("{what} {old} → {new}"));
    }
}

/// The highest level a promotion allows, which is how the game shows it.
fn level_cap(promotion: u8) -> u8 {
    promotion * 10 + 10
}

fn agent_steps(old: &ValidatedAgent, new: &ValidatedAgent) -> Vec<String> {
    let mut steps = Vec::new();
    step(&mut steps, "Lv.", old.level, new.level);
    step(
        &mut steps,
        "level cap",
        level_cap(old.promotion),
        level_cap(new.promotion),
    );
    step(&mut steps, "Basic Attack", old.basic, new.basic);
    step(&mut steps, "Dodge", old.dodge, new.dodge);
    step(&mut steps, "Assist", old.assist, new.assist);
    step(&mut steps, "Special Attack", old.special, new.special);
    step(&mut steps, "Chain Attack", old.chain, new.chain);
    if old.core != new.core {
        // The game letters the enhancements of the core skill A to F.
        steps.push(match new.core {
            1..=6 => format!("Core Skill {}", char::from(b'A' + new.core - 1)),
            _ => "Core Skill reset".to_owned(),
        });
    }
    step(&mut steps, "Mindscape", old.mindscape, new.mindscape);
    if let (Some(old), Some(new)) = (old.potential, new.potential) {
        step(&mut steps, "Potential", old, new);
    }
    steps
}

/// "Woodpecker Electro [4]", the way the game writes a disc and its slot.
fn disc_name(disc: &ValidatedDisc) -> String {
    format!(
        "{} [{}]",
        display_name(&disc.set_key),
        slot_number(disc.slot_key)
    )
}

fn slot_number(slot: Slot) -> u8 {
    match slot {
        Slot::One => 1,
        Slot::Two => 2,
        Slot::Three => 3,
        Slot::Four => 4,
        Slot::Five => 5,
        Slot::Six => 6,
    }
}

/// Name a few items, and only count many.
fn items(lines: &mut Vec<String>, verb: &str, noun: &str, items: Vec<(String, Option<Rarity>)>) {
    if items.len() <= NAMED {
        for (name, rarity) in items {
            let rank = rarity.map_or(String::new(), |rarity| format!(" ({rarity:?}-Rank)"));
            lines.push(format!("{verb} {noun}: {name}{rank}"));
        }
        return;
    }
    let ranks = RarityCounts::of(items.iter().map(|(_, rarity)| *rarity)).map(|counts| {
        [("S", counts.s), ("A", counts.a), ("B", counts.b)]
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(rank, count)| format!("{rank} {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    });
    let ranks = ranks.map_or(String::new(), |ranks| format!(" ({ranks})"));
    lines.push(format!("{verb} {noun}s: {}{ranks}", items.len()));
}

/// An item and where it was and is worn. A W-Engine has no slot.
struct Worn<'a> {
    slot: Option<Slot>,
    name: String,
    old: &'a str,
    new: &'a str,
}

/// Who put on or took off what. An item that only made room for another one is
/// not mentioned.
fn equipment(lines: &mut Vec<String>, before: &ValidatedInventory, after: &ValidatedInventory) {
    let engines = after.wengines.iter().map(|(uid, engine)| Worn {
        slot: None,
        name: display_name(&engine.key).into_owned(),
        old: before
            .wengines
            .get(uid)
            .map_or("", |old| old.location.as_str()),
        new: &engine.location,
    });
    let discs = after.discs.iter().map(|(uid, disc)| Worn {
        slot: Some(disc.slot_key),
        name: disc_name(disc),
        old: before
            .discs
            .get(uid)
            .map_or("", |old| old.location.as_str()),
        new: &disc.location,
    });
    let moved: Vec<_> = engines
        .chain(discs)
        .filter(|item| item.old != item.new)
        .collect();
    let filled: BTreeSet<_> = moved
        .iter()
        .filter(|item| !item.new.is_empty())
        .map(|item| (item.new, item.slot))
        .collect();
    let mut on: BTreeMap<&str, Vec<&Worn>> = BTreeMap::new();
    let mut off: BTreeMap<&str, Vec<&Worn>> = BTreeMap::new();
    for item in &moved {
        if !item.new.is_empty() {
            on.entry(item.new).or_default().push(item);
        } else if !filled.contains(&(item.old, item.slot)) {
            off.entry(item.old).or_default().push(item);
        }
    }
    for (verb, by_agent) in [("equipped", on), ("unequipped", off)] {
        for (agent, items) in by_agent {
            lines.push(format!(
                "{} {verb} {}",
                display_name(agent),
                worn_names(&items)
            ));
        }
    }
}

/// "Deep Sea Visitor and 6 Drive Discs"
fn worn_names(items: &[&Worn]) -> String {
    let (engines, discs): (Vec<&Worn>, Vec<&Worn>) =
        items.iter().partition(|item| item.slot.is_none());
    let mut names: Vec<_> = engines.into_iter().map(|item| item.name.clone()).collect();
    match discs.as_slice() {
        [] => {}
        [disc] => names.push(disc.name.clone()),
        discs => names.push(format!("{} Drive Discs", discs.len())),
    }
    names.join(" and ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::IdMaps;
    use crate::data::{AgentInfo, DiscInfo, WeaponInfo};
    use crate::export::validate_inventory;
    use crate::inventory::Inventory;
    use crate::testutil::{test_agent, test_disc, test_wengine};

    fn inventory(
        agents: &[AgentInfo],
        discs: &[DiscInfo],
        wengines: &[WeaponInfo],
    ) -> ValidatedInventory {
        let inventory = Inventory {
            agents: Some(agents.iter().map(|a| (a.id, a.clone())).collect()),
            discs: Some(discs.iter().map(|d| (d.uid, d.clone())).collect()),
            wengines: Some(wengines.iter().map(|w| (w.uid, w.clone())).collect()),
        };
        validate_inventory(&inventory, IdMaps::get()).expect("valid test inventory")
    }

    /// Hugo, with nothing equipped.
    fn hugo(level: u32, promotion: u32) -> AgentInfo {
        AgentInfo {
            level,
            promotion,
            ..test_agent(1291, 0, &[])
        }
    }

    #[test]
    fn an_agent_that_levels_up_is_named_with_every_step() {
        let before = inventory(&[hugo(1, 1)], &[], &[]);
        let after = inventory(&[hugo(10, 1)], &[], &[]);
        assert_eq!(describe(&before, &after), ["Hugo: Lv. 1 → 10"]);
        assert!(describe(&after, &after).is_empty());

        let mut raised = hugo(10, 2);
        raised.mindscape += 1;
        let raised = inventory(&[raised, test_agent(1021, 0, &[])], &[], &[]);
        assert_eq!(
            describe(&after, &raised),
            [
                "New Agent: Nekomata",
                "Hugo: level cap 10 → 20, Mindscape 3 → 4",
            ]
        );

        let mut enhanced = test_agent(1291, 0, &[]);
        let maxed = inventory(&[enhanced.clone()], &[], &[]);
        let core = enhanced
            .skills
            .iter_mut()
            .find(|skill| skill.skill_type == 5);
        core.unwrap().level = 3;
        enhanced.skills[0].level = 11;
        let enhanced = inventory(&[enhanced], &[], &[]);
        assert_eq!(
            describe(&maxed, &enhanced),
            ["Hugo: Basic Attack 1 → 11, Core Skill B"]
        );
    }

    #[test]
    fn gear_is_named_until_there_is_too_much_of_it() {
        let engine = |uid, level, modification| test_wengine(uid, level, modification);
        let before = inventory(&[], &[test_disc(1, 0)], &[engine(1, 10, 0)]);
        let after = inventory(
            &[],
            &[test_disc(1, 3), test_disc(2, 0)],
            &[engine(1, 20, 1), engine(2, 1, 0)],
        );
        let disc = disc_name(&after.discs[&1]);
        assert_eq!(
            describe(&before, &after),
            [
                "New W-Engine: [Lunar] Pleniluna (B-Rank)".to_owned(),
                "[Lunar] Pleniluna: Lv. 10 → 20, level cap 10 → 20".to_owned(),
                format!("New Drive Disc: {disc} (S-Rank)"),
                format!("{disc}: Lv. 0 → 3"),
            ]
        );
        let discs: Vec<_> = (0..40).map(|uid| test_disc(uid, 0)).collect();
        let many = inventory(&[], &discs, &[]);
        let none = inventory(&[], &[], &[]);
        assert_eq!(describe(&none, &many), ["New Drive Discs: 40 (S 40)"]);
        assert_eq!(describe(&many, &none), ["Removed Drive Discs: 40 (S 40)"]);
    }

    #[test]
    fn locks_are_not_news() {
        let before = inventory(&[], &[test_disc(1, 0)], &[test_wengine(1, 60, 5)]);
        let mut after = before.clone();
        after.discs.get_mut(&1).unwrap().lock = Some(true);
        after.wengines.get_mut(&1).unwrap().lock = Some(true);
        assert!(!before.diff(&after).is_empty());
        assert!(describe(&before, &after).is_empty());
    }

    #[test]
    fn moved_gear_is_told_once_from_the_agent_who_wears_it() {
        let discs = [test_disc(1, 0), test_disc(2, 0)];
        let engines = [test_wengine(1, 60, 5), test_wengine(2, 60, 5)];
        let worn = |hugo: (u32, &[u32]), nekomata: (u32, &[u32])| {
            inventory(
                &[
                    test_agent(1291, hugo.0, hugo.1),
                    test_agent(1021, nekomata.0, nekomata.1),
                ],
                &discs,
                &engines,
            )
        };
        let bare = worn((0, &[]), (0, &[]));
        let dressed = worn((1, &[1]), (0, &[]));
        let disc = disc_name(&bare.discs[&1]);
        assert_eq!(
            describe(&bare, &dressed),
            [format!("Hugo equipped [Lunar] Pleniluna and {disc}")]
        );
        // The replaced gear goes back to storage without a line of its own.
        assert_eq!(
            describe(&dressed, &worn((2, &[2]), (0, &[]))),
            [format!("Hugo equipped [Lunar] Pleniluna and {disc}")]
        );
        assert_eq!(
            describe(&dressed, &worn((0, &[]), (1, &[]))),
            [
                "Nekomata equipped [Lunar] Pleniluna".to_owned(),
                format!("Hugo unequipped {disc}"),
            ]
        );
    }
}
