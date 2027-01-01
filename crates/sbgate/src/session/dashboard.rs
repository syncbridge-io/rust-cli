//! A worker's dashboards in a terminal: the whole read again as it changes,
//! at most once a second, and drawn by the kind of data each widget has
use std::io::{self, IsTerminal, Write};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, poll, read};
use crossterm::style::{Print, ResetColor};
use crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, size,
};
use crossterm::{cursor, execute, queue};
use serde_json::{Map, Value, json};
use unicode_width::UnicodeWidthStr;

use super::Session;
use super::footer::{legend, rule, shortened};
use super::socket::News;
use super::terminal::{self, Whole};
use crate::signin::Notice;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{self, Look, Row};
use sbcommon::output::{Out, clean, one_text, size as size_of, text};
use sbcommon::pace::paced;
use sbcommon::workers::{name_of, state_told};

/// The least time between two readings of the whole
const REST: Duration = Duration::from_secs(1);
const TITLES: usize = 22;
/// Between what a row tells and its keys
const GAP: usize = 3;
const CHART: usize = 40;
const CELL: usize = 40;

pub fn run(session: &Session, worker: &Value, once: bool) -> Result<Exit> {
    let out = &session.out;
    let id = text(worker, "id");
    if once || out.json || !io::stdout().is_terminal() || !io::stdin().is_terminal() {
        let all = session.dashboards(&id)?;
        if out.json {
            out.json(&all);
            return Ok(Exit::Done);
        }
        let tabs = tabs_of(&all);
        if tabs.is_empty() {
            return Err(none_of(worker));
        }
        for tab in tabs {
            out.row(&Row::of(title_of(tab), Look::Head));
            for row in draw(tab, &all, out, Duration::ZERO) {
                out.row(&row.trimmed());
            }
        }
        return Ok(Exit::Done);
    }
    session.live.hold();
    let shown = follow(session, worker, &id);
    unlisten(session, &id);
    session.live.release();
    shown.map(|()| Exit::Done)
}

impl Session {
    /// As they are now, and not followed
    pub fn dashboards(&self, id: &str) -> Result<Value> {
        let ask = vec![json!(id), json!("en")];
        let all = self.asker.ask("worker/listen-dashboards", ask)?;
        unlisten(self, id);
        Ok(all)
    }
}

fn none_of(worker: &Value) -> Failure {
    Failure::failed(format!("{} has no dashboards", name_of(worker)))
}

fn unlisten(session: &Session, id: &str) {
    session
        .asker
        .ask_then("worker/unlisten-dashboards", vec![json!(id)], |_| {});
}

/// The screen while a dashboard has it: given back however it ends
pub struct Screen {
    /// The command line's, which comes back after it
    _whole: Option<Whole>,
}

/// What came of the keys in a moment
pub enum Pressed {
    Nothing,
    /// To be drawn anew
    Other,
    Key(KeyEvent),
}

/// A key is use of the sign-in. One that puts off its end does nothing else
pub fn pressed(session: &Session) -> io::Result<Pressed> {
    if !poll(Duration::from_millis(100))? {
        return Ok(Pressed::Nothing);
    }
    let Event::Key(key) = read()? else {
        return Ok(Pressed::Other);
    };
    if key.kind == KeyEventKind::Release {
        return Ok(Pressed::Nothing);
    }
    if let Some(console) = &session.console {
        let warned = matches!(console.notice(), Some(Notice::Unused(_)));
        console.used();
        if warned {
            return Ok(Pressed::Other);
        }
    }
    Ok(Pressed::Key(key))
}

impl Screen {
    pub fn take() -> io::Result<Self> {
        let whole = terminal::lend();
        enable_raw_mode()?;
        let screen = Self { _whole: whole };
        execute!(io::stdout(), EnterAlternateScreen, cursor::Hide)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), ResetColor, cursor::Show, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

fn follow(session: &Session, worker: &Value, id: &str) -> Result<()> {
    let news = session.live.follow();
    let ask = || {
        session
            .asker
            .ask("worker/listen-dashboards", vec![json!(id), json!("en")])
    };
    let mut all = ask()?;
    if tabs_of(&all).is_empty() {
        return Err(none_of(worker));
    }
    let failed = |e: io::Error| Failure::failed(format!("The screen could not be used: {e}"));
    let screen = Screen::take().map_err(failed)?;
    let mut read_at = Instant::now();
    let (mut tab, mut top) = (0, 0);
    /* Changed since it was read: read once more when its time comes, so that
     * the last change is never left out */
    let mut stale = false;
    let mut tried_at = read_at;
    let mut trouble: Option<String> = None;
    let mut painted: Option<Instant> = None;
    let mut around = (vec![], vec![]);
    loop {
        loop {
            match news.try_recv() {
                Ok(News::Event(name, body)) => {
                    stale |= name == "workers/remove" && body == id
                        || name == "worker/dashboard-change" && text(&body, "workerId") == id
                        || name == "workers/status-change" && text(&body, "id") == id;
                }
                Ok(News::Again) => stale = true,
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        if stale && session.live.connected() && tried_at.elapsed() >= paced(REST) {
            tried_at = Instant::now();
            painted = None;
            match ask() {
                Ok(now) => {
                    all = now;
                    read_at = tried_at;
                    (stale, trouble) = (false, None);
                }
                /* It stays stale: tried again, and told meanwhile */
                Err(e) => trouble = Some(e.message),
            }
        }
        let tabs = tabs_of(&all);
        tab = tab.min(tabs.len().saturating_sub(1));
        let (width, height) = size().map_err(failed)?;
        let (width, height) = (width as usize, height as usize);
        /* What it tells beside the keys is as it is now */
        let state = match (session.live.worker(id), &trouble) {
            _ if !session.live.connected() => "not connected: as it was last".into(),
            (None, _) => "removed: as it was last".into(),
            (_, Some(why)) => format!("not read, as it was last: {why}"),
            (Some(now), None) => state_told(&now),
        };
        let state = Row::of(format!("● {state}"), look_of_state(&state));
        let titles: Vec<String> = tabs.iter().map(|t| title_of(t)).collect();
        let name = name_of(worker);
        let head = |keys: &[_]| head(&name, state.clone(), &titles, tab, keys, (width, height));
        let told = (head(&[]), session.foot(width, height));
        let room = height.saturating_sub(told.0.len() + told.1.len()).max(1);
        if around != told || painted.is_none_or(|p| p.elapsed() >= REST) {
            let rows = tabs
                .get(tab)
                .map(|t| draw(t, &all, &session.out, read_at.elapsed()))
                .unwrap_or_default();
            top = top.min(rows.len().saturating_sub(room));
            let scroll = scroll(top, room, rows.len());
            let mut keys = vec![];
            if tabs.len() > 1 {
                keys.push(("Tab", "next"));
            }
            keys.extend(scroll.as_deref().map(|s| ("↑↓", s)));
            keys.push(("q", "close"));
            let mut page = head(&keys);
            page.extend(rows.iter().skip(top).take(room).cloned());
            page.resize(height.saturating_sub(told.1.len()), Row::default());
            page.extend(told.1.iter().cloned());
            around = told;
            paint(&page, width, height).map_err(failed)?;
            painted = Some(Instant::now());
        }
        let key = match pressed(session).map_err(failed)? {
            Pressed::Nothing => continue,
            Pressed::Other => {
                painted = None;
                continue;
            }
            Pressed::Key(key) => key,
        };
        painted = None;
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Tab | KeyCode::Right => (tab, top) = ((tab + 1) % tabs.len().max(1), 0),
            KeyCode::BackTab | KeyCode::Left => {
                let count = tabs.len().max(1);
                (tab, top) = ((tab + count - 1) % count, 0);
            }
            code => top = moved(top, room, code),
        }
    }
    drop(screen);
    Ok(())
}

/// Where a key takes one. Past the end is no further than it: whoever draws
/// sees to that
pub fn moved(top: usize, room: usize, key: KeyCode) -> usize {
    match key {
        KeyCode::Down => top + 1,
        KeyCode::Up => top.saturating_sub(1),
        KeyCode::PageDown | KeyCode::Char(' ') => top + room,
        KeyCode::PageUp => top.saturating_sub(room),
        KeyCode::Home => 0,
        KeyCode::End => usize::MAX - room,
        _ => top,
    }
}

/// Where more is than there is room for
pub fn scroll(top: usize, room: usize, rows: usize) -> Option<String> {
    let last = (top + room).min(rows);
    (rows > room).then(|| format!("{}-{last} of {rows}", top + 1))
}

/// Over what takes the whole screen: whose it is and how that is, its pages in a
/// row of their own, and a line as over the footer. The keys are at the end of
/// the last row, the most needed one last
pub fn head(
    name: &str,
    state: Row,
    titles: &[String],
    at: usize,
    keys: &[(&str, &str)],
    (width, height): (usize, usize),
) -> Vec<Row> {
    let room = width.saturating_sub(1);
    let whose = |room: usize| {
        /* A long name leaves the state its place, a long state the name half */
        let left = room.saturating_sub(state.plain().width() + 3).max(room / 2);
        let name = shortened(Row::of(name, Look::Head), left);
        shortened(name.and("   ", Look::Plain).with(state.clone()), room)
    };
    let mut rows = if titles.is_empty() {
        vec![with_keys(whose, keys, room)]
    } else {
        let pages = |room| pages(titles, at, room);
        vec![whose(room), with_keys(pages, keys, room)]
    };
    rows.extend(rule(width, height));
    rows
}

/// What a row tells, and the keys at its end: where they do not fit the last
/// one alone stays, for which the rest is cut
fn with_keys(row: impl Fn(usize) -> Row, keys: &[(&str, &str)], room: usize) -> Row {
    let mut keys = keys.to_vec();
    loop {
        let told = legend(&keys);
        let wide = told.plain().width();
        let whole = row(room);
        let left = room.saturating_sub(whole.plain().width() + wide);
        if wide == 0 {
            return whole;
        }
        if left >= GAP {
            return whole.and(" ".repeat(left), Look::Plain).with(told);
        }
        if keys.len() > 1 {
            keys.remove(keys.len() - 2);
            continue;
        }
        let cut = row(room.saturating_sub(wide + GAP));
        let left = room.saturating_sub(cut.plain().width() + wide);
        return shortened(cut.and(" ".repeat(left), Look::Plain).with(told), room);
    }
}

/// The one that is shown is always in it: those before it give way
fn pages(titles: &[String], at: usize, room: usize) -> Row {
    let from = |first: usize| {
        let mut row = Row::of(if first > 0 { "... " } else { "" }, Look::Dim);
        for (i, title) in titles.iter().enumerate().skip(first) {
            /* Marked in words too, where there is more than one */
            row = match i == at {
                true if titles.len() > 1 => row.and(format!("[{title}]"), Look::Info),
                true => row.and(title, Look::Info),
                false => row.and(format!(" {title} "), Look::Dim),
            };
            row = row.and(" ", Look::Plain);
        }
        row.trimmed()
    };
    let is_seen = |first: &usize| {
        let after: usize = titles[at + 1..].iter().map(|t| t.width() + 3).sum();
        from(*first).plain().width().saturating_sub(after) + 3 <= room
    };
    let first = (0..at).find(is_seen).unwrap_or(at);
    shortened(from(first), room)
}

/// Yellow where it is not a state: not connected, or not read
fn look_of_state(state: &str) -> Look {
    match Look::of_state(state) {
        Look::Plain => Look::Warning,
        look => look,
    }
}

pub fn paint(page: &[Row], width: usize, height: usize) -> io::Result<()> {
    let color = look::on_stdout();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for (y, row) in page.iter().take(height).enumerate() {
        queue!(out, cursor::MoveTo(0, y as u16))?;
        queue!(out, Print(row.cut(width).shown(color)))?;
        queue!(out, Clear(ClearType::UntilNewLine))?;
    }
    out.flush()
}

fn tabs_of(all: &Value) -> Vec<&Value> {
    all["dashboards"].as_array().into_iter().flatten().collect()
}

fn title_of(of: &Value) -> String {
    ["title", "name", "id"]
        .iter()
        .map(|f| text(of, f))
        .find(|t| !t.is_empty())
        .unwrap_or_default()
}

/// A dashboard: the widgets of no section, then each section's
fn draw(tab: &Value, all: &Value, out: &Out, age: Duration) -> Vec<Row> {
    let mut rows = vec![];
    if all["live"] == false {
        rows.push(Row::of("It does not run: its last data", Look::Dim));
    }
    let widgets: Vec<&Value> = tab["widgets"].as_array().into_iter().flatten().collect();
    let sections: Vec<&Value> = tab["sections"].as_array().into_iter().flatten().collect();
    let known = |w: &Value| sections.iter().any(|s| s["id"] == w["section"]);
    let view = View { all, out, age };
    for w in widgets.iter().filter(|w| !known(w)) {
        rows.extend(view.widget(w));
    }
    for s in &sections {
        let its: Vec<_> = widgets.iter().filter(|w| w["section"] == s["id"]).collect();
        if its.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::default());
        }
        rows.push(Row::of(title_of(s), Look::Head));
        for w in its {
            rows.extend(view.widget(w));
        }
    }
    rows
}

struct View<'a> {
    all: &'a Value,
    out: &'a Out,
    /// Since the data was read
    age: Duration,
}

impl View<'_> {
    fn widget(&self, w: &Value) -> Vec<Row> {
        let data = &self.all["data"][text(w, "path").as_str()];
        let props = &w["properties"];
        let title = pad(&title_of(w), TITLES);
        let begin = Row::of(format!("  {title} "), Look::Plain);
        let issues = said(&w["issues"]);
        if !issues.is_empty() {
            return vec![begin.and(issues.join("; "), Look::Error)];
        }
        let kind = data["kind"].as_str();
        /* A plugin's type: drawn once, by its own template */
        let of_type = &w["template"];
        if of_type.is_object() && matches!(kind, Some("value" | "series")) {
            let mut pieces = vec![];
            let bound = json!({ "prop": props, "data": match kind {
                Some("value") => json!({ "value": data["value"] }),
                _ => data["series"].clone(),
            } });
            self.template(of_type, &bound, &mut pieces);
            if !pieces.is_empty() {
                let row = in_a_line(begin, pieces);
                let drawn = self.attention(data, None);
                return vec![row.and(if drawn { "  !" } else { "" }, Look::Warning)];
            }
        }
        let type_of = text(w, "type");
        let type_of = type_of.split('@').next().unwrap_or_default();
        match kind {
            Some("table") if matches!(type_of, "core.bars" | "core.pie") => {
                self.categories(&title, props, data)
            }
            Some("value") => vec![self.value(begin, w, data)],
            Some("series") => self.series(&title, props, data),
            Some("table" | "feed") => self.table(&title, w, data),
            _ => vec![begin.and("–", Look::Dim)],
        }
    }

    fn value(&self, row: Row, w: &Value, data: &Value) -> Row {
        let props = &w["properties"];
        let value = &data["value"];
        let tone = look_of(&text(data, "tone"));
        let row = if let Some(status) = value["status"].as_str() {
            let said = one_text(&value["text"]);
            let said = if said.is_empty() {
                status.to_owned()
            } else {
                said
            };
            let look = look_of(status);
            row.and("● ", if tone == Look::Plain { look } else { tone })
                .and(said, tone)
        } else {
            let row = match (props["min"].as_f64(), props["max"].as_f64(), value.as_f64()) {
                (min, Some(max), Some(v)) if max > min.unwrap_or(0.0) => {
                    let min = min.unwrap_or(0.0);
                    let part = ((v - min) / (max - min)).clamp(0.0, 1.0);
                    let look = if tone == Look::Plain {
                        Look::Info
                    } else {
                        tone
                    };
                    row.and(bar(part, 20), look).and(" ", Look::Plain)
                }
                _ => row,
            };
            row.and(self.shown(value, props), tone)
        };
        let row = match one_text(&data["hint"]) {
            hint if hint.is_empty() => row,
            hint => row.and(format!("  {hint}"), Look::Dim),
        };
        match self.attention(data, None) {
            true => row.and("  !", Look::Warning),
            false => row,
        }
    }

    /// Whether attention is drawn to it, and not over yet
    fn attention(&self, data: &Value, key: Option<&str>) -> bool {
        data["attention"].as_array().into_iter().flatten().any(|a| {
            a["key"].as_str() == key
                && a["left"]
                    .as_f64()
                    .is_none_or(|left| left > self.age.as_millis() as f64)
        })
    }

    fn shown(&self, value: &Value, props: &Value) -> String {
        let unit = one_text(&props["unit"]);
        let shown = self.formatted(value, &text(props, "format"), props["decimals"].as_u64());
        if unit.is_empty() || value.is_null() {
            shown
        } else {
            format!("{shown} {unit}")
        }
    }

    fn series(&self, title: &str, props: &Value, data: &Value) -> Vec<Row> {
        let none = Map::new();
        let series = data["series"].as_object().unwrap_or(&none);
        let mut rows = vec![];
        let many = series.len() > 1;
        if many {
            rows.push(Row::of(format!("  {}", title.trim_end()), Look::Plain));
        }
        for (name, points) in series {
            let label = one_text(&props["labels"][name.as_str()]);
            let label = if label.is_empty() {
                name.clone()
            } else {
                label
            };
            let label = if many {
                pad(&format!("  {label}"), TITLES)
            } else {
                title.to_owned()
            };
            let values: Vec<f64> = points
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p[1].as_f64())
                .collect();
            let last = values
                .last()
                .map_or("–".into(), |v| self.shown(&json!(v), props));
            rows.push(
                Row::of(format!("  {label} "), Look::Plain)
                    .and(line_chart(&values, CHART), Look::Info)
                    .and(format!(" {last}"), Look::Plain),
            );
        }
        if series.is_empty() {
            rows.push(Row::of(format!("  {title} –"), Look::Plain));
        }
        rows
    }

    fn table(&self, title: &str, w: &Value, data: &Value) -> Vec<Row> {
        let props = &w["properties"];
        let mut items: Vec<&Value> = data["rows"].as_array().into_iter().flatten().collect();
        let mut rows = vec![
            Row::of(format!("  {}", title.trim_end()), Look::Plain)
                .and(format!("  {}", items.len()), Look::Dim),
        ];
        let feed = data["kind"] == "feed";
        if feed {
            /* The newest first */
            items.sort_by(|a, b| b["at"].as_f64().total_cmp_to(a["at"].as_f64()));
        }
        let mark = |item: &Value| {
            let drawn = !feed && self.attention(data, item["key"].as_str());
            Row::of(if drawn { "  ! " } else { "    " }, Look::Warning)
        };
        let template = [&w["template"], &props["template"]]
            .into_iter()
            .find(|t| t.is_object());
        if let Some(template) = template {
            for item in items {
                let mut pieces = vec![];
                let bound = json!({ "row": item["row"], "prop": props });
                self.template(template, &bound, &mut pieces);
                rows.push(in_a_line(mark(item), pieces));
            }
            return rows;
        }
        let columns = columns_of(props, &items);
        let cells: Vec<Vec<(String, Look)>> = items
            .iter()
            .map(|item| {
                let row = &item["row"];
                let mut cells: Vec<_> = columns
                    .iter()
                    .map(|c| {
                        let value = &row[text(c, "field").as_str()];
                        let shown = self.formatted(value, &text(c, "format"), None);
                        let tone = text(c, "tone");
                        let tone = if tone.is_empty() {
                            Look::Plain
                        } else {
                            look_of(&text(row, &tone))
                        };
                        (super::short(&clean(&shown), CELL), tone)
                    })
                    .collect();
                if feed {
                    cells.insert(0, (self.formatted(&item["at"], "time", None), Look::Dim));
                }
                cells
            })
            .collect();
        let mut heads: Vec<String> = columns.iter().map(|c| clean(&title_or_field(c))).collect();
        if feed {
            heads.insert(0, "Time".into());
        }
        let width = |i: usize| {
            let own = cells.iter().map(|r| r[i].0.width());
            own.chain([heads[i].width()]).max().unwrap_or(0)
        };
        let widths: Vec<usize> = (0..heads.len()).map(width).collect();
        if !items.is_empty() {
            let line: Vec<_> = heads.iter().zip(&widths).map(|(h, w)| pad(h, *w)).collect();
            rows.push(Row::of(format!("    {}", line.join("  ")), Look::Dim));
        }
        for (item, cells) in items.iter().zip(cells) {
            let mut row = mark(item);
            for ((cell, look), w) in cells.into_iter().zip(&widths) {
                row = row.and(pad(&cell, *w), look).and("  ", Look::Plain);
            }
            rows.push(row);
        }
        rows
    }

    /// Bars, or a pie: a category each, the largest first
    fn categories(&self, title: &str, props: &Value, data: &Value) -> Vec<Row> {
        let mut items: Vec<&Value> = data["rows"].as_array().into_iter().flatten().collect();
        items.sort_by(|a, b| {
            let value = |i: &Value| i["row"]["value"].as_f64();
            value(b).total_cmp_to(value(a))
        });
        let mut rows = vec![
            Row::of(format!("  {}", title.trim_end()), Look::Plain)
                .and(format!("  {}", items.len()), Look::Dim),
        ];
        rows.extend(items.iter().map(|item| {
            let (key, row) = (text(item, "key"), &item["row"]);
            let label = one_text(&row["label"]);
            let label = if label.is_empty() { &key } else { &label };
            let drawn = self.attention(data, Some(&key));
            let hint = one_text(&row["hint"]);
            Row::of(if drawn { "  ! " } else { "    " }, Look::Warning)
                .and(pad(&clean(label), TITLES), Look::Plain)
                .and(
                    format!(" {}", self.shown(&row["value"], props)),
                    look_of(&text(row, "tone")),
                )
                .and(
                    if hint.is_empty() {
                        hint
                    } else {
                        format!("  {hint}")
                    },
                    Look::Dim,
                )
        }));
        rows
    }

    /// A template on one line: what its nodes show, one after another. `from`
    /// holds what they are bound to: `row`, `prop`, `data`
    fn template(&self, node: &Value, from: &Value, out: &mut Vec<(String, Look)>) {
        let bound = |binding: &str| -> Value {
            let mut value = from;
            for key in binding.split('.') {
                value = &value[key];
            }
            value.clone()
        };
        let when = text(node, "ifValue");
        let has = |v: &Value| !v.is_null() && v != "";
        if !when.is_empty() && !has(&bound(&when)) {
            return;
        }
        for child in node["children"].as_array().into_iter().flatten() {
            self.template(child, from, out);
        }
        let value = bound(&text(node, "value"));
        let label = one_text(&node["label"]);
        let kind = text(node, "type");
        if matches!(kind.as_str(), "stack" | "grid" | "divider")
            || value.is_array()
            || !has(&value) && label.is_empty()
        {
            return;
        }
        let tone = text(node, "tone");
        let tone = if tone.contains('.') {
            one_text(&bound(&tone))
        } else {
            tone
        };
        let look = look_of(&tone);
        let (shown, look) = match kind.as_str() {
            "light" => {
                let status = one_text(value.get("status").unwrap_or(&value));
                let look = if tone.is_empty() {
                    look_of(&status)
                } else {
                    look
                };
                (format!("● {status}"), look)
            }
            "text" | "badge" if !label.is_empty() => (label, look),
            _ => {
                let unit = one_text(&node["unit"]);
                let shown =
                    self.formatted(&value, &text(node, "format"), node["decimals"].as_u64());
                let parts = [label, shown, unit];
                let parts: Vec<_> = parts.iter().filter(|p| !p.is_empty()).collect();
                let parts: Vec<_> = parts.into_iter().map(String::as_str).collect();
                (parts.join(" "), look)
            }
        };
        out.push((shown.trim_end().to_owned(), look));
    }

    /// As the web UI shows it, by its format
    fn formatted(&self, value: &Value, format: &str, decimals: Option<u64>) -> String {
        if format == "time" {
            let time = match value.as_f64() {
                Some(ms) => jiff::Timestamp::from_millisecond(ms as i64)
                    .map(|t| self.out.time(&json!(t.to_string())))
                    .unwrap_or_default(),
                None => self.out.time(value),
            };
            return if time.is_empty() { "–".into() } else { time };
        }
        let n = match value {
            Value::Number(n) => n.as_f64().unwrap_or(0.0),
            Value::Null => return "–".into(),
            Value::Bool(b) => return if *b { "yes" } else { "no" }.into(),
            other => return one_text(other),
        };
        match format {
            "percent" => format!("{}%", rounded(n, decimals.or(Some(1)))),
            "bytes" if decimals.is_none() => size_of(n),
            "bytes" => {
                let (mut v, mut i) = (n, 0);
                while v.abs() >= 1024.0 && i < 4 {
                    v /= 1024.0;
                    i += 1;
                }
                let unit = ["B", "KB", "MB", "GB", "TB"][i];
                let decimals = decimals.or(Some(u64::from(i > 0)));
                format!("{} {unit}", rounded(v, decimals))
            }
            "duration" => {
                let s = n.round() as i64;
                match (s / 3600, s % 3600 / 60, s % 60) {
                    (0, 0, s) => format!("{s}s"),
                    (0, m, s) => format!("{m}m {s}s"),
                    (h, m, _) => format!("{h}h {m}m"),
                }
            }
            _ => rounded(n, decimals),
        }
    }
}

fn in_a_line(mut row: Row, pieces: Vec<(String, Look)>) -> Row {
    for (i, (text, look)) in pieces.into_iter().enumerate() {
        row = row
            .and(if i > 0 { "  " } else { "" }, Look::Plain)
            .and(text, look);
    }
    row
}

trait TotalOrder {
    fn total_cmp_to(&self, other: Self) -> std::cmp::Ordering;
}

impl TotalOrder for Option<f64> {
    fn total_cmp_to(&self, other: Self) -> std::cmp::Ordering {
        self.unwrap_or(0.0).total_cmp(&other.unwrap_or(0.0))
    }
}

/// Its own columns, else each field there is
fn columns_of(props: &Value, items: &[&Value]) -> Vec<Value> {
    if let Some(columns) = props["columns"].as_array() {
        return columns.clone();
    }
    let mut fields: Vec<&String> = vec![];
    for field in items
        .iter()
        .filter_map(|i| i["row"].as_object())
        .flat_map(Map::keys)
    {
        if !fields.contains(&field) {
            fields.push(field);
        }
    }
    let format = |f: &str| match f {
        "value" => props["format"].clone(),
        _ => Value::Null,
    };
    fields
        .into_iter()
        .map(|f| json!({ "field": f, "format": format(f) }))
        .collect()
}

fn title_or_field(column: &Value) -> String {
    let title = one_text(&column["title"]);
    if title.is_empty() {
        text(column, "field")
    } else {
        title
    }
}

fn said(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(one_text)
        .collect()
}

/// A tone or a status. One not known, of a newer host, is drawn as none
fn look_of(tone: &str) -> Look {
    match tone {
        "ok" => Look::Ok,
        "info" | "accent" => Look::Info,
        "warning" => Look::Warning,
        "error" => Look::Error,
        "muted" | "unknown" => Look::Dim,
        _ => Look::Plain,
    }
}

fn rounded(n: f64, decimals: Option<u64>) -> String {
    let text = format!("{n:.*}", decimals.unwrap_or(3).min(12) as usize);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    if text == "-0" { "0" } else { text }.to_owned()
}

pub fn bar(part: f64, width: usize) -> String {
    let full = (part * width as f64).round() as usize;
    "█".repeat(full) + &"░".repeat(width - full)
}

/// The newest at the right, from nothing up to the most there was
pub fn line_chart(values: &[f64], width: usize) -> String {
    const STEPS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let values = &values[values.len().saturating_sub(width)..];
    let least = values.iter().copied().fold(0.0, f64::min);
    let most = values.iter().copied().fold(0.0, f64::max);
    let line: String = values
        .iter()
        .map(|v| {
            let part = if most > least {
                (v - least) / (most - least)
            } else {
                0.0
            };
            STEPS[(part * 7.0).round() as usize]
        })
        .collect();
    " ".repeat(width - values.len()) + &line
}

fn pad(text: &str, width: usize) -> String {
    let text = if text.width() > width {
        super::short(text, width.max(1))
    } else {
        text.to_owned()
    };
    let left = width.saturating_sub(text.width());
    text + &" ".repeat(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: Out = Out {
        json: false,
        utc: true,
        yes: false,
    };

    #[test]
    fn has_its_keys_beside_its_pages() {
        let keys = [("Tab", "next"), ("↑↓", "1-9 of 40"), ("q", "close")];
        let told = |titles: &[&str], width| {
            let titles: Vec<String> = titles.iter().map(ToString::to_string).collect();
            let state = Row::of("● started", Look::Ok);
            let rows = head("hl7-router", state, &titles, 0, &keys, (width, 8));
            rows.last().map(Row::plain).unwrap_or_default()
        };
        let two = ["Overview", "Beds"];
        assert_eq!(
            told(&two, 61),
            "[Overview]  Beds        Tab: next   ↑↓: 1-9 of 40   q: close"
        );
        /* The least needed goes first, and the way out stays */
        assert_eq!(told(&two, 41), "[Overview]  Beds    Tab: next   q: close");
        assert_eq!(told(&two, 31), "[Overview]  Beds      q: close");
        assert_eq!(told(&two, 21), "[Overv...   q: close");
        assert_eq!(told(&[], 41), "hl7-router   ● started          q: close");
    }

    #[test]
    fn tells_whose_it_is_over_its_pages() {
        let told = |name: &str, state: &str, titles: &[&str], at, width, height| {
            let titles: Vec<String> = titles.iter().map(ToString::to_string).collect();
            let state = Row::of(format!("● {state}"), Look::Ok);
            let rows = head(name, state, &titles, at, &[], (width, height));
            rows.iter().map(Row::plain).collect::<Vec<_>>()
        };
        let edge = "─".repeat(39);
        assert_eq!(
            told("hl7-router", "started", &["Overview", "Beds"], 0, 40, 24),
            ["hl7-router   ● started", "[Overview]  Beds", edge.as_str()]
        );
        /* No mark on the only one, and no line in a low terminal */
        let one = told("hl7-router", "started", &["Overview"], 0, 40, 8);
        assert_eq!(one, ["hl7-router   ● started", "Overview"]);
        /* The state and the page that is shown stay in a narrow one */
        let narrow = told(
            "a-listener-of-many-beds",
            "started",
            &["Overview", "Beds", "Alarms"],
            2,
            24,
            8,
        );
        assert_eq!(narrow, ["a-listen...   ● started", "...  Beds  [Alarms]"]);
        let long = told("hl7-router", "failed: the port is in use", &[], 0, 24, 8);
        assert_eq!(long, ["hl7-router   ● faile..."]);
    }

    fn drawn(widgets: Value, data: Value) -> String {
        let tab = json!({ "widgets": widgets, "sections": [{ "id": "s", "title": "Queue" }] });
        let all = json!({ "data": data, "live": true });
        draw(&tab, &all, &OUT, Duration::from_secs(1))
            .iter()
            .map(|r| r.plain().trim_end().to_owned() + "\n")
            .collect()
    }

    #[test]
    fn draws_values() {
        let told = drawn(
            json!([
                { "path": "a", "id": "a", "title": "Link", "section": "s" },
                { "path": "b", "id": "b", "title": "Sent", "properties": { "format": "bytes" } },
                { "path": "c", "id": "c", "title": "Full", "properties": { "min": 0, "max": 200, "unit": "ml" } },
                { "path": "d", "id": "d", "title": "Waits" },
                { "path": "e", "id": "e", "title": "Wrong", "issues": ["No columns"] },
            ]),
            json!({
                "a": { "kind": "value", "value": { "status": "from-the-future", "text": { "tr": "Bağlı", "en": "Up\u{1b}[2J" } }, "tone": "glowing" },
                "b": { "kind": "value", "value": 88447, "hint": "since noon" },
                "c": { "kind": "value", "value": 50, "attention": [{ "attention": "blink", "left": 5000 }] },
            }),
        );
        assert!(
            told.contains("Queue\n  Link                   ● Up\n"),
            "{told}"
        );
        assert!(told.contains("86.4 KB  since noon"), "{told}");
        assert!(told.contains("█████░░░░░░░░░░░░░░░ 50 ml  !"), "{told}");
        assert!(told.contains("  Waits                  –"), "{told}");
        assert!(told.contains("No columns"), "{told}");
        assert!(!told.contains('\u{1b}'));
    }

    #[test]
    fn draws_series_and_rows() {
        let told = drawn(
            json!([
                { "path": "a", "id": "a", "title": "Traffic", "properties": { "labels": { "in": "Received" }, "unit": "B/s" } },
                { "path": "b", "id": "b", "title": "Devices", "properties": { "columns": [{ "field": "name", "title": "Name" }, { "field": "up", "format": "duration" }] } },
                { "path": "c", "id": "c", "title": "Beds", "properties": { "template": { "type": "stack", "children": [
                    { "type": "text", "value": "row.bed" }, { "type": "number", "label": "HR", "value": "row.hr" },
                    { "type": "text", "value": "row.none", "ifValue": "row.none" } ] } } },
                { "path": "d", "id": "d", "title": "Events" },
            ]),
            json!({
                "a": { "kind": "series", "series": { "in": [[1, 0], [2, 50], [3, 100]], "out": [] } },
                "b": { "kind": "table", "rows": [{ "key": "k", "row": { "name": "GE", "up": 3700 } }],
                       "attention": [{ "attention": "blink", "key": "k" }] },
                "c": { "kind": "table", "rows": [{ "key": "1", "row": { "bed": "ICU-1", "hr": 72 } }] },
                "d": { "kind": "feed", "rows": [{ "at": 1000, "row": { "what": "old" } }, { "at": 2000, "row": { "what": "new" } }] },
            }),
        );
        assert!(told.contains("▁▅█ 100 B/s"), "{told}");
        assert!(told.contains("Received"), "{told}");
        assert!(told.contains("    Name  up\n  ! GE    1h 1m\n"), "{told}");
        assert!(told.contains("    ICU-1  HR 72\n"), "{told}");
        assert!(told.find("new") < told.find("old"), "{told}");
    }

    #[test]
    fn draws_categories_and_a_plugins_type() {
        let two = json!({ "type": "stack", "children": [
            { "type": "text", "value": "prop.site" },
            { "type": "number", "label": "Now", "value": "data.value.now" } ] });
        let one = json!({ "type": "stack", "children": [
            { "type": "text", "label": "Flow" }, { "type": "spark", "value": "data.in" } ] });
        let told = drawn(
            json!([
                { "path": "a", "title": "Sent to", "type": "core.bars@1", "properties": { "unit": "msg" } },
                { "path": "b", "title": "Lab", "type": "acme.lab@1", "template": two, "properties": { "site": "North" } },
                { "path": "c", "title": "Line", "type": "acme.line@1", "template": one },
            ]),
            json!({
                "a": { "kind": "table", "rows": [
                    { "key": "adt", "row": { "value": 3 } },
                    { "key": "oru", "row": { "label": "Results", "value": 12, "tone": "ok", "hint": "today" } }] },
                "b": { "kind": "value", "value": { "now": 7 } },
                "c": { "kind": "series", "series": { "in": [[1, 2]] } },
            }),
        );
        let lines: Vec<Vec<&str>> = told
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        assert_eq!(
            lines,
            [
                vec!["Sent", "to", "2"],
                vec!["Results", "12", "msg", "today"],
                vec!["adt", "3", "msg"],
                vec!["Lab", "North", "Now", "7"],
                vec!["Line", "Flow"],
            ],
            "{told}"
        );
    }

    #[test]
    fn keeps_to_the_width() {
        let row = Row::of("ab界c", Look::Plain).and("def", Look::Ok);
        assert_eq!(row.cut(3).plain(), "ab");
        assert_eq!(row.cut(4).plain(), "ab界");
        assert_eq!(row.cut(6).plain(), "ab界cd");
        assert_eq!(rounded(1.0, Some(1)), "1");
        assert_eq!(rounded(100.0, Some(0)), "100");
        assert_eq!(rounded(-0.0001, None), "0");
        assert_eq!(line_chart(&[], 3), "   ");
        assert_eq!(line_chart(&[5.0, 5.0], 3), " ██");
    }
}
