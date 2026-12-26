//! Generates the launch translation table (`$OUT_DIR/launch_i18n.rs`) from `locales/*/translation.json`: the keys the
//! launch translates, with their plural forms, for every language.
//! `src/app/launch_i18n.rs` includes it. The locale files are flat string maps; a tiny reader is enough and keeps the
//! build script free of dependencies.
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// The keys the launch translates. A plural key is listed by its base name; every
/// `<base>_<category>` entry is taken too.
const KEYS: &[&str] = &[
    "automaticWorkshopStagingCleanupFailed",
    "automaticWorkshopStagingClearFailed",
    "automaticWorkshopStagingFailed",
    "automaticWorkshopStagingFolderSizeFailed",
    "automaticWorkshopStagingGameRunning",
    "automaticWorkshopStagingInsufficientSpace",
    "automaticWorkshopStagingOptimizeFailed",
    "automaticWorkshopStagingOptimizeUnavailable",
    "windowsOnlyFeature",
    "protontricksRequired",
    "automaticWorkshopStagingSymlinkUnavailable",
    "automaticWorkshopStagingWarning",
    "epicAppNameNotFound",
    "epicOpenFailed",
    "epicLaunchTimeout",
    "epicNativePatchesUnsupported",
    "compressModsOnUploadFailed",
    "optimizeNowUpToDate",
    "optimizerSummaryLine",
    "workshopOptimizerCacheBusy",
    "workshopOptimizerCacheClearFailed",
    "workshopOptimizerReportMissing",
    // The update question and error box (`src/index.ts`).
    "cancel",
    "updateFailed",
    "updateFailedMessage",
    "updateNow",
    "updateReady",
    "updateReadyMessage",
];

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) {
        self.skip_space();
        assert!(
            self.bytes.get(self.at) == Some(&byte),
            "locale JSON: expected {:?} at byte {}",
            byte as char,
            self.at
        );
        self.at += 1;
    }

    fn hex4(&mut self) -> u32 {
        let text = std::str::from_utf8(&self.bytes[self.at..self.at + 4])
            .expect("locale JSON: bad escape");
        self.at += 4;
        u32::from_str_radix(text, 16).expect("locale JSON: bad \\u escape")
    }

    fn string(&mut self) -> String {
        self.expect(b'"');
        let mut out: Vec<u16> = Vec::new();
        loop {
            let byte = self.bytes[self.at];
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escape = self.bytes[self.at];
                    self.at += 1;
                    let unit = match escape {
                        b'n' => 10,
                        b't' => 9,
                        b'r' => 13,
                        b'b' => 8,
                        b'f' => 12,
                        b'u' => self.hex4() as u16,
                        other => u16::from(other),
                    };
                    out.push(unit);
                }
                _ => {
                    // A UTF-8 sequence: copy it whole.
                    let length = match byte {
                        0x00..=0x7F => 1,
                        0xC0..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        _ => 4,
                    };
                    let chunk = &self.bytes[self.at - 1..self.at - 1 + length];
                    self.at += length - 1;
                    out.extend(
                        std::str::from_utf8(chunk)
                            .expect("locale JSON: bad UTF-8")
                            .encode_utf16(),
                    );
                }
            }
        }
        String::from_utf16(&out).expect("locale JSON: lone surrogate")
    }

    /// Skips a value that is not a string (the locale files have none; tolerated rather than mis-parsed).
    fn skip_value(&mut self) {
        self.skip_space();
        let mut depth = 0usize;
        while self.at < self.bytes.len() {
            match self.bytes[self.at] {
                b'"' => {
                    self.string();
                    if depth == 0 {
                        return;
                    }
                    continue;
                }
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth == 0 => return,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        self.at += 1;
                        return;
                    }
                }
                b',' if depth == 0 => return,
                _ => {}
            }
            self.at += 1;
        }
    }
}

fn read_flat(path: &Path) -> Vec<(String, String)> {
    let bytes =
        fs::read(path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    let mut reader = Reader {
        bytes: &bytes,
        at: 0,
    };
    reader.expect(b'{');
    let mut entries = Vec::new();
    loop {
        reader.skip_space();
        if reader.bytes[reader.at] == b'}' {
            break;
        }
        let key = reader.string();
        reader.expect(b':');
        reader.skip_space();
        if reader.bytes[reader.at] == b'"' {
            entries.push((key, reader.string()));
        } else {
            reader.skip_value();
        }
        reader.skip_space();
        if reader.bytes[reader.at] == b',' {
            reader.at += 1;
        }
    }
    entries
}

fn wanted(key: &str) -> bool {
    KEYS.iter().any(|base| {
        key == *base
            || key
                .strip_prefix(base)
                .is_some_and(|rest| rest.starts_with('_'))
    })
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let locales = manifest.join("../../../locales");
    println!("cargo:rerun-if-changed={}", locales.display());
    let mut languages: Vec<String> = fs::read_dir(&locales)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", locales.display()))
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("translation.json").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    languages.sort();
    let mut out = String::from("/// Generated by `build.rs` from `locales/*/translation.json`.\npub static LAUNCH_I18N: &[(&str, &[(&str, &str)])] = &[\n");
    for language in &languages {
        let file = locales.join(language).join("translation.json");
        println!("cargo:rerun-if-changed={}", file.display());
        let mut entries: Vec<(String, String)> = read_flat(&file)
            .into_iter()
            .filter(|(key, _)| wanted(key))
            .collect();
        entries.sort();
        let _ = writeln!(out, "    ({language:?}, &[");
        for (key, value) in entries {
            let _ = writeln!(out, "        ({key:?}, {value:?}),");
        }
        out.push_str("    ]),\n");
    }
    out.push_str("];\n");
    let target = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("launch_i18n.rs");
    fs::write(target, out).expect("write launch_i18n.rs");
}
