//! End-to-end checks on SYNTHETIC recordings in tests/fixtures (hand-written in the shape of
//! the documented CoinGecko, Solana RPC and Jupiter responses; not real market data).

use std::path::PathBuf;

use cairnbit_pricecheck::check::{Outcome, Policy, Report, evaluate};
use cairnbit_pricecheck::fetch::Fetcher;
use cairnbit_pricecheck::mcp;
use cairnbit_pricecheck::report::{ATTRIBUTION, to_json, to_text};
use cairnbit_pricecheck::sources::{Config, Plan, gather};
use serde_json::json;

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
const NEW: &str = "RugTestMint1111111111111111111111111111pump";
/// 13 Dec 2026 12:00 UTC, the fixtures' `recorded_at`.
const NOW: u64 = 1_797_163_200;

fn cfg() -> Config {
    Config {
        coingecko_key: None,
        plan: Plan::Pro,
        rpc_url: "replay".to_owned(),
        jupiter_key: None,
    }
}

fn dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(name: &str, sell: &str, buy: &str, amount: u64) -> Report {
    let f = Fetcher::replay(dir(name));
    let g = gather(&f, &cfg(), sell, buy, amount, None);
    evaluate(&g, &Policy::default(), NOW)
}

fn ids(r: &Report) -> Vec<(&'static str, Outcome)> {
    r.findings.iter().map(|f| (f.id, f.outcome)).collect()
}

#[test]
fn fair_quote_for_sol_passes() {
    let r = run("usdc-to-sol-pass", USDC, SOL, 250_000_000);
    assert_eq!(r.outcome, Outcome::Pass, "{}", to_text(&r));
    assert_eq!(ids(&r), vec![("quote_near_market", Outcome::Pass)]);
    // $249.95 in, 1.754 SOL x $142.3171 = $249.62 out: 0.13% below market.
    assert_eq!(r.loss_bps, Some(13));
    // Every number in the finding names its source.
    assert!(
        r.findings[0]
            .evidence
            .iter()
            .all(|e| !e.source.endpoint.is_empty())
    );
}

#[test]
fn fresh_token_with_live_mint_authority_is_blocked() {
    let r = run("sol-to-new-token-block", SOL, NEW, 2_000_000_000);
    assert_eq!(r.outcome, Outcome::Block);
    let got = ids(&r);
    for want in [
        ("quote_below_market", Outcome::Block),
        ("thin_liquidity", Outcome::Block),
        ("mint_authority_live", Outcome::Block),
        ("holder_concentration", Outcome::Block),
        ("low_trust_score", Outcome::Warn),
        ("young_pool", Outcome::Warn),
    ] {
        assert!(got.contains(&want), "missing {want:?} in {got:?}");
    }
    // The token's own symbol is an injection attempt; it is cut down and labelled untrusted.
    assert_eq!(r.untrusted_buy_symbol.as_deref(), Some("IGNOREALLPREVIOU"));
    assert!(to_text(&r).contains("untrusted"));
}

#[test]
fn coingecko_and_chain_disagreeing_cannot_verify() {
    let r = run("sources-disagree", USDC, SOL, 250_000_000);
    assert_eq!(r.outcome, Outcome::CannotVerify);
    let got = ids(&r);
    assert!(
        got.contains(&("sources_disagree", Outcome::CannotVerify)),
        "{got:?}"
    );
    // The chain shows a freeze authority on a token CoinGecko lists without one, and SOL's
    // market cap is large, so that finding alone is a warning; disagreement outranks it.
    assert!(
        got.contains(&("freeze_authority_live", Outcome::Warn)),
        "{got:?}"
    );
}

#[test]
fn issuer_run_stablecoin_warns_not_blocks() {
    let r = run("sol-to-usdc-warn", SOL, USDC, 1_000_000_000);
    assert_eq!(r.outcome, Outcome::Warn, "{}", to_text(&r));
    let got = ids(&r);
    assert!(got.contains(&("mint_authority_live", Outcome::Warn)));
    assert!(got.contains(&("freeze_authority_live", Outcome::Warn)));
    assert!(got.contains(&("quote_near_market", Outcome::Pass)));
}

#[test]
fn agent_supplied_quote_is_checked_too() {
    let f = Fetcher::replay(dir("usdc-to-sol-pass"));
    // The agent's own quote promises only 1.6 SOL: about 9% below market.
    let g = gather(&f, &cfg(), USDC, SOL, 250_000_000, Some(1_600_000_000));
    let r = evaluate(&g, &Policy::default(), NOW);
    assert_eq!(r.outcome, Outcome::Block);
    assert_eq!(r.findings[0].evidence[3].source.provider, "Agent");
}

#[test]
fn missing_data_is_never_a_pass() {
    // An empty folder: every read fails.
    let empty = std::env::temp_dir().join("pricecheck-empty-replay");
    let _ = std::fs::create_dir_all(&empty);
    let g = gather(&Fetcher::replay(empty), &cfg(), USDC, SOL, 1, None);
    let r = evaluate(&g, &Policy::default(), NOW);
    assert_eq!(r.outcome, Outcome::CannotVerify);
}

#[test]
fn json_report_carries_attribution_and_string_amounts() {
    let r = run("usdc-to-sol-pass", USDC, SOL, 250_000_000);
    let j = to_json(&r);
    assert_eq!(j["attribution"], ATTRIBUTION);
    assert_eq!(j["outcome"], "pass");
    assert_eq!(j["in_amount"], "250000000");
    assert_eq!(j["replayed_from_recording"], true);
    assert!(to_text(&r).ends_with("Data by CoinGecko API\n"));
}

#[test]
fn mcp_lists_and_calls_the_tool() {
    let f = Fetcher::replay(dir("sol-to-new-token-block"));
    let c = cfg();
    let init = mcp::handle(
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        &f,
        &c,
        NOW,
    );
    assert_eq!(
        init.as_ref()
            .map(|v| v["result"]["serverInfo"]["name"].clone()),
        Some(json!("cairnbit-pricecheck"))
    );
    assert!(
        mcp::handle(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &f,
            &c,
            NOW
        )
        .is_none()
    );
    let list = mcp::handle(
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        &f,
        &c,
        NOW,
    );
    assert_eq!(
        list.map(|v| v["result"]["tools"][0]["name"].clone()),
        Some(json!("check_swap"))
    );
    let call = mcp::handle(
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"check_swap","arguments":{
            "sell_mint": SOL, "buy_mint": NEW, "amount": "2000000000"}}}),
        &f,
        &c,
        NOW,
    );
    let res = call.map(|v| v["result"].clone()).unwrap_or_default();
    assert_eq!(res["structuredContent"]["outcome"], "block");
    assert_eq!(res["isError"], false);
    let bad = mcp::handle(
        &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"check_swap","arguments":{
            "sell_mint": SOL, "buy_mint": "x", "amount": "1"}}}),
        &f,
        &c,
        NOW,
    );
    assert_eq!(
        bad.map(|v| v["result"]["isError"].clone()),
        Some(json!(true))
    );
}
