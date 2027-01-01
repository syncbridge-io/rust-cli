//! A file that a command's answer is written to, in the place of the terminal
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::error::{Failure, Result};

pub struct Sheet {
    path: PathBuf,
    /// After what the file has; else in its place
    after: bool,
    /// Each line as it comes; else all at once, when nothing went wrong
    live: bool,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    file: Option<File>,
    held: String,
    lines: usize,
    failed: Option<String>,
}

impl Sheet {
    pub fn new(path: PathBuf, after: bool, live: bool) -> Arc<Self> {
        Arc::new(Self {
            path,
            after,
            live,
            now: Mutex::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, now: &mut Now, text: &str) {
        if now.failed.is_some() {
            return;
        }
        let written = match now.file.take() {
            Some(file) => Ok(file),
            None => OpenOptions::new()
                .create(true)
                .write(true)
                .append(self.after)
                .truncate(!self.after)
                .open(&self.path),
        }
        .and_then(|mut file| file.write_all(text.as_bytes()).map(|()| file));
        match written {
            Ok(file) => now.file = Some(file),
            Err(e) => now.failed = Some(e.to_string()),
        }
    }

    pub fn put(&self, text: &str) {
        let mut now = self.now();
        now.lines += text.lines().count().max(1);
        if self.live {
            self.write(&mut now, &format!("{text}\n"));
        } else {
            now.held.push_str(text);
            now.held.push('\n');
        }
    }

    /// Makes the file, though there is nothing to write to it yet
    pub fn begin(&self) {
        self.write(&mut self.now(), "");
    }

    /// Whether it can be written to no more
    pub fn is_lost(&self) -> bool {
        self.now().failed.is_some()
    }

    /// What is held is written. How many lines there were
    pub fn end(&self) -> Result<usize> {
        let mut now = self.now();
        let held = std::mem::take(&mut now.held);
        self.write(&mut now, &held);
        match &now.failed {
            Some(why) => Err(Failure::failed(format!("{}: {why}", self.path.display()))),
            None => Ok(now.lines),
        }
    }
}

thread_local! {
    static NOW: RefCell<Option<Arc<Sheet>>> = const { RefCell::new(None) };
}

/// Where this thread's answers go, if not to the terminal
pub fn now() -> Option<Arc<Sheet>> {
    NOW.with(|now| now.borrow().clone())
}

/// What `run` answers on this thread goes to the file. What is told beside an
/// answer, and what is asked, does not
pub fn write_to<T>(sheet: Option<Arc<Sheet>>, run: impl FnOnce() -> T) -> T {
    let before = NOW.with(|now| now.replace(sheet));
    let answer = run();
    NOW.with(|now| now.replace(before));
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_when_nothing_went_wrong() {
        let name = format!("sbcommon-sheet-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let read = || std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, "old\n").unwrap();
        let sheet = |after, live| Sheet::new(path.clone(), after, live);

        /* Held, and not ended: the file is as it was */
        let held = sheet(false, false);
        held.put("a\nb");
        assert_eq!(read(), "old\n");
        assert_eq!(held.end().unwrap(), 2);
        assert_eq!(read(), "a\nb\n");
        let after = sheet(true, true);
        after.put("c");
        assert_eq!(read(), "a\nb\nc\n");
        after.put("d");
        assert_eq!(after.end().unwrap(), 2);
        assert_eq!(read(), "a\nb\nc\nd\n");
        assert_eq!(sheet(false, false).end().unwrap(), 0);
        assert_eq!(read(), "");
        std::fs::remove_file(&path).unwrap();

        let nowhere = Sheet::new(path.join("none"), false, true);
        nowhere.put("a");
        assert!(nowhere.is_lost() && nowhere.end().is_err());
    }
}
