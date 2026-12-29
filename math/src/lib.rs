//! Pure integer math for Quantperp. No Solana types, no floats, no panics.
//!
//! Scales:
//! - USDC amounts: 1e6 (native USDC units)
//! - prices: 1e6
//! - index: 1e6, signed (index 100 is 100_000_000). The score shown to users is index - 100.
//! - source trade size: 1e8
//! - basis points: 1e4

#![cfg_attr(not(test), no_std)]

pub const PRICE_SCALE: u64 = 1_000_000;
pub const INDEX_SCALE: u64 = 1_000_000;
pub const SIZE_SCALE: u64 = 100_000_000;
pub const BPS: u64 = 10_000;

/// Every market's index starts at 100: a score of 0.
pub const INDEX_START: u64 = 100 * INDEX_SCALE;
/// Bound on the size of the index, either side of zero (1,000,000.0). Keeps all later products inside i128.
pub const MAX_INDEX: i64 = 1_000_000 * INDEX_SCALE as i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathError {
    Overflow,
    DivByZero,
    Invalid,
}

pub type MathResult<T> = Result<T, MathError>;

/// State of the trader's source trade, as tracked by the keeper.
///
/// `nav = margin + dir * size * (mark - avg_entry) + cash`, `index = nav / units`.
/// `margin` is the reference base: the opening notional over the leverage fixed for the market.
/// `units` is that base over 100, so the index is `100 + 100 * result / base`: one point is one
/// percent of the base, at any level, and the index goes below zero when the trade has lost
/// more than its base. When the trader resizes, size, base, cash and units all scale together,
/// so neither the index nor how fast it moves changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeState {
    /// +1 for a long, -1 for a short.
    pub dir: i8,
    /// Open size, 1e8 scale.
    pub size: u64,
    /// Average entry price, 1e6 scale.
    pub avg_entry: u64,
    /// Reference base for the open size, USDC 1e6.
    pub margin: u64,
    /// Fees, funding and the carried result attributable to the open size, USDC 1e6.
    pub cash: i64,
    /// Units outstanding, 1e6 scale. The base / 100.
    pub units: u64,
}

/// Net asset value of the source trade at `mark`, USDC 1e6. Negative when the trade has lost more than its base.
pub fn trade_nav(t: &TradeState, mark: u64) -> MathResult<i128> {
    if t.dir != 1 && t.dir != -1 {
        return Err(MathError::Invalid);
    }
    let diff = (mark as i128) - (t.avg_entry as i128);
    let unrealized = (t.size as i128)
        .checked_mul(diff)
        .ok_or(MathError::Overflow)?
        .checked_mul(t.dir as i128)
        .ok_or(MathError::Overflow)?
        .div_euclid(SIZE_SCALE as i128);
    (t.margin as i128)
        .checked_add(unrealized)
        .and_then(|v| v.checked_add(t.cash as i128))
        .ok_or(MathError::Overflow)
}

fn clamp_index(v: i128) -> i64 {
    if v > MAX_INDEX as i128 {
        MAX_INDEX
    } else if v < -(MAX_INDEX as i128) {
        -MAX_INDEX
    } else {
        v as i64
    }
}

/// Index of the source trade at `mark`, 1e6 scale, signed. Rounded down. Held inside `MAX_INDEX` either side of zero.
pub fn trade_index(t: &TradeState, mark: u64) -> MathResult<i64> {
    if t.units == 0 {
        return Err(MathError::DivByZero);
    }
    let nav = trade_nav(t, mark)?;
    let idx = nav
        .checked_mul(INDEX_SCALE as i128)
        .ok_or(MathError::Overflow)?
        .div_euclid(t.units as i128);
    Ok(clamp_index(idx))
}

/// Fill index for a trade that changes skew by `delta` (signed notional, USDC 1e6).
///
/// `skew` is long open interest minus short open interest before the trade. The price impact is
/// a share of the asset price, `(skew_before + skew_after) / (2 * skew_scale)`, and one percent
/// of the asset price is `leverage` index points, so
/// `fill = index + 100 * leverage * (skew_before + skew_after) / (2 * skew_scale)`.
/// It is added, never multiplied, so it works the same at any index, also below zero.
/// Rounds against the user: up for buys (`delta > 0`), down for sells.
pub fn fill_index(
    index: i64,
    leverage: u16,
    skew: i128,
    delta: i128,
    skew_scale: u64,
) -> MathResult<i64> {
    if leverage == 0 {
        return Err(MathError::DivByZero);
    }
    fill_index_with_basis(
        index,
        INDEX_START as i128 * leverage as i128,
        skew,
        delta,
        skew_scale,
    )
}

pub fn legacy_fill_index(index: i64, skew: i128, delta: i128, skew_scale: u64) -> MathResult<i64> {
    let index = index.max(0);
    Ok(fill_index_with_basis(index, index as i128, skew, delta, skew_scale)?.max(0))
}

fn fill_index_with_basis(
    index: i64,
    basis: i128,
    skew: i128,
    delta: i128,
    skew_scale: u64,
) -> MathResult<i64> {
    if skew_scale == 0 {
        return Err(MathError::DivByZero);
    }
    let num = skew
        .checked_mul(2)
        .and_then(|v| v.checked_add(delta))
        .ok_or(MathError::Overflow)?;
    let den = (skew_scale as i128)
        .checked_mul(2)
        .ok_or(MathError::Overflow)?;
    let prod = basis.checked_mul(num).ok_or(MathError::Overflow)?;
    let premium = if delta > 0 {
        // ceil
        let q = prod.div_euclid(den);
        if prod.rem_euclid(den) != 0 {
            q + 1
        } else {
            q
        }
    } else {
        prod.div_euclid(den)
    };
    let fill = (index as i128)
        .checked_add(premium)
        .ok_or(MathError::Overflow)?;
    Ok(clamp_index(fill))
}

/// `amount * bps / 10_000`, rounded up.
pub fn bps_ceil(amount: u64, bps: u16) -> u64 {
    let prod = (amount as u128) * (bps as u128);
    let q = prod / (BPS as u128);
    let r = prod % (BPS as u128);
    (q + if r != 0 { 1 } else { 0 }) as u64
}

/// Notional for a margin and a leverage given in hundredths (1000 is 10.00x).
pub fn notional_for(margin: u64, leverage_x100: u16) -> MathResult<u64> {
    let n = (margin as u128) * (leverage_x100 as u128) / 100;
    u64::try_from(n).map_err(|_| MathError::Overflow)
}

/// What a position earns or loses per index point, 1e6 scale. Rounded down.
///
/// `notional` is the position's size on the asset. One percent on the asset is `leverage` index
/// points, so a point is worth `notional / (100 * leverage)`: the same at every index level.
pub fn units_for(notional: u64, leverage: u16) -> MathResult<u64> {
    if leverage == 0 {
        return Err(MathError::DivByZero);
    }
    let u =
        (notional as u128) * (INDEX_SCALE as u128) / ((INDEX_START as u128) * (leverage as u128));
    u64::try_from(u).map_err(|_| MathError::Overflow)
}

/// Reference units for positions opened before the signed-score cutover.
pub fn legacy_units_for(notional: u64, fill: i64) -> MathResult<u64> {
    if fill <= 0 {
        return Err(MathError::Invalid);
    }
    u64::try_from(notional as u128 * INDEX_SCALE as u128 / fill as u128)
        .map_err(|_| MathError::Overflow)
}

/// Current exposure on a legacy position. Used for maintenance and exit fees.
pub fn legacy_exposure(units: u64, index: i64) -> u128 {
    units as u128 * index.max(0) as u128 / INDEX_SCALE as u128
}

/// Profit or loss of a position, USDC 1e6. Rounded down (against the user).
pub fn pnl(side: i8, units: u64, entry: i64, exit: i64) -> MathResult<i128> {
    if side != 1 && side != -1 {
        return Err(MathError::Invalid);
    }
    let diff = (exit as i128) - (entry as i128);
    let raw = (units as i128)
        .checked_mul(diff)
        .ok_or(MathError::Overflow)?
        .checked_mul(side as i128)
        .ok_or(MathError::Overflow)?;
    Ok(raw.div_euclid(INDEX_SCALE as i128))
}

/// True when equity is below the maintenance requirement. The requirement is a share of the
/// position's notional, which does not move with the index.
pub fn is_liquidatable(
    margin: u64,
    side: i8,
    units: u64,
    entry: i64,
    index: i64,
    notional: u64,
    maint_bps: u16,
) -> MathResult<bool> {
    liquidatable_at_exposure(
        margin,
        side,
        units,
        entry,
        index,
        notional as u128,
        maint_bps,
    )
}

pub fn legacy_is_liquidatable(
    margin: u64,
    side: i8,
    units: u64,
    entry: i64,
    index: i64,
    maint_bps: u16,
) -> MathResult<bool> {
    let index = index.max(0);
    liquidatable_at_exposure(
        margin,
        side,
        units,
        entry,
        index,
        legacy_exposure(units, index),
        maint_bps,
    )
}

fn liquidatable_at_exposure(
    margin: u64,
    side: i8,
    units: u64,
    entry: i64,
    index: i64,
    exposure: u128,
    maint_bps: u16,
) -> MathResult<bool> {
    let equity = (margin as i128)
        .checked_add(pnl(side, units, entry, index)?)
        .ok_or(MathError::Overflow)?;
    let req = exposure
        .checked_mul(maint_bps as u128)
        .ok_or(MathError::Overflow)?
        / BPS as u128;
    Ok(equity < i128::try_from(req).map_err(|_| MathError::Overflow)?)
}

/// How a closing position's money is split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payout {
    /// Paid to the position owner.
    pub to_user: u64,
    /// Paid to the liquidator. Zero on a normal close.
    pub to_liquidator: u64,
    /// Pool balance after the close.
    pub pool_after: u64,
}

/// Split `margin + pnl` between the user, a liquidator and the pool.
///
/// - `fee` goes to the pool, `reward` to the liquidator; both are taken only from what is left.
/// - The user can never receive more than `margin + pool_balance` (pool solvency cap).
/// - Conservation: `to_user + to_liquidator + pool_after == margin + pool_balance`.
pub fn settle_payout(
    margin: u64,
    pnl: i128,
    fee: u64,
    reward: u64,
    pool_balance: u64,
) -> MathResult<Payout> {
    let total = (margin as u128) + (pool_balance as u128);
    let gross = (margin as i128)
        .checked_add(pnl)
        .ok_or(MathError::Overflow)?;
    let gross: u128 = if gross <= 0 { 0 } else { gross as u128 };
    // Solvency cap first, then reward, then fee.
    let avail = if gross > total { total } else { gross };
    let to_liquidator = if (reward as u128) > avail {
        avail
    } else {
        reward as u128
    };
    let rest = avail - to_liquidator;
    let fee_taken = if (fee as u128) > rest {
        rest
    } else {
        fee as u128
    };
    let to_user = rest - fee_taken;
    let pool_after = total - to_user - to_liquidator;
    Ok(Payout {
        to_user: u64::try_from(to_user).map_err(|_| MathError::Overflow)?,
        to_liquidator: u64::try_from(to_liquidator).map_err(|_| MathError::Overflow)?,
        pool_after: u64::try_from(pool_after).map_err(|_| MathError::Overflow)?,
    })
}

/// The published cap on a position's profit: `notional * max_profit_bps / 10_000`, rounded down.
/// This amount is reserved from the pool when the position is filled.
pub fn max_profit(notional: u64, max_profit_bps: u16) -> MathResult<u64> {
    let amount = (notional as u128) * (max_profit_bps as u128) / (BPS as u128);
    u64::try_from(amount).map_err(|_| MathError::Overflow)
}

/// Apply the profit cap. Losses are not changed.
pub fn cap_pnl(pnl: i128, max_profit: u64) -> i128 {
    if pnl > max_profit as i128 {
        max_profit as i128
    } else {
        pnl
    }
}

/// LP shares minted for a deposit. Rounded down.
pub fn shares_for_deposit(amount: u64, pool_balance: u64, total_shares: u64) -> MathResult<u64> {
    if total_shares == 0 {
        return Ok(amount);
    }
    if pool_balance == 0 {
        // Shares exist but the pool is empty: a deposit would be diluted to nothing.
        return Err(MathError::DivByZero);
    }
    let s = (amount as u128) * (total_shares as u128) / (pool_balance as u128);
    u64::try_from(s).map_err(|_| MathError::Overflow)
}

/// USDC returned for burning LP shares. Rounded down.
pub fn amount_for_shares(shares: u64, pool_balance: u64, total_shares: u64) -> MathResult<u64> {
    if total_shares == 0 {
        return Err(MathError::DivByZero);
    }
    if shares > total_shares {
        return Err(MathError::Invalid);
    }
    let a = (shares as u128) * (pool_balance as u128) / (total_shares as u128);
    u64::try_from(a).map_err(|_| MathError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn usd(x: f64) -> u64 {
        (x * 1e6).round() as u64
    }

    /// 10x BTC long from 100,000, $1,000,000 notional, $100,000 margin.
    fn brief_trade() -> TradeState {
        TradeState {
            dir: 1,
            size: 10 * SIZE_SCALE,
            avg_entry: usd(100_000.0),
            margin: usd(100_000.0),
            cash: 0,
            units: usd(1_000.0),
        }
    }

    #[test]
    fn legacy_threshold_and_add_keep_the_original_math() {
        let index = 55 * INDEX_SCALE as i64;
        let entry = 100 * INDEX_SCALE as i64;
        let units = 2 * INDEX_SCALE;
        let margin = 99_800_000;
        let notional = 200_000_000;
        assert!(!legacy_is_liquidatable(margin, 1, units, entry, index, 500).unwrap());
        assert!(is_liquidatable(margin, 1, units, entry, index, notional, 500).unwrap());

        let add_notional = 100_000_000;
        let add_fill = legacy_fill_index(
            entry,
            200_000_000,
            add_notional as i128,
            1_000_000_000_000_000,
        )
        .unwrap();
        assert_eq!(add_fill, 100_000_025);
        assert_eq!(legacy_units_for(add_notional, add_fill).unwrap(), 999_999);
        assert_eq!(units_for(add_notional, 10).unwrap(), 100_000);
    }

    #[test]
    fn index_matches_brief() {
        let t = brief_trade();
        let i = INDEX_SCALE as i64;
        assert_eq!(trade_index(&t, usd(100_000.0)).unwrap(), 100 * i);
        assert_eq!(trade_index(&t, usd(101_200.0)).unwrap(), 112 * i);
        assert_eq!(trade_index(&t, usd(100_800.0)).unwrap(), 108 * i);
        // -10% at 10x is the whole base: index 0. Further down it keeps going.
        assert_eq!(trade_index(&t, usd(90_000.0)).unwrap(), 0);
        assert_eq!(trade_index(&t, usd(80_000.0)).unwrap(), -100 * i);
    }

    #[test]
    fn short_trade_index() {
        let mut t = brief_trade();
        t.dir = -1;
        assert_eq!(
            trade_index(&t, usd(98_800.0)).unwrap(),
            112 * INDEX_SCALE as i64
        );
        assert_eq!(
            trade_index(&t, usd(130_000.0)).unwrap(),
            -200 * INDEX_SCALE as i64
        );
    }

    #[test]
    fn a_cross_trade_far_below_zero() {
        // 20x long from 53,087, mark 47,600: -10.34% on the asset, -206.72 points.
        let t = TradeState {
            dir: 1,
            size: SIZE_SCALE,
            avg_entry: usd(53_087.0),
            margin: usd(53_087.0 / 20.0),
            cash: 0,
            units: usd(53_087.0 / 20.0 / 100.0),
        };
        let idx = trade_index(&t, usd(47_600.0)).unwrap();
        assert!((idx - (-106_717_275)).abs() < 100, "{idx}");
        // A long of $10,000 on the asset earns $5 a point, at this level like at any other.
        let units = units_for(usd(10_000.0), 20).unwrap();
        assert_eq!(units, 5_000_000);
        let up = trade_index(&t, usd(48_076.0)).unwrap(); // +1% on the asset
        assert_eq!(pnl(1, units, idx, up).unwrap(), 89_664_135); // $89.66
        assert_eq!(pnl(-1, units, idx, up).unwrap(), -89_664_135);
    }

    #[test]
    fn the_leverage_we_pin_does_not_change_what_a_user_is_paid() {
        // The same trade and the same user bet, scored with every leverage from 1x to 50x:
        // the score moves at a different speed, the USDC result is the same to within a cent.
        let entry = 53_087.0;
        let mut paid = Vec::new();
        for lev in [1u16, 2, 3, 5, 10, 20, 40, 50] {
            let base = usd(entry / lev as f64);
            let t = TradeState {
                dir: 1,
                size: SIZE_SCALE,
                avg_entry: usd(entry),
                margin: base,
                cash: 0,
                units: base / 100,
            };
            let units = units_for(usd(10_000.0), lev).unwrap();
            let from = trade_index(&t, usd(47_600.0)).unwrap();
            let to = trade_index(&t, usd(48_076.0)).unwrap();
            paid.push(pnl(1, units, from, to).unwrap());
            // The price impact of the same order is also the same money.
            let fill = fill_index(from, lev, 0, usd(10_000.0) as i128, usd(1_000_000.0)).unwrap();
            let impact = pnl(-1, units, from, fill).unwrap();
            assert!(
                (impact + 50_000_000).abs() < 10_000,
                "impact {impact} at {lev}x"
            );
        }
        for p in &paid {
            assert!((p - 89_664_135).abs() < 10_000, "{paid:?}");
        }
    }

    #[test]
    fn user_example() {
        // $1,000 margin at 10x on a 10x trader: $10,000 on the asset, $10 a point.
        let i = INDEX_SCALE as i64;
        let notional = notional_for(usd(1_000.0), 1000).unwrap();
        assert_eq!(notional, usd(10_000.0));
        let units = units_for(notional, 10).unwrap();
        assert_eq!(units, 10_000_000);
        // Final index 108 from 112: long loses 4 points.
        assert_eq!(pnl(1, units, 112 * i, 108 * i).unwrap(), -40_000_000);
        assert_eq!(pnl(-1, units, 112 * i, 108 * i).unwrap(), 40_000_000);
        // Liquidation when equity is under 5% of the notional ($500): after 50 points.
        let m = usd(1_000.0);
        assert!(!is_liquidatable(m, 1, units, 112 * i, 62 * i, notional, 500).unwrap());
        assert!(is_liquidatable(m, 1, units, 112 * i, 62 * i - 1, notional, 500).unwrap());
        // The same position entered at -99 behaves the same.
        assert!(!is_liquidatable(m, 1, units, -99 * i, -149 * i, notional, 500).unwrap());
        assert!(is_liquidatable(m, 1, units, -99 * i, -149 * i - 1, notional, 500).unwrap());
    }

    #[test]
    fn fill_moves_with_skew() {
        let idx = 112 * INDEX_SCALE as i64;
        let scale = usd(1_000_000.0);
        // Balanced book, 10k buy on a 10x trade: half the order's own impact, 0.5% on the asset, 5 points.
        assert_eq!(
            fill_index(idx, 10, 0, usd(10_000.0) as i128, scale).unwrap(),
            117_000_000
        );
        // Selling into a long-heavy book gets a premium; buying pays one.
        let skew = usd(100_000.0) as i128;
        assert!(fill_index(idx, 10, skew, -(usd(10_000.0) as i128), scale).unwrap() > idx);
        assert!(fill_index(idx, 10, -skew, usd(10_000.0) as i128, scale).unwrap() < idx);
        // The impact is the same number of points below zero.
        assert_eq!(
            fill_index(
                -200 * INDEX_SCALE as i64,
                10,
                0,
                usd(10_000.0) as i128,
                scale
            )
            .unwrap(),
            -195_000_000
        );
    }

    #[test]
    fn payout_cases() {
        // Profit, fee to pool.
        let p = settle_payout(1_000, 500, 10, 0, 10_000).unwrap();
        assert_eq!(
            (p.to_user, p.to_liquidator, p.pool_after),
            (1_490, 0, 9_510)
        );
        // Loss bigger than margin: user gets nothing, pool keeps the margin.
        let p = settle_payout(1_000, -5_000, 10, 0, 10_000).unwrap();
        assert_eq!((p.to_user, p.pool_after), (0, 11_000));
        // Profit bigger than the pool: capped.
        let p = settle_payout(1_000, 50_000, 0, 0, 10_000).unwrap();
        assert_eq!((p.to_user, p.pool_after), (11_000, 0));
        // Liquidation: reward first, then penalty, rest to user.
        let p = settle_payout(1_000, -700, 200, 50, 10_000).unwrap();
        assert_eq!((p.to_user, p.to_liquidator, p.pool_after), (50, 50, 10_900));
    }

    #[test]
    fn shares_roundtrip() {
        assert_eq!(shares_for_deposit(1_000, 0, 0).unwrap(), 1_000);
        assert_eq!(shares_for_deposit(1_000, 2_000, 1_000).unwrap(), 500);
        assert_eq!(amount_for_shares(500, 3_000, 1_500).unwrap(), 1_000);
        assert!(shares_for_deposit(1_000, 0, 10).is_err());
    }

    #[test]
    fn profit_cap() {
        assert_eq!(
            max_profit(10_000 * 1_000_000, 5_000).unwrap(),
            5_000 * 1_000_000
        );
        assert_eq!(max_profit(u64::MAX, 10_000).unwrap(), u64::MAX);
        assert_eq!(max_profit(u64::MAX, 20_000), Err(MathError::Overflow));
        assert_eq!(cap_pnl(7_000, 5_000), 5_000);
        assert_eq!(cap_pnl(3_000, 5_000), 3_000);
        assert_eq!(cap_pnl(-9_000, 5_000), -9_000);
    }

    proptest! {
        /// With every open position's cap reserved, closing any of them in any order pays it in full
        /// and leaves the rest still covered.
        #[test]
        fn reserved_positions_are_paid_in_full_in_any_order(
            caps in proptest::collection::vec(1u64..1_000_000_000_000, 1..8),
            margins in proptest::collection::vec(1u64..1_000_000_000_000, 8),
            pnl_seed in proptest::collection::vec(-1_000_000_000_000i128..2_000_000_000_000, 8),
            extra in 0u64..1_000_000_000_000,
            rotate in 0usize..8,
        ) {
            let mut reserved: u64 = caps.iter().sum();
            let mut pool = reserved + extra;
            let n = caps.len();
            for k in 0..n {
                let i = (k + rotate) % n;
                let pnl = cap_pnl(pnl_seed[i], caps[i]);
                let p = settle_payout(margins[i], pnl, 0, 0, pool).unwrap();
                let owed = (margins[i] as i128 + pnl).max(0) as u64;
                prop_assert_eq!(p.to_user, owed);
                pool = p.pool_after;
                reserved -= caps[i];
                prop_assert!(pool >= reserved);
            }
        }

        #[test]
        fn payout_conserves(margin in 0u64..1_000_000_000_000, pnl in -1_000_000_000_000_000i128..1_000_000_000_000_000,
                            fee in 0u64..1_000_000_000, reward in 0u64..1_000_000_000, pool in 0u64..1_000_000_000_000_000) {
            let p = settle_payout(margin, pnl, fee, reward, pool).unwrap();
            prop_assert_eq!(p.to_user as u128 + p.to_liquidator as u128 + p.pool_after as u128, margin as u128 + pool as u128);
            if pnl <= 0 { prop_assert!(p.to_user + p.to_liquidator <= margin); }
        }

        #[test]
        fn long_short_pnl_never_sum_positive(units in 1u64..1_000_000_000_000, entry in -MAX_INDEX..MAX_INDEX, exit in -MAX_INDEX..MAX_INDEX) {
            let l = pnl(1, units, entry, exit).unwrap();
            let s = pnl(-1, units, entry, exit).unwrap();
            prop_assert!(l + s <= 0);
            prop_assert!(l + s >= -1);
        }

        #[test]
        fn deposit_then_withdraw_never_profits(amount in 1u64..1_000_000_000_000, pool in 1u64..1_000_000_000_000_000, shares in 1u64..1_000_000_000_000_000) {
            let minted = shares_for_deposit(amount, pool, shares).unwrap();
            let back = amount_for_shares(minted, pool + amount, shares + minted).unwrap();
            prop_assert!(back <= amount);
        }

        /// The same as the Kani proof, over real sizes.
        #[test]
        fn a_safe_position_is_not_bankrupt(margin in 0u64..1_000_000_000_000_000, side in prop_oneof![Just(1i8), Just(-1i8)], units in 0u64..1_000_000_000_000,
                                           entry in -1_000_000_000i64..1_000_000_000, index in -1_000_000_000i64..1_000_000_000,
                                           notional in 0u64..1_000_000_000_000_000, maint in 0u16..10_000) {
            if !is_liquidatable(margin, side, units, entry, index, notional, maint).unwrap() {
                prop_assert!(margin as i128 + pnl(side, units, entry, index).unwrap() >= 0);
            }
        }

        /// The same as the Kani proof, over real sizes.
        #[test]
        fn other_lps_never_lose(x in 1u64..1_000_000_000_000, pool in 1u64..1_000_000_000_000_000, shares in 1u64..1_000_000_000_000_000) {
            let (p, t) = (pool as u128, shares as u128);
            if let Ok(minted) = shares_for_deposit(x, pool, shares) {
                prop_assert!((p + x as u128) * t >= p * (t + minted as u128));
            }
            let burn = x.min(shares);
            let out = amount_for_shares(burn, pool, shares).unwrap() as u128;
            prop_assert!(out <= p && (p - out) * t >= p * (t - burn as u128));
        }

        /// The same as the Kani proof, over real sizes. Splitting an amount never saves a fee.
        #[test]
        fn fee_rounds_up_by_less_than_one(a in 0u64..1_000_000_000_000_000, b in 0u64..1_000_000_000_000_000, bps in 0u16..10_000) {
            let fee = bps_ceil(a, bps) as u128 * BPS as u128;
            let exact = a as u128 * bps as u128;
            prop_assert!(fee >= exact && fee < exact + BPS as u128);
            prop_assert!(bps_ceil(a, bps) + bps_ceil(b, bps) >= bps_ceil(a + b, bps));
        }

        #[test]
        fn buy_fill_not_below_sell_fill(index in -1_000_000_000_000i64..1_000_000_000_000, lev in 1u16..50, skew in -1_000_000_000_000_000i128..1_000_000_000_000_000,
                                        n in 1i128..1_000_000_000_000, scale in 1_000_000u64..1_000_000_000_000_000) {
            let buy = fill_index(index, lev, skew, n, scale).unwrap();
            let sell = fill_index(index, lev, skew + n, -n, scale).unwrap();
            // Opening and immediately closing never makes money from price impact.
            prop_assert!(buy >= sell);
        }
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Money is conserved and nobody is paid from nothing, for every input.
    #[kani::proof]
    fn payout_conserves() {
        let margin: u64 = kani::any();
        let pnl: i128 = kani::any();
        let fee: u64 = kani::any();
        let reward: u64 = kani::any();
        let pool: u64 = kani::any();
        kani::assume(pnl > -(1i128 << 100) && pnl < (1i128 << 100));
        if let Ok(p) = settle_payout(margin, pnl, fee, reward, pool) {
            let paid = p.to_user as u128 + p.to_liquidator as u128 + p.pool_after as u128;
            assert!(paid == margin as u128 + pool as u128);
            // A losing or flat position never takes money from the pool.
            if pnl <= 0 {
                assert!(p.to_user as u128 + p.to_liquidator as u128 <= margin as u128);
                assert!(p.pool_after >= pool);
            }
            // The user is never paid more than margin plus profit.
            if pnl > 0 {
                assert!((p.to_user as i128) <= margin as i128 + pnl);
            }
        }
    }

    /// A position whose profit cap is reserved in the pool is paid exactly what it is owed,
    /// and the pool still covers every other reservation afterwards.
    #[kani::proof]
    fn reserved_position_is_paid_in_full() {
        let margin: u64 = kani::any();
        let cap: u64 = kani::any();
        let reserved: u64 = kani::any();
        let pool: u64 = kani::any();
        let raw: i128 = kani::any();
        kani::assume(raw > -(1i128 << 100) && raw < (1i128 << 100));
        kani::assume(cap <= reserved && reserved <= pool);
        // Amounts are token balances; keep the sum of two of them inside u64.
        kani::assume(margin <= u64::MAX / 4 && pool <= u64::MAX / 4);
        let pnl = cap_pnl(raw, cap);
        let p = settle_payout(margin, pnl, 0, 0, pool).unwrap();
        let owed = margin as i128 + pnl;
        assert!(p.to_user as i128 == if owed > 0 { owed } else { 0 });
        assert!(p.pool_after >= reserved - cap);
    }

    fn any_trade() -> TradeState {
        TradeState {
            dir: kani::any(),
            size: kani::any(),
            avg_entry: kani::any(),
            margin: kani::any(),
            cash: kani::any(),
            units: kani::any(),
        }
    }

    /// Whatever the keeper posts, the index is an error or inside its bounds. It never panics.
    #[kani::proof]
    fn trade_index_is_bounded() {
        if let Ok(i) = trade_index(&any_trade(), kani::any()) {
            assert!(i >= -MAX_INDEX && i <= MAX_INDEX);
        }
    }

    /// The same for a fill price.
    #[kani::proof]
    fn fill_index_is_bounded() {
        if let Ok(i) = fill_index(
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
        ) {
            assert!(i >= -MAX_INDEX && i <= MAX_INDEX);
        }
    }

    /// Sizes are an error or fit, for every input.
    #[kani::proof]
    fn sizes_never_panic() {
        let (amount, leverage): (u64, u16) = (kani::any(), kani::any());
        let _ = notional_for(amount, leverage);
        let _ = units_for(amount, leverage);
    }

    /// A profit cap of at most 100% never reserves more than the position's size.
    #[kani::proof]
    #[kani::solver(kissat)]
    fn cap_is_at_most_the_size() {
        let (notional, bps): (u32, u16) = (kani::any(), kani::any());
        kani::assume(bps as u64 <= BPS);
        assert!(max_profit(notional as u64, bps).unwrap() <= notional as u64);
    }

    /// A fee is at least its exact share, at most one unit more, and never over the amount.
    /// Amounts up to 16 bits.
    #[kani::proof]
    #[kani::solver(kissat)]
    fn fee_rounds_up_by_less_than_one() {
        let (amount, bps): (u16, u16) = (kani::any(), kani::any());
        let amount = amount as u64;
        kani::assume(bps as u64 <= BPS);
        let fee = bps_ceil(amount, bps);
        let exact = amount as u128 * bps as u128;
        assert!(fee as u128 * BPS as u128 >= exact);
        assert!((fee as u128 * BPS as u128) < exact + BPS as u128);
        assert!(fee <= amount);
    }

    /// Profit has the sign of the score's move, and no move is no profit.
    #[kani::proof]
    fn pnl_follows_the_score() {
        let units: u64 = kani::any();
        let (entry, exit): (i64, i64) = (kani::any(), kani::any());
        kani::assume(entry >= -MAX_INDEX && entry <= MAX_INDEX);
        kani::assume(exit >= -MAX_INDEX && exit <= MAX_INDEX);
        let long = pnl(1, units, entry, exit).unwrap();
        let short = pnl(-1, units, entry, exit).unwrap();
        if exit >= entry {
            assert!(long >= 0 && short <= 0);
        }
        if exit <= entry {
            assert!(long <= 0 && short >= 0);
        }
    }

    // The proofs below multiply two unknowns, which a SAT solver can only do for small numbers.
    // They cover every input up to the stated width. The property tests above cover large ones.

    /// A position that may not be liquidated still has money left: the pool is never owed by it.
    /// Scores and units up to 16 bits; any margin, size and maintenance rate.
    #[kani::proof]
    #[kani::solver(kissat)]
    fn a_safe_position_is_not_bankrupt() {
        let (margin, notional): (u64, u64) = (kani::any(), kani::any());
        let (units, entry, index): (u16, i16, i16) = (kani::any(), kani::any(), kani::any());
        let (units, entry, index) = (units as u64, entry as i64, index as i64);
        let maint: u16 = kani::any();
        let side: i8 = if kani::any() { 1 } else { -1 };
        if is_liquidatable(margin, side, units, entry, index, notional, maint) == Ok(false) {
            assert!(margin as i128 + pnl(side, units, entry, index).unwrap() >= 0);
        }
    }

    /// One side's profit is never more than the other side's loss. Units up to 8 bits, scores up to 16.
    #[kani::proof]
    #[kani::solver(kissat)]
    fn both_sides_never_win() {
        let (units, entry, exit): (u8, i16, i16) = (kani::any(), kani::any(), kani::any());
        let l = pnl(1, units as u64, entry as i64, exit as i64).unwrap();
        let s = pnl(-1, units as u64, entry as i64, exit as i64).unwrap();
        assert!(l + s <= 0 && l + s >= -1);
    }

    /// Depositing and taking it straight back never gains. Inputs up to 6 bits.
    #[kani::proof]
    fn deposit_then_withdraw_never_gains() {
        let (a, p, t): (u8, u8, u8) = (kani::any(), kani::any(), kani::any());
        kani::assume(a < 64 && p > 0 && p < 64 && t > 0 && t < 64);
        let (a, p, t) = (a as u64, p as u64, t as u64);
        let minted = shares_for_deposit(a, p, t).unwrap();
        assert!(amount_for_shares(minted, p + a, t + minted).unwrap() <= a);
    }

    /// Nobody's deposit or withdrawal takes value from the LPs who stay. Inputs up to 5 bits.
    #[kani::proof]
    fn other_lps_never_lose() {
        let (x, p, t): (u8, u8, u8) = (kani::any(), kani::any(), kani::any());
        kani::assume(x < 32 && p > 0 && p < 32 && t > 0 && t < 32);
        let (x, p, t) = (x as u64, p as u64, t as u64);
        // Pool per share after >= before, multiplied out.
        let minted = shares_for_deposit(x, p, t).unwrap();
        assert!((p + x) * t >= p * (t + minted));
        if x <= t {
            let out = amount_for_shares(x, p, t).unwrap();
            assert!(out <= p && (p - out) * t >= p * (t - x));
        }
    }
}
