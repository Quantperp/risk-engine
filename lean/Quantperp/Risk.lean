import Quantperp.Proofs
namespace Quantperp

def fresh (observed posted state now ttl : Nat) : Bool :=
  decide (0 < ttl ∧ 0 < observed ∧ 0 < posted ∧ 0 < state ∧
    observed ≤ now ∧ posted ≤ now ∧ state ≤ now ∧
    now - observed ≤ ttl ∧ now - posted ≤ ttl ∧ now - state ≤ ttl)

theorem fresh_requires_all_clocks (o p s now ttl : Nat) (h : fresh o p s now ttl = true) :
    now ≤ o + ttl ∧ now ≤ p + ttl ∧ now ≤ s + ttl ∧ max o (max p s) ≤ now := by
  simp [fresh] at h
  omega

def pairedPrice (higher : Bool) (spot average : Nat) : Nat :=
  if higher then max spot average else min spot average

theorem protective_prices (spot average : Nat) :
    pairedPrice false spot average ≤ spot ∧ spot ≤ pairedPrice true spot average ∧
    pairedPrice false spot average ≤ average ∧ average ≤ pairedPrice true spot average := by
  simp [pairedPrice] <;> omega

theorem maintenance_equality_safe (m u n b : Nat) (side entry mark : Int)
    (h : (m : Int) + pnl side u entry mark = ((n * b / 10000 : Nat) : Int)) :
    isLiquidatable m side u entry mark n b = false := by
  simp [isLiquidatable, h]

theorem slice_bounded (amount pct : Nat) (h : pct ≤ 100) :
    amount * pct / 100 ≤ amount := by
  have ht := Nat.mul_le_mul_left amount h
  omega

/-- Other positions keep their reserves after a capped close, even when fees or rewards apply. -/
theorem protected_reserves (margin cap reserved pool fee reward : Nat) (raw : Int)
    (hc : cap ≤ reserved) (hr : reserved ≤ pool) :
    reserved - cap ≤ (settlePayout margin (capPnl raw cap) fee reward pool).poolAfter := by
  simp only [settlePayout, capPnl]
  repeat' split
  all_goals omega

theorem partial_close_reserves (margin cap reserved pool fee pct : Nat) (raw : Int)
    (hp : pct ≤ 100) (hc : cap ≤ reserved) (hr : reserved ≤ pool) :
    reserved - cap * pct / 100 ≤
      (settlePayout (margin * pct / 100) (capPnl raw (cap * pct / 100)) fee 0 pool).poolAfter :=
  protected_reserves _ _ _ _ _ _ _ (Nat.le_trans (slice_bounded cap pct hp) hc) hr

end Quantperp

namespace Quantperp

/-- Buy impact rounds up using negative floor division. Sell impact rounds down. -/
def fillIndex (legacy : Bool) (index leverage skew delta scale : Int) : Int :=
  let atMark := if legacy then max index 0 else index
  let basis := if legacy then atMark else 100000000 * leverage
  let num := basis * (2 * skew + delta)
  let den := 2 * scale
  let premium := if delta > 0 then -((-num) / den) else num / den
  let fill := clampIndex (atMark + premium)
  if legacy then max 0 fill else fill

theorem legacy_fill_nonnegative (i lev skew delta scale : Int) :
    0 ≤ fillIndex true i lev skew delta scale := by
  unfold fillIndex
  simp <;> omega

theorem signed_fill_bounded (i lev skew delta scale : Int) :
    -MAX_INDEX ≤ fillIndex false i lev skew delta scale ∧
      fillIndex false i lev skew delta scale ≤ MAX_INDEX := by
  simp only [fillIndex, Bool.false_eq_true, ↓reduceIte]
  exact index_is_bounded _

/-- Amounts are the pre-close position, and all outputs are integer atoms. -/
def checkClose (legacy : Bool) (side : Int) (margin size units cap : Nat)
    (entry index leverage longOi shortOi scale : Int) (feeBps pool pct : Nat)
    (expectedFill expectedPnl expectedFee expectedUser expectedPool : Int) : Bool :=
  let part := fun a : Nat => a * pct / 100
  let fill := fillIndex legacy index leverage (longOi - shortOi) (-side * part size) scale
  let profit := capPnl (pnl side (part units) entry fill) (part cap)
  let exposure := if legacy then part units * fill.toNat / 1000000 else part size
  let fee := bpsCeil exposure feeBps
  let payout := settlePayout (part margin) profit fee 0 pool
  fill == expectedFill && profit == expectedPnl && (fee : Int) == expectedFee &&
    (payout.toUser : Int) == expectedUser && (payout.poolAfter : Int) == expectedPool
end Quantperp

namespace Quantperp
/-- When an opening fee funds the reserve, a capped close preserves earlier claims and referral. -/
theorem opening_protects_existing (margin cap old pool opening referral closing : Nat)
    (raw : Int) (h : old + referral + cap ≤ pool + opening) :
    old + referral ≤ (settlePayout margin (capPnl raw cap) closing 0 (pool + opening)).poolAfter := by
  have hs := protected_reserves margin cap (old + referral + cap) (pool + opening) closing 0 raw
    (by omega) h
  omega
end Quantperp

namespace Quantperp

def teamCut (pool reserved refPay finalFee penalty rate : Nat) : Nat :=
  min ((finalFee * rate / 10000 - refPay) + penalty * rate / 10000)
    (pool - refPay - reserved)

theorem vesting_protects_reserves (pool reserved refPay finalFee penalty rate : Nat)
    (covered : reserved + refPay ≤ pool) :
    reserved ≤ pool - refPay - teamCut pool reserved refPay finalFee penalty rate := by
  unfold teamCut
  omega

theorem vesting_conserves (pool reserved refPay finalFee penalty rate : Nat)
    (covered : reserved + refPay ≤ pool) :
    let cut := teamCut pool reserved refPay finalFee penalty rate
    pool - refPay - cut + refPay + cut = pool := by
  unfold teamCut
  omega

theorem refund_conserves (pool margin user reward after refund : Nat)
    (balanced : pool + margin = user + reward + after) :
    pool + margin + refund = (user + refund) + reward + after := by omega

theorem referral_rounding (entryFee remainingFee : Nat) (h : remainingFee ≤ entryFee) :
    entryFee / 10 - remainingFee / 10 + remainingFee / 10 = entryFee / 10 := by omega

def checkFees (referred : Bool) (pool reserved cap entry percent paid penalty rate
    refOut teamOut newPool newReserve : Nat) : Bool :=
  let entryPart := entry * percent / 100
  let released := if referred then entry / 10 - (entry - entryPart) / 10 else 0
  let referral := if referred then released + paid / 10 else 0
  let remain := reserved - cap * percent / 100 - released
  let team := teamCut pool remain referral (entryPart + paid) penalty rate
  referral == refOut && team == teamOut && pool - referral - team == newPool && remain == newReserve
end Quantperp

namespace Quantperp
theorem withdrawal_preserves_hold (burn shares pool reserved hold : Nat)
    (h : burn ≤ shares) (covered : reserved + hold ≤ pool) :
    reserved + hold ≤ pool - amountForShares burn (pool - reserved - hold) shares := by
  have cap := (withdraw_never_dilutes burn (pool - reserved - hold) shares h).1
  omega
end Quantperp

namespace Quantperp
theorem marked_maintenance_floor (entry current rate : Nat) :
    entry * rate / 10000 ≤ max entry current * rate / 10000 := by
  exact Nat.div_le_div_right (Nat.mul_le_mul_right rate (Nat.le_max_left _ _))

theorem borrow_conserves (margin pool due : Nat) :
    (margin - min margin due) + (pool + min margin due) = margin + pool := by
  omega
end Quantperp

namespace Quantperp

/-- A serialized sequence of closes. A step releasing more than the remaining
    reserve is rejected without changing the book. -/
structure CloseStep where
  margin : Nat
  cap : Nat
  pnl : Int
  fee : Nat
  reward : Nat

def runCloses : List CloseStep → Nat → Nat → Nat × Nat
  | [], pool, reserved => (pool, reserved)
  | s :: rest, pool, reserved =>
    if s.cap ≤ reserved then
      let paid := settlePayout s.margin (capPnl s.pnl s.cap) s.fee s.reward pool
      runCloses rest paid.poolAfter (reserved - s.cap)
    else runCloses rest pool reserved

theorem serial_closes_preserve_coverage (steps : List CloseStep) (pool reserved : Nat)
    (covered : reserved ≤ pool) :
    (runCloses steps pool reserved).2 ≤ (runCloses steps pool reserved).1 := by
  induction steps generalizing pool reserved with
  | nil => exact covered
  | cons s rest ih =>
    simp only [runCloses]
    split
    · exact ih _ _ (protected_reserves _ _ _ _ _ _ _ (by assumption) covered)
    · exact ih _ _ covered

theorem underwater_payout (margin pool fee reward : Nat) (pnl : Int)
    (underwater : (margin : Int) + pnl ≤ 0) :
    let paid := settlePayout margin pnl fee reward pool
    paid.toUser = 0 ∧ paid.toLiquidator = 0 ∧ paid.poolAfter = margin + pool := by
  simp only [settlePayout]
  repeat' split
  all_goals omega

/-- Index differences telescope across any number of intervals for unchanged size. -/
def periodCharges (size start : Nat) : List Nat → Nat
  | [] => 0
  | d :: rest => size * ((start + d) - start) + periodCharges size (start + d) rest

theorem delayed_borrow_equals_intervals (size start : Nat) (changes : List Nat) :
    periodCharges size start changes = size * ((start + changes.sum) - start) := by
  induction changes generalizing start with
  | nil => simp [periodCharges]
  | cons d rest ih => simp [periodCharges, ih, Nat.mul_add]

end Quantperp

namespace Quantperp

/-- The residual used for the liquidation penalty is nonnegative even when
    the reward or requested fee exceeds the available equity. -/
theorem liquidation_penalty_bounded (margin pool fee reward : Nat) (pnl : Int) :
    let paid := settlePayout margin pnl fee reward pool
    let available := min ((margin : Int) + pnl).toNat (margin + pool)
    paid.toUser + paid.toLiquidator ≤ available ∧
      available ≤ paid.toUser + paid.toLiquidator + fee := by
  simp only [settlePayout]
  repeat' split
  all_goals omega

end Quantperp
