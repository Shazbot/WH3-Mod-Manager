//! Port of the parts of fast-xml-parser 4.5.7 that `src/modCompat/fileSyntaxChecks.ts` used (ported from there;
//! the TypeScript check was removed in S1b-3b, its results are frozen in `test/fixtures/xmlCheckNativeGolden.json`): the
//! validator (`validator.js`) and the ordered parser with its value callbacks (`OrderedObjParser.js`,
//! `DocTypeReader.js`). Everything works on UTF-16 code units, like the JS strings it mirrors.
//! The port follows 4.5.7; re-verify the whole module against that version
//! if it is ever updated to follow a newer one.

mod doctype;
mod js;
mod parser;
mod tree;
mod validator;

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_tests;

pub use parser::{collect, parse_ordered, parse_tree, CollectOutcome, OrderedNode};
pub use tree::{XmlObject, XmlValue};
pub use validator::{validate, ValidateOutcome, XmlError};

/// Which parser configuration of `fileSyntaxChecks.ts` applies to the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Vmd,
    Wsmodel,
    Material,
    Xml,
}

impl Kind {
    pub fn from_name(name: &str) -> Option<Kind> {
        match name {
            "vmd" => Some(Kind::Vmd),
            "wsmodel" => Some(Kind::Wsmodel),
            "material" => Some(Kind::Material),
            "xml" => Some(Kind::Xml),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckError {
    pub code: &'static str,
    pub msg: Vec<u16>,
    pub line: u32,
    pub col: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileCheck {
    pub values: Option<Vec<Vec<u16>>>,
    pub error: Option<CheckError>,
}

const MULTIPLE_ROOTS: &str = "Multiple possible root nodes found.";

/// Steps 1 and 2 of `appendToFileChecksRegistry` (removed in S1b-3b).
pub fn check_file(kind: Kind, units: &[u16]) -> FileCheck {
    if kind != Kind::Xml {
        // parse(text, true): validate with default options, then parse. Any failure falls through.
        if let CollectOutcome::Values(values) = collect(kind, units) {
            return FileCheck { values: Some(values), ..Default::default() };
        }
    }
    match validate(units, true) {
        ValidateOutcome::Valid => FileCheck::default(),
        ValidateOutcome::Invalid(e) => {
            let multiple: Vec<u16> = MULTIPLE_ROOTS.encode_utf16().collect();
            if e.msg == multiple {
                FileCheck::default()
            } else {
                FileCheck {
                    error: Some(CheckError { code: e.code, msg: e.msg, line: e.line, col: e.col }),
                    ..Default::default()
                }
            }
        }
    }
}

/// `check_file` over many files on rayon's global pool; results keep input order.
pub fn check_files(files: &[(Kind, &[u16])]) -> Vec<FileCheck> {
    use rayon::prelude::*;
    files.par_iter().map(|(k, t)| check_file(*k, t)).collect()
}
