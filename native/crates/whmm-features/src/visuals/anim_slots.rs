//! Battle animation slot names and their Unit Viewer categories.
//!
//! `anim_slots.txt` is the slot list of `Warhammer3.exe` (line index = slot number), regenerated after a game patch with
//! `node scripts/extract-anim-slot-names.cjs <path to Warhammer3.exe>`.
use std::sync::OnceLock;

use serde::Serialize;

static SLOT_NAMES: &str = include_str!("anim_slots.txt");

/// The list ends with a `null` sentinel, which is not a slot.
const SENTINEL: &str = "null";

/// The name of a slot number; `None` past the end of the list.
pub fn slot_name(slot: u32) -> Option<&'static str> {
    static NAMES: OnceLock<Vec<&str>> = OnceLock::new();
    let names = NAMES.get_or_init(|| SLOT_NAMES.lines().filter(|name| *name != SENTINEL).collect());
    names.get(usize::try_from(slot).ok()?).copied()
}

/// In display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AnimationCategory {
    Idle,
    Movement,
    Melee,
    Ranged,
    Spells,
    Defence,
    Duels,
    HitReactions,
    Deaths,
    Artillery,
    Other,
    /// Portraits, hand and face poses, weapon docking: listed only with "All animations".
    Hidden,
}

fn has(name: &str, parts: &[&str]) -> bool {
    parts.iter().any(|part| name.contains(part))
}

fn starts(name: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| name.starts_with(prefix))
}

/// `GENERIC_MATCHED_*` and `COMBAT_<n>`, the latter also in its `RIDER_` and `FLY_` forms.
fn is_duel(name: &str) -> bool {
    let bare = name.strip_prefix("RIDER_").unwrap_or(name);
    let bare = bare.strip_prefix("FLY_").unwrap_or(bare);
    let numbered = bare.strip_prefix("COMBAT_").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    numbered || name.starts_with("GENERIC_MATCHED_")
}

/// A stance held in place.
fn is_idle(name: &str) -> bool {
    const STANCES: &[&str] = &[
        "CROUCH",
        "SHOOT_CROUCH",
        "SHOOT_READY_KNEEL",
        "KNEEL_BRACED",
        "STAND_NO_WEAPON",
        "STAND_FATIGUED",
        "STAND_CIVILIAN",
        "STAND_INJURED",
        "STAND_WADING",
        "RIDER_FATIGUED",
        "RIDER_INJURED",
        "RIDER_WADING",
        "MOUNT_TESTUDO",
        "RIDER_TESTUDO",
    ];
    if has(name, &["WALK", "RUN", "_TO_", "STEP", "TURN"]) {
        return false;
    }
    name.contains("IDLE")
        || name.ends_with("STAND")
        || name.ends_with("_READY")
        || name == "COMBAT_READY"
        || STANCES.contains(&name)
}

/// The category of a slot name. The first matching rule wins.
pub fn categorize(name: &str) -> AnimationCategory {
    use AnimationCategory::*;
    if starts(name, &["FACE_POSE_", "HAND_POSE_", "DOCK_", "PORTHOLE_", "PERSISTENT_METADATA_"])
        || name == "MISSING_ANIM"
    {
        return Hidden;
    }
    // Gestures and odd jobs whose names would otherwise match a rule below (`VO_STAND_ORDER_ATTACK`, `STAND_TO_REPAIR_1`).
    if starts(name, &["VO_", "WAVERING_", "FACIAL_ANIMATION_", "MUSICIAN_BEAT_", "BE_MOUNTED", "BE_DISMOUNTED"])
        || starts(name, &["RIDER_MOUNT_", "RIDER_DISMOUNT_"])
        || has(name, &["CELEBRAT", "TAUNT", "REFUSE", "BASH_SHIELD", "RAISE_WEAPON", "GENERAL_SPEECH", "COVER_EARS"])
        || has(name, &["REPAIR", "PLAY_INSTRUMENT", "SITTING_ON_STOOL", "BOARDING_PLANK"])
    {
        return Other;
    }
    if has(name, &["DEATH", "_DEAD"]) {
        return Deaths;
    }
    if has(name, &["KNOCK", "HIT_REACTION", "FLINCH", "STUMBLE", "WOUNDED", "GET_UP", "LYING_DOWN", "RESURRECT", "FLAIL"])
        || name.starts_with("FALL_")
    {
        return HitReactions;
    }
    if has(name, &["CAST_SPELL", "LOOPED_ABILITY", "TELEPORT", "REBIRTH"]) {
        return Spells;
    }
    if name.contains("ENGINE") && !name.starts_with("WAR_MACHINE_") {
        return Artillery;
    }
    if is_duel(name) {
        return Duels;
    }
    if has(name, &["DEFEND", "BLOCK", "SHIELD"]) {
        return Defence;
    }
    // Walking, turning or stepping while aiming is movement, not shooting.
    if name.contains("SHOOT") && has(name, &["WALK", "RUN", "TURN", "STEP", "SNEAK_"]) || name.ends_with("SHOOT_SNEAK") {
        return Movement;
    }
    if is_idle(name) {
        return Idle;
    }
    if name.contains("ATTACK") {
        return Melee;
    }
    // Pike transitions to and from a shooting stance are movement.
    if name.starts_with("GRAPPLE_") || name.contains("PIKE_") {
        return Movement;
    }
    if has(name, &["FIRE", "AIM", "SHOOT", "RELOAD", "THROW", "GRENADIER"]) {
        return Ranged;
    }
    let moves = [
        "WALK", "RUN", "CHARGE", "TURN", "STEP", "MOVE", "JUMP", "CLIMB", "TAKEOFF", "LAND", "LEAN", "SNEAK", "DIVE",
        "_TO_",
    ];
    if has(name, &moves) {
        return Movement;
    }
    Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_numbers_match_the_list() {
        for (slot, name) in [
            (0, "MISSING_ANIM"),
            (1, "STAND"),
            (32, "STAND_IDLE_1"),
            (87, "FLY_STAND"),
            (1706, "RIDER_STAND"),
            (1756, "RIDER_FLY_STAND"),
            (1964, "RIDER_STAND_IDLE_1"),
        ] {
            assert_eq!(slot_name(slot), Some(name));
        }
        assert_eq!(slot_name(2260), None);
        assert_eq!(slot_name(u32::MAX), None);
    }

    #[test]
    fn categories_by_name() {
        use AnimationCategory::*;
        let cases: &[(AnimationCategory, &[&str])] = &[
            (Idle, &["STAND", "STAND_IDLE_1", "COMBAT_READY", "FLY_COMBAT_IDLE_1", "RIDER_FLY_STAND", "SHOOT_STAND",
                "SHOOT_READY_KNEEL", "SHOOT_STAND_IDLE_1", "PIKE_HIGH_READY", "STAND_NO_WEAPON"]),
            (Movement, &["WALK_1", "WALK_IDLE_1", "CHARGE", "SHOOT_WALK_1", "SHOOT_RUN_IDLE_1", "SHOOT_TURN_LEFT_45",
                "RIDER_SHOOT_STEP_LEFT", "SHOOT_SNEAK", "STAND_TO_WALK", "GRAPPLE_SWING_TO_THROW",
                "PIKE_HIGH_TO_SHOOT_STAND", "DISEMBARK_JUMP_FALLING1", "FLY_COMBAT_READY_MOVE_1"]),
            (Melee, &["ATTACK_1", "MOVING_ATTACK_1", "RIDER_FLY_ATTACK_1", "PIKE_DEEP_ATTACK_1"]),
            (Ranged, &["AIM_LEVEL", "FIRE_KILLSHOT", "RELOAD_1", "MOVING_FIRE_FORWARD_LOW", "THROW_PILUM", "KNEEL_RELOAD"]),
            (Spells, &["CAST_SPELL_UP_LONG", "CAST_SPELL_WARMACHINE_FIRE", "TO_LOOPED_ABILITY_1", "TELEPORT_ARRIVAL",
                "TELEPORT_OUT_1"]),
            (Defence, &["DEFEND_1", "MELEE_BLOCK_1", "STAND_SHIELD_UP_IDLE_1"]),
            (Duels, &["COMBAT_1", "RIDER_COMBAT_2", "GENERIC_MATCHED_HIGH_ATTACKER_1"]),
            (HitReactions, &["FACE_DOWN_GET_UP", "KNOCKBACK_1", "FALL_FLAILING1", "HIT_REACTION_SHOOT_STAND_1"]),
            (Deaths, &["DEATH_SHOOT_WALK_1", "KNOCKDOWN_DEATH_1", "SEA_FLOATING_DEAD_1", "RIDER_DEATH_STAND_1"]),
            (Artillery, &["ENGINE_FIRE", "ENGINE_CREW_LOADING_IDLE_1", "PUSH_ENGINE_READY_1"]),
            (Other, &["CELEBRATE_1", "REFUSE_CAN_THROW_RIDER_1", "BASH_SHIELD_1", "VO_STAND_ORDER_ATTACK",
                "STAND_TO_REPAIR_1", "WAVERING_SHOOT_STAND_LOOK_LEFT_1", "FACIAL_ANIMATION_BLINK_1"]),
            (Hidden, &["FACE_POSE_DEAD", "HAND_POSE_GRIP", "DOCK_EQUIPMENT_BACK", "PORTHOLE_IDLE",
                "PERSISTENT_METADATA_DEAD", "MISSING_ANIM"]),
        ];
        for (category, names) in cases {
            for name in *names {
                assert_eq!(categorize(name), *category, "{name}");
            }
        }
    }

    /// `cargo test -p whmm-features print_slot_categories -- --ignored --nocapture`
    #[test]
    #[ignore = "prints every slot by category, for review"]
    fn print_slot_categories() {
        let mut groups: std::collections::BTreeMap<u8, Vec<String>> = Default::default();
        for name in (0..).map_while(slot_name) {
            let digits = |c: char| c.is_ascii_digit();
            let shape = name.trim_end_matches(digits).to_string();
            let list = groups.entry(categorize(name) as u8).or_default();
            if list.last() != Some(&shape) {
                list.push(shape);
            }
        }
        for (category, names) in groups {
            println!("== {category}: {}", names.join(" "));
        }
    }
}
