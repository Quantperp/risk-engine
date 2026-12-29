/-
  A model of Quantperp's money math (crates/math/src/lib.rs), over the integers.

  The Rust works on fixed-width numbers and returns an error when a value does not fit.
  This model has no width: it says what the Rust returns whenever it returns `Ok`.
  `Int` division here is Euclidean, the same as Rust's `div_euclid` for a positive divisor.
-/
namespace Quantperp

def BPS : Nat := 10000
def INDEX_SCALE : Nat := 1000000
def INDEX_START : Nat := 100 * INDEX_SCALE
def MAX_INDEX : Int := 1000000 * 1000000

/-- `amount * bps / 10_000`, rounded up. Rust: `bps_ceil`. -/
def bpsCeil (amount bps : Nat) : Nat :=
  amount * bps / 10000 + (if amount * bps % 10000 ≠ 0 then 1 else 0)

/-- Rust: `max_profit`. Rounded down. -/
def maxProfit (notional bps : Nat) : Nat := notional * bps / 10000

/-- Rust: `cap_pnl`. Losses are not changed. -/
def capPnl (pnl : Int) (cap : Nat) : Int := if pnl > cap then cap else pnl

/-- Rust: `pnl`. `side` is +1 or -1. Rounded down, against the user. -/
def pnl (side : Int) (units : Nat) (entry exit : Int) : Int :=
  (units : Int) * (exit - entry) * side / 1000000

/-- Rust: `clamp_index`. -/
def clampIndex (v : Int) : Int :=
  if v > MAX_INDEX then MAX_INDEX else if v < -MAX_INDEX then -MAX_INDEX else v

/-- Rust: `is_liquidatable`: equity below a share of the notional. -/
def isLiquidatable (margin : Nat) (side : Int) (units : Nat) (entry index : Int)
    (notional maintBps : Nat) : Bool :=
  decide ((margin : Int) + pnl side units entry index < ((notional * maintBps / 10000 : Nat) : Int))

structure Payout where
  toUser : Nat
  toLiquidator : Nat
  poolAfter : Nat

/-- Rust: `settle_payout`. Solvency cap first, then the liquidator's reward, then the fee. -/
def settlePayout (margin : Nat) (pnl : Int) (fee reward pool : Nat) : Payout :=
  let total := margin + pool
  let gross : Nat := ((margin : Int) + pnl).toNat
  let avail := if gross > total then total else gross
  let toLiq := if reward > avail then avail else reward
  let rest := avail - toLiq
  let feeTaken := if fee > rest then rest else fee
  let toUser := rest - feeTaken
  { toUser := toUser, toLiquidator := toLiq, poolAfter := total - toUser - toLiq }

/-- Rust: `shares_for_deposit`, when shares exist. Rounded down. -/
def sharesForDeposit (amount pool shares : Nat) : Nat := amount * shares / pool

/-- Rust: `amount_for_shares`. Rounded down. -/
def amountForShares (burn pool shares : Nat) : Nat := burn * pool / shares

end Quantperp
