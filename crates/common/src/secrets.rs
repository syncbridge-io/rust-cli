//! A secret typed, or read from a file
use std::path::Path;

use crate::error::{Failure, Result};
use crate::output::{clean, shows};

/// More than this is no secret, but a wrong file
const SECRET_MAX: u64 = 1024 * 1024;

pub fn ask_secret(name: &str, person: bool) -> Result<String> {
    if !person {
        return Err(Failure::usage(
            "No one is there to type the secret: --file <file> reads it",
        ));
    }
    ask_hidden(&format!("Value of {name}: "))
}

/// What is typed is not seen, nor kept
pub fn ask_hidden(question: &str) -> Result<String> {
    let ask = clean(question);
    let not_typed = || Failure::failed("Not typed. Nothing was changed");
    if let Some(shows) = shows() {
        return shows.ask(&ask, "", true).ok_or_else(not_typed);
    }
    let stars = rpassword::ConfigBuilder::new()
        .password_feedback_mask('*')
        .build();
    rpassword::prompt_password_with_config(ask, stars).map_err(|_| not_typed())
}

/// A file's text, without the one line's end an editor puts after it
pub fn read_secret(file: &Path) -> Result<String> {
    let shown = file.display();
    let wrong = |why: String| Failure::failed(format!("{shown}: {why}. Nothing was changed"));
    let size = std::fs::metadata(file)
        .map_err(|e| wrong(e.to_string()))?
        .len();
    if size > SECRET_MAX {
        return Err(wrong("too large for a secret".into()));
    }
    let mut value = std::fs::read_to_string(file).map_err(|e| wrong(e.to_string()))?;
    if value.ends_with('\n') {
        value.pop();
        if value.ends_with('\r') {
            value.pop();
        }
    }
    Ok(value)
}
