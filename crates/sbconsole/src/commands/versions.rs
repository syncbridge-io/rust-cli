//! SyncBridge's own versions, on a host or an engine: which are kept, a newer
//! one brought, another one run
use super::Context;
use crate::cli::VersionCommand;
use sbcommon::error::{Exit, Result};
use sbcommon::pace::sleep;
use sbcommon::versions::Versions;

pub fn at_host(ctx: &Context, what: impl FnOnce(&Versions) -> Result<Exit>) -> Result<Exit> {
    let host = ctx.host()?;
    what(&Versions {
        out: &ctx.out,
        api: &host.api,
        name: &host.name,
        remote: true,
        base: host.path("/versions"),
        one: host.path("/versions/"),
        system: host.path("/system-update"),
        system_install: host.path("/system-update"),
        confirm: &|q| ctx.out.confirm(q),
        rest: &|time| {
            sleep(time * 2);
            true
        },
        stopped: || false,
    })
}

pub fn run(ctx: &Context, action: VersionCommand) -> Result<Exit> {
    at_host(ctx, |v| match action {
        VersionCommand::Shared(action) => v.run(action),
        VersionCommand::Switch { version, no_wait } => v.switch_to(&version, false, no_wait),
    })
}
