use std::path::{Path, PathBuf};

pub fn listed<T>(items: &[T], line: impl Fn(&T) -> String) -> String {
    items.iter().map(|i| format!("\n  {}", line(i))).collect()
}

/// `~` stands for the user's own folder, as no shell has read the line
pub fn path_of(told: &Path) -> PathBuf {
    match (told.strip_prefix("~"), std::env::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => told.to_owned(),
    }
}
