//! `formatAffectedChecklist`: the affected units of a diff as one line each.
use whmm_automation::Value;

/// `String(value ?? "unknown")` without line breaks and tabs.
fn one_line(value: Option<&Value>, absent: &str) -> String {
    let text = match value {
        None | Some(Value::Null | Value::Undefined) => absent.to_string(),
        Some(Value::Str(text)) => text.clone(),
        Some(other) => other.to_json(),
    };
    let mut out = String::with_capacity(text.len());
    let mut broken = false;
    for c in text.chars() {
        if matches!(c, '\r' | '\n' | '\t') {
            broken = true;
            continue;
        }
        if std::mem::take(&mut broken) {
            out.push(' ');
        }
        out.push(c);
    }
    out.trim().to_string()
}

fn list(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Arr(items)) => items,
        _ => &[],
    }
}

pub fn format(data: &Value) -> String {
    let affected = data.get("affectedUnits");
    let part = |key: &str| affected.and_then(|a| a.get(key));
    let checklist = |key: &str| list(part("checklist").and_then(|c| c.get(key)));
    let complete = match part("complete") {
        Some(Value::Bool(true)) => "complete",
        _ => "incomplete \u{2014} see unresolved paths and diagnostics",
    };
    let mut lines = vec![format!(
        "{} affected units; {complete}",
        one_line(part("total"), "0")
    )];
    for unit in checklist("units") {
        let joined = |key: &str, field: &str, absent: &str| {
            let items: Vec<String> = list(unit.get(key))
                .iter()
                .map(|item| one_line(item.get(field), "unknown"))
                .collect();
            match items.join(", ") {
                text if text.is_empty() => absent.to_string(),
                text => text,
            }
        };
        let field = |key: &str| one_line(unit.get(key), "unknown");
        lines.push(format!(
            "{} | {} | {} | custom battle: {} | {} bytes | {}",
            field("key"),
            field("name"),
            field("role"),
            joined("customBattleFactions", "key", "unknown"),
            one_line(unit.get("changedBytes"), "0"),
            joined("changedFiles", "path", "none"),
        ));
    }
    for asset in checklist("campaignReviewAssets") {
        lines.push(format!(
            "{} | {} | {} bytes | {}",
            one_line(asset.get("classification"), "unknown usage"),
            one_line(asset.get("path"), "unknown"),
            one_line(asset.get("bytes"), "0"),
            one_line(asset.get("reason"), "unknown"),
        ));
    }
    for asset in checklist("unmappedAssets") {
        lines.push(format!(
            "unmapped ({}) | {} | {} bytes",
            one_line(asset.get("status"), "unknown"),
            one_line(asset.get("path"), "unknown"),
            one_line(asset.get("bytes"), "0"),
        ));
    }
    for path in list(part("unresolvedPaths")) {
        lines.push(format!("unresolved | {}", one_line(Some(path), "unknown")));
    }
    format!("{}\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use whmm_automation::Json;

    #[test]
    fn a_unit_is_one_line_whatever_its_name_holds() {
        let data = Json::parse(
            r#"{"affectedUnits": {"total": 1, "complete": false, "unresolvedPaths": ["textures/unresolved.dds"],
                "checklist": {"units": [{"key": "unit_a", "name": "Some\nName", "role": "lord",
                  "customBattleFactions": [{"key": "faction_a"}], "changedBytes": 40,
                  "changedFiles": [{"path": "models/a.rigid_model_v2"}]}]}}}"#,
        )
        .unwrap();
        let text = format(&Value::from(&data));
        assert!(text.contains(
            "unit_a | Some Name | lord | custom battle: faction_a | 40 bytes | models/a.rigid_model_v2"
        ));
        assert!(
            text.contains("unresolved | textures/unresolved.dds"),
            "{text}"
        );
    }
}
