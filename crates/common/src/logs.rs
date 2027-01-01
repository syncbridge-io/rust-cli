use jiff::Timestamp;
use serde_json::Value;

use crate::args::{LogPick, LogSpan};
use crate::error::{Failure, Result};
use crate::look::{Look, Row};
use crate::output::{Out, text};
use crate::time::since;

/// `--since`, as the API takes it
pub fn start_of(pick: &LogPick) -> Result<Option<String>> {
    moment("--since", pick.since.as_deref())
}

/// `--until`, as the API takes it
pub fn end_of(span: &LogSpan) -> Result<Option<String>> {
    moment("--until", span.until.as_deref())
}

/// Which end of them the count is of, as the API takes it
pub fn order_of(span: &LogSpan) -> &'static str {
    if span.first { "asc" } else { "desc" }
}

fn moment(option: &str, told: Option<&str>) -> Result<Option<String>> {
    let Some(told) = told else {
        return Ok(None);
    };
    let time = since(told, Timestamp::now()).ok_or_else(|| {
        Failure::usage(format!(
            "{option}: 30s, 10m, 2h, 1d, or a time (2026-12-02T10:00)"
        ))
    })?;
    Ok(Some(time.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()))
}

pub fn line_of(out: &Out, r: &Value) -> Row {
    let component = text(r, "component");
    let level = text(r, "level");
    let mut row = Row::of(out.time(&r["timestamp"]), Look::Dim)
        .and(" ", Look::Plain)
        .and(
            format!("{:<5}", level.to_uppercase()),
            Look::of_level(&level),
        );
    if !component.is_empty() {
        row = row.and(format!(" [{component}]"), Look::Info);
    }
    let said: Vec<_> = [text(r, "message"), text(r, "details")]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    /* Indented, so that no part of a record reads as another one */
    let said = said.join(" - ").replace('\n', "\n    ");
    row.lines(format!(" {said}"), Look::Plain)
}
