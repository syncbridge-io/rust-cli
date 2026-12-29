use serde_json::Value;

use crate::tokens::api;
use sbcommon::api::{Api, encode};
use sbcommon::error::{Failure, Result};
use sbcommon::hosts::{Named, find};
use sbcommon::keep::variable;
use sbcommon::output::{Out, text};
pub mod hosts;
pub mod logs;
pub mod packages;
pub mod profiles;
pub mod settings;
pub mod system;
pub mod tokens;
pub mod values;
pub mod versions;
pub mod workers;
pub mod workspaces;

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
    pub id: String,
    /// Its workspace's id
    pub workspace: String,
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
        /* Told by a part of its id: which one it is, is seen */
        let seen = told.is_some_and(|said| {
            let said = said.trim().to_lowercase();
            name.to_lowercase().ends_with(&said) || text(found, "id").to_lowercase() == said
        });
        if !seen && !self.out.json {
            self.out.note(&format!("Host: {name}"));
        }
        let id = text(found, "id");
        let workspace = text(&found["workspace"], "id");
        Ok(Host {
            path: format!("/hosts/{}", encode(&id)),
            api,
            name,
            id,
            workspace,
        })
    }
}

/// owner/workspace/name
pub fn full_name(host: &Value) -> String {
    named(host).full()
}

pub fn named(host: &Value) -> Named {
    let workspace = &host["workspace"];
    Named {
        id: text(host, "id"),
        owner: text(workspace, "owner"),
        workspace: text(workspace, "name"),
        name: text(host, "name"),
    }
}

fn find_host<'a>(hosts: &'a [Value], said: &str) -> Result<&'a Value> {
    let known: Vec<Named> = hosts.iter().map(named).collect();
    let none = "The token reaches no host {} (sbconsole host list)";
    Ok(&hosts[find(&known, said, none)?])
}

fn only_host(hosts: &[Value]) -> Result<&Value> {
    match hosts {
        [host] => Ok(host),
        [] => Err(Failure::failed("The token reaches no host")),
        _ => Err(Failure::usage(format!(
            "Which host? The token reaches {}: --host <host> (sbconsole host list)",
            hosts.len()
        ))),
    }
}
