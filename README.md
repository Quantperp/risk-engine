# Quantperp Risk Engine

Quantperp Risk Engine is a Rust library for long and short positions on a trader’s performance. It calculates payout reserves, checks liquidation eligibility and computes USDC payouts.

In the [worked example](MECHANICS.md#example), the trader’s index rises from 100 to 110. A long with 1,000 USDC of remaining margin pays out **1,070 USDC**. The exit uses the lower of the current index and its average, then accounts for price impact and fees.

[Quick start](#quick-start) · [Verify](#verify) · [Margin and settlement](MECHANICS.md) · [Tests and coverage](#tests-and-coverage)

## Architecture

```mermaid
flowchart LR
  data["Two signed reports"]
  subgraph rust["Rust risk engine"]
    marks["Signatures, freshness and marks"]
    entry["Entry and reserve checks"]
    health["Position health"]
    close["Fill and fees"]
    ledger["Settlement"]
  end
  data --> marks
  marks -->|Liquidation mark| entry
  borrow["Cumulative borrow indices"] --> health
  borrow --> close
  marks -->|Liquidation mark| health
  marks -->|Exit mark| close
  health -->|Below maintenance| ledger
  close --> ledger
  entry --> opened["Position and reserved funds"]
  ledger --> result["Payout and updated pool"]
```

### Position lifecycle

1. **Entry.** Each position has isolated margin. The engine accepts an order only if the pool can cover existing claims, the new [payout reserve](MECHANICS.md#margin-and-reserves) and any referral fees.
2. **Valuation.** For a long, the lower of the current and average readings sets the exit reference. The higher reading sets the liquidation reference. A short reverses the two.
3. **Liquidation.** A position qualifies for liquidation only when equity falls below maintenance margin. At equality it stays open.
4. **Settlement.** Order size and the imbalance between longs and shorts determine price impact. The engine calculates the fill, deducts fees and releases the reserve for the closed portion.

### Configurable market controls

| Control | Rule |
| --- | --- |
| [Guarded entry](MECHANICS.md#guarded-entry) | Require two distinct signing keys and source IDs. Check report freshness and the gap between the index and its average. |
| Net open interest | If the resulting imbalance exceeds the limit, the entry must reduce it. The limit applies only to entries. |
| [Borrow fee](MECHANICS.md#borrow-fee) | Two cumulative indices track borrowing across book changes. Only the larger side pays the pool. |
| [Marked maintenance](MECHANICS.md#liquidation) | Use the larger of remaining notional and current absolute exposure to calculate required margin. |
| [Self-close](MECHANICS.md#pending-orders) | After the configured delay (1–300 seconds), a pending close becomes eligible for the normal fill checks. |

[GuardedMarket](src/market.rs) updates borrowing without scanning individual accounts. Each health check includes fees accrued since the position’s last settlement.

## Standalone results

| Check | Result |
| --- | --- |
| Rust tests | 18 arithmetic tests and 29 position tests passed |
| Close calculations | One position test replayed all 4,000 [reference cases](tests/close-vectors.csv) |
| Lean proofs | 15 [arithmetic theorems](lean/Quantperp/Proofs.lean) and 20 [risk theorems](lean/Quantperp/Risk.lean) checked |
| Rust and Lean comparison | All 204,802 sampled calls agreed |

## Verify

| Component | What it checks |
| --- | --- |
| [Oracle](src/oracle.rs) | Ed25519 signatures bound to the market, source, slot, timestamps, paired prices and trade state |
| [Position logic](src/lib.rs) | Reading age, side limits, available reserves, fees and maintenance margin |
| [Settlement](src/settlement.rs) | Agreement between readings, order timing, payouts and funds available for withdrawal |
| [Lean model](lean/Quantperp/Proofs.lean) | Payout bounds and conservation of funds |
| [Comparison tool](lean/Check.lean) | Whether the Lean calculations match the supplied Rust outputs |

**Data integrity.** Signatures authenticate the reports. Operators must verify upstream independence. The host application must authenticate users and commit transfers and ledger updates atomically.

**Proof coverage.** Given sufficient starting reserves, Lean proves that a sequence of modeled closes preserves coverage. It also proves zero settlement payouts at nonpositive equity and equivalence of delayed and interval borrowing charges at constant size before rounding.

### Release checks

- **Open requirement — trusted time.** The library uses the host’s clock for price freshness, borrowing and self-close deadlines. Signed observations attest to a reading time, not the current time. [Clock requirements](MECHANICS.md#trusted-time) apply to every integration.
- **Liquidation near zero.** The [position tests](tests/positions.rs) cover 240 small-balance cases and signed liquidations on both sides with 0.000001 USDC of equity. The reported penalty underflow did not reproduce. The [Lean model](lean/Quantperp/Risk.lean) proves the reward and user payout together stay within available equity.

## Quick start

Install Rust 1.89.0. From the repository root, run the examples as individual tests.

```bash
# Check the 1,070 USDC long payout and the 470 USDC short payout
cargo test --locked --test positions paired_feed_to_payout

# Move the score one tick across the liquidation threshold
cargo test --locked --test positions liquidation_boundary_one_tick_either_side

# Check the self-close deadline and the price checks that still apply
cargo test --locked --test positions self_close_respects_config_and_keeps_price_checks
```

Each command runs one test. The [walkthrough](MECHANICS.md) shows the inputs and calculations.

## Tests and coverage

Install Lean 4.36.0 with Lake for the proofs and model comparison. Run these commands in Bash from the repository root.

```bash
set -eo pipefail
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
(cd lean && lake build Quantperp check && lake env lean Axioms.lean)
{
  cargo run -q --locked -p quantperp-math --example lean_vectors -- 25000
  cargo run -q --locked --example risk_vectors
} | lean/.lake/build/bin/check
```

The Rust suite covers signed reports, 10,000 borrowing intervals, partial closes, extreme losses and sequential withdrawals. A shared-lock test checks that two competing requests settle a position exactly once. The 4,000 close cases are Rust regression fixtures.

[Instruction comparisons](integration/parity.rs) and [portfolio replay](integration/portfolio.rs) run separately in the Quantperp lifecycle harness. The replay requires paired score observations.

## Repository layout

| Path | Contents |
| --- | --- |
| [src](src) | Position, margin and settlement logic |
| [math](math) | Integer arithmetic for fills, profit and loss, fees and pool shares |
| [lean](lean) | Model, proofs and comparison tool |
| [tests](tests) | Position scenarios and close fixtures |
| [integration](integration) | Cases for the separate instruction harness |

## Documentation

[Margin and settlement](MECHANICS.md) · [Data and settlement checks](MECHANICS.md#data-and-settlement-checks) · [Proof inventory](lean/Axioms.lean)

## Contributing and security

Include the inputs, expected result and a regression test with changes to the arithmetic. Report sensitive findings privately to the maintainers. Keep wallet keys and private RPC URLs out of issues and logs.

## License

[Apache-2.0](LICENSE). See [NOTICE](NOTICE) for attribution.
