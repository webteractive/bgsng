//! bgsng's own commands: config (and, from Task 12, api, ops, auth, doctor).

use clap::{Arg, ArgMatches, Command};

use crate::config::{Config, KEYS};
use crate::ctx::Ctx;
use crate::error::{Error, Result};

use super::emit;

pub fn config_command() -> Command {
    let key = || Arg::new("key").value_parser(KEYS.to_vec()).required(true);
    Command::new("config")
        .about("Defaults for project, org and base-url (no secrets)")
        .subcommand_required(true)
        .subcommand(
            Command::new("get")
                .about("Print one key, or every set key")
                .arg(Arg::new("key").value_parser(KEYS.to_vec())),
        )
        .subcommand(
            Command::new("set")
                .about("Set a key")
                .arg(key())
                .arg(Arg::new("value").required(true)),
        )
        .subcommand(Command::new("unset").about("Remove a key").arg(key()))
}

/// Exit 1 from `get` when the key is not set, so scripts can branch on it.
pub fn config(ctx: &mut Ctx, m: &ArgMatches) -> Result<i32> {
    let path = ctx.config_path.clone();
    let mut cfg = Config::load(&path)?;
    match m.subcommand() {
        Some(("get", sub)) => match sub.get_one::<String>("key") {
            Some(key) => match cfg.get(key)? {
                Some(v) => emit(ctx, &format!("{v}\n")).map(|_| 0),
                None => Ok(1),
            },
            None => {
                let mut text = String::new();
                for key in KEYS {
                    if let Some(v) = cfg.get(key)? {
                        text.push_str(&format!("{key:<9} {v}\n"));
                    }
                }
                if text.is_empty() {
                    text = format!(
                        "Nothing set in {}. Try `bgsng config set project <name>`.\n",
                        path.display()
                    );
                }
                emit(ctx, &text).map(|_| 0)
            }
        },
        Some(("set", sub)) => {
            let key = sub.get_one::<String>("key").expect("required");
            let value = sub.get_one::<String>("value").expect("required");
            cfg.set(key, Some(value.clone()))?;
            cfg.save(&path)?;
            Ok(0)
        }
        Some(("unset", sub)) => {
            let key = sub.get_one::<String>("key").expect("required");
            cfg.set(key, None)?;
            cfg.save(&path)?;
            Ok(0)
        }
        _ => Err(Error::Usage("see `bgsng config --help`".into())),
    }
}
