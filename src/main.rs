//! `pricecheck`: the CLI and the MCP server.
//!
//! ```text
//! pricecheck check --sell <mint> --buy <mint> --amount <base units>
//!                  [--quoted-out <base units>] [--max-loss-bps N] [--json]
//!                  [--replay DIR | --record DIR]
//! pricecheck mcp   [--replay DIR | --record DIR]
//! ```
//!
//! Settings come from the environment, or from a `.env` file in the current folder:
//! `COINGECKO_API_KEY`, `COINGECKO_PLAN` (`pro`, the default, or `demo`), `SOLANA_RPC_URL`
//! (default: the public mainnet endpoint), `JUPITER_API_KEY` (optional).
//!
//! Exit codes for `check`: 0 pass, 10 warn, 20 cannot_verify, 30 block, 2 usage error.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use cairnbit_pricecheck::check::{Outcome, Policy, evaluate};
use cairnbit_pricecheck::fetch::Fetcher;
use cairnbit_pricecheck::mcp;
use cairnbit_pricecheck::report::{to_json, to_text};
use cairnbit_pricecheck::sources::{Config, Plan, gather, is_address};
use cairnbit_pricecheck::time::now;

const USAGE: &str = "usage:
  pricecheck check --sell <mint> --buy <mint> --amount <base units> [--quoted-out <base units>] [--max-loss-bps N] [--json] [--replay DIR | --record DIR]
  pricecheck mcp [--replay DIR | --record DIR]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("{msg}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let (cmd, rest) = args.split_first().ok_or("missing command")?;
    let flags = parse_flags(rest)?;
    let env = Env::load();
    let cfg = Config {
        coingecko_key: env.get("COINGECKO_API_KEY"),
        plan: match env.get("COINGECKO_PLAN").as_deref() {
            None | Some("pro") => Plan::Pro,
            Some("demo") => Plan::Demo,
            Some(_) => return Err("COINGECKO_PLAN must be pro or demo".to_owned()),
        },
        rpc_url: env
            .get("SOLANA_RPC_URL")
            .unwrap_or_else(|| "https://api.mainnet-beta.solana.com".to_owned()),
        jupiter_key: env.get("JUPITER_API_KEY"),
    };
    // A replay is checked as of the time it was recorded, so ages and staleness stay true.
    let mut at = now();
    let fetcher = match (flags.get("replay"), flags.get("record")) {
        (Some(_), Some(_)) => return Err("use --replay or --record, not both".to_owned()),
        (Some(dir), None) => {
            let meta =
                std::fs::read_to_string(PathBuf::from(dir).join("meta.json")).unwrap_or_default();
            if let Some(t) = serde_json::from_str::<serde_json::Value>(&meta)
                .ok()
                .and_then(|m| m["recorded_at"].as_u64())
            {
                at = t;
            }
            Fetcher::replay(PathBuf::from(dir))
        }
        (None, rec) => {
            if cfg.coingecko_key.is_none() {
                return Err("COINGECKO_API_KEY is not set (see .env.example), or use --replay with a recording".to_owned());
            }
            if let Some(dir) = rec {
                let _ = std::fs::create_dir_all(dir);
                let meta = serde_json::json!({ "recorded_at": at, "note": "Live responses recorded by pricecheck --record. API keys are not stored." });
                let _ = std::fs::write(PathBuf::from(dir).join("meta.json"), meta.to_string());
            }
            Fetcher::live(rec.map(PathBuf::from))
        }
    };

    match cmd.as_str() {
        "mcp" => {
            mcp::serve(&fetcher, &cfg, at).map_err(|e| format!("stdio error: {e}"))?;
            Ok(ExitCode::SUCCESS)
        }
        "check" => {
            let sell = flags.get("sell").ok_or("--sell is required")?;
            let buy = flags.get("buy").ok_or("--buy is required")?;
            if !is_address(sell) || !is_address(buy) || sell == buy {
                return Err(
                    "--sell and --buy must be two different Solana mint addresses".to_owned(),
                );
            }
            let amount: u64 = flags
                .get("amount")
                .ok_or("--amount is required")?
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("--amount must be a positive integer in base units")?;
            let quoted = match flags.get("quoted-out") {
                Some(v) => Some(
                    v.parse::<u64>()
                        .map_err(|_| "--quoted-out must be an integer")?,
                ),
                None => None,
            };
            let mut policy = Policy::default();
            if let Some(v) = flags.get("max-loss-bps") {
                let m: i128 = v
                    .parse()
                    .ok()
                    .filter(|m| (1..=5000).contains(m))
                    .ok_or("--max-loss-bps must be 1 to 5000")?;
                policy.block_loss_bps = m;
                policy.warn_loss_bps = policy.warn_loss_bps.min(m);
            }
            let g = gather(&fetcher, &cfg, sell, buy, amount, quoted);
            let report = evaluate(&g, &policy, at);
            if flags.contains_key("json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&to_json(&report)).unwrap_or_default()
                );
            } else {
                print!("{}", to_text(&report));
            }
            Ok(ExitCode::from(match report.outcome {
                Outcome::Pass => 0,
                Outcome::Warn => 10,
                Outcome::CannotVerify => 20,
                Outcome::Block => 30,
            }))
        }
        other => Err(format!("unknown command {other}")),
    }
}

fn parse_flags(rest: &[String]) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let name = a
            .strip_prefix("--")
            .ok_or_else(|| format!("unexpected argument {a}"))?;
        if name == "json" {
            out.insert(name.to_owned(), String::new());
            continue;
        }
        let v = it.next().ok_or_else(|| format!("--{name} needs a value"))?;
        out.insert(name.to_owned(), v.clone());
    }
    Ok(out)
}

/// Environment first, then `.env` in the current folder. Values are never printed.
struct Env(HashMap<String, String>);

impl Env {
    fn load() -> Self {
        let mut file = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(".env") {
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        file.insert(k.trim().to_owned(), v.to_owned());
                    }
                }
            }
        }
        Self(file)
    }

    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| self.0.get(key).cloned())
    }
}
