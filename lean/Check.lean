import Quantperp.Risk

/-!
  Checks the model against the Rust. Reads lines printed by
  `cargo run -p quantperp-math --example lean_vectors`, each one a call and what the Rust
  returned, computes the same call in the model, and fails on the first difference.
-/
open Quantperp

def check (line : String) : Option Bool :=
  match line.splitOn " " with
  | f :: rest =>
    match rest.mapM String.toInt? with
    | none => none
    | some a =>
      match f, a with
      | "marked", [n, units, idx, rate, expected] =>
        let current := units.toNat * idx.natAbs / 1000000
        some (max n.toNat current * rate.toNat / 10000 == expected.toNat)
      | "borrow", [side, longs, shorts, size, margin, ms, cap, expected] =>
        let imbalance := (side * (longs - shorts)).toNat
        let rate := imbalance * cap.toNat / (longs + shorts).toNat
        some (min margin.toNat (size.toNat * ms.toNat * rate / 3600000000000) == expected.toNat)
      | "fees", [r,p,b,c,e,n,f,l,t,x,y,z,w] =>
        some (checkFees (r == 1) p.toNat b.toNat c.toNat e.toNat n.toNat f.toNat l.toNat
          t.toNat x.toNat y.toNat z.toNat w.toNat)
      | "close", [legacy, side, m, n, u, c, entry, idx, lev, l, s, scale, fee, pool, pct, fill, profit, cost, paid, after] =>
        some (checkClose (legacy == 1) side m.toNat n.toNat u.toNat c.toNat entry idx lev l s scale
          fee.toNat pool.toNat pct.toNat fill profit cost paid after)
      | "fresh", [o, p, s, n, ttl, result] =>
        some (fresh o.toNat p.toNat s.toNat n.toNat ttl.toNat == (result == 1))
      | "paired", [side, price, avg, exit, liq] =>
        some (pairedPrice (side == -1) price.toNat avg.toNat == exit.toNat &&
          pairedPrice (side == 1) price.toNat avg.toNat == liq.toNat)
      | "bps_ceil", [x, b, out] => some ((bpsCeil x.toNat b.toNat : Int) == out)
      | "max_profit", [x, b, out] => some ((maxProfit x.toNat b.toNat : Int) == out)
      | "pnl", [s, u, e, x, out] => some (pnl s u.toNat e x == out)
      | "cap_pnl", [p, c, out] => some (capPnl p c.toNat == out)
      | "settle_payout", [m, p, fee, rw, pool, u, l, after] =>
        let r := settlePayout m.toNat p fee.toNat rw.toNat pool.toNat
        some ((r.toUser : Int) == u && (r.toLiquidator : Int) == l && (r.poolAfter : Int) == after)
      | "is_liquidatable", [m, s, u, e, i, n, mb, out] =>
        some (isLiquidatable m.toNat s u.toNat e i n.toNat mb.toNat == (out == 1))
      | "shares_for_deposit", [a, p, t, out] => some ((sharesForDeposit a.toNat p.toNat t.toNat : Int) == out)
      | "amount_for_shares", [b, p, t, out] => some ((amountForShares b.toNat p.toNat t.toNat : Int) == out)
      | _, _ => none
  | [] => none

partial def loop (h : IO.FS.Stream) (ok : Nat) : IO Nat := do
  let line ← h.getLine
  if line.isEmpty then return ok
  let line := (line.splitOn "\n").headD ""
  match check line with
  | some true => loop h (ok + 1)
  | some false => throw (IO.userError s!"the model and the Rust differ: {line}")
  | none => throw (IO.userError s!"unreadable line: {line}")

def main : IO Unit := do
  let ok ← loop (← IO.getStdin) 0
  if ok == 0 then throw (IO.userError "empty vector stream")
  IO.println s!"{ok} calls checked, the model and the Rust agree on all of them"
