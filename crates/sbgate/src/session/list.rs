//! The workers as a list: as they are now, or live on the whole screen
use std::io::{self, IsTerminal};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::terminal::size as screen_size;
use serde_json::Value;

use super::dashboard::{Pressed, Screen, head, moved, paint, pressed, scroll};
use super::{Session, list_of, terminal};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row};
use sbcommon::narrow::{UsedBy, WorkersLike};
use sbcommon::output::{Out, text};
use sbcommon::pace::paced;
use sbcommon::sheet;
use sbcommon::workers::{RUNNING, told};

/// The engine reads the machine as often
const EACH: Duration = Duration::from_secs(5);

type Like = WorkersLike<UsedBy>;

/// What is on the screen beside its size
struct Now<'a> {
    workers: Vec<Value>,
    uses: &'a [Value],
    connected: bool,
    /// Why what they use and do is as it was last
    trouble: Option<&'a str>,
    foot: Vec<Row>,
}

impl Session {
    pub fn workers(&self, like: &Like) -> Exit {
        let some = !self.live.workers().is_empty();
        if some
            && self.live.connected()
            && let Err(e) = self.say_now()
        {
            let told = format!("What they do is as it was last: {}", e.message);
            self.out.note(&told);
        }
        let sorts = matches!(like.by.sort, Some(UsedBy::Cpu | UsedBy::Memory));
        let uses = if !self.live.connected() {
            self.out.note("Not connected: as it was last");
            vec![]
        } else if some && (sorts || !self.out.json) {
            self.uses().unwrap_or_else(|e| {
                /* One who may not see it is told so where it was asked for */
                if sorts || e.status != Some(403) {
                    let told = format!("What they use is not told: {}", e.message);
                    self.out.note(&told);
                }
                vec![]
            })
        } else {
            vec![]
        };
        let workers = like.of(&self.out, self.live.workers(), &uses);
        if self.out.json {
            self.out.json(&Value::Array(workers));
            return Exit::Done;
        }
        if workers.is_empty() {
            if !some {
                self.out.line("No workers");
            }
            return Exit::Done;
        }
        for row in told(&workers, &uses, self.table_width()) {
            self.out.row(&row);
        }
        Exit::Done
    }

    /// None where all is told: to a file, or where no person is
    pub fn table_width(&self) -> Option<usize> {
        let fits = terminal::is_on() && sheet::now().is_none();
        fits.then(|| terminal::width().saturating_sub(1))
    }

    fn say_now(&self) -> Result<()> {
        let read = list_of(self.api.get("/workers")?)?;
        self.live.say(&read);
        Ok(())
    }

    /// What each worker uses of the machine
    fn uses(&self) -> Result<Vec<Value>> {
        Ok(match self.resources_now()?["workers"].take() {
            Value::Array(uses) => uses,
            _ => vec![],
        })
    }

    pub fn workers_live(&self, like: &Like) -> Result<Exit> {
        if self.out.json || !io::stdout().is_terminal() || !self.person {
            return Ok(self.workers(like));
        }
        self.live.hold();
        let shown = self.on_whole_screen(like);
        self.live.release();
        shown.map(|()| Exit::Done)
    }

    fn on_whole_screen(&self, like: &Like) -> Result<()> {
        let failed = |e: io::Error| Failure::failed(format!("The screen could not be used: {e}"));
        let (mut uses, mut trouble, mut may) = (vec![], None, true);
        let mut read_at: Option<Instant> = None;
        let screen = Screen::take().map_err(failed)?;
        let mut painted = vec![];
        let mut top = 0;
        loop {
            let connected = self.live.connected();
            let is_due = read_at.is_none_or(|at| at.elapsed() >= paced(EACH));
            /* The list first, then what is asked for */
            if connected && is_due && !painted.is_empty() {
                read_at = Some(Instant::now());
                trouble = self.say_now().err().map(|e| e.message);
                if may {
                    match self.uses() {
                        Ok(now) => uses = now,
                        Err(e) if e.status == Some(403) => may = false,
                        Err(e) => trouble = Some(e.message),
                    }
                }
            }
            let (width, height) = screen_size().map_err(failed)?;
            let size = (width as usize, height as usize);
            let now = Now {
                workers: self.live.workers(),
                uses: &uses,
                connected,
                trouble: trouble.as_deref(),
                foot: self.foot(size.0, size.1),
            };
            let (page, room) = page(like, now, &mut top, size);
            if page != painted {
                paint(&page, size.0, size.1).map_err(failed)?;
                painted = page;
            }
            let key = match pressed(self).map_err(failed)? {
                Pressed::Nothing => continue,
                Pressed::Other => {
                    painted.clear();
                    continue;
                }
                Pressed::Key(key) => key,
            };
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                code => top = moved(top, room, code),
            }
        }
        drop(screen);
        Ok(())
    }
}

/// And how many rows of the list are seen at once. The heads of its columns
/// stay over them
fn page(like: &Like, now: Now, top: &mut usize, size: (usize, usize)) -> (Vec<Row>, usize) {
    let (width, height) = size;
    /* How many fit is told in the head, not beside */
    let quiet = Out {
        json: true,
        utc: false,
        yes: false,
    };
    let of = now.workers.len();
    let workers = like.of(&quiet, now.workers, now.uses);
    let runs = |w: &&Value| RUNNING.contains(&text(w, "status").as_str());
    let run = workers.iter().filter(runs).count();
    let mut state = format!("{run} of {} running", workers.len());
    if workers.len() < of {
        state += &format!(" · {} of {of} fit", workers.len());
    }
    let state = match now.trouble {
        _ if !now.connected => Row::of("● not connected: as it was last", Look::Warning),
        Some(why) => {
            let told = format!("  ● not read, as it was last: {why}");
            Row::of(state, Look::Dim).and(told, Look::Warning)
        }
        None => Row::of(state, Look::Dim),
    };
    let mut rows = match workers.len() {
        0 if of == 0 => vec![Row::of("No workers", Look::Dim)],
        0 => vec![Row::of(format!("None of {of} workers fits"), Look::Dim)],
        _ => told(&workers, now.uses, Some(width.saturating_sub(1))),
    };
    let columns = rows.remove(0);
    let head = |keys: &[_]| head("Workers", state.clone(), &[], 0, keys, size);
    let taken = head(&[]).len() + 1 + now.foot.len();
    let room = height.saturating_sub(taken).max(1);
    *top = (*top).min(rows.len().saturating_sub(room));
    let scroll = scroll(*top, room, rows.len());
    let mut keys: Vec<_> = scroll.as_deref().map(|s| ("↑↓", s)).into_iter().collect();
    keys.push(("q", "close"));
    let mut page = head(&keys);
    page.push(columns);
    page.extend(rows.into_iter().skip(*top).take(room));
    page.resize(height.saturating_sub(now.foot.len()), Row::default());
    page.extend(now.foot);
    (page, room)
}

#[cfg(test)]
mod tests {
    use sbcommon::narrow::By;
    use serde_json::json;

    use super::*;

    fn shown(like: &Like, now: Now, top: &mut usize, size: (usize, usize)) -> Vec<String> {
        let (page, _) = page(like, now, top, size);
        assert_eq!(page.len(), size.1);
        page.iter().map(Row::plain).collect()
    }

    fn now(uses: &[Value]) -> Now<'_> {
        let worker = |n: usize| {
            let status = if n == 3 { "stopped" } else { "started" };
            json!({ "id": format!("a{n}"), "displayName": format!("lab-{n}"), "status": status })
        };
        Now {
            workers: (1..=9).map(worker).collect(),
            uses,
            connected: true,
            trouble: None,
            foot: vec![Row::of("● lab", Look::Plain)],
        }
    }

    #[test]
    fn keeps_the_columns_over_what_is_scrolled() {
        let mut top = 100;
        let told = shown(&Like::default(), now(&[]), &mut top, (60, 8));
        assert_eq!(top, 4);
        assert!(
            told[0].starts_with("Workers   8 of 9 running  "),
            "{told:?}"
        );
        assert!(told[0].ends_with("↑↓: 5-9 of 9   q: close"), "{told:?}");
        assert_eq!(told[1], "ID  STATE    NAME");
        assert_eq!(told[2], "a5  started  lab-5");
        assert_eq!(told[6..], ["a9  started  lab-9", "● lab"]);
    }

    #[test]
    fn shows_those_one_looks_for_in_their_order() {
        let uses = [
            json!({ "id": "a2", "cpu": 1 }),
            json!({ "id": "a4", "cpu": 7 }),
        ];
        let like = Like {
            state: vec!["started".into()],
            by: By {
                sort: Some(UsedBy::Cpu),
                reverse: false,
            },
            ..Like::default()
        };
        let told = shown(&like, now(&uses), &mut 0, (60, 24));
        assert!(told[0].contains("8 of 8 running · 8 of 9 fit"), "{told:?}");
        assert!(told[3].starts_with("a4 ") && told[4].starts_with("a2 "));
        let none = Like {
            search: vec!["nope".into()],
            ..Like::default()
        };
        let told = shown(&none, now(&[]), &mut 0, (60, 24));
        assert_eq!(told[2], "None of 9 workers fits");
    }

    #[test]
    fn tells_that_it_is_as_it_was_last() {
        let lost = Now {
            connected: false,
            ..now(&[])
        };
        let told = shown(&Like::default(), lost, &mut 0, (70, 24));
        assert!(
            told[0].contains("not connected: as it was last"),
            "{told:?}"
        );
        assert!(told.iter().any(|row| row.contains("lab-9")));
        let old = Now {
            trouble: Some("no answer"),
            ..now(&[])
        };
        let told = shown(&Like::default(), old, &mut 0, (90, 24));
        assert!(told[0].contains("8 of 9 running  ● not read, as it was last: no answer"));
    }
}
