// Include in Quantperp's lifecycle harness after linking quantperp-risk to its math crate.
use quantperp_risk as risk;

fn ledger_snapshot(
    w: &World,
    who: &Keypair,
    order: risk::Order,
) -> (risk::Ledger, risk::Account, risk::Observation) {
    let m: Market = w.account(&w.market);
    let f: PriceFeed = w.account(&w.feed);
    let p: Position = w.account(&w.position(who));
    let c: Config = w.account(&w.config);
    let snapshot = risk::Snapshot {
        trade: m.trade_state(),
        feed: risk::Feed::Single(f.price),
        observed_ms: f.hl_ts_ms as u64,
        posted_ms: f.updated_unix as u64 * 1000,
        state_ms: m.state_unix as u64 * 1000,
    };
    let obs = risk::Observation {
        primary: snapshot,
        witness: snapshot,
        slot: f.updated_slot,
        now_ms: w.now as u64 * 1000,
        max_age_ms: c.params.price_max_age_sec as u64 * 1000,
    };
    let ledger = risk::Ledger {
        book: risk::Book {
            pool: c.pool_balance,
            long_oi: m.long_oi,
            short_oi: m.short_oi,
            skew_scale: m.skew_scale,
        },
        reserved: c.reserved,
        team_bps: c.team.share_bps,
    };
    let position = risk::Position {
        side: if p.side == 1 {
            risk::Side::Long
        } else {
            risk::Side::Short
        },
        rules: if p.uses_legacy_rules() {
            risk::Rules::Legacy
        } else {
            risk::Rules::Signed {
                trader_leverage: m.trader_leverage,
            }
        },
        margin: p.margin,
        notional: p.notional,
        units: p.units,
        entry: p.entry_index,
        max_profit: p.max_profit,
    };
    (
        ledger,
        risk::Account {
            position,
            entry_fee: p.fee_paid,
            pending_referral: p.is_referred().then_some(p.fee_paid / 10),
            order,
        },
        obs,
    )
}

#[test]
fn risk_close_matches_deployed_balances() {
    for side in [-1, 1] {
        for pct in [1, 33, 50, 89, 90, 99, 100] {
            let mut w = world();
            let admin = w.admin.insecure_clone();
            let (alice, token) = w.user(1_000);
            let (bob, _) = w.user(0);
            bind_referral(&mut w, &alice, bob.pubkey());
            set_team_share(&mut w, &admin, 2500).unwrap();
            w.open(&alice, token, side, 100, 500, 100_000);
            if pct == 100 {
                w.request_close(&alice).unwrap()
            } else {
                let ix = w.ix(
                    quantperp::instruction::RequestPartialClose {
                        limit_index: if side == 1 { i64::MIN } else { i64::MAX },
                        percent: pct,
                    },
                    quantperp::accounts::RequestClose {
                        user: alice.pubkey(),
                        market: w.market,
                        position: w.position(&alice),
                    },
                );
                let (_, open, _) = ledger_snapshot(&w, &alice, risk::Order::Open);
                let result = w.send(ix, &[&alice]);
                if pct >= 90 {
                    assert!(result.unwrap_err().contains("CloseLeavesDust"));
                    assert_eq!(
                        open.position.check_reduction(pct),
                        Err(risk::Error::CloseLeavesDust)
                    );
                    let p: Position = w.account(&w.position(&alice));
                    assert_eq!(p.state, POS_OPEN);
                    assert_eq!(p.margin, open.position.margin);
                    continue;
                }
                result.unwrap();
            }
            w.post_price(100_100);
            let p: Position = w.account(&w.position(&alice));
            let (l, a, o) = ledger_snapshot(
                &w,
                &alice,
                risk::Order::PendingClose {
                    slot: p.order_slot(),
                    requested_unix: p.requested_unix as u64,
                    percent: p.close_percent() as u8,
                    limit: p.limit_index,
                },
            );
            let expected = l.execute_close(a, o, test_params().fee_bps).unwrap();
            let before = w.balance(&token);
            w.execute_close(&alice, token).unwrap();
            let c: Config = w.account(&w.config);
            let m: Market = w.account(&w.market);
            let r: Referral = w.account(&pda(&[REFERRAL_SEED, alice.pubkey().as_ref()]));
            assert_eq!(
                (
                    w.balance(&token) - before,
                    c.pool_balance,
                    c.reserved,
                    c.team.claimable,
                    r.claimable,
                    m.long_oi,
                    m.short_oi
                ),
                (
                    expected.user,
                    expected.next.book.pool,
                    expected.next.reserved,
                    expected.team,
                    expected.referral,
                    expected.next.book.long_oi,
                    expected.next.book.short_oi
                )
            );
            if let Some(rem) = expected.remaining {
                let left: Position = w.account(&w.position(&alice));
                assert_eq!(
                    (left.margin, left.units, left.max_profit, left.fee_paid),
                    (
                        rem.position.margin,
                        rem.position.units,
                        rem.position.max_profit,
                        rem.entry_fee
                    )
                );
            }
        }
    }
}

#[test]
fn risk_liquidation_matches_deployed_refund() {
    let mut w = world();
    let admin = w.admin.insecure_clone();
    let (alice, token) = w.user(2_000);
    let (liq, liq_token) = w.user(0);
    set_team_share(&mut w, &admin, 2500).unwrap();
    w.open(&alice, token, 1, 1000, 1000, 101_200);
    w.wait_cooldown();
    w.post_price(101_200);
    w.request_add(&alice, token, 500).unwrap();
    w.post_price(96_300);
    let (l, a, o) = ledger_snapshot(&w, &alice, risk::Order::PendingAdd { margin: 500 * USD });
    let p = test_params();
    let q = l
        .liquidate(
            a,
            o,
            risk::LiquidationRates {
                maintenance_bps: p.maint_margin_bps,
                penalty_bps: p.liq_penalty_bps,
                reward_bps: p.liq_reward_bps,
            },
        )
        .unwrap()
        .unwrap();
    let before = w.balance(&token);
    w.liquidate(&alice, token, &liq, liq_token).unwrap();
    let c: Config = w.account(&w.config);
    assert_eq!(
        (
            w.balance(&token) - before,
            w.balance(&liq_token),
            c.pool_balance,
            c.reserved,
            c.team.claimable
        ),
        (
            q.user,
            q.liquidator,
            q.next.book.pool,
            q.next.reserved,
            q.team
        )
    );
}

#[test]
fn risk_withdrawal_matches_deployed_hold() {
    let mut w = world();
    let admin = w.admin.insecure_clone();
    let token = anchor_spl_ata(&admin, &w.mint);
    let (alice, user_token) = w.user(10_000);
    w.open(&alice, user_token, 1, 1000, 1000, 101_200);
    set_team_share(&mut w, &admin, 2500).unwrap();
    let cfg: Config = w.account(&w.config);
    let (l, _, _) = ledger_snapshot(&w, &alice, risk::Order::Open);
    let totals = risk::Liquidity {
        total_oi: cfg.total_oi,
        total_shares: cfg.total_shares,
        fee_bps: cfg.params.fee_bps,
    };
    let all = w.shares(&admin);
    let before = w.balance(&token);
    assert_eq!(
        l.withdraw(totals, all, all, 0).unwrap_err(),
        risk::Error::Reserve
    );
    assert!(w
        .lp(&admin, token, false, all)
        .unwrap_err()
        .contains("PoolReserve"));
    assert_eq!(before, w.balance(&token));
    let (paid, after) = l.withdraw(totals, all, all - 1, 0).unwrap();
    w.lp(&admin, token, false, all - 1).unwrap();
    let final_cfg: Config = w.account(&w.config);
    assert_eq!(
        (
            w.balance(&token) - before,
            final_cfg.pool_balance,
            final_cfg.reserved,
            final_cfg.total_shares
        ),
        (paid, after.book.pool, after.reserved, 1)
    );
}

#[test]
fn risk_self_close_matches_exact_timeout() {
    for side in [-1, 1] {
        let mut w = world();
        let (user, token) = w.user(1_000);
        w.open(&user, token, side, 200, 500, 101_200);
        w.request_close(&user).unwrap();
        let p: Position = w.account(&w.position(&user));
        let c: Config = w.account(&w.config);
        let order = risk::Order::PendingClose {
            slot: p.order_slot(),
            requested_unix: p.requested_unix as u64,
            percent: p.close_percent() as u8,
            limit: p.limit_index,
        };
        let timeout = c.params.order_timeout_sec;
        let before = w.balance(&token);
        w.tick(p.requested_unix + i64::from(timeout) - w.now - 2);
        w.post_price(101_500);
        assert_eq!(w.now, p.requested_unix + i64::from(timeout) - 1);
        let (l, a, o) = ledger_snapshot(&w, &user, order);
        assert_eq!(
            l.self_close(a, o, c.params.fee_bps, timeout).unwrap_err(),
            risk::Error::TooEarly
        );
        assert!(w
            .self_close(&user, token, &user)
            .unwrap_err()
            .contains("TooEarly"));
        assert_eq!(w.balance(&token), before);
        let after: Config = w.account(&w.config);
        assert_eq!(
            (after.reserved, after.pool_balance),
            (c.reserved, c.pool_balance)
        );
        w.post_price(101_500);
        assert_eq!(w.now, p.requested_unix + i64::from(timeout));
        let (l, a, o) = ledger_snapshot(&w, &user, order);
        let expected = l.self_close(a, o, c.params.fee_bps, timeout).unwrap();
        w.self_close(&user, token, &user).unwrap();
        assert_eq!(w.balance(&token) - before, expected.user);
        let settled: Config = w.account(&w.config);
        assert_eq!(
            (settled.reserved, settled.pool_balance),
            (0, expected.next.book.pool)
        );
        w.assert_solvent(0);
    }
}
