mod common;

use common::*;
use serde_json::json;

fn stand() -> Stand {
    Stand::new(|a| {
        (a.line() == "GET /token").then(|| {
            if a.token != format!("Bearer {TOKEN}") {
                return error(401, "ACCESS_TOKEN_INVALID", "The access token is not valid");
            }
            ok(json!({
                "name": "Night checks", "username": "sam", "scope": "hosts",
                "expiresAt": "2027-01-26T09:00:00Z",
                "permissions": ["host.workers.view", "host.workers.control"],
                "hosts": [{ "id": HOST, "name": "lab-1", "workspaceId": OTHER, "permissions": ["host.workers.view"] }],
            }))
        })
    })
}

fn add(s: &Stand, args: &[&str], token: &str) -> Ran {
    let mut all = vec!["token", "add"];
    all.extend(args);
    all.extend(["--url", s.url.as_str(), "--stdin"]);
    typed(s.command(&all), token)
}

#[test]
fn keeps_a_token_and_uses_it() {
    let s = stand();
    let ran = add(&s, &["lab"], &format!("{TOKEN}\n")).code(0);
    assert!(
        ran.out
            .contains("Kept as \"lab\", good until 2027-01-26 09:00:00"),
        "{}",
        ran.out
    );
    let ran: Ran = s.command(&["host", "list"]).output().unwrap().into();
    assert!(ran.code(0).out.contains("acme/north/lab-1"));
    assert!(
        s.asked()
            .iter()
            .all(|a| a.token == format!("Bearer {TOKEN}"))
    );

    let list: Ran = s
        .command(&["token", "list", "--json"])
        .output()
        .unwrap()
        .into();
    assert_eq!(list.code(0).json()[0]["inUse"], true);
    let show: Ran = s.command(&["token", "show"]).output().unwrap().into();
    let show = show.code(0);
    assert!(
        show.out.contains("host lab-1: host.workers.view"),
        "{}",
        show.out
    );

    let gone: Ran = s
        .command(&["token", "remove", "lab"])
        .output()
        .unwrap()
        .into();
    gone.code(0);
    let secrets = std::fs::read_to_string(s.dir.path().join("sbconsole/secrets.json")).unwrap();
    assert!(!secrets.contains(TOKEN));
    let none: Ran = s.command(&["host", "list"]).output().unwrap().into();
    assert!(none.code(4).err.contains("sbconsole token add"));
}

#[test]
fn never_shows_a_token() {
    let s = stand();
    let mut all = vec![add(&s, &["lab"], TOKEN).code(0)];
    for args in [
        &["token", "list"][..],
        &["token", "list", "--json"],
        &["token", "show"],
        &["host", "list", "--json"],
        &["token", "add", TOKEN],
        &["--as", TOKEN, "host", "list"],
        &[TOKEN],
        &["host", "list", &format!("--as={TOKEN}")],
    ] {
        all.push(s.command(args).output().unwrap().into());
    }
    for ran in &all {
        assert!(
            !ran.out.contains(TOKEN) && !ran.err.contains(TOKEN),
            "{}{}",
            ran.out,
            ran.err
        );
    }
    for ran in &all[5..] {
        assert_eq!(ran.code, 2);
        assert!(ran.err.contains("Revoke that one"), "{}", ran.err);
    }
    let config = std::fs::read_to_string(s.dir.path().join("sbconsole/config.json")).unwrap();
    assert!(!config.contains(TOKEN));
}

#[cfg(unix)]
#[test]
fn keeps_the_file_to_its_user() {
    use std::os::unix::fs::PermissionsExt;
    let s = stand();
    add(&s, &["lab"], TOKEN).code(0);
    let mode = |p: &str| {
        std::fs::metadata(s.dir.path().join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(
        (mode("sbconsole"), mode("sbconsole/secrets.json")),
        (0o700, 0o600)
    );
}

#[test]
fn keeps_none_that_is_not_taken() {
    let s = stand();
    let wrong = format!("{TOKEN}x");
    add(&s, &["lab"], &wrong).code(4);
    add(&s, &["lab"], "something").code(4);
    add(&s, &["lab"], "").code(4);
    assert!(!s.dir.path().join("sbconsole").exists());
}

#[test]
fn takes_the_token_s_own_name_and_no_name_twice() {
    let s = stand();
    add(&s, &[], TOKEN).code(0);
    let again = add(&s, &[], TOKEN).code(2);
    assert!(again.err.contains("\"Night checks\" is kept already"));
    let other = add(&s, &["other"], TOKEN).code(0);
    assert!(other.out.contains("sbconsole token use \"other\""));
    let used: Ran = s
        .command(&["token", "use", "other"])
        .output()
        .unwrap()
        .into();
    used.code(0);
    let list: Ran = s
        .command(&["token", "list", "--json"])
        .output()
        .unwrap()
        .into();
    let list = list.json();
    assert_eq!(
        (&list[0]["inUse"], &list[1]["inUse"]),
        (&json!(false), &json!(true))
    );
}

#[test]
fn sends_a_kept_token_to_its_own_address_alone() {
    let (s, elsewhere) = (stand(), stand());
    add(&s, &["lab"], TOKEN).code(0);
    let ran: Ran = s
        .command(&["host", "list"])
        .env("SYNCBRIDGE_API_URL", &elsewhere.url)
        .output()
        .unwrap()
        .into();
    ran.code(0);
    assert!(elsewhere.asked().is_empty());
}

#[test]
fn follows_no_redirect() {
    let elsewhere = stand();
    let to = format!("{}/v1/hosts", elsewhere.url);
    let s = Stand::new(move |_| {
        Some(Reply {
            headers: vec![("Location".into(), to.clone())],
            ..text(302, "")
        })
    });
    s.run(&["host", "list"]).code(1);
    assert!(elsewhere.asked().is_empty());
}

#[test]
fn asks_no_one_who_is_not_there() {
    let s = stand();
    let ran: Ran = s.command(&["token", "add", "lab"]).output().unwrap().into();
    assert!(ran.code(2).err.contains("--stdin"));
    let both = s.run(&["--as", "lab", "host", "list"]).code(2);
    assert!(both.err.contains("SYNCBRIDGE_TOKEN"));
}
