//! `createCliProgressReporter`: at most one line every half second for each phase.
use std::io::Write as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use whmm_automation::context::ProgressSink;
use whmm_automation::Progress;

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut breaking = false;
    for c in text.chars() {
        if matches!(c, '\r' | '\n' | '\t') {
            if !breaking {
                out.push(' ');
            }
            breaking = true;
        } else {
            out.push(c);
            breaking = false;
        }
    }
    out.trim().to_string()
}

fn line(update: &Progress) -> String {
    let phase = match update.state.filter(|s| !s.is_empty()) {
        Some(state) => format!("{state} {}", update.stage),
        None => update.stage.clone(),
    };
    let mut out = format!("[progress] {}", one_line(&phase));
    if let Some(completed) = update.completed {
        out.push_str(&format!(" {completed}"));
        if let Some(total) = update.total {
            out.push_str(&format!("/{total}"));
        }
    }
    let details: Vec<String> = [
        ("units", update.units),
        ("paths", update.paths),
        ("edges", update.edges),
    ]
    .iter()
    .filter_map(|(key, value)| value.map(|value| format!("{key}={value}")))
    .collect();
    if !details.is_empty() {
        out.push_str(&format!(" {}", details.join(" ")));
    }
    if let Some(message) = update.message.as_deref().filter(|m| !m.is_empty()) {
        out.push_str(&format!(": {}", one_line(message)));
    }
    out
}

#[derive(Default)]
struct State {
    phase: String,
    signature: String,
    time: Option<Instant>,
}

pub fn reporter() -> ProgressSink {
    let state = Mutex::new(State::default());
    Box::new(move |update| {
        let Ok(mut state) = state.lock() else { return };
        let phase = format!("{}:{}", update.state.unwrap_or(""), update.stage);
        let signature = format!("{update:?}");
        if signature == state.signature {
            return;
        }
        let now = Instant::now();
        let finished =
            matches!((update.completed, update.total), (Some(done), Some(total)) if done >= total);
        let recent = state
            .time
            .is_some_and(|time| now.duration_since(time) < Duration::from_millis(500));
        if phase == state.phase && recent && !finished {
            return;
        }
        *state = State {
            phase,
            signature,
            time: Some(now),
        };
        let _ = writeln!(std::io::stderr(), "{}", line(update));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_counts_details_and_a_one_line_message() {
        let update = Progress {
            stage: "scan".into(),
            state: Some("after"),
            completed: Some(2),
            total: Some(4),
            edges: Some(7),
            message: Some("a\r\n\tb ".into()),
            ..Default::default()
        };
        assert_eq!(line(&update), "[progress] after scan 2/4 edges=7: a b");
    }
}
