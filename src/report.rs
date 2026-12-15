//! The report as text (people, agents) and JSON (programs, MCP structured content).

use serde_json::{Value, json};

use crate::check::{Report, short};

/// Required wherever CoinGecko data is shown (hackathon rules and CoinGecko attribution guide).
pub const ATTRIBUTION: &str = "Data by CoinGecko API";

#[must_use]
pub fn to_json(r: &Report) -> Value {
    json!({
        "outcome": r.outcome.id(),
        "advice": r.outcome.advice(),
        "sell_mint": r.sell_mint,
        "buy_mint": r.buy_mint,
        // u64 and USD values as strings: JavaScript loses precision above 2^53.
        "in_amount": r.in_amount.map(|v| v.to_string()),
        "out_amount": r.out_amount.map(|v| v.to_string()),
        "value_in_usd": r.value_in_usd.map(|v| v.display(6)),
        "value_out_usd": r.value_out_usd.map(|v| v.display(6)),
        "quote_vs_market_loss_bps": r.loss_bps.map(|v| v.to_string()),
        "findings": r.findings.iter().map(|f| json!({
            "id": f.id,
            "outcome": f.outcome.id(),
            "detail": f.detail,
            "evidence": f.evidence.iter().map(|e| json!({
                "label": e.label, "value": e.value,
                "source": { "provider": e.source.provider, "endpoint": e.source.endpoint },
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        // Token text is untrusted: cleaned to 16 plain characters and flagged as such.
        "untrusted_labels": { "buy_symbol": r.untrusted_buy_symbol },
        "checked_at": r.checked_at,
        "replayed_from_recording": r.replayed,
        "attribution": ATTRIBUTION,
    })
}

#[must_use]
pub fn to_text(r: &Report) -> String {
    let mut s = String::new();
    let head = match r.outcome {
        crate::check::Outcome::Pass => "PASS",
        crate::check::Outcome::Warn => "WARN",
        crate::check::Outcome::CannotVerify => "CANNOT VERIFY",
        crate::check::Outcome::Block => "BLOCK",
    };
    s.push_str(&format!(
        "Guard Price Check: {head}\n{}\n",
        r.outcome.advice()
    ));
    let sym = r
        .untrusted_buy_symbol
        .as_deref()
        .map(|x| format!(" (token's own symbol, untrusted: \"{x}\")"))
        .unwrap_or_default();
    s.push_str(&format!(
        "Sell {} -> buy {}{sym}\n",
        short(&r.sell_mint),
        short(&r.buy_mint)
    ));
    if let (Some(a), Some(b)) = (r.value_in_usd, r.value_out_usd) {
        s.push_str(&format!(
            "Market value in ${} / out ${}\n",
            a.display(2),
            b.display(2)
        ));
    }
    if r.replayed {
        s.push_str("Note: replayed from a saved recording, not live data.\n");
    }
    s.push('\n');
    for f in &r.findings {
        s.push_str(&format!("[{}] {}: {}\n", f.outcome.id(), f.id, f.detail));
        for e in &f.evidence {
            s.push_str(&format!("    {}: {}  ({})\n", e.label, e.value, e.source));
        }
    }
    s.push_str(&format!("\n{ATTRIBUTION}\n"));
    s
}
