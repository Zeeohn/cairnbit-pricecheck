# Guard Price Check: a pre-trade check for AI agents that swap on Solana

Built from 13 Dec 2026 by the Cairnbit team for the Long Tail hackathon (CoinGecko API x Superteam), AI Agents track. **Data by CoinGecko API.**

AI agents now sign swaps on their own. Before an agent signs, it should know two things: is the quote fair, and is the token it is buying a trap? Guard Price Check answers both in one call. It runs as an MCP tool (`check_swap`) for any MCP agent, or as a CLI.

It compares what the quote pays with CoinGecko's market prices, and checks the bought token's liquidity, mint and freeze authority, honeypot flag, holder spread and pool age. CoinGecko and the Solana chain are read separately and must agree. The answer is one of four:

| Outcome | What the agent should do |
|---|---|
| `pass` | Checks passed. Not a promise the token is safe. Keep slippage limits on. |
| `warn` | Proceed only with a smaller size or a human's approval. |
| `cannot_verify` | Do not sign. Data was missing or the sources disagreed. |
| `block` | Do not sign. |

Every number in the answer names the endpoint it came from, so the agent's reasoning is grounded in data and a person can check it.

## What is new from 1 Dec 2026

Cairnbit existed before the hackathon: a Guard API and MCP server, in a separate private repository, that check a token on-chain and add on-chain assertions to a swap (built before 13 Dec 2026). **Everything in this repository is new, written from 13 Dec 2026, and shares no code with those parts:**

- CoinGecko onchain data in the check: market prices, market cap, total pool liquidity, last trade time, token security flags, holder concentration, GeckoTerminal score and the deepest pool.
- The quote-against-market check (the old Guard did not price anything).
- CoinGecko and the chain as two sources that must agree on the bought token's authorities and decimals.
- A new MCP tool, `check_swap`, served by this binary over stdio.
- Record and replay, so a judge can run every scenario without keys.

## Run it

You need Rust 1.88 or later and a CoinGecko API key. A free Demo key works: set `COINGECKO_PLAN=demo`.

```sh
cp .env.example .env          # then put your own key in .env; never commit it
cargo build --release

# Check selling 250 USDC for SOL (Jupiter quote fetched for you)
./target/release/pricecheck check \
  --sell EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v \
  --buy  So11111111111111111111111111111111111111112 \
  --amount 250000000

# Check a quote your agent already has (base units), as JSON
./target/release/pricecheck check --sell <mint> --buy <mint> --amount <in> --quoted-out <out> --json
```

Exit codes: 0 pass, 10 warn, 20 cannot_verify, 30 block.

### Without a key

`tests/fixtures/` holds four **synthetic** scenarios, written by hand in the shape of the documented responses. They are test data, not market data.

```sh
cargo run -- check --sell So11111111111111111111111111111111111111112 \
  --buy RugTestMint1111111111111111111111111111pump --amount 2000000000 \
  --replay tests/fixtures/sol-to-new-token-block
cargo test
```

`--record <dir>` saves live responses (never the keys) so a run can be replayed later. A replay always says so in its output.

### As an MCP tool (Claude Code example)

```sh
claude mcp add cairnbit-pricecheck -- /full/path/to/target/release/pricecheck mcp
```

Then ask the agent, for example: "Before you swap 2 SOL for <mint>, run check_swap. Don't sign on block or cannot_verify." The tool reads `COINGECKO_API_KEY` from the environment or from `.env` in the folder it starts in.

## How CoinGecko API is used

All calls use the onchain endpoints with network `solana`. The Pro host is the default (the hackathon's Analyst key); set `COINGECKO_PLAN=demo` for a free Demo key.

| Endpoint | What the check takes from it |
|---|---|
| `/onchain/simple/networks/solana/token_price/{sell},{buy}` with `include_market_cap` and `include_total_reserve_in_usd` | USD price of both tokens, to value each side of the quote; total pool liquidity, to size the trade against; market cap, to tell an issuer-run token like USDC from an unknown one; last trade time, to spot a stale price |
| `/onchain/networks/solana/tokens/{buy}/info` | `mint_authority`, `freeze_authority`, `is_honeypot`, `gt_score`, top 10 holders' share, decimals |
| `/onchain/networks/solana/tokens/{buy}/pools` | the deepest pool and when it was created |

We do not ask for the FDV fallback for market cap: an unverified token must not look established. Token names and symbols from CoinGecko are written by token creators, so they are cut to 16 plain characters and labelled untrusted before an agent sees them. Every screen of output ends with "Data by CoinGecko API".

## How Solana is used

- **Solana JSON-RPC** `getAccountInfo` (jsonParsed) reads both mint accounts from the chain: decimals, mint authority, freeze authority and token program. Decimals turn base units into values. The authorities are checked against CoinGecko's flags; if the two disagree, the answer is `cannot_verify`.
- **Jupiter** `/swap/v2/order` without a wallet returns a quote only (no transaction). An agent can pass its own quote instead.
- The tool never signs, holds keys or sends transactions. In Cairnbit, the signed swap also carries Guard's on-chain assertions (separate, not part of this entry), so a swap that pays out less than intended reverts on chain.

## Default limits

| Check | Warn | Block |
|---|---|---|
| Quote below market value | 1% | 3% (set with `--max-loss-bps` or `max_loss_bps`) |
| Quote above market value | 5% | (never blocks) |
| Trade size against total pool liquidity | 1% | 5% |
| Top 10 holders' share | 50% | 90% |
| Live mint or freeze authority | market cap of $100m or more | below $100m, or no verified market cap |
| Honeypot flag | | yes |
| GeckoTerminal score | below 30 | |
| Deepest pool age | under 24 hours | |
| Last trade | over 1 hour ago | |
| Missing data or sources disagree | | `cannot_verify` |

## Screenshots

All three are live runs on 15 Dec 2026 (CoinGecko Demo API key, public Solana RPC, keyless Jupiter quote).

**Sell 250 USDC for SOL: `warn`.** The quote is 1.00% below market value, at the warn limit, and the top 10 holders own 60% of wrapped SOL.

![Live run, USDC to SOL, warn](docs/screenshots/live-warn-usdc-to-sol.png)

**Sell 2 SOL for a pump.fun token whose pool was 55 minutes old: `block`.** The quote pays 6.55% less than market value (limit 3%). CoinGecko had no pool liquidity for it yet, and its GeckoTerminal score was 20.77.

![Live run, SOL to a new token, block](docs/screenshots/live-block-new-token.png)

**An AI agent (Claude Code) calls `check_swap` over MCP before it signs, gets `block` and tells the user not to sign.**

![Agent calling check_swap](docs/screenshots/agent-check-swap.png)

Both terminal runs were recorded with `--record` and are in `examples/live-2026-12-15/`, so you can replay them without a key:

```sh
cargo run --release -- check --sell So11111111111111111111111111111111111111112 \
  --buy 3P6Rk9NCVqkXaEQxFriz4fKUnzW8TqpZkbux91Lzpump --amount 2000000000 \
  --replay examples/live-2026-12-15/sol-to-new-token
cargo run --release -- check --sell EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v \
  --buy So11111111111111111111111111111111111111112 --amount 250000000 \
  --replay examples/live-2026-12-15/usdc-to-sol
```

A replay is checked as of the time it was recorded, and its output says it is a replay.

## Design notes

- No floats: CoinGecko's decimal strings are parsed digit by digit into fixed point with 18 decimals.
- Missing data is never a pass.
- Two dependencies: `serde_json` and `ureq` (rustls), both pinned.
- Tests run on synthetic fixtures; live runs need your own CoinGecko key.

## Licence

MIT. See `LICENSE`.
