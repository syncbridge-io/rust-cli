//! SyncBridge's settings on an engine, and its plugins'
use serde_json::Value;

use super::Session;
use super::prompt::Other;
use sbcommon::api::{Api, list_of};
use sbcommon::args::SettingAction;
use sbcommon::error::{Exit, Result};
use sbcommon::output::text;
use sbcommon::secrets::ask_secret;
use sbcommon::settings::{Settings, values_of};

const SETTINGS: &str = "/settings";

/// All of them: SyncBridge's own, then its plugins'
fn all(api: &Api) -> Result<Vec<Value>> {
    let mut all = vec![];
    for section in ["general", "logging"] {
        let mut told = api.get(&format!("{SETTINGS}/{section}"))?;
        all.extend(list_of(told["settings"].take())?);
    }
    for mut plugin in api.list(&format!("{SETTINGS}/plugins"), &[])? {
        all.extend(list_of(plugin["settings"].take())?);
    }
    Ok(all)
}

/// As completion needs them
pub fn names(api: &Api) -> Vec<Other> {
    let all = all(api).unwrap_or_default();
    all.iter()
        .map(|s| Other {
            name: text(s, "key"),
            values: values_of(s),
            ..Other::default()
        })
        .collect()
}

impl Session {
    pub fn setting(&self, action: SettingAction) -> Result<Exit> {
        let settings = Settings {
            out: &self.out,
            api: &self.api,
            path: SETTINGS.into(),
            all: &|| all(&self.api),
            ask_secret: &|key| ask_secret(key, self.person),
        };
        settings.run(action)
    }
}
