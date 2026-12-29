import Quantperp.Math

/-!
  What the money math guarantees, for every input. No bound on the size of any number.
-/
namespace Quantperp

/-- Money is conserved: what the user, the liquidator and the pool hold after a close is
    exactly the margin plus the pool before it. -/
theorem payout_conserves (margin : Nat) (p : Int) (fee reward pool : Nat) :
    let r := settlePayout margin p fee reward pool
    r.toUser + r.toLiquidator + r.poolAfter = margin + pool := by
  simp only [settlePayout]; split <;> split <;> split <;> omega

/-- A losing or flat position never takes money from the pool. -/
theorem loss_never_takes_from_pool (margin : Nat) (p : Int) (fee reward pool : Nat) (h : p ≤ 0) :
    let r := settlePayout margin p fee reward pool
    r.toUser + r.toLiquidator ≤ margin ∧ pool ≤ r.poolAfter := by
  simp only [settlePayout]; split <;> split <;> split <;> omega

/-- The user is never paid more than margin plus profit. -/
theorem user_never_overpaid (margin : Nat) (p : Int) (fee reward pool : Nat) (h : 0 < p) :
    ((settlePayout margin p fee reward pool).toUser : Int) ≤ margin + p := by
  simp only [settlePayout]; split <;> split <;> split <;> omega

/-- A position whose profit cap is reserved in the pool is paid exactly what it is owed
    (its margin plus its capped profit, or nothing when that is below zero), and the pool
    still covers every other reservation afterwards. -/
theorem reserved_position_is_paid_in_full (margin cap reserved pool : Nat) (raw : Int)
    (h1 : cap ≤ reserved) (h2 : reserved ≤ pool) :
    let owed : Int := (margin : Int) + capPnl raw cap
    let r := settlePayout margin (capPnl raw cap) 0 0 pool
    (0 < owed → (r.toUser : Int) = owed) ∧ (owed ≤ 0 → r.toUser = 0) ∧ reserved - cap ≤ r.poolAfter := by
  simp only [settlePayout, capPnl]
  refine ⟨?_, ?_, ?_⟩ <;> (repeat' split) <;> omega

/-- The index is always inside its bounds. -/
theorem index_is_bounded (v : Int) : -MAX_INDEX ≤ clampIndex v ∧ clampIndex v ≤ MAX_INDEX := by
  unfold clampIndex MAX_INDEX
  by_cases h1 : v > 1000000 * 1000000
  · simp only [h1, ite_true]; omega
  · by_cases h2 : v < -(1000000 * 1000000)
    · simp only [h1, h2, ite_true, ite_false]; omega
    · simp only [h1, h2, ite_false]; omega

/-- A fee is at least its exact share and less than one unit more. -/
theorem fee_rounds_up_by_less_than_one (amount bps : Nat) :
    amount * bps ≤ bpsCeil amount bps * 10000 ∧ bpsCeil amount bps * 10000 < amount * bps + 10000 := by
  simp only [bpsCeil]; generalize amount * bps = x; split <;> omega

/-- A fee of at most 100% is never more than the amount. -/
theorem fee_at_most_the_amount (amount bps : Nat) (h : bps ≤ 10000) : bpsCeil amount bps ≤ amount := by
  have hx : amount * bps ≤ amount * 10000 := Nat.mul_le_mul_left amount h
  simp only [bpsCeil]; generalize amount * bps = x at hx ⊢; split <;> omega

/-- A profit cap of at most 100% never reserves more than the position's size. -/
theorem cap_is_at_most_the_size (notional bps : Nat) (h : bps ≤ 10000) : maxProfit notional bps ≤ notional := by
  have hx : notional * bps ≤ notional * 10000 := Nat.mul_le_mul_left notional h
  simp only [maxProfit]; generalize notional * bps = x at hx ⊢; omega

/-- One side's profit is never more than the other side's loss: together they make 0 or -1. -/
theorem both_sides_never_win (units : Nat) (entry exit : Int) :
    let l := pnl 1 units entry exit
    let s := pnl (-1) units entry exit
    l + s ≤ 0 ∧ -1 ≤ l + s := by
  simp only [pnl, Int.mul_one, Int.mul_neg]; generalize (units : Int) * (exit - entry) = x; omega

/-- Profit has the sign of the score's move: up is good for the long and bad for the short. -/
theorem pnl_follows_the_score_up (units : Nat) (entry exit : Int) (h : entry ≤ exit) :
    0 ≤ pnl 1 units entry exit ∧ pnl (-1) units entry exit ≤ 0 := by
  have hx : 0 ≤ (units : Int) * (exit - entry) := Int.mul_nonneg (Int.natCast_nonneg units) (by omega)
  simp only [pnl, Int.mul_one, Int.mul_neg]; generalize (units : Int) * (exit - entry) = x at hx ⊢; omega

/-- And down is bad for the long and good for the short. -/
theorem pnl_follows_the_score_down (units : Nat) (entry exit : Int) (h : exit ≤ entry) :
    pnl 1 units entry exit ≤ 0 ∧ 0 ≤ pnl (-1) units entry exit := by
  have hx : (units : Int) * (exit - entry) ≤ 0 := Int.mul_nonpos_of_nonneg_of_nonpos (Int.natCast_nonneg units) (by omega)
  simp only [pnl, Int.mul_one, Int.mul_neg]; generalize (units : Int) * (exit - entry) = x at hx ⊢; omega

/-- A position that may not be liquidated still has money left: the pool is never owed by it. -/
theorem a_safe_position_is_not_bankrupt (margin : Nat) (side : Int) (units : Nat) (entry index : Int)
    (notional maintBps : Nat) (h : isLiquidatable margin side units entry index notional maintBps = false) :
    0 ≤ (margin : Int) + pnl side units entry index := by
  simp only [isLiquidatable, decide_eq_false_iff_not] at h; omega

/-- Depositing and taking it straight back never gains. -/
theorem deposit_then_withdraw_never_gains (a p t : Nat) :
    amountForShares (sharesForDeposit a p t) (p + a) (t + sharesForDeposit a p t) ≤ a := by
  simp only [amountForShares, sharesForDeposit]
  have hm : a * t / p * p ≤ a * t := Nat.div_mul_le_self _ _
  generalize a * t / p = m at hm ⊢
  apply Nat.div_le_of_le_mul
  -- m * (p + a) ≤ (t + m) * a
  have : m * (p + a) = m * p + m * a := Nat.mul_add _ _ _
  have : (t + m) * a = a * t + m * a := by rw [Nat.add_mul, Nat.mul_comm t a]
  omega

/-- A deposit never takes value from the LPs who stay: the pool per share does not fall. -/
theorem deposit_never_dilutes (x p t : Nat) :
    p * (t + sharesForDeposit x p t) ≤ (p + x) * t := by
  simp only [sharesForDeposit]
  have hm : x * t / p * p ≤ x * t := Nat.div_mul_le_self _ _
  generalize x * t / p = m at hm ⊢
  have : p * (t + m) = p * t + m * p := by rw [Nat.mul_add, Nat.mul_comm p m]
  have : (p + x) * t = p * t + x * t := Nat.add_mul _ _ _
  omega

/-- A withdrawal never takes value from the LPs who stay, and never more than the pool. -/
theorem withdraw_never_dilutes (x p t : Nat) (hx : x ≤ t) :
    amountForShares x p t ≤ p ∧ p * (t - x) ≤ (p - amountForShares x p t) * t := by
  simp only [amountForShares]
  have hm : x * p / t * t ≤ x * p := Nat.div_mul_le_self _ _
  have hle : x * p / t ≤ p := by
    apply Nat.div_le_of_le_mul; rw [Nat.mul_comm t p, Nat.mul_comm x p]; exact Nat.mul_le_mul_left p hx
  generalize x * p / t = out at hm hle ⊢
  refine ⟨hle, ?_⟩
  have h1 : p * (t - x) = p * t - p * x := Nat.mul_sub p t x
  have h2 : (p - out) * t = p * t - out * t := Nat.sub_mul p out t
  have h3 : x * p = p * x := Nat.mul_comm x p
  omega

end Quantperp
