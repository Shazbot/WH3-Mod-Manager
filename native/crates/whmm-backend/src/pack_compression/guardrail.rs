use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub(crate) struct Record {
    pub total: u64,
    pub none: u64,
    pub none_percent: f64,
}

fn row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    fields.push(current);
    fields
}

pub(crate) fn parse(text: &str) -> HashMap<String, Record> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else {
        return HashMap::new();
    };
    let names = row(header)
        .into_iter()
        .map(|s| s.trim().to_owned())
        .collect::<Vec<_>>();
    let get = |name: &str| names.iter().rposition(|v| v == name);
    let (Some(ext_i), Some(total_i)) = (get("extension"), get("total_files")) else {
        return HashMap::new();
    };
    let none_i = get("NONE_count");
    let percent_i = get("NONE_percent");
    let mut out = HashMap::new();
    for line in lines {
        let fields = row(line);
        let Some(ext) = fields
            .get(ext_i)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let num = |i: Option<usize>| {
            i.and_then(|i| fields.get(i))
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(0.0)
        };
        let total = num(Some(total_i)).round().max(0.0) as u64;
        out.insert(
            ext,
            Record {
                total,
                none: num(none_i).round().max(0.0) as u64,
                none_percent: num(percent_i),
            },
        );
    }
    out
}

pub(crate) fn load(path: &str) -> HashMap<String, Record> {
    std::fs::read_to_string(path)
        .map(|s| parse(&s))
        .unwrap_or_default()
}

pub(crate) fn all_none(r: Option<&Record>) -> bool {
    r.is_some_and(|r| {
        r.total > 0
            && (r.none >= r.total
                || (r.none == 0 && r.none_percent >= 100.0)
                || r.none_percent >= 99.999)
    })
}
