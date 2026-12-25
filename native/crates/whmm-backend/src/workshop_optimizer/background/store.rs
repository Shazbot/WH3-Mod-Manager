use std::fmt;
use std::path::Path;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![workshop_optimizer_run_report_load]
}

const REPORT_FILE: &str = "workshop-optimizer-last-run.json";

pub async fn save(user_data: &Path, report_json: &str) -> std::io::Result<()> {
    let user_data = user_data.to_owned();
    let report_json = report_json.as_bytes().to_owned();
    // The blocking operation owns cleanup even if its asynchronous caller is dropped.
    tokio::task::spawn_blocking(move || save_file(&user_data, &report_json))
        .await
        .map_err(std::io::Error::other)?
}

fn save_file(user_data: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = user_data.join(REPORT_FILE);
    let id = whmm_native_patches::helper::host::random_uuid();
    let temp = user_data.join(format!("{REPORT_FILE}.{id}.tmp"));
    let result = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, target));
    let _ = std::fs::remove_file(temp);
    result
}

struct ReportHeader {
    version_one: bool,
    mods_array: bool,
}

impl<'de> Deserialize<'de> for ReportHeader {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HeaderVisitor;
        impl<'de> Visitor<'de> for HeaderVisitor {
            type Value = ReportHeader;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an optimizer report object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut header = ReportHeader {
                    version_one: false,
                    mods_array: false,
                };
                while let Some((key, value)) = map.next_entry::<&RawValue, &RawValue>()? {
                    // Ignore any unrelated property, even if its key or value contains an
                    // escaped surrogate which cannot be represented in a Rust String.
                    match serde_json::from_str::<String>(key.get()).as_deref() {
                        Ok("version") => {
                            header.version_one =
                                serde_json::from_str::<f64>(value.get()).ok() == Some(1.0)
                        }
                        Ok("mods") => header.mods_array = value.get().starts_with('['),
                        _ => {}
                    }
                }
                Ok(header)
            }
        }

        deserializer.deserialize_map(HeaderVisitor)
    }
}

fn validate_report(bytes: &[u8]) -> Option<String> {
    // Node's UTF-8 read replaces invalid bytes and leaves a leading BOM in place.
    let text = String::from_utf8_lossy(bytes);
    let ReportHeader {
        version_one,
        mods_array,
    } = serde_json::from_str(&text).ok()?;
    (version_one && mods_array).then(|| text.into_owned())
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReportLoadArgs {
    pub user_data_dir: String,
}

/// Return the validated JSON text so the desktop adapter can parse it without
/// losing extra data, duplicate-key behavior or UTF-16 surrogate escapes.
#[specta::specta]
pub async fn workshop_optimizer_run_report_load(
    ctx: CommandContext,
    args: ReportLoadArgs,
) -> Result<Option<String>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let bytes = std::fs::read(Path::new(&args.user_data_dir).join(REPORT_FILE)).ok()?;
            validate_report(&bytes)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_header_without_coercing_the_document() {
        for text in [
            r#"{"version":1.0,"mods":[{}],"extra":1e999}"#,
            r#"{"version":0,"version":1,"mods":{},"mods":[1],"\ud800":"\udc00"}"#,
            r#"{"versio\u006e":1,"\u006dods":[],"extra":"\ud800"}"#,
        ] {
            assert_eq!(validate_report(text.as_bytes()).as_deref(), Some(text));
        }
        for text in [
            r#"null"#,
            r#"{"version":"1","mods":[]}"#,
            r#"{"version":1,"mods":[],"mods":{}}"#,
            r#"{"version":1,"mods":[],"bad":"\uXXXX"}"#,
            "\u{feff}{\"version\":1,\"mods\":[]}",
        ] {
            assert!(validate_report(text.as_bytes()).is_none(), "{text}");
        }
        assert_eq!(
            validate_report(b"{\"version\":1,\"mods\":[],\"x\":\"\xff\"}").unwrap(),
            "{\"version\":1,\"mods\":[],\"x\":\"\u{fffd}\"}",
        );
    }

    #[tokio::test]
    async fn save_replaces_the_report_and_cleans_up_on_error() {
        struct TempTree(std::path::PathBuf);
        impl Drop for TempTree {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = TempTree(std::env::temp_dir().join(format!(
            "whmm-s23-report-{}",
            whmm_native_patches::helper::host::random_uuid()
        )));
        std::fs::create_dir(&directory.0).unwrap();
        let target = directory.0.join(REPORT_FILE);
        for report in [r#"{"version":1,"mods":[]}"#, r#"{"version":1,"mods":[1]}"#] {
            save(&directory.0, report).await.unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), report);
        }
        std::fs::remove_file(&target).unwrap();
        std::fs::create_dir(&target).unwrap();
        assert!(save(&directory.0, "{}").await.is_err());
        assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 1);
        assert!(save(&directory.0.join("missing"), "{}").await.is_err());
    }
}
