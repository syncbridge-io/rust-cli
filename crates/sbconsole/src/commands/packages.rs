use super::Context;
use crate::cli::PackageAction;
use sbcommon::error::{Exit, Result};
use sbcommon::look;
use sbcommon::pace::sleep;
use sbcommon::packages::{Place, install, is_name, list, plan, remove, wanted};

pub fn run(ctx: &Context, action: PackageAction) -> Result<Exit> {
    let out = &ctx.out;
    if let PackageAction::Remove(args) = &action {
        is_name(&args.package)?;
    }
    let host = ctx.host()?;
    let place = Place {
        api: &host.api,
        name: &host.name,
        list: host.path("/packages"),
        plan: host.path("/packages/plan"),
        install: host.path("/packages"),
        job: host.path("/installs/"),
        remove: host.path("/packages/remove"),
        confirm: &|q| out.confirm(q),
        rest: &|time| {
            sleep(time);
            true
        },
    };
    match action {
        PackageAction::List(like) => list(out, &place, &like, None, look::width()),
        PackageAction::Install(args) => {
            let what = wanted(&args.package);
            if args.how.plan {
                plan(out, &place, &what)
            } else {
                install(out, &place, &what, args.how.no_wait)
            }
        }
        PackageAction::Remove(args) => remove(out, &place, &args),
    }
}
