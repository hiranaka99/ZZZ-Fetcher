//! Validated extraction of game objects from schema-decoded message trees.
use crate::proto::UfsField;
use protocol_pair::{
    AgentLayout, AgentSkillLayout, DiscLayout, DiscStatLayout, DressedEquipLayout,
    InventoryResponse, WengineLayout,
};

#[derive(Debug, Clone, Default)]
pub struct DiscStat {
    pub key: u32,
    /// Roll count including the initial roll (0 for the main stat).
    pub add_value: u32,
}

#[derive(Debug, Clone, Default)]
pub struct DiscInfo {
    pub uid: u32,
    pub id: u32,
    pub level: u32,
    pub main_stat: DiscStat,
    pub sub_stats: Vec<DiscStat>,
}

impl DiscInfo {
    /// Rarity tier derived from the item id (tens digit): 3=B, 4=A, 5=S.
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

#[derive(Debug, Clone, Default)]
pub struct AgentSkill {
    pub skill_type: u32,
    pub level: u32,
}

#[derive(Debug, Clone, Default)]
pub struct DressedEquip {
    pub uid: u32,
}

#[derive(Debug, Clone, Default)]
pub struct AgentInfo {
    pub id: u32,
    pub level: u32,
    /// 1-based in game traffic; the ZOD export uses 0-based.
    pub promotion: u32,
    pub weapon_uid: u32,
    pub mindscape: u32,
    /// Identified by game skill type; ordering does not affect export.
    pub skills: Vec<AgentSkill>,
    pub dressed_equips: Vec<DressedEquip>,
}

#[derive(Debug, Clone, Default)]
pub struct WeaponInfo {
    pub id: u32,
    pub uid: u32,
    pub level: u32,
    pub phase: u32,
    pub modification: u32,
}

#[derive(Debug, thiserror::Error)]
#[error("{context}: {detail}")]
pub struct ExtractionError {
    context: &'static str,
    detail: String,
}

/// Protobuf scalar omission means zero; wrong wire types and overflow are errors.
struct Fields<'a> {
    fields: &'a [UfsField],
    context: &'static str,
}
impl<'a> Fields<'a> {
    fn new(fields: &'a [UfsField], context: &'static str) -> Self {
        Self { fields, context }
    }
    fn error(&self, detail: impl Into<String>) -> ExtractionError {
        ExtractionError {
            context: self.context,
            detail: detail.into(),
        }
    }
    fn scalar(&self, number: u32) -> Result<u32, ExtractionError> {
        match self.fields.iter().rev().find(|f| f.number == number) {
            None => Ok(0),
            Some(field) => field
                .as_u32()
                .ok_or_else(|| self.error(format!("field {number}: expected uint32"))),
        }
    }
    fn identity(&self, number: u32) -> Result<u32, ExtractionError> {
        let value = self.scalar(number)?;
        if value == 0 {
            return Err(self.error(format!("field {number}: missing nonzero identity")));
        }
        Ok(value)
    }
    fn messages(&self, number: u32) -> Result<Vec<&'a [UfsField]>, ExtractionError> {
        self.fields
            .iter()
            .filter(|f| f.number == number)
            .map(|f| {
                f.as_message()
                    .ok_or_else(|| self.error(format!("field {number}: expected decoded message")))
            })
            .collect()
    }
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
        Fields::new(fields, "disc response")
            .messages(response.items_field)?
            .into_iter()
            .map(|f| Self::from_fields(f, &response.layout))
            .collect()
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
impl AgentInfo {
    fn from_fields(fields: &[UfsField], layout: &AgentLayout) -> Result<Self, ExtractionError> {
        let f = Fields::new(fields, "agent");
        Ok(Self {
            id: f.identity(layout.id)?,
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
        Fields::new(fields, "agent response")
            .messages(response.items_field)?
            .into_iter()
            .map(|f| Self::from_fields(f, &response.layout))
            .collect()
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
        })
    }
    pub fn from_message(
        fields: &[UfsField],
        response: &InventoryResponse<WengineLayout>,
    ) -> Result<Vec<Self>, ExtractionError> {
        Fields::new(fields, "W-Engine response")
            .messages(response.items_field)?
            .into_iter()
            .map(|f| Self::from_fields(f, &response.layout))
            .collect()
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
        assert_eq!(a.skills[4].level, 1); // core
        assert_eq!(a.dressed_equips.len(), 1);
        assert_eq!(a.dressed_equips[0].uid, 100);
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
}
