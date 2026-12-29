//! Prints inputs and results of the money math, one call per line, for the Lean model to check
//! (lean/Check.lean). Only calls that return `Ok` are printed: the model has no number widths.
//! Usage: cargo run -p quantperp-math --example lean_vectors -- <count> | (cd lean && lake exe check)
use quantperp_math::*;

/// A small fixed generator, so every run prints the same lines.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Mixes sizes: small numbers, token-sized numbers and the full width.
    fn amount(&mut self) -> u64 {
        match self.next() % 4 {
            0 => self.next() % 1_000,
            1 => self.next() % 1_000_000_000_000,
            2 => self.next() % 1_000_000_000_000_000_000,
            _ => self.next(),
        }
    }
    fn signed(&mut self, bound: u64) -> i64 {
        let v = (self.next() % bound) as i64;
        if self.next() % 2 == 0 {
            v
        } else {
            -v
        }
    }
    fn side(&mut self) -> i8 {
        if self.next() % 2 == 0 {
            1
        } else {
            -1
        }
    }
}

fn main() {
    let count: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10_000);
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let max_index = MAX_INDEX as u64;
    for _ in 0..count {
        let (a, bps) = (r.amount(), (r.next() % 10_001) as u16);
        println!("bps_ceil {a} {bps} {}", bps_ceil(a, bps));
        if let Ok(v) = max_profit(a, bps) {
            println!("max_profit {a} {bps} {v}");
        }

        let (units, entry, exit, side) = (
            r.amount(),
            r.signed(max_index),
            r.signed(max_index),
            r.side(),
        );
        let profit = pnl(side, units, entry, exit);
        if let Ok(v) = profit {
            println!("pnl {side} {units} {entry} {exit} {v}");
        }

        let cap = r.amount();
        let raw = profit.unwrap_or(0);
        println!("cap_pnl {raw} {cap} {}", cap_pnl(raw, cap));

        let (margin, fee, reward, pool) = (
            r.amount(),
            r.amount() % 1_000_000_000,
            r.amount() % 1_000_000_000,
            r.amount(),
        );
        if let Ok(p) = settle_payout(margin, raw, fee, reward, pool) {
            println!(
                "settle_payout {margin} {raw} {fee} {reward} {pool} {} {} {}",
                p.to_user, p.to_liquidator, p.pool_after
            );
        }

        let (notional, maint) = (r.amount(), (r.next() % 10_001) as u16);
        if let Ok(v) = is_liquidatable(margin, side, units, entry, exit, notional, maint) {
            println!(
                "is_liquidatable {margin} {side} {units} {entry} {exit} {notional} {maint} {}",
                v as u8
            );
        }

        let (amount, balance, shares) = (r.amount(), r.amount().max(1), r.amount().max(1));
        if let Ok(v) = shares_for_deposit(amount, balance, shares) {
            println!("shares_for_deposit {amount} {balance} {shares} {v}");
        }
        let burn = r.amount() % shares.saturating_add(1).max(1);
        if let Ok(v) = amount_for_shares(burn, balance, shares) {
            println!("amount_for_shares {burn} {balance} {shares} {v}");
        }
    }
}
