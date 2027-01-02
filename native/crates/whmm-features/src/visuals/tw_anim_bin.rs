//! `src/visuals/twAnimBin.ts`: the `.anim` clip paths of an animation bin and its standing idle entry.
use std::collections::HashSet;

use serde::Serialize;
use whmm_core::js::{js_trim, lower};

use super::anim_slots::{categorize, slot_name, AnimationCategory};

/// `AnimationSelectionProfile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationProfile {
    Ground,
    Flying,
    Rider,
    RiderFlying,
}

impl AnimationProfile {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "ground" => Some(Self::Ground),
            "flying" => Some(Self::Flying),
            "rider" => Some(Self::Rider),
            "riderFlying" => Some(Self::RiderFlying),
            _ => None,
        }
    }

    /// `STANDING_SLOTS`: the standing slot and the first and last idle slot.
    fn slots(self) -> (u32, u32, u32) {
        match self {
            Self::Ground => (1, 32, 41),
            Self::Flying => (87, 88, 92),
            Self::Rider => (1706, 1964, 1973),
            Self::RiderFlying => (1756, 1757, 1761),
        }
    }
}

/// `String.prototype.replace(/\//g, "\\").toLowerCase()`.
fn clip_key(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

/// `extractBinAnimClipPaths`: scans every offset for a little-endian u16 length (6 to 400) followed by that many
/// printable ASCII bytes ending in `.anim`; paths are lower-cased with `\` separators, in first-seen order.
pub fn extract_bin_anim_clip_paths(data: &[u8]) -> Vec<String> {
    let mut clips = Vec::new();
    let mut seen = HashSet::new();
    let mut offset = 0usize;
    while offset + 2 < data.len() {
        let length = usize::from(u16::from_le_bytes([data[offset], data[offset + 1]]));
        if !(6..=400).contains(&length) || offset + 2 + length > data.len() {
            offset += 1;
            continue;
        }
        let bytes = &data[offset + 2..offset + 2 + length];
        let printable = bytes.iter().all(|&b| (0x20..=0x7e).contains(&b));
        if !printable || !bytes[length - 5..].eq_ignore_ascii_case(b".anim") {
            offset += 1;
            continue;
        }
        let text = std::str::from_utf8(bytes).unwrap_or_default();
        let clip = clip_key(text);
        if seen.insert(clip.clone()) {
            clips.push(clip);
        }
        offset += 1 + length + 1;
    }
    clips
}

struct Clip {
    path: String,
    metadata_path: String,
}

struct BinEntry {
    slot: u32,
    clips: Vec<Clip>,
}

struct Cursor<'a> {
    data: &'a [u8],
    offset: usize,
}

impl Cursor<'_> {
    fn need(&self, bytes: usize) -> Option<()> {
        (self.offset.checked_add(bytes)? <= self.data.len()).then_some(())
    }

    fn u32(&mut self) -> Option<u32> {
        self.need(4)?;
        let value = u32::from_le_bytes(self.data[self.offset..self.offset + 4].try_into().ok()?);
        self.offset += 4;
        Some(value)
    }

    fn skip(&mut self, bytes: usize) -> Option<()> {
        self.need(bytes)?;
        self.offset += bytes;
        Some(())
    }

    /// A u16 length and that many Latin-1 bytes.
    fn string(&mut self) -> Option<String> {
        self.need(2)?;
        let length = usize::from(u16::from_le_bytes([self.data[self.offset], self.data[self.offset + 1]]));
        self.offset += 2;
        self.need(length)?;
        let text = self.data[self.offset..self.offset + length].iter().map(|&b| char::from(b)).collect();
        self.offset += length;
        Some(text)
    }
}

/// `parseBinEntries`: a WH3 (version 4) or 3K (version 2) bin; `None` for any other layout or a truncated file.
fn parse_bin_entries(data: &[u8]) -> Option<Vec<BinEntry>> {
    let mut cursor = Cursor { data, offset: 0 };
    match cursor.u32()? {
        4 => {
            cursor.skip(4)?; // sub-version
            for _ in 0..5 {
                cursor.string()?; // name, mount bin, rider bin, skeleton, locomotion graph
            }
        }
        2 => {
            for _ in 0..4 {
                cursor.string()?; // name, mount bin, rider bin, skeleton
            }
        }
        _ => return None,
    }
    cursor.skip(2)?; // flags
    let entry_count = cursor.u32()?;
    let mut entries = Vec::new();
    for _ in 0..entry_count {
        let slot = cursor.u32()?;
        cursor.skip(4 + 4 + 4 + 1)?; // blend in, selection weight, weapon bools, unknown bool
        let variant_count = cursor.u32()?;
        let mut clips = Vec::new();
        for _ in 0..variant_count {
            let path = cursor.string()?;
            let metadata_path = cursor.string()?;
            cursor.string()?; // sound meta
            clips.push(Clip { path, metadata_path });
        }
        entries.push(BinEntry { slot, clips });
    }
    Some(entries)
}

/// One clip of a table's slot. `path` and `metadata_path` are spelled like [`StandingEntry`]'s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BinAnimation {
    /// The slot's name, `SLOT_<number>` for a number the list does not know.
    pub slot: String,
    pub category: AnimationCategory,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub metadata_path: Option<String>,
}

/// Every clip of the table, by slot number (ties in file order), blank paths skipped; `None` for an unreadable table.
pub fn list_bin_animations(data: &[u8]) -> Option<Vec<BinAnimation>> {
    let mut entries = parse_bin_entries(data)?;
    entries.sort_by_key(|entry| entry.slot);
    let mut animations = Vec::new();
    for entry in &entries {
        let known = slot_name(entry.slot);
        let category = known.map_or(AnimationCategory::Other, categorize);
        let slot = known.map_or_else(|| format!("SLOT_{}", entry.slot), str::to_string);
        for clip in entry.clips.iter().filter(|clip| !js_trim(&clip.path).is_empty()) {
            let metadata = js_trim(&clip.metadata_path);
            animations.push(BinAnimation {
                slot: slot.clone(),
                category,
                path: clip_key(&clip.path),
                metadata_path: (!metadata.is_empty()).then(|| metadata.to_string()),
            });
        }
    }
    Some(animations)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandingEntry {
    pub clip: String,
    pub metadata_path: Option<String>,
}

/// `pickBinStandingEntry`: the profile's first idle slot with a clip, else its standing slot; `riderFlying` falls back
/// to `rider`, every profile to `ground`. Ties on a slot keep file order.
pub fn pick_bin_standing_entry(data: &[u8], profile: AnimationProfile) -> Option<StandingEntry> {
    let entries = parse_bin_entries(data)?;
    let first_clip = |in_slots: &dyn Fn(u32) -> bool| -> Option<&Clip> {
        entries
            .iter()
            .filter(|e| in_slots(e.slot) && e.clips.iter().any(|c| !js_trim(&c.path).is_empty()))
            .min_by_key(|e| e.slot)
            .and_then(|e| e.clips.iter().find(|c| !js_trim(&c.path).is_empty()))
    };
    let pick_profile = |family: AnimationProfile| {
        let (stand, idle_first, idle_last) = family.slots();
        first_clip(&|slot| slot >= idle_first && slot <= idle_last).or_else(|| first_clip(&|slot| slot == stand))
    };
    let picked = pick_profile(profile)
        .or_else(|| if profile == AnimationProfile::RiderFlying { pick_profile(AnimationProfile::Rider) } else { None })
        .or_else(|| pick_profile(AnimationProfile::Ground))?;
    let metadata = js_trim(&picked.metadata_path);
    Some(StandingEntry {
        clip: clip_key(&picked.path),
        metadata_path: (!metadata.is_empty()).then(|| metadata.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(out: &mut Vec<u8>, text: &str) {
        out.extend_from_slice(&(text.len() as u16).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
    }

    /// A bin: `version` 4 has a sub-version field and five header strings, version 2 has none and four.
    fn bin(version: u32, entries: &[(u32, &[(&str, &str)])]) -> Vec<u8> {
        let mut out = version.to_le_bytes().to_vec();
        if version == 4 {
            out.extend_from_slice(&[0; 4]);
        }
        for name in ["name", "mount", "rider", "skel", "loco"].iter().take(if version == 4 { 5 } else { 4 }) {
            string(&mut out, name);
        }
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (slot, variants) in entries {
            out.extend_from_slice(&slot.to_le_bytes());
            out.extend_from_slice(&[0; 13]);
            out.extend_from_slice(&(variants.len() as u32).to_le_bytes());
            for (path, metadata) in *variants {
                string(&mut out, path);
                string(&mut out, metadata);
                string(&mut out, "sound");
            }
        }
        out
    }

    fn pick(data: &[u8], profile: AnimationProfile) -> Option<(String, Option<String>)> {
        pick_bin_standing_entry(data, profile).map(|s| (s.clip, s.metadata_path))
    }

    #[test]
    fn clip_paths_are_scanned_at_every_offset() {
        let mut data = vec![0xFF, 0x7F];
        string(&mut data, "Animations/Battle/A_Idle.ANIM");
        string(&mut data, "animations\\battle\\a_idle.anim"); // the same clip once lower-cased
        string(&mut data, "short");
        string(&mut data, "animations/not_a_clip.txt");
        string(&mut data, "a.anim"); // length 6: the smallest accepted
        string(&mut data, "\u{1}control chars.anim");
        data.extend_from_slice(&[0x02]);
        assert_eq!(extract_bin_anim_clip_paths(&data), ["animations\\battle\\a_idle.anim", "a.anim"]);
        assert!(extract_bin_anim_clip_paths(&[]).is_empty());
        assert!(extract_bin_anim_clip_paths(&[6, 0]).is_empty());
    }

    #[test]
    fn standing_entry_by_profile_and_version() {
        let entries: &[(u32, &[(&str, &str)])] = &[
            (1, &[("A/Stand.anim", " m_stand ")]),
            (41, &[("a/late_idle.anim", "m41")]),
            (33, &[("", "blank"), ("a/idle33.anim", "m33")]),
            (34, &[("a/idle34.anim", "m34")]),
            (88, &[("a/fly.anim", "")]),
            (1706, &[("a/rider_stand.anim", "")]),
            (1964, &[("a/rider_idle.anim", "mr")]),
            (1757, &[("   ", "x")]),
            (1756, &[("a/rfly_stand.anim", "")]),
        ];
        for version in [4, 2] {
            let data = bin(version, entries);
            // The lowest slot in the idle range with a non-blank clip: 33 (its blank first variant is skipped).
            assert_eq!(
                pick(&data, AnimationProfile::Ground),
                Some(("a\\idle33.anim".into(), Some("m33".into()))),
                "v{version}"
            );
            assert_eq!(pick(&data, AnimationProfile::Flying), Some(("a\\fly.anim".into(), None)));
            assert_eq!(pick(&data, AnimationProfile::Rider), Some(("a\\rider_idle.anim".into(), Some("mr".into()))));
            // Slot 1757 is blank, so riderFlying takes its own stand slot 1756.
            assert_eq!(pick(&data, AnimationProfile::RiderFlying), Some(("a\\rfly_stand.anim".into(), None)));
        }
        // Fallbacks: a profile with nothing goes to ground; riderFlying tries rider first.
        let only_ground = bin(4, &[(1, &[("g/stand.anim", "")])]);
        for profile in [AnimationProfile::Flying, AnimationProfile::Rider, AnimationProfile::RiderFlying] {
            assert_eq!(pick(&only_ground, profile), Some(("g\\stand.anim".into(), None)));
        }
        let rider_only = bin(4, &[(1706, &[("r/stand.anim", "")]), (1, &[("g/stand.anim", "")])]);
        assert_eq!(pick(&rider_only, AnimationProfile::RiderFlying), Some(("r\\stand.anim".into(), None)));
        assert_eq!(pick(&rider_only, AnimationProfile::Flying), Some(("g\\stand.anim".into(), None)));
        // Ties on a slot keep file order.
        let ties = bin(4, &[(35, &[("first.anim", "")]), (35, &[("second.anim", "")])]);
        assert_eq!(pick(&ties, AnimationProfile::Ground), Some(("first.anim".into(), None)));
        assert_eq!(pick(&bin(4, &[]), AnimationProfile::Ground), None);
    }

    #[test]
    fn all_clips_are_listed_by_slot() {
        let data = bin(4, &[(2261, &[("z.anim", "")]), (1, &[("A/Stand.anim", " m "), (" ", "blank"), ("b.anim", "")])]);
        let listed: Vec<_> = list_bin_animations(&data)
            .unwrap()
            .into_iter()
            .map(|a| (a.slot, a.category, a.path, a.metadata_path))
            .collect();
        assert_eq!(
            listed,
            [
                ("STAND".into(), AnimationCategory::Idle, "a\\stand.anim".into(), Some("m".into())),
                ("STAND".into(), AnimationCategory::Idle, "b.anim".into(), None),
                ("SLOT_2261".into(), AnimationCategory::Other, "z.anim".into(), None),
            ]
        );
        assert_eq!(list_bin_animations(&[]), None);
    }

    #[test]
    fn unexpected_layouts_have_no_entry() {
        assert_eq!(pick(&[], AnimationProfile::Ground), None);
        assert_eq!(pick(&bin(3, &[]), AnimationProfile::Ground), None);
        let mut cut = bin(4, &[(1, &[("a/stand.anim", "")])]);
        cut.truncate(cut.len() - 1);
        assert_eq!(pick(&cut, AnimationProfile::Ground), None);
        // Version 2 has no sub-version field: read as version 4 the strings would be shifted.
        let v2 = bin(2, &[(1, &[("a/stand.anim", "")])]);
        assert_eq!(pick(&v2, AnimationProfile::Ground), Some(("a\\stand.anim".into(), None)));
        assert_eq!(AnimationProfile::from_name("riderFlying"), Some(AnimationProfile::RiderFlying));
        assert_eq!(AnimationProfile::from_name("bogus"), None);
    }
}
