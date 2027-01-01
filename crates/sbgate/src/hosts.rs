//! The hosts Console gives a person, and the way to one's engine
use std::sync::Arc;

use serde_json::Value;
use ureq::http::Method;

use crate::signin::{self, SignedIn};
use sbcommon::api::{Api, Does, encode, list_of};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::hosts::{Named, find};
use sbcommon::ids;
use sbcommon::narrow::{HostsLike, tags_of, with_column};
use sbcommon::output::{Out, text};

const MINE: &str = "/console/me/hosts";

pub fn list(out: &Out, like: &HostsLike) -> Result<Exit> {
    let hosts = given(signin::console(out)?.as_ref())?;
    let some = !hosts.is_empty();
    let hosts = like.of(out, hosts, |h| named(h).full());
    if out.json {
        out.json(&Value::Array(hosts));
        return Ok(Exit::Done);
    }
    if hosts.is_empty() {
        if !some {
            out.line("No hosts");
        }
        return Ok(Exit::Done);
    }
    let mut rows: Vec<Vec<String>> = hosts
        .iter()
        .map(|h| {
            let named = named(h);
            vec![
                ids::short(&named.id).to_owned(),
                named.full(),
                text(h, "state"),
                text(h, "version"),
                if h["online"] == true {
                    String::new()
                } else {
                    out.time(&h["lastSeenAt"])
                },
            ]
        })
        .collect();
    let mut head = vec!["ID", "HOST", "STATE", "VERSION", "LAST SEEN"];
    let tags = hosts.iter().map(tags_of).collect();
    with_column(&mut head, &mut rows, 2, "TAGS", tags);
    out.table(&head, &rows);
    Ok(Exit::Done)
}

/// The engine of the host meant, and its name in full
pub fn reach(out: &Out, said: &str) -> Result<(Api, String, Arc<SignedIn>)> {
    let console = signin::console(out)?;
    let hosts = given(&console)?;
    let known: Vec<Named> = hosts.iter().map(named).collect();
    let none = "You are given no host {} in Console (sbgate host list)";
    let at = find(&known, said, none)?;
    let (host, name) = (&known[at], known[at].full());
    if hosts[at]["online"] == false {
        return Err(Failure::new(
            Exit::NotReached,
            format!("{name} is not connected to Console at the moment"),
        ));
    }
    let path = format!(
        "/console/workspace/{}/{}/hosts/{}/connect",
        encode(&host.owner),
        encode(&host.workspace),
        encode(&host.id)
    );
    let of = console.clone();
    let api = Api::through_gate(&host.id, move || {
        /* It changes nothing: a link not taken ends by itself */
        let link = of.ask(Does::Read, Method::POST, &path, None)?;
        Ok(text(&link, "url"))
    })?;
    Ok((api, name, console))
}

fn given(console: &SignedIn) -> Result<Vec<Value>> {
    list_of(console.ask(Does::Read, Method::GET, MINE, None)?)
}

fn named(host: &Value) -> Named {
    Named {
        id: text(host, "id"),
        owner: text(host, "workspaceOwner"),
        workspace: text(host, "workspaceName"),
        name: text(host, "name"),
    }
}
