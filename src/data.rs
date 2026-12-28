//! Validated extraction of game objects from schema-decoded message trees.
use crate::proto::{FieldValue, UfsField, parse_packed_varints};
use protocol_pair::{
    AgentLayout, AgentSkillLayout, DiscLayout, DiscStatLayout, DressedEquipLayout,
    InventoryResponse, InventoryResponses, PlayerSyncLayout, WengineLayout,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscStat {
    pub key: u32,
    /// Roll count including the initial roll (0 for the main stat).
    pub add_value: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscInfo {
    pub uid: u32,
    pub id: u32,
    pub level: u32,
    pub lock: Option<bool>,
    pub trash: Option<bool>,
    pub main_stat: DiscStat,
    pub sub_stats: Vec<DiscStat>,
}

impl DiscInfo {
    /// The item ID's tens digit plus one gives the rarity tier (3=B, 4=A, 5=S).
    #[must_use]
    pub fn rarity(&self) -> u32 {
        self.id / 10 % 10 + 1
    }

    /// Slot within the set: 1..=6 (ones digit of the id).
    #[must_use]
    pub fn slot(&self) -> u32 {
        self.id % 10
    }

    /// The disc set's base id (e.g. 31041 -> 31000).
    #[must_use]
    pub fn set_id(&self) -> u32 {
        self.id / 100 * 100
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentSkill {
    pub skill_type: u32,
    pub level: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DressedEquip {
    pub uid: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentInfo {
    pub id: u32,
    pub level: u32,
    /// 1-based in game traffic; the ZOD export uses 0-based.
    pub promotion: u32,
    pub weapon_uid: u32,
    pub mindscape: u32,
    /// Potential level (0..=6); `None` when the game's value is not understood.
    pub potential: Option<u8>,
    /// Identified by game skill type; ordering does not affect export.
    pub skills: Vec<AgentSkill>,
    pub dressed_equips: Vec<DressedEquip>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeaponInfo {
    pub id: u32,
    pub uid: u32,
    pub level: u32,
    pub phase: u32,
    pub modification: u32,
    pub lock: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
#[error("{context}: {detail}")]
pub struct ExtractionError {
    context: &'static str,
    detail: String,
}

/// Protobuf scalar omission means zero; wrong wire types and overflow are errors.
pub(crate) struct Fields<'a> {
    fields: &'a [UfsField],
    context: &'static str,
}
impl<'a> Fields<'a> {
    pub(crate) fn new(fields: &'a [UfsField], context: &'static str) -> Self {
        Self { fields, context }
    }
    pub(crate) fn error(&self, detail: impl Into<String>) -> ExtractionError {
        ExtractionError {
            context: self.context,
            detail: detail.into(),
        }
    }
    pub(crate) fn scalar(&self, number: u32) -> Result<u32, ExtractionError> {
        match self.fields.iter().rev().find(|f| f.number == number) {
            None => Ok(0),
            Some(field) => field
                .as_u32()
                .ok_or_else(|| self.error(format!("field {number}: expected uint32"))),
        }
    }
    fn flag(&self, field: Option<u32>) -> Result<Option<bool>, ExtractionError> {
        let Some(number) = field else { return Ok(None) };
        match self.scalar(number)? {
            0 => Ok(Some(false)),
            1 => Ok(Some(true)),
            _ => Err(self.error(format!("field {number}: expected boolean"))),
        }
    }
    pub(crate) fn identity(&self, number: u32) -> Result<u32, ExtractionError> {
        let value = self.scalar(number)?;
        if value == 0 {
            return Err(self.error(format!("field {number}: missing nonzero identity")));
        }
        Ok(value)
    }
    pub(crate) fn messages(&self, number: u32) -> Result<Vec<&'a [UfsField]>, ExtractionError> {
        self.fields
            .iter()
            .filter(|f| f.number == number)
            .map(|f| {
                f.as_message()
                    .ok_or_else(|| self.error(format!("field {number}: expected decoded message")))
            })
            .collect()
    }
    /// A string; the game leaves out an empty one.
    pub(crate) fn text(&self, number: u32) -> Result<&'a str, ExtractionError> {
        match self.fields.iter().rev().find(|f| f.number == number) {
            None => Ok(""),
            Some(field) => field
                .as_bytes()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .ok_or_else(|| self.error(format!("field {number}: expected text"))),
        }
    }
    /// A Unix time in seconds; zero means the game sent none.
    pub(crate) fn time(&self, number: u32) -> Result<Option<i64>, ExtractionError> {
        let Some(field) = self.fields.iter().rev().find(|f| f.number == number) else {
            return Ok(None);
        };
        let seconds = field
            .as_varint()
            .map(u64::cast_signed)
            .filter(|seconds| *seconds >= 0)
            .ok_or_else(|| self.error(format!("field {number}: expected a time")))?;
        Ok((seconds != 0).then_some(seconds))
    }
    pub(crate) fn u32_list(&self, number: u32) -> Result<Vec<u32>, ExtractionError> {
        let mut out = Vec::new();
        for field in self.fields.iter().filter(|f| f.number == number) {
            match &field.value {
                FieldValue::Varint(v) => {
                    out.push(
                        u32::try_from(*v)
                            .map_err(|_| self.error(format!("field {number}: expected uint32")))?,
                    );
                }
                FieldValue::Bytes(bytes) => {
                    let values = parse_packed_varints(bytes).map_err(|err| {
                        self.error(format!("field {number}: invalid packed uint32 ({err})"))
                    })?;
                    for v in values {
                        out.push(
                            u32::try_from(v).map_err(|_| {
                                self.error(format!("field {number}: expected uint32"))
                            })?,
                        );
                    }
                }
                _ => return Err(self.error(format!("field {number}: expected uint32"))),
            }
        }
        Ok(out)
    }
}

fn extract_list<L, T>(
    fields: &[UfsField],
    context: &'static str,
    items_field: u32,
    layout: &L,
    parse: fn(&[UfsField], &L) -> Result<T, ExtractionError>,
) -> Result<Vec<T>, ExtractionError> {
    Fields::new(fields, context)
        .messages(items_field)?
        .into_iter()
        .map(|f| parse(f, layout))
        .collect()
}

impl DiscStat {
    fn from_fields(fields: &[UfsField], layout: &DiscStatLayout) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "disc stat");
        Ok(Self {
            key: f.identity(layout.key)?,
            add_value: f.scalar(layout.add_value)?,
        })
    }
}
impl DiscInfo {
    fn from_fields(fields: &[UfsField], layout: &DiscLayout) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "disc");
        let mains = f.messages(layout.main_stat)?;
        if mains.len() != 1 {
            return Err(f.error("expected one main stat"));
        }
        Ok(Self {
            uid: f.identity(layout.uid)?,
            id: f.identity(layout.id)?,
            level: f.scalar(layout.level)?,
            lock: f.flag(layout.lock)?,
            trash: f.flag(layout.trash)?,
            main_stat: DiscStat::from_fields(mains[0], &layout.stat)?,
            sub_stats: f
                .messages(layout.sub_stats)?
                .into_iter()
                .map(|s| DiscStat::from_fields(s, &layout.stat))
                .collect::<Result<_, _>>()?,
        })
    }
    pub fn from_message(
        fields: &[UfsField],
        response: &InventoryResponse<DiscLayout>,
    ) -> Result<Vec<Self>, ExtractionError> {
        extract_list(
            fields,
            "disc response",
            response.items_field,
            &response.layout,
            Self::from_fields,
        )
    }
}
impl AgentSkill {
    fn from_fields(
        fields: &[UfsField],
        layout: &AgentSkillLayout,
    ) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "agent skill");
        Ok(Self {
            skill_type: f.scalar(layout.skill_type)?,
            level: f.scalar(layout.level)?,
        })
    }
}
impl DressedEquip {
    fn from_fields(
        fields: &[UfsField],
        layout: &DressedEquipLayout,
    ) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "equipped disc");
        Ok(Self {
            uid: f.identity(layout.uid)?,
        })
    }
}
/// The Potential level named by a stage ID, which is the Agent's game ID followed
/// by a two-digit stage: 117100 is Burnice at Lv. 1 and 117105 is Lv. 6. The game
/// omits the ID at Lv. 0.
fn potential_level(agent_id: u32, stage_id: u32) -> Option<u8> {
    if stage_id == 0 {
        return Some(0);
    }
    let stage = u8::try_from(stage_id % 100).ok()?;
    (stage_id / 100 == agent_id && stage < 6).then_some(stage + 1)
}
impl AgentInfo {
    fn from_fields(fields: &[UfsField], layout: &AgentLayout) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "agent");
        let id = f.identity(layout.id)?;
        let potential = match layout.potential {
            Some(number) => potential_level(id, f.scalar(number)?),
            None => None,
        };
        Ok(Self {
            id,
            potential,
            level: f.scalar(layout.level)?,
            promotion: f.scalar(layout.promotion)?,
            weapon_uid: f.scalar(layout.weapon_uid)?,
            mindscape: f.scalar(layout.mindscape)?,
            skills: f
                .messages(layout.skills)?
                .into_iter()
                .map(|s| AgentSkill::from_fields(s, &layout.skill))
                .collect::<Result<_, _>>()?,
            dressed_equips: f
                .messages(layout.dressed_equips)?
                .into_iter()
                .map(|s| DressedEquip::from_fields(s, &layout.dressed_equip))
                .collect::<Result<_, _>>()?,
        })
    }
    pub fn from_message(
        fields: &[UfsField],
        response: &InventoryResponse<AgentLayout>,
    ) -> Result<Vec<Self>, ExtractionError> {
        extract_list(
            fields,
            "agent response",
            response.items_field,
            &response.layout,
            Self::from_fields,
        )
    }
}
impl WeaponInfo {
    fn from_fields(fields: &[UfsField], layout: &WengineLayout) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "W-Engine");
        Ok(Self {
            id: f.identity(layout.id)?,
            uid: f.identity(layout.uid)?,
            level: f.scalar(layout.level)?,
            phase: f.scalar(layout.phase)?,
            modification: f.scalar(layout.modification)?,
            lock: f.flag(layout.lock)?,
        })
    }
    pub fn from_message(
        fields: &[UfsField],
        response: &InventoryResponse<WengineLayout>,
    ) -> Result<Vec<Self>, ExtractionError> {
        extract_list(
            fields,
            "W-Engine response",
            response.items_field,
            &response.layout,
            Self::from_fields,
        )
    }
}

/// Partial inventory update decoded from `PlayerSyncScNotify`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncUpdate {
    pub discs: Vec<DiscInfo>,
    pub removed_discs: Vec<u32>,
    pub wengines: Vec<WeaponInfo>,
    pub removed_wengines: Vec<u32>,
    pub agents: Vec<AgentInfo>,
}

impl SyncUpdate {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.discs.is_empty()
            && self.removed_discs.is_empty()
            && self.wengines.is_empty()
            && self.removed_wengines.is_empty()
            && self.agents.is_empty()
    }

    pub fn from_message(
        fields: &[UfsField],
        layout: &PlayerSyncLayout,
        inventory: &InventoryResponses,
    ) -> Result<Self, ExtractionError> {
        let root = Fields::new(fields, "player sync");
        let mut update = Self::default();
        for bag in root.messages(layout.bag_field)? {
            let bag_fields = Fields::new(bag, "bag sync");
            update.discs.extend(extract_list(
                bag,
                "bag sync discs",
                layout.discs_field,
                &inventory.discs.layout,
                DiscInfo::from_fields,
            )?);
            update.wengines.extend(extract_list(
                bag,
                "bag sync W-Engines",
                layout.wengines_field,
                &inventory.wengines.layout,
                WeaponInfo::from_fields,
            )?);
            if let Some(field) = layout.removed_discs_field {
                update.removed_discs.extend(bag_fields.u32_list(field)?);
            }
            if let Some(field) = layout.removed_wengines_field {
                update.removed_wengines.extend(bag_fields.u32_list(field)?);
            }
        }
        for container in root.messages(layout.agents_container_field)? {
            update.agents.extend(extract_list(
                container,
                "agent sync",
                layout.agents_field,
                &inventory.agents.layout,
                AgentInfo::from_fields,
            )?);
        }
        Ok(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::embedded_pair;
    use crate::proto::{FieldValue, parse_strict, write_tag, write_varint};
    fn decoded(bytes: &[u8]) -> Vec<UfsField> {
        let mut fields = parse_strict(bytes).unwrap();
        for field in &mut fields {
            if let FieldValue::Bytes(bytes) = &field.value {
                field.value = FieldValue::Message(decoded(bytes));
            }
        }
        fields
    }

    fn varint_field(number: u32, value: u64) -> Vec<u8> {
        let mut v = Vec::new();
        write_tag(&mut v, number, 0);
        write_varint(&mut v, value);
        v
    }

    fn bytes_field(number: u32, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        write_tag(&mut v, number, 2);
        write_varint(&mut v, payload.len() as u64);
        v.extend_from_slice(payload);
        v
    }

    fn disc_stat_bytes(layout: &DiscStatLayout, key: u32, add_value: u32) -> Vec<u8> {
        let mut v = varint_field(layout.key, key as u64);
        v.extend(varint_field(layout.add_value, add_value as u64));
        v
    }

    #[test]
    fn extracts_discs() {
        let discs = &embedded_pair().inventory().discs;
        let (layout, stat) = (&discs.layout, &discs.layout.stat);

        // discInfo: uid=100, id=31041 (WoodpeckerElectro S slot 1), level=15,
        // mainStat key=12103 (atk), subStats: crit_ x2, atk_ x1
        let mut disc = varint_field(layout.uid, 100);
        disc.extend(varint_field(layout.id, 31041));
        disc.extend(varint_field(layout.level, 15));
        disc.extend(bytes_field(
            layout.main_stat,
            &disc_stat_bytes(stat, 12103, 0),
        ));
        disc.extend(bytes_field(
            layout.sub_stats,
            &disc_stat_bytes(stat, 20103, 2),
        ));
        disc.extend(bytes_field(
            layout.sub_stats,
            &disc_stat_bytes(stat, 12102, 1),
        ));

        let mut body = Vec::new();
        body.extend(bytes_field(discs.items_field, &disc));

        let fields = decoded(&body);
        let extracted = DiscInfo::from_message(&fields, discs).unwrap();
        assert_eq!(extracted.len(), 1);
        let d = &extracted[0];
        assert_eq!(d.uid, 100);
        assert_eq!(d.id, 31041);
        assert_eq!(d.level, 15);
        assert_eq!(d.slot(), 1);
        assert_eq!(d.set_id(), 31000);
        assert_eq!(d.rarity(), 5); // S
        assert_eq!(d.main_stat.key, 12103);
        assert_eq!(d.sub_stats.len(), 2);
        assert_eq!(d.sub_stats[0].key, 20103);
        assert_eq!(d.sub_stats[0].add_value, 2);
    }

    #[test]
    fn extracts_agents() {
        let agents = &embedded_pair().inventory().agents;
        let layout = &agents.layout;

        // agentInfo: id=1021 (Nekomata), level=60, promotion=5, weaponUid=77,
        // mindscape=3, skills[6], dressedEquips[1]
        let mut skills = Vec::new();
        for (i, lvl) in [3u32, 4, 2, 5, 1, 6].into_iter().enumerate() {
            let mut s = varint_field(layout.skill.skill_type, i as u64);
            s.extend(varint_field(layout.skill.level, lvl as u64));
            skills.push(bytes_field(layout.skills, &s));
        }
        let equip = varint_field(layout.dressed_equip.uid, 100);

        let mut agent = varint_field(layout.id, 1021);
        agent.extend(varint_field(layout.level, 60));
        agent.extend(varint_field(layout.promotion, 5));
        agent.extend(varint_field(layout.weapon_uid, 77));
        agent.extend(varint_field(layout.mindscape, 3));
        for s in skills {
            agent.extend(s);
        }
        agent.extend(bytes_field(layout.dressed_equips, &equip));

        let mut body = Vec::new();
        body.extend(bytes_field(agents.items_field, &agent));

        let fields = decoded(&body);
        let extracted = AgentInfo::from_message(&fields, agents).unwrap();
        assert_eq!(extracted.len(), 1);
        let a = &extracted[0];
        assert_eq!(a.id, 1021);
        assert_eq!(a.level, 60);
        assert_eq!(a.promotion, 5);
        assert_eq!(a.weapon_uid, 77);
        assert_eq!(a.mindscape, 3);
        assert_eq!(a.skills.len(), 6);
        assert_eq!(a.skills[4].level, 1);
        assert_eq!(a.dressed_equips.len(), 1);
        assert_eq!(a.dressed_equips[0].uid, 100);
    }

    #[test]
    fn potential_stage_ids_map_to_levels() {
        assert_eq!(potential_level(1171, 0), Some(0));
        assert_eq!(potential_level(1171, 117_100), Some(1));
        assert_eq!(potential_level(1381, 138_104), Some(5));
        assert_eq!(potential_level(1171, 117_105), Some(6));
        // Another Agent's stage, a stage past Lv. 6, or a bare level is unknown.
        assert_eq!(potential_level(1171, 138_104), None);
        assert_eq!(potential_level(1171, 117_106), None);
        assert_eq!(potential_level(1171, 5), None);
    }

    #[test]
    fn extracts_wengines() {
        let wengines = &embedded_pair().inventory().wengines;
        let layout = &wengines.layout;

        // weaponInfo: id=12001, uid=55, level=60, phase=5, modification=3
        let mut w = varint_field(layout.id, 12001);
        w.extend(varint_field(layout.uid, 55));
        w.extend(varint_field(layout.level, 60));
        w.extend(varint_field(layout.phase, 5));
        w.extend(varint_field(layout.modification, 3));

        let mut body = Vec::new();
        body.extend(bytes_field(wengines.items_field, &w));

        let fields = decoded(&body);
        let weapons = WeaponInfo::from_message(&fields, wengines).unwrap();
        assert_eq!(weapons.len(), 1);
        assert_eq!(weapons[0].id, 12001);
        assert_eq!(weapons[0].uid, 55);
        assert_eq!(weapons[0].level, 60);
        assert_eq!(weapons[0].phase, 5);
        assert_eq!(weapons[0].modification, 3);
    }

    #[test]
    fn unknown_flag_layout_does_not_clear_local_flags() {
        let fields = decoded(&varint_field(7, 1));
        let item = Fields::new(&fields, "gear");
        assert_eq!(item.flag(None).unwrap(), None);
        assert_eq!(item.flag(Some(7)).unwrap(), Some(true));
        assert_eq!(item.flag(Some(12)).unwrap(), Some(false));
        let malformed = decoded(&varint_field(7, 2));
        assert!(Fields::new(&malformed, "gear").flag(Some(7)).is_err());
    }

    #[test]
    fn empty_message_yields_nothing() {
        let inventory = embedded_pair().inventory();
        let fields: Vec<UfsField> = vec![];
        assert!(
            DiscInfo::from_message(&fields, &inventory.discs)
                .unwrap()
                .is_empty()
        );
        assert!(
            AgentInfo::from_message(&fields, &inventory.agents)
                .unwrap()
                .is_empty()
        );
        assert!(
            WeaponInfo::from_message(&fields, &inventory.wengines)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn rejects_wrong_wire_types_missing_identity_and_overflow() {
        let wengines = &embedded_pair().inventory().wengines;
        let response = |fields| {
            vec![UfsField {
                number: wengines.items_field,
                value: FieldValue::Message(fields),
            }]
        };
        assert!(WeaponInfo::from_message(&response(vec![]), wengines).is_err());
        let body = vec![UfsField {
            number: wengines.layout.id,
            value: FieldValue::Bytes(vec![]),
        }];
        assert!(WeaponInfo::from_message(&response(body), wengines).is_err());
        let body = vec![UfsField {
            number: wengines.layout.id,
            value: FieldValue::Varint(u64::from(u32::MAX) + 1),
        }];
        assert!(WeaponInfo::from_message(&response(body), wengines).is_err());
    }

    #[test]
    fn u32_list_supports_unpacked_varints_and_packed_bytes() {
        let mut packed = Vec::new();
        write_varint(&mut packed, 100);
        write_varint(&mut packed, 300_000);

        let fields = vec![
            UfsField {
                number: 7,
                value: FieldValue::Varint(42),
            },
            UfsField {
                number: 7,
                value: FieldValue::Bytes(packed),
            },
            UfsField {
                number: 7,
                value: FieldValue::Bytes(Vec::new()),
            },
        ];
        assert_eq!(
            Fields::new(&fields, "test").u32_list(7).unwrap(),
            vec![42, 100, 300_000]
        );

        let truncated = vec![UfsField {
            number: 7,
            value: FieldValue::Bytes(vec![0x80]),
        }];
        assert!(Fields::new(&truncated, "test").u32_list(7).is_err());

        let mut overflow_packed = Vec::new();
        write_varint(&mut overflow_packed, u64::from(u32::MAX) + 1);
        let overflow = vec![UfsField {
            number: 7,
            value: FieldValue::Bytes(overflow_packed),
        }];
        assert!(Fields::new(&overflow, "test").u32_list(7).is_err());
    }

    #[test]
    fn sync_update_extracts_partial_upserts_and_optional_removals() {
        let pair = embedded_pair();
        let inv = pair.inventory();
        let mut layout = pair.player_sync().expect("bundled player sync layout");

        let disc_bytes = {
            let mut v = varint_field(inv.discs.layout.uid, 101);
            v.extend(varint_field(inv.discs.layout.id, 31041));
            v.extend(varint_field(inv.discs.layout.level, 12));
            v.extend(bytes_field(
                inv.discs.layout.main_stat,
                &disc_stat_bytes(&inv.discs.layout.stat, 11103, 0),
            ));
            v
        };
        let wengine_bytes = {
            let mut v = varint_field(inv.wengines.layout.id, 12001);
            v.extend(varint_field(inv.wengines.layout.uid, 56));
            v.extend(varint_field(inv.wengines.layout.level, 50));
            v
        };

        // Partial update with only bag discs (no wengines, no agents).
        let bag_only = bytes_field(
            layout.bag_field,
            &bytes_field(layout.discs_field, &disc_bytes),
        );
        let partial = SyncUpdate::from_message(&decoded(&bag_only), &layout, inv).unwrap();
        assert_eq!(partial.discs.len(), 1);
        assert_eq!(partial.discs[0].uid, 101);
        assert!(partial.wengines.is_empty());
        assert!(partial.agents.is_empty());
        assert!(partial.removed_discs.is_empty());
        assert!(partial.removed_wengines.is_empty());
        assert!(!partial.is_empty());

        // Empty notification produces an empty SyncUpdate.
        assert!(
            SyncUpdate::from_message(&[], &layout, inv)
                .unwrap()
                .is_empty()
        );

        // Optional removal fields support both unpacked varints and packed bytes.
        layout.removed_discs_field = Some(7);
        layout.removed_wengines_field = Some(9);
        let mut packed_removed_wengines = Vec::new();
        write_varint(&mut packed_removed_wengines, 55);
        write_varint(&mut packed_removed_wengines, 77);
        let bag_fields = vec![
            UfsField {
                number: layout.wengines_field,
                value: FieldValue::Message(parse_strict(&wengine_bytes).unwrap()),
            },
            UfsField {
                number: 7,
                value: FieldValue::Varint(100),
            },
            UfsField {
                number: 9,
                value: FieldValue::Bytes(packed_removed_wengines),
            },
        ];
        let sync_fields = vec![UfsField {
            number: layout.bag_field,
            value: FieldValue::Message(bag_fields),
        }];
        let with_removals = SyncUpdate::from_message(&sync_fields, &layout, inv).unwrap();
        assert_eq!(with_removals.wengines.len(), 1);
        assert_eq!(with_removals.wengines[0].uid, 56);
        assert_eq!(with_removals.removed_discs, vec![100]);
        assert_eq!(with_removals.removed_wengines, vec![55, 77]);

        // Extracted structs support PartialEq, Eq.
        let again = SyncUpdate::from_message(&sync_fields, &layout, inv).unwrap();
        assert_eq!(with_removals, again);
    }
}
