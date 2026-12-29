//! Deterministic isolated-position risk. Amounts and indices use six decimal places.
//! Callers supply an authenticated snapshot. This library never signs or sends orders.
#![no_std]
#![forbid(unsafe_code)]
pub use math::{MathError, Payout, TradeState};
use quantperp_math as math;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidReader,
    InvalidSignature,
    InvalidPosition,
    InvalidMarket,
    InvalidRate,
    InvalidTimeout,
    TooEarly,
    SideCap,
    Imbalance,
    DivergentMarks,
    Reserve,
    Limit,
    Margin,
    InvalidPercent,
    CloseLeavesDust,
    Stale,
    Future,
    Math(MathError),
}
impl From<MathError> for Error {
    fn from(e: MathError) -> Self {
        Self::Math(e)
    }
}
type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug)]
pub enum Feed {
    Single(u64),
    Paired { price: u64, average: u64 },
}

#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub trade: TradeState,
    pub feed: Feed,
    pub observed_ms: u64,
    pub posted_ms: u64,
    pub state_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Long,
    Short,
}
impl Side {
    fn sign(self) -> i8 {
        match self {
            Self::Long => 1,
            Self::Short => -1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub exit: i64,
    pub liquidation: i64,
}

impl Snapshot {
    /// A strict local preflight, including a future-time guard. The caller supplies cluster time.
    pub fn marks(&self, side: Side, now_ms: u64, max_age_ms: u64) -> Result<Marks> {
        if max_age_ms == 0 {
            return Err(Error::InvalidMarket);
        }
        for t in [self.observed_ms, self.posted_ms, self.state_ms] {
            let age = now_ms.checked_sub(t).ok_or(Error::Future)?;
            if t == 0 || age > max_age_ms {
                return Err(Error::Stale);
            }
        }
        let (x, y) = match self.feed {
            Feed::Single(p) => (p, p),
            Feed::Paired { price, average } => (price, average),
        };
        if x == 0 || y == 0 {
            return Err(Error::InvalidMarket);
        }
        let (exit, liq) = if side == Side::Long {
            (x.min(y), x.max(y))
        } else {
            (x.max(y), x.min(y))
        };
        Ok(Marks {
            exit: math::trade_index(&self.trade, exit)?,
            liquidation: math::trade_index(&self.trade, liq)?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Rules {
    Signed {
        trader_leverage: u16,
    },
    /// Opt-in for new positions. Keep the entry notional as a floor.
    Marked {
        trader_leverage: u16,
    },
    Legacy,
}

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub side: Side,
    pub rules: Rules,
    /// Remaining margin after the opening fee.
    pub margin: u64,
    pub notional: u64,
    pub units: u64,
    pub entry: i64,
    pub max_profit: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Book {
    pub long_oi: u64,
    pub short_oi: u64,
    pub skew_scale: u64,
    pub pool: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Health {
    pub equity: i128,
    pub maintenance: u64,
    pub liquidatable: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Close {
    pub fill: i64,
    pub pnl: i128,
    pub fee_requested: u64,
    pub released_reserve: u64,
    pub payout: Payout,
}

impl Position {
    fn check(&self, index: i64) -> Result<i64> {
        if self.units == 0
            || self.notional == 0
            || self.entry.unsigned_abs() > math::MAX_INDEX as u64
            || matches!(
                self.rules,
                Rules::Signed { trader_leverage: 0 } | Rules::Marked { trader_leverage: 0 }
            )
            || (matches!(self.rules, Rules::Legacy) && self.entry <= 0)
        {
            return Err(Error::InvalidPosition);
        }
        if index.unsigned_abs() > math::MAX_INDEX as u64 {
            return Err(Error::InvalidMarket);
        }
        Ok(match self.rules {
            Rules::Legacy => index.max(0),
            _ => index,
        })
    }

    /// Use the liquidation mark. Exactly at maintenance the position is still safe.
    pub fn health(&self, index: i64, maintenance_bps: u16) -> Result<Health> {
        let index = self.check(index)?;
        if maintenance_bps > 10_000 {
            return Err(Error::InvalidRate);
        }
        let exposure = match self.rules {
            Rules::Legacy => math::legacy_exposure(self.units, index),
            Rules::Signed { .. } => u128::from(self.notional),
            Rules::Marked { .. } => {
                let current = u128::from(self.units) * u128::from(index.unsigned_abs())
                    / u128::from(math::INDEX_SCALE);
                current.max(u128::from(self.notional))
            }
        };
        let maintenance = u64::try_from(exposure * u128::from(maintenance_bps) / 10000)
            .map_err(|_| MathError::Overflow)?;
        let pnl = math::pnl(self.side.sign(), self.units, self.entry, index)?;
        // Marked maintenance can exceed margin even with a gain. Count only payable profit.
        let equity = i128::from(self.margin)
            + match self.rules {
                Rules::Marked { .. } => math::cap_pnl(pnl, self.max_profit),
                _ => pnl,
            };
        Ok(Health {
            equity,
            maintenance,
            liquidatable: equity < i128::from(maintenance),
        })
    }

    /// Preview a normal close at an exit mark before referral splits. Does not authorize execution.
    pub fn close(&self, index: i64, book: Book, percent: u8, fee_bps: u16) -> Result<Close> {
        let index = self.check(index)?;
        if !(1..=100).contains(&percent) {
            return Err(Error::InvalidPercent);
        }
        if fee_bps > 10000 {
            return Err(Error::InvalidRate);
        }
        let oi = if self.side == Side::Long {
            book.long_oi
        } else {
            book.short_oi
        };
        if oi < self.notional || book.skew_scale == 0 {
            return Err(Error::InvalidMarket);
        }
        let part = |n: u64| (u128::from(n) * u128::from(percent) / 100) as u64;
        let units = part(self.units);
        let size = part(self.notional);
        let margin = part(self.margin);
        let cap = part(self.max_profit);
        if units == 0 || size == 0 {
            return Err(Error::InvalidPercent);
        }
        let skew = i128::from(book.long_oi) - i128::from(book.short_oi);
        let delta = -i128::from(size) * i128::from(self.side.sign());
        let (fill, base) = match self.rules {
            Rules::Signed { trader_leverage } | Rules::Marked { trader_leverage } => (
                math::fill_index(index, trader_leverage, skew, delta, book.skew_scale)?,
                size,
            ),
            Rules::Legacy => {
                let fill = math::legacy_fill_index(index, skew, delta, book.skew_scale)?;
                (
                    fill,
                    u64::try_from(math::legacy_exposure(units, fill))
                        .map_err(|_| MathError::Overflow)?,
                )
            }
        };
        let pnl = math::cap_pnl(math::pnl(self.side.sign(), units, self.entry, fill)?, cap);
        let fee_requested = math::bps_ceil(base, fee_bps);
        let payout = math::settle_payout(margin, pnl, fee_requested, 0, book.pool)?;
        Ok(Close {
            fill,
            pnl,
            fee_requested,
            released_reserve: cap,
            payout,
        })
    }
}

/// Free pool after a close, given the total amount reserved before the close.
impl Close {
    pub fn remaining_free(&self, reserved_before: u64) -> Option<u64> {
        self.payout
            .pool_after
            .checked_sub(reserved_before.checked_sub(self.released_reserve)?)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LiquidationRates {
    pub maintenance_bps: u16,
    pub penalty_bps: u16,
    pub reward_bps: u16,
}

impl Position {
    /// None means the liquidation would be refused. The reward is paid before the penalty.
    pub fn liquidation(
        &self,
        index: i64,
        pool: u64,
        rates: LiquidationRates,
    ) -> Result<Option<Payout>> {
        if rates.penalty_bps > 10_000 || rates.reward_bps > 10_000 {
            return Err(Error::InvalidRate);
        }
        let h = self.health(index, rates.maintenance_bps)?;
        if !h.liquidatable {
            return Ok(None);
        }
        let base = match self.rules {
            Rules::Legacy => u64::try_from(math::legacy_exposure(self.units, index))
                .map_err(|_| MathError::Overflow)?,
            Rules::Signed { .. } | Rules::Marked { .. } => self.notional,
        };
        Ok(Some(math::settle_payout(
            self.margin,
            h.equity - i128::from(self.margin),
            math::bps_ceil(base, rates.penalty_bps),
            math::bps_ceil(base, rates.reward_bps),
            pool,
        )?))
    }
}

/// Signed-score entry terms. Supply the applicable market caps after checking product eligibility.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub side: Side,
    pub margin: u64,
    pub leverage_x100: u16,
    pub limit: i64,
    pub referred: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_leverage_x100: u16,
    pub trader_leverage: u16,
    pub side_cap: u64,
    pub fee_bps: u16,
    pub maintenance_bps: u16,
    pub max_profit_bps: u16,
}

#[derive(Debug)]
pub struct Opened {
    pub position: Position,
    pub book: Book,
    pub reserved: u64,
    pub fee: u64,
    pub referral_due: u64,
}

impl Entry {
    /// Use the selected entry index (the same mark used for liquidation).
    /// This is a pure calculation. The original book is never mutated.
    pub fn preview(
        self,
        index: i64,
        mut book: Book,
        reserved: u64,
        limits: Limits,
    ) -> Result<Opened> {
        if limits.fee_bps > 10_000
            || limits.maintenance_bps > 10_000
            || limits.trader_leverage == 0
            || self.leverage_x100 < 100
            || self.leverage_x100 > limits.max_leverage_x100
        {
            return Err(Error::InvalidRate);
        }
        if index.unsigned_abs() > math::MAX_INDEX as u64 || book.skew_scale == 0 {
            return Err(Error::InvalidMarket);
        }
        if reserved > book.pool {
            return Err(Error::Reserve);
        }
        let notional = math::notional_for(self.margin, self.leverage_x100)?;
        let fee = math::bps_ceil(notional, limits.fee_bps);
        if fee >= self.margin {
            return Err(Error::Margin);
        }
        let fill = math::fill_index(
            index,
            limits.trader_leverage,
            i128::from(book.long_oi) - i128::from(book.short_oi),
            i128::from(notional) * i128::from(self.side.sign()),
            book.skew_scale,
        )?;
        let oi = match self.side {
            Side::Long if fill > self.limit => return Err(Error::Limit),
            Side::Short if fill < self.limit => return Err(Error::Limit),
            Side::Long => &mut book.long_oi,
            Side::Short => &mut book.short_oi,
        };
        *oi = oi.checked_add(notional).ok_or(MathError::Overflow)?;
        if *oi > limits.side_cap {
            return Err(Error::SideCap);
        }
        book.pool = book.pool.checked_add(fee).ok_or(MathError::Overflow)?;
        let max_profit = math::max_profit(notional, limits.max_profit_bps)?;
        let referral_due = if self.referred { fee / 10 } else { 0 };
        let reserved = reserved
            .checked_add(max_profit)
            .and_then(|n| n.checked_add(referral_due))
            .ok_or(MathError::Overflow)?;
        if reserved > book.pool {
            return Err(Error::Reserve);
        }
        let units = math::units_for(notional, limits.trader_leverage)?;
        let position = Position {
            side: self.side,
            rules: Rules::Signed {
                trader_leverage: limits.trader_leverage,
            },
            margin: self.margin - fee,
            notional,
            units,
            entry: fill,
            max_profit,
        };
        if units == 0 || position.health(index, limits.maintenance_bps)?.liquidatable {
            return Err(Error::Margin);
        }
        Ok(Opened {
            position,
            book,
            reserved,
            fee,
            referral_due,
        })
    }
}

mod oracle;
pub use oracle::*;
mod market;
pub use market::*;
mod settlement;
pub use settlement::*;
