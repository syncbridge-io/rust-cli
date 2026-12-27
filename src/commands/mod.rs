pub mod hosts;
pub mod logs;
pub mod packages;
pub mod tokens;
pub mod workers;

use serde_json::Value;

use crate::api::{Api, encode};
use crate::error::{Failure, Result};
use crate::output::{Out, text};
use crate::tokens::{api, variable};

pub struct Context {
    pub out: Out,
    pub host: Option<String>,
    pub token: Option<String>,
}

/// The host a command is for, with what asks it
pub struct Host {
    pub api: Api,
    /// owner/workspace/name
    pub name: String,
    path: String,
}

impl Host {
    /// The path of what is the host's
    pub fn path(&self, sub: &str) -> String {
        format!("{}{sub}", self.path)
    }
}

impl Context {
    pub fn api(&self) -> Result<Api> {
        api(self.token.as_deref())
    }

    pub fn host(&self) -> Result<Host> {
        let api = self.api()?;
        let hosts = api.list("/hosts", &[])?;
        let told = self.host.clone().or_else(|| variable("SYNCBRIDGE_HOST"));
        let found = match &told {
            Some(said) => find_host(&hosts, said)?,
            None => only_host(&hosts)?,
        };
        let name = full_name(found);
        if told.is_none() && !self.out.json {
            self.out.note(&format!("Host: {name}"));
        }
        let path = format!("/hosts/{}", encode(&text(found, "id")));
        Ok(Host { api, name, path })
    }
}

/// owner/workspace/name
pub fn full_name(host: &Value) -> String {
    let workspace = &host["workspace"];
    [
        text(workspace, "owner"),
        text(workspace, "name"),
        text(host, "name"),
    ]
    .join("/")
}

/// By its id, or by its name in any of its three forms: never by a part of
/// it, and never one of several
fn find_host<'a>(hosts: &'a [Value], said: &str) -> Result<&'a Value> {
    let same = |a: &str| a.to_lowercase() == said.to_lowercase();
    if let Some(host) = hosts.iter().find(|h| same(&text(h, "id"))) {
        return Ok(host);
    }
    let named: Vec<_> = hosts
        .iter()
        .filter(|h| {
            let full = full_name(h);
            let short = full.split_once('/').map_or("", |(_, rest)| rest);
            same(&text(h, "name")) || same(&full) || same(short)
        })
        .collect();
    match named[..] {
        [host] => Ok(host),
        [] => Err(Failure::failed(format!(
            "The token reaches no host \"{said}\" (sbgate hosts)"
        ))),
        _ => Err(Failure::usage(format!(
            "{} hosts are named \"{said}\". Give one of:{}",
            named.len(),
            listed(&named, |h| format!("{}  {}", full_name(h), text(h, "id")))
        ))),
    }
}

fn only_host(hosts: &[Value]) -> Result<&Value> {
    match hosts {
        [host] => Ok(host),
        [] => Err(Failure::failed("The token reaches no host")),
        _ => Err(Failure::usage(format!(
            "Which host? The token reaches {}: --host <host> (sbgate hosts)",
            hosts.len()
        ))),
    }
}

pub fn listed<T>(items: &[T], line: impl Fn(&T) -> String) -> String {
    items.iter().map(|i| format!("\n  {}", line(i))).collect()
}
