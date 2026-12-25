//! Why a loader of DB tables got nothing from a table file (or from the cache of it), and the one log line a pack gets
//! for that. A table the loader does not expect to find (no cache, another pack, another layout) is not a problem.
use std::fmt;

use crate::db::read_preamble;

/// How many table files a pack's log line names.
const NAMED: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableProblem {
    UnsupportedSchema,
    Malformed,
    Io(String),
    /// The vanilla DB cache should have had the table but could not give it; the pack was parsed instead.
    Cache(String),
}

impl TableProblem {
    /// Why the lenient reader gave nothing for `payload`.
    pub fn of_unparsed(payload: &[u8]) -> Self {
        if read_preamble(payload).is_err() {
            TableProblem::Malformed
        } else {
            TableProblem::UnsupportedSchema
        }
    }
}

impl fmt::Display for TableProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableProblem::UnsupportedSchema => f.write_str("unsupported schema"),
            TableProblem::Malformed => f.write_str("malformed payload"),
            TableProblem::Io(reason) => write!(f, "cannot read: {reason}"),
            TableProblem::Cache(reason) => write!(f, "DB cache not used: {reason}"),
        }
    }
}

/// One line for the `(file name, problem)` list of a pack; `None` when there is nothing to say.
pub fn summary(problems: &[(String, TableProblem)]) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    let named: Vec<String> = problems.iter().take(NAMED).map(|(file, problem)| format!("{file} ({problem})")).collect();
    let rest = match problems.len().saturating_sub(NAMED) {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    Some(format!("{} table problem(s): {}{rest}", problems.len(), named.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_a_few_files_and_counts_the_rest() {
        assert_eq!(summary(&[]), None);
        let problems: Vec<_> = (0..7).map(|i| (format!("t{i}"), TableProblem::Malformed)).collect();
        let line = summary(&problems).unwrap();
        assert!(line.starts_with("7 table problem(s): t0 (malformed payload), "), "{line}");
        assert!(line.ends_with("t4 (malformed payload), and 2 more"), "{line}");
    }
}
