//! SyncBridge's settings, where a host or an engine tells them
use std::io::{self, IsTerminal};

use super::Context;
use sbcommon::args::SettingAction;
use sbcommon::error::{Exit, Result};
use sbcommon::secrets::ask_secret;
use sbcommon::settings::Settings;

pub fn run(ctx: &Context, action: SettingAction) -> Result<Exit> {
    let host = ctx.host()?;
    let path = host.path("/settings");
    let settings = Settings {
        out: &ctx.out,
        api: &host.api,
        all: &|| host.api.list(&path, &[]),
        path: path.clone(),
        ask_secret: &|key| ask_secret(key, io::stdin().is_terminal()),
    };
    settings.run(action)
}
