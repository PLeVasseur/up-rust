-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UPProtocol.Spec.Safety.Deadlines

open Aeneas Aeneas.Std Result UpCoreStatusHex UPProtocol.Platform

namespace UpCoreBootDeadline

theorem boot_deadline_is_expired_refines (d : UPProtocol.Platform.BootDeadline)
    (dl now : time.BootDeadline) (hd : dl.val = d.expires) :
    ∃ b, time.BootDeadline.impl.is_expired_at dl now = ok b ∧ b = decide (d.expires < now.val) :=
  ⟨now > dl, rfl, by simp [hd, gt_iff_lt, UScalar.lt_equiv]⟩

theorem boot_deadline_remaining_ms_refines (d : UPProtocol.Platform.BootDeadline)
    (dl now : time.BootDeadline) (hd : dl.val = d.expires) :
    ∃ r, time.BootDeadline.impl.remaining_ms dl now = ok r ∧ r.val = d.expires - now.val :=
  ⟨core.num.U64.saturating_sub dl now, rfl, by rw [val_sat_sub, hd]⟩

private theorem anchor_eval (created wall_now boot_now ttl skew : Nat)
    (hwn : wall_now ≤ U64.max) (hbn : boot_now ≤ U64.max) :
    let src : ClockSource := ⟨1, 1, ⟨1000000, U64.max⟩, U64.max⟩
    (UPProtocol.Platform.anchor src src
      ⟨.unixMs, 1, 1, some wall_now⟩ ⟨.bootMs, 1, 1, some boot_now⟩ created ttl skew).map (·.expires) =
    if 0 < ttl ∧ ttl < 2 ^ 32 ∧ created < 2 ^ 48 ∧ created + ttl < 2 ^ 64 ∧
        created ≤ wall_now + skew ∧ wall_now ≤ created + ttl ∧
        boot_now + min ttl (created + ttl - wall_now) < 2 ^ 64 then
      some (boot_now + min ttl (created + ttl - wall_now))
    else none := by
  intro src
  have hmax : U64.max = 18446744073709551615 := U64.max_eq
  unfold UPProtocol.Platform.anchor
  have hw : sample? .unixMs src ⟨.unixMs, 1, 1, some wall_now⟩ = some wall_now := by simp [sample?, src, hwn]
  have hb : sample? .bootMs src ⟨.bootMs, 1, 1, some boot_now⟩ = some boot_now := by simp [sample?, src, hbn]
  rw [hw, hb]
  simp [guard, pure, failure, src]
  split_ifs <;> first | rfl | omega

theorem boot_deadline_anchor_wire_ttl_refines (created wall_now : time.EpochMs) (ttl : time.TtlMs)
    (boot_now : time.BootMs) (skew : time.DurationMs) :
    let src : ClockSource := ⟨1, 1, ⟨1000000, U64.max⟩, U64.max⟩
    ∃ r, time.BootDeadline.impl.anchor_wire_ttl created ttl wall_now boot_now skew = ok r ∧
      r.map UScalar.val = (UPProtocol.Platform.anchor src src
        ⟨.unixMs, 1, 1, some wall_now.val⟩ ⟨.bootMs, 1, 1, some boot_now.val⟩
        created.val ttl.val skew.val).map (·.expires) := by
  intro src
  have hlim_wp : time.UNIX_MS_LIMIT ⦃ m => m.val = 2 ^ 48 ⦄ := by unfold time.UNIX_MS_LIMIT; step*
  obtain ⟨lim, hlim, hlimv⟩ := ok_of_spec hlim_wp
  have hmax : U64.max = 18446744073709551615 := U64.max_eq
  have hsat := val_sat_add wall_now skew
  have hcast : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  have hcr : created.val < 2 ^ 64 := by scalar_tac
  have hwn_le : wall_now.val ≤ U64.max := by scalar_tac
  have hbn_le : boot_now.val ≤ U64.max := by scalar_tac
  have httl : ttl.val < 2 ^ 32 := by scalar_tac
  rw [anchor_eval created.val wall_now.val boot_now.val ttl.val skew.val hwn_le hbn_le]
  unfold time.BootDeadline.impl.anchor_wire_ttl
  rw [hlim]; simp only [lift, bind_ok]
  have hadd1 := U64.checked_add_bv_spec created (UScalar.cast .U64 ttl)
  by_cases h0 : ttl = 0#u32
  · simp only [h0, ↓reduceIte]; refine ⟨none, rfl, ?_⟩
    have hz0 : (0#u32).val = 0 := rfl
    split_ifs <;> [omega; rfl]
  · simp only [h0, ↓reduceIte]
    have httl_pos : 0 < ttl.val := by
      have hne : ttl.val ≠ (0#u32).val := fun hz => h0 ((UScalar.eq_equiv ttl 0#u32).mpr hz)
      have hz0 : (0#u32).val = 0 := rfl
      omega
    by_cases h1 : created ≥ lim
    · simp only [h1, ↓reduceIte]; refine ⟨none, rfl, ?_⟩
      have : 2 ^ 48 ≤ created.val := by have := (UScalar.le_equiv lim created).mp h1; omega
      split_ifs <;> [omega; rfl]
    · simp only [h1, ↓reduceIte]
      have hcr48 : created.val < 2 ^ 48 := by
        have : ¬(lim.val ≤ created.val) := fun hle => h1 ((UScalar.le_equiv lim created).mpr hle); omega
      cases ha1 : U64.checked_add created (UScalar.cast .U64 ttl) with
      | none => rw [ha1] at hadd1; omega
      | some v =>
        rw [ha1] at hadd1
        have hsub := U64.checked_sub_bv_spec v wall_now
        by_cases h2 : created > core.num.U64.saturating_add wall_now skew
        · simp only [h2, ↓reduceIte]; refine ⟨none, rfl, ?_⟩
          have : min U64.max (wall_now.val + skew.val) < created.val := by
            rw [← hsat]; exact (UScalar.lt_equiv _ _).mp h2
          split_ifs <;> [omega; rfl]
        · simp only [h2, ↓reduceIte]
          have hle_skew : created.val ≤ wall_now.val + skew.val := by
            have : ¬(min U64.max (wall_now.val + skew.val) < created.val) := by
              rw [← hsat]; exact fun hlt => h2 ((UScalar.lt_equiv _ _).mpr hlt)
            omega
          by_cases h3 : wall_now > v
          · simp only [h3, ↓reduceIte]; refine ⟨none, rfl, ?_⟩
            have : v.val < wall_now.val := (UScalar.lt_equiv _ _).mp h3
            split_ifs <;> [omega; rfl]
          · simp only [h3, ↓reduceIte]
            have hle_end : wall_now.val ≤ v.val := by
              have : ¬(v.val < wall_now.val) := fun hlt => h3 ((UScalar.lt_equiv _ _).mpr hlt); omega
            cases hs : U64.checked_sub v wall_now with
            | none => rw [hs] at hsub; omega
            | some r =>
              rw [hs] at hsub
              dsimp only
              by_cases hlt : r < UScalar.cast .U64 ttl
              · simp only [hlt, ↓reduceIte, bind_ok]
                have hltv : r.val < ttl.val := by
                  have := (UScalar.lt_equiv r (UScalar.cast .U64 ttl)).mp hlt; omega
                have hadd2 := U64.checked_add_bv_spec boot_now r
                cases ha2 : U64.checked_add boot_now r with
                | none => rw [ha2] at hadd2; refine ⟨none, rfl, ?_⟩; split_ifs <;> [omega; rfl]
                | some c => rw [ha2] at hadd2; refine ⟨some c, rfl, ?_⟩; split_ifs <;> [simp; omega]; omega
              · simp only [hlt, ↓reduceIte, bind_ok]
                have hltv : ttl.val ≤ r.val := by
                  have : ¬(r.val < ttl.val) := fun h => hlt ((UScalar.lt_equiv r (UScalar.cast .U64 ttl)).mpr (by omega))
                  omega
                have hadd2 := U64.checked_add_bv_spec boot_now (UScalar.cast .U64 ttl)
                cases ha2 : U64.checked_add boot_now (UScalar.cast .U64 ttl) with
                | none => rw [ha2] at hadd2; refine ⟨none, rfl, ?_⟩; split_ifs <;> [omega; rfl]
                | some c => rw [ha2] at hadd2; refine ⟨some c, rfl, ?_⟩; split_ifs <;> [simp; omega]; omega

theorem boot_deadline_ops_spec (start dl now : time.BootMs) (delay : time.DurationMs)
    (ttl : time.TtlMs) (o1 o2 : Option time.BootDeadline) :
    time.BootDeadline.impl.at_instant dl = ok dl ∧
    time.BootDeadline.impl.cutoff dl = ok dl ∧
    (∃ r, time.BootDeadline.impl.after start delay = ok r ∧
      r.map UScalar.val = if start.val + delay.val ≤ U64.max then some (start.val + delay.val) else none) ∧
    (∃ r, time.BootDeadline.impl.after_saturating start delay = ok r ∧
      r.val = min U64.max (start.val + delay.val)) ∧
    (∃ r, time.BootDeadline.impl.after_ttl start ttl = ok r ∧
      r.map UScalar.val = if start.val + ttl.val ≤ U64.max then some (start.val + ttl.val) else none) ∧
    (∃ b, time.BootDeadline.impl.is_reached_at dl now = ok b ∧ b = decide (dl.val ≤ now.val)) ∧
    (∃ r, time.BootDeadline.impl.remaining_at dl now = ok r ∧ r.val = dl.val - now.val) ∧
    (∃ r, time.BootDeadline.impl.wake_at_expiry dl = ok r ∧ r.val = min U64.max (dl.val + 1)) ∧
    (∃ r, time.BootDeadline.impl.remaining_until_wake dl now = ok r ∧
      r.val = min U64.max (dl.val + 1) - now.val) ∧
    time.BootDeadline.impl.earliest o1 o2 = ok (match o1, o2 with
      | none, none => none
      | none, some y => some y
      | some x, none => some x
      | some x, some y => if x ≤ y then some x else some y) := by
  have hc : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · have h := U64.checked_add_bv_spec start delay
    unfold time.BootDeadline.impl.after time.BootMs.impl.checked_add
    simp only [lift, bind_ok]
    cases hadd : U64.checked_add start delay with
    | none => rw [hadd] at h; refine ⟨none, by simp, ?_⟩; split_ifs <;> [omega; rfl]
    | some s => rw [hadd] at h; refine ⟨some s, by simp, ?_⟩; split_ifs <;> [simp [h.2.1]; omega]
  · exact ⟨core.num.U64.saturating_add start delay,
      by simp [time.BootDeadline.impl.after_saturating, time.BootMs.impl.saturating_add, lift], val_sat_add start delay⟩
  · have h := U64.checked_add_bv_spec start (UScalar.cast .U64 ttl)
    unfold time.BootDeadline.impl.after_ttl time.BootMs.impl.checked_add_ttl
    simp only [lift, bind_ok]
    cases hadd : U64.checked_add start (UScalar.cast .U64 ttl) with
    | none => rw [hadd] at h; refine ⟨none, by simp, ?_⟩; split_ifs <;> [omega; rfl]
    | some s => rw [hadd] at h; refine ⟨some s, by simp, ?_⟩; split_ifs <;> [simp [h.2.1, hc]; omega]
  · exact ⟨now >= dl, rfl, by simp [ge_iff_le, UScalar.le_equiv]⟩
  · exact ⟨core.num.U64.saturating_sub dl now, by simp [time.BootDeadline.impl.remaining_at, lift], val_sat_sub dl now⟩
  · exact ⟨core.num.U64.saturating_add dl 1#u64, by simp [time.BootDeadline.impl.wake_at_expiry, lift], val_sat_add dl 1#u64⟩
  · refine ⟨core.num.U64.saturating_sub (core.num.U64.saturating_add dl 1#u64) now,
      by simp [time.BootDeadline.impl.remaining_until_wake, lift], ?_⟩
    rw [val_sat_sub, val_sat_add]; rfl
  · unfold time.BootDeadline.impl.earliest
    cases o1 <;> cases o2 <;> simp; split_ifs <;> rfl

theorem boot_deadline_clone_spec (d : time.BootDeadline) :
    time.BootDeadline.Insts.CoreCloneClone.clone d = ok d := rfl

/-! ## Concrete non-vacuity witnesses for `BootDeadline` -/

namespace Witness

def specBootDeadline : UPProtocol.Platform.BootDeadline :=
  ⟨⟨1, 1, ⟨1000000, U64.max⟩, U64.max⟩, 1000, 1500⟩

theorem boot_deadline_is_expired_refines_w :
    type_of% (boot_deadline_is_expired_refines specBootDeadline 1500#u64 1600#u64 rfl) :=
  boot_deadline_is_expired_refines specBootDeadline 1500#u64 1600#u64 rfl

theorem boot_deadline_remaining_ms_refines_w :
    type_of% (boot_deadline_remaining_ms_refines specBootDeadline 1500#u64 1200#u64 rfl) :=
  boot_deadline_remaining_ms_refines specBootDeadline 1500#u64 1200#u64 rfl

theorem boot_deadline_anchor_wire_ttl_accepted_w :
    type_of% (boot_deadline_anchor_wire_ttl_refines 1000#u64 1200#u64 500#u32 5000#u64 100#u64) :=
  boot_deadline_anchor_wire_ttl_refines 1000#u64 1200#u64 500#u32 5000#u64 100#u64

theorem boot_deadline_anchor_wire_ttl_refused_w :
    type_of% (boot_deadline_anchor_wire_ttl_refines 1000#u64 1200#u64 0#u32 5000#u64 100#u64) :=
  boot_deadline_anchor_wire_ttl_refines 1000#u64 1200#u64 0#u32 5000#u64 100#u64

theorem boot_deadline_ops_spec_w :
    type_of% (boot_deadline_ops_spec 1000#u64 1500#u64 1200#u64 500#u64 500#u32 (some 1500#u64) (some 1600#u64)) :=
  boot_deadline_ops_spec 1000#u64 1500#u64 1200#u64 500#u64 500#u32 (some 1500#u64) (some 1600#u64)

theorem boot_deadline_clone_spec_w : type_of% (boot_deadline_clone_spec 1500#u64) :=
  boot_deadline_clone_spec 1500#u64

end Witness

end UpCoreBootDeadline
