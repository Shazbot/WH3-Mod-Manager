use serde::{Deserialize, Serialize};

pub(crate) const MIN_BYTES: u64 = 4096;
pub(crate) const LARGE_FILE_BYTES: u64 = 100 * 1024 * 1024;
pub(crate) const SAMPLE_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const RIGID_MIN_BYTES: u64 = 256 * 1024;
pub(crate) const ZSTD_LEVEL: i32 = 3;

pub(crate) fn threshold(bytes: u64) -> Option<f64> {
    match bytes {
        0..MIN_BYTES => None,
        MIN_BYTES..65536 => Some(85.0),
        65536..1048576 => Some(92.0),
        1048576..=LARGE_FILE_BYTES => Some(95.0),
        _ => Some(97.0),
    }
}

pub(crate) fn ratio_percent(compressed: u64, original: u64) -> f64 {
    if original == 0 {
        f64::INFINITY
    } else {
        compressed as f64 / original as f64 * 100.0
    }
}

pub(crate) fn selected_codec(
    bytes: u64,
    lz4: Option<f64>,
    zstd: Option<f64>,
) -> Option<&'static str> {
    let max = threshold(bytes)?;
    let lz4 = lz4.filter(|r| r.is_finite() && *r < max);
    let zstd = zstd.filter(|r| r.is_finite() && *r < max);
    match (lz4, zstd) {
        (None, None) => None,
        (None, Some(_)) => Some("ZSTD"),
        (Some(_), None) => Some("LZ4"),
        (Some(l), Some(z)) if z <= l - 10.0 => Some("ZSTD"),
        (Some(_), Some(_)) => Some("LZ4"),
    }
}

pub(crate) fn rigid_eligible(bytes: u64, compressed: u64) -> bool {
    bytes >= RIGID_MIN_BYTES && ratio_percent(compressed, bytes) <= 75.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MethodStats {
    #[specta(type = f64)]
    pub count: u64,
    #[specta(type = f64)]
    pub stored_bytes: u64,
}
pub type MethodStatsByMethod = std::collections::BTreeMap<String, MethodStats>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CodecResult {
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub compressed_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileAnalysis {
    pub file_name: String,
    pub extension: String,
    #[specta(type = f64)]
    pub stored_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub original_bytes: Option<u64>,
    pub existing_method: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_ratio_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lz4: Option<CodecResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zstd: Option<CodecResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub savings_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_vanilla_precedent: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_rigid_model_v2: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackAnalysis {
    pub pack_path: String,
    pub pack_name: String,
    #[specta(type = f64)]
    pub current_size: u64,
    #[specta(type = f64)]
    pub projected_size: u64,
    #[specta(type = f64)]
    pub bytes_saved: u64,
    pub whole_pack_percent_saved: f64,
    #[specta(type = f64)]
    pub projected_size_including_rigid_model_v2: u64,
    pub whole_pack_percent_saved_including_rigid_model_v2: f64,
    #[specta(type = f64)]
    pub file_count: u64,
    #[specta(type = f64)]
    pub tested_count: u64,
    #[specta(type = f64)]
    pub skipped_count: u64,
    #[specta(type = f64)]
    pub error_count: u64,
    #[specta(type = f64)]
    pub accepted_count: u64,
    #[specta(type = f64)]
    pub sampled_rejected_count: u64,
    pub existing: MethodStatsByMethod,
    #[specta(type = std::collections::BTreeMap<String, f64>)]
    pub existing_counts: std::collections::BTreeMap<String, u64>,
    #[specta(type = std::collections::BTreeMap<String, f64>)]
    pub existing_stored_bytes: std::collections::BTreeMap<String, u64>,
    pub top_wins: Vec<FileAnalysis>,
    pub rigid_model_v2_wins: Vec<FileAnalysis>,
    pub file_results: Vec<FileAnalysis>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub success: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Overall {
    #[specta(type = f64)]
    pub current_size: u64,
    #[specta(type = f64)]
    pub projected_size: u64,
    #[specta(type = f64)]
    pub bytes_saved: u64,
    pub whole_pack_percent_saved: f64,
    #[specta(type = f64)]
    pub projected_size_including_rigid_model_v2: u64,
    pub whole_pack_percent_saved_including_rigid_model_v2: f64,
    #[specta(type = f64)]
    pub pack_count: u64,
    #[specta(type = f64)]
    pub analyzed_pack_count: u64,
    #[specta(type = f64)]
    pub tested_count: u64,
    #[specta(type = f64)]
    pub skipped_count: u64,
    #[specta(type = f64)]
    pub error_count: u64,
    #[specta(type = f64)]
    pub accepted_count: u64,
    #[specta(type = f64)]
    pub sampled_rejected_count: u64,
    pub existing: MethodStatsByMethod,
    #[specta(type = std::collections::BTreeMap<String, f64>)]
    pub existing_counts: std::collections::BTreeMap<String, u64>,
    #[specta(type = std::collections::BTreeMap<String, f64>)]
    pub existing_stored_bytes: std::collections::BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    pub status: String,
    pub packs: Vec<PackAnalysis>,
    pub overall: Overall,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub requested_pack_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisProgress {
    pub phase: String,
    #[specta(type = f64)]
    pub pack_index: u64,
    #[specta(type = f64)]
    pub pack_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub file_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub file_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub tested_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub skipped_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub error_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub accepted_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisArgs {
    pub packs: Vec<String>,
    pub csv_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressArgs {
    pub pack_path: String,
    pub include_rigid_model_v2: bool,
    pub allow_no_eligible: bool,
    pub backup: Option<BackupOptions>,
    pub output_path: Option<String>,
    pub csv_path: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BackupOptions {
    pub dir: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub original_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub compressed_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub compressed_file_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
