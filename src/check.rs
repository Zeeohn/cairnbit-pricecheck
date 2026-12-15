//! The checks. Pure: takes what was gathered, returns findings and one outcome.
//!
//! Rules carried over from Cairnbit Guard:
//! - Missing or disagreeing data is `CannotVerify`, never `Pass`.
//! - "Checks passed" is never "safe". The outcome is evidence for the agent, not a promise.
//! - Every finding lists the numbers it rests on and the endpoint each number came from.

use crate::fixed::{Fixed, bps_str};
use crate::sources::{ChainMint, Flag, Gathered, Market, Source, TokenInfo};

/// What the agent should do. Ordered from mildest to strictest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// Every check ran and passed.
    Pass,
    /// Go ahead only with care: smaller size, or a human's yes.
    Warn,
    /// Data was missing or sources disagreed. Do not sign; retry or ask a human.
    CannotVerify,
    /// Do not sign.
    Block,
}

impl Outcome {
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::CannotVerify => "cannot_verify",
            Self::Block => "block",
        }
    }

    /// The instruction an agent gets with the outcome.
    #[must_use]
    pub const fn advice(self) -> &'static str {
        match self {
            Self::Pass => {
                "Checks passed. This is not a promise the token is safe; keep on-chain slippage and Guard assertions on."
            }
            Self::Warn => "Proceed only with a smaller size or a human's approval.",
            Self::CannotVerify => {
                "Do not sign. The data needed for this check was missing or the sources disagreed. Retry, or ask a human."
            }
            Self::Block => "Do not sign this swap.",
        }
    }
}

/// One number a finding rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub label: String,
    pub value: String,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Stable identifier for agents and logs.
    pub id: &'static str,
    pub outcome: Outcome,
    pub detail: String,
    pub evidence: Vec<Evidence>,
}

/// Limits. Defaults are deliberately conservative for an agent acting alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Quote worth less than the market by this much: warn.
    pub warn_loss_bps: i128,
    /// Quote worth less than the market by this much: block.
    pub block_loss_bps: i128,
    /// Quote worth more than the market by this much: warn (stale price or odd route).
    pub warn_gain_bps: i128,
    /// Trade size as a share of the bought token's total liquidity: warn, block.
    pub warn_liquidity_bps: u128,
    pub block_liquidity_bps: u128,
    /// Top 10 holders' share: warn, block.
    pub warn_top10_bps: u128,
    pub block_top10_bps: u128,
    /// Below this GeckoTerminal score (times 100): warn.
    pub warn_gt_score_x100: u128,
    /// A live mint or freeze authority blocks, unless the token's market cap is at least
    /// this (issuer-run tokens such as USDC keep both), in which case it warns.
    pub established_mcap_usd: Fixed,
    /// Deepest pool younger than this: warn.
    pub young_pool_secs: u64,
    /// Last trade older than this: warn.
    pub stale_trade_secs: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            warn_loss_bps: 100,
            block_loss_bps: 300,
            warn_gain_bps: 500,
            warn_liquidity_bps: 100,
            block_liquidity_bps: 500,
            warn_top10_bps: 5_000,
            block_top10_bps: 9_000,
            warn_gt_score_x100: 3_000,
            established_mcap_usd: Fixed::from_int(100_000_000),
            young_pool_secs: 24 * 3_600,
            stale_trade_secs: 3_600,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    pub outcome: Outcome,
    pub findings: Vec<Finding>,
    pub sell_mint: String,
    pub buy_mint: String,
    pub in_amount: Option<u64>,
    pub out_amount: Option<u64>,
    pub value_in_usd: Option<Fixed>,
    pub value_out_usd: Option<Fixed>,
    pub loss_bps: Option<i128>,
    pub untrusted_buy_symbol: Option<String>,
    pub checked_at: u64,
    pub replayed: bool,
}

struct Ctx<'a> {
    g: &'a Gathered,
    p: &'a Policy,
    out: Vec<Finding>,
}

impl Ctx<'_> {
    fn add(&mut self, id: &'static str, outcome: Outcome, detail: String, evidence: Vec<Evidence>) {
        self.out.push(Finding {
            id,
            outcome,
            detail,
            evidence,
        });
    }

    fn ev(label: &str, value: String, source: &Source) -> Evidence {
        Evidence {
            label: label.to_owned(),
            value,
            source: source.clone(),
        }
    }

    fn chain_src(mint: &str) -> Source {
        Source {
            provider: "Solana RPC",
            endpoint: format!("getAccountInfo {}", short(mint)),
        }
    }
}

/// Run every check.
#[must_use]
pub fn evaluate(g: &Gathered, p: &Policy, now: u64) -> Report {
    let mut c = Ctx {
        g,
        p,
        out: Vec::new(),
    };

    // Reads that failed are findings in their own right.
    let quote = read_or(&mut c, "quote_unavailable", g.quote.as_ref());
    let sell_chain = read_or(&mut c, "sell_mint_unreadable", g.sell_chain.as_ref());
    let buy_chain = read_or(&mut c, "buy_mint_unreadable", g.buy_chain.as_ref());
    let sell_mkt = read_or(&mut c, "sell_price_unavailable", g.sell_market.as_ref());
    let buy_mkt = read_or(&mut c, "buy_price_unavailable", g.buy_market.as_ref());
    let info = read_or(&mut c, "token_info_unavailable", g.buy_info.as_ref());
    let pool = read_or(&mut c, "pools_unavailable", g.buy_pool.as_ref()).and_then(Option::as_ref);

    // 1. Quote against the market.
    let mut values = (None, None, None);
    if let (Some(q), Some(sc), Some(bc), Some(sm), Some(bm)) =
        (quote, sell_chain, buy_chain, sell_mkt, buy_mkt)
    {
        values = price_gap(&mut c, q, sc, bc, sm, bm);
    }

    // 2. Liquidity for the trade's size.
    if let (Some(v_in), Some(bm)) = (values.0, buy_mkt) {
        liquidity(&mut c, v_in, bm);
    }

    // 3. Market price freshness.
    if let Some(bm) = buy_mkt
        && let Some(t) = bm.last_trade_unix
    {
        let age = now.saturating_sub(t);
        if age > p.stale_trade_secs {
            c.add(
                "stale_market_price",
                Outcome::Warn,
                format!(
                    "The last trade CoinGecko saw for the bought token was {} ago.",
                    age_str(age)
                ),
                vec![Ctx::ev(
                    "last trade",
                    format!("{t} (unix)"),
                    &g.prices_source,
                )],
            );
        }
    }

    // 4. Security flags, from CoinGecko and from the chain.
    if let (Some(i), Some(bc)) = (info, buy_chain) {
        authorities(&mut c, i, bc, buy_mkt);
    }
    if let Some(i) = info {
        token_quality(&mut c, i);
    }

    // 5. The deepest pool's age.
    if let Some(pl) = pool
        && let Some(created) = pl.created_unix
    {
        let age = now.saturating_sub(created);
        if age < p.young_pool_secs {
            c.add(
                "young_pool",
                Outcome::Warn,
                format!(
                    "The bought token's deepest pool was created {} ago.",
                    age_str(age)
                ),
                vec![
                    Ctx::ev("pool", short(&pl.address), &g.pools_source),
                    Ctx::ev("pool created", format!("{created} (unix)"), &g.pools_source),
                ],
            );
        }
    }

    let outcome = c
        .out
        .iter()
        .map(|f| f.outcome)
        .max()
        .unwrap_or(Outcome::Pass);
    Report {
        outcome,
        findings: c.out,
        sell_mint: g.sell_mint.clone(),
        buy_mint: g.buy_mint.clone(),
        in_amount: quote.map(|q| q.in_amount),
        out_amount: quote.map(|q| q.out_amount),
        value_in_usd: values.0,
        value_out_usd: values.1,
        loss_bps: values.2,
        untrusted_buy_symbol: info.and_then(|i| i.untrusted_symbol.clone()),
        checked_at: now,
        replayed: g.replayed,
    }
}

fn read_or<'a, T>(c: &mut Ctx<'_>, id: &'static str, r: Result<&'a T, &String>) -> Option<&'a T> {
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            c.add(
                id,
                Outcome::CannotVerify,
                format!("A read this check needs failed: {e}."),
                Vec::new(),
            );
            None
        }
    }
}

fn price_gap(
    c: &mut Ctx<'_>,
    q: &crate::sources::Quote,
    sc: &ChainMint,
    bc: &ChainMint,
    sm: &Market,
    bm: &Market,
) -> (Option<Fixed>, Option<Fixed>, Option<i128>) {
    let src = c.g.prices_source.clone();
    let (Some(ps), Some(pb)) = (sm.price_usd, bm.price_usd) else {
        c.add(
            "no_market_price",
            Outcome::CannotVerify,
            "CoinGecko has no USD price for one of the tokens, so the quote cannot be compared with the market.".to_owned(),
            Vec::new(),
        );
        return (None, None, None);
    };
    let (Some(v_in), Some(v_out)) = (
        ps.value_of(q.in_amount, sc.decimals),
        pb.value_of(q.out_amount, bc.decimals),
    ) else {
        c.add(
            "value_overflow",
            Outcome::CannotVerify,
            "Amounts too large to value.".to_owned(),
            Vec::new(),
        );
        return (None, None, None);
    };
    if v_in == Fixed::ZERO {
        c.add(
            "zero_value",
            Outcome::CannotVerify,
            "The amount sold is worth $0 at market price.".to_owned(),
            Vec::new(),
        );
        return (Some(v_in), Some(v_out), None);
    }
    // Signed loss: positive when the quote gives back less than the market value sold.
    let diff =
        i128::try_from(v_in.0).unwrap_or(i128::MAX) - i128::try_from(v_out.0).unwrap_or(i128::MAX);
    let loss = diff.saturating_mul(10_000) / i128::try_from(v_in.0).unwrap_or(i128::MAX);
    let evidence = vec![
        Ctx::ev("sold token price", format!("${}", ps.display(6)), &src),
        Ctx::ev("bought token price", format!("${}", pb.display(6)), &src),
        Ctx::ev(
            "decimals sold / bought",
            format!("{} / {}", sc.decimals, bc.decimals),
            &Source {
                provider: "Solana RPC",
                endpoint: "getAccountInfo (both mints)".to_owned(),
            },
        ),
        Ctx::ev(
            "quote in / out (base units)",
            format!("{} / {}", q.in_amount, q.out_amount),
            &q.source,
        ),
        Ctx::ev(
            "value in / out",
            format!("${} / ${}", v_in.display(2), v_out.display(2)),
            &src,
        ),
    ];
    let (outcome, id, detail) = if loss >= c.p.block_loss_bps {
        (
            Outcome::Block,
            "quote_below_market",
            format!(
                "The quote returns {} less than the market value of what is sold.",
                bps_str(loss)
            ),
        )
    } else if loss >= c.p.warn_loss_bps {
        (
            Outcome::Warn,
            "quote_below_market",
            format!(
                "The quote returns {} less than the market value of what is sold.",
                bps_str(loss)
            ),
        )
    } else if -loss >= c.p.warn_gain_bps {
        (
            Outcome::Warn,
            "quote_above_market",
            format!(
                "The quote returns {} more than market value. The market price may be stale or the route unusual.",
                bps_str(-loss)
            ),
        )
    } else {
        (
            Outcome::Pass,
            "quote_near_market",
            format!(
                "The quote is within {} of market value.",
                bps_str(c.p.warn_loss_bps)
            ),
        )
    };
    c.add(id, outcome, detail, evidence);
    (Some(v_in), Some(v_out), Some(loss))
}

fn liquidity(c: &mut Ctx<'_>, v_in: Fixed, bm: &Market) {
    let src = c.g.prices_source.clone();
    let Some(reserve) = bm.total_reserve_usd else {
        c.add(
            "liquidity_unknown",
            Outcome::Warn,
            "CoinGecko reports no pool liquidity for the bought token.".to_owned(),
            Vec::new(),
        );
        return;
    };
    let Some(share) = Fixed::bps_of(v_in, reserve) else {
        c.add(
            "no_liquidity",
            Outcome::Block,
            "The bought token has $0 of pool liquidity.".to_owned(),
            Vec::new(),
        );
        return;
    };
    let ev = vec![
        Ctx::ev("trade value", format!("${}", v_in.display(2)), &src),
        Ctx::ev(
            "total pool liquidity",
            format!("${}", reserve.display(2)),
            &src,
        ),
    ];
    let pct = bps_str(i128::try_from(share).unwrap_or(i128::MAX));
    if share >= c.p.block_liquidity_bps {
        c.add(
            "thin_liquidity",
            Outcome::Block,
            format!("The trade is {pct} of all pool liquidity for the bought token."),
            ev,
        );
    } else if share >= c.p.warn_liquidity_bps {
        c.add(
            "thin_liquidity",
            Outcome::Warn,
            format!("The trade is {pct} of all pool liquidity for the bought token."),
            ev,
        );
    }
}

fn authorities(c: &mut Ctx<'_>, i: &TokenInfo, bc: &ChainMint, bm: Option<&Market>) {
    let cg = c.g.info_source.clone();
    let chain = Ctx::chain_src(&c.g.buy_mint);
    // Second source rule: CoinGecko and the chain must agree on what a verdict rests on.
    let mut disagree = Vec::new();
    for (name, flag, on_chain) in [
        (
            "mint authority",
            i.mint_authority,
            bc.mint_authority.is_some(),
        ),
        (
            "freeze authority",
            i.freeze_authority,
            bc.freeze_authority.is_some(),
        ),
    ] {
        let cg_says = match flag {
            Flag::Yes => Some(true),
            Flag::No => Some(false),
            Flag::Unknown => None,
        };
        if cg_says.is_some_and(|s| s != on_chain) {
            disagree.push(vec![
                Ctx::ev(
                    &format!("{name} (CoinGecko)"),
                    flag.as_str().to_owned(),
                    &cg,
                ),
                Ctx::ev(
                    &format!("{name} (chain)"),
                    if on_chain { "set" } else { "none" }.to_owned(),
                    &chain,
                ),
            ]);
        }
    }
    if let Some(d) = i.decimals
        && d != bc.decimals
    {
        disagree.push(vec![
            Ctx::ev("decimals (CoinGecko)", d.to_string(), &cg),
            Ctx::ev("decimals (chain)", bc.decimals.to_string(), &chain),
        ]);
    }
    if !disagree.is_empty() {
        c.add(
            "sources_disagree",
            Outcome::CannotVerify,
            "CoinGecko and the chain disagree about the bought token's mint.".to_owned(),
            disagree.concat(),
        );
    }

    // The chain is the authority on authorities.
    let established = bm
        .and_then(|m| m.market_cap_usd)
        .is_some_and(|m| m >= c.p.established_mcap_usd);
    let mcap_ev = bm.and_then(|m| m.market_cap_usd).map(|m| {
        Ctx::ev(
            "market cap",
            format!("${}", m.display(0)),
            &c.g.prices_source,
        )
    });
    for (id, what, set) in [
        (
            "mint_authority_live",
            "Someone can still mint more of the bought token",
            bc.mint_authority.is_some(),
        ),
        (
            "freeze_authority_live",
            "Someone can freeze the bought token in your wallet",
            bc.freeze_authority.is_some(),
        ),
    ] {
        if !set {
            continue;
        }
        let mut ev = vec![Ctx::ev(what, "yes".to_owned(), &chain)];
        ev.extend(mcap_ev.clone());
        if established {
            c.add(
                id,
                Outcome::Warn,
                format!("{what}. Its market cap is large, as for issuer-run tokens like USDC."),
                ev,
            );
        } else {
            c.add(
                id,
                Outcome::Block,
                format!("{what}, and it is not an established token."),
                ev,
            );
        }
    }
}

fn token_quality(c: &mut Ctx<'_>, i: &TokenInfo) {
    let cg = c.g.info_source.clone();
    if i.is_honeypot == Flag::Yes {
        c.add(
            "honeypot",
            Outcome::Block,
            "CoinGecko flags the bought token as a honeypot (it may not be sellable).".to_owned(),
            vec![Ctx::ev("is_honeypot", "yes".to_owned(), &cg)],
        );
    }
    if let Some(top) = i.top10_bps {
        let ev = vec![Ctx::ev(
            "top 10 holders' share",
            bps_str(i128::try_from(top).unwrap_or(0)),
            &cg,
        )];
        if top >= c.p.block_top10_bps {
            c.add(
                "holder_concentration",
                Outcome::Block,
                "The top 10 holders own almost all of the bought token.".to_owned(),
                ev,
            );
        } else if top >= c.p.warn_top10_bps {
            c.add(
                "holder_concentration",
                Outcome::Warn,
                "The top 10 holders own over half of the bought token.".to_owned(),
                ev,
            );
        }
    }
    if let Some(s) = i.gt_score_x100
        && s < c.p.warn_gt_score_x100
    {
        c.add(
            "low_trust_score",
            Outcome::Warn,
            "The bought token's GeckoTerminal trust score is low.".to_owned(),
            vec![Ctx::ev(
                "gt_score (0-100)",
                format!("{}.{:02}", s / 100, s % 100),
                &cg,
            )],
        );
    }
}

fn age_str(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{} days", secs / 86_400)
    } else if secs >= 3_600 {
        format!("{} hours", secs / 3_600)
    } else {
        format!("{} minutes", secs / 60)
    }
}

/// `So11…1112` style.
#[must_use]
pub fn short(addr: &str) -> String {
    if addr.len() <= 10 {
        return addr.to_owned();
    }
    format!("{}…{}", &addr[..4], &addr[addr.len() - 4..])
}
