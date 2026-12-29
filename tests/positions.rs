use quantperp_risk::*;
const U: u64 = 1_000_000;
fn position(side: Side) -> Position {
    Position {
        side,
        rules: Rules::Signed { trader_leverage: 1 },
        margin: 1000 * U,
        notional: 5000 * U,
        units: 50 * U,
        entry: 100_000_000,
        max_profit: 500 * U,
    }
}
fn book() -> Book {
    Book {
        long_oi: 5000 * U,
        short_oi: 5000 * U,
        skew_scale: 500000 * U,
        pool: 5000 * U,
    }
}
fn snapshot() -> Snapshot {
    Snapshot {
        feed: Feed::Paired {
            price: 110 * U,
            average: 102 * U,
        },
        observed_ms: 10_000,
        posted_ms: 11_000,
        state_ms: 12_000,
        trade: TradeState {
            dir: 1,
            size: 100_000_000,
            avg_entry: 100 * U,
            margin: 100 * U,
            cash: 0,
            units: U,
        },
    }
}

#[test]
fn paired_feed_to_payout() {
    let m = snapshot().marks(Side::Long, 40_000, 30_000).unwrap();
    assert_eq!(
        m,
        Marks {
            exit: 102_000_000,
            liquidation: 110_000_000
        }
    );
    let p = position(Side::Long);
    assert_eq!(
        p.health(m.liquidation, 500).unwrap(),
        Health {
            equity: 1_500_000_000,
            maintenance: 250 * U,
            liquidatable: false
        }
    );
    let close = p.close(m.exit, book(), 100, 10).unwrap();
    assert_eq!(close.fill, 101_500_000);
    assert_eq!(close.pnl, 75_000_000);
    assert_eq!(close.fee_requested, 5 * U);
    assert_eq!(
        close.payout,
        Payout {
            to_user: 1070 * U,
            to_liquidator: 0,
            pool_after: 4930 * U
        }
    );
    let s = snapshot().marks(Side::Short, 40_000, 30_000).unwrap();
    assert_eq!(
        s,
        Marks {
            exit: 110_000_000,
            liquidation: 102_000_000
        }
    );
    assert_eq!(
        position(Side::Short)
            .close(s.exit, book(), 100, 10)
            .unwrap()
            .payout
            .to_user,
        470 * U
    );
}

#[test]
fn liquidation_boundary_one_tick_either_side() {
    for (side, at, step) in [(Side::Long, 85_000_000, -1), (Side::Short, 115_000_000, 1)] {
        let p = position(side);
        for i in -100..=100 {
            let index = at + step * i;
            let h = p.health(index, 500).unwrap();
            assert_eq!(h.liquidatable, i > 0);
            assert_eq!(
                h.liquidatable,
                quantperp_math::is_liquidatable(
                    p.margin,
                    -step as i8,
                    p.units,
                    p.entry,
                    index,
                    p.notional,
                    500
                )
                .unwrap()
            );
        }
    }
}

#[test]
fn all_close_percentages_conserve_and_keep_other_reserves() {
    for side in [Side::Long, Side::Short] {
        let p = position(side);
        for pct in 1..=100 {
            for i in [-1_000_000_000, 0, 100_000_000, 1_000_000_000] {
                let c = p.close(i, book(), pct, 10).unwrap();
                let m = p.margin * u64::from(pct) / 100;
                assert_eq!(c.payout.to_user + c.payout.pool_after, m + book().pool);
                assert!(c.pnl <= i128::from(c.released_reserve));
                assert!(c.remaining_free(book().pool).is_some());
                assert!(c.remaining_free(0).is_none());
            }
        }
    }
}

#[test]
fn bad_data_cannot_create_a_quote() {
    let mut s = snapshot();
    assert_eq!(s.marks(Side::Long, 40001, 30000), Err(Error::Stale));
    assert_eq!(s.marks(Side::Short, 11999, 30000), Err(Error::Future));
    s.feed = Feed::Paired {
        price: 100,
        average: 0,
    };
    assert_eq!(s.marks(Side::Long, 12000, 30000), Err(Error::InvalidMarket));
    s.feed = Feed::Single(100 * U);
    s.trade.units = 0;
    assert_eq!(
        s.marks(Side::Long, 12000, 30000),
        Err(Error::Math(MathError::DivByZero))
    );
    let p = position(Side::Long);
    assert_eq!(p.health(0, 10001), Err(Error::InvalidRate));
    assert_eq!(p.close(0, book(), 0, 10), Err(Error::InvalidPercent));
    assert_eq!(
        p.close(
            0,
            Book {
                long_oi: 1,
                ..book()
            },
            100,
            10
        ),
        Err(Error::InvalidMarket)
    );
    assert_eq!(
        p.close(
            0,
            Book {
                pool: u64::MAX,
                ..book()
            },
            100,
            10
        ),
        Err(Error::Math(MathError::Overflow))
    );
}

#[test]
fn replay_all_web_close_vectors() {
    let mut n = 0;
    for line in include_str!("close-vectors.csv").lines().skip(1) {
        let v: Vec<i128> = line.split(',').map(|x| x.parse().unwrap()).collect();
        assert_eq!(v.len(), 18);
        let p = Position {
            side: if v[1] == 1 { Side::Long } else { Side::Short },
            rules: if v[0] == 1 {
                Rules::Legacy
            } else {
                Rules::Signed {
                    trader_leverage: v[8] as u16,
                }
            },
            margin: v[2] as u64,
            notional: v[3] as u64,
            units: v[4] as u64,
            max_profit: v[5] as u64,
            entry: v[6] as i64,
        };
        let b = Book {
            long_oi: v[9] as u64,
            short_oi: v[10] as u64,
            skew_scale: v[11] as u64,
            pool: v[13] as u64,
        };
        let c = p.close(v[7] as i64, b, 100, v[12] as u16).unwrap();
        assert_eq!(
            [
                c.fill as i128,
                c.pnl,
                c.fee_requested as i128,
                c.payout.to_user as i128
            ],
            v[14..],
            "row {n}"
        );
        n += 1;
    }
    assert_eq!(n, 4000);
}

#[test]
fn reward_has_priority_but_cannot_exceed_remaining_equity() {
    let rates = LiquidationRates {
        maintenance_bps: 500,
        penalty_bps: 100,
        reward_bps: 50,
    };
    let p = position(Side::Long);
    assert_eq!(p.liquidation(85_000_000, 5000 * U, rates), Ok(None));
    for (index, user, reward, pool) in [
        (84_000_000, 125, 25, 5850),
        (80_200_000, 0, 10, 5990),
        (79_000_000, 0, 0, 6000),
    ] {
        let payout = p.liquidation(index, 5000 * U, rates).unwrap().unwrap();
        assert_eq!(
            payout,
            Payout {
                to_user: user * U,
                to_liquidator: reward * U,
                pool_after: pool * U
            }
        );
    }
}

#[test]
fn legacy_maintenance_tracks_exposure_at_nonnegative_index() {
    for side in [Side::Long, Side::Short] {
        let p = Position {
            rules: Rules::Legacy,
            ..position(side)
        };
        for i in [
            -50_000_000,
            0,
            1,
            78_947_369,
            84_000_000,
            100_000_000,
            120_000_000,
        ] {
            let h = p.health(i, 500).unwrap();
            let expected = quantperp_math::legacy_is_liquidatable(
                p.margin,
                if side == Side::Long { 1 } else { -1 },
                p.units,
                p.entry,
                i,
                500,
            )
            .unwrap();
            assert_eq!(h.liquidatable, expected);
        }
    }
}

#[test]
fn opening_then_closing_both_sides_conserves_pool_and_fee_reserves() {
    let limits = Limits {
        max_leverage_x100: 500,
        trader_leverage: 1,
        side_cap: 10000 * U,
        fee_bps: 10,
        maintenance_bps: 500,
        max_profit_bps: 1000,
    };
    for side in [Side::Long, Side::Short] {
        let entry = Entry {
            margin: 1000 * U,
            side,
            limit: if side == Side::Long {
                100_500_000
            } else {
                99_500_000
            },
            leverage_x100: 500,
            referred: true,
        };
        let q = entry.preview(100_000_000, book(), 0, limits).unwrap();
        assert_eq!(q.position.entry, entry.limit);
        assert_eq!(q.position.margin, 995 * U);
        assert_eq!(q.reserved, 500_500_000);
        assert_eq!(q.referral_due, 500_000);
        assert_eq!(q.book.pool, 5005 * U);
        let c = q.position.close(100_000_000, q.book, 100, 10).unwrap();
        assert_eq!(c.pnl, 0);
        assert_eq!(c.payout.to_user, 990 * U);
        assert_eq!(c.payout.pool_after, 5010 * U);
        assert_eq!(c.remaining_free(q.reserved), Some(5_009_500_000));
        assert_eq!(
            entry
                .preview(100_000_000, book(), 5000 * U, limits)
                .unwrap_err(),
            Error::Reserve
        );
        assert_eq!(
            entry
                .preview(
                    100_000_000,
                    book(),
                    0,
                    Limits {
                        side_cap: 10000 * U - 1,
                        ..limits
                    }
                )
                .unwrap_err(),
            Error::SideCap
        );
        assert_eq!(
            Entry {
                limit: 100_000_000,
                ..entry
            }
            .preview(100_000_000, book(), 0, limits)
            .unwrap_err(),
            Error::Limit
        );
        assert_eq!(
            entry
                .preview(
                    100_000_000,
                    book(),
                    0,
                    Limits {
                        maintenance_bps: 2000,
                        ..limits
                    }
                )
                .unwrap_err(),
            Error::Margin
        );
        assert_eq!(
            entry
                .preview(
                    100_000_000,
                    Book {
                        pool: u64::MAX,
                        ..book()
                    },
                    0,
                    limits
                )
                .unwrap_err(),
            Error::Math(MathError::Overflow)
        );
    }
}

fn obs(px: u64) -> Observation {
    let s = Snapshot {
        feed: Feed::Single(px * U),
        ..snapshot()
    };
    Observation {
        primary: s,
        witness: s,
        slot: 5,
        now_ms: 14000,
        max_age_ms: 30000,
    }
}
fn closing(side: Side, pct: u8) -> Account {
    Account {
        position: position(side),
        order: Order::PendingClose {
            slot: 4,
            requested_unix: 9,
            percent: pct,
            limit: if side == Side::Long { 0 } else { 200_000_000 },
        },
        entry_fee: 5 * U,
        pending_referral: Some(U / 2),
    }
}
fn ledger() -> Ledger {
    Ledger {
        book: book(),
        team_bps: 2500,
        reserved: 1001 * U,
    }
}

#[test]
fn close_distributes_only_collected_fees_and_releases_reserve() {
    let q = ledger()
        .execute_close(closing(Side::Long, 100), obs(100), 10)
        .unwrap();
    assert_eq!(q.fee_collected, 5 * U);
    assert_eq!(q.referral, U);
    assert_eq!(q.team, 1_500_000);
    assert_eq!(q.next.reserved, 500_500_000);
    assert_eq!(q.user, 970 * U);
    assert_eq!(q.next.book.pool, 5_027_500_000);
    assert!(q.remaining.is_none());
    let bust = ledger()
        .execute_close(closing(Side::Long, 100), obs(60), 10)
        .unwrap();
    assert_eq!(
        (bust.user, bust.fee_collected, bust.referral, bust.team),
        (0, 0, U / 2, 750_000)
    );
}

#[test]
fn liquidation_returns_unfilled_add_outside_equity() {
    let a = Account {
        order: Order::PendingAdd { margin: 250 * U },
        ..closing(Side::Long, 100)
    };
    let rates = LiquidationRates {
        maintenance_bps: 500,
        penalty_bps: 50,
        reward_bps: 10,
    };
    assert!(ledger().liquidate(a, obs(85), rates).unwrap().is_none());
    let q = ledger().liquidate(a, obs(82), rates).unwrap().unwrap();
    assert_eq!(
        (q.refund, q.user, q.liquidator, q.penalty_collected),
        (250 * U, 320 * U, 5 * U, 25 * U)
    );
    assert_eq!((q.referral, q.team), (500_000, 7 * U));
    assert_eq!(
        q.next.book.pool + q.user + q.liquidator + q.team + q.referral,
        6250 * U
    );
    let q = ledger().liquidate(a, obs(1), rates).unwrap().unwrap();
    assert_eq!((q.user, q.liquidator, q.penalty_collected), (250 * U, 0, 0));
}

#[test]
fn settlement_checks_slot_time_limit_two_readings_and_reserves() {
    let a = closing(Side::Long, 100);
    let mut x = obs(100);
    x.slot = 4;
    assert_eq!(ledger().execute_close(a, x, 10).unwrap_err(), Error::Stale);
    x = obs(100);
    x.primary.observed_ms = 9999;
    x.witness = x.primary;
    assert_eq!(ledger().execute_close(a, x, 10).unwrap_err(), Error::Stale);
    x = obs(100);
    x.witness.feed = Feed::Single(100 * U + 1);
    assert_eq!(
        ledger().execute_close(a, x, 10).unwrap_err(),
        Error::InvalidMarket
    );
    x = obs(100);
    x.now_ms = 40001;
    assert_eq!(ledger().execute_close(a, x, 10).unwrap_err(), Error::Stale);
    let b = Ledger {
        reserved: 500 * U,
        ..ledger()
    };
    assert_eq!(
        b.execute_close(a, obs(100), 10).unwrap_err(),
        Error::Reserve
    );
    for side in [Side::Long, Side::Short] {
        let mut a = closing(side, 100);
        a.order = Order::PendingClose {
            slot: 4,
            requested_unix: 9,
            percent: 100,
            limit: 100_000_000,
        };
        assert_eq!(
            ledger().execute_close(a, obs(100), 10).unwrap_err(),
            Error::Limit
        );
    }
}

#[test]
fn sequential_closes_protect_other_claims_even_at_extreme_marks() {
    for px in [1, 80, 100, 150, 1000] {
        for pct in 1..100 {
            for bps in [0, 1000, 2500, 5000] {
                let mut l = Ledger {
                    team_bps: bps,
                    ..ledger()
                };
                let start = l.book.pool + 2000 * U;
                let mut paid = 0;
                for side in [Side::Long, Side::Short] {
                    let mut a = closing(side, pct);
                    for n in [pct, 100] {
                        a.order = Order::PendingClose {
                            slot: 3,
                            requested_unix: 8,
                            percent: n,
                            limit: if side == Side::Long {
                                i64::MIN
                            } else {
                                i64::MAX
                            },
                        };
                        let q = l.execute_close(a, obs(px), 10).unwrap();
                        paid += q.user + q.referral + q.team;
                        l = q.next;
                        assert!(l.book.pool >= l.reserved);
                        if let Some(v) = q.remaining {
                            a = v;
                        }
                    }
                }
                assert_eq!((l.book.long_oi, l.book.short_oi, l.reserved), (0, 0, 0));
                assert_eq!(start, paid + l.book.pool);
            }
        }
    }
}

#[test]
fn mass_withdrawals_leave_open_fee_hold_and_claims() {
    let mut l = ledger();
    let mut totals = Liquidity {
        total_oi: 10_000 * U,
        total_shares: 1000,
        fee_bps: 10,
    };
    let start = l.book.pool;
    let mut out = 0;
    let hold = 2_500_000;
    for _ in 0..999 {
        let (paid, next) = l.withdraw(totals, 1, 1, 1).unwrap();
        out += paid;
        totals.total_shares -= 1;
        l = next;
        assert_eq!(l.book.pool + out, start);
        assert!(l.book.pool >= l.reserved + hold);
    }
    assert_eq!(l.withdraw(totals, 1, 1, 1).unwrap_err(), Error::Reserve);
    assert_eq!(
        ledger()
            .withdraw(
                Liquidity {
                    total_shares: 1000,
                    ..totals
                },
                1,
                1,
                u64::MAX
            )
            .unwrap_err(),
        Error::Limit
    );
}

#[test]
fn liquidation_wave_keeps_reserved_payouts_covered() {
    let count = 1000;
    let mut l = ledger();
    l.book.long_oi = count * 5000 * U;
    l.reserved = count * 500_500_000;
    l.book.pool = l.reserved;
    let total = l.book.pool + count * 1000 * U;
    let mut paid = 0;
    for i in 1..=count {
        let a = Account {
            order: Order::Open,
            ..closing(Side::Long, 100)
        };
        let q = l
            .liquidate(
                a,
                obs(if i % 2 == 0 { 81 } else { 1 }),
                LiquidationRates {
                    maintenance_bps: 500,
                    penalty_bps: 100,
                    reward_bps: 20,
                },
            )
            .unwrap()
            .unwrap();
        paid += q.team + q.referral + q.liquidator + q.user;
        l = q.next;
        assert!(l.book.pool >= l.reserved);
        assert_eq!(l.book.pool + paid + (count - i) * 1000 * U, total);
    }
    assert_eq!((l.reserved, l.book.long_oi), (0, 0));
}

#[test]
fn self_close_respects_config_and_keeps_price_checks() {
    let a = closing(Side::Long, 100);
    for timeout in [0, 301, u32::MAX] {
        assert_eq!(
            ledger().self_close(a, obs(100), 10, timeout).unwrap_err(),
            Error::InvalidTimeout
        );
    }
    for timeout in [1, 60, 300] {
        let mut x = obs(100);
        let deadline = (9 + u64::from(timeout)) * 1000;
        x.now_ms = deadline - 1;
        assert_eq!(
            ledger().self_close(a, x, 10, timeout).unwrap_err(),
            Error::TooEarly
        );
        x.now_ms = deadline;
        if timeout > 30 {
            assert_eq!(
                ledger().self_close(a, x, 10, timeout).unwrap_err(),
                Error::Stale
            );
        }
        x.primary.observed_ms = deadline;
        x.primary.posted_ms = deadline;
        x.primary.state_ms = deadline;
        x.witness = x.primary;
        let q = ledger().self_close(a, x, 10, timeout).unwrap();
        assert_eq!(q.user, ledger().execute_close(a, x, 10).unwrap().user);
        assert!(q.remaining.is_none());
    }
}

fn paired() -> Observation {
    Observation {
        primary: snapshot(),
        witness: snapshot(),
        ..obs(110)
    }
}

fn signing_key(n: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[n; 32])
}
fn policy() -> Policy {
    Policy {
        oracle: Oracle {
            market: [5; 32],
            readers: [1, 2].map(|id| Reader {
                key: signing_key(id).verifying_key().to_bytes(),
                source: [id; 32],
            }),
            max_age_ms: 30000,
        },
        limits: Limits {
            max_leverage_x100: 500,
            trader_leverage: 1,
            side_cap: 20_000 * U,
            fee_bps: 10,
            maintenance_bps: 500,
            max_profit_bps: 1000,
        },
        max_gap: 8 * U,
        max_imbalance: 5000 * U,
        max_hourly_ppm: 300,
        penalty_bps: 50,
        reward_bps: 10,
        timeout_sec: 60,
    }
}
fn reports(o: Observation) -> Reports {
    use ed25519_dalek::Signer;
    let signatures = [1, 2].map(|n| {
        let s = if n == 1 { o.primary } else { o.witness };
        let Ok(bytes) = report_message([5; 32], [n; 32], o.slot, s) else {
            return [0; 64];
        };
        signing_key(n).sign(&bytes).to_bytes()
    });
    Reports {
        primary: o.primary,
        witness: o.witness,
        slot: o.slot,
        signatures,
    }
}
fn entry(side: Side) -> Entry {
    Entry {
        side,
        margin: 1000 * U,
        leverage_x100: 500,
        limit: if side == Side::Long { 200_000_000 } else { 0 },
        referred: false,
    }
}
fn marked_entry(
    side: Side,
    l: Ledger,
    o: Observation,
    max_imbalance: u64,
) -> Result<(Ledger, Position), Error> {
    let mut market = GuardedMarket::new(
        l,
        Policy {
            max_imbalance,
            ..policy()
        },
        0,
    )?;
    let pos = market.open(entry(side), reports(o), o.now_ms)?;
    Ok((market.ledger(), pos.account().unwrap().position))
}
#[test]
fn guarded_entry_requires_fresh_agreement_and_limits_new_imbalance() {
    let l = ledger();
    let mut o = paired();
    for side in [Side::Long, Side::Short] {
        assert_eq!(
            marked_entry(side, l, o, 5000 * U - 1).unwrap_err(),
            Error::Imbalance
        );
        let ok = marked_entry(side, l, o, 5000 * U).unwrap();
        assert_eq!(ok.0.reserved, l.reserved + 500 * U);
        assert_eq!(ok.1.margin, 995 * U);
        assert_eq!(ok.0.book.pool, l.book.pool + 5 * U);
    }
    let mut skew = l;
    skew.book.long_oi = 14_000 * U;
    assert!(marked_entry(Side::Short, skew, o, 100 * U).is_ok());
    assert_eq!(
        marked_entry(Side::Long, l, obs(100), 5000 * U).unwrap_err(),
        Error::InvalidMarket
    );
    o.primary.feed = Feed::Paired {
        price: 110 * U + 1,
        average: 102 * U,
    };
    assert_eq!(
        marked_entry(Side::Long, l, o, 5000 * U).unwrap_err(),
        Error::InvalidMarket
    );
    o.witness = o.primary;
    assert_eq!(
        marked_entry(Side::Long, l, o, 5000 * U).unwrap_err(),
        Error::DivergentMarks
    );
    o.now_ms = 40_001;
    assert_eq!(
        marked_entry(Side::Long, l, o, 5000 * U).unwrap_err(),
        Error::Stale
    );
}

#[test]
fn marked_maintenance_has_a_floor_and_changes_short_liquidation() {
    let mut a = closing(Side::Short, 100);
    let rates = LiquidationRates {
        maintenance_bps: 500,
        penalty_bps: 0,
        reward_bps: 0,
    };
    let l = ledger();
    assert!(l.liquidate(a, obs(115), rates).unwrap().is_none());
    a.position.rules = Rules::Marked { trader_leverage: 1 };
    for (px, amount) in [(0, 250), (85, 250), (110, 275), (-110, 275)] {
        assert_eq!(
            a.position.health(px * 1_000_000, 500).unwrap().maintenance,
            amount * U
        );
    }
    let s = l.liquidate(a, obs(115), rates).unwrap().unwrap();
    assert_eq!(s.user, 250 * U);
    assert_eq!(s.next.book.short_oi, 0);
    assert_eq!(s.next.reserved, 500_500_000);
    assert_eq!(
        s.next.book.pool + s.user + s.referral + s.team,
        l.book.pool + a.position.margin
    );
}

#[test]
fn borrow_charges_only_crowded_side_and_preserves_close_accounting() {
    for side in [Side::Long, Side::Short] {
        let mut l = ledger();
        let mut a = closing(side, 100);
        a.position.rules = Rules::Marked { trader_leverage: 1 };
        let mut idx = BorrowIndex::new(0);
        let mut cp = idx.checkpoint(side);
        idx.advance(l.book, 1, 1000).unwrap();
        assert_eq!(cp.collect(idx, l, a).unwrap().2, 0);
        if side == Side::Long {
            l.book.long_oi = 15_000 * U;
        } else {
            l.book.short_oi = 15_000 * U;
        }
        let mut other = a;
        other.position.side = if side == Side::Long {
            Side::Short
        } else {
            Side::Long
        };
        let mut opposite = idx.checkpoint(other.position.side);
        idx.advance(l.book, 123456, 1000).unwrap();
        let (mid, b, first) = cp.collect(idx, l, a).unwrap();
        idx.advance(l.book, 3_600_001, 1000).unwrap();
        let (next, c, second) = cp.collect(idx, mid, b).unwrap();
        assert_eq!(opposite.collect(idx, l, other).unwrap().2, 0);
        assert_eq!(first + second, 2_500_000);
        assert_eq!(next.book.pool, l.book.pool + 2_500_000);
        assert_eq!(next.reserved, l.reserved);
        assert_eq!(c.position.margin, 997_500_000);
        assert_eq!(cp.collect(idx, next, c).unwrap().2, 0);
        assert_eq!(idx.advance(next.book, 1, 1000).unwrap_err(), Error::Future);
        let result = next.execute_close(c, obs(100), 10).unwrap();
        assert_eq!(
            result.next.book.pool + result.user + result.team + result.referral,
            l.book.pool + a.position.margin
        );
    }
}

#[test]
fn borrow_rejects_invalid_terms_and_limits_collection_to_margin() {
    let mut idx = BorrowIndex::new(0);
    let mut cp = idx.checkpoint(Side::Long);
    let mut l = ledger();
    let mut a = closing(Side::Long, 100);
    assert_eq!(cp.collect(idx, l, a).unwrap_err(), Error::InvalidPosition);
    a.position.rules = Rules::Marked { trader_leverage: 1 };
    l.book.short_oi = 0;
    assert_eq!(
        idx.advance(l.book, 1, 1_000_001).unwrap_err(),
        Error::InvalidRate
    );
    idx.advance(l.book, 3_600_000, 1_000_000).unwrap();
    let mut bad = l;
    bad.book.pool = u64::MAX;
    assert_eq!(
        cp.collect(idx, bad, a).unwrap_err(),
        Error::Math(MathError::Overflow)
    );
    let (next, b, fee) = cp.collect(idx, l, a).unwrap();
    assert_eq!(
        (next.book.pool, b.position.margin, fee),
        (6000 * U, 0, 1000 * U)
    );
}

#[test]
fn guarded_round_trip_accrues_before_close_and_reconciles_reserves() {
    let initial = ledger();
    let mut market = GuardedMarket::new(initial, policy(), 0).unwrap();
    let mut pos = market
        .open(entry(Side::Long), reports(paired()), 14000)
        .unwrap();
    pos.request_close(5, 3554, 100, 0).unwrap();
    let mut observation = paired();
    observation.now_ms = 3_614_000;
    observation.slot = 6;
    assert_eq!(
        market
            .execute(
                &mut pos,
                reports(observation),
                observation.now_ms,
                Action::SelfClose
            )
            .unwrap_err(),
        Error::Stale
    );
    let reading = Snapshot {
        observed_ms: 3_610_000,
        posted_ms: 3_611_000,
        state_ms: 3_612_000,
        ..snapshot()
    };
    observation.primary = reading;
    observation.witness = reading;
    let q = market
        .execute(
            &mut pos,
            reports(observation),
            observation.now_ms,
            Action::SelfClose,
        )
        .unwrap()
        .unwrap();
    assert_eq!(q.borrow_fee, 500_000);
    let settled = q.settlement;
    assert_eq!(settled.user, 589_500_000);
    assert_eq!(settled.next.reserved, initial.reserved);
    assert_eq!(settled.next.book.long_oi, initial.book.long_oi);
    assert_eq!(
        settled.next.book.pool + settled.user + settled.team,
        initial.book.pool + 1000 * U
    );
}

fn reading(ms: u64, px: u64, avg: u64) -> Reports {
    let s = Snapshot {
        feed: Feed::Paired {
            price: px * U,
            average: avg * U,
        },
        observed_ms: ms,
        posted_ms: ms,
        state_ms: ms,
        ..snapshot()
    };
    reports(Observation {
        primary: s,
        witness: s,
        slot: ms,
        now_ms: ms,
        max_age_ms: 30_000,
    })
}

#[test]
fn reader_identity_signature_market_binding_and_rejection_are_atomic() {
    let mut bad = policy();
    bad.oracle.readers[1].key = bad.oracle.readers[0].key;
    assert_eq!(
        GuardedMarket::new(ledger(), bad, 0).unwrap_err(),
        Error::InvalidReader
    );
    bad = policy();
    bad.oracle.readers[1].source = bad.oracle.readers[0].source;
    assert_eq!(
        GuardedMarket::new(ledger(), bad, 0).unwrap_err(),
        Error::InvalidReader
    );
    let initial = ledger();
    let mut m = GuardedMarket::new(initial, policy(), 0).unwrap();
    let good = reading(10_000, 100, 100);
    let mut copied = good;
    copied.signatures[1] = copied.signatures[0];
    let mut changed = good;
    changed.slot += 1;
    let mut value = good;
    value.witness.trade.cash += 1;
    for invalid in [copied, changed, value] {
        assert_eq!(
            m.open(entry(Side::Long), invalid, 10_000).unwrap_err(),
            Error::InvalidSignature
        );
        assert_eq!(m.ledger().book.pool, initial.book.pool);
        assert_eq!(m.ledger().reserved, initial.reserved);
    }
    bad = policy();
    bad.oracle.market = [9; 32];
    let mut other = GuardedMarket::new(initial, bad, 0).unwrap();
    assert_eq!(
        other.open(entry(Side::Long), good, 10_000).unwrap_err(),
        Error::InvalidSignature
    );
    let mut pos = m.open(entry(Side::Long), good, 10_000).unwrap();
    assert_eq!(
        m.assess(&pos, reading(9_999, 100, 100), 10_000)
            .unwrap_err(),
        Error::Stale
    );
    assert_eq!(
        m.execute(&mut pos, copied, 10_000, Action::Liquidate)
            .unwrap_err(),
        Error::InvalidSignature
    );
    assert!(pos.account().is_some());
}

#[test]
fn untouched_position_spans_imbalance_reversal_without_double_charge() {
    let hour = 3_600_000;
    let mut m = GuardedMarket::new(ledger(), policy(), 0).unwrap();
    let mut long = m
        .open(entry(Side::Long), reading(1000, 100, 100), 1000)
        .unwrap();
    // First hour: longs 10k vs shorts 5k. Second hour: balanced. Third: shorts dominate.
    for i in 1..=2 {
        let now = 1000 + i * hour;
        m.open(entry(Side::Short), reading(now, 100, 100), now)
            .unwrap();
    }
    let now = 1000 + 3 * hour;
    let quote = reading(now, 100, 100);
    let before = m.ledger().book.pool;
    for _ in 0..2 {
        let h = m.assess(&long, quote, now).unwrap();
        assert_eq!(h.borrow_fee, 500_000);
        assert_eq!(h.health.equity, 969_500_000);
    }
    long.request_close(1, now / 1000 - 1, 50, 0).unwrap();
    assert_eq!(
        m.execute(&mut long, quote, now, Action::SelfClose)
            .unwrap_err(),
        Error::TooEarly
    );
    assert_eq!(m.ledger().book.pool, before);
    let fill = m
        .execute(&mut long, quote, now, Action::KeeperClose)
        .unwrap()
        .unwrap();
    assert_eq!(fill.borrow_fee, 500_000);
    let open = m.assess(&long, quote, now).unwrap();
    assert_eq!(open.borrow_fee, 0);
    assert!(open.market.imbalance_exceeded);
    assert_eq!(
        m.open(entry(Side::Short), quote, now).unwrap_err(),
        Error::Imbalance
    );
    let wide = reading(now + 1000, 110, 100);
    assert!(
        m.assess(&long, wide, now + 1000)
            .unwrap()
            .market
            .gap_exceeded
    );
    assert_eq!(
        m.open(entry(Side::Long), wide, now + 1000).unwrap_err(),
        Error::DivergentMarks
    );
    long.request_close(now, now / 1000, 100, 0).unwrap();
    assert!(m
        .execute(&mut long, wide, now + 1000, Action::KeeperClose)
        .unwrap()
        .is_some());
    assert!(long.account().is_none());
    assert_eq!(
        m.execute(&mut long, wide, now + 1000, Action::KeeperClose)
            .unwrap_err(),
        Error::InvalidPosition
    );
}

#[test]
fn negative_equity_never_charges_phantom_penalties_or_spends_other_reserves() {
    for side in [Side::Short, Side::Long] {
        let mut m = GuardedMarket::new(ledger(), policy(), 0).unwrap();
        let mut pos = m.open(entry(side), reading(1000, 100, 100), 1000).unwrap();
        let px = if side == Side::Short { 1_000_000 } else { 1 };
        let last = reading(3_601_000, px, px);
        let h = m.assess(&pos, last, 3_601_000).unwrap();
        assert!(h.health.liquidatable && h.uncovered_loss > 0);
        let q = m
            .execute(&mut pos, last, 3_601_000, Action::Liquidate)
            .unwrap()
            .unwrap();
        let s = q.settlement;
        assert_eq!(q.borrow_fee, 500_000);
        assert_eq!(s.uncovered_loss, h.uncovered_loss);
        assert_eq!(
            (s.user, s.penalty_collected, s.liquidator, s.refund),
            (0, 0, 0, 0)
        );
        assert_eq!(s.next.reserved, ledger().reserved);
        assert_eq!(
            s.next.book.pool + s.team + s.referral,
            ledger().book.pool + 1000 * U
        );
        assert_eq!(
            (s.next.book.long_oi, s.next.book.short_oi),
            (5000 * U, 5000 * U)
        );
    }
}

#[test]
fn borrow_index_matches_interval_sum_after_many_updates() {
    let mut idx = BorrowIndex::new(0);
    let mut l = ledger();
    let mut a = closing(Side::Long, 100);
    a.position.rules = Rules::Marked { trader_leverage: 1 };
    let mut cp = idx.checkpoint(Side::Long);
    let mut expected = 0u128;
    for i in 1..=10000u64 {
        l.book.short_oi = if i % 3 == 0 { 10_000 * U } else { 0 };
        idx.advance(l.book, i * 101, 333).unwrap();
        if i % 3 != 0 {
            expected += u128::from(a.position.notional) * 333 * 101;
        }
    }
    let (_, _, fee) = cp.collect(idx, l, a).unwrap();
    assert_eq!(u128::from(fee), expected / 3_600_000_000_000);
}

#[test]
fn competing_closes_settle_once_under_a_shared_lock() {
    use std::sync::{Arc, Barrier, Mutex};
    let mut m = GuardedMarket::new(ledger(), policy(), 0).unwrap();
    let mut p = m
        .open(entry(Side::Long), reading(1000, 100, 100), 1000)
        .unwrap();
    p.request_close(1000, 1, 100, 0).unwrap();
    let state = Arc::new(Mutex::new((m, p)));
    let start = Arc::new(Barrier::new(2));
    let report = reading(61_000, 100, 100);
    let workers = [Action::KeeperClose, Action::SelfClose].map(|action| {
        let state = Arc::clone(&state);
        let start = Arc::clone(&start);
        std::thread::spawn(move || {
            start.wait();
            let mut lock = state.lock().unwrap();
            let (market, position) = &mut *lock;
            market.execute(position, report, 61_000, action)
        })
    });
    let outcomes = workers.map(|w| w.join().unwrap());
    let mut successes = 0;
    for outcome in outcomes {
        match outcome {
            Ok(Some(execution)) => {
                successes += 1;
                let s = execution.settlement;
                assert_eq!(
                    s.next.book.pool + s.user + s.team + s.referral,
                    ledger().book.pool + 1000 * U
                );
            }
            Err(Error::InvalidPosition) => {}
            other => panic!("unexpected settlement {other:?}"),
        }
    }
    assert_eq!(successes, 1);
    let state = state.lock().unwrap();
    assert_eq!(state.0.ledger().reserved, ledger().reserved);
    assert!(state.1.account().is_none());
}

#[test]
fn market_ticks_include_uncollected_fees_in_liquidation_without_user_activity() {
    let mut p = policy();
    p.max_hourly_ppm = 300_000;
    let mut m = GuardedMarket::new(ledger(), p, 0).unwrap();
    let mut a = m
        .open(entry(Side::Long), reading(1000, 100, 100), 1000)
        .unwrap();
    let pool = m.ledger().book.pool;
    for i in 1..=2 {
        let now = 1000 + i * 3_600_000;
        let quote = reading(now, 100, 100);
        let status = m.tick(quote, now).unwrap();
        assert!(!status.gap_exceeded && !status.imbalance_exceeded);
        let h = m.assess(&a, quote, now).unwrap();
        assert_eq!(h.health.liquidatable, i == 2);
        assert_eq!(m.ledger().book.pool, pool);
        if i == 1 {
            assert_eq!(h.borrow_fee, 500 * U);
        } else {
            let q = m
                .execute(&mut a, quote, now, Action::Liquidate)
                .unwrap()
                .unwrap();
            assert_eq!(q.borrow_fee, 995 * U);
            assert_eq!(q.settlement.penalty_collected, 0);
            assert_eq!(q.settlement.uncovered_loss, 25_000_000);
            assert_eq!(m.ledger().reserved, ledger().reserved);
        }
    }
}

#[test]
fn liquidation_distributes_the_last_micro_usdc_without_underflow() {
    // At the entry mark, equity equals margin. One unit here is 0.000001 USDC.
    for side in [Side::Long, Side::Short] {
        for rules in [
            Rules::Legacy,
            Rules::Signed { trader_leverage: 1 },
            Rules::Marked { trader_leverage: 1 },
        ] {
            for remaining in [
                0, 1, 2, 3, 499_999, 500_000, 500_001, 999_999, 1_000_000, 1_000_001,
            ] {
                let mut a = closing(side, 100);
                a.order = Order::PendingAdd { margin: 7 };
                a.position.rules = rules;
                a.position.margin = remaining;
                for (reward_bps, penalty_bps) in [(0, 1), (1, 0), (1, 1), (10_000, 10_000)] {
                    let rates = LiquidationRates {
                        maintenance_bps: 500,
                        penalty_bps,
                        reward_bps,
                    };
                    let q = ledger().liquidate(a, obs(100), rates).unwrap().unwrap();
                    let reward = remaining.min(u64::from(reward_bps) * 500_000);
                    let penalty = (remaining - reward).min(u64::from(penalty_bps) * 500_000);
                    assert_eq!(q.liquidator, reward);
                    assert_eq!(q.penalty_collected, penalty);
                    assert_eq!(q.user, remaining - reward - penalty + 7);
                    assert_eq!(q.refund, 7);
                    assert_eq!(q.uncovered_loss, 0);
                    assert_eq!(q.next.reserved, 500_500_000);
                    assert!(q.remaining.is_none());
                    assert_eq!(
                        q.next.book.pool + q.user + q.liquidator + q.referral + q.team,
                        ledger().book.pool + remaining + 7
                    );
                }
            }
        }
    }
}

#[test]
fn guarded_liquidation_with_one_micro_usdc_of_equity() {
    // At 1x, 100 USDC of notional gives exactly one USDC per point.
    for side in [Side::Long, Side::Short] {
        let mut policy = policy();
        policy.max_hourly_ppm = 0;
        let mut m = GuardedMarket::new(ledger(), policy, 0).unwrap();
        let mut pos = m
            .open(
                Entry {
                    margin: 100 * U,
                    leverage_x100: 100,
                    ..entry(side)
                },
                reading(1000, 100, 100),
                1000,
            )
            .unwrap();
        let p = pos.account().unwrap().position;
        assert_eq!(p.units, U);
        let loss = i64::try_from(p.margin - 1).unwrap();
        let px = u64::try_from(if side == Side::Long {
            p.entry - loss
        } else {
            p.entry + loss
        })
        .unwrap();
        let s = Snapshot {
            feed: Feed::Paired {
                price: px,
                average: px,
            },
            ..snapshot()
        };
        let r = reports(Observation {
            primary: s,
            witness: s,
            slot: 2000,
            ..obs(100)
        });
        let h = m.assess(&pos, r, 14_000).unwrap();
        assert_eq!(h.health.equity, 1);
        assert!(h.health.liquidatable);
        let settled = m
            .execute(&mut pos, r, 14_000, Action::Liquidate)
            .unwrap()
            .unwrap()
            .settlement;
        assert_eq!(
            (settled.liquidator, settled.penalty_collected, settled.user),
            (1, 0, 0)
        );
        assert_eq!(
            settled.next.book.pool + settled.liquidator + settled.team,
            ledger().book.pool + 100 * U
        );
        assert_eq!(settled.next.reserved, ledger().reserved);
        assert!(pos.account().is_none());
    }
}

#[test]
fn guarded_clock_checks_reject_rollback_and_expired_observations() {
    let mut m = GuardedMarket::new(ledger(), policy(), 10_000).unwrap();
    let quote = reading(10_000, 100, 100);
    assert_eq!(m.tick(quote, 9999).unwrap_err(), Error::Future);
    m.tick(quote, 40_000).unwrap();
    assert_eq!(m.tick(quote, 39_999).unwrap_err(), Error::Future);
    assert_eq!(m.tick(quote, 40_001).unwrap_err(), Error::Stale);
    assert_eq!(m.ledger().book.pool, ledger().book.pool);
    assert_eq!(m.ledger().reserved, ledger().reserved);
}
