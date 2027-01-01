//! What an engine has beside its workers: its apps and components, its users,
//! its link to Console
use super::*;

#[derive(Default)]
struct Whole {
    bodies: Bodies,
    /// What the first of these is answered with
    refuses: Option<(&'static str, &'static str, Value)>,
    /// Its plugin waits for an answer, and what it runs with it
    asks: bool,
    /// Its action is seen to run this many times more
    runs: usize,
    /// Its action's answer does not come
    lost: bool,
    /// Its variables and secrets, as their move to Console goes
    moves: Vec<Value>,
    /// More workers, to be looked at
    many: bool,
}

const INSTALL: &str = "POST /settings/plugins/oracle/actions/install";

fn oracle(asks: bool) -> Value {
    let question = json!({ "id": "license", "title": "The license", "text": "Of another's",
        "link": { "label": "Read it", "url": "https://license.example" },
        "choices": [{ "value": "accept", "label": "Accept", "primary": true },
                    { "value": "decline", "label": "Decline" }],
        "input": { "company": { "type": "string", "required": true, "label": "Company" } } });
    let activity = json!({ "state": "busy", "message": "Downloading", "progress": 0.43 });
    json!({ "name": "oracle", "status": "active", "enabled": true, "version": "1.2.0",
        "title": "Oracle", "package": "@acme/oracle", "activity": activity,
        "questions": if asks { json!([question]) } else { json!([]) },
        "actions": [
            { "name": "install", "label": "Install now", "description": "Downloads it",
              "confirm": "Replace what is installed?" },
            { "name": "from-file", "label": "From file", "input": {
                "source": { "type": "string", "required": true },
                "key": { "type": "secret", "default": "made-up-key" },
                "tries": { "type": "bigint", "default": 3 }, "check": { "type": "boolean" } } },
            { "name": "remove", "label": "Remove", "danger": true }] })
}

fn whole(refuses: Option<(&'static str, &'static str, Value)>) -> (Stand, Bodies) {
    let engine = Whole {
        refuses,
        ..Whole::default()
    };
    let bodies = engine.bodies.clone();
    (Stand::new(engine), bodies)
}

fn apps() -> Value {
    let router = |package: &str| {
        json!({ "uri": format!("{package}:Router"), "className": "Router", "version": "2.0.0",
                "displayName": { "tr": "Yönlendirici", "en": format!("Router of {package}") },
                "description": "Sends\u{1b}[2J on", "tags": ["hl7"] })
    };
    json!([router("@acme/hl7"), router("@beta/net")])
}

impl Engine for Whole {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        let is_read = line.starts_with("GET") || line.contains("generate-metadata");
        if !is_read && !line.starts_with("POST /auth/log") {
            let sent = (line.to_owned(), body.clone());
            self.bodies.lock().unwrap().push(sent);
            if let Some((_, status, answer)) = self.refuses.take_if(|(to, _, _)| line == *to) {
                return Some((status, answer));
            }
        }
        let ok = |answer: Value| Some(("200 OK", answer));
        let list = |items: Value| Some(("200 OK", json!({ "payload": items })));
        let variables = json!({
            "port": { "type": "integer", "required": true, "label": { "en": "Port", "tr": "Kapı" } },
            "host": { "type": "string", "default": "::" },
            "key": { "type": "secret", "default": "made-up-key" },
            "login": { "type": "nested", "default": { "word": "made-up-key" }, "variables": {
                "word": { "type": "secret" } } },
        });
        let link = json!({ "paired": true, "name": "lab-1", "state": "connected",
            "fingerprint": "ab:cd", "secrets": 3, "url": "https://api.example/v1" });
        match line {
            "GET /library/apps" => list(apps()),
            "GET /workers" if self.many => list(crowd()),
            _ if line.starts_with("GET /settings/resources?since=") => ok(used_by_crowd()),
            "GET /library/components" => list(json!([
                { "uri": "@acme/net:Tcp", "version": "1.0.0", "displayName": "TCP",
                  "interfaces": ["@acme/net:Client"] },
                { "uri": "@acme/net:Udp", "version": "1.0.0", "interfaces": ["@acme/net:Client"] },
                { "uri": "@acme/db:Store", "version": "1.0.0" }])),
            "GET /library/app@acme_hl7__router" => {
                let mut app = apps()[0].take();
                app["versions"] = json!(["1.0.0", "2.0.0"]);
                app["variables"] = variables;
                app["components"] = json!({
                    "in": { "interfaceUri": "@acme/net:Client", "required": true },
                    "store": { "interfaceUri": "@acme/db:Store", "required": true },
                    "spare": { "oneOf": ["@acme/x:A", "@acme/x:B"], "multiple": true } });
                list(app)
            }
            "GET /library/component@acme_net__tcp" => list(json!({
                "uri": "@acme/net:Tcp", "version": "1.0.0", "interfaces": ["@acme/net:Client"] })),
            "POST /workers/generate-metadata?abstract=true" => {
                assert_eq!(*body, json!({ "appUri": "@acme/hl7:Router" }));
                list(
                    json!({ "displayName": { "en": "Router" }, "variables": variables,
                    "components": {
                        "in": { "interfaceUri": "@acme/net:Client", "required": true },
                        "store": { "classUri": "@acme/db:Store", "required": true } } }),
                )
            }
            "POST /workers" => ok(json!({
                "payload": worker("n9", "lab router", "needs-config"),
                "errors": [{ "message": "Component \"in\" should be configured", "location": "components/in" }] })),
            "GET /users" => list(json!([
                { "id": 1, "username": "admin", "role": "admin", "disabled": false,
                  "lastLoginAt": "2026-12-30T10:00:00Z" },
                { "id": 7, "username": "ada", "role": "viewer", "disabled": false,
                  "lockedUntil": "2999-01-01T00:00:00Z" },
                { "id": 8, "username": "old", "role": "viewer", "disabled": true,
                  "lockedUntil": "2020-01-01T00:00:00Z" }])),
            "POST /users" | "PATCH /user@7" => list(json!({ "id": 7, "username": "ada" })),
            "DELETE /user@7" => ok(Value::Null),
            "GET /console" | "POST /console/pair" => ok(link),
            l if l.starts_with("DELETE /console/pair") => ok(json!({ "paired": false })),
            "GET /console/restore" => ok(json!({ "running": false, "archive": "data/replaced/1",
                "settings": { "state": "failed", "message": "not readable" },
                "workers": [
                    { "id": "w-abc123", "displayName": "lab router", "packageName": "@acme/hl7",
                      "packageVersion": "2.0.0", "state": "waiting", "reason": "no-access" },
                    { "id": "w-abd999", "displayName": "done one", "state": "restored" }] })),
            "POST /console/restore/retry" => {
                Some(("202 Accepted", json!({ "running": true, "workers": [] })))
            }
            "DELETE /console/restore/w-abc123" => Some(("204 No Content", Value::Null)),
            "POST /auth/password" if body["currentPassword"] == "oldpassword1" => {
                Some(("204 No Content", Value::Null))
            }
            "POST /auth/password" => Some((
                "403 Forbidden",
                json!({ "errors": [{ "message": "The current password is not right", "code": "ForbiddenError" }] }),
            )),
            "GET /settings/values" if self.moves.len() > 1 => ok(self.moves.remove(0)),
            "GET /settings/values" if !self.moves.is_empty() => ok(self.moves[0].clone()),
            "POST /settings/values/upload" => ok(self.moves[0].clone()),
            "GET /settings/plugins" => {
                let mut told = oracle(self.asks);
                told["actions"][2]["running"] = json!(self.runs > 0);
                self.runs = self.runs.saturating_sub(1);
                list(json!([told]))
            }
            INSTALL => {
                self.asks = true;
                list(json!({ "message": "Installed 21" }))
            }
            "POST /settings/plugins/oracle/answer" => {
                self.asks = false;
                list(oracle(false))
            }
            "POST /settings/plugins/oracle/actions/from-file" => list(json!({})),
            "POST /settings/plugins/oracle/actions/remove"
                if body["input"].is_null() && self.lost =>
            {
                /* As the gate answers when the host's answer does not come in time */
                self.runs = 3;
                Some(("504 Gateway Timeout", Value::Null))
            }
            "POST /settings/plugins/oracle/actions/remove" => Some((
                "422 Unprocessable Entity",
                json!({ "errors": [{ "message": "It is held", "code": "PLUGIN_ACTION_FAILED" }] }),
            )),
            _ => None,
        }
    }

    fn holds(&self, line: &str) -> bool {
        line == INSTALL && self.asks
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        if event == "worker/listen-dashboards" {
            let beds: Vec<Value> = (1..=40)
                .map(|n| json!({ "path": "beds", "title": format!("Bed {n}") }))
                .collect();
            let link = json!([{ "path": "link", "title": "Link" }]);
            return (
                json!({ "live": true, "data": {
                    "link": { "kind": "value", "value": "up" },
                    "beds": { "kind": "value", "value": 72 } },
                    "dashboards": [{ "title": "Bridge", "widgets": link },
                                   { "title": "Beds", "widgets": beds }] }),
                vec![],
            );
        }
        match event {
            "workers/listen" if self.many => (crowd(), vec![]),
            "workers/listen" => (some(), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn tells_what_a_worker_is_made_of() {
    let (stand, _) = whole(None);
    let ran = stand.run(
        &[],
        &[
            "package contents yonlendirici --kind app",
            "package contents --sort address --reverse",
            "package show @acme/hl7:Router",
            "package contents --interface @acme/net:Client",
            "package show @acme/net:tcp",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.err.contains("None of 2 apps fits"), "{ran:?}");
    let squeezed = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let told = squeezed(&ran.out);
    let at = |t: &str| told.find(t).unwrap_or_else(|| panic!("{t}: {told}"));
    assert!(
        at("@beta/net:Router app 2.0.0") < at("@acme/net:Tcp component 1.0.0"),
        "{told}"
    );
    for line in [
        "Installed: 1.0.0, 2.0.0",
        "port integer required Port",
        "host string ::",
        "key secret set",
        "in required @acme/net:Client @acme/net:Tcp, @acme/net:Udp",
        "store required @acme/db:Store @acme/db:Store",
        "spare several @acme/x:A or @acme/x:B none installed",
        "workers create --app @acme/hl7:Router --name <name>",
        "Fits: @acme/net:Client",
    ] {
        at(line);
    }
    assert!(!told.contains("made-up-key") && !ran.out.contains('\u{1b}'));
    let listed = &told[told.rfind("ADDRESS KIND").unwrap()..];
    assert!(!listed.contains("@acme/db:Store 1.0.0"), "{listed}");

    let ran = stand.run(&[], &["workers template Router"]);
    assert!(
        ran.code == 2 && ran.err.contains("@acme/hl7:Router, @beta/net:Router"),
        "{ran:?}"
    );
    let ran = stand.run(
        &[],
        &[
            "package show @acme/hl7:Nope",
            "package contents --kind app --interface @acme/net:Client",
        ],
    );
    assert_eq!(ran.code, 2, "{ran:?}");
    for told in [
        "No app or component \"@acme/hl7:Nope\" is installed",
        "goes without --kind app",
    ] {
        assert!(ran.err.contains(told), "{told}: {ran:?}");
    }
    let ran = stand.run(&["--json"], &["package contents --sort address"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    let kinds: Vec<_> = told
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["kind"])
        .collect();
    assert_eq!(
        kinds,
        ["component", "app", "component", "component", "app"],
        "{ran:?}"
    );
    let ran = stand.run(&["--json"], &["package show @acme/hl7:Router"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told["versions"][1], "2.0.0");
}

#[test]
fn begins_a_worker_of_its_app_alone() {
    let (stand, bodies) = whole(None);
    let file = File::new("template.json", "");
    let ran = stand.run(
        &["--yes"],
        &[
            &format!("workers template @acme/hl7:Router --save {}", file.told()),
            &format!("workers create {} --group Lab", file.told()),
            "workers create --app @acme/hl7:Router --name \"lab router\"",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    let made: Value = serde_json::from_str(&std::fs::read_to_string(&file.0).unwrap()).unwrap();
    assert_eq!(
        made,
        json!({ "appUri": "@acme/hl7:Router", "displayName": "Router", "values": { "port": null },
                "components": { "in": null, "store": { "uri": "@acme/db:Store" } } })
    );
    for told in [
        "/values/port: integer. Port",
        "/components/in: { \"uri\": … }, one of @acme/net:Tcp, @acme/net:Udp",
        "should be configured (/components/in)",
        "worker profile show \"lab router\" --save <file>",
    ] {
        assert!(ran.err.contains(told), "{told}: {ran:?}");
    }
    let sent = bodies.lock().unwrap().clone();
    let store = json!({ "store": { "uri": "@acme/db:Store" } });
    assert_eq!(
        sent[0].1,
        json!({ "appUri": "@acme/hl7:Router", "displayName": "Router", "group": "Lab",
                "values": { "port": null }, "components": store }),
        "an empty place is not sent"
    );
    assert_eq!(
        sent[1].1,
        json!({ "appUri": "@acme/hl7:Router", "displayName": "lab router", "values": {},
                "components": store })
    );
    /* One or the other, and a name with the app */
    let wrong = [
        "workers create",
        "workers create --app x",
        "workers create a.json --app x --name y",
        "workers create --app @acme/hl7:Router --name \" \"",
    ];
    for line in wrong {
        assert_eq!(stand.run(&[], &[line]).code, 2, "{line}");
    }
    assert_eq!(bodies.lock().unwrap().len(), 2);
}

#[test]
fn keeps_the_users() {
    let (stand, bodies) = whole(None);
    let file = File::new("password.txt", "made-up-secret\n");
    let ran = stand.run(
        &["--yes"],
        &[
            "user list --sort name",
            &format!("user add ada --role viewer --file {}", file.told()),
            &format!(
                "user set ADA --role operator --unlock --enable --password --file {}",
                file.told()
            ),
            "user remove ada",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    let told: Vec<&str> = ran.out.lines().collect();
    assert!(told[1].contains("held until 2999"), "{ran:?}");
    assert!(told[3].contains("disabled"), "{ran:?}");
    assert!(!format!("{ran:?}").contains("made-up-secret"));
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(
        sent,
        [
            (
                "POST /users".into(),
                json!({ "username": "ada", "role": "viewer", "password": "made-up-secret" })
            ),
            (
                "PATCH /user@7".into(),
                json!({ "role": "operator", "unlock": true, "disabled": false, "password": "made-up-secret" })
            ),
            ("DELETE /user@7".into(), Value::Null),
        ]
    );
    let short = File::new("short.txt", "seven77");
    for (line, code, why) in [
        ("user set ada", 2, "required"),
        ("user set ada --enable --disable", 2, "cannot be used"),
        ("user set nobody --unlock", 1, "No user \"nobody\""),
        ("user add eve --role viewer", 2, "--file <file> reads"),
        ("user remove ada", 2, "Remove the user ada (viewer)"),
        ("password", 2, "No one is there to type it"),
        (
            &format!("user add eve --role viewer --file {}", short.told()),
            2,
            "8 characters",
        ),
    ] {
        let ran = stand.run(&[], &[line]);
        assert!(ran.code == code && ran.err.contains(why), "{line}: {ran:?}");
    }
    /* What is typed where a password is not taken is not told back */
    for line in [
        "user add ada hunter2word --role viewer",
        "user set ada --password hunter2word",
        "user set ada --password=hunter2word",
        "user set --password hunter2word",
        "user set --password hunter2word --unlock",
        "password hunter2word",
        "console pair hunter2word",
        "console pair --code=hunter2word",
    ] {
        let ran = stand.run(&[], &[line]);
        assert_eq!(ran.code, 2, "{line}");
        assert!(!format!("{ran:?}").contains("hunter2"), "{line}: {ran:?}");
        assert!(ran.err.contains("not typed on the command"), "{ran:?}");
    }
    assert_eq!(bodies.lock().unwrap().len(), 3);
}

fn not_fresh() -> Option<(&'static str, &'static str, Value)> {
    let details = json!({ "name": "lab-1", "keptWorkers": 4, "keptSettings": true, "workers": 2,
                          "values": { "variables": 1, "secrets": 0 } });
    let error =
        json!({ "message": "It has workers", "code": "HOST_NOT_FRESH", "details": details });
    Some((
        "POST /console/pair",
        "409 Conflict",
        json!({ "errors": [error] }),
    ))
}

#[test]
fn pairs_with_console_and_replaces_nothing_unasked() {
    let code = File::new("code.txt", "AB-12\n");
    let pair = format!("console pair --file {}", code.told());
    let (stand, bodies) = whole(None);
    let ran = stand.run(&[], &[&pair, "console show"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("Paired as lab-1") && ran.out.contains("ab:cd"),
        "{ran:?}"
    );
    assert!(!format!("{ran:?}").contains("AB-12"));
    let first = ("POST /console/pair".to_owned(), json!({ "code": "AB-12" }));
    assert_eq!(*bodies.lock().unwrap(), std::slice::from_ref(&first));

    /* `--yes` does not speak of what is replaced */
    let (stand, bodies) = whole(not_fresh());
    let ran = stand.run(&["--yes"], &[&pair]);
    assert!(
        ran.code == 2 && ran.err.contains("--replace agrees"),
        "{ran:?}"
    );
    let lost = "Console keeps 4 workers and settings of lab-1. Put them in place of what is here: \
                2 workers, 1 variable?";
    assert!(ran.err.contains(lost), "{ran:?}");
    assert_eq!(*bodies.lock().unwrap(), std::slice::from_ref(&first));

    let (stand, bodies) = whole(not_fresh());
    let ran = stand.run(&[], &[&format!("{pair} --replace")]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let then = json!({ "code": "AB-12", "replace": true });
    assert_eq!(
        *bodies.lock().unwrap(),
        [first.clone(), (first.0.clone(), then)]
    );

    /* Whether it went through is not known: not sent again */
    let gone = ("POST /console/pair", "502 Bad Gateway", Value::Null);
    let (stand, bodies) = whole(Some(gone));
    assert_eq!(stand.run(&["--yes"], &[&pair]).code, 6);
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[test]
fn unpairs_and_forces_nothing_unasked() {
    let unreached = || {
        let error = json!({ "message": "Console is not reached", "code": "CONSOLE_UNREACHABLE" });
        let error = json!({ "errors": [error] });
        Some(("DELETE /console/pair", "422 Unprocessable Entity", error))
    };
    let (stand, bodies) = whole(None);
    let ran = stand.run(&[], &["console unpair"]);
    assert!(
        ran.code == 2 && ran.err.contains("(3 secrets)") && ran.err.contains("will not start"),
        "{ran:?}"
    );
    assert!(bodies.lock().unwrap().is_empty());
    assert_eq!(stand.run(&["--yes"], &["console unpair"]).code, 0);

    let (stand, bodies) = whole(unreached());
    let ran = stand.run(&["--yes"], &["console unpair"]);
    assert!(
        ran.code == 2 && ran.err.contains("Console goes on listing it"),
        "{ran:?}"
    );
    assert_eq!(bodies.lock().unwrap().len(), 1);
    let (stand, bodies) = whole(unreached());
    assert_eq!(stand.run(&["--yes"], &["console unpair --force"]).code, 0);
    let last = bodies.lock().unwrap().last().unwrap().0.clone();
    assert_eq!(last, "DELETE /console/pair?force=true");
}

#[test]
fn moves_the_values_to_console_as_told() {
    let of = |more: Value| {
        let mut told = json!({ "paired": true, "variables": [
            { "name": "SITE", "value": "made-up-value", "scope": "host", "usedBy": [] }],
            "secrets": [] });
        told.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        told
    };
    let clash = of(json!({ "state": "uploading", "clash": ["secrets.KEY", "vars.SITE"] }));
    let failed = of(json!({ "state": "local", "uploadError": "Too many secrets." }));
    let moved = of(json!({ "state": "console" }));
    let run = |moves: &[&Value], options: &[&str], lines: &[&str]| {
        let engine = Whole {
            moves: moves.iter().map(|m| (*m).clone()).collect(),
            ..Whole::default()
        };
        let bodies = engine.bodies.clone();
        let ran = Stand::new(engine).run(options, lines);
        let sent: Vec<Value> = bodies
            .lock()
            .unwrap()
            .iter()
            .map(|(_, b)| b.clone())
            .collect();
        (ran, sent)
    };

    let (ran, _) = run(&[&clash], &[], &["console show", "variable list"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let waits = "it has other values for KEY (secret), SITE.";
    let place =
        "Values:      variables and secrets are moving to Console, which waits for your choice\n";
    assert!(ran.out.contains(place), "{ran:?}");
    assert_eq!(ran.err.matches(waits).count(), 2, "{ran:?}");
    let (ran, _) = run(&[&clash], &["--json"], &["console show"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told["move"]["clash"][1], "vars.SITE");
    assert!(!ran.out.contains("made-up-value"), "{ran:?}");

    for (values, place) in [
        (&moved, "kept in Console, and changed there"),
        (&failed, "kept on this host: Console refused them"),
        (&of(json!({ "state": "local" })), "kept on this host\n"),
    ] {
        let (ran, _) = run(&[values], &[], &["console show"]);
        assert!(ran.out.contains(place), "{place}: {ran:?}");
        assert!(!ran.out.contains("made-up-value"), "{ran:?}");
    }

    /* What is lost is asked first */
    let (ran, sent) = run(&[&clash], &[], &["console move keep console"]);
    assert!(ran.code == 2 && ran.err.contains("lose those"), "{ran:?}");
    assert!(sent.is_empty());
    /* The names are told until the move is over, though it was chosen */
    let (ran, sent) = run(
        &[&clash, &clash, &clash, &moved],
        &["--yes"],
        &["console move keep mine"],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out
            .contains("Console keeps the variables and secrets now"),
        "{ran:?}"
    );
    assert_eq!(sent, [json!({ "keep": "mine" })]);
    let (ran, _) = run(&[&clash], &["--yes"], &["console move keep console"]);
    assert!(ran.code == 0 && ran.out.contains("not over yet"), "{ran:?}");

    let (ran, sent) = run(&[&failed, &moved], &[], &["console move retry"]);
    assert_eq!((ran.code, sent), (0, vec![json!({})]), "{ran:?}");
    let (ran, sent) = run(&[&failed], &[], &["console move retry"]);
    assert!(
        ran.code == 1 && ran.err.contains("refused them: Too many secrets"),
        "{ran:?}"
    );
    assert_eq!(sent.len(), 1);
    for (values, line, code) in [
        (&clash, "console move retry", 2),
        (&moved, "console move retry", 1),
        (&moved, "console move keep mine", 1),
    ] {
        let (ran, sent) = run(&[values], &["--yes"], &[line]);
        assert_eq!((ran.code, sent.len()), (code, 0), "{line}: {ran:?}");
    }
}

#[test]
fn tells_and_ends_what_waits_for_console() {
    let (stand, bodies) = whole(None);
    let ran = stand.run(
        &["--yes"],
        &[
            "console restore show",
            "console restore retry",
            "console restore forget \"Lab Router\"",
            "console restore forget w-abc",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "no-access",
        "failed: not readable",
        "data/replaced/1",
        "being taken back",
        "Given up: lab router (w-abc123)",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert_eq!(bodies.lock().unwrap().len(), 3);
    let ran = stand.run(&["--yes"], &["console restore forget \"done one\""]);
    assert_eq!(ran.code, 1, "one taken back is not given up: {ran:?}");
    let ran = stand.run(&[], &["console restore forget w-abc123"]);
    assert!(
        ran.code == 2 && ran.err.contains("removed from Console too"),
        "{ran:?}"
    );
    assert_eq!(bodies.lock().unwrap().len(), 3);
}

#[test]
fn runs_what_a_plugin_offers() {
    let (stand, bodies) = whole(None);
    let ran = stand.run(
        &["--yes"],
        &[
            "plugin show oracle",
            "plugin action list oracle",
            "plugin action run oracle from-file --set source=/srv/a.zip",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "Doing:       Downloading (40%)",
        "source, key, tries, check",
        "Install now: Downloads it",
        "oracle: Done",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(!format!("{ran:?}").contains("made-up-key"));
    let input = json!({ "source": "/srv/a.zip", "key": "made-up-key", "tries": 3, "check": false });
    let sent = (
        "POST /settings/plugins/oracle/actions/from-file".to_owned(),
        json!({ "input": input }),
    );
    assert_eq!(*bodies.lock().unwrap(), [sent]);
    for (options, line, code, why) in [
        (&[][..], "install", 2, "oracle: Replace what is installed?"),
        (&[], "remove", 2, "cannot easily be undone"),
        (&["--yes"], "remove", 1, "It is held"),
        (&["--yes"], "from-file", 2, "It needs source: --set"),
        (&["--yes"], "from-file --set key=x", 2, "key is a secret"),
        (&["--yes"], "instal", 1, "Did you mean install?"),
    ] {
        let ran = stand.run(options, &[&format!("plugin action run oracle {line}")]);
        assert!(ran.code == code && ran.err.contains(why), "{line}: {ran:?}");
    }
    assert_eq!(
        bodies.lock().unwrap().len(),
        2,
        "but the one that was refused"
    );
    let ran = stand.run(&[], &["plugin answer oracle"]);
    assert!(
        ran.code == 1 && ran.err.contains("asks nothing now"),
        "{ran:?}"
    );
}

#[test]
fn looks_at_an_action_whose_answer_does_not_come() {
    let engine = Whole {
        lost: true,
        ..Whole::default()
    };
    let bodies = engine.bodies.clone();
    let stand = Stand::new(engine);
    let ran = stand.run(
        &["--yes"],
        &["plugin action run oracle remove", "plugin list"],
    );
    assert_eq!(ran.code, 6, "{ran:?}");
    let why = "remove is over, and its answer did not come. oracle now: Downloading (40%)";
    assert!(ran.err.contains(why), "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), 1, "never run again");
}

#[test]
fn tells_what_a_plugin_asks_as_it_runs() {
    let (stand, bodies) = whole(None);
    let ran = stand.run(
        &["--yes"],
        &[
            "plugin action run oracle install",
            "plugin list",
            "plugin show oracle",
            "plugin answer oracle maybe",
            "plugin answer oracle accept",
            "plugin answer oracle accept --set company=Lab",
            "plugin list",
        ],
    );
    assert_eq!(ran.code, 6, "it is not known how it ended: {ran:?}");
    for told in [
        "It was begun, and may wait: oracle asks \"The license\"",
        "oracle asks: The license\n  Of another's\n  Read it: https://license.example",
        "\"maybe\" is not one of its answers: accept, decline",
        "It needs company: --set",
    ] {
        assert!(ran.err.contains(told), "{told}: {ran:?}");
    }
    assert_eq!(ran.out.matches("waits for an answer").count(), 2, "{ran:?}");
    assert!(ran.out.contains("Asks license: The license"), "{ran:?}");
    assert!(ran.out.contains("oracle: answered"), "{ran:?}");
    let answer = json!({ "id": "license", "choice": "accept", "values": { "company": "Lab" } });
    let answer = ("POST /settings/plugins/oracle/answer".to_owned(), answer);
    let install = (INSTALL.to_owned(), json!({}));
    assert_eq!(*bodies.lock().unwrap(), [install, answer]);

    /* Another answer than the suggested one takes no form. `--yes` is needed */
    let engine = Whole {
        asks: true,
        ..Whole::default()
    };
    let bodies = engine.bodies.clone();
    let stand = Stand::new(engine);
    let ran = stand.run(&[], &["plugin answer oracle"]);
    assert!(
        ran.code == 2 && ran.err.contains("one of: accept, decline"),
        "{ran:?}"
    );
    let ran = stand.run(&[], &["plugin answer oracle decline"]);
    assert!(
        ran.code == 2 && ran.err.contains("with \"Decline\""),
        "{ran:?}"
    );
    assert!(bodies.lock().unwrap().is_empty());
    assert_eq!(
        stand
            .run(&["--yes"], &["plugin answer oracle decline"])
            .code,
        0
    );
    let answer = json!({ "id": "license", "choice": "decline" });
    assert_eq!(bodies.lock().unwrap()[0].1, answer);
}

/// As `through_console::stays`, on an engine of this machine
#[test]
#[ignore = "stays for minutes, to be tried by hand"]
fn stays_here() {
    let clash = json!({ "paired": true, "state": "uploading", "variables": [
        { "name": "SITE", "value": "north", "scope": "host", "usedBy": [] }],
        "secrets": [{ "name": "KEY", "scope": "host", "usedBy": [] }],
        "clash": ["secrets.KEY", "vars.SITE"] });
    let mut moves = vec![clash; 8];
    moves.push(json!({ "paired": true, "state": "console", "variables": [], "secrets": [] }));
    let engine = Whole {
        moves,
        many: true,
        refuses: not_fresh(),
        ..Whole::default()
    };
    let bodies = engine.bodies.clone();
    let stand = Stand::new(engine);
    println!("AT {} {PASSWORD}", stand.url);
    std::thread::sleep(Duration::from_secs(
        if std::env::var_os("SB_BRIEFLY").is_some() {
            25
        } else {
            120
        },
    ));
    for (line, body) in bodies.lock().unwrap().iter() {
        println!("Sent: {line} {body}");
    }
}
