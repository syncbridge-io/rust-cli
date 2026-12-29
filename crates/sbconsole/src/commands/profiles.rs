//! A worker's configuration, read and put in place: what the shell and the
//! prompt share, and the shell's own way to a host
use serde_json::Value;
use ureq::http::Method;

use super::Context;
use super::workers::{find_on, path_of};
use sbcommon::api::Does;
use sbcommon::args::ProfileAction;
use sbcommon::error::{Exit, Result};
use sbcommon::profiles::{changed, put, refused, show};
use sbcommon::workers::name_of;

pub fn run(ctx: &Context, action: ProfileAction) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        ProfileAction::Show { worker, save } => {
            let host = ctx.host()?;
            let w = find_on(&host, &worker)?;
            let told = host.api.get(&path_of(&host, &w, "/profile"))?;
            show(out, &name_of(&w), &told, save.as_deref(), &|q| {
                out.confirm(q)
            })
        }
        ProfileAction::Set { worker, file } => {
            let (profile, revision) = changed(&file, &worker)?;
            let host = ctx.host()?;
            let w = find_on(&host, &worker)?;
            let sent = Value::Object(profile);
            let told = host
                .api
                .call(
                    Does::Change,
                    Method::PUT,
                    &path_of(&host, &w, "/profile"),
                    &[("revision", revision)],
                    Some(&sent),
                )
                .map_err(|e| refused(e, &worker))?;
            if out.json {
                out.json(&told);
                return Ok(Exit::Done);
            }
            let now = host.api.get(&path_of(&host, &w, ""));
            put(out, &name_of(&w), &sent, &told, now.ok().as_ref());
            Ok(Exit::Done)
        }
    }
}
