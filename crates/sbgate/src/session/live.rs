//! What is known of the host as it changes, and what a person is told of it
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::{Value, json};

use super::prompt::Named;
use super::socket::{Asker, News};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row, named_state};
use sbcommon::output::{Out, text};
use sbcommon::pace::paced;
use sbcommon::workers::{RUNNING, asking, asks_of, name_of, state_told};

/// A state that lasts this long is told, whatever it is
const SETTLED: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    again: bool,
    workers: Vec<Value>,
    /// The status each was told in last
    told: HashMap<String, String>,
    /// What each asked for last
    asked: HashMap<String, (u64, u64)>,
    /// To be looked at again in a moment, and since when: on its way up or
    /// down a worker is unhealthy for a moment, which is no news
    unsettled: HashMap<String, Instant>,
    /// A command tells how these end
    quiet: HashSet<String>,
    /// Not shown while the screen is another's: kept
    held: Option<Vec<Row>>,
    followers: Vec<Sender<News>>,
    connected: bool,
}

#[derive(Clone)]
pub struct Live {
    out: Out,
    state: Arc<Mutex<State>>,
}

impl Live {
    pub fn new(out: Out) -> Self {
        let state = State {
            connected: true,
            ..State::default()
        };
        let state = Arc::new(Mutex::new(state));
        let watched = Arc::downgrade(&state);
        std::thread::spawn(move || {
            while Self::tell_unsettled(out, &watched) {
                std::thread::sleep(paced(SETTLED / 5));
            }
        });
        Self { out, state }
    }

    /// Those whose moment is over by now; false once no one is there
    fn tell_unsettled(out: Out, state: &Weak<Mutex<State>>) -> bool {
        let Some(state) = state.upgrade() else {
            return false;
        };
        let live = Self { out, state };
        let mut state = live.state();
        let over: Vec<String> = state
            .unsettled
            .iter()
            .filter(|(_, since)| since.elapsed() >= paced(SETTLED))
            .map(|(id, _)| id.clone())
            .collect();
        for id in over {
            state.unsettled.remove(&id);
            let w = state.workers.iter().find(|w| text(w, "id") == id).cloned();
            if let Some(w) = w {
                live.tell_status(&mut state, &w);
            }
        }
        true
    }

    fn tell_status(&self, state: &mut State, w: &Value) {
        let (id, status) = (text(w, "id"), text(w, "status"));
        if state.quiet.contains(&id) || state.told.get(&id) == Some(&status) {
            return;
        }
        state.told.insert(id, status);
        self.tell(state, named_state(&name_of(w), &state_told(w)));
    }

    /// What waits for an approval, where it is more than before
    fn tell_asks(&self, state: &mut State, w: &Value) {
        let now = asking(w);
        let had = state.asked.insert(text(w, "id"), now).unwrap_or_default();
        if now.0 > had.0 || now.1 > had.1 {
            let line = format!("{}: waits for approval of {}", name_of(w), asks_of(w));
            self.tell(state, Row::of(line, Look::Warning));
        }
    }

    pub fn tell_line(&self, line: &str) {
        let mut state = self.state();
        self.tell(&mut state, Row::of(line, Look::Warning));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the connection was made again since this was asked last
    pub fn came_again(&self) -> bool {
        std::mem::take(&mut self.state().again)
    }

    /// The workers as they are, and their changes from then on
    pub fn listen(&self, asker: &Asker) -> Result<()> {
        let (tx, rx) = mpsc::channel();
        let live = self.clone();
        /* Begun on the socket's thread, before it reads on: a change that
         * comes right after the list would be lost under it */
        asker.ask_then("workers/listen", vec![], move |answer| {
            let _ = tx.send(answer.map(|workers| live.begin(workers, false)));
        });
        rx.recv()
            .unwrap_or_else(|_| Err(Failure::new(Exit::NotReached, "The connection ended")))
    }

    fn begin(&self, answer: Value, tell: bool) {
        let Value::Array(workers) = answer else {
            return;
        };
        let mut state = self.state();
        for w in &workers {
            let (id, status) = (text(w, "id"), text(w, "status"));
            let changed = state.told.get(&id).is_some_and(|t| *t != status);
            if tell && changed && !state.quiet.contains(&id) {
                self.tell(&mut state, named_state(&name_of(w), &state_told(w)));
            }
            state.told.insert(id, status);
            if tell {
                self.tell_asks(&mut state, w);
            } else {
                state.asked.insert(text(w, "id"), asking(w));
            }
        }
        state.workers = workers;
    }

    /// On the socket's thread: nothing here waits for an answer
    pub fn heed(&self, news: News, asker: Option<&Asker>) {
        match &news {
            News::Again => {
                {
                    let mut state = self.state();
                    state.connected = true;
                    state.again = true;
                    self.tell(&mut state, Row::of("Connected again", Look::Ok));
                }
                if let Some(asker) = asker {
                    let live = self.clone();
                    asker.ask_then("workers/listen", vec![], move |answer| {
                        if let Ok(workers) = answer {
                            live.begin(workers, true);
                        }
                    });
                }
            }
            News::Lost(why) => {
                let mut state = self.state();
                state.connected = false;
                let line = format!("Connection lost ({why}), trying again");
                self.tell(&mut state, Row::of(line, Look::Warning));
            }
            News::Refused(why) => {
                let mut state = self.state();
                state.connected = false;
                self.tell(&mut state, Row::of(why, Look::Error));
            }
            News::Event(name, body) => self.event(name, body),
        }
        let mut state = self.state();
        state.followers.retain(|f| f.send(news.clone()).is_ok());
    }

    fn event(&self, name: &str, body: &Value) {
        let mut state = self.state();
        match name {
            "workers/create" => {
                let id = text(body, "id");
                if !id.is_empty() && !state.workers.iter().any(|w| text(w, "id") == id) {
                    state.told.insert(id, text(body, "status"));
                    state.workers.push(body.clone());
                    let line = format!("{}: a new worker", name_of(body));
                    self.tell(&mut state, Row::of(line, Look::Plain));
                }
            }
            "workers/remove" => {
                let id = body.as_str().unwrap_or_default();
                if let Some(at) = state.workers.iter().position(|w| text(w, "id") == id) {
                    let gone = state.workers.remove(at);
                    state.told.remove(id);
                    if state.quiet.contains(id) {
                        return;
                    }
                    self.tell(&mut state, named_state(&name_of(&gone), "removed"));
                }
            }
            /* The worker's own path alone: the others are its components */
            "workers/status-change" if body["path"] != "/" => {}
            "workers/update" | "workers/status-change" => {
                let id = text(body, "id");
                let Some(w) = state.workers.iter_mut().find(|w| text(w, "id") == id) else {
                    return;
                };
                if let (Some(w), Some(new)) = (w.as_object_mut(), body.as_object()) {
                    for (field, value) in new.iter().filter(|(f, _)| *f != "path") {
                        w.insert(field.clone(), value.clone());
                    }
                }
                let w = w.clone();
                self.tell_asks(&mut state, &w);
                if text(&w, "status") == "unhealthy" {
                    state.unsettled.entry(id).or_insert_with(Instant::now);
                } else {
                    state.unsettled.remove(&id);
                    self.tell_status(&mut state, &w);
                }
            }
            _ => {}
        }
    }

    fn tell(&self, state: &mut State, told: Row) {
        let time = self.out.time(&json!(Timestamp::now().to_string()));
        let time = time.split(' ').next_back().unwrap_or_default();
        let mut line = Row::of(format!("{time} "), Look::Dim);
        for (text, look) in told.0 {
            line = line.lines(text.replace('\n', "\n    "), look);
        }
        if let Some(held) = &mut state.held {
            held.push(line);
            return;
        }
        self.out.note_row(&line);
    }

    pub fn workers(&self) -> Vec<Value> {
        self.state().workers.clone()
    }

    /// What each says it does, read just now: no event of the list tells that
    pub fn say(&self, read: &[Value]) {
        let mut state = self.state();
        for w in state.workers.iter_mut().filter_map(Value::as_object_mut) {
            let Some(now) = read.iter().find(|r| Some(&r["id"]) == w.get("id")) else {
                continue;
            };
            for field in ["glance", "activity"] {
                match &now[field] {
                    Value::Null => w.remove(field),
                    said => w.insert(field.to_owned(), said.clone()),
                };
            }
        }
    }

    pub fn worker(&self, id: &str) -> Option<Value> {
        let state = self.state();
        state.workers.iter().find(|w| text(w, "id") == id).cloned()
    }

    pub fn connected(&self) -> bool {
        self.state().connected
    }

    pub fn named(&self) -> Vec<Named> {
        let state = self.state();
        let named = state.workers.iter().map(|w| Named {
            id: text(w, "id"),
            name: text(w, "displayName"),
            group: text(w, "group"),
            runs: RUNNING.contains(&text(w, "status").as_str()),
        });
        named.collect()
    }

    /// All that comes from now on, until the receiver is dropped
    pub fn follow(&self) -> Receiver<News> {
        let (tx, rx) = mpsc::channel();
        self.state().followers.push(tx);
        rx
    }

    /// A command tells how these workers end: their changes are not told
    pub fn quiet(&self, workers: &[Value]) {
        let ids = workers.iter().map(|w| text(w, "id"));
        self.state().quiet.extend(ids);
    }

    /// They are told again, but for the state the command saw last. What
    /// came since is told in a moment, if it is another one still
    pub fn loud(&self, seen: &[Value]) {
        let mut state = self.state();
        for w in seen {
            state.told.insert(text(w, "id"), text(w, "status"));
        }
        let quiet = std::mem::take(&mut state.quiet);
        let now = Instant::now();
        state
            .unsettled
            .extend(quiet.into_iter().map(|id| (id, now)));
    }

    /// One made by a command, known at once: its event may come later, and
    /// tells nothing new then
    pub fn made(&self, worker: &Value) {
        let mut state = self.state();
        let id = text(worker, "id");
        if !id.is_empty() && !state.workers.iter().any(|w| text(w, "id") == id) {
            state.told.insert(id, text(worker, "status"));
            state.workers.push(worker.clone());
        }
    }

    /// One a command deleted
    pub fn deleted(&self, id: &str) {
        let mut state = self.state();
        state.workers.retain(|w| text(w, "id") != id);
        state.told.remove(id);
    }

    /// Another has the screen
    pub fn hold(&self) {
        self.state().held = Some(vec![]);
    }

    pub fn release(&self) {
        let held = self.state().held.take();
        for line in held.into_iter().flatten() {
            self.out.note_row(&line);
        }
    }
}
