//! Guard Price Check (Long Tail hackathon, built from 13 Dec 2026).
//!
//! Before an AI agent signs a Solana swap, compare what the quote pays with CoinGecko's
//! market prices, and check the bought token's liquidity, authorities, honeypot flag,
//! holder spread and pool age. CoinGecko and the chain are read separately and must agree.
//! The result is pass, warn, cannot_verify or block, with every number traced to its source.
//!
//! - [`fixed`]: decimal parsing and USD maths with no floats.
//! - [`sources`]: CoinGecko, Solana RPC and Jupiter reads, and their parsing.
//! - [`check`]: the checks (pure).
//! - [`report`]: text and JSON output with CoinGecko attribution.
//! - [`mcp`]: the `check_swap` tool for MCP agents, on stdio.
//! - [`fetch`]: HTTP with record and replay.

pub mod check;
pub mod fetch;
pub mod fixed;
pub mod mcp;
pub mod report;
pub mod sources;
pub mod time;
