//! Shared implementation of the renderer's `writeTextFilesToDirectory` invoke.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::registry::{args_from_json, json_text};

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TextFileToWrite {
    pub relative_path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteTextFilesResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn failure(error: impl Into<String>) -> WriteTextFilesResult {
    WriteTextFilesResult {
        success: false,
        written_files: None,
        error: Some(error.into()),
    }
}

fn write_files(base_directory: String, files: Vec<TextFileToWrite>) -> WriteTextFilesResult {
    if base_directory.is_empty() {
        return failure("No output directory selected");
    }
    if files.is_empty() {
        return failure("No files to write");
    }

    let mut written_files = Vec::with_capacity(files.len());
    for file in files {
        let Some(output_path) = crate::visuals_session::extract::resolve_export_output_path(
            &base_directory,
            &file.relative_path,
        ) else {
            return failure(format!("Invalid output path: {}", file.relative_path));
        };
        let result = (|| {
            if let Some(parent) = output_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&output_path, file.content.as_bytes())
        })();
        if let Err(error) = result {
            return failure(error.to_string());
        }
        written_files.push(output_path.to_string_lossy().into_owned());
    }

    WriteTextFilesResult {
        success: true,
        written_files: Some(written_files),
        error: None,
    }
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteTextFilesArgs {
    pub base_directory: String,
    pub files: Vec<TextFileToWrite>,
}

impl crate::app::AppApi<'_> {
    /// Writes the renderer's text outputs below `base_directory`; `files` is its list, read as the command reads it.
    pub async fn write_text_files_text(&self, base_directory: String, files: serde_json::Value) -> Result<String, CommandError> {
        let args = serde_json::json!({"baseDirectory": base_directory, "files": files}).to_string();
        let args: WriteTextFilesArgs = args_from_json(&args)?;
        json_text(&self.backend.run(None, |ctx| app_write_text_files(ctx, args)).await?)
    }
}

#[specta::specta]
pub async fn app_write_text_files(
    ctx: CommandContext,
    args: WriteTextFilesArgs,
) -> Result<WriteTextFilesResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || Ok(write_files(args.base_directory, args.files)))
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn commands() -> Vec<crate::registry::Command> {
    crate::collect_commands![app_write_text_files]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_directory() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "whmm-text-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    }

    #[test]
    fn writes_nested_utf8_text_and_returns_legacy_shape() {
        let base = temp_directory();
        let result = write_files(
            base.to_string_lossy().into_owned(),
            vec![TextFileToWrite {
                relative_path: "nested/file.txt".into(),
                content: "hello 世界".into(),
            }],
        );

        assert!(result.success);
        let output = base.join("nested").join("file.txt");
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "hello 世界");
        assert_eq!(result.written_files, Some(vec![output.to_string_lossy().into_owned()]));
        assert_eq!(result.error, None);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_empty_inputs_and_unsafe_paths_with_legacy_errors() {
        assert_eq!(
            write_files(String::new(), vec![]).error.as_deref(),
            Some("No output directory selected")
        );
        assert_eq!(
            write_files("out".into(), vec![]).error.as_deref(),
            Some("No files to write")
        );

        let base = temp_directory();
        let result = write_files(
            base.to_string_lossy().into_owned(),
            vec![TextFileToWrite {
                relative_path: "../escape.txt".into(),
                content: "no".into(),
            }],
        );
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("Invalid output path: ../escape.txt"));
        assert_eq!(result.written_files, None);
        assert!(!base.exists());
    }
}
