//! A worker's log channels: its console, and those its components write what
//! they receive and send to
use serde_json::{Value, json};
use ureq::http::Method;

use super::Session;
use super::prompt::{ChannelDo, ChannelHow, Other, SystemChannelDo};
use sbcommon::api::{Api, Does, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row};
use sbcommon::output::{Out, size, text};
use sbcommon::time::{seconds, span};

/// Of SyncBridge's own log
const OWN: &str = "/logs/channels";
const CONSOLE: &str = "console";
/// The word that takes back what was set
const DEFAULT: &str = "default";
/// More of a record's data than this is not shown
const MOST: usize = 4000;

fn path_of(id: &str) -> String {
    format!("/worker@{}/log-channels", encode(id))
}

/// As completion needs them
pub fn names(api: &Api, id: &str) -> Vec<Other> {
    let told = api.get(&path_of(id)).unwrap_or_default();
    each(&told["payload"])
        .map(|c| Other::named(text(c, "name")))
        .collect()
}

fn each(told: &Value) -> impl Iterator<Item = &Value> {
    told["channels"].as_array().into_iter().flatten()
}

impl Session {
    pub fn channel(&self, action: ChannelDo) -> Result<Exit> {
        match action {
            ChannelDo::List { worker } => {
                self.list_channels(&path_of(&text(&self.find(&worker)?, "id")))
            }
            ChannelDo::On {
                worker,
                channel,
                time,
            } => {
                let change = match time {
                    Some(time) => {
                        let time =
                            span(&time).ok_or_else(|| Failure::usage("--for: 30s, 10m, 2h, 1d"))?;
                        json!({ "enabledFor": seconds(&time) })
                    }
                    None => json!({ "enabled": true, "enabledFor": null }),
                };
                self.change_channel(Some(&worker), &channel, &change)
            }
            ChannelDo::Off { worker, channel } => {
                self.change_channel(Some(&worker), &channel, &json!({ "enabled": false }))
            }
            ChannelDo::Set(set) => {
                let change = changed(&set.how, &set.events, &set.max_size)?;
                if is_none(&change) {
                    return Err(Failure::usage(
                        "What of it? --level, --keep, --events, --error-stack or --max-size",
                    ));
                }
                self.change_channel(Some(&set.worker), &set.channel, &change)
            }
        }
    }

    pub fn own_channel(&self, action: SystemChannelDo) -> Result<Exit> {
        match action {
            SystemChannelDo::List => self.list_channels(OWN),
            SystemChannelDo::Set(how) => {
                let change = changed(&how, &None, &None)?;
                if is_none(&change) {
                    return Err(Failure::usage(
                        "What of it? --level, --keep or --error-stack",
                    ));
                }
                self.change_channel(None, CONSOLE, &change)
            }
        }
    }

    fn list_channels(&self, path: &str) -> Result<Exit> {
        let told = self.api.get(path)?["payload"].take();
        self.channels(&told);
        Ok(Exit::Done)
    }

    fn channels(&self, told: &Value) {
        let out = &self.out;
        if out.json {
            out.json(told);
            return;
        }
        let rows: Vec<Vec<String>> = each(told)
            .map(|c| {
                let days = c["retentionDays"].as_u64();
                vec![
                    text(c, "name"),
                    turn_of(out, c),
                    text(c, "level"),
                    days.map(|d| format!("{d} days")).unwrap_or_default(),
                    text(c, "count"),
                    out.time(&c["newest"]),
                    if c["orphan"] == true {
                        "no longer there, its records are".into()
                    } else {
                        text(c, "title")
                    },
                ]
            })
            .collect();
        out.table(
            &[
                "CHANNEL", "TURN", "LEVEL", "KEPT", "RECORDS", "LAST", "WHAT",
            ],
            &rows,
        );
        if let Some(takes) = told["size"].as_f64() {
            let most = told["maxSize"].as_f64();
            let most = most.map(|m| format!(" of {}", size(m))).unwrap_or_default();
            out.line(&format!("The log takes {}{most}", size(takes)));
        }
        if told["full"] == true {
            out.note("It is full: no channel is turned on for a time until records are removed");
        }
        if told["waiting"] == true {
            out.note("The disk is almost full: nothing but the console is written");
        }
    }

    /// Of a worker, or of SyncBridge's own log
    fn change_channel(&self, worker: Option<&str>, channel: &str, change: &Value) -> Result<Exit> {
        let query = [("channel", channel.to_owned())];
        let path = match worker {
            Some(worker) => path_of(&text(&self.find(worker)?, "id")),
            None => OWN.into(),
        };
        let told = self
            .api
            .call(Does::Change, Method::PATCH, &path, &query, Some(change))?["payload"]
            .take();
        if self.out.json {
            self.out.json(&told);
            return Ok(Exit::Done);
        }
        let now = each(&told).find(|c| c["name"] == channel);
        let Some(now) = now else {
            self.out.line(&format!("{channel}: changed"));
            return Ok(Exit::Done);
        };
        let mut words = vec![turn_of(&self.out, now)];
        let level = text(now, "level");
        if !level.is_empty() {
            words.push(format!("level {level}"));
        }
        if let Some(days) = now["retentionDays"].as_u64() {
            words.push(format!("kept {days} days"));
        }
        if let Some(events) = now["eventsWritten"].as_array() {
            let events: Vec<_> = events.iter().filter_map(Value::as_str).collect();
            words.push(format!("events {}", events.join(", ")));
        }
        self.out.line(&format!("{channel}: {}", words.join(", ")));
        Ok(Exit::Done)
    }

    /// Of a worker, or of SyncBridge's own log
    pub fn clear_log(&self, worker: Option<&str>, channel: Option<&str>) -> Result<Exit> {
        let channel = channel.unwrap_or(CONSOLE);
        let (whose, path) = match worker {
            Some(worker) => {
                let w = self.find(worker)?;
                let name = sbcommon::workers::name_of(&w);
                (format!("{name}'s log"), path_of(&text(&w, "id")))
            }
            None => ("SyncBridge's own log".into(), OWN.into()),
        };
        if !self.confirm(&format!(
            "Remove every record of {whose}, channel {channel}, on {}?",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        let query = [("channel", channel.to_owned())];
        self.api
            .call(Does::Change, Method::DELETE, &path, &query, None)?;
        if self.out.json {
            self.out
                .json(&json!({ "channel": channel, "cleared": true }));
        } else {
            self.out
                .line(&format!("Cleared: {whose}, channel {channel}"));
        }
        Ok(Exit::Done)
    }
}

impl Session {
    pub fn clear_all_logs(&self) -> Result<Exit> {
        if !self.confirm(&format!(
            "Remove every log record on {}: SyncBridge's own, and each worker's in all its \
             channels?",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        self.api
            .call(Does::Change, Method::DELETE, "/logs/all", &[], None)?;
        if self.out.json {
            self.out.json(&json!({ "cleared": true }));
        }
        self.out.tell("Cleared: every log");
        Ok(Exit::Done)
    }
}

/// `on until 14:30`
fn turn_of(out: &Out, c: &Value) -> String {
    if c["enabled"] == true {
        return match out.time(&c["enabledUntil"]) {
            until if until.is_empty() => "on".into(),
            until => format!("on until {until}"),
        };
    }
    match text(&c["closed"], "reason").as_str() {
        "" => "off".into(),
        "flood" => "off: it wrote too much".into(),
        "full" => "off: the log was full".into(),
        other => format!("off: {other}"),
    }
}

/// What is told of it alone
fn changed(how: &ChannelHow, events: &Option<String>, max: &Option<String>) -> Result<Value> {
    let mut change = json!({});
    let mut put = |key: &str, said: &Option<String>, value: &dyn Fn(&str) -> Result<Value>| {
        if let Some(said) = said {
            change[key] = if said == DEFAULT {
                Value::Null
            } else {
                value(said)?
            };
        }
        Ok::<(), Failure>(())
    };
    put("level", &how.level, &|s| Ok(json!(s)))?;
    put("retentionDays", &how.keep, &|s| {
        let days = s.parse::<u32>().ok().filter(|d| *d > 0);
        days.map(Value::from)
            .ok_or_else(|| Failure::usage("--keep: a number of days, or default"))
    })?;
    put("events", events, &|s| {
        Ok(s.split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .collect())
    })?;
    put("errorStack", &how.error_stack, &|s| Ok(json!(s == "on")))?;
    put("maxSize", max, &|s| {
        bytes(s)
            .map(Value::from)
            .ok_or_else(|| Failure::usage("--max-size: 512m, 2g, bytes, or default"))
    })?;
    Ok(change)
}

fn is_none(change: &Value) -> bool {
    change.as_object().is_some_and(serde_json::Map::is_empty)
}

/// `2g`, `512MB`, `1.5 GB`
fn bytes(said: &str) -> Option<u64> {
    let said = said.trim().to_lowercase();
    let said = said.strip_suffix('b').unwrap_or(&said);
    let (number, unit) = match said.chars().last()? {
        'k' => (&said[..said.len() - 1], 1_u64 << 10),
        'm' => (&said[..said.len() - 1], 1 << 20),
        'g' => (&said[..said.len() - 1], 1 << 30),
        _ => (said, 1),
    };
    let number: f64 = number.trim().parse().ok()?;
    let bytes = (number * unit as f64).round();
    (number.is_finite() && (1.0..9e15).contains(&bytes)).then_some(bytes as u64)
}

/// A record of what was received or sent: its way, then its data
pub fn transmitted(out: &Out, r: &Value) -> Row {
    let way = text(r, "direction");
    let look = match way.as_str() {
        "in" => Look::Info,
        "out" => Look::Ok,
        _ => Look::Plain,
    };
    let data = data_of(r);
    let mut words: Vec<String> = ["event", "message", "details"]
        .iter()
        .map(|f| text(r, f))
        .filter(|t| !t.is_empty())
        .collect();
    if let Some(data) = &data {
        words.push(format!("({})", size(data.len() as f64)));
    }
    let row = Row::of(out.time(&r["timestamp"]), Look::Dim)
        .and(" ", Look::Plain)
        .and(format!("{:<5}", way.to_uppercase()), look)
        .lines(
            format!(" {}", words.join(" ").replace('\n', "\n    ")),
            Look::Plain,
        );
    match data {
        Some(data) if !data.is_empty() => row.lines(
            format!("\n    {}", shown(&data).replace('\n', "\n    ")),
            Look::Plain,
        ),
        _ => row,
    }
}

fn data_of(r: &Value) -> Option<Vec<u8>> {
    let data = match &r["data"] {
        Value::Null => return None,
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if r["dataEncoding"] == "base64"
        && let Some(bytes) = decoded(&data)
    {
        return Some(bytes);
    }
    Some(data.into_bytes())
}

/// A text as it is, its lines each on its own; bytes as numbers
fn shown(data: &[u8]) -> String {
    /* What frames a message on the line (MLLP) is no part of its text */
    let is_frame = |c: char| matches!(c, '\u{b}' | '\u{1c}');
    let plain = |c: char| !c.is_control() || matches!(c, '\r' | '\n' | '\t') || is_frame(c);
    match std::str::from_utf8(data) {
        Ok(said) if said.chars().all(plain) => {
            let said = said.replace("\r\n", "\n").replace('\r', "\n");
            let said: String = said.chars().filter(|c| !is_frame(*c)).collect();
            let said = said.trim_end();
            let mut cut: String = said.chars().take(MOST).collect();
            if cut.len() < said.len() {
                cut += "… (cut: --json tells all)";
            }
            cut
        }
        _ => {
            let begin: Vec<_> = data.iter().take(64).map(|b| format!("{b:02x}")).collect();
            let more = if data.len() > 64 {
                " … (cut: --json tells all)"
            } else {
                ""
            };
            begin.join(" ") + more
        }
    }
}

fn decoded(base64: &str) -> Option<Vec<u8>> {
    let mut bytes = vec![];
    let (mut held, mut bits) = (0_u32, 0);
    for c in base64.trim_end_matches('=').bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_was_transmitted() {
        let data = decoded("C01TSHx8DVBJRHx8DRwN").unwrap();
        assert_eq!(data, b"\x0bMSH||\rPID||\r\x1c\r");
        assert_eq!(shown(&data), "MSH||\nPID||");
        assert_eq!(shown(&[0, 255, 16]), "00 ff 10");
        assert_eq!(decoded("QQ==").unwrap(), b"A");
        assert_eq!(decoded("Q!"), None);
        assert!(shown(&[b'a'; MOST + 1]).contains("cut"));
        assert!(shown(b"\x1b[2J").starts_with("1b 5b"));
    }

    #[test]
    fn takes_sizes() {
        assert_eq!(bytes("2g"), Some(2 << 30));
        assert_eq!(bytes("1.5 MB"), Some(3 << 19));
        assert_eq!(bytes("700"), Some(700));
        for wrong in ["", "g", "-1g", "0", "2t", "nan"] {
            assert_eq!(bytes(wrong), None, "{wrong}");
        }
    }
}
