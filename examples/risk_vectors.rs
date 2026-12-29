//! Emit reproducible composition checks for Lean, including values on both sides of expiry.
use quantperp_risk::*;
fn main() {
    let trade = TradeState {
        dir: 1,
        size: 100_000_000,
        avg_entry: 100_000_000,
        margin: 100_000_000,
        cash: 0,
        units: 1_000_000,
    };
    for side in [Side::Long, Side::Short] {
        let sign = if side == Side::Long { 1 } else { -1 };
        let p = Position {
            side,
            rules: Rules::Signed { trader_leverage: 1 },
            margin: 1000000000,
            notional: 5000000000,
            units: 50000000,
            entry: 100000000,
            max_profit: 500000000,
        };
        let marked = Position {
            rules: Rules::Marked { trader_leverage: 1 },
            ..p
        };
        for index in [
            -200_000_000,
            0,
            85_000_000,
            100_000_000,
            115_000_001,
            200_000_000,
        ] {
            for rate in [0, 500, 9999] {
                let h = marked.health(index, rate).unwrap();
                println!(
                    "marked {} {} {index} {rate} {}",
                    p.notional, p.units, h.maintenance
                );
            }
        }
        let account = Account {
            position: marked,
            order: Order::Open,
            entry_fee: 0,
            pending_referral: None,
        };
        for other in [0, 1_000_000_000, 5_000_000_000, 10_000_000_000] {
            let (long_oi, short_oi) = if sign == 1 {
                (p.notional, other)
            } else {
                (other, p.notional)
            };
            let ledger = Ledger {
                book: Book {
                    long_oi,
                    short_oi,
                    skew_scale: 1,
                    pool: p.notional,
                },
                reserved: p.max_profit,
                team_bps: 0,
            };
            for ms in [1, 123456, 3_600_000, 1_000_000_000] {
                let mut idx = BorrowIndex::new(0);
                let mut cp = idx.checkpoint(side);
                idx.advance(ledger.book, ms, 1000).unwrap();
                let (_, _, fee) = cp.collect(idx, ledger, account).unwrap();
                println!(
                    "borrow {sign} {long_oi} {short_oi} {} {} {ms} 1000 {fee}",
                    p.notional, p.margin
                );
            }
        }
        for px in [1, 82, 100, 118, 200] {
            let s = Snapshot {
                trade,
                feed: Feed::Single(px * 1_000_000),
                observed_ms: 10000,
                posted_ms: 11000,
                state_ms: 11000,
            };
            let obs = Observation {
                primary: s,
                witness: s,
                slot: 9,
                now_ms: 12000,
                max_age_ms: 30000,
            };
            for rate in [0, 1000, 2500, 5000] {
                let ledger = Ledger {
                    team_bps: rate,
                    reserved: 1_000_000_000,
                    book: Book {
                        long_oi: p.notional,
                        short_oi: p.notional,
                        skew_scale: 500_000_000_000,
                        pool: 5_000_000_000,
                    },
                };
                for referred in [false, true] {
                    for pct in 1..=100 {
                        let entry = 5_000_097;
                        let a = Account {
                            position: p,
                            entry_fee: entry,
                            pending_referral: referred.then_some(entry / 10),
                            order: Order::PendingClose {
                                slot: 5,
                                requested_unix: 8,
                                percent: pct,
                                limit: if sign == 1 { i64::MIN } else { i64::MAX },
                            },
                        };
                        let emit = |gross: u64, q: Settlement, n: u8| {
                            println!(
                                "fees {} {} {} {} {} {} {} {} {} {} {} {} {}",
                                u8::from(referred),
                                gross,
                                ledger.reserved,
                                p.max_profit,
                                entry,
                                n,
                                q.fee_collected,
                                q.penalty_collected,
                                rate,
                                q.referral,
                                q.team,
                                q.next.book.pool,
                                q.next.reserved
                            )
                        };
                        let mark = px as i64 * 1_000_000;
                        emit(
                            p.close(mark, ledger.book, pct, 10)
                                .unwrap()
                                .payout
                                .pool_after,
                            ledger.execute_close(a, obs, 10).unwrap(),
                            pct,
                        );
                        let rates = LiquidationRates {
                            maintenance_bps: 500,
                            penalty_bps: 50,
                            reward_bps: 10,
                        };
                        if pct == 100 {
                            if let Some(raw) = p.liquidation(mark, ledger.book.pool, rates).unwrap()
                            {
                                emit(
                                    raw.pool_after,
                                    ledger.liquidate(a, obs, rates).unwrap().unwrap(),
                                    100,
                                );
                            }
                        }
                    }
                }
            }
        }

        let book = Book {
            long_oi: 5_000_000_101,
            short_oi: 6_000_000_011,
            skew_scale: 500_000_000_003,
            pool: 900_000_000,
        };
        for legacy in [false, true] {
            let pos = Position {
                rules: if legacy { Rules::Legacy } else { p.rules },
                notional: p.notional + 17,
                units: p.units + 23,
                margin: p.margin + 33,
                max_profit: p.max_profit + 41,
                ..p
            };
            for pct in 1..=100 {
                for idx in [-200000000, 0, 1, 84000001, 100000000, 115000000, 500000000] {
                    let q = pos.close(idx, book, pct, 13).unwrap();
                    println!("close {} {sign} {} {} {} {} {} {idx} 1 {} {} {} 13 {} {pct} {} {} {} {} {}",legacy as u8,pos.margin,pos.notional,pos.units,pos.max_profit,pos.entry,book.long_oi,book.short_oi,book.skew_scale,book.pool,q.fill,q.pnl,q.fee_requested,q.payout.to_user,q.payout.pool_after);
                }
            }
        }
        for price in [
            50000000, 84999999, 85000000, 100000000, 115000000, 115000001, 160000000,
        ] {
            for average in [75000000, 100000000, 130000000] {
                for t in [0, 9999, 10000, 10001, 40000, 40001] {
                    let s = Snapshot {
                        trade,
                        feed: Feed::Paired { price, average },
                        observed_ms: t,
                        posted_ms: 20000,
                        state_ms: 30000,
                    };
                    let m = s.marks(side, 40000, 30000);
                    println!("fresh {t} 20000 30000 40000 30000 {}", m.is_ok() as u8);
                    if let Ok(m) = m {
                        println!(
                            "paired {sign} {price} {average} {} {}",
                            m.exit, m.liquidation
                        );
                        let h = p.health(m.liquidation, 500).unwrap();
                        println!(
                            "is_liquidatable {} {sign} {} {} {} {} 500 {}",
                            p.margin,
                            p.units,
                            p.entry,
                            m.liquidation,
                            p.notional,
                            h.liquidatable as u8
                        );
                    }
                }
            }
        }
    }
}
