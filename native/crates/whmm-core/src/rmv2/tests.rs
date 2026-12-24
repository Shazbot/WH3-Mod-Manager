// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Mutated and truncated models never panic. The seeds are the models of the headless parity corpus.
use proptest::prelude::*;

use super::*;
use crate::json::Json;
use crate::pack::{read_pack_index_from, PackGame};

use super::testmodel::{model, TestPart};

const CORPUS: &[u8] =
    include_bytes!("../../../../../test/fixtures/headlessParity/corpus/rigid.pack");

fn seeds() -> Vec<(String, Vec<u8>)> {
    let index = read_pack_index_from(
        CORPUS,
        CORPUS.len() as u64,
        "rigid.pack",
        "rigid.pack".into(),
        PackGame::Wh3,
        1 << 24,
    )
    .expect("corpus pack");
    index
        .entries
        .iter()
        .map(|entry| {
            let start = entry.start_pos as usize;
            let bytes = CORPUS[start..start + entry.file_size as usize].to_vec();
            (entry.name.clone(), bytes)
        })
        .collect()
}

struct Slice<'a>(&'a [u8]);

impl RangeSource for Slice<'_> {
    type Error = ();
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read(&mut self, offset: u64, length: usize) -> std::result::Result<Vec<u8>, ()> {
        let start = offset as usize;
        Ok(self.0[start..start + length].to_vec())
    }
}

/// Every reader over one input; they must return, not panic.
fn read_all(bytes: &[u8]) {
    for texture_slots_only in [false, true] {
        if let Ok(model) = parse_rmv2(bytes, ParseOptions { texture_slots_only }) {
            for part in model.lods.iter().flat_map(|lod| &lod.parts) {
                let side = (model.version, part, bytes);
                let changes = compare_part_geometry(side, side);
                assert!(texture_slots_only || changes.is_ok_and(|c| c.index_changed == 0));
            }
        }
    }
    let _ = parse_rmv2_texture_metadata(&mut Slice(bytes), MetadataLimits::default());
}

#[test]
fn corpus_models_parse() {
    let seeds = seeds();
    assert!(seeds.len() > 15);
    let parsed = seeds
        .iter()
        .filter(|(_, bytes)| parse_rmv2(bytes, ParseOptions::default()).is_ok())
        .count();
    assert!(parsed > 10, "{parsed} of {}", seeds.len());
    for (_, bytes) in &seeds {
        read_all(bytes);
        for length in 0..bytes.len() {
            read_all(&bytes[..length]);
        }
    }
}

/// The metadata reader agrees with the whole-model reader on the slots of every model both accept.
#[test]
fn metadata_matches_the_whole_model() {
    for (name, bytes) in seeds() {
        let options = ParseOptions {
            texture_slots_only: true,
        };
        let Ok(model) = parse_rmv2(&bytes, options) else {
            continue;
        };
        let metadata = parse_rmv2_texture_metadata(&mut Slice(&bytes), MetadataLimits::default())
            .expect(&name);
        for (lod, parts) in model.lods.iter().zip(&metadata.lods) {
            assert_eq!(lod.parts.len(), parts.len(), "{name}");
            for (part, read) in lod.parts.iter().zip(parts) {
                assert_eq!(part.textures, read.textures, "{name}");
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4000))]

    #[test]
    fn mutated_models_never_panic(
        seed in 0..64usize,
        edits in prop::collection::vec((any::<prop::sample::Index>(), any::<u32>(), 0..3u8), 1..12),
        cut in any::<prop::sample::Index>(),
        truncate in any::<bool>(),
    ) {
        let seeds = seeds();
        let mut bytes = seeds[seed % seeds.len()].1.clone();
        for (at, value, kind) in edits {
            let at = at.index(bytes.len());
            match kind {
                0 => bytes[at] = value as u8,
                // Small and huge 32-bit values reach the count, size and offset checks.
                kind => {
                    let value = if kind == 1 { value % 4096 } else { u32::MAX - value % 16 };
                    for (slot, byte) in bytes[at..].iter_mut().zip(value.to_le_bytes()) {
                        *slot = byte;
                    }
                }
            }
        }
        if truncate {
            bytes.truncate(cut.index(bytes.len()));
        }
        read_all(&bytes);
    }

    #[test]
    fn arbitrary_bytes_never_panic(tail in prop::collection::vec(any::<u8>(), 0..2048), version in 6..9u32) {
        let mut bytes = b"RMV2".to_vec();
        bytes.extend(version.to_le_bytes());
        bytes.extend(tail);
        read_all(&bytes);
    }
}

/// A source of `length` bytes that begins with `bytes` and records what is read from it.
struct Recorded<'a> {
    bytes: &'a [u8],
    length: u64,
    requests: Vec<(u64, u64)>,
    short: bool,
}

impl<'a> Recorded<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Recorded {
            bytes,
            length: bytes.len() as u64,
            requests: Vec::new(),
            short: false,
        }
    }

    fn reads(&self, range: std::ops::Range<u64>) -> bool {
        self.requests
            .iter()
            .any(|&(offset, size)| offset < range.end && offset + size > range.start)
    }
}

impl RangeSource for Recorded<'_> {
    type Error = ();
    fn len(&self) -> u64 {
        self.length
    }
    fn read(&mut self, offset: u64, length: usize) -> std::result::Result<Vec<u8>, ()> {
        self.requests.push((offset, length as u64));
        let mut out = vec![0; length - usize::from(self.short)];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = self.bytes.get(offset as usize + i).copied().unwrap_or(0);
        }
        Ok(out)
    }
}

fn one_part(part: TestPart) -> Vec<u8> {
    model(&[vec![part]], &[0], 0, &[], None)
}

fn message(bytes: &[u8]) -> String {
    parse_rmv2(bytes, ParseOptions::default())
        .expect_err("refused")
        .message
}

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

const PART: usize = 168;

#[test]
fn metadata_skips_virtual_geometry() {
    let mut bytes = one_part(TestPart::new());
    let vertex_offset = u32::from_le_bytes(bytes[PART + 8..PART + 12].try_into().unwrap()) as usize;
    let count = 4_000_000;
    let index_offset = vertex_offset + count * 32;
    put(&mut bytes, PART + 4, index_offset as u32 + 6);
    put(&mut bytes, PART + 12, count as u32);
    put(&mut bytes, PART + 16, index_offset as u32);
    put(&mut bytes, 144, count as u32 * 32);
    let mut source = Recorded::new(&bytes);
    source.length = (PART + index_offset + 6) as u64;
    let read = parse_rmv2_texture_metadata(&mut source, MetadataLimits::default()).expect("read");
    let requested: u64 = source.requests.iter().map(|r| r.1).sum();
    assert_eq!(read.metadata_bytes_read, requested);
    assert!(requested < 4096);
    assert!(!source.reads((PART + vertex_offset) as u64..source.length));
    assert_eq!(
        read.lods[0][0].textures.as_ref().unwrap()[0].path,
        "diffuse.dds"
    );
}

#[test]
fn large_material_padding_is_read_record_by_record() {
    let bytes = one_part(TestPart {
        material_padding: 100_000,
        alpha: vec![1],
        ..TestPart::new()
    });
    let records_end = (PART + 80 + 860 + 2 * 260 + 8) as u64;
    let mut source = Recorded::new(&bytes);
    let read = parse_rmv2_texture_metadata(&mut source, MetadataLimits::default()).expect("read");
    assert_eq!(read.lods[0][0].textures.as_ref().unwrap().len(), 2);
    assert!(!source.reads(records_end..records_end + 100_000));
}

#[test]
fn metadata_refuses_short_reads_budgets_and_bad_bounds() {
    let bytes = one_part(TestPart::new());
    let failure = |source: &mut Recorded, limits| match parse_rmv2_texture_metadata(source, limits)
    {
        Err(MetadataError::Model(error)) => error,
        other => panic!("{other:?}"),
    };
    let mut short = Recorded::new(&bytes);
    short.short = true;
    let error = failure(&mut short, MetadataLimits::default());
    assert_eq!(error.message, "Short read for RMV2 file header");
    for (limits, message) in [
        (
            MetadataLimits {
                total_bytes: 200,
                ..MetadataLimits::default()
            },
            "RMV2 texture metadata exceeds its cumulative read budget",
        ),
        (
            MetadataLimits {
                block_bytes: 100,
                ..MetadataLimits::default()
            },
            "RMV2 part metadata exceeds its per-block read budget",
        ),
    ] {
        let error = failure(&mut Recorded::new(&bytes), limits);
        assert_eq!((error.unsupported, error.message.as_str()), (true, message));
    }
    let mut too_small = bytes.clone();
    put(&mut too_small, PART + 8, 200);
    let error = failure(&mut Recorded::new(&too_small), MetadataLimits::default());
    assert_eq!(
        error.message,
        "weighted material header exceeds the material span"
    );
}

#[test]
fn layout_errors() {
    let bytes = one_part(TestPart::new());
    let mut partial = bytes.clone();
    put(&mut partial, PART + 20, 2);
    assert_eq!(
        message(&partial),
        "Index count is not a complete triangle list"
    );
    let mut empty = model(&[vec![]], &[], 0, &[], None);
    put(&mut empty, 144, 32);
    assert_eq!(
        message(&empty),
        "Empty LOD has nonzero geometry byte totals"
    );
    let mut count = bytes.clone();
    put(&mut count, PART + 80 + 716, u32::MAX);
    assert_eq!(
        message(&count),
        "Texture count cannot fit in the material span"
    );
}

/// LODs that name the same bytes are refused without keeping their parts many times over.
#[test]
fn shared_lod_ranges_overlap() {
    let mut bytes = model(
        &[vec![TestPart::new()], vec![TestPart::new()]],
        &[0, 1],
        0,
        &[],
        None,
    );
    let first: [u8; 4] = bytes[152..156].try_into().unwrap();
    bytes[180..184].copy_from_slice(&first);
    let error = parse_rmv2(&bytes, ParseOptions::default()).expect_err("overlap");
    assert_eq!(error.message, "LOD mesh ranges overlap");
    assert!(matches!(
        error.details.get("previousEnd"),
        Some(Json::Num(_))
    ));
    let metadata =
        parse_rmv2_texture_metadata(&mut Recorded::new(&bytes), MetadataLimits::default());
    assert_eq!(metadata, Err(MetadataError::Model(error)));
}

#[test]
fn an_unsupported_alpha_value_is_kept_raw() {
    let bytes = one_part(TestPart {
        alpha: vec![12],
        ..TestPart::new()
    });
    let parsed = parse_rmv2(&bytes, ParseOptions::default()).expect("read");
    let part = &parsed.lods[0].parts[0];
    assert_eq!(part.int_params.as_ref().unwrap()[0], (0, 12));
    let alpha = part.alpha_mode.as_ref().unwrap();
    assert_eq!(alpha.raw_value, Some(12));
    assert!(!alpha.supported);
    assert_eq!(alpha.reason, Some("unsupportedValue"));
}
