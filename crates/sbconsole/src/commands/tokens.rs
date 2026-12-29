use std::io::{self, BufRead, IsTerminal};

use serde_json::{Value, json};

use super::Context;
use crate::cli::TokenAction;
use crate::tokens::{Store, Tokens, checked};
use sbcommon::api::{Api, Credential, DEFAULT_URL, address};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::keep::variable;
use sbcommon::output::text;
use sbcommon::time::shown;

pub fn run(ctx: &Context, action: TokenAction) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        TokenAction::Add { name, url, stdin } => add(ctx, name, url, stdin)?,
        TokenAction::List => list(ctx)?,
        TokenAction::Show { name } => {
            if name.is_some() && ctx.token.is_some() {
                return Err(Failure::usage("The name, or --as: one of them"));
            }
            let api = crate::tokens::api(name.as_deref().or(ctx.token.as_deref()))?;
            show(ctx, &api.get("/token")?);
        }
        TokenAction::Use { name } => {
            Tokens::open()?.use_one(&name)?;
            out.tell(&format!("In use: {name}"));
        }
        TokenAction::Remove { name } => {
            Tokens::open()?.remove(&name)?;
            out.tell(&format!(
                "Forgotten here: {name}. It is still good until it ends or is revoked in Console"
            ));
        }
    }
    Ok(Exit::Done)
}

fn add(ctx: &Context, name: Option<String>, url: Option<String>, stdin: bool) -> Result<()> {
    let out = &ctx.out;
    let url = address(url.as_deref().unwrap_or(DEFAULT_URL))?;
    let mut tokens = Tokens::open()?;
    let free = |tokens: &Tokens, name: &str| {
        if name.trim().is_empty() {
            return Err(Failure::usage(
                "What is it to be kept as? sbconsole token add <name>",
            ));
        }
        if tokens.config.tokens.contains_key(name) {
            return Err(Failure::usage(format!(
                "\"{name}\" is kept already: remove it first, or give another name"
            )));
        }
        Ok(())
    };
    if let Some(name) = &name {
        free(&tokens, name)?;
    }
    let token = checked(&ask(stdin)?)?;
    let told = Api::new(url.clone(), Credential::Token(token.clone())).get("/token")?;
    let name = name.unwrap_or_else(|| text(&told, "name"));
    free(&tokens, &name)?;
    let ends = told["expiresAt"].as_str().map(str::to_owned);
    let store = tokens.add(&name, &token, &url, ends)?;
    if out.json {
        out.json(&json!({ "name": name, "url": url, "token": told }));
        return Ok(());
    }
    out.line(&format!(
        "Kept as \"{name}\", good until {}",
        out.time(&told["expiresAt"])
    ));
    if store == Store::File {
        out.note(&format!(
            "Not in a keychain: in {}, which your user alone reads",
            tokens.secrets_file().display()
        ));
    }
    if tokens.config.current.as_deref() != Some(name.as_str()) {
        out.line(&format!(
            "To use it from now on: sbconsole token use \"{name}\""
        ));
    }
    Ok(())
}

fn ask(stdin: bool) -> Result<String> {
    if stdin {
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| Failure::failed(format!("Standard input: {e}")))?;
        return Ok(line);
    }
    if !io::stdin().is_terminal() {
        return Err(Failure::usage(
            "No one is there to type the token: --stdin reads it, SYNCBRIDGE_TOKEN needs none kept",
        ));
    }
    rpassword::prompt_password("Access token (not shown): ")
        .map_err(|e| Failure::failed(format!("The terminal: {e}")))
}

fn list(ctx: &Context) -> Result<()> {
    let out = &ctx.out;
    let Tokens { config, .. } = Tokens::open()?;
    let in_use = |name: &str| config.current.as_deref() == Some(name);
    if out.json {
        let all: Vec<Value> = config
            .tokens
            .iter()
            .map(|(name, t)| {
                json!({ "name": name, "url": t.url, "expiresAt": t.expires_at, "inUse": in_use(name) })
            })
            .collect();
        out.json(&json!(all));
        return Ok(());
    }
    if config.tokens.is_empty() {
        out.line("No tokens");
    }
    let rows: Vec<Vec<String>> = config
        .tokens
        .iter()
        .map(|(name, t)| {
            vec![
                name.clone(),
                t.expires_at
                    .as_deref()
                    .map_or(String::new(), |e| shown(e, out.utc)),
                t.url.clone(),
                if in_use(name) {
                    "in use".into()
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    if !rows.is_empty() {
        out.table(&["NAME", "ENDS", "ADDRESS", ""], &rows);
    }
    if variable("SYNCBRIDGE_TOKEN").is_some() {
        out.note("SYNCBRIDGE_TOKEN is set: it is used, none of these");
    }
    Ok(())
}

fn show(ctx: &Context, token: &Value) {
    let out = &ctx.out;
    if out.json {
        return out.json(token);
    }
    let words = |v: &Value| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    out.fields(&[
        ("Name", text(token, "name")),
        ("Owner", text(token, "username")),
        ("Ends", out.time(&token["expiresAt"])),
        ("Reaches", text(token, "scope")),
        ("Given", words(&token["permissions"])),
    ]);
    for kind in ["organizations", "workspaces", "hosts"] {
        for place in token[kind].as_array().into_iter().flatten() {
            let may = words(&place["permissions"]);
            let may = if may.is_empty() {
                "nothing now".to_owned()
            } else {
                may
            };
            let owner = text(place, "owner");
            let owner = if owner.is_empty() { owner } else { owner + "/" };
            out.line(&format!(
                "  {} {owner}{}: {may}",
                kind.trim_end_matches('s'),
                text(place, "name")
            ));
        }
    }
}
