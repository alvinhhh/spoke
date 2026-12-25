//! Command line. Each command lists what it accepts and everything else is an
//! error, so a misspelled option cannot silently measure the default.
use std::{collections::BTreeMap, path::PathBuf, str::FromStr};

#[derive(Debug)]
pub struct Args {
    pub command: String,
    options: BTreeMap<&'static str, String>,
}

/// Options without a value.
const FLAGS: [&str; 3] = ["force", "json", "keep"];

fn accepted(command: &str) -> Option<&'static [&'static str]> {
    Some(match command {
        "run" => &[
            "dir",
            "out",
            "rounds",
            "samples",
            "cold-runs",
            "think-ms",
            "gap-ms",
            "keep",
            "force",
        ],
        "smoke" => &[
            "dir",
            "out",
            "per-account",
            "rounds",
            "samples",
            "cold-runs",
            "think-ms",
            "gap-ms",
            "keep",
        ],
        "ids" => &["per-account", "json"],
        "report" => &["out"],
        "help" => &[],
        // Child processes of `run` and `smoke`.
        "cell" => &[
            "store", "model", "layer", "load", "round", "samples", "think-ms", "gap-ms",
        ],
        "cold" => &["store", "model", "spawned"],
        _ => return None,
    })
}

impl Args {
    pub fn parse(raw: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut raw = raw.into_iter();
        let command = match raw.next().as_deref() {
            None | Some("-h" | "--help") => "help".to_owned(),
            Some(name) => name.to_owned(),
        };
        let accepted =
            accepted(&command).ok_or_else(|| format!("there is no command {command:?}"))?;
        let mut options = BTreeMap::new();
        while let Some(argument) = raw.next() {
            let name = argument
                .strip_prefix("--")
                .and_then(|name| accepted.iter().find(|known| **known == name))
                .ok_or_else(|| format!("{command} does not take {argument:?}"))?;
            let value = if FLAGS.contains(name) {
                String::new()
            } else {
                raw.next()
                    .filter(|value| !value.is_empty() && !value.starts_with("--"))
                    .ok_or_else(|| format!("{argument} needs a value"))?
            };
            if options.insert(*name, value).is_some() {
                return Err(format!("{argument} is given twice"));
            }
        }
        Ok(Self { command, options })
    }
    pub fn flag(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.options.get(name).map(PathBuf::from)
    }
    pub fn required(&self, name: &str) -> Result<&str, String> {
        self.options
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("{} needs --{name}", self.command))
    }
    pub fn number<T: FromStr>(&self, name: &str, default: T) -> Result<T, String> {
        self.options.get(name).map_or(Ok(default), |value| {
            value
                .parse()
                .map_err(|_| format!("--{name} needs a whole number, not {value:?}"))
        })
    }
    /// An inclusive range such as `50-150`.
    pub fn range(&self, name: &str, default: (u64, u64)) -> Result<(u64, u64), String> {
        let Some(value) = self.options.get(name) else {
            return Ok(default);
        };
        value
            .split_once('-')
            .and_then(|(low, high)| Some((low.parse().ok()?, high.parse().ok()?)))
            .filter(|(low, high)| low <= high)
            .ok_or_else(|| format!("--{name} needs a range such as 50-150, not {value:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(line: &str) -> Result<Args, String> {
        Args::parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn options_are_strict() {
        let args = parse("run --rounds 5 --gap-ms 50-150 --keep").unwrap();
        assert_eq!(args.command, "run");
        assert_eq!(args.number("rounds", 3), Ok(5));
        assert_eq!(args.number("samples", 100), Ok(100));
        assert_eq!(args.range("gap-ms", (1, 2)), Ok((50, 150)));
        assert!(args.flag("keep") && !args.flag("force"));
        assert!(args.required("out").is_err());

        for wrong in [
            "rnu",
            "run --round 5",
            "run --rounds",
            "run --rounds --keep",
            "run --rounds 5 --rounds 6",
            "run extra",
            // A benchmark always uses the full fixture, and only it can be forced.
            "run --per-account 400",
            "smoke --force",
        ] {
            assert!(parse(wrong).is_err(), "{wrong} was accepted");
        }
        assert!(
            parse("run --rounds x")
                .unwrap()
                .number("rounds", 3)
                .is_err()
        );
        for wrong in ["9", "9-", "150-50", "a-b"] {
            let args = parse(&format!("run --gap-ms {wrong}")).unwrap();
            assert!(
                args.range("gap-ms", (1, 2)).is_err(),
                "{wrong} was accepted"
            );
        }
        for help in ["", "--help", "-h", "help"] {
            assert_eq!(parse(help).unwrap().command, "help");
        }
    }
}
