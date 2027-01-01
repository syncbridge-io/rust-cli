//! A worker's configuration, read and put in place: what the shell and the
//! prompt share, and the shell's own way to a host
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::error::{Exit, Failure, Result};
use crate::output::{Out, text};

/// `{ revision, profile, issues }`, printed or written to a file
pub fn show(
    out: &Out,
    name: &str,
    told: &Value,
    save: Option<&Path>,
    confirm: &dyn Fn(&str) -> Result<bool>,
) -> Result<Exit> {
    if !told["profile"].is_object() {
        if out.json {
            out.json(told);
        }
        out.note(&format!("The configuration of {name} is not told:"));
        issues(out, &told["issues"]);
        return Ok(Exit::Failed);
    }
    if let Some(file) = save {
        if !write(file, told, confirm)? {
            return Ok(Exit::Failed);
        }
        out.tell(&format!(
            "{name}: configuration written to {}",
            file.display()
        ));
    } else {
        out.json(told);
    }
    if !told["revision"].is_string() {
        out.note("It has no revision, SyncBridge on the host is too old for it: it cannot be changed from here");
    }
    Ok(Exit::Done)
}

/// Asks before it writes over one that is there; whether it was written
pub fn write(file: &Path, told: &Value, confirm: &dyn Fn(&str) -> Result<bool>) -> Result<bool> {
    let shown = file.display();
    if file.exists() && !confirm(&format!("{shown} is there already. Write over it?"))? {
        return Ok(false);
    }
    let mut whole = serde_json::to_string_pretty(told).unwrap_or_default();
    whole.push('\n');
    fs::write(file, whole).map_err(|e| Failure::failed(format!("{shown}: {e}")))?;
    Ok(true)
}

/// What a file tells to be put in the place of the one it was made of
pub struct Changed {
    pub profile: Map<String, Value>,
    pub revision: String,
    /// The last change its worker had made of its own rows. An engine alone
    /// tells it apart: Console has it in the revision
    pub rows: Option<u64>,
}

pub fn changed(file: &Path, worker: &str) -> Result<Changed> {
    let made = configuration(file)?;
    let revision = made.revision.ok_or_else(|| {
        Failure::usage(format!(
            "{} has no revision, so a change made meanwhile could be lost. Change what \
             `worker profile show {}` gives: {{ \"revision\", \"profile\" }}",
            file.display(),
            typed(worker)
        ))
    })?;
    Ok(Changed {
        profile: made.profile,
        revision,
        rows: made.rows,
    })
}

/// A file that does not tell which of its worker's own rows it has: put in
/// place, it would take those out unseen
pub fn without_rows(file: &Path, worker: &str) -> Failure {
    Failure::failed(format!(
        "{} does not tell which of the rows its worker added it has, so they could be lost. \
         Nothing was changed: read it again with `worker profile show {}`",
        file.display(),
        typed(worker)
    ))
}

/// A name as it is typed again
fn typed(name: &str) -> String {
    if name.contains(char::is_whitespace) {
        format!("\"{name}\"")
    } else {
        name.to_owned()
    }
}

pub fn refused(mut e: Failure, worker: &str) -> Failure {
    if e.code.as_deref() == Some("PROFILE_CHANGED") {
        e.message = format!(
            "{}. Nothing was changed: read it again with `worker profile show {}`",
            e.message.trim_end_matches('.'),
            typed(worker)
        );
    }
    e
}

/// Changed: what is wrong in it, what of it was left, what it waits for
pub fn put(out: &Out, name: &str, sent: &Value, told: &Value, worker: Option<&Value>) {
    out.line(&format!("{name}: configuration changed"));
    issues(out, &told["issues"]);
    let left = left_out(sent, &told["profile"]);
    if !left.is_empty() {
        out.note(&format!(
            "Left as they were, as they are not changed with a configuration: {}",
            left.join(", ")
        ));
    }
    if worker.is_some_and(|w| w["restartPending"] == true) {
        out.line("Part of it waits for a restart");
    }
}

/// A host keeps a worker's own settings but its resources as they are, and
/// does not say so
fn left_out(sent: &Value, saved: &Value) -> Vec<String> {
    if !saved.is_object() {
        return vec![];
    }
    let given = sent["settings"].as_object().into_iter().flatten();
    given
        .filter(|(name, value)| *name != "resources" && saved["settings"][name.as_str()] != **value)
        .map(|(name, _)| format!("settings.{name}"))
        .collect()
}

/// What is wrong in a configuration, as the host tells it
pub fn issues(out: &Out, issues: &Value) {
    for issue in issues.as_array().into_iter().flatten() {
        let place = text(issue, "location");
        let place = if place.is_empty() {
            place
        } else {
            format!(" (/{place})")
        };
        out.note(&format!("  {}{place}", text(issue, "message")));
    }
}

/// A file's configuration, and its revision if it tells one: as `profile
/// show` prints it, or the configuration alone
/// A configuration as a file has it, with what was told beside it
pub struct Written {
    pub profile: Map<String, Value>,
    pub revision: Option<String>,
    pub rows: Option<u64>,
}

pub fn configuration(file: &Path) -> Result<Written> {
    let shown = file.display();
    let data = fs::read(file).map_err(|e| Failure::failed(format!("{shown}: {e}")))?;
    /* Editors on Windows may begin it with a mark */
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let value: Value = serde_json::from_slice(data)
        .map_err(|e| Failure::failed(format!("{shown} is not JSON: {e}")))?;
    let Value::Object(mut fields) = value else {
        return Err(Failure::failed(format!("{shown} is no configuration")));
    };
    let (profile, revision, rows) = match fields.remove("profile") {
        Some(Value::Object(profile)) if !fields.contains_key("appUri") => {
            let revision = fields
                .get("revision")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let rows = fields.get("workerRows").and_then(Value::as_u64);
            (profile, revision, rows)
        }
        _ => (fields, None, None),
    };
    if !profile.get("appUri").is_some_and(Value::is_string) {
        return Err(Failure::failed(format!(
            "{shown} is no configuration: it tells no appUri"
        )));
    }
    Ok(Written {
        profile,
        revision,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn tells_what_was_left() {
        let sent =
            json!({ "settings": { "autostart": true, "logs": {}, "resources": { "a": 1 } } });
        let saved = json!({ "settings": { "autostart": false, "logs": {} } });
        assert_eq!(left_out(&sent, &saved), ["settings.autostart"]);
        assert!(left_out(&sent, &Value::Null).is_empty(), "not told");
        assert!(left_out(&json!({}), &saved).is_empty());
    }
}
