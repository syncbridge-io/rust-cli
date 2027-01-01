mod common;

use std::io::{BufRead, BufReader};
use std::sync::Arc;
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
        s.run(&["--host", said, "workers", "list"]).code(0);
        assert_eq!(s.asked()[1].path, at("/workers"), "{said}");
    }
    let s = two();
    let ran: Ran = s
        .with_token(&["workers", "list"])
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
    let same = s.run(&["--host", "lab-1", "workers", "list"]).code(2);
    assert!(
        same.err.contains("acme/north/lab-1") && same.err.contains(OTHER),
        "{}",
        same.err
    );
    s.run(&["--host", "lab", "workers", "list"]).code(1);
    s.run(&["workers", "list"]).code(2);
    assert!(s.asked().iter().all(|a| a.path == "/hosts"));
}

#[test]
fn lists_the_workers_with_what_is_wrong() {
    let s = Stand::new(|a| {
        let all = json!([
            { "id": "3f9a01bc22de", "displayName": "hl7-router", "status": "started",
              "version": "1.4.0", "updateAvailable": true, "startTime": "2026-12-01T10:00:00Z" },
            { "id": "9b08aae2b2f6", "displayName": "lab", "status": "invalid",
              "statusMessage": "port: is required" }]);
        a.path.ends_with("/workers").then(|| list(all))
    });
    let ran = s.run(&["workers", "list"]).code(0);
    let rows: Vec<String> = ran
        .out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(rows[0], "ID STATE NAME UP VERSION NOW");
    assert!(rows[1].starts_with("3f9a01bc22de started hl7-router "));
    assert!(rows[1].ends_with(" 1.4.0 ↑"));
    assert_eq!(rows[2], "9b08aae2b2f6 invalid lab port: is required");
}

#[test]
fn tells_the_only_host_it_took() {
    let s = Stand::new(|a| a.path.ends_with("/workers").then(|| list(json!([]))));
    let ran = s.run(&["workers", "list"]).code(0);
    assert_eq!(ran.err, "Host: acme/north/lab-1\n");
    assert_eq!(s.run(&["workers", "list", "--json"]).code(0).err, "");
}

#[test]
fn lists_a_workspace_s_hosts() {
    let s = two();
    let ran = s
        .run(&["host", "list", "--workspace", "south", "--json"])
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
        (403, "ForbiddenError", 5, 5),
        (403, "WORKSPACE_SUSPENDED", 1, 1),
        (403, "ORGANIZATION_SUSPENDED", 1, 1),
        (409, "HOST_NOT_CONNECTED", 3, 3),
        (409, "HOST_TOO_OLD", 1, 1),
        (504, "HOST_NOT_ANSWERING", 3, 6),
        (502, "HOST_ERROR", 1, 6),
        (500, "INTERNAL", 1, 6),
    ] {
        let s = Stand::new(move |a| (a.path != "/hosts").then(|| error(status, code, "Told why")));
        let ran = s.run(&["package", "list"]).code(read);
        assert!(ran.err.contains("Told why"));
        let ran = s.run(&["maintenance", "end", "--json"]).code(change);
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
    let ran = s.run(&["maintenance", "end"]).code(6);
    assert!(ran.err.contains("may have been made"), "{}", ran.err);
    assert_eq!(s.changes().len(), 1);
    /* Nothing listens there: nothing was sent */
    let ran: Ran = s
        .with_token(&["host", "list"])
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
        let ran = s.run(&["host", "list"]);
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
    let ran = s.run(&["maintenance", "end"]).code(0);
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
    let ran = s.run(&["worker", "start", "HL7"]).code(0);
    assert_eq!(ran.out, "hl7: started\n");
    assert_eq!(s.changes(), [format!("POST {}", at("/workers/w1/start"))]);
}

#[test]
fn tells_a_start_that_failed() {
    let s = passing(&["stopped", "starting", "stopped:Port 2575 is in use"]);
    let ran = s.run(&["worker", "start", "w1"]).code(1);
    assert!(
        ran.err.contains("stopped: Port 2575 is in use"),
        "{}",
        ran.err
    );
    /* Never on its way: told after a while */
    let s = passing(&["invalid", "invalid:A setting is missing"]);
    let ran = s.run(&["worker", "start", "w1"]).code(1);
    assert!(ran.err.contains("A setting is missing"), "{}", ran.err);
}

#[test]
fn waits_for_an_unhealthy_one_and_tells_why_in_the_end() {
    let s = passing(&["stopped", "starting", "unhealthy:Connecting", "started@1"]);
    s.run(&["worker", "start", "w1"]).code(0);
    let s = passing(&["stopped", "starting", "unhealthy:Waiting for permission"]);
    let ran = s.run(&["worker", "start", "w1"]).code(1);
    assert!(
        ran.err
            .contains("not started in 60 s, it is unhealthy: Waiting for permission"),
        "{}",
        ran.err
    );
    let s = passing(&["unhealthy:Link lost@1", "unhealthy:Link lost@1"]);
    let ran = s.run(&["worker", "start", "w1"]).code(1);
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
        s.run(&["worker", "restart", "w1"]).code(0).out,
        "hl7: restarted\n"
    );
    /* The state seen before and after it alone: its start time tells */
    let s = passing(&["started@1", "started@1", "started@1", "started@5"]);
    let ran = s.run(&["worker", "restart", "w1", "--json"]).code(0).json();
    assert_eq!(ran[0]["startTime"], "2026-12-27T10:00:05Z");
}

/// Stopping takes longer than the time a stopped one is given
#[test]
fn waits_for_a_long_stop_before_a_start() {
    let mut states = vec!["started@1"];
    states.extend(["stopping@1"; 9]);
    states.extend(["stopped", "stopped", "starting@5", "started@5"]);
    let s = passing(states.leak());
    s.run(&["worker", "restart", "w1"]).code(0);
}

#[test]
fn stops_and_goes_on_when_it_is_not_answered_once() {
    let s = passing(&["started@1", "stopping@1", "away", "away", "stopped"]);
    s.run(&["worker", "stop", "w1"]).code(0);
    let s = passing(&["started@1", "stopping@1", "away"]);
    let ran = s.run(&["worker", "stop", "w1"]).code(6);
    assert!(ran.err.contains("how it ended is not known"), "{}", ran.err);
    let s = passing(&["needs-config", "needs-config"]);
    s.run(&["worker", "stop", "w1"]).code(0);
}

#[test]
fn does_not_wait_if_told_so() {
    let s = passing(&["stopped", "starting", "stopped"]);
    assert_eq!(
        s.run(&["worker", "start", "w1", "--no-wait"]).code(0).out,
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
fn stops_a_group_and_no_other() {
    let s = Stand::new(|a| {
        let of = |id: &str, group: &str| {
            let mut w = worker(id, id, "started");
            w["group"] = json!(group);
            w
        };
        if a.path == at("/workers") {
            return Some(list(json!([
                of("a", "Lab"),
                of("b", "Lab north"),
                of("c", "Lab"),
                of("d", ""),
                of("e", "X"),
                of("f", "x"),
            ])));
        }
        (a.method == "POST").then(|| ok(worker("a", "a", "stopping")))
    });
    let ran = s.run(&["workers", "stop", "--group", "lab"]).code(2);
    assert!(
        ran.err
            .contains("Stop 2 workers of Lab on acme/north/lab-1?"),
        "{}",
        ran.err
    );
    let ran = s
        .run(&["workers", "stop", "--group", "Lab", "--group", "nor", "-y"])
        .code(1);
    assert!(ran.err.contains("Did you mean Lab north?"), "{}", ran.err);
    s.run(&["workers", "stop", "--group", "", "-y"]).code(1);
    for wrong in [
        &["workers", "stop", "a", "--group", "Lab", "-y"][..],
        &["workers", "stop", "--all", "--group", "Lab", "-y"],
        &["workers", "stop", "-y"],
    ] {
        s.run(wrong).code(2);
    }
    assert!(s.changes().is_empty());
    s.run(&["workers", "stop", "--group", "x", "--no-wait", "-y"])
        .code(0);
    s.run(&["workers", "stop", "--group", "LAB", "--no-wait", "-y"])
        .code(0);
    let of = |id: &str| format!("POST {}", at(&format!("/workers/{id}/stop")));
    assert_eq!(s.changes(), ["f", "a", "c"].map(of));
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
    s.run(&["worker", "stop"]).code(2);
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
    let read = s.run(&["worker", "profile", "show", "hl7"]).code(0);
    let file = s.file("p.json", &format!("\u{feff}{}", read.out));
    let ran = s.run(&["worker", "profile", "set", "hl7", &file]).code(0);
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
    let ran = s.run(&["worker", "profile", "set", "hl7", &old]).code(1);
    assert!(ran.err.contains("read it again"), "{}", ran.err);
    let bare = s.file("bare.json", r#"{"appUri":"@acme/hl7:Router"}"#);
    assert!(
        s.run(&["worker", "profile", "set", "hl7", &bare])
            .code(2)
            .err
            .contains("no revision")
    );
    let broken = s.file("broken.json", r#"{"appUri":"#);
    s.run(&["worker", "profile", "set", "hl7", &broken]).code(1);
    s.run(&["worker", "profile", "set", "hl7", "none.json"])
        .code(1);
    assert_eq!(s.changes().len(), 1);
}

#[test]
fn creates_a_worker_from_either_form() {
    for text in [PROFILE, r#"{"appUri":"@acme/hl7:Router","values":{}}"#] {
        let s = profiles();
        let ran = s
            .run(&["workers", "create", &s.file("p.json", text)])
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
    let ran = s.run(&["worker", "profile", "show", "hl7"]).code(1);
    assert!(ran.out.is_empty() && ran.err.contains("A package is missing"));
}

#[test]
fn deletes_only_when_it_is_meant() {
    let s = profiles();
    let ran = s.run(&["worker", "delete", "hl7"]).code(2);
    assert!(
        ran.err.contains("Delete hl7 (w1) on acme/north/lab-1"),
        "{}",
        ran.err
    );
    assert!(s.changes().is_empty());
    s.run(&["worker", "delete", "hl7", "-y"]).code(0);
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
            "worker",
            "log",
            "show",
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
    s.run(&["worker", "log", "show", "hl7", "--since", "10m"])
        .code(0);
    let asked = s.asked().pop().unwrap();
    let start = asked.param("start").unwrap();
    assert!(start.len() == 24 && start.ends_with('Z'), "{start}");
    s.run(&[
        "worker", "log", "show", "hl7", "--until", "5m", "--first", "--lines", "2",
    ])
    .code(0);
    let asked = s.asked().pop().unwrap();
    assert_eq!(asked.param("order"), Some("asc"));
    assert!(asked.param("end").unwrap().ends_with('Z'));
    s.run(&["worker", "log", "live", "hl7", "--until", "5m"])
        .code(2);
    s.run(&["worker", "log", "show", "hl7", "--since", "yesterday"])
        .code(2);
    s.run(&["worker", "log", "show", "hl7", "--lines", "1001"])
        .code(2);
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
    let ran = s.run(&["worker", "log", "show", "hl7"]).code(0);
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
        .with_token(&["worker", "log", "live", "hl7", "--json"])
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
        .with_token(&["worker", "log", "live", "hl7"])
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
    let args = ["worker", "log", "live", "hl7", "--lines", "5"];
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
        .with_token(&["worker", "log", "live", "hl7", "--json"])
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
    s.run(&["worker", "log", "live", "hl7"]).code(4);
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
        .with_token(&["worker", "log", "show", "hl7", "--lines", "1000"])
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
    let ran = s.run(&["package", "install", "@acme/hl7@^2"]).code(0);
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
        .run(&["package", "install", "@acme/hl7"])
        .code(1);
    assert!(failed.err.contains("No access to @acme/core"));
    /* SyncBridge restarted on the host: it knows the install no longer */
    installs(&["gone"])
        .run(&["package", "install", "@acme/hl7"])
        .code(6);
}

#[test]
fn plans_an_install_and_removes_a_package() {
    let s = installs(&["installed"]);
    let ran = s
        .run(&["package", "install", "@acme/hl7", "--plan"])
        .code(0);
    assert!(ran.out.contains("2.5 MB"));
    assert_eq!(s.changes(), [format!("POST {}", at("/packages/plan"))]);
    s.run(&["package", "remove", "@acme/hl7"]).code(2);
    s.run(&["package", "remove", "@acme/hl7@2.1.0", "-y"])
        .code(2);
    s.run(&[
        "package",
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
    s.run(&["maintenance", "start", "--for", "2h", "--note", "New disk"])
        .code(0);
    let body = s.asked().pop().unwrap().body;
    assert_eq!(body["note"], "New disk");
    let until = body["until"].as_str().unwrap();
    assert!(until.len() == 20 && until.ends_with('Z'), "{until}");
    for wrong in [
        &["maintenance", "start"][..],
        &["maintenance", "start", "--for", "soon"],
        &["maintenance", "start", "--for"],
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
    let ran = s.run(&["alert", "list", "--open"]).code(0);
    assert!(
        ran.out
            .contains("worker.problem  hl7 çıkış  unhealthy  open"),
        "{}",
        ran.out
    );
    assert_eq!(s.asked()[1].param("state"), Some("open"));
    let ran = s
        .run(&[
            "alert",
            "list",
            "--resolved",
            "--before",
            "x1",
            "--lines",
            "1",
        ])
        .code(0);
    assert!(
        ran.err.contains(&format!("--before {OTHER}")),
        "{}",
        ran.err
    );
    let asked = s.asked().pop().unwrap();
    assert_eq!(
        ["state", "before", "limit"].map(|p| asked.param(p)),
        [Some("resolved"), Some("x1"), Some("1")]
    );
    s.run(&["alert", "list", "--open", "--resolved"]).code(2);
    s.run(&["alert", "mark-seen", OTHER]).code(0);
    assert_eq!(
        s.changes(),
        [format!("POST {}", at(&format!("/alerts/{OTHER}/seen")))]
    );
}

/* --------------------- values, settings, versions, system ---------------- */

/// An X25519 key's SPKI, made up: no host has it
const KEY: &str = "MCowBQYDK2VuAyEACQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// A host with values, settings and versions. Once a restart is asked for, the
/// looks at it find what `after` tells, the last one from then on
fn managed(after: &'static [Option<&'static str>]) -> Stand {
    let (begun, looks) = (AtomicUsize::new(0), AtomicUsize::new(0));
    Stand::new(move |a| {
        let now = || {
            if begun.load(SeqCst) == 0 {
                return Some("factory");
            }
            after[looks.fetch_add(1, SeqCst).min(after.len() - 1)]
        };
        let away = || error(409, "HOST_NOT_CONNECTED", "The host is not connected");
        let begin = |status: u16, body: &str| {
            begun.store(1, SeqCst);
            text(status, body)
        };
        let line = a.line().replace(&at(""), "");
        Some(match line.as_str() {
            "GET /variables" => list(json!([
                { "name": "PORT", "scope": "host", "value": "2575", "updatedBy": "sam",
                  "updatedAt": "2026-12-20T10:00:00Z" },
                { "name": "SITE", "scope": "workspace", "value": "north" },
                { "name": "LOST", "scope": "none" }])),
            "GET /secrets" => ok(json!({ "publicKey": KEY, "items": [
                { "name": "PASSWORD", "scope": "host", "stale": true }] })),
            "GET /settings" => list(json!([
                { "key": "logs.level", "label": "Level", "type": "enum", "values": ["info", "warn"],
                  "value": "info", "source": "env", "editable": true, "apply": "live" },
                { "key": "session.hours", "label": "Session", "type": "integer", "value": 8,
                  "source": "default", "editable": true, "apply": "restart" }])),
            "PATCH /settings" => ok(json!({ "changed": ["x"], "restartRequired": true })),
            "GET /versions/available" => ok(json!({ "channel": "stable", "version": "1.45.0",
                "notes": "Newer", "downloaded": false })),
            l if l.ends_with("/impact") => list(json!([
                { "id": "w1", "name": "hl7", "app": "x", "outcome": "held", "reason": "no app for it" }])),
            "POST /versions/download" => text(202, r#"{"id":"d1","stage":"downloading"}"#),
            "POST /versions/switch"
            | "POST /versions/rollback"
            | "POST /reboot"
            | "POST /system-update" => begin(202, ""),
            "POST /restart" => begin(202, r#"{"startsAgain":true}"#),
            "GET /versions" => {
                let Some(running) = now() else {
                    return Some(away());
                };
                if running == "busy" {
                    return Some(text(502, "Bad gateway"));
                }
                ok(
                    json!({ "running": running, "factoryVersion": "1.43.0", "switchable": true,
                    "job": { "id": "d1", "stage": "ready", "version": "1.45.0" },
                    "versions": [
                        { "version": "1.44.0", "current": false, "previous": false, "bad": false,
                          "trial": running == "1.44.0", "keepsWorkers": true },
                        { "version": "1.42.0", "current": false, "previous": running == "factory",
                          "trial": false, "bad": true, "keepsWorkers": false }],
                    "history": [
                        { "at": "2026-12-28T10:00:00Z", "from": "1.44.0", "to": "factory",
                          "event": "auto-rollback", "reason": "it did not start" },
                        { "at": "2026-12-20T10:00:00Z", "to": "1.44.0", "event": "update" }] }),
                )
            }
            "GET /system-update" => {
                let Some(state) = now() else {
                    return Some(away());
                };
                let last = json!({ "version": "1.44.0", "from": "1.43.0", "state": state,
                    "startedAt": "2026-12-28T10:00:00Z", "log": "E: held packages" });
                ok(match state {
                    "factory" => json!({ "possible": true }),
                    _ => json!({ "possible": true, "last": last }),
                })
            }
            "POST /system-update/check" => ok(json!({ "ok": true, "output": "Inst syncbridge" })),
            "GET " => {
                let mut h = host(HOST, "lab-1", "north");
                match now() {
                    None => h["online"] = json!(false),
                    Some(start) => h["startTime"] = json!(start),
                }
                ok(h)
            }
            l if l.starts_with("PUT") || l.starts_with("DELETE") => done(),
            _ => return None,
        })
    })
}

#[test]
fn manages_variables() {
    let s = managed(&[]);
    let ran = s.run(&["variable", "list"]).code(0);
    assert!(
        ran.out
            .contains("PORT  2575     host       2026-12-20 10:00:00  sam"),
        "{}",
        ran.out
    );
    assert!(ran.out.contains("LOST  not set"), "{}", ran.out);
    let ran = s.run(&["variable", "list", "--sort", "name"]).code(0);
    let line = |name: &str| {
        ran.out
            .find(name)
            .unwrap_or_else(|| panic!("{name}: {}", ran.out))
    };
    assert!(line("LOST") < line("PORT") && line("PORT") < line("SITE"));
    let ran = s.run(&["variable", "list", "NORTH", "--json"]).code(0);
    assert!(ran.out.contains("SITE") && !ran.out.contains("PORT"));
    let ran = s.run(&["setting", "list", "session"]).code(0);
    assert!(ran.out.contains("session.hours") && !ran.out.contains("logs.level"));
    s.run(&["variable", "list", "--reverse"]).code(2);
    assert_eq!(s.run(&["variable", "show", "PORT"]).code(0).out, "2575\n");
    s.run(&["variable", "show", "LOST"]).code(1);
    s.run(&["variable", "set", "PORT", "-5"]).code(0);
    assert_eq!(s.asked().last().unwrap().body, json!({ "value": "-5" }));
    s.run(&["variable", "remove", "PORT"]).code(2);
    let kept = s.run(&["variable", "remove", "SITE", "-y"]).code(1);
    assert!(kept.err.contains("--workspace"), "{}", kept.err);
    s.run(&["variable", "remove", "PORT", "-y"]).code(0);
    let path = at("/variables/PORT");
    assert_eq!(
        s.changes(),
        [format!("PUT {path}"), format!("DELETE {path}")]
    );
}

#[test]
fn seals_a_secret_before_it_is_sent() {
    let s = managed(&[]);
    let ran = s.run(&["secret", "list"]).code(0);
    assert!(ran.out.contains("to be set again"), "{}", ran.out);
    let file = s.file("secret", "hunter2\n");
    s.run(&["secret", "set", "PASSWORD", "--file", &file])
        .code(0);
    let sent = s.asked().pop().unwrap();
    assert_eq!(sent.line(), format!("PUT {}", at("/secrets/PASSWORD")));
    let sealed = sent.body["sealed"].as_str().unwrap();
    assert!(sealed.starts_with("sbseal1.") && !sent.raw.contains("hunter2"));
    /* With no one to type it, and typed where it is not to be */
    let changes = s.changes().len();
    s.run(&["secret", "set", "PASSWORD"]).code(2);
    for args in [
        &["secret", "set", "PASSWORD", "hunter2"][..],
        &["secret", "set", "PASSWORD", "--value=hunter2"],
        &["--json", "secret", "set", "PASSWORD", "hunter2"],
        &["secret", "--host", "lab-1", "set", "PASSWORD", "hunter2"],
    ] {
        let ran = s.run(args).code(2);
        assert!(
            !format!("{}{}", ran.out, ran.err).contains("hunter2"),
            "{}",
            ran.err
        );
    }
    s.run(&["secret", "remove", "PASSWORD", "-y"]).code(0);
    assert_eq!(s.changes().len(), changes + 1);

    let unpaired = Stand::new(|a| {
        a.path
            .ends_with("/secrets")
            .then(|| ok(json!({ "items": [] })))
    });
    let ran = unpaired
        .run(&["secret", "set", "A", "--file", &file])
        .code(1);
    assert!(ran.err.contains("not paired"), "{}", ran.err);
    assert!(unpaired.changes().is_empty());
}

#[test]
fn manages_settings() {
    let s = managed(&[]);
    let ran = s.run(&["setting", "list"]).code(0);
    assert!(
        ran.out.contains("logs.level     info   environment"),
        "{}",
        ran.out
    );
    let ran = s.run(&["setting", "show", "logs.level"]).code(0);
    assert!(ran.out.contains("info, warn"), "{}", ran.out);
    let ran = s.run(&["setting", "set", "session.hours", "12"]).code(0);
    assert!(ran.out.contains("system restart"), "{}", ran.out);
    assert_eq!(
        s.asked().last().unwrap().body,
        json!({ "session.hours": 12 })
    );
    s.run(&["setting", "reset", "session.hours"]).code(0);
    assert_eq!(
        s.asked().last().unwrap().body,
        json!({ "session.hours": null })
    );
    s.run(&["setting", "set", "session.hours", "many"]).code(2);
    s.run(&["setting", "set", "no.such", "1"]).code(1);
    assert_eq!(s.changes().len(), 2);
}

#[test]
fn tells_a_hosts_versions() {
    let s = managed(&[]);
    let ran = s.run(&["system", "version", "list"]).code(0);
    for told in [
        "factory (1.43.0)  running",
        "previous, gone back from",
        "system version download 1.45.0",
    ] {
        assert!(ran.out.contains(told), "{told}: {}", ran.out);
    }
    let ran = s.run(&["system", "version", "show", "1.45.0"]).code(0);
    assert!(
        ran.out.contains("not downloaded") && ran.out.contains("Newer"),
        "{}",
        ran.out
    );
    let ran = s.run(&["system", "version", "show", "1.44.0"]).code(0);
    assert!(
        ran.out.contains("hl7 will not run: no app for it"),
        "{}",
        ran.out
    );
    let ran = s.run(&["system", "version", "history"]).code(0);
    assert!(ran.out.contains("auto-rollback"), "{}", ran.out);
    let ran = s.run(&["system", "version", "download", "1.45.0"]).code(0);
    assert!(ran.out.contains("1.45.0: ready"), "{}", ran.out);
    s.run(&["system", "version", "remove", "1.42.0", "-y"])
        .code(0);
    assert_eq!(
        s.changes().last().unwrap(),
        &format!("DELETE {}", at("/versions/1.42.0"))
    );
}

#[test]
fn waits_for_a_host_to_switch() {
    let to = &["system", "version", "switch", "1.44.0", "-y"][..];
    let s = managed(&[Some("factory"), None, None, Some("1.44.0")]);
    let ran = s.run(to).code(0);
    assert!(
        ran.out.contains("Running: 1.44.0") && ran.out.contains("On trial"),
        "{}",
        ran.out
    );
    assert!(
        ran.err.contains("will not run") && ran.err.contains("go on meanwhile"),
        "{}",
        ran.err
    );
    assert_eq!(
        s.asked().iter().find(|a| a.method == "POST").unwrap().body,
        json!({ "version": "1.44.0" })
    );
    /* Console not answering tells nothing of the host */
    managed(&[Some("busy"), Some("factory"), None, Some("1.44.0")])
        .run(to)
        .code(0);
    /* Gone back from: the newest of its history tells why */
    let ran = managed(&[None, Some("factory")]).run(to).code(1);
    assert!(ran.err.contains("it did not start"), "{}", ran.err);
    let s = managed(&[]);
    let ran = s.run(&["system", "version", "switch", "1.44.0"]).code(2);
    assert!(ran.err.contains("--yes") && s.changes().is_empty());

    let ran = managed(&[None, Some("1.42.0")])
        .run(&["system", "version", "rollback", "-y"])
        .code(0);
    assert!(ran.out.contains("Running: 1.42.0"), "{}", ran.out);
}

/// Console tells the version before of those kept alone: here it is not
#[test]
fn goes_back_to_one_not_told() {
    let gone = Arc::new(AtomicUsize::new(0));
    let looks = gone.clone();
    let s = Stand::new(move |a| {
        if a.method == "POST" {
            looks.store(1, SeqCst);
            return Some(text(202, ""));
        }
        let running = match looks.load(SeqCst) {
            0 => "1.44.0",
            _ => "factory",
        };
        a.path.ends_with("/versions").then(|| {
            ok(
                json!({ "running": running, "factoryVersion": "1.43.0", "switchable": true,
                "versions": [{ "version": "1.44.0", "previous": false }], "history": [] }),
            )
        })
    });
    let ran = s.run(&["system", "version", "rollback", "-y"]).code(0);
    assert!(ran.out.contains("Running: factory (1.43.0)"), "{}", ran.out);
    let ran = s.run(&["system", "version", "rollback", "-y"]).code(1);
    assert!(ran.err.contains("no version to go back to"), "{}", ran.err);
}

#[test]
fn restarts_a_host_and_waits_for_it() {
    let s = managed(&[Some("factory"), None, Some("2026-12-28T10:00:00Z")]);
    let ran = s
        .run(&["system", "restart", "--stop-workers", "-y"])
        .code(0);
    assert!(ran.out.contains("Restarted"), "{}", ran.out);
    let asked = s.asked();
    let restart = asked.iter().find(|a| a.method == "POST").unwrap();
    assert_eq!(
        (restart.path.as_str(), restart.param("stopWorkers")),
        (at("/restart").as_str(), Some("true"))
    );
    let s = managed(&[None, Some("2026-12-28T10:00:00Z")]);
    s.run(&["system", "reboot"]).code(2);
    assert!(s.changes().is_empty());
    s.run(&["system", "reboot", "-y"]).code(0);
    let never = managed(&[None]);
    let ran: Ran = never
        .with_token(&["system", "restart", "-y"])
        .env("SB_TEST_FASTER", "400")
        .output()
        .unwrap()
        .into();
    assert!(ran.code(6).err.contains("not back yet"));
}

#[test]
fn updates_a_host_by_apt() {
    let s = managed(&[]);
    s.run(&["system", "update", "1.44.0", "--plan"]).code(0);
    assert_eq!(
        s.changes(),
        [format!("POST {}", at("/system-update/check"))]
    );
    let s = managed(&[Some("running"), None, Some("done")]);
    let ran = s.run(&["system", "update", "1.44.0", "-y"]).code(0);
    assert!(ran.out.contains("1.44.0: installed"), "{}", ran.out);
    let ran = managed(&[Some("failed")])
        .run(&["system", "update", "1.44.0", "-y"])
        .code(1);
    assert!(ran.err.contains("held packages"), "{}", ran.err);
}

/* ---------------------------- above the hosts ---------------------------- */

const SPACE: &str = "33333333-3333-4333-8333-333333333333";
const ORG: &str = "44444444-4444-4444-8444-444444444444";

/// Each of what is above the hosts, `<file>` a file with a text in it
const ABOVE: &[&[&str]] = &[
    &["host", "set", "tags", "lab, north", "--host", "lab-1"],
    &["host", "delete", "--host", "lab-1", "-y"],
    &["workspace", "list"],
    &["workspace", "show", "acme/north"],
    &["workspace", "set", "north", "display-name", "North"],
    &["workspace", "create", "south", "--organization", "acme"],
    &["workspace", "delete", "north", "-y"],
    &["access", "list", "north"],
    &["access", "add", "north", "--file", "<file>"],
    &["access", "remove", "north", "@acme/hl7", "-y"],
    &["variable", "list", "--workspace", "north"],
    &["variable", "--workspace", "north", "set", "SITE", "1"],
    &["variable", "remove", "SITE", "--workspace", "north", "-y"],
    &["secret", "list", "--workspace", "north"],
    &[
        "secret",
        "set",
        "KEY",
        "--file",
        "<file>",
        "--workspace",
        "north",
    ],
    &["secret", "remove", "KEY", "--workspace", "north", "-y"],
    &["organization", "list"],
    &["organization", "show", "acme"],
    &[
        "organization",
        "set",
        "acme",
        "github",
        "https://github.com/acme",
    ],
    &["activity", "list", "--host", "lab-1", "--kind", "host"],
    &[
        "activity",
        "list",
        "--organization",
        "acme",
        "--before",
        OTHER,
    ],
    &["activity", "list", "--organization", "acme", "--packages"],
];

fn above(no_key: bool) -> Stand {
    Stand::new(move |a| {
        let place = json!({ "id": SPACE, "name": "north", "owner": "acme", "organizationId": ORG,
            "permissions": ["workspaces.manage"] });
        let mut whole = place.clone();
        whole["settings"] = json!({ "alertHostLost": true, "retentionDays": 90 });
        let organization = json!({ "id": ORG, "name": "acme", "permissions": [],
            "links": { "x": "https://x.com/acme" }, "readme": "# Acme" });
        let mut secrets = json!({ "items": [{ "name": "KEY", "scope": "workspace" }] });
        if no_key && a.method == "GET" {
            /* None yet for the one that makes it */
            secrets["key"] = Value::Null;
        } else if !no_key {
            secrets["key"] = json!({ "id": OTHER, "publicKey": KEY, "fingerprint": "f" });
        }
        let line = a.line();
        let line = line
            .replace(&format!("/workspaces/{SPACE}"), "/w")
            .replace(&format!("/organizations/{ORG}"), "/o");
        Some(match line.as_str() {
            "GET /hosts" => return None,
            "GET /workspaces" => list(json!([place])),
            "GET /organizations" => list(json!([organization])),
            "GET /w" | "PATCH /w" => ok(whole),
            "GET /o" | "PATCH /o" => ok(organization),
            "POST /o/workspaces" => ok(place),
            "GET /w/packages" => list(json!([{ "id": OTHER, "name": "@acme/hl7",
                "visibility": "private", "addedAt": "2026-12-20T10:00:00Z" }])),
            "POST /w/packages" => ok(json!({ "id": OTHER, "name": "@acme/hl7" })),
            "GET /w/variables" => {
                list(json!([{ "name": "SITE", "scope": "workspace", "value": "n" }]))
            }
            "GET /w/secrets" => ok(secrets),
            "POST /w/secrets/key" => ok(json!({ "id": OTHER, "publicKey": KEY })),
            l if l.starts_with("GET") && l.ends_with("activities") => list(json!([
                { "id": OTHER, "action": "host.update", "subject": "lab-1", "username": "sam",
                  "at": "2026-12-28T10:00:00Z", "details": { "name": "lab-1" } }])),
            l if l.starts_with("PATCH /hosts") => ok(host(HOST, "lab-1", "north")),
            _ => done(),
        })
    })
}

#[test]
fn lists_those_one_looks_for() {
    let s = Stand::new(|a| match a.line().as_str() {
        "GET /hosts" => {
            let mut one = host(HOST, "lab-1", "north");
            one["tags"] = json!(["wards", "lab"]);
            let mut other = host(OTHER, "router", "south");
            other["state"] = json!("lost");
            Some(list(json!([one, other])))
        }
        l if l.ends_with("/workers") => {
            let mut one = worker("3f9a01bc22de", "hl7", "started");
            one["group"] = json!("Lab");
            let other = worker("c0de00112233", "archive", "stopped");
            Some(list(json!([one, other])))
        }
        _ => None,
    });
    let ran = s.run(&["host", "list"]).code(0);
    assert!(
        ran.out.contains("TAGS") && ran.out.contains("wards, lab"),
        "{}",
        ran.out
    );
    assert_eq!(ran.err, "");
    for args in [
        &["host", "list", "war"][..],
        &["host", "list", "--tag", "WARDS"],
        &["host", "list", "--state", "online", "north"],
    ] {
        let ran = s.run(args).code(0);
        assert!(
            ran.out.contains("lab-1") && !ran.out.contains("router"),
            "{}",
            ran.out
        );
        assert!(ran.err.contains("1 of 2 hosts"), "{}", ran.err);
    }
    let ran = s.run(&["host", "list", "--state", "lost"]).code(0);
    assert!(
        ran.out.contains("router") && !ran.out.contains("TAGS"),
        "{}",
        ran.out
    );
    let of = |more: &[&str]| {
        let args = [&["workers", "list", "--host", "lab-1"][..], more].concat();
        s.run(&args).code(0)
    };
    for more in [
        &["hl7", "lab"][..],
        &["--group", "lab"],
        &["--state", "started"],
        &["3f9"],
    ] {
        let ran = of(more);
        assert!(
            ran.out.contains("hl7 ") && !ran.out.contains("archive"),
            "{}",
            ran.out
        );
        assert!(ran.err.contains("1 of 2 workers"), "{}", ran.err);
    }
    let ran = of(&["nope"]);
    assert!(
        ran.out.is_empty() && ran.err.contains("None of 2 workers fits"),
        "{}",
        ran.err
    );
    /* A program is given those alone */
    let ran = of(&["archive", "--json"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told.as_array().unwrap().len(), 1);
    assert_eq!(ran.err, "");
    s.run(&["workers", "list", "--state", "nope"]).code(2);
}

#[test]
fn takes_the_beginning_of_any_id() {
    let s = above(true);
    let ran = s.run(&["workspace", "show", "333"]).code(0);
    assert!(ran.out.contains("acme/north"), "{}", ran.out);
    s.run(&["organization", "show", "4444"]).code(0);
    let ran = s.run(&["host", "show", "--host", "111"]).code(0);
    assert!(ran.err.contains("Host: acme/north/lab-1"), "{}", ran.err);
    for few in [
        &["workspace", "show", "33"][..],
        &["organization", "show", "44"],
    ] {
        s.run(few).code(1);
    }
    s.run(&["host", "show", "--host", "11"]).code(1);
    /* A part of a name is told, and not taken */
    let ran = s.run(&["host", "show", "--host", "lab"]).code(1);
    let near = "Did you mean acme/north/lab-1?";
    assert!(ran.err.contains(near), "{}", ran.err);
    let ran = s.run(&["workspace", "delete", "nor", "-y"]).code(1);
    let near = "Did you mean acme/north?";
    assert!(ran.err.contains(near), "{}", ran.err);
    assert!(s.changes().is_empty());
    let ran = s.run(&["workspace", "list"]).code(0);
    assert!(ran.out.contains("333333333333"), "{}", ran.out);
}

#[test]
fn deletes_only_what_is_named_and_meant() {
    let s = above(true);
    /* The only host there is, and the one of the environment, are not told */
    s.run(&["host", "delete", "-y"]).code(2);
    let ran: Ran = s
        .with_token(&["host", "delete", "-y"])
        .env("SYNCBRIDGE_HOST", "lab-1")
        .output()
        .unwrap()
        .into();
    ran.code(2);
    for args in [
        &["host", "delete", "--host", "lab-1"][..],
        &["workspace", "delete", "north"],
        &["access", "remove", "north", "@acme/hl7"],
        &["workspace", "set", "north", "worker-backup", "off"],
        &["workspace", "set", "north", "retention-days", "30"],
    ] {
        let ran = s.run(args).code(2);
        assert!(ran.err.contains("--yes"), "{}", ran.err);
    }
    s.run(&["workspace", "delete", "nort", "-y"]).code(1);
    let ran = s.run(&["access", "add", "north", "ABC-1"]).code(2);
    assert!(!ran.err.contains("ABC-1"), "{}", ran.err);
    assert!(s.changes().is_empty());
    /* More days, and a backup turned on, lose nothing */
    for (what, to) in [("worker-backup", "on"), ("retention-days", "120")] {
        s.run(&["workspace", "set", "north", what, to]).code(0);
    }
    assert_eq!(
        s.asked().pop().unwrap().body,
        json!({ "retentionDays": 120 })
    );
    s.run(&["workspace", "set", "north", "worker-backup", "yes"])
        .code(2);
}

#[test]
fn keeps_a_workspaces_values() {
    let s = above(true);
    let ran = s
        .run(&[
            "variable",
            "list",
            "--workspace",
            "north",
            "--host",
            "lab-1",
        ])
        .code(2);
    assert!(ran.err.contains("Only one of"), "{}", ran.err);
    /* Told on the line, it goes before the environment's host */
    let ran: Ran = s
        .with_token(&[
            "variable",
            "remove",
            "SITE",
            "--workspace",
            "acme/north",
            "-y",
        ])
        .env("SYNCBRIDGE_HOST", "lab-1")
        .output()
        .unwrap()
        .into();
    ran.code(0);
    assert_eq!(
        s.changes(),
        [format!("DELETE /workspaces/{SPACE}/variables/SITE")]
    );
    /* Its key is made with a value at hand alone */
    s.run(&["secret", "set", "KEY", "--workspace", "north"])
        .code(2);
    assert_eq!(s.changes().len(), 1);
    let file = s.file("secret", "hunter2");
    let set = [
        "secret",
        "set",
        "KEY",
        "--workspace",
        "north",
        "--file",
        &file,
    ];
    s.run(&set).code(0);
    assert_eq!(s.changes().len(), 3);
    let with_key = above(false);
    with_key.run(&set).code(0);
    assert_eq!(with_key.changes().len(), 1);
    for s in [&s, &with_key] {
        let sent = s.asked().pop().unwrap();
        assert_eq!(sent.body["keyId"], OTHER);
        assert!(!sent.raw.contains("hunter2") && sent.raw.contains("sbseal1."));
    }
}

/// Its key changed as the secret was typed: sealed again for the new one, once
#[test]
fn seals_again_for_a_key_changed_meanwhile() {
    for (refused, code, puts) in [(1, 0, 2), (9, 1, 2)] {
        let left = AtomicUsize::new(refused);
        let looks = AtomicUsize::new(0);
        let s = Stand::new(move |a| {
            Some(match a.line().as_str() {
                "GET /workspaces" => list(json!([{ "id": SPACE, "name": "north" }])),
                l if l.starts_with("GET") => {
                    let n = looks.fetch_add(1, SeqCst);
                    ok(
                        json!({ "items": [], "key": { "id": format!("key-{n}"), "publicKey": KEY } }),
                    )
                }
                _ if left.load(SeqCst) > 0 => {
                    left.fetch_sub(1, SeqCst);
                    error(409, "KEY_NOT_ACTIVE", "Not its key now")
                }
                _ => done(),
            })
        });
        let file = s.file("secret", "hunter2");
        s.run(&[
            "secret",
            "set",
            "A",
            "--workspace",
            "north",
            "--file",
            &file,
        ])
        .code(code);
        assert_eq!(s.changes().len(), puts);
        assert_eq!(s.asked().pop().unwrap().body["keyId"], "key-1");
    }
}

#[test]
fn changes_a_host_and_an_organization() {
    let s = above(true);
    for (what, value, sent) in [
        ("tags", "lab, north,", json!({ "tags": ["lab", "north"] })),
        ("tags", "", json!({ "tags": [] })),
        ("location", "", json!({ "location": null })),
        ("description", "-", json!({ "description": "-" })),
    ] {
        s.run(&["host", "set", what, value]).code(0);
        assert_eq!(s.asked().pop().unwrap().body, sent);
    }
    s.run(&["host", "set", "name", ""]).code(2);
    /* The links go together */
    s.run(&["organization", "set", "acme", "youtube", "https://y"])
        .code(0);
    assert_eq!(
        s.asked().pop().unwrap().body,
        json!({ "links": { "x": "https://x.com/acme", "youtube": "https://y" } })
    );
    let file = s.file("README.md", "# New\n");
    s.run(&["organization", "set", "acme", "readme", "--file", &file])
        .code(0);
    assert_eq!(s.asked().pop().unwrap().body, json!({ "readme": "# New" }));
    s.run(&["organization", "set", "acme", "readme"]).code(2);
}

#[test]
fn lists_what_was_done() {
    let s = above(true);
    s.run(&["activity", "list"]).code(2);
    s.run(&[
        "activity",
        "list",
        "--host",
        "lab-1",
        "--workspace",
        "north",
    ])
    .code(2);
    s.run(&["activity", "list", "--packages"]).code(2);
    let ran = s
        .run(&["activity", "list", "--host", "lab-1", "--lines", "1"])
        .code(0);
    assert!(ran.out.contains("host.update") && ran.out.contains("name: lab-1"));
    assert!(
        ran.err.contains(&format!("--before {OTHER}")),
        "{}",
        ran.err
    );
    let asked = s.asked().pop().unwrap();
    assert_eq!(asked.path, format!("/workspaces/{SPACE}/activities"));
    assert_eq!(asked.param("hostId"), Some(HOST));
    let ran = s.run(&["activity", "list", "--workspace", "north"]).code(0);
    assert_eq!(ran.err, "");
    assert_eq!(s.asked().pop().unwrap().param("hostId"), None);
}

/* ------------------------------- the API's own ---------------------------- */

/// What the program sends, held to the API's reference: a JSON of its
/// operations, told by SBCONSOLE_API_REFERENCE. Left out where there is none
#[test]
fn requests_are_the_api_s() {
    let Ok(file) = std::env::var("SBCONSOLE_API_REFERENCE") else {
        eprintln!("SBCONSOLE_API_REFERENCE is not set: not compared");
        return;
    };
    let reference: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let mut asked = vec![];
    let s = installs(&["installed"]);
    s.run(&["package", "install", "@acme/hl7@^2"]).code(0);
    s.run(&["package", "install", "@acme/hl7", "--plan"])
        .code(0);
    s.run(&["package", "remove", "@acme/hl7", "--version", "1.0.0", "-y"])
        .code(0);
    asked.extend(s.asked());
    let s = profiles();
    let file = s.file("p.json", PROFILE);
    s.run(&["worker", "profile", "show", "hl7"]).code(0);
    s.run(&["worker", "profile", "set", "hl7", &file]).code(0);
    s.run(&["workers", "create", &file]).code(0);
    s.run(&["worker", "delete", "hl7", "-y"]).code(0);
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
        &["host", "show"],
        &["maintenance", "start", "--for", "1h", "--note", "x"],
        &["maintenance", "end"],
        &["alert", "list", "--open"],
        &["alert", "mark-seen", OTHER],
        &["worker", "show", "w1"],
        &["worker", "start", "w1", "--no-wait"],
        &["worker", "stop", "w1", "--no-wait"],
        &["worker", "restart", "w1", "--no-wait"],
        &[
            "worker", "log", "show", "w1", "--level", "warn", "--since", "1h", "--search", "x",
            "--until", "1m", "--first",
        ],
        &[
            "alert",
            "list",
            "--resolved",
            "--before",
            OTHER,
            "--lines",
            "9",
        ],
        &["package", "list"],
    ] {
        s.run(args).code(0);
    }
    asked.extend(s.asked());

    let s = managed(&[None, Some("1.42.0")]);
    let secret = s.file("secret", "made up");
    for args in [
        &["variable", "list"][..],
        &["variable", "set", "A", "1"],
        &["variable", "remove", "PORT"],
        &["secret", "set", "A", "--file", &secret],
        &["secret", "remove", "PASSWORD"],
        &["setting", "set", "session.hours", "1"],
        &["system", "version", "list"],
        &["system", "version", "show", "1.44.0"],
        &["system", "version", "download", "1.45.0"],
        &["system", "version", "remove", "1.42.0"],
        &["system", "version", "switch", "1.44.0", "--no-wait"],
        &["system", "restart", "--stop-workers", "--no-wait"],
        &["system", "reboot", "--no-wait"],
    ] {
        s.with_token(args).arg("--yes").output().unwrap();
    }
    asked.extend(s.asked());
    let s = managed(&[None, Some("done")]);
    s.run(&["system", "update", "1.44.0", "-y"]).code(0);
    asked.extend(s.asked());
    let s = managed(&[None, Some("1.42.0")]);
    s.run(&["system", "version", "rollback", "-y"]).code(0);
    asked.extend(s.asked());

    let s = above(true);
    let code = s.file("code", "ABC-1");
    for args in ABOVE {
        let args: Vec<_> = args
            .iter()
            .map(|a| if *a == "<file>" { &code } else { *a })
            .collect();
        s.run(&args).code(0);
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
    let left: Vec<_> = operations.keys().filter(|o| !used.contains(*o)).collect();
    assert!(left.is_empty(), "sbconsole has none of: {left:#?}");
}

#[test]
fn switches_none_where_nothing_starts_it() {
    let s = Stand::new(|a| {
        a.path.ends_with("/versions").then(|| {
            ok(
                json!({ "running": "1.44.0", "switchable": false, "history": [],
                "versions": [{ "version": "1.42.0", "previous": true }] }),
            )
        })
    });
    for args in [
        &["system", "version", "switch", "1.42.0", "-y"][..],
        &["system", "version", "rollback", "-y"],
    ] {
        let ran = s.run(args).code(1);
        assert!(ran.err.contains("are not switched"), "{}", ran.err);
    }
    assert!(s.changes().is_empty());
}

#[test]
fn takes_the_beginning_of_a_hosts_id() {
    let ids = [
        "019b1c2d-0001-7000-8000-3f9a00000001",
        "019b1c2d-0002-7000-8000-beef00000002",
    ];
    let s = Stand::new(move |a| match a.line().as_str() {
        "GET /hosts" => Some(list(json!([
            host(ids[0], "lab-1", "north"),
            host(ids[1], "lab-1", "south")
        ]))),
        _ if a.path == format!("/hosts/{}/workers", ids[1]) => Some(list(json!([]))),
        _ => None,
    });
    let ran = s.run(&["workers", "list", "--host", "beef"]).code(0);
    /* Which one it is, is told */
    assert!(ran.err.contains("Host: acme/south/lab-1"), "{}", ran.err);
    let ran = s.run(&["workers", "list", "--host", "south/lab-1"]).code(0);
    assert!(!ran.err.contains("Host:"), "{}", ran.err);
    for several in ["019b1c2d", "lab-1"] {
        let ran = s.run(&["workers", "list", "--host", several]).code(2);
        assert!(
            ran.err.contains(ids[0]) && ran.err.contains(ids[1]),
            "{}",
            ran.err
        );
    }
    s.run(&["workers", "list", "--host", "0002"]).code(1);
}

#[test]
fn tells_worker_and_workers_apart() {
    let s = many();
    for (typed, is) in [
        (&["worker", "list"][..], "`workers list`"),
        (&["worker", "log", "follow", "hl7"], "`worker log live hl7`"),
        (&["log", "follow", "hl7"], "`worker log live hl7`"),
        (
            &["--host", "lab-1", "worker", "create", "x"],
            "`workers create`",
        ),
        (&["worker", "stop", "--all"], "`workers stop`"),
        (&["worker", "stop", "--group", "x"], "`workers stop`"),
        (&["worker", "stop", "a", "b", "--yes"], "`workers stop`"),
        (&["workers", "delete", "a"], "`worker delete`"),
        (
            &["--host", "lab-1", "log", "show", "a", "--utc"],
            "`worker log show a --utc`",
        ),
        (&["profile", "show", "a"], "`worker profile show a`"),
    ] {
        let ran = s.run(typed).code(2);
        assert!(ran.err.contains(is), "{typed:?}: {}", ran.err);
    }
    let ran = s.run(&["worker", "stop", "a", "--nope"]).code(2);
    assert!(!ran.err.contains("workers"), "{}", ran.err);
    assert!(s.changes().is_empty());
}

#[test]
fn tells_a_command_on_a_page_of_its_own() {
    let s = Stand::new(|_| None);
    let told = s.run(&["workspace", "set", "--help"]).code(0).out.clone();
    assert!(
        told.starts_with("sbconsole workspace set\n  Change a workspace"),
        "{told}"
    );
    for part in [
        "\nUsage\n  sbconsole workspace set <workspace> <what> <value> [options]\n",
        "\nExample\n  sbconsole workspace set north alert-lost-after 10\n",
        "  --host, --as, --json, --yes, --utc. See `sbconsole --help`.\n",
    ] {
        assert!(told.contains(part), "{part}\n{told}");
    }
    let whole = s.run(&["--help"]).code(0).out.clone();
    assert!(whole.contains("\nCommands\n  workers "), "{whole}");
    assert!(
        whole.contains("\n  -y, --yes      Skip confirmation questions"),
        "{whole}"
    );
    let branch = s.run(&["workspace"]).code(2);
    assert!(
        branch.out.is_empty() && branch.err.contains("\n  create   Create "),
        "{}",
        branch.err
    );
}
