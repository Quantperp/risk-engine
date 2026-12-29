//! Serialized, in-memory market transitions. Persist the market and position atomically.
use super::*;

const SCALE: u128 = 3_600_000 * 1_000_000;

#[derive(Debug, Clone, Copy, Default)]
pub struct BorrowIndex {
    through_ms: u64,
    long: u128,
    short: u128,
}

impl BorrowIndex {
    pub fn new(now_ms: u64) -> Self {
        Self {
            through_ms: now_ms,
            ..Self::default()
        }
    }

    /// Integrate the previous book over the elapsed interval before changing either side.
    pub fn advance(&mut self, book: Book, now_ms: u64, max_hourly_ppm: u32) -> Result<()> {
        if max_hourly_ppm > 1_000_000 {
            return Err(Error::InvalidRate);
        }
        let elapsed = now_ms.checked_sub(self.through_ms).ok_or(Error::Future)?;
        let total = u128::from(book.long_oi) + u128::from(book.short_oi);
        if total > 0 {
            let rate = u128::from(book.long_oi.abs_diff(book.short_oi))
                * u128::from(max_hourly_ppm)
                / total;
            let side = if book.long_oi > book.short_oi {
                &mut self.long
            } else {
                &mut self.short
            };
            *side = side
                .checked_add(rate * u128::from(elapsed))
                .ok_or(MathError::Overflow)?;
        }
        self.through_ms = now_ms;
        Ok(())
    }

    fn value(&self, side: Side) -> u128 {
        match side {
            Side::Long => self.long,
            Side::Short => self.short,
        }
    }

    pub fn checkpoint(&self, side: Side) -> BorrowCheckpoint {
        BorrowCheckpoint {
            side,
            paid: self.value(side),
            remainder: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BorrowCheckpoint {
    side: Side,
    paid: u128,
    remainder: u128,
}

impl BorrowCheckpoint {
    /// Carry fractional micro-USDC across collections, including partial reductions.
    pub fn collect(
        &mut self,
        index: BorrowIndex,
        mut ledger: Ledger,
        mut account: Account,
    ) -> Result<(Ledger, Account, u64)> {
        let p = &mut account.position;
        if !matches!(p.rules, Rules::Marked { .. })
            || p.side != self.side
            || p.notional == 0
            || p.units == 0
        {
            return Err(Error::InvalidPosition);
        }
        let own = match p.side {
            Side::Long => ledger.book.long_oi,
            Side::Short => ledger.book.short_oi,
        };
        if own < p.notional || ledger.reserved > ledger.book.pool {
            return Err(Error::InvalidMarket);
        }
        let current = index.value(self.side);
        let delta = current.checked_sub(self.paid).ok_or(Error::Future)?;
        // Split whole multiples before multiplying. Even the largest elapsed interval
        // can only consume the position's remaining isolated margin.
        let fraction = (delta % SCALE) * u128::from(p.notional) + self.remainder;
        let due = (delta / SCALE) * u128::from(p.notional) + fraction / SCALE;
        let fee = due.min(u128::from(p.margin)) as u64;
        ledger.book.pool = ledger
            .book
            .pool
            .checked_add(fee)
            .ok_or(MathError::Overflow)?;
        p.margin -= fee;
        self.paid = current;
        self.remainder = fraction % SCALE;
        Ok((ledger, account, fee))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub oracle: Oracle,
    pub limits: Limits,
    pub max_gap: u64,
    pub max_imbalance: u64,
    pub max_hourly_ppm: u32,
    pub penalty_bps: u16,
    pub reward_bps: u16,
    pub timeout_sec: u32,
}

#[derive(Debug)]
pub struct GuardedMarket {
    ledger: Ledger,
    policy: Policy,
    index: BorrowIndex,
    last_slot: u64,
    last_observed_ms: u64,
}

/// Non-copyable handle. A full exit consumes the open account.
#[derive(Debug)]
pub struct GuardedPosition {
    market: [u8; 32],
    account: Option<Account>,
    checkpoint: BorrowCheckpoint,
}

impl GuardedPosition {
    pub fn account(&self) -> Option<Account> {
        self.account
    }
    pub fn request_close(
        &mut self,
        slot: u64,
        requested_unix: u64,
        percent: u8,
        limit: i64,
    ) -> Result<()> {
        let account = self.account.as_mut().ok_or(Error::InvalidPosition)?;
        account.position.check_reduction(percent)?;
        account.order = Order::PendingClose {
            slot,
            requested_unix,
            percent,
            limit,
        };
        Ok(())
    }
}

#[derive(Debug)]
pub struct Assessment {
    pub health: Health,
    pub borrow_fee: u64,
    /// Loss beyond isolated collateral, never charged to another account.
    pub uncovered_loss: u128,
    pub market: MarketStatus,
}

#[derive(Debug, Clone, Copy)]
pub struct MarketStatus {
    pub imbalance_exceeded: bool,
    pub gap_exceeded: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    KeeperClose,
    SelfClose,
    Liquidate,
}

#[derive(Debug)]
pub struct Execution {
    pub settlement: Settlement,
    pub borrow_fee: u64,
}

impl GuardedMarket {
    pub fn new(ledger: Ledger, policy: Policy, now_ms: u64) -> Result<Self> {
        policy.oracle.validate()?;
        if policy.max_hourly_ppm > 1_000_000
            || policy.penalty_bps > 10_000
            || policy.reward_bps > 10_000
            || policy.limits.maintenance_bps > 10_000
            || policy.limits.fee_bps > 10_000
            || ledger.team_bps > 5000
            || (1..1000).contains(&ledger.team_bps)
        {
            return Err(Error::InvalidRate);
        }
        if !(1..=300).contains(&policy.timeout_sec) {
            return Err(Error::InvalidTimeout);
        }
        if ledger.reserved > ledger.book.pool {
            return Err(Error::Reserve);
        }
        Ok(Self {
            ledger,
            policy,
            index: BorrowIndex::new(now_ms),
            last_slot: 0,
            last_observed_ms: 0,
        })
    }

    pub fn ledger(&self) -> Ledger {
        self.ledger
    }

    fn read(&self, reports: Reports, now_ms: u64) -> Result<(Observation, BorrowIndex)> {
        if reports.slot < self.last_slot || reports.primary.observed_ms < self.last_observed_ms {
            return Err(Error::Stale);
        }
        let obs = reports.verify(self.policy.oracle, now_ms)?;
        let mut index = self.index;
        index.advance(self.ledger.book, now_ms, self.policy.max_hourly_ppm)?;
        Ok((obs, index))
    }

    fn commit(&mut self, obs: Observation, index: BorrowIndex, ledger: Ledger) {
        self.index = index;
        self.ledger = ledger;
        self.last_slot = obs.slot;
        self.last_observed_ms = obs.primary.observed_ms;
    }

    fn status(&self, marks: Marks) -> MarketStatus {
        let b = self.ledger.book;
        MarketStatus {
            imbalance_exceeded: b.long_oi.abs_diff(b.short_oi) > self.policy.max_imbalance,
            gap_exceeded: marks.exit.abs_diff(marks.liquidation) > self.policy.max_gap,
        }
    }

    /// Advance both sides and report risk limits without reading individual positions.
    pub fn tick(&mut self, reports: Reports, now_ms: u64) -> Result<MarketStatus> {
        let (obs, index) = self.read(reports, now_ms)?;
        let status = self.status(obs.matching_marks(Side::Long)?);
        self.commit(obs, index, self.ledger);
        Ok(status)
    }

    pub fn open(&mut self, entry: Entry, reports: Reports, now_ms: u64) -> Result<GuardedPosition> {
        let (obs, index) = self.read(reports, now_ms)?;
        let p = self.policy;
        let opened =
            self.ledger
                .preview_guarded(entry, obs, p.limits, p.max_gap, p.max_imbalance)?;
        self.commit(
            obs,
            index,
            Ledger {
                book: opened.book,
                reserved: opened.reserved,
                ..self.ledger
            },
        );
        Ok(GuardedPosition {
            market: p.oracle.market,
            checkpoint: index.checkpoint(entry.side),
            account: Some(Account {
                position: opened.position,
                entry_fee: opened.fee,
                pending_referral: entry.referred.then_some(opened.referral_due),
                order: Order::Open,
            }),
        })
    }

    fn accrue(
        &self,
        pos: &GuardedPosition,
        index: BorrowIndex,
    ) -> Result<(Ledger, Account, u64, BorrowCheckpoint)> {
        if pos.market != self.policy.oracle.market {
            return Err(Error::InvalidMarket);
        }
        let mut cp = pos.checkpoint;
        let (ledger, account, fee) = cp.collect(
            index,
            self.ledger,
            pos.account.ok_or(Error::InvalidPosition)?,
        )?;
        Ok((ledger, account, fee, cp))
    }

    pub fn assess(
        &self,
        pos: &GuardedPosition,
        reports: Reports,
        now_ms: u64,
    ) -> Result<Assessment> {
        let (obs, index) = self.read(reports, now_ms)?;
        let (_, a, borrow_fee, _) = self.accrue(pos, index)?;
        let marks = obs.matching_marks(a.position.side)?;
        let health = a
            .position
            .health(marks.liquidation, self.policy.limits.maintenance_bps)?;
        Ok(Assessment {
            borrow_fee,
            uncovered_loss: health.equity.min(0).unsigned_abs(),
            health,
            market: self.status(marks),
        })
    }

    /// All mutations follow successful checks. A healthy liquidation returns None.
    pub fn execute(
        &mut self,
        pos: &mut GuardedPosition,
        reports: Reports,
        now_ms: u64,
        action: Action,
    ) -> Result<Option<Execution>> {
        let (obs, index) = self.read(reports, now_ms)?;
        let (ledger, a, borrow_fee, cp) = self.accrue(pos, index)?;
        let p = self.policy;
        let settlement = match action {
            Action::KeeperClose => ledger.execute_close(a, obs, p.limits.fee_bps)?,
            Action::SelfClose => ledger.self_close(a, obs, p.limits.fee_bps, p.timeout_sec)?,
            Action::Liquidate => {
                let rates = LiquidationRates {
                    maintenance_bps: p.limits.maintenance_bps,
                    penalty_bps: p.penalty_bps,
                    reward_bps: p.reward_bps,
                };
                let Some(s) = ledger.liquidate(a, obs, rates)? else {
                    return Ok(None);
                };
                s
            }
        };
        self.commit(obs, index, settlement.next);
        pos.account = settlement.remaining;
        pos.checkpoint = cp;
        Ok(Some(Execution {
            settlement,
            borrow_fee,
        }))
    }
}
