# Margin and settlement

## Margin and reserves

Each position has its own margin. A long gains when the trader’s score rises. A short gains when it falls. The position’s units determine how much a one-point move is worth.

At entry, the engine deducts the opening fee from margin and checks the market’s limit for that side. It calculates the payout reserve by multiplying the position’s notional by the configured profit rate (`max_profit_bps / 10,000`) and rounding down to the smallest USDC unit. This reserve sets the maximum trading profit payable on the position. The pool must cover this amount, existing obligations and any referral fees before the position can open.

## Guarded entry

Create one `GuardedMarket` per market with a trusted policy and clock. Call `open` with the order and two signed reports. Each reader signs the canonical bytes from [report_message](src/oracle.rs) for its assigned source. The library uses `ed25519-dalek` for strict signature verification. Duplicate keys and duplicate source IDs are rejected. Distinct signatures cannot establish that operators queried different upstream services.

The market operator supplies the largest acceptable gap between the current index and its average in millionths of a point, and the maximum net open interest in millionths of a USDC. Both readers must agree on the paired values, source trade and observation time. A missing average or an excessive gap prevents entry.

Net open interest is the absolute difference between long and short notional. If a market is already over its limit, an entry that strictly reduces that difference can still pass. These two limits apply at entry. They do not block exits. The original `Entry::preview` keeps the original position rules.

## Borrow fee

For guarded positions, the larger side pays the pool. The smaller side pays zero. There is no separate funding transfer between traders.

The hourly rate equals the configured maximum rate multiplied by the excess open interest on that side and divided by total open interest. Round the rate down to whole parts per million. Multiply the position notional by this hourly rate and the elapsed fraction of an hour. The fee cannot exceed the remaining margin.

For example, with 15,000 USDC long and 5,000 USDC short, the imbalance is 50%. An illustrative maximum of 1,000 parts per million per hour gives longs a rate of 0.05% per hour. A 5,000 USDC long pays 2.50 USDC for one hour. The pool receives 2.50 USDC. No rate is set by default.

The market tracks separate cumulative indices for longs and shorts. Before an open or settlement changes the book, it adds the previous rate in parts per million times the elapsed milliseconds to the crowded side’s index. A keeper can also call `tick` to advance the indices and check both market limits without scanning accounts.

Each position records its side’s index at entry. The fee in micro-USDC is the position’s notional in micro-USDC times the index increase, divided by 3,600,000,000,000. A partial close collects the outstanding fee before reducing size and carries fractional micro-USDC forward. The next interval applies to the remaining notional.

`assess` includes accrued fees in equity. `execute` credits the pool only when settlement succeeds. A failed request leaves both indices, the checkpoint and the ledger unchanged. Accrual is constant time per book update. A keeper still needs to monitor positions and submit liquidations.

## Closing a position

For this portfolio example, a paired feed supplies a current score and an average. The engine picks a reference score for the exit, then adjusts the fill for price impact. It uses the other score to check for liquidation.

| Position | Exit reference | Liquidation check |
| --- | --- | --- |
| Long | Lower score | Higher score |
| Short | Higher score | Lower score |

### Example

A user holds a long with 1,000 USDC of margin after the opening fee. The position has 5,000 USDC of notional exposure, an entry score of 100 and 50 units. Each point is worth 50 USDC.

The current score is 110 and the average is 102. What does the user receive if they close the whole position?

| Step | Calculation | Result |
| --- | --- | ---: |
| Exit reference | Lower of 110 and 102 | 102 |
| Fill after price impact | 102 − 0.5 | 101.5 |
| Trading profit | (101.5 − 100) × 50 | 75 USDC |
| Closing fee | 5,000 × 0.10% | 5 USDC |
| **Payout** | **1,000 + 75 − 5** | **1,070 USDC** |

The 0.5-point impact comes from the [market settings in this example](tests/positions.rs). It varies with the size of the trade and the imbalance between longs and shorts. For a short, the exit reference is 110 and the fill is 110.5. The loss is 525 USDC. After the 5 USDC fee, the payout is 470 USDC.

A partial close releases the corresponding share of the profit reserve. The closing percentage must be a whole number from 1 to 100. The engine rejects a slice that rounds down to zero units or zero notional.

## Liquidation

Equity is the remaining margin plus unrealized profit or loss. For original signed positions, maintenance is remaining notional times the maintenance rate. Guarded positions use the larger of remaining notional and units times the absolute liquidation index, and count only payable gains toward equity. The floor keeps the requirement from disappearing if a signed index reaches zero. A position becomes eligible for liquidation when equity falls **below** maintenance margin.

For the long above, a 5% maintenance rate requires 250 USDC. At a liquidation score of 85, the loss is 750 USDC and equity is exactly 250 USDC. The position stays open. At 84.999999, equity falls below the threshold. Any unfilled margin is refunded separately during liquidation.

For a guarded short with 50 units and 5,000 USDC of notional, an index of 115 gives 5,750 USDC of marked exposure. At 5%, maintenance rises from 250 to 287.50 USDC. With 250 USDC of equity the guarded short is eligible for liquidation, while the original short remains exactly at its threshold. The example assumes no accrued borrowing charge.

A price jump can take either side below zero equity before liquidation. The engine collects at most the isolated margin. It records the difference in `uncovered_loss` and pays no liquidation reward or penalty from negative equity. Unfilled add orders are refunded separately. Existing positions are never forcibly resized to balance the book.

## Pending orders

If a keeper has not filled a pending close by the configured deadline, the user can request a self-close. The library accepts timeouts from 1 to 300 seconds. With a 60-second timeout, a request at 59 seconds fails. At 60 seconds the normal fill checks still apply, including a fresh observation after the order.

## Trusted time

The library has no independent clock. The host supplies current time in milliseconds, the request time in Unix seconds and the request slot. Read these values from an authoritative clock when processing the operation. Never accept them from the order payload. Persist the original request time and slot with the pending order.

The guarded market rejects backward clock updates, readings from the future and readings older than the configured maximum age. These checks depend on the host’s time. Incorrect time can change fee accrual, eligibility for self-close or whether a quote counts as fresh. Verify the host clock and request timestamps separately before enabling settlement.

## Data and settlement checks

- Load the market, feed, position, configuration and pool from a consistent slot. The caller verifies ownership, market identity, eligibility, authority and independence of the two readers.
- Use `GuardedMarket::tick` on price updates and `assess` for current health and imbalance flags. A large price gap blocks new entries. Valid reductions and liquidations retain their directional marks.
- Set close requests with the authenticated slot and time. Use `GuardedMarket::execute` for keeper fills, self-closes and liquidations. Serialize updates to the same market. Persist market indices and position checkpoints together with collateral and token transfers in the host transaction.
- `Ledger`, `Position` and `Observation` are lower-level arithmetic and replay inputs. They do not verify signatures or advance borrowing. The separate instruction harness uses that original arithmetic path.
- Money and indices use six decimal places. Rates use basis points. User leverage of 250 means 2.5×. Trader leverage is an integer multiplier.
