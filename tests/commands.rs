mod common;

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};

fn at(sub: &str) -> String {
    format!("/hosts/{HOST}{sub}")
}

/* ------------------------------- which host ------------------------------ */

fn two() -> Stand {
    Stand::new(|a| match a.line().as_str() {
        "GET /hosts" => Some(list(json!([
            host(HOST, "lab-1", "north"),
            host(OTHER, "Lab-1", "south")
        ]))),
        l if l.ends_with("/workers") => Some(list(json!([]))),
        _ => None,
    })
}

#[test]
fn takes_a_host_in_each_of_its_forms() {
    for said in [HOST, "north/lab-1", "acme/north/lab-1", "ACME/North/LAB-1"] {
        let s = two();
        s.run(&["--host", said, "workers"]).code(0);
        assert_eq!(s.asked()[1].path, at("/workers"), "{said}");
    }
    let s = two();
    let ran: Ran = s
        .with_token(&["workers"])
        .env("SYNCBRIDGE_HOST", "south/lab-1")
        .output()
        .unwrap()
        .into();
    ran.code(0);
    assert_eq!(s.asked()[1].path, format!("/hosts/{OTHER}/workers"));
}

#[test]
fn guesses_no_host() {
    let s = two();
    let same = s.run(&["--host", "lab-1", "workers"]).code(2);
    assert!(
        same.err.contains("acme/north/lab-1") && same.err.contains(OTHER),
        "{}",
        same.err
    );
    s.run(&["--host", "lab", "workers"]).code(1);
    s.run(&["workers"]).code(2);
    assert!(s.asked().iter().all(|a| a.path == "/hosts"));
}

#[test]
fn tells_the_only_host_it_took() {
    let s = Stand::new(|a| a.path.ends_with("/workers").then(|| list(json!([]))));
    let ran = s.run(&["workers"]).code(0);
    assert_eq!(ran.err, "Host: acme/north/lab-1\n");
    assert_eq!(s.run(&["workers", "--json"]).code(0).err, "");
}

#[test]
fn lists_a_workspace_s_hosts() {
    let s = two();
    let ran = s
        .run(&["hosts", "--workspace", "south", "--json"])
        .code(0)
        .json();
    assert_eq!(
        (ran.as_array().unwrap().len(), &ran[0]["id"]),
        (1, &json!(OTHER))
    );
}

/* --------------------------------- errors -------------------------------- */

#[test]
fn ends_with_the_code_of_what_went_wrong() {
    for (status, code, read, change) in [
        (401, "ACCESS_TOKEN_INVALID", 4, 4),
        (403, "ADDRESS_NOT_ALLOWED", 4, 4),
        (403, "NO_PERMISSION", 5, 5),
        (403, "WORKSPACE_SUSPENDED", 1, 1),
        (409, "HOST_NOT_CONNECTED", 3, 3),
        (409, "HOST_TOO_OLD", 1, 1),
        (504, "HOST_NOT_ANSWERING", 3, 6),
        (502, "HOST_ERROR", 1, 6),
        (500, "INTERNAL", 1, 6),
    ] {
        let s = Stand::new(move |a| (a.path != "/hosts").then(|| error(status, code, "Told why")));
        let ran = s.run(&["packages"]).code(read);
        assert!(ran.err.contains("Told why"));
        let ran = s
            .run(&["hosts", "maintenance", "--end", "--json"])
            .code(change);
        let told: Value = serde_json::from_str(&ran.err).unwrap();
        assert_eq!(
            (&told["error"]["code"], &told["error"]["status"]),
            (&json!(code), &json!(status))
        );
        assert_eq!(s.changes().len(), 1, "never sent again");
    }
}

#[test]
fn tells_a_change_with_no_answer_apart() {
    let s = Stand::new(|a| (a.path != "/hosts").then(cut));
    let ran = s.run(&["hosts", "maintenance", "--end"]).code(6);
    assert!(ran.err.contains("may have been made"), "{}", ran.err);
    assert_eq!(s.changes().len(), 1);
    /* Nothing listens there: nothing was sent */
    let ran: Ran = s
        .with_token(&["hosts"])
        .env("SYNCBRIDGE_API_URL", "http://127.0.0.1:1")
        .output()
        .unwrap()
        .into();
    ran.code(3);
}

#[test]
fn says_so_when_it_is_no_api_of_syncbridge() {
    for status in [200, 404, 502] {
        let s = Stand::new(move |_| Some(text(status, "<html>A gateway</html>")));
        let ran = s.run(&["hosts"]);
        assert!(
            ran.code != 0 && ran.err.contains("is the address right?"),
            "{}",
            ran.err
        );
        assert!(!ran.err.contains("<html>"));
    }
}

#[test]
fn waits_as_it_is_told_when_it_asks_too_much() {
    let n = AtomicUsize::new(0);
    let s = Stand::new(move |a| {
        (a.path != "/hosts").then(|| {
            if n.fetch_add(1, SeqCst) == 0 {
                Reply {
                    headers: vec![("Retry-After".into(), "20".into())],
                    ..error(429, "TOO_MANY_REQUESTS", "Too many")
                }
            } else {
                done()
            }
        })
    });
    let from = Instant::now();
    let ran = s.run(&["hosts", "maintenance", "--end"]).code(0);
    assert!(from.elapsed() >= Duration::from_secs(1) && ran.err.contains("waiting 20 s"));
    assert_eq!(s.changes().len(), 2);
}

/* ------------------------- start, stop, restart -------------------------- */

/// A worker whose state goes on at each question: `status@startTime`, the
/// last one kept. The first is what the list told before
fn passing(states: &'static [&'static str]) -> Stand {
    let n = AtomicUsize::new(0);
    Stand::new(move |a| {
        let now = |i: usize| {
            let (status, start) = states[i.min(states.len() - 1)]
                .split_once('@')
                .unwrap_or((states[i.min(states.len() - 1)], ""));
            let (status, message) = status.split_once(':').unwrap_or((status, ""));
            let mut w = worker("w1", "hl7", status);
            if !start.is_empty() {
                w["startTime"] = json!(format!("2026-12-27T10:00:0{start}Z"));
            }
            if !message.is_empty() {
                w["statusMessage"] = json!(message);
            }
            w
        };
        match a.line() {
            l if l == format!("GET {}", at("/workers")) => Some(list(json!([now(0)]))),
            l if l.contains("/workers/w1") => {
                if states[n.load(SeqCst).min(states.len() - 2) + 1] == "away" {
                    n.fetch_add(1, SeqCst);
                    return Some(error(504, "HOST_NOT_ANSWERING", "The host did not answer"));
                }
                Some(ok(now(n.fetch_add(1, SeqCst) + 1)))
            }
            _ => None,
        }
    })
}

#[test]
fn waits_for_a_start() {
    let s = passing(&["stopped", "stopped", "starting", "starting", "started@1"]);
    let ran = s.run(&["workers", "start", "HL7"]).code(0);
    assert_eq!(ran.out, "hl7: started\n");
    assert_eq!(s.changes(), [format!("POST {}", at("/workers/w1/start"))]);
}

#[test]
fn tells_a_start_that_failed() {
    let s = passing(&["stopped", "starting", "stopped:Port 2575 is in use"]);
    let ran = s.run(&["workers", "start", "w1"]).code(1);
    assert!(
        ran.err.contains("stopped: Port 2575 is in use"),
        "{}",
        ran.err
    );
    /* Never on its way: told after a while */
    let s = passing(&["invalid", "invalid:A setting is missing"]);
    let ran = s.run(&["workers", "start", "w1"]).code(1);
    assert!(ran.err.contains("A setting is missing"), "{}", ran.err);
}

#[test]
fn waits_for_an_unhealthy_one_and_tells_why_in_the_end() {
    let s = passing(&["stopped", "starting", "unhealthy:Connecting", "started@1"]);
    s.run(&["workers", "start", "w1"]).code(0);
    let s = passing(&["stopped", "starting", "unhealthy:Waiting for permission"]);
    let ran = s.run(&["workers", "start", "w1"]).code(1);
    assert!(
        ran.err
            .contains("not started in 60 s, it is unhealthy: Waiting for permission"),
        "{}",
        ran.err
    );
    let s = passing(&["unhealthy:Link lost@1", "unhealthy:Link lost@1"]);
    let ran = s.run(&["workers", "start", "w1"]).code(1);
    assert!(ran.err.contains("running already"), "{}", ran.err);
}

#[test]
fn takes_no_old_run_for_a_restart() {
    let s = passing(&[
        "started@1",
        "started@1",
        "stopping@1",
        "stopping@1",
        "stopped",
        "stopped",
        "starting@5",
        "started@5",
    ]);
    assert_eq!(
        s.run(&["workers", "restart", "w1"]).code(0).out,
        "hl7: restarted\n"
    );
    /* The state seen before and after it alone: its start time tells */
    let s = passing(&["started@1", "started@1", "started@1", "started@5"]);
    let ran = s
        .run(&["workers", "restart", "w1", "--json"])
        .code(0)
        .json();
    assert_eq!(ran[0]["startTime"], "2026-12-27T10:00:05Z");
}

/// Stopping takes longer than the time a stopped one is given
#[test]
fn waits_for_a_long_stop_before_a_start() {
    let mut states = vec!["started@1"];
    states.extend(["stopping@1"; 9]);
    states.extend(["stopped", "stopped", "starting@5", "started@5"]);
    let s = passing(states.leak());
    s.run(&["workers", "restart", "w1"]).code(0);
}

#[test]
fn stops_and_goes_on_when_it_is_not_answered_once() {
    let s = passing(&["started@1", "stopping@1", "away", "away", "stopped"]);
    s.run(&["workers", "stop", "w1"]).code(0);
    let s = passing(&["started@1", "stopping@1", "away"]);
    let ran = s.run(&["workers", "stop", "w1"]).code(6);
    assert!(ran.err.contains("how it ended is not known"), "{}", ran.err);
    let s = passing(&["needs-config", "needs-config"]);
    s.run(&["workers", "stop", "w1"]).code(0);
}

#[test]
fn does_not_wait_if_told_so() {
    let s = passing(&["stopped", "starting", "stopped"]);
    assert_eq!(
        s.run(&["workers", "start", "w1", "--no-wait"]).code(0).out,
        "hl7: starting\n"
    );
    assert_eq!(s.asked().len(), 3);
}

fn many() -> Stand {
    let polls = AtomicUsize::new(0);
    Stand::new(move |a| {
        let all = |run: &str| {
            json!([
                worker("a", "one", run),
                worker("b", "two", run),
                worker("c", "same", "stopped"),
                worker("d", "Same", "needs-config"),
            ])
        };
        if a.method == "GET" && a.path == at("/workers") {
            let n = polls.fetch_add(1, SeqCst);
            return Some(list(all(if n < 3 { "started" } else { "stopped" })));
        }
        let id = a
            .path
            .strip_prefix(&at("/workers/"))?
            .split('/')
            .next()?
            .to_owned();
        if id == "b" && a.path.ends_with("/restart") {
            return Some(error(422, "WORKER_CONFIG_INCOMPLETE", "Not restarted"));
        }
        Some(ok(worker(&id, &id, "stopping")))
    })
}

#[test]
fn stops_all_that_run_and_asks_for_all_at_once() {
    let s = many();
    let ran = s.run(&["workers", "stop", "--all"]).code(2);
    assert!(
        ran.err.contains("Stop 2 workers on acme/north/lab-1?"),
        "{}",
        ran.err
    );
    assert!(s.changes().is_empty());
    let ran = s.run(&["workers", "stop", "--all", "--yes"]).code(0);
    assert_eq!(ran.out, "one: stopped\ntwo: stopped\n");
    assert_eq!(
        s.changes(),
        [
            format!("POST {}", at("/workers/a/stop")),
            format!("POST {}", at("/workers/b/stop"))
        ]
    );
    assert!(
        s.asked()
            .iter()
            .filter(|a| a.method == "GET")
            .all(|a| a.path == "/hosts" || a.path == at("/workers"))
    );
}

#[test]
fn touches_none_if_one_is_not_found() {
    let s = many();
    s.run(&["workers", "stop", "one", "three"]).code(1);
    let same = s.run(&["workers", "stop", "one", "SAME"]).code(2);
    assert!(
        same.err.contains("\n  c  ") && same.err.contains("\n  d  "),
        "{}",
        same.err
    );
    s.run(&["workers", "stop"]).code(2);
    s.run(&["workers", "stop", "one", "--all"]).code(2);
    assert!(s.changes().is_empty());
}

#[test]
fn goes_on_with_the_others_when_one_is_refused() {
    let s = many();
    let ran = s
        .run(&["workers", "restart", "b", "a", "--no-wait"])
        .code(1);
    assert!(ran.err.contains("two: Not restarted") && ran.out.contains("one: restarting"));
}

#[test]
fn ends_a_change_though_no_one_reads_on() {
    let s = many();
    let mut child = s
        .with_token(&["workers", "restart", "a", "b", "c", "--no-wait"])
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let ran: Ran = child.wait_with_output().unwrap().into();
    ran.code(1);
    assert_eq!(s.changes().len(), 3);
}

/* ------------------------------ configuration ---------------------------- */

const PROFILE: &str = r#"{"revision":"r1.4","profile":{"displayName":"hl7","appUri":"@acme/hl7:Router","values":{"zeta":12345678901234567890123,"ratio":1.10,"password":"sealed:x","ı":"ş","alpha":null}}}"#;

fn profiles() -> Stand {
    Stand::new(|a| {
        let own = at("/workers/w1");
        match a.line() {
            l if l == format!("GET {}", at("/workers")) => {
                Some(list(json!([worker("w1", "hl7", "started")])))
            }
            l if l == format!("GET {own}/profile") => Some(text(200, PROFILE)),
            l if l == format!("PUT {own}/profile") => {
                Some(if a.param("revision") == Some("r1.4") {
                    text(200, PROFILE)
                } else {
                    error(
                        409,
                        "PROFILE_CHANGED",
                        "The configuration was changed since.",
                    )
                })
            }
            l if l == format!("GET {own}") => {
                let mut w = worker("w1", "hl7", "started");
                w["restartPending"] = json!(true);
                Some(ok(w))
            }
            l if l == format!("DELETE {own}") => Some(done()),
            l if l == format!("POST {}", at("/workers")) => {
                let mut w = worker("w9", "copy", "needs-config");
                w["issues"] = json!([{ "message": "It is required", "location": "values/host" }]);
                Some(Reply {
                    status: 201,
                    ..ok(w)
                })
            }
            _ => None,
        }
    })
}

#[test]
fn gives_a_configuration_back_as_it_came() {
    let s = profiles();
    let read = s.run(&["workers", "profile", "hl7"]).code(0);
    let file = s.file("p.json", &format!("\u{feff}{}", read.out));
    let ran = s
        .run(&["workers", "profile", "hl7", "--set", &file])
        .code(0);
    assert!(
        ran.out.contains("Part of it waits for a restart"),
        "{}",
        ran.out
    );
    let put = s.asked().into_iter().find(|a| a.method == "PUT").unwrap();
    let sent = PROFILE
        .strip_prefix(r#"{"revision":"r1.4","profile":"#)
        .unwrap()
        .strip_suffix('}')
        .unwrap();
    assert_eq!(put.raw, sent);
}

#[test]
fn puts_no_configuration_over_a_newer_one() {
    let s = profiles();
    let old = s.file("old.json", &PROFILE.replace("r1.4", "r1.3"));
    let ran = s.run(&["workers", "profile", "hl7", "--set", &old]).code(1);
    assert!(ran.err.contains("read it again"), "{}", ran.err);
    let bare = s.file("bare.json", r#"{"appUri":"@acme/hl7:Router"}"#);
    assert!(
        s.run(&["workers", "profile", "hl7", "--set", &bare])
            .code(2)
            .err
            .contains("no revision")
    );
    let broken = s.file("broken.json", r#"{"appUri":"#);
    s.run(&["workers", "profile", "hl7", "--set", &broken])
        .code(1);
    s.run(&["workers", "profile", "hl7", "--set", "none.json"])
        .code(1);
    assert_eq!(s.changes().len(), 1);
}

#[test]
fn creates_a_worker_from_either_form() {
    for text in [PROFILE, r#"{"appUri":"@acme/hl7:Router","values":{}}"#] {
        let s = profiles();
        let ran = s
            .run(&["workers", "create", "--profile", &s.file("p.json", text)])
            .code(0);
        assert!(ran.out.starts_with("Created w9 on acme/north/lab-1"));
        assert!(
            ran.err.contains("It is required (/values/host)"),
            "{}",
            ran.err
        );
        let sent = s
            .asked()
            .into_iter()
            .find(|a| a.method == "POST")
            .unwrap()
            .body;
        assert!(sent["appUri"].is_string() && sent.get("revision").is_none());
    }
}

#[test]
fn tells_why_a_configuration_is_not_told() {
    let s = Stand::new(|a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "invalid")]))),
        p if p.ends_with("/profile") => Some(ok(
            json!({ "issues": [{ "message": "A package is missing" }], "revision": "r1.0" }),
        )),
        _ => None,
    });
    let ran = s.run(&["workers", "profile", "hl7"]).code(1);
    assert!(ran.out.is_empty() && ran.err.contains("A package is missing"));
}

#[test]
fn deletes_only_when_it_is_meant() {
    let s = profiles();
    let ran = s.run(&["workers", "delete", "hl7"]).code(2);
    assert!(
        ran.err.contains("Delete hl7 (w1) on acme/north/lab-1"),
        "{}",
        ran.err
    );
    assert!(s.changes().is_empty());
    s.run(&["workers", "delete", "hl7", "-y"]).code(0);
    assert_eq!(s.changes(), [format!("DELETE {}", at("/workers/w1"))]);
}

/* ---------------------------------- logs --------------------------------- */

fn record(n: usize, second: usize) -> Value {
    json!({ "id": format!("r{n}"), "timestamp": format!("2026-12-27T10:00:{second:02}.000Z"), "level": "info", "message": format!("message {n}") })
}

/// A log that grows; answered as the API does: from `start`, in `order`, to `limit`
fn log_of(a: &Asked, records: &[Value]) -> Reply {
    let start = a.param("start").unwrap_or("");
    let mut found: Vec<_> = records
        .iter()
        .filter(|r| r["timestamp"].as_str().unwrap() >= start)
        .cloned()
        .collect();
    if a.param("order") == Some("desc") {
        found.reverse();
    }
    found.truncate(a.param("limit").unwrap().parse().unwrap());
    list(json!(found))
}

#[test]
fn shows_the_last_records_oldest_first() {
    let s = Stand::new(|a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("a/b", "hl7", "started")]))),
        p if p == at("/workers/a%2Fb/logs") => {
            let all: Vec<_> = (0..9).map(|n| record(n, n)).collect();
            Some(log_of(a, &all))
        }
        _ => None,
    });
    let ran = s
        .run(&[
            "logs",
            "hl7",
            "--lines",
            "2",
            "--level",
            "warn",
            "--search",
            "a & b",
            "--since",
            "2026-12-27T10:00:00Z",
        ])
        .code(0);
    assert_eq!(
        ran.out,
        "2026-12-27 10:00:07 INFO  message 7\n2026-12-27 10:00:08 INFO  message 8\n"
    );
    let asked = s.asked().pop().unwrap();
    assert_eq!(
        (asked.param("level"), asked.param("search")),
        (Some("warn"), Some("a & b"))
    );
    /* A span back from now, as the API's reference writes a time */
    s.run(&["logs", "hl7", "--since", "10m"]).code(0);
    let asked = s.asked().pop().unwrap();
    let start = asked.param("start").unwrap();
    assert!(start.len() == 24 && start.ends_with('Z'), "{start}");
    s.run(&["logs", "hl7", "--since", "yesterday"]).code(2);
    s.run(&["logs", "hl7", "--lines", "1001"]).code(2);
}

#[test]
fn keeps_what_a_record_says_from_the_terminal() {
    let s = Stand::new(|a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        _ if a.path == "/hosts" => None,
        _ => Some(list(
            json!([{ "timestamp": "2026-12-27T10:00:00Z", "level": "error", "message": "a\u{1b}[2Jb\n2026-12-27 10:00:01 INFO  not one", "component": "c" }]),
        )),
    });
    let ran = s.run(&["logs", "hl7"]).code(0);
    assert_eq!(
        ran.out,
        "2026-12-27 10:00:00 ERROR [c] ab\n    2026-12-27 10:00:01 INFO  not one\n"
    );
}

#[test]
fn follows_a_log_and_misses_and_repeats_none() {
    let asks = AtomicUsize::new(0);
    /* Empty at first, then a page and more of one moment, then a link lost */
    let s = Stand::new(move |a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => {
            let n = asks.fetch_add(1, SeqCst);
            if n == 6 {
                return Some(error(504, "HOST_NOT_ANSWERING", "The host did not answer"));
            }
            let have = [0, 2, 1500, 1500, 1500, 1500][n.min(5)] + if n > 6 { 700 } else { 0 };
            let all: Vec<_> = (0..have).map(|i| record(i, i / 400)).collect();
            Some(log_of(a, &all))
        }
        _ => None,
    });
    let mut child = s
        .with_token(&["logs", "hl7", "--follow", "--json"])
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .take(2200);
    let ids: Vec<String> = lines
        .map(|l| {
            serde_json::from_str::<Value>(&l.unwrap()).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    child.kill().unwrap();
    child.wait().unwrap();
    let expected: Vec<String> = (0..2200).map(|n| format!("r{n}")).collect();
    assert_eq!(ids, expected);
}

/// It waits between its questions, however much is logged
#[test]
fn asks_a_busy_log_no_more_often() {
    let (tell, told) = std::sync::mpsc::channel();
    let asks = AtomicUsize::new(0);
    let s = Stand::new(move |a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => {
            let _ = tell.send(Instant::now());
            let have = asks.fetch_add(1, SeqCst) + 1;
            Some(log_of(
                a,
                &(0..have).map(|n| record(n, n)).collect::<Vec<_>>(),
            ))
        }
        _ => None,
    });
    let mut child = s
        .with_token(&["logs", "hl7", "--follow"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let asked: Vec<_> = (0..6)
        .map_while(|_| told.recv_timeout(Duration::from_secs(10)).ok())
        .collect();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(asked.len(), 6);
    /* 2 s, 20 times faster here. A slow machine makes it longer, never shorter */
    for pair in asked.windows(2) {
        let waited = pair[1] - pair[0];
        assert!(waited >= Duration::from_millis(100), "{waited:?}");
    }
}

/// The first ones to come may be more than --lines
#[test]
fn misses_none_of_the_first_records_of_an_empty_log() {
    let asks = AtomicUsize::new(0);
    let s = Stand::new(move |a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => {
            let have = if asks.fetch_add(1, SeqCst) == 0 {
                0
            } else {
                30
            };
            Some(log_of(
                a,
                &(0..have).map(|n| record(n, n)).collect::<Vec<_>>(),
            ))
        }
        _ => None,
    });
    let args = ["logs", "hl7", "--follow", "--lines", "5"];
    let mut child = s.with_token(&args).spawn().unwrap();
    let first = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(first.ends_with("message 0"), "{first}");
}

/// More of one moment than a request brings: what comes later is still read
#[test]
fn goes_past_a_moment_with_too_many_records() {
    let asks = AtomicUsize::new(0);
    let s = Stand::new(move |a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => {
            let have = if asks.fetch_add(1, SeqCst) == 0 {
                1
            } else {
                1300
            };
            let all: Vec<_> = (0..have)
                .map(|i| record(i, if i < 1200 { 1 } else { 2 }))
                .collect();
            Some(log_of(a, &all))
        }
        _ => None,
    });
    let mut child = s
        .with_token(&["logs", "hl7", "--follow", "--json"])
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let found = BufReader::new(out)
            .lines()
            .any(|l| l.is_ok_and(|l| l.contains("message 1299")));
        let _ = tell.send(found);
    });
    let found = told.recv_timeout(Duration::from_secs(10));
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(found, Ok(true));
}

#[test]
fn stops_following_what_it_may_not_read() {
    let asks = AtomicUsize::new(0);
    let s = Stand::new(move |a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => Some(if asks.fetch_add(1, SeqCst) == 0 {
            list(json!([record(1, 1)]))
        } else {
            error(401, "ACCESS_TOKEN_INVALID", "The token has ended")
        }),
        _ => None,
    });
    s.run(&["logs", "hl7", "-f"]).code(4);
}

#[test]
fn ends_quietly_when_no_one_reads_on() {
    let s = Stand::new(|a| match a.path.as_str() {
        p if p == at("/workers") => Some(list(json!([worker("w1", "hl7", "started")]))),
        p if p.ends_with("/logs") => Some(list(json!(
            (0..1000).map(|i| record(i, 1)).collect::<Vec<_>>()
        ))),
        _ => None,
    });
    let mut child = s
        .with_token(&["logs", "hl7", "--lines", "1000"])
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let ran: Ran = child.wait_with_output().unwrap().into();
    assert_eq!(
        (ran.code, ran.err.contains("panic")),
        (0, false),
        "{}",
        ran.err
    );
}

/* -------------------------------- packages ------------------------------- */

fn installs(states: &'static [&'static str]) -> Stand {
    let n = AtomicUsize::new(0);
    Stand::new(move |a| {
        let job = |state: &str| {
            let mut j = json!({ "id": "i1", "name": "@acme/hl7", "state": state, "items": [{ "name": "@acme/hl7", "version": "2.1.0", "state": state }] });
            if state == "failed" {
                j["error"] = json!("No access to @acme/core");
                j["code"] = json!("NO_ACCESS");
            }
            j
        };
        match a.line() {
            l if l == format!("POST {}", at("/packages")) => Some(Reply {
                status: 202,
                ..ok(job("planning"))
            }),
            l if l == format!("GET {}", at("/installs/i1")) => {
                let state = states[n.fetch_add(1, SeqCst).min(states.len() - 1)];
                Some(match state {
                    "away" => error(504, "HOST_NOT_ANSWERING", "The host did not answer"),
                    "gone" => error(404, "INSTALL_NOT_FOUND", "The host has no install i1"),
                    state => ok(job(state)),
                })
            }
            l if l == format!("POST {}", at("/packages/plan")) => Some(list(
                json!([{ "name": "@acme/hl7", "version": "2.1.0", "size": 2621440 }]),
            )),
            l if l == format!("POST {}", at("/packages/remove")) => Some(done()),
            _ => None,
        }
    })
}

#[test]
fn installs_a_package_and_follows_it() {
    let s = installs(&["installing", "away", "installed"]);
    let ran = s.run(&["packages", "install", "@acme/hl7@^2"]).code(0);
    assert!(ran.out.starts_with(
        "@acme/hl7@2.1.0: planning\n@acme/hl7@2.1.0: installing\n@acme/hl7@2.1.0: installed\n"
    ));
    let sent = s
        .asked()
        .into_iter()
        .find(|a| a.method == "POST")
        .unwrap()
        .body;
    assert_eq!(sent, json!({ "name": "@acme/hl7", "range": "^2" }));

    let failed = installs(&["failed"])
        .run(&["packages", "install", "@acme/hl7"])
        .code(1);
    assert!(failed.err.contains("No access to @acme/core"));
    /* SyncBridge restarted on the host: it knows the install no longer */
    installs(&["gone"])
        .run(&["packages", "install", "@acme/hl7"])
        .code(6);
}

#[test]
fn plans_an_install_and_removes_a_package() {
    let s = installs(&["installed"]);
    let ran = s
        .run(&["packages", "install", "@acme/hl7", "--plan"])
        .code(0);
    assert!(ran.out.contains("2.5 MB"));
    assert_eq!(s.changes(), [format!("POST {}", at("/packages/plan"))]);
    s.run(&["packages", "remove", "@acme/hl7"]).code(2);
    s.run(&["packages", "remove", "@acme/hl7@2.1.0", "-y"])
        .code(2);
    s.run(&[
        "packages",
        "remove",
        "@acme/hl7",
        "--version",
        "2.0.0",
        "--version",
        "2.1.0",
        "-y",
    ])
    .code(0);
    assert_eq!(
        s.asked().pop().unwrap().body,
        json!({ "name": "@acme/hl7", "versions": ["2.0.0", "2.1.0"] })
    );
}

/* ----------------------------- hosts, alerts ----------------------------- */

#[test]
fn puts_a_host_under_maintenance() {
    let s = Stand::new(|a| a.path.ends_with("/maintenance").then(done));
    s.run(&["hosts", "maintenance", "--for", "2h", "--note", "New disk"])
        .code(0);
    let body = s.asked().pop().unwrap().body;
    assert_eq!(body["note"], "New disk");
    let until = body["until"].as_str().unwrap();
    assert!(until.len() == 20 && until.ends_with('Z'), "{until}");
    for wrong in [
        &["hosts", "maintenance"][..],
        &["hosts", "maintenance", "--for", "soon"],
        &["hosts", "maintenance", "--for", "1h", "--end"],
    ] {
        s.run(wrong).code(2);
    }
}

#[test]
fn lists_alerts_and_marks_one_seen() {
    let s = Stand::new(|a| match a.method.as_str() {
        _ if a.path == "/hosts" => None,
        "POST" => Some(done()),
        _ => Some(list(
            json!([{ "id": OTHER, "kind": "worker.problem", "subject": "hl7 çıkış", "status": "unhealthy", "openedAt": "2026-12-27T10:00:00Z" }]),
        )),
    });
    let ran = s.run(&["alerts", "--open"]).code(0);
    assert!(
        ran.out
            .contains("worker.problem  hl7 çıkış  unhealthy  open"),
        "{}",
        ran.out
    );
    assert_eq!(s.asked()[1].param("state"), Some("open"));
    s.run(&["alerts", "seen", OTHER]).code(0);
    assert_eq!(
        s.changes(),
        [format!("POST {}", at(&format!("/alerts/{OTHER}/seen")))]
    );
}

/* ------------------------------- the API's own ---------------------------- */

/// What the program sends, held to the API's reference: a JSON of its
/// operations, told by SBGATE_API_REFERENCE. Left out where there is none
#[test]
fn requests_are_the_api_s() {
    let Ok(file) = std::env::var("SBGATE_API_REFERENCE") else {
        eprintln!("SBGATE_API_REFERENCE is not set: not compared");
        return;
    };
    let reference: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let mut asked = vec![];
    let s = installs(&["installed"]);
    s.run(&["packages", "install", "@acme/hl7@^2"]).code(0);
    s.run(&["packages", "install", "@acme/hl7", "--plan"])
        .code(0);
    s.run(&[
        "packages",
        "remove",
        "@acme/hl7",
        "--version",
        "1.0.0",
        "-y",
    ])
    .code(0);
    asked.extend(s.asked());
    let s = profiles();
    let file = s.file("p.json", PROFILE);
    s.run(&["workers", "profile", "hl7"]).code(0);
    s.run(&["workers", "profile", "hl7", "--set", &file])
        .code(0);
    s.run(&["workers", "create", "--profile", &file]).code(0);
    s.run(&["workers", "delete", "hl7", "-y"]).code(0);
    asked.extend(s.asked());
    let s = Stand::new(|a| {
        Some(match a.line().as_str() {
            "GET /hosts" => return None,
            "GET /token" => ok(json!({ "username": "sam" })),
            l if l.ends_with("/workers") => list(json!([worker("w1", "hl7", "started")])),
            l if l.starts_with("GET")
                && (l.ends_with("/logs") || l.ends_with("/packages") || l.ends_with("/alerts")) =>
            {
                list(json!([]))
            }
            l if l.starts_with("GET") => ok(host(HOST, "lab-1", "north")),
            l if l.contains("/workers/") => ok(worker("w1", "hl7", "stopped")),
            _ => done(),
        })
    });
    for args in [
        &["token", "show"][..],
        &["hosts", "show"],
        &["hosts", "maintenance", "--for", "1h", "--note", "x"],
        &["hosts", "maintenance", "--end"],
        &["alerts", "--open"],
        &["alerts", "seen", OTHER],
        &["workers", "show", "w1"],
        &["workers", "start", "w1", "--no-wait"],
        &["workers", "stop", "w1", "--no-wait"],
        &["workers", "restart", "w1", "--no-wait"],
        &[
            "logs", "w1", "--level", "warn", "--since", "1h", "--search", "x",
        ],
        &["packages"],
    ] {
        s.run(args).code(0);
    }
    asked.extend(s.asked());

    let operations = reference["operations"].as_object().unwrap();
    let mut used = std::collections::BTreeSet::new();
    for a in &asked {
        let segments: Vec<_> = a.path.split('/').collect();
        let (name, operation) = operations
            .iter()
            .find(|(name, _)| {
                let (method, path) = name.split_once(' ').unwrap();
                let own: Vec<_> = path.split('/').collect();
                method == a.method
                    && own.len() == segments.len()
                    && own
                        .iter()
                        .zip(&segments)
                        .all(|(o, s)| o == s || o.starts_with('{'))
            })
            .unwrap_or_else(|| panic!("no operation {}", a.line()));
        used.insert(name.clone());
        let names = |list: &Value| -> Vec<(String, bool)> {
            list.as_array()
                .into_iter()
                .flatten()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_owned(),
                        f["required"] == true,
                    )
                })
                .collect()
        };
        let query = names(&operation["query"]);
        for (n, _) in &a.query {
            assert!(query.iter().any(|(q, _)| q == n), "{name}: no query {n}");
        }
        assert!(
            query
                .iter()
                .all(|(q, needed)| !needed || a.param(q).is_some()),
            "{name}: {query:?}"
        );
        match operation["body"].as_str() {
            None => assert!(a.raw.is_empty(), "{name} takes no body"),
            Some("object") => assert!(a.body.is_object()),
            Some(kind) => {
                let fields = names(&reference["types"][kind]["fields"]);
                let sent = a.body.as_object().unwrap();
                assert!(
                    sent.keys().all(|k| fields.iter().any(|(f, _)| f == k)),
                    "{name}: {sent:?}"
                );
                assert!(
                    fields
                        .iter()
                        .all(|(f, needed)| !needed || sent.contains_key(f)),
                    "{name}: {sent:?}"
                );
            }
        }
    }
    assert_eq!(used.len(), 22, "{used:#?}");
}
