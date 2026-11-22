//! Stage A of the port: open a startpos, rebuild the tree and write it back unchanged.

use crate::caab::{parse_tables_for, read_caab_header};
use crate::compressed::open_esf_buffer;
use crate::error::Result;
use crate::recompress::repack_and_verify;
use crate::tree::build_tree;
use crate::writer::write_caab_buffer;

pub struct RoundTrip {
    /// `writeCaabBuffer` of the unchanged tree (the inner file).
    pub inner: Vec<u8>,
    /// `repackAndVerify(outer, inner)`; the input itself when the file is not compressed.
    pub outer: Vec<u8>,
    pub was_compressed: bool,
    pub record_count: usize,
}

pub fn round_trip(outer: &[u8]) -> Result<RoundTrip> {
    let opened = open_esf_buffer(outer)?;
    let was_compressed = opened.is_some();
    let source: &[u8] = opened.as_deref().unwrap_or(outer);
    let header = read_caab_header(source)?;
    let offset = header.record_names_offset as usize;
    let tables = parse_tables_for(source, header.codec_id, offset)?;
    let mut tree = build_tree(source, offset, &tables)?;
    let record_count = tree.nodes.len();
    let inner = write_caab_buffer(&header, &tables, &mut tree, source)?;
    drop(tree);
    let outer_out = if was_compressed { repack_and_verify(outer, &inner)?.buffer } else { inner.clone() };
    Ok(RoundTrip { inner, outer: outer_out, was_compressed, record_count })
}
