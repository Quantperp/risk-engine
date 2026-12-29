// Include alongside parity.rs. Input is captured locally, never fetched by the program.
#[test]
#[ignore = "requires a private file of paired score observations"]
fn risk_portfolio_replay() {
    let path = std::env::var("QP_MARKS").unwrap();
    let lines = std::fs::read_to_string(path).unwrap();
    let mut seen = std::collections::HashSet::new();
    for line in lines.lines() {
        let (name, numbers) = line.split_once(',').unwrap();
        assert!(seen.insert(name) && name.starts_with("pf:"));
        let [entry, entry_avg, exit, exit_avg, timeout]: [u64; 5] = numbers
            .split(',')
            .map(|n| n.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        for side in [-1, 1] {
            let mut w = world();
            let mut asset = [0; 16];
            asset[..name.len()].copy_from_slice(name.as_bytes());
            let admin = w.admin.insecure_clone();
            w.init_spot_feed(&asset, 1, Pk::new_unique(), &admin)
                .unwrap();
            w.feed = pda(&[PRICE_SEED, &asset]);
            w.market = Pk::default();
            w.tick(1);
            w.hl_ts = w.now * 1_000;
            w.spot_price(SCORE, SCORE, w.hl_ts).unwrap();
            w.open_bag(1, 1, score_bag(w.hl_ts)).unwrap();
            let user = w.user(1_000);
            w.enter(&user, side, 100, 100, entry, entry_avg);
            w.request_close(&user.0).unwrap();
            let before = w.balance(&user.1);
            let c: Config = w.account(&w.config);
            assert_eq!(u64::from(c.params.order_timeout_sec), timeout);
            let p: Position = w.account(&w.position(&user.0));
            w.tick(p.requested_unix + timeout as i64 - w.now - 2);
            for early in [true, false] {
                w.tick(1);
                w.hl_ts = w.now * 1000;
                w.spot_price(exit, exit_avg, w.hl_ts).unwrap();
                w.confirm_trade();
                let (l, a, mut o) = ledger_snapshot(
                    &w,
                    &user.0,
                    risk::Order::PendingClose {
                        slot: p.order_slot(),
                        requested_unix: p.requested_unix as u64,
                        percent: p.close_percent() as u8,
                        limit: p.limit_index,
                    },
                );
                o.primary.feed = risk::Feed::Paired {
                    price: exit,
                    average: exit_avg,
                };
                o.witness = o.primary;
                let expected = l.self_close(a, o, c.params.fee_bps, c.params.order_timeout_sec);
                let actual = w.self_close(&user.0, user.1, &user.0);
                let after: Config = w.account(&w.config);
                if early {
                    assert_eq!(expected.unwrap_err(), risk::Error::TooEarly);
                    assert!(actual.unwrap_err().contains("TooEarly"));
                    assert_eq!((w.balance(&user.1), after.reserved), (before, c.reserved));
                } else {
                    actual.unwrap();
                    let q = expected.unwrap();
                    assert_eq!(w.balance(&user.1) - before, q.user);
                    assert_eq!(
                        (
                            after.pool_balance,
                            after.reserved,
                            after.open_margin,
                            after.total_oi
                        ),
                        (q.next.book.pool, 0, 0, 0)
                    );
                    w.assert_solvent(0);
                }
            }
            println!("{name} {side} self-close matched");
        }
    }
    assert_eq!(seen.len(), 7);
}
