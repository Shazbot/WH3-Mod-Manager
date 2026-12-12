use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};
use std::fmt;

pub const MANIFEST_NAME: &str = ".whmm-staging-manifest.json";
pub const MANIFEST_VERSION: u32 = 1;
pub const POLICY_ID: &str = "workshop-mod-staging-v2";

pub fn serialize_js_number<S: serde::Serializer>(
    value: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if !value.is_finite() {
        return serializer.serialize_f64(0.0);
    }
    if value.fract() == 0.0 && *value >= 0.0 && *value <= u64::MAX as f64 {
        return serializer.serialize_u64(*value as u64);
    }
    serializer.serialize_f64(*value)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    #[specta(type = f64)]
    pub size: u64,
    #[serde(serialize_with = "serialize_js_number")]
    #[specta(type = f64)]
    pub mtime_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestPolicy {
    pub id: String,
    pub mode: String,
    pub compress_mods: bool,
    pub include_rigid_model_v2: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimizer_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub name: String,
    pub source_path: String,
    pub source_fingerprint: Fingerprint,
    pub destination_fingerprint: Fingerprint,
    pub compressed: bool,
    pub compression_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimizer_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OrderedEntries(pub Vec<(String, ManifestEntry)>);

impl Serialize for OrderedEntries {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, entry) in &self.0 {
            map.serialize_entry(key, entry)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for OrderedEntries {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor;
        impl<'de> Visitor<'de> for EntriesVisitor {
            type Value = OrderedEntries;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a staging manifest entry object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(OrderedEntries(entries))
            }
        }
        deserializer.deserialize_map(EntriesVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u32,
    pub policy: ManifestPolicy,
    pub entries: OrderedEntries,
}

#[derive(Debug, Clone, Default)]
pub struct ManifestRead {
    pub manifest: Option<Manifest>,
    pub present: bool,
    pub warning: Option<String>,
}

pub fn entry<'a>(manifest: &'a Manifest, name: &str) -> Option<&'a ManifestEntry> {
    manifest
        .entries
        .0
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

pub fn serialize(manifest: &Manifest) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(manifest).map(|mut text| {
        text.push('\n');
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s21_manifest_golden_preserves_js_numbers_and_optional_fields() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../test/fixtures/s21WorkshopStagingGolden.json");
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let manifest: Manifest = serde_json::from_value(fixture["manifest"].clone()).unwrap();
        let actual = serialize(&manifest).unwrap();
        let actual_value: serde_json::Value = serde_json::from_str(&actual).unwrap();
        assert_eq!(actual_value, fixture["manifest"]);
        assert!(actual.contains("1767323045000"));
        assert!(actual.contains("1767323045123.456"));
        assert!(!actual.contains("optimizerKey"));
    }
}
