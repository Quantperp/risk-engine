use super::*;

/// Raw arithmetic input for parity checks. Use GuardedMarket for signed observations.
#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub primary: Snapshot,
    pub witness: Snapshot,
    pub slot: u64,
    pub now_ms: u64,
    pub max_age_ms: u64,
}

impl Observation {
    pub(crate) fn matching_marks(&self, side: Side) -> Result<Marks> {
        let marks = self.primary.marks(side, self.now_ms, self.max_age_ms)?;
        let other = self.witness.marks(side, self.now_ms, self.max_age_ms)?;
        let values = |s: Snapshot| match s.feed {
            Feed::Single(p) => (p, None),
            Feed::Paired { price, average } => (price, Some(average)),
        };
        if self.slot == 0
            || marks != other
            || self.primary.trade != self.witness.trade
            || values(self.primary) != values(self.witness)
            || self.primary.observed_ms != self.witness.observed_ms
        {
            return Err(Error::InvalidMarket);
        }
        Ok(marks)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Order {
    Open,
    PendingAdd {
        margin: u64,
    },
    PendingClose {
        slot: u64,
        requested_unix: u64,
        percent: u8,
        limit: i64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Account {
    pub position: Position,
    pub order: Order,
    pub entry_fee: u64,
    /// None for an unreferred position.
    pub pending_referral: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Ledger {
    pub book: Book,
    pub reserved: u64,
    pub team_bps: u16,
}

#[derive(Debug)]
pub struct Settlement {
    pub next: Ledger,
    pub remaining: Option<Account>,
    pub user: u64,
    pub refund: u64,
    pub liquidator: u64,
    pub referral: u64,
    pub team: u64,
    pub fee_collected: u64,
    pub penalty_collected: u64,
    /// Theoretical loss exceeding the closed margin. Never credited to the pool.
    pub uncovered_loss: u128,
}

fn part(amount: u64, num: u16, den: u16) -> u64 {
    (u128::from(amount) * u128::from(num) / u128::from(den)) as u64
}
fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(Error::Math(MathError::Overflow))
}
fn sub(a: u64, b: u64) -> Result<u64> {
    a.checked_sub(b).ok_or(Error::Reserve)
}

struct Distribution {
    payout: Payout,
    percent: u8,
    fee: u64,
    penalty: u64,
    uncovered_loss: u128,
    refund: u64,
}

impl Position {
    /// Check the request before any fill. A partial close must leave 10 USDC.
    pub fn check_reduction(&self, percent: u8) -> Result<()> {
        if !(1..=100).contains(&percent) {
            return Err(Error::InvalidPercent);
        }
        if percent < 100 && self.margin - part(self.margin, percent.into(), 100) < 10_000_000 {
            return Err(Error::CloseLeavesDust);
        }
        Ok(())
    }
}

impl Ledger {
    /// Evaluate a user's own pending close after the keeper grace period.
    /// The timeout must come from the same authenticated config as the fee.
    pub fn self_close(
        self,
        a: Account,
        obs: Observation,
        fee_bps: u16,
        timeout_sec: u32,
    ) -> Result<Settlement> {
        if !(1..=300).contains(&timeout_sec) {
            return Err(Error::InvalidTimeout);
        }
        let Order::PendingClose { requested_unix, .. } = a.order else {
            return Err(Error::InvalidPosition);
        };
        let elapsed = (obs.now_ms / 1000)
            .checked_sub(requested_unix)
            .ok_or(Error::Future)?;
        if elapsed < u64::from(timeout_sec) {
            return Err(Error::TooEarly);
        }
        self.execute_close(a, obs, fee_bps)
    }

    /// Evaluate a pending close for an eligible open market.
    pub fn execute_close(self, a: Account, obs: Observation, fee_bps: u16) -> Result<Settlement> {
        let Order::PendingClose {
            slot,
            requested_unix,
            percent,
            limit,
        } = a.order
        else {
            return Err(Error::InvalidPosition);
        };
        a.position.check_reduction(percent)?;
        let marks = obs.matching_marks(a.position.side)?;
        if obs.slot <= slot || obs.primary.observed_ms / 1000 <= requested_unix {
            return Err(Error::Stale);
        }
        let close = a.position.close(marks.exit, self.book, percent, fee_bps)?;
        if match a.position.side {
            Side::Long => close.fill < limit,
            Side::Short => close.fill > limit,
        } {
            return Err(Error::Limit);
        }
        let equity = i128::from(part(a.position.margin, percent.into(), 100)) + close.pnl;
        let available = equity.clamp(
            0,
            i128::from(part(a.position.margin, percent.into(), 100)) + i128::from(self.book.pool),
        );
        let fee = i128::from(close.fee_requested).min(available) as u64;
        self.distribute(
            a,
            Distribution {
                payout: close.payout,
                percent,
                fee,
                penalty: 0,
                uncovered_loss: equity.min(0).unsigned_abs(),
                refund: 0,
            },
        )
    }

    pub fn liquidate(
        self,
        a: Account,
        obs: Observation,
        rates: LiquidationRates,
    ) -> Result<Option<Settlement>> {
        let index = obs.matching_marks(a.position.side)?.liquidation;
        let Some(payout) = a.position.liquidation(index, self.book.pool, rates)? else {
            return Ok(None);
        };
        let equity = a.position.health(index, rates.maintenance_bps)?.equity;
        let available = equity.clamp(
            0,
            i128::from(a.position.margin) + i128::from(self.book.pool),
        );
        // An underwater position has no collectible fee. Pending margin is refunded separately.
        let penalty = if available == 0 {
            0
        } else {
            u64::try_from(available - i128::from(payout.to_user) - i128::from(payout.to_liquidator))
                .map_err(|_| MathError::Overflow)?
        };
        let refund = match a.order {
            Order::PendingAdd { margin } => margin,
            _ => 0,
        };
        self.distribute(
            a,
            Distribution {
                payout,
                percent: 100,
                fee: 0,
                penalty,
                uncovered_loss: equity.min(0).unsigned_abs(),
                refund,
            },
        )
        .map(Some)
    }

    fn distribute(mut self, a: Account, d: Distribution) -> Result<Settlement> {
        if self.team_bps > 5000 || (1..1000).contains(&self.team_bps) {
            return Err(Error::InvalidRate);
        }
        let p = a.position;
        let pending = a.pending_referral.unwrap_or(0);
        if a.pending_referral.is_some() && pending != a.entry_fee / 10 {
            return Err(Error::InvalidPosition);
        }
        if self.reserved > self.book.pool || add(pending, p.max_profit)? > self.reserved {
            return Err(Error::Reserve);
        }
        let slice = |v| part(v, d.percent.into(), 100);
        let left = |v| v - slice(v);
        let entry_left = left(a.entry_fee);
        let next_pending = a.pending_referral.map(|_| entry_left / 10);
        let vested = sub(pending, next_pending.unwrap_or(0))?;
        let referral = if a.pending_referral.is_some() {
            add(vested, d.fee / 10)?
        } else {
            0
        };
        self.reserved = sub(self.reserved, add(slice(p.max_profit), vested)?)?;
        let pool = sub(d.payout.pool_after, referral)?;
        let free = sub(pool, self.reserved)?;
        let share = |v| part(v, self.team_bps, 10000);
        let team = add(
            share(add(slice(a.entry_fee), d.fee)?).saturating_sub(referral),
            share(d.penalty),
        )?
        .min(free);
        self.book.pool = sub(pool, team)?;
        let oi = match p.side {
            Side::Long => &mut self.book.long_oi,
            Side::Short => &mut self.book.short_oi,
        };
        if *oi < p.notional {
            return Err(Error::InvalidMarket);
        }
        *oi -= slice(p.notional);
        let remaining = (d.percent < 100).then(|| Account {
            position: Position {
                margin: left(p.margin),
                notional: left(p.notional),
                units: left(p.units),
                max_profit: left(p.max_profit),
                ..p
            },
            order: Order::Open,
            entry_fee: entry_left,
            pending_referral: next_pending,
        });
        Ok(Settlement {
            next: self,
            remaining,
            user: add(d.payout.to_user, d.refund)?,
            refund: d.refund,
            liquidator: d.payout.to_liquidator,
            referral,
            team,
            fee_collected: d.fee,
            penalty_collected: d.penalty,
            uncovered_loss: d.uncovered_loss,
        })
    }
}

/// Pool-wide totals, including open interest from other markets.
#[derive(Clone, Copy, Debug)]
pub struct Liquidity {
    pub total_oi: u64,
    pub total_shares: u64,
    pub fee_bps: u16,
}

impl Ledger {
    /// Return the withdrawal and the resulting pool. Debit owner and total shares at commit.
    pub fn withdraw(
        self,
        totals: Liquidity,
        owned: u64,
        shares: u64,
        minimum: u64,
    ) -> Result<(u64, Self)> {
        if totals.fee_bps > 10_000 || self.team_bps > 5000 || (1..1000).contains(&self.team_bps) {
            return Err(Error::InvalidRate);
        }
        if shares == 0 || shares > owned || owned > totals.total_shares {
            return Err(Error::InvalidPosition);
        }
        if shares == totals.total_shares && self.reserved != 0 {
            return Err(Error::Reserve);
        }
        let hold = part(
            math::bps_ceil(totals.total_oi, totals.fee_bps),
            self.team_bps,
            10000,
        );
        let free = sub(self.book.pool, self.reserved)?.saturating_sub(hold);
        let paid = math::amount_for_shares(shares, free, totals.total_shares)?;
        if paid == 0 {
            return Err(Error::Reserve);
        }
        if paid < minimum {
            return Err(Error::Limit);
        }
        let mut after = self;
        after.book.pool = sub(self.book.pool, paid)?;
        Ok((paid, after))
    }
}

impl Ledger {
    /// Preview a new marked position with authenticated market limits.
    /// Divergence and imbalance limits apply only to entries, never to exits.
    pub(crate) fn preview_guarded(
        self,
        entry: Entry,
        observation: Observation,
        limits: Limits,
        max_gap: u64,
        max_imbalance: u64,
    ) -> Result<Opened> {
        let marks = observation.matching_marks(entry.side)?;
        if !matches!(observation.primary.feed, Feed::Paired { .. }) {
            return Err(Error::InvalidMarket);
        }
        if marks.exit.abs_diff(marks.liquidation) > max_gap {
            return Err(Error::DivergentMarks);
        }
        let mut opened = entry.preview(marks.liquidation, self.book, self.reserved, limits)?;
        let before = self.book.long_oi.abs_diff(self.book.short_oi);
        let after = opened.book.long_oi.abs_diff(opened.book.short_oi);
        if after > max_imbalance && after >= before {
            return Err(Error::Imbalance);
        }
        opened.position.rules = Rules::Marked {
            trader_leverage: limits.trader_leverage,
        };
        if opened
            .position
            .health(marks.liquidation, limits.maintenance_bps)?
            .liquidatable
        {
            return Err(Error::Margin);
        }
        Ok(opened)
    }
}
