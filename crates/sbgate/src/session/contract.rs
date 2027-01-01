//! Whether this sbgate and an engine understand each other. An engine tells
//! the contract it has (what `sbgate` uses of it, by a number) and the oldest
//! it still keeps; one from before the contract tells none, and has the first
use serde_json::Value;

use sbcommon::api::Api;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::update::how_to;

/// The contracts this sbgate knows. What changes in a later one is asked by
/// the engine's own number, the older way kept beside it
const OLDEST: u64 = 1;
const NEWEST: u64 = 2;

/// Asked with no sign-in: before a password is
pub fn check(api: &Api, name: &str) -> Result<()> {
    match api.get("/auth/status") {
        Ok(told) => fits(&told["payload"], OLDEST, NEWEST, name),
        Err(e) if e.exit == Exit::NotReached => Err(e),
        /* It answers, and tells none */
        Err(_) => Ok(()),
    }
}

/// A host's engine through Console's gate, which takes no one it does not
/// know: any refusal ends it here. Who one is there
pub fn greeted(api: &Api, name: &str) -> Result<Value> {
    let mut told = api.get("/auth/status")?["payload"].take();
    fits(&told, OLDEST, NEWEST, name)?;
    if !told["user"].is_object() {
        return Err(Failure::new(
            Exit::NoToken,
            format!("{name} does not take the sign-in of Console"),
        ));
    }
    Ok(told["user"].take())
}

fn fits(told: &Value, oldest: u64, newest: u64, name: &str) -> Result<()> {
    let has = told["contract"].as_u64().unwrap_or(1);
    let keeps = told["contractOldest"].as_u64().unwrap_or(1);
    if keeps > newest {
        return Err(Failure::failed(format!(
            "This sbgate ({}) is too old for the engine on {name}: `{}` installs a newer one. \
             It knows contract {newest}, the engine keeps none before {keeps}",
            env!("CARGO_PKG_VERSION"),
            how_to("sbgate")
        )));
    }
    if has < oldest {
        return Err(Failure::failed(format!(
            "The engine on {name} is too old for this sbgate ({}): update SyncBridge there, or \
             use an older sbgate. The engine has contract {has}, sbgate knows none before {oldest}",
            env!("CARGO_PKG_VERSION")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn refuses_only_what_does_not_fit() {
        let ends = |told: Value, oldest, newest| {
            let ended = fits(&told, oldest, newest, "lab");
            ended.map_err(|e| e.message).err().unwrap_or_default()
        };
        let engine = |has: u64, keeps: u64| json!({ "contract": has, "contractOldest": keeps });
        /* From before the contract, and what is no number */
        assert_eq!(ends(json!({ "initialized": true }), 1, 3), "");
        assert_eq!(ends(json!({ "contract": "x" }), 1, 1), "");
        assert_eq!(ends(engine(2, 1), 1, 3), "");
        /* Newer than sbgate knows, and still keeping what it does */
        assert_eq!(ends(engine(9, 3), 1, 3), "");
        assert_eq!(ends(json!({ "contract": 9 }), 1, 3), "");
        assert!(ends(engine(9, 4), 1, 3).contains("`sbgate upgrade` installs a newer one"));
        assert!(ends(engine(1, 1), 2, 3).contains("update SyncBridge there"));
        assert!(ends(Value::Null, 2, 3).contains("update SyncBridge there"));
    }
}
