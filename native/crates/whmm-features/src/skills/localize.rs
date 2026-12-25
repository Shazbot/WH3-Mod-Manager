//! Localised text of a tree: `appendLocalizationsToSkills`, the tagged images and unit attributes the texts draw,
//! the lock texts, the culture data and the subtype names (`src/skills.ts`, `src/skillsData/cultures.ts`).
use super::extract::{CultureSources, EffectData, SubtypeAndSet};
use super::tree::TreeSkill;
use crate::effects::{format_effect_localization, js_number, GetLoc};
use crate::visuals::resolve_text_replacements;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

fn resolve_or_self(text: &str, get: GetLoc<'_>) -> String {
    match resolve_text_replacements(Some(text), get) {
        Some(r) if !r.is_empty() => r,
        _ => text.to_string(),
    }
}

/// `appendLocalizationsToSkills`.
pub fn append_localizations(
    skills: &mut [TreeSkill],
    get: GetLoc<'_>,
    effects_data: &HashMap<String, EffectData>,
) {
    for skill in skills {
        skill.localized_title = get(&format!("character_skills_localised_name_{}", skill.id))
            .map(|t| resolve_text_replacements(Some(&t), get).unwrap_or(t));
        skill.localized_description = get(&format!(
            "character_skills_localised_description_{}",
            skill.id
        ))
        .map(|t| resolve_text_replacements(Some(&t), get).unwrap_or(t));
        for effect in &mut skill.effects {
            let mut text =
                format_effect_localization(&effect.effect_key, Some(&effect.value), get, true);
            if let Some(scope) = get(&format!(
                "campaign_effect_scopes_localised_text_{}",
                effect.effect_scope
            ))
            .filter(|s| !s.is_empty())
            {
                text.push_str(&resolve_or_self(&scope, get));
            }
            effect.localized_key = Some(text);
            if let Some(data) = effects_data.get(&effect.effect_key) {
                let value = js_number(&effect.value)
                    .filter(|v| !v.is_nan())
                    .unwrap_or(0.0);
                let positive_good = data.is_positive == "true" || data.is_positive == "1";
                effect.is_good = Some(value == 0.0 || (value > 0.0) == positive_good);
            }
        }
    }
}

/// `pickTaggedImagesForTexts`: the `[[img:tag]]` tags (lazy, case-insensitive, one line) found in the texts.
pub fn pick_tagged_images_for_texts<'a>(
    texts: impl IntoIterator<Item = &'a str>,
    tagged: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut picked: Vec<(String, String)> = Vec::new();
    for text in texts {
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i + 6 <= chars.len() {
            let is_open = chars[i] == '['
                && chars[i + 1] == '['
                && chars[i + 2..i + 6]
                    .iter()
                    .collect::<String>()
                    .eq_ignore_ascii_case("img:");
            if is_open {
                let mut j = i + 6;
                let mut end = None;
                while j + 1 < chars.len() {
                    if matches!(chars[j], '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                        break;
                    }
                    if chars[j] == ']' && chars[j + 1] == ']' {
                        end = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(e) = end {
                    let tag: String = chars[i + 6..e].iter().collect();
                    if let Some(path) = tagged.get(&tag).filter(|p| !p.is_empty()) {
                        match picked.iter_mut().find(|(t, _)| *t == tag) {
                            Some(slot) => slot.1 = path.clone(),
                            None => picked.push((tag, path.clone())),
                        }
                    }
                    i = e + 2;
                    continue;
                }
            }
            i += 1;
        }
    }
    picked
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct UnitAttributeText {
    pub name: String,
    pub description: String,
}

/// `pickEffectAttributesForSkills`: keyed by effect key in first-seen order.
pub fn pick_effect_attributes(
    skills: &[TreeSkill],
    effect_to_attributes: &HashMap<String, Vec<String>>,
    get: GetLoc<'_>,
) -> Vec<(String, Vec<UnitAttributeText>)> {
    let mut seen = HashSet::new();
    let mut picked = Vec::new();
    for effect_key in skills
        .iter()
        .flat_map(|s| s.effects.iter().map(|e| e.effect_key.as_str()))
    {
        if !seen.insert(effect_key) {
            continue;
        }
        let attributes: Vec<UnitAttributeText> = effect_to_attributes
            .get(effect_key)
            .into_iter()
            .flatten()
            .filter_map(|attribute| {
                let bullet = get(&format!("unit_attributes_bullet_text_{attribute}"))
                    .filter(|b| !b.is_empty())?;
                let resolved = resolve_or_self(&bullet, get);
                let mut parts = resolved.split("||");
                let name = parts.next().unwrap_or("");
                let description = parts.next().unwrap_or("");
                let trim = |s: &str| whmm_core::js::js_trim(s).to_string();
                Some(UnitAttributeText {
                    name: trim(name),
                    description: trim(description),
                })
            })
            .collect();
        if !attributes.is_empty() {
            picked.push((effect_key.to_string(), attributes));
        }
    }
    picked
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillLockTexts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_unlock: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub single_parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multiple_parents: Option<String>,
}

/// `getSkillLockTexts`.
pub fn skill_lock_texts(get: GetLoc<'_>) -> SkillLockTexts {
    SkillLockTexts {
        rank: get("random_localisation_strings_string_skill_locked_rank"),
        auto_unlock: get("random_localisation_strings_string_skill_locked_auto_unlock"),
        single_parent: get("random_localisation_strings_string_skill_locked_single_parent"),
        multiple_parents: get("random_localisation_strings_string_skill_locked_multi_parent"),
    }
}

fn culture_code(culture: &str) -> &str {
    culture.split('_').nth(2).unwrap_or("")
}

/// `resolveSkillSetCultures`: set key to culture (sets without one are left out). Display ordering of cultures uses
/// the compat collation (the TypeScript collator is numeric/base; culture keys are ASCII snake case).
pub fn resolve_skill_set_cultures(
    sets: &[SubtypeAndSet],
    sources: &CultureSources,
) -> Vec<(String, String)> {
    let by = |a: &String, b: &String| whmm_core::collation::compare(a, b);
    let mut all: Vec<String> = sources
        .subculture_to_culture
        .values()
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    all.sort_by(by);
    let culture_of_subculture = |s: &str| {
        sources
            .subculture_to_culture
            .get(s)
            .filter(|c| !c.is_empty())
    };
    let mut result = Vec::new();
    for set in sets {
        let direct = (!set.subculture.is_empty())
            .then(|| culture_of_subculture(&set.subculture))
            .flatten()
            .or_else(|| {
                (!set.faction_key.is_empty())
                    .then(|| {
                        sources
                            .faction_to_subculture
                            .get(&set.faction_key)
                            .and_then(|s| culture_of_subculture(s))
                    })
                    .flatten()
            });
        if let Some(c) = direct {
            result.push((set.key.clone(), c.clone()));
            continue;
        }
        let key_tokens: Vec<&str> = set.key.split('_').collect();
        let subtype_tokens: Vec<&str> = set.agent_subtype.split('_').collect();
        let find_by_code = |cultures: &[String]| -> Option<String> {
            for tokens in [&key_tokens, &subtype_tokens] {
                for c in cultures {
                    if tokens.contains(&culture_code(c)) {
                        return Some(c.clone());
                    }
                }
            }
            None
        };
        let mut counts: Vec<(String, usize)> = Vec::new();
        for faction in sources
            .subtype_to_factions
            .get(&set.agent_subtype)
            .into_iter()
            .flatten()
        {
            let culture = sources
                .faction_to_subculture
                .get(faction)
                .and_then(|s| culture_of_subculture(s));
            if let Some(culture) = culture {
                match counts.iter_mut().find(|(c, _)| c == culture) {
                    Some(slot) => slot.1 += 1,
                    None => counts.push((culture.clone(), 1)),
                }
            }
        }
        if !counts.is_empty() {
            counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| by(&a.0, &b.0)));
            let candidates: Vec<String> = counts.into_iter().map(|(c, _)| c).collect();
            let chosen = find_by_code(&candidates).unwrap_or_else(|| candidates[0].clone());
            result.push((set.key.clone(), chosen));
            continue;
        }
        if let Some(m) = find_by_code(&all) {
            result.push((set.key.clone(), m));
        }
    }
    result
}

/// `getSkillSetCultureData`: `(setToCulture, culturesToLocalizedNames)`.
pub fn skill_set_culture_data(
    sets: &[SubtypeAndSet],
    sources: &CultureSources,
    get: GetLoc<'_>,
) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let set_to_culture = resolve_skill_set_cultures(sets, sources);
    let mut names: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    for (_, culture) in &set_to_culture {
        if seen.insert(culture.as_str()) {
            if let Some(name) = get(&format!("cultures_name_{culture}")).filter(|n| !n.is_empty()) {
                names.push((culture.clone(), name));
            }
        }
    }
    (set_to_culture, names)
}

/// `getSubtypesToLocalizedNames`.
pub fn subtypes_to_localized_names(subtypes: &[String], get: GetLoc<'_>) -> Vec<(String, String)> {
    subtypes
        .iter()
        .filter_map(|s| {
            get(&format!("agent_subtypes_onscreen_name_override_{s}"))
                .filter(|n| !n.is_empty())
                .map(|n| (s.clone(), n))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::extract::Effect;

    fn get(key: &str) -> Option<String> {
        match key {
            "effects_description_e" => Some("+%n% [[img:t1]][[/img]] x".into()),
            "campaign_effect_scopes_localised_text_s" => Some(" (all)".into()),
            "character_skills_localised_name_a" => Some("{{tr:n}}".into()),
            "ui_text_replacements_localised_text_n" => Some("Name".into()),
            "unit_attributes_bullet_text_at" => Some(" Title || Desc ".into()),
            "cultures_name_wh_main_emp_empire" => Some("Empire".into()),
            _ => None,
        }
    }

    #[test]
    fn localises_effects_and_scopes() {
        let mut skills = vec![TreeSkill {
            title: String::new(),
            description: String::new(),
            x: 0.0,
            y: 0.0,
            img: String::new(),
            effects: vec![Effect {
                key: "a".into(),
                effect_scope: "s".into(),
                level: 1.0,
                value: "-4".into(),
                effect_key: "e".into(),
                icon_data: String::new(),
                icon: None,
                priority: None,
                localized_key: None,
                is_good: None,
            }],
            id: "a".into(),
            linked_to_node: None,
            max_level: 1.0,
            orig_indent: String::new(),
            orig_tier: String::new(),
            is_hiddent_in_ui: false,
            node_id: "n".into(),
            faction: String::new(),
            subculture: String::new(),
            unlock_rank: 0.0,
            auto_unlocks: None,
            group: None,
            localized_title: None,
            localized_description: None,
        }];
        let data: HashMap<String, EffectData> = [(
            "e".to_string(),
            EffectData {
                key: "e".into(),
                icon: String::new(),
                is_positive: "false".into(),
                priority: "1".into(),
            },
        )]
        .into();
        append_localizations(&mut skills, &get, &data);
        assert_eq!(skills[0].localized_title.as_deref(), Some("Name"));
        assert_eq!(
            skills[0].effects[0].localized_key.as_deref(),
            Some("+-4% [[img:t1]][[/img]] x (all)")
        );
        // negative value, positive-is-bad: good
        assert_eq!(skills[0].effects[0].is_good, Some(true));
        let tagged: HashMap<String, String> = [("t1".to_string(), "p.png".to_string())].into();
        let texts = vec![
            skills[0].effects[0].localized_key.as_deref().unwrap(),
            "[[IMG:nope]] [[img:t1]]",
        ];
        assert_eq!(
            pick_tagged_images_for_texts(texts, &tagged),
            vec![("t1".to_string(), "p.png".to_string())]
        );
        let attrs = pick_effect_attributes(
            &skills,
            &[("e".to_string(), vec!["at".to_string()])].into(),
            &get,
        );
        assert_eq!(
            attrs,
            vec![(
                "e".to_string(),
                vec![UnitAttributeText {
                    name: "Title".into(),
                    description: "Desc".into()
                }]
            )]
        );
    }

    #[test]
    fn cultures_by_subculture_and_code() {
        let sources = CultureSources {
            subculture_to_culture: [
                ("sc".to_string(), "wh_main_emp_empire".to_string()),
                ("sd".to_string(), "wh_main_dwf_dwarfs".to_string()),
            ]
            .into(),
            faction_to_subculture: [("f".to_string(), "sd".to_string())].into(),
            subtype_to_factions: [("st".to_string(), vec!["f".to_string()])].into(),
        };
        let set = |key: &str, subtype: &str, faction: &str, sub: &str| SubtypeAndSet {
            key: key.into(),
            agent_subtype: subtype.into(),
            agent_key: String::new(),
            campaign_key: String::new(),
            faction_key: faction.into(),
            subculture: sub.into(),
            for_army: "false".into(),
            for_navy: "false".into(),
        };
        let sets = vec![
            set("a", "x", "", "sc"),
            set("b", "x", "f", ""),
            set("c", "st", "", ""),
            set("d", "emp_thing", "", ""),
            set("e", "none", "", ""),
        ];
        let result = resolve_skill_set_cultures(&sets, &sources);
        assert_eq!(
            result,
            vec![
                ("a".to_string(), "wh_main_emp_empire".to_string()),
                ("b".to_string(), "wh_main_dwf_dwarfs".to_string()),
                ("c".to_string(), "wh_main_dwf_dwarfs".to_string()),
                ("d".to_string(), "wh_main_emp_empire".to_string()),
            ]
        );
        let (_, names) = skill_set_culture_data(&sets, &sources, &get);
        assert_eq!(
            names,
            vec![("wh_main_emp_empire".to_string(), "Empire".to_string())]
        );
    }
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;
    use crate::skills::extract::Effect;

    #[test]
    fn an_attribute_name_keeps_an_astral_character_at_its_end() {
        let get = |key: &str| (key == "unit_attributes_bullet_text_at").then(|| " Name\u{12000}||d ".to_string());
        let skills = vec![TreeSkill {
            title: String::new(),
            description: String::new(),
            x: 0.0,
            y: 0.0,
            img: String::new(),
            effects: vec![Effect {
                key: "a".into(),
                effect_scope: "s".into(),
                level: 1.0,
                value: "1".into(),
                effect_key: "a".into(),
                icon_data: String::new(),
                icon: None,
                priority: None,
                localized_key: None,
                is_good: None,
            }],
            id: "a".into(),
            linked_to_node: None,
            max_level: 1.0,
            orig_indent: String::new(),
            orig_tier: String::new(),
            is_hiddent_in_ui: false,
            node_id: "n".into(),
            faction: String::new(),
            subculture: String::new(),
            unlock_rank: 0.0,
            auto_unlocks: None,
            group: None,
            localized_title: None,
            localized_description: None,
        }];
        let attributes = HashMap::from([("a".to_string(), vec!["at".to_string()])]);
        assert_eq!(pick_effect_attributes(&skills, &attributes, &get)[0].1[0].name, "Name\u{12000}");
    }
}
