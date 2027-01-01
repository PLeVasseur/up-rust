-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreUuid.Uuid
import UpCoreAttributes.Owned
import UPProtocol.Spec.Basics.UUID

/-!
# Typed clock domains, durations, deadlines, `Entropy62`, and fail-closed TTL expiry

All eight scalar newtypes in `up_core::time` erase transparently in Aeneas (`@[reducible]`
aliases to `U64` / `U32`), keeping zero-cost abstraction at runtime and direct refinement
against `UPProtocol.Spec.Basics.UUID.expired`.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreTime

theorem time_unix_ms_limit_spec : time.UNIX_MS_LIMIT ⦃ m => m.val = 2 ^ 48 ⦄ := by
  unfold time.UNIX_MS_LIMIT; step*

theorem time_entropy62_limit_spec : time.ENTROPY62_LIMIT ⦃ m => m.val = 2 ^ 62 ⦄ := by
  unfold time.ENTROPY62_LIMIT; step*

theorem time_entropy62_mask_spec : time.ENTROPY62_MASK ⦃ m => m.val = 2 ^ 62 - 1 ⦄ := by
  unfold time.ENTROPY62_MASK
  step with time_entropy62_limit_spec as ⟨lim, hlim⟩
  step as ⟨m, hm⟩
  omega

theorem epoch_ms_fits_uuid_v7_spec (t : time.EpochMs) :
    time.EpochMs.impl.fits_uuid_v7 t ⦃ b => b = decide (t.val < 2 ^ 48) ⦄ := by
  unfold time.EpochMs.impl.fits_uuid_v7
  step with time_unix_ms_limit_spec as ⟨lim, hlim⟩
  simp only [UScalar.lt_equiv, hlim]

theorem epoch_ms_saturating_add_spec (t : time.EpochMs) (d : time.DurationMs) :
    ∃ r, time.EpochMs.impl.saturating_add t d = ok r ∧ r.val = min U64.max (t.val + d.val) :=
  ⟨core.num.U64.saturating_add t d, by simp [time.EpochMs.impl.saturating_add, lift], val_sat_add t d⟩

theorem mono_ms_saturating_add_spec (t : time.MonoMs) (d : time.DurationMs) :
    ∃ r, time.MonoMs.impl.saturating_add t d = ok r ∧ r.val = min U64.max (t.val + d.val) :=
  ⟨core.num.U64.saturating_add t d, by simp [time.MonoMs.impl.saturating_add, lift], val_sat_add t d⟩

theorem boot_ms_saturating_add_spec (t : time.BootMs) (d : time.DurationMs) :
    ∃ r, time.BootMs.impl.saturating_add t d = ok r ∧ r.val = min U64.max (t.val + d.val) :=
  ⟨core.num.U64.saturating_add t d, by simp [time.BootMs.impl.saturating_add, lift], val_sat_add t d⟩

theorem ttl_ms_new_spec (ms : U32) :
    ∃ r, time.TtlMs.impl.new ms = ok r ∧
      (r = none ↔ ms.val = 0) ∧ (∀ t, r = some t → t = ms ∧ 0 < t.val) := by
  unfold time.TtlMs.impl.new
  by_cases h0 : ms = 0#u32
  · refine ⟨none, by simp [h0], ?_, by simp⟩
    simp [h0]
  · have hpos : 0 < ms.val := by
      have hne : ms.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz))
      omega
    refine ⟨some ms, by simp [h0], ?_, ?_⟩
    · simp; omega
    · intro t ht; cases ht; exact ⟨rfl, hpos⟩

theorem mono_deadline_is_expired_spec (dl : time.MonoDeadline) (now : time.MonoMs) :
    ∃ b, time.MonoDeadline.impl.is_expired_at dl now = ok b ∧ b = decide (dl.val < now.val) :=
  ⟨now > dl, rfl, by simp [gt_iff_lt, UScalar.lt_equiv]⟩

theorem mono_deadline_is_reached_spec (dl : time.MonoDeadline) (now : time.MonoMs) :
    ∃ b, time.MonoDeadline.impl.is_reached_at dl now = ok b ∧ b = decide (dl.val ≤ now.val) :=
  ⟨now >= dl, rfl, by simp [ge_iff_le, UScalar.le_equiv]⟩

theorem mono_deadline_remaining_spec (dl : time.MonoDeadline) (now : time.MonoMs) :
    ∃ r, time.MonoDeadline.impl.remaining_at dl now = ok r ∧ r.val = dl.val - now.val :=
  ⟨core.num.U64.saturating_sub dl now,
    by simp [time.MonoDeadline.impl.remaining_at, lift],
    val_sat_sub dl now⟩

theorem epoch_deadline_is_expired_spec (dl : time.EpochDeadline) (now : time.EpochMs) :
    ∃ b, time.EpochDeadline.impl.is_expired_at dl now = ok b ∧ b = decide (dl.val < now.val) :=
  ⟨now > dl, rfl, by simp [gt_iff_lt, UScalar.lt_equiv]⟩

theorem epoch_deadline_remaining_spec (dl : time.EpochDeadline) (now : time.EpochMs) :
    ∃ r, time.EpochDeadline.impl.remaining_at dl now = ok r ∧ r.val = dl.val - now.val :=
  ⟨core.num.U64.saturating_sub dl now,
    by simp [time.EpochDeadline.impl.remaining_at, lift],
    val_sat_sub dl now⟩

theorem entropy62_try_new_spec (raw : U64) :
    time.Entropy62.impl.try_new raw ⦃ r =>
      (raw.val < 2 ^ 62 → r = some raw) ∧ (¬ raw.val < 2 ^ 62 → r = none) ⦄ := by
  unfold time.Entropy62.impl.try_new
  step with time_entropy62_limit_spec as ⟨lim, hlim⟩
  split
  · rename_i hlt
    have hv : raw.val < 2 ^ 62 := by have := (UScalar.lt_equiv raw lim).mp hlt; omega
    simp only [WP.spec_ok]
    exact ⟨fun _ => trivial, fun h => absurd hv h⟩
  · rename_i hge
    have hv : ¬ raw.val < 2 ^ 62 := by
      intro hlt; exact hge ((UScalar.lt_equiv raw lim).mpr (by omega))
    simp only [WP.spec_ok]
    exact ⟨fun h => absurd h hv, fun _ => trivial⟩

theorem entropy62_from_u64_masked_spec (raw : U64) :
    time.Entropy62.impl.from_u64_masked raw ⦃ r => r.val = raw.val % 2 ^ 62 ∧ r.val < 2 ^ 62 ⦄ := by
  unfold time.Entropy62.impl.from_u64_masked
  step with time_entropy62_mask_spec as ⟨mask, hmask⟩
  simp only [lift, bind_ok, WP.spec_ok, UScalar.val_and, hmask, Nat.and_two_pow_sub_one_eq_mod]
  exact ⟨trivial, Nat.mod_lt _ (by positivity)⟩

theorem entropy62_from_be_bytes_spec (bytes : Array U8 8#usize) :
    time.Entropy62.impl.from_be_bytes bytes ⦃ r =>
      r.val = beVal (absArr bytes) % 2 ^ 62 ∧ r.val < 2 ^ 62 ⦄ := by
  unfold time.Entropy62.impl.from_be_bytes
  simp only [lift, bind_ok]
  step with time_entropy62_mask_spec as ⟨mask, hmask⟩
  simp only [UScalar.val_and, hmask, Nat.and_two_pow_sub_one_eq_mod, from_be_bytes64_val]
  exact ⟨rfl, Nat.mod_lt _ (by positivity)⟩

/-- `time::evaluate_expiry` is fail-closed: zero TTL is `Unbounded`; positive TTL with absent or
non-UUIDv7 ID is `Expired`; positive TTL with valid UUIDv7 matches `UPProtocol.Basics.UUID.expired`
and computes the exact inclusive deadline and remaining duration. -/
theorem evaluate_expiry_spec (id : Option uuid.UUID) (ttl : U32) (now : time.EpochMs) :
    ∃ s, time.evaluate_expiry id ttl now = ok s ∧
      (ttl.val = 0 → s = .Unbounded) ∧
      (0 < ttl.val → id = none → s = .Expired) ∧
      (∀ u, 0 < ttl.val → id = some u → (absUuid u).isV7 = false → s = .Expired) ∧
      (∀ u, 0 < ttl.val → id = some u → (absUuid u).isV7 = true →
        if (absUuid u).timestamp + ttl.val < now.val then
          s = .Expired
        else
          ∃ dl rem, s = .Live dl rem ∧
            dl.val = (absUuid u).timestamp + ttl.val ∧
            rem.val = (absUuid u).timestamp + ttl.val - now.val) ∧
      (∀ u, id = some u →
        time.ExpiryStatus.impl.is_expired s = ok ((absUuid u).expired (some (absTtl ttl)) now.val)) := by
  unfold time.evaluate_expiry
  by_cases h0 : ttl = 0#u32
  · have hz : ttl.val = 0 := by rw [h0]; rfl
    refine ⟨.Unbounded, (by simp [h0]), fun _ => rfl, fun h _ => (by omega),
      fun _ h _ _ => (by omega), fun _ h _ _ => (by omega), ?_⟩
    intro u _
    simp [time.ExpiryStatus.impl.is_expired, UUID.expired, absTtl, hz]
  · have hpos : 0 < ttl.val := by
      have hne : ttl.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz))
      omega
    cases id with
    | none =>
      refine ⟨.Expired, (by simp [h0]), fun h => (by omega), fun _ _ => rfl,
        fun _ _ h _ => (by cases h), fun _ _ h _ => (by cases h), fun _ h => (by cases h)⟩
    | some u =>
      obtain ⟨bv7, hbv7, hv7_eq⟩ := ok_of_spec (is_uprotocol_spec u)
      cases hv7 : (absUuid u).isV7 with
      | false =>
        rw [hv7] at hv7_eq; subst hv7_eq
        refine ⟨.Expired, (by simp [h0, hbv7]), fun h => (by omega), fun _ h => (by cases h),
          fun _ _ _ _ => rfl, fun u' _ hu hv => (by cases hu; rw [hv7] at hv; cases hv), ?_⟩
        intro u' hu
        cases hu
        simp [time.ExpiryStatus.impl.is_expired, UUID.expired, absTtl, hv7, hpos]
      | true =>
        rw [hv7] at hv7_eq; subst hv7_eq
        obtain ⟨ts, hts, hts_eq⟩ := ok_of_spec (timestamp_ms_spec u)
        have hts_lt : ts.val < 2 ^ 48 := by
          rw [hts_eq]; simp only [UUID.timestamp]; have := (absUuid u).msb.isLt; omega
        have ht_lt : ttl.val < 2 ^ 32 := by scalar_tac
        have hc : (UScalar.cast .U64 ttl).val = ttl.val := by simp
        let dl : U64 := core.num.U64.wrapping_add ts (UScalar.cast .U64 ttl)
        have hdl : dl.val = (absUuid u).timestamp + ttl.val := by
          show (core.num.U64.wrapping_add ts (UScalar.cast .U64 ttl)).val = _
          rw [core.num.U64.wrapping_add_val_eq, hc, UScalar.size_UScalarTyU64, u64_size,
            Nat.mod_eq_of_lt (by omega), hts_eq]
        by_cases hexp : dl < now
        · have hexp_nat : (absUuid u).timestamp + ttl.val < now.val := by
            rw [← hdl]; exact (UScalar.lt_equiv dl now).mp hexp
          have heval : (if ttl = 0#u32 then ok time.ExpiryStatus.Unbounded
              else do
                let b ← uuid.UUID.impl.is_uprotocol u
                if b = true then do
                  let i ← uuid.UUID.impl.timestamp_ms u
                  let i1 ← lift (UScalar.cast UScalarTy.U64 ttl)
                  let deadline_ms ← lift (core.num.U64.wrapping_add i i1)
                  if deadline_ms < now then ok time.ExpiryStatus.Expired
                  else do
                    let i2 ← lift (core.num.U64.wrapping_sub deadline_ms now)
                    ok (time.ExpiryStatus.Live deadline_ms i2)
                else ok time.ExpiryStatus.Expired) = ok .Expired := by
            simp only [h0, ↓reduceIte, hbv7, hts, lift, bind_ok]
            change (if dl < now then _ else _) = _
            simp only [hexp, ↓reduceIte]
          refine ⟨.Expired, heval, fun h => (by omega),
            fun _ h => (by cases h), fun u' _ hu h => (by cases hu; simp [hv7] at h),
            fun u' _ hu _ => (by cases hu; simp [hexp_nat]), ?_⟩
          intro u' hu; cases hu
          simp [time.ExpiryStatus.impl.is_expired, UUID.expired, absTtl, hv7, hpos, hexp_nat]
        · have hlive_nat : ¬ (absUuid u).timestamp + ttl.val < now.val := by
            intro hlt; exact hexp ((UScalar.lt_equiv dl now).mpr (by rw [hdl]; exact hlt))
          let rem : U64 := core.num.U64.wrapping_sub dl now
          have hrem : rem.val = (absUuid u).timestamp + ttl.val - now.val := by
            show (core.num.U64.wrapping_sub dl now).val = _
            have hle : now.val ≤ dl.val := by omega
            have hdl_lt : dl.val < 2 ^ 64 := by scalar_tac
            rw [core.num.U64.wrapping_sub_val_eq, UScalar.size_UScalarTyU64, u64_size]
            have : (dl.val + (2 ^ 64 - now.val)) % 2 ^ 64 = dl.val - now.val := by
              rw [show dl.val + (2 ^ 64 - now.val) = (dl.val - now.val) + 2 ^ 64 by omega,
                Nat.add_mod_right, Nat.mod_eq_of_lt (by omega)]
            rw [this, hdl]
          have heval : (if ttl = 0#u32 then ok time.ExpiryStatus.Unbounded
              else do
                let b ← uuid.UUID.impl.is_uprotocol u
                if b = true then do
                  let i ← uuid.UUID.impl.timestamp_ms u
                  let i1 ← lift (UScalar.cast UScalarTy.U64 ttl)
                  let deadline_ms ← lift (core.num.U64.wrapping_add i i1)
                  if deadline_ms < now then ok time.ExpiryStatus.Expired
                  else do
                    let i2 ← lift (core.num.U64.wrapping_sub deadline_ms now)
                    ok (time.ExpiryStatus.Live deadline_ms i2)
                else ok time.ExpiryStatus.Expired) = ok (.Live dl rem) := by
            simp only [h0, ↓reduceIte, hbv7, hts, lift, bind_ok]
            change (if dl < now then _ else _) = _
            simp only [hexp, ↓reduceIte, rem]; rfl
          refine ⟨.Live dl rem, heval, fun h => (by omega),
            fun _ h => (by cases h), fun u' _ hu h => (by cases hu; simp [hv7] at h),
            fun u' _ hu _ => (by cases hu; simp [hlive_nat]; exact ⟨hdl, hrem⟩), ?_⟩
          intro u' hu; cases hu
          simp [time.ExpiryStatus.impl.is_expired, UUID.expired, absTtl, hv7, hpos, hlive_nat]

/-- `UUID::is_expired_at` refines `UPProtocol.Basics.UUID.expired`. -/
theorem uuid_is_expired_at_refines (u : uuid.UUID) (ttl : Option time.TtlMs) (now : time.EpochMs) :
    ∃ b, uuid.UUID.impl.is_expired_at u ttl now = ok b ∧
      b = (absUuid u).expired (ttl.map absTtl) now.val := by
  unfold uuid.UUID.impl.is_expired_at uuid.UUID.impl.expiry_status_at
  cases ttl with
  | none =>
    simp [time.evaluate_expiry, time.ExpiryStatus.impl.is_expired, UUID.expired]
  | some t =>
    obtain ⟨s, hs, _, _, _, _, hexp⟩ := evaluate_expiry_spec (some u) t now
    refine ⟨(absUuid u).expired (some (absTtl t)) now.val, ?_, rfl⟩
    simp only [time.TtlMs.impl.as_millis, bind_ok, hs, hexp u rfl]

/-- `UAttributesRef::is_expired_at` is fail-closed on missing ID and agrees with
`UPProtocol.Basics.UUID.expired` whenever `id = some u`. -/
theorem attributes_ref_is_expired_at_refines (h : attributes.header.UAttributesRef)
    (now : time.EpochMs) :
    ∃ b, attributes.header.UAttributesRef.impl.is_expired_at h now = ok b ∧
      (h.ttl.val = 0 → b = false) ∧
      (0 < h.ttl.val → h.id = none → b = true) ∧
      (∀ u, h.id = some u → b = (absUuid u).expired (some (absTtl h.ttl)) now.val) := by
  unfold attributes.header.UAttributesRef.impl.is_expired_at
    attributes.header.UAttributesRef.impl.expiry_status_at
  obtain ⟨s, hs, hz, hnone, _, _, hsome⟩ := evaluate_expiry_spec h.id h.ttl now
  cases hs_ctor : s with
  | Unbounded =>
    refine ⟨false, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun _ => rfl, fun hpos hid => (by have := hnone hpos hid; rw [hs_ctor] at this; cases this), ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm
  | Live dl rem =>
    refine ⟨false, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun _ => rfl, fun hpos hid => (by have := hnone hpos hid; rw [hs_ctor] at this; cases this), ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm
  | Expired =>
    refine ⟨true, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun h0 => (by have := hz h0; rw [hs_ctor] at this; cases this), fun _ _ => rfl, ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm

/-- `UAttributes::is_expired_at` is fail-closed on missing ID and agrees with
`UPProtocol.Basics.UUID.expired` whenever `id = some u`. -/
theorem attributes_owned_is_expired_at_refines {N M : Usize}
    (a : attributes.owned.UAttributes N M) (now : time.EpochMs) :
    ∃ b, attributes.owned.UAttributes.impl.is_expired_at a now = ok b ∧
      (a.ttl.val = 0 → b = false) ∧
      (0 < a.ttl.val → a.id = none → b = true) ∧
      (∀ u, a.id = some u → b = (absUuid u).expired (some (absTtl a.ttl)) now.val) := by
  unfold attributes.owned.UAttributes.impl.is_expired_at
    attributes.owned.UAttributes.impl.expiry_status_at
  obtain ⟨s, hs, hz, hnone, _, _, hsome⟩ := evaluate_expiry_spec a.id a.ttl now
  cases hs_ctor : s with
  | Unbounded =>
    refine ⟨false, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun _ => rfl, fun hpos hid => (by have := hnone hpos hid; rw [hs_ctor] at this; cases this), ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm
  | Live dl rem =>
    refine ⟨false, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun _ => rfl, fun hpos hid => (by have := hnone hpos hid; rw [hs_ctor] at this; cases this), ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm
  | Expired =>
    refine ⟨true, (by simp [hs, hs_ctor, time.ExpiryStatus.impl.is_expired]),
      fun h0 => (by have := hz h0; rw [hs_ctor] at this; cases this), fun _ _ => rfl, ?_⟩
    intro u hu
    have he := hsome u hu
    rw [hs_ctor] at he
    simp [time.ExpiryStatus.impl.is_expired] at he
    exact he.symm

/-! ## Constants, checked/saturating arithmetic, deadlines, and `ExpiryStatus` accessors -/

private theorem val_u64_checked_add (a b : U64) :
    (U64.checked_add a b).map UScalar.val =
      if a.val + b.val ≤ U64.max then some (a.val + b.val) else none := by
  have h := U64.checked_add_bv_spec a b
  cases hc : U64.checked_add a b with
  | none => rw [hc] at h; simp; omega
  | some s => rw [hc] at h; simp; exact ⟨h.1, h.2.1⟩

private theorem val_u64_checked_sub (a b : U64) :
    (U64.checked_sub a b).map UScalar.val =
      if b.val ≤ a.val then some (a.val - b.val) else none := by
  have h := U64.checked_sub_bv_spec a b
  cases hc : U64.checked_sub a b with
  | none => rw [hc] at h; simp; omega
  | some s => rw [hc] at h; simp; exact ⟨h.1, h.2.1⟩

private theorem val_u64_checked_mul (a b : U64) :
    (U64.checked_mul a b).map UScalar.val =
      if a.val * b.val ≤ U64.max then some (a.val * b.val) else none := by
  have h := U64.checked_mul_bv_spec a b
  cases hc : U64.checked_mul a b with
  | none => rw [hc] at h; simp; omega
  | some s => rw [hc] at h; simp; exact ⟨h.1, h.2.1⟩

private theorem val_u32_checked_mul (a b : U32) :
    (U32.checked_mul a b).map UScalar.val =
      if a.val * b.val ≤ U32.max then some (a.val * b.val) else none := by
  have h := U32.checked_mul_bv_spec a b
  cases hc : U32.checked_mul a b with
  | none => rw [hc] at h; simp; omega
  | some s => rw [hc] at h; simp; exact ⟨h.1, h.2.1⟩

private def optMinU64 (a b : Option U64) : Option U64 :=
  match a, b with
  | none, none => none
  | none, some y => some y
  | some x, none => some x
  | some x, some y => if x ≤ y then some x else some y

theorem time_constants_spec :
    time.MS_PER_SEC_U64.val = 1000 ∧
    time.MS_PER_MIN_U64.val = 60000 ∧
    time.MS_PER_SEC_U32.val = 1000 ∧
    time.MS_PER_MIN_U32.val = 60000 ∧
    time.U32_MAX.val = U32.max ∧
    time.U64_MAX.val = U64.max ∧
    time.EpochMs.impl.ZERO.val = 0 ∧
    time.MonoMs.impl.ZERO.val = 0 ∧
    time.BootMs.impl.ZERO.val = 0 ∧
    time.DurationMs.impl.ZERO.val = 0 ∧
    time.DurationMs.impl.ONE_MS.val = 1 ∧
    time.TtlMs.impl.MS_100.val = 100 ∧
    time.TtlMs.impl.MS_500.val = 500 ∧
    time.TtlMs.impl.SEC_1.val = 1000 ∧
    time.TtlMs.impl.SEC_5.val = 5000 ∧
    time.TtlMs.impl.SEC_30.val = 30000 ∧
    time.TtlMs.impl.MIN_5.val = 300000 ∧
    time.TtlMs.impl.MAX.val = U32.max := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [time.MS_PER_SEC_U64, time.MS_PER_MIN_U64, time.MS_PER_SEC_U32, time.MS_PER_MIN_U32,
      time.U32_MAX, time.U64_MAX, time.EpochMs.impl.ZERO, time.MonoMs.impl.ZERO,
      time.BootMs.impl.ZERO, time.DurationMs.impl.ZERO, time.DurationMs.impl.ONE_MS,
      time.TtlMs.impl.MS_100, time.TtlMs.impl.MS_500, time.TtlMs.impl.SEC_1,
      time.TtlMs.impl.SEC_5, time.TtlMs.impl.SEC_30, time.TtlMs.impl.MIN_5, time.TtlMs.impl.MAX,
      U32.max_eq, U64.max_eq]

theorem epoch_ms_max_uuid_v7_spec :
    time.EpochMs.impl.MAX_UUID_V7 ⦃ m => m.val = 2 ^ 48 - 1 ⦄ := by
  unfold time.EpochMs.impl.MAX_UUID_V7
  step with time_unix_ms_limit_spec as ⟨lim, hlim⟩
  step as ⟨m, hm⟩
  omega

theorem entropy62_max_spec :
    time.Entropy62.impl.MAX ⦃ m => m.val = 2 ^ 62 - 1 ⦄ := by
  unfold time.Entropy62.impl.MAX
  step with time_entropy62_mask_spec as ⟨mask, hmask⟩
  exact hmask

theorem epoch_ms_ops_spec (t u : time.EpochMs) (d : time.DurationMs) (ttl : time.TtlMs) :
    time.EpochMs.impl.from_millis t = ok t ∧
    (∃ r, time.EpochMs.impl.checked_add t d = ok r ∧
      r.map UScalar.val = if t.val + d.val ≤ U64.max then some (t.val + d.val) else none) ∧
    (∃ r, time.EpochMs.impl.checked_add_ttl t ttl = ok r ∧
      r.map UScalar.val = if t.val + ttl.val ≤ U64.max then some (t.val + ttl.val) else none) ∧
    (∃ r, time.EpochMs.impl.saturating_add_ttl t ttl = ok r ∧
      r.val = min U64.max (t.val + ttl.val)) ∧
    (∃ r, time.EpochMs.impl.checked_sub t d = ok r ∧
      r.map UScalar.val = if d.val ≤ t.val then some (t.val - d.val) else none) ∧
    (∃ r, time.EpochMs.impl.saturating_sub t d = ok r ∧ r.val = t.val - d.val) ∧
    (∃ r, time.EpochMs.impl.checked_duration_since t u = ok r ∧
      r.map UScalar.val = if u.val ≤ t.val then some (t.val - u.val) else none) ∧
    (∃ r, time.EpochMs.impl.saturating_duration_since t u = ok r ∧ r.val = t.val - u.val) ∧
    (∃ r, time.EpochMs.impl.earlier t u = ok r ∧ r.val = min t.val u.val) ∧
    (∃ r, time.EpochMs.impl.later t u = ok r ∧ r.val = max t.val u.val) := by
  have hc : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  refine ⟨rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · refine ⟨U64.checked_add t d, ?_, val_u64_checked_add t d⟩
    unfold time.EpochMs.impl.checked_add; simp only [lift, bind_ok]; cases U64.checked_add t d <;> rfl
  · refine ⟨U64.checked_add t (UScalar.cast .U64 ttl), ?_, ?_⟩
    · unfold time.EpochMs.impl.checked_add_ttl; simp only [lift, bind_ok]; cases U64.checked_add t (UScalar.cast .U64 ttl) <;> rfl
    · rw [val_u64_checked_add, hc]
  · refine ⟨core.num.U64.saturating_add t (UScalar.cast .U64 ttl), by simp [time.EpochMs.impl.saturating_add_ttl, lift], ?_⟩
    rw [val_sat_add, hc]
  · refine ⟨U64.checked_sub t d, ?_, val_u64_checked_sub t d⟩
    unfold time.EpochMs.impl.checked_sub; simp only [lift, bind_ok]; cases U64.checked_sub t d <;> rfl
  · exact ⟨core.num.U64.saturating_sub t d, by simp [time.EpochMs.impl.saturating_sub, lift], val_sat_sub t d⟩
  · refine ⟨U64.checked_sub t u, ?_, val_u64_checked_sub t u⟩
    unfold time.EpochMs.impl.checked_duration_since; simp only [lift, bind_ok]; cases U64.checked_sub t u <;> rfl
  · exact ⟨core.num.U64.saturating_sub t u, by simp [time.EpochMs.impl.saturating_duration_since, lift], val_sat_sub t u⟩
  · unfold time.EpochMs.impl.earlier
    split_ifs with h
    · have hle : t.val ≤ u.val := (UScalar.le_equiv t u).mp h
      exact ⟨t, rfl, by omega⟩
    · have hgt : u.val < t.val := by
        have : ¬ t.val ≤ u.val := fun hle => h ((UScalar.le_equiv t u).mpr hle); omega
      exact ⟨u, rfl, by omega⟩
  · unfold time.EpochMs.impl.later
    split_ifs with h
    · have hge : u.val ≤ t.val := (UScalar.le_equiv u t).mp h
      exact ⟨t, rfl, by omega⟩
    · have hlt : t.val < u.val := by
        have : ¬ u.val ≤ t.val := fun hle => h ((UScalar.le_equiv u t).mpr hle); omega
      exact ⟨u, rfl, by omega⟩

theorem mono_ms_ops_spec (t u : time.MonoMs) (d : time.DurationMs) (ttl : time.TtlMs) :
    time.MonoMs.impl.from_millis t = ok t ∧
    time.MonoMs.impl.as_millis t = ok t ∧
    (∃ r, time.MonoMs.impl.checked_add t d = ok r ∧
      r.map UScalar.val = if t.val + d.val ≤ U64.max then some (t.val + d.val) else none) ∧
    (∃ r, time.MonoMs.impl.checked_add_ttl t ttl = ok r ∧
      r.map UScalar.val = if t.val + ttl.val ≤ U64.max then some (t.val + ttl.val) else none) ∧
    (∃ r, time.MonoMs.impl.saturating_add_ttl t ttl = ok r ∧
      r.val = min U64.max (t.val + ttl.val)) ∧
    (∃ r, time.MonoMs.impl.checked_sub t d = ok r ∧
      r.map UScalar.val = if d.val ≤ t.val then some (t.val - d.val) else none) ∧
    (∃ r, time.MonoMs.impl.saturating_sub t d = ok r ∧ r.val = t.val - d.val) ∧
    (∃ r, time.MonoMs.impl.checked_duration_since t u = ok r ∧
      r.map UScalar.val = if u.val ≤ t.val then some (t.val - u.val) else none) ∧
    (∃ r, time.MonoMs.impl.saturating_duration_since t u = ok r ∧ r.val = t.val - u.val) ∧
    (∃ r, time.MonoMs.impl.earlier t u = ok r ∧ r.val = min t.val u.val) ∧
    (∃ r, time.MonoMs.impl.later t u = ok r ∧ r.val = max t.val u.val) := by
  have hc : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · refine ⟨U64.checked_add t d, ?_, val_u64_checked_add t d⟩
    unfold time.MonoMs.impl.checked_add; simp only [lift, bind_ok]; cases U64.checked_add t d <;> rfl
  · refine ⟨U64.checked_add t (UScalar.cast .U64 ttl), ?_, ?_⟩
    · unfold time.MonoMs.impl.checked_add_ttl; simp only [lift, bind_ok]; cases U64.checked_add t (UScalar.cast .U64 ttl) <;> rfl
    · rw [val_u64_checked_add, hc]
  · refine ⟨core.num.U64.saturating_add t (UScalar.cast .U64 ttl), by simp [time.MonoMs.impl.saturating_add_ttl, lift], ?_⟩
    rw [val_sat_add, hc]
  · refine ⟨U64.checked_sub t d, ?_, val_u64_checked_sub t d⟩
    unfold time.MonoMs.impl.checked_sub; simp only [lift, bind_ok]; cases U64.checked_sub t d <;> rfl
  · exact ⟨core.num.U64.saturating_sub t d, by simp [time.MonoMs.impl.saturating_sub, lift], val_sat_sub t d⟩
  · refine ⟨U64.checked_sub t u, ?_, val_u64_checked_sub t u⟩
    unfold time.MonoMs.impl.checked_duration_since; simp only [lift, bind_ok]; cases U64.checked_sub t u <;> rfl
  · exact ⟨core.num.U64.saturating_sub t u, by simp [time.MonoMs.impl.saturating_duration_since, lift], val_sat_sub t u⟩
  · unfold time.MonoMs.impl.earlier
    split_ifs with h
    · have hle : t.val ≤ u.val := (UScalar.le_equiv t u).mp h
      exact ⟨t, rfl, by omega⟩
    · have hgt : u.val < t.val := by
        have : ¬ t.val ≤ u.val := fun hle => h ((UScalar.le_equiv t u).mpr hle); omega
      exact ⟨u, rfl, by omega⟩
  · unfold time.MonoMs.impl.later
    split_ifs with h
    · have hge : u.val ≤ t.val := (UScalar.le_equiv u t).mp h
      exact ⟨t, rfl, by omega⟩
    · have hlt : t.val < u.val := by
        have : ¬ u.val ≤ t.val := fun hle => h ((UScalar.le_equiv u t).mpr hle); omega
      exact ⟨u, rfl, by omega⟩

theorem boot_ms_ops_spec (t u : time.BootMs) (d : time.DurationMs) (ttl : time.TtlMs) :
    time.BootMs.impl.from_millis t = ok t ∧
    time.BootMs.impl.as_millis t = ok t ∧
    (∃ r, time.BootMs.impl.checked_add t d = ok r ∧
      r.map UScalar.val = if t.val + d.val ≤ U64.max then some (t.val + d.val) else none) ∧
    (∃ r, time.BootMs.impl.checked_add_ttl t ttl = ok r ∧
      r.map UScalar.val = if t.val + ttl.val ≤ U64.max then some (t.val + ttl.val) else none) ∧
    (∃ r, time.BootMs.impl.saturating_add_ttl t ttl = ok r ∧
      r.val = min U64.max (t.val + ttl.val)) ∧
    (∃ r, time.BootMs.impl.checked_sub t d = ok r ∧
      r.map UScalar.val = if d.val ≤ t.val then some (t.val - d.val) else none) ∧
    (∃ r, time.BootMs.impl.saturating_sub t d = ok r ∧ r.val = t.val - d.val) ∧
    (∃ r, time.BootMs.impl.checked_duration_since t u = ok r ∧
      r.map UScalar.val = if u.val ≤ t.val then some (t.val - u.val) else none) ∧
    (∃ r, time.BootMs.impl.saturating_duration_since t u = ok r ∧ r.val = t.val - u.val) ∧
    (∃ r, time.BootMs.impl.earlier t u = ok r ∧ r.val = min t.val u.val) ∧
    (∃ r, time.BootMs.impl.later t u = ok r ∧ r.val = max t.val u.val) := by
  have hc : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · refine ⟨U64.checked_add t d, ?_, val_u64_checked_add t d⟩
    unfold time.BootMs.impl.checked_add; simp only [lift, bind_ok]; cases U64.checked_add t d <;> rfl
  · refine ⟨U64.checked_add t (UScalar.cast .U64 ttl), ?_, ?_⟩
    · unfold time.BootMs.impl.checked_add_ttl; simp only [lift, bind_ok]; cases U64.checked_add t (UScalar.cast .U64 ttl) <;> rfl
    · rw [val_u64_checked_add, hc]
  · refine ⟨core.num.U64.saturating_add t (UScalar.cast .U64 ttl), by simp [time.BootMs.impl.saturating_add_ttl, lift], ?_⟩
    rw [val_sat_add, hc]
  · refine ⟨U64.checked_sub t d, ?_, val_u64_checked_sub t d⟩
    unfold time.BootMs.impl.checked_sub; simp only [lift, bind_ok]; cases U64.checked_sub t d <;> rfl
  · exact ⟨core.num.U64.saturating_sub t d, by simp [time.BootMs.impl.saturating_sub, lift], val_sat_sub t d⟩
  · refine ⟨U64.checked_sub t u, ?_, val_u64_checked_sub t u⟩
    unfold time.BootMs.impl.checked_duration_since; simp only [lift, bind_ok]; cases U64.checked_sub t u <;> rfl
  · exact ⟨core.num.U64.saturating_sub t u, by simp [time.BootMs.impl.saturating_duration_since, lift], val_sat_sub t u⟩
  · unfold time.BootMs.impl.earlier
    split_ifs with h
    · have hle : t.val ≤ u.val := (UScalar.le_equiv t u).mp h
      exact ⟨t, rfl, by omega⟩
    · have hgt : u.val < t.val := by
        have : ¬ t.val ≤ u.val := fun hle => h ((UScalar.le_equiv t u).mpr hle); omega
      exact ⟨u, rfl, by omega⟩
  · unfold time.BootMs.impl.later
    split_ifs with h
    · have hge : u.val ≤ t.val := (UScalar.le_equiv u t).mp h
      exact ⟨t, rfl, by omega⟩
    · have hlt : t.val < u.val := by
        have : ¬ u.val ≤ t.val := fun hle => h ((UScalar.le_equiv u t).mpr hle); omega
      exact ⟨u, rfl, by omega⟩

theorem duration_ms_ops_spec (d rhs : time.DurationMs) (n : U32) (ttl : time.TtlMs)
    (o1 o2 : Option time.DurationMs) :
    time.DurationMs.impl.from_millis d = ok d ∧
    time.DurationMs.impl.as_millis d = ok d ∧
    (∃ r, time.DurationMs.impl.from_secs n = ok r ∧ r.val = n.val * 1000) ∧
    (∃ r, time.DurationMs.impl.from_mins n = ok r ∧ r.val = n.val * 60000) ∧
    (∃ r, time.DurationMs.impl.from_ttl ttl = ok r ∧ r.val = ttl.val) ∧
    time.DurationMs.impl.is_zero d = ok (decide (d.val = 0)) ∧
    (∃ r, time.DurationMs.impl.checked_add d rhs = ok r ∧
      r.map UScalar.val = if d.val + rhs.val ≤ U64.max then some (d.val + rhs.val) else none) ∧
    (∃ r, time.DurationMs.impl.saturating_add d rhs = ok r ∧
      r.val = min U64.max (d.val + rhs.val)) ∧
    (∃ r, time.DurationMs.impl.checked_sub d rhs = ok r ∧
      r.map UScalar.val = if rhs.val ≤ d.val then some (d.val - rhs.val) else none) ∧
    (∃ r, time.DurationMs.impl.saturating_sub d rhs = ok r ∧ r.val = d.val - rhs.val) ∧
    (∃ r, time.DurationMs.impl.checked_mul d n = ok r ∧
      r.map UScalar.val = if d.val * n.val ≤ U64.max then some (d.val * n.val) else none) ∧
    (∃ r, time.DurationMs.impl.saturating_mul d n = ok r ∧
      r.val = min U64.max (d.val * n.val)) ∧
    time.DurationMs.impl.earliest o1 o2 = ok (optMinU64 o1 o2) := by
  have hn : n.val < 2 ^ 32 := by scalar_tac
  have hnc : (UScalar.cast .U64 n).val = n.val := by scalar_tac
  have htc : (UScalar.cast .U64 ttl).val = ttl.val := by scalar_tac
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · refine ⟨core.num.U64.wrapping_mul (UScalar.cast .U64 n) time.MS_PER_SEC_U64, by simp [time.DurationMs.impl.from_secs, lift], ?_⟩
    rw [core.num.U64.wrapping_mul_val_eq, hnc, UScalar.size_UScalarTyU64, u64_size]
    have h1000 : time.MS_PER_SEC_U64.val = 1000 := time_constants_spec.1
    rw [h1000]
    exact Nat.mod_eq_of_lt (by omega)
  · refine ⟨core.num.U64.wrapping_mul (UScalar.cast .U64 n) time.MS_PER_MIN_U64, by simp [time.DurationMs.impl.from_mins, lift], ?_⟩
    rw [core.num.U64.wrapping_mul_val_eq, hnc, UScalar.size_UScalarTyU64, u64_size]
    have h60k : time.MS_PER_MIN_U64.val = 60000 := time_constants_spec.2.1
    rw [h60k]
    exact Nat.mod_eq_of_lt (by omega)
  · exact ⟨UScalar.cast .U64 ttl, by simp [time.DurationMs.impl.from_ttl, lift], htc⟩
  · unfold time.DurationMs.impl.is_zero
    simp only [UScalar.eq_equiv]; rfl
  · refine ⟨U64.checked_add d rhs, ?_, val_u64_checked_add d rhs⟩
    unfold time.DurationMs.impl.checked_add; simp only [lift, bind_ok]; cases U64.checked_add d rhs <;> rfl
  · exact ⟨core.num.U64.saturating_add d rhs, by simp [time.DurationMs.impl.saturating_add, lift], val_sat_add d rhs⟩
  · refine ⟨U64.checked_sub d rhs, ?_, val_u64_checked_sub d rhs⟩
    unfold time.DurationMs.impl.checked_sub; simp only [lift, bind_ok]; cases U64.checked_sub d rhs <;> rfl
  · exact ⟨core.num.U64.saturating_sub d rhs, by simp [time.DurationMs.impl.saturating_sub, lift], val_sat_sub d rhs⟩
  · refine ⟨U64.checked_mul d (UScalar.cast .U64 n), ?_, ?_⟩
    · unfold time.DurationMs.impl.checked_mul; simp only [lift, bind_ok]; cases U64.checked_mul d (UScalar.cast .U64 n) <;> rfl
    · rw [val_u64_checked_mul, hnc]
  · unfold time.DurationMs.impl.saturating_mul
    simp only [lift, bind_ok]
    have hm := U64.checked_mul_bv_spec d (UScalar.cast .U64 n)
    rw [hnc] at hm
    cases hmul : U64.checked_mul d (UScalar.cast .U64 n) with
    | none =>
      rw [hmul] at hm
      refine ⟨time.U64_MAX, rfl, ?_⟩
      have hmaxv : time.U64_MAX.val = U64.max := by simp [time.U64_MAX, U64.max_eq]
      rw [hmaxv]; omega
    | some p =>
      rw [hmul] at hm
      refine ⟨p, rfl, ?_⟩
      have hp : p.val ≤ U64.max := by scalar_tac
      omega
  · unfold time.DurationMs.impl.earliest optMinU64
    cases o1 <;> cases o2 <;> simp; split_ifs <;> rfl

theorem ttl_ms_ops_spec (n : U32) (ttl : time.TtlMs) :
    (∃ r, time.TtlMs.impl.from_secs n = ok r ∧
      r.map UScalar.val = if 0 < n.val ∧ n.val * 1000 ≤ U32.max then some (n.val * 1000) else none) ∧
    (∃ r, time.TtlMs.impl.from_mins n = ok r ∧
      r.map UScalar.val = if 0 < n.val ∧ n.val * 60000 ≤ U32.max then some (n.val * 60000) else none) ∧
    (∃ r, time.TtlMs.impl.to_duration ttl = ok r ∧ r.val = ttl.val) := by
  have hsec : time.MS_PER_SEC_U32.val = 1000 := time_constants_spec.2.2.1
  have hmin : time.MS_PER_MIN_U32.val = 60000 := time_constants_spec.2.2.2.1
  refine ⟨?_, ?_, ?_⟩
  · unfold time.TtlMs.impl.from_secs
    by_cases h0 : n = 0#u32
    · have hz : n.val = 0 := by rw [h0]; rfl
      refine ⟨none, by simp [h0], by simp [hz]⟩
    · have hpos : 0 < n.val := by
        have hne : n.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz)); omega
      have hm := val_u32_checked_mul n time.MS_PER_SEC_U32
      rw [hsec] at hm
      cases hmul : U32.checked_mul n time.MS_PER_SEC_U32 with
      | none =>
        rw [hmul] at hm
        refine ⟨none, by simp [h0, lift], ?_⟩
        split_ifs at hm with hle
        · cases hm
        · simp [hpos, hle]
      | some v =>
        rw [hmul] at hm
        refine ⟨some v, by simp [h0, lift], ?_⟩
        split_ifs at hm with hle
        · simp [hpos, hle] at hm ⊢; exact hm
        · cases hm
  · unfold time.TtlMs.impl.from_mins
    by_cases h0 : n = 0#u32
    · have hz : n.val = 0 := by rw [h0]; rfl
      refine ⟨none, by simp [h0], by simp [hz]⟩
    · have hpos : 0 < n.val := by
        have hne : n.val ≠ 0 := fun hz => h0 (UScalar.eq_of_val_eq (by simpa using hz)); omega
      have hm := val_u32_checked_mul n time.MS_PER_MIN_U32
      rw [hmin] at hm
      cases hmul : U32.checked_mul n time.MS_PER_MIN_U32 with
      | none =>
        rw [hmul] at hm
        refine ⟨none, by simp [h0, lift], ?_⟩
        split_ifs at hm with hle
        · cases hm
        · simp [hpos, hle]
      | some v =>
        rw [hmul] at hm
        refine ⟨some v, by simp [h0, lift], ?_⟩
        split_ifs at hm with hle
        · simp [hpos, hle] at hm ⊢; exact hm
        · cases hm
  · exact ⟨UScalar.cast .U64 ttl, by simp [time.TtlMs.impl.to_duration, lift], by scalar_tac⟩

theorem mono_deadline_ops_spec (start dl now : time.MonoMs) (delay : time.DurationMs)
    (o1 o2 : Option time.MonoDeadline) :
    time.MonoDeadline.impl.at_instant dl = ok dl ∧
    time.MonoDeadline.impl.cutoff dl = ok dl ∧
    (∃ r, time.MonoDeadline.impl.after start delay = ok r ∧
      r.map UScalar.val = if start.val + delay.val ≤ U64.max then some (start.val + delay.val) else none) ∧
    (∃ r, time.MonoDeadline.impl.after_saturating start delay = ok r ∧
      r.val = min U64.max (start.val + delay.val)) ∧
    (∃ r, time.MonoDeadline.impl.wake_at_expiry dl = ok r ∧ r.val = min U64.max (dl.val + 1)) ∧
    (∃ r, time.MonoDeadline.impl.remaining_until_wake dl now = ok r ∧
      r.val = min U64.max (dl.val + 1) - now.val) ∧
    time.MonoDeadline.impl.earliest o1 o2 = ok (optMinU64 o1 o2) := by
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_⟩
  · obtain ⟨r, hr, hv⟩ := (mono_ms_ops_spec start start delay 1#u32).2.2.1
    refine ⟨r, ?_, hv⟩
    unfold time.MonoDeadline.impl.after; rw [hr]; simp only [bind_ok]; cases r <;> rfl
  · obtain ⟨r, hr, hv⟩ := mono_ms_saturating_add_spec start delay
    exact ⟨r, by simp [time.MonoDeadline.impl.after_saturating, hr], hv⟩
  · exact ⟨core.num.U64.saturating_add dl 1#u64, by simp [time.MonoDeadline.impl.wake_at_expiry, lift], val_sat_add dl 1#u64⟩
  · refine ⟨core.num.U64.saturating_sub (core.num.U64.saturating_add dl 1#u64) now,
      by simp [time.MonoDeadline.impl.remaining_until_wake, lift], ?_⟩
    rw [val_sat_sub, val_sat_add]; rfl
  · unfold time.MonoDeadline.impl.earliest optMinU64
    cases o1 <;> cases o2 <;> simp; split_ifs <;> rfl

theorem epoch_deadline_ops_spec (start dl now : time.EpochMs) (delay : time.DurationMs)
    (ttl : time.TtlMs) (o1 o2 : Option time.EpochDeadline) :
    time.EpochDeadline.impl.at_instant dl = ok dl ∧
    time.EpochDeadline.impl.cutoff dl = ok dl ∧
    (∃ r, time.EpochDeadline.impl.after start delay = ok r ∧
      r.map UScalar.val = if start.val + delay.val ≤ U64.max then some (start.val + delay.val) else none) ∧
    (∃ r, time.EpochDeadline.impl.after_saturating start delay = ok r ∧
      r.val = min U64.max (start.val + delay.val)) ∧
    (∃ r, time.EpochDeadline.impl.after_ttl start ttl = ok r ∧
      r.map UScalar.val = if start.val + ttl.val ≤ U64.max then some (start.val + ttl.val) else none) ∧
    (∃ b, time.EpochDeadline.impl.is_reached_at dl now = ok b ∧ b = decide (dl.val ≤ now.val)) ∧
    (∃ r, time.EpochDeadline.impl.wake_at_expiry dl = ok r ∧ r.val = min U64.max (dl.val + 1)) ∧
    (∃ r, time.EpochDeadline.impl.remaining_until_wake dl now = ok r ∧
      r.val = min U64.max (dl.val + 1) - now.val) ∧
    time.EpochDeadline.impl.earliest o1 o2 = ok (optMinU64 o1 o2) := by
  refine ⟨rfl, rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · obtain ⟨r, hr, hv⟩ := (epoch_ms_ops_spec start start delay ttl).2.1
    refine ⟨r, ?_, hv⟩
    unfold time.EpochDeadline.impl.after; rw [hr]; simp only [bind_ok]; cases r <;> rfl
  · obtain ⟨r, hr, hv⟩ := epoch_ms_saturating_add_spec start delay
    exact ⟨r, by simp [time.EpochDeadline.impl.after_saturating, hr], hv⟩
  · obtain ⟨r, hr, hv⟩ := (epoch_ms_ops_spec start start delay ttl).2.2.1
    refine ⟨r, ?_, hv⟩
    unfold time.EpochDeadline.impl.after_ttl; rw [hr]; simp only [bind_ok]; cases r <;> rfl
  · exact ⟨now >= dl, rfl, by simp [ge_iff_le, UScalar.le_equiv]⟩
  · exact ⟨core.num.U64.saturating_add dl 1#u64, by simp [time.EpochDeadline.impl.wake_at_expiry, lift], val_sat_add dl 1#u64⟩
  · refine ⟨core.num.U64.saturating_sub (core.num.U64.saturating_add dl 1#u64) now,
      by simp [time.EpochDeadline.impl.remaining_until_wake, lift], ?_⟩
    rw [val_sat_sub, val_sat_add]; rfl
  · unfold time.EpochDeadline.impl.earliest optMinU64
    cases o1 <;> cases o2 <;> simp; split_ifs <;> rfl

theorem expiry_status_accessors_spec (s : time.ExpiryStatus) :
    time.ExpiryStatus.impl.is_live s = ok (match s with | .Live _ _ => true | _ => false) ∧
    time.ExpiryStatus.impl.is_unbounded s = ok (match s with | .Unbounded => true | _ => false) ∧
    time.ExpiryStatus.impl.deadline s = ok (match s with | .Live dl _ => some dl | _ => none) ∧
    time.ExpiryStatus.impl.remaining s = ok (match s with | .Live _ rem => some rem | _ => none) ∧
    (∃ w, time.ExpiryStatus.impl.wake_at s = ok w ∧
      w.map UScalar.val = match s with | .Live dl _ => some (min U64.max (dl.val + 1)) | _ => none) := by
  cases s with
  | Unbounded => exact ⟨rfl, rfl, rfl, rfl, ⟨none, rfl, rfl⟩⟩
  | Expired => exact ⟨rfl, rfl, rfl, rfl, ⟨none, rfl, rfl⟩⟩
  | Live dl rem =>
    refine ⟨rfl, rfl, rfl, rfl, ⟨some (core.num.U64.saturating_add dl 1#u64),
      by simp [time.ExpiryStatus.impl.wake_at, time.EpochDeadline.impl.wake_at_expiry, lift], ?_⟩⟩
    simp [val_sat_add]

/-! ## Additional `time` bridges on `UUID`, `UuidIssuer`, `UAttributesRef`, and `UAttributes` -/

theorem uuid_created_at_spec (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.created_at u = ok r ∧
      ((UpCoreUuid.absUuid u).isV7 = false → r = none) ∧
      ((UpCoreUuid.absUuid u).isV7 = true →
        ∃ em, r = some em ∧ em.val = (UpCoreUuid.absUuid u).timestamp) := by
  unfold uuid.UUID.impl.created_at
  obtain ⟨b, hb, hbeq⟩ := ok_of_spec (UpCoreUuid.is_uprotocol_spec u)
  rw [hb, bind_ok]
  cases hv7 : (UpCoreUuid.absUuid u).isV7 with
  | false =>
    rw [hv7] at hbeq; subst hbeq
    exact ⟨none, rfl, fun _ => rfl, fun h => by cases h⟩
  | true =>
    rw [hv7] at hbeq; subst hbeq
    obtain ⟨ts, hts, htseq⟩ := ok_of_spec (UpCoreUuid.timestamp_ms_spec u)
    refine ⟨some ts, by simp [hts, time.EpochMs.impl.from_millis],
      (fun h => by cases h), fun _ => ⟨ts, rfl, htseq⟩⟩

theorem uuid_remaining_ttl_at_spec (u : uuid.UUID) (ttl : Option time.TtlMs) (now : time.EpochMs) :
    ∃ r, uuid.UUID.impl.remaining_ttl_at u ttl now = ok r ∧
      ∃ es, uuid.UUID.impl.expiry_status_at u ttl now = ok es ∧
        r = match es with | .Live _ rem => some rem | _ => none := by
  unfold uuid.UUID.impl.remaining_ttl_at uuid.UUID.impl.expiry_status_at
  cases ttl with
  | none =>
    exact ⟨none, by simp [time.evaluate_expiry, time.ExpiryStatus.impl.remaining],
      .Unbounded, by simp [time.evaluate_expiry], rfl⟩
  | some t =>
    obtain ⟨es, hes, -⟩ := evaluate_expiry_spec (some u) t now
    refine ⟨_, ?_, es, by simp [time.TtlMs.impl.as_millis, hes], rfl⟩
    simp [time.TtlMs.impl.as_millis, hes, (expiry_status_accessors_spec es).2.2.2.1]

theorem uuid_issuer_last_issued_at_spec (s : uuid.issuer.UuidIssuer) :
    uuid.issuer.UuidIssuer.impl.last_issued_at s =
      ok (s.last_issued.map (·.unix_time_ms)) := by
  unfold uuid.issuer.UuidIssuer.impl.last_issued_at
  cases s.last_issued <;> simp [time.EpochMs.impl.from_millis]

theorem header_ttl_ms_spec (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.impl.ttl_ms v = ok r ∧
      (r = none ↔ v.ttl.val = 0) ∧ (∀ t, r = some t → t = v.ttl ∧ 0 < t.val) :=
  ttl_ms_new_spec v.ttl

theorem header_remaining_ttl_at_spec (v : attributes.header.UAttributesRef) (now : time.EpochMs) :
    ∃ r, attributes.header.UAttributesRef.impl.remaining_ttl_at v now = ok r ∧
      ∃ es, attributes.header.UAttributesRef.impl.expiry_status_at v now = ok es ∧
        r = match es with | .Live _ rem => some rem | _ => none := by
  unfold attributes.header.UAttributesRef.impl.remaining_ttl_at
    attributes.header.UAttributesRef.impl.expiry_status_at
  obtain ⟨es, hes, -⟩ := evaluate_expiry_spec v.id v.ttl now
  rw [hes, bind_ok]
  exact ⟨_, (expiry_status_accessors_spec es).2.2.2.1, es, rfl, rfl⟩

theorem owned_ttl_ms_spec {N M : Usize} (a : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.impl.ttl_ms a = ok r ∧
      (r = none ↔ a.ttl.val = 0) ∧ (∀ t, r = some t → t = a.ttl ∧ 0 < t.val) :=
  ttl_ms_new_spec a.ttl

theorem owned_remaining_ttl_at_spec {N M : Usize} (a : attributes.owned.UAttributes N M)
    (now : time.EpochMs) :
    ∃ r, attributes.owned.UAttributes.impl.remaining_ttl_at a now = ok r ∧
      ∃ es, attributes.owned.UAttributes.impl.expiry_status_at a now = ok es ∧
        r = match es with | .Live _ rem => some rem | _ => none := by
  unfold attributes.owned.UAttributes.impl.remaining_ttl_at
    attributes.owned.UAttributes.impl.expiry_status_at
  obtain ⟨es, hes, -⟩ := evaluate_expiry_spec a.id a.ttl now
  rw [hes, bind_ok]
  exact ⟨_, (expiry_status_accessors_spec es).2.2.2.1, es, rfl, rfl⟩

/-! ## `Clone` implementations for `up_core::time` types -/

theorem epoch_ms_clone_spec (t : time.EpochMs) :
    time.EpochMs.Insts.CoreCloneClone.clone t = ok t := rfl

theorem mono_ms_clone_spec (t : time.MonoMs) :
    time.MonoMs.Insts.CoreCloneClone.clone t = ok t := rfl

theorem boot_ms_clone_spec (t : time.BootMs) :
    time.BootMs.Insts.CoreCloneClone.clone t = ok t := rfl

theorem duration_ms_clone_spec (d : time.DurationMs) :
    time.DurationMs.Insts.CoreCloneClone.clone d = ok d := rfl

theorem ttl_ms_clone_spec (t : time.TtlMs) :
    time.TtlMs.Insts.CoreCloneClone.clone t = ok t := rfl

theorem mono_deadline_clone_spec (d : time.MonoDeadline) :
    time.MonoDeadline.Insts.CoreCloneClone.clone d = ok d := rfl

theorem epoch_deadline_clone_spec (d : time.EpochDeadline) :
    time.EpochDeadline.Insts.CoreCloneClone.clone d = ok d := rfl

theorem entropy62_clone_spec (e : time.Entropy62) :
    time.Entropy62.Insts.CoreCloneClone.clone e = ok e := rfl

theorem expiry_status_clone_spec (s : time.ExpiryStatus) :
    time.ExpiryStatus.Insts.CoreCloneClone.clone s = ok s := rfl

/-! ## Concrete non-vacuity witnesses for `up_core::time` -/

namespace Witness

def sampleV7 : uuid.UUID :=
  { bytes := Array.make 16#usize [1#u8, 137#u8, 199#u8, 166#u8, 138#u8, 60#u8, 113#u8, 35#u8,
      180#u8, 86#u8, 120#u8, 154#u8, 188#u8, 222#u8, 240#u8, 18#u8] }

def sampleEntropyBytes : Array U8 8#usize :=
  Array.make 8#usize [0xFF#u8, 0x01#u8, 0x02#u8, 0x03#u8, 0x04#u8, 0x05#u8, 0x06#u8, 0x07#u8]

def sampleOwned : attributes.owned.UAttributes 4#usize 4#usize :=
  ⟨none, some sampleV7, none, none, 0#i32, 1000#u32, none,
    UpCoreAttributes.emptyTokenSlot 4#usize, none, none, none, none⟩

def sampleRef : attributes.header.UAttributesRef := UpCoreAttributes.ownedView sampleOwned

theorem time_unix_ms_limit_spec_w : type_of% time_unix_ms_limit_spec := time_unix_ms_limit_spec
theorem time_entropy62_limit_spec_w : type_of% time_entropy62_limit_spec := time_entropy62_limit_spec
theorem time_entropy62_mask_spec_w : type_of% time_entropy62_mask_spec := time_entropy62_mask_spec
theorem epoch_ms_fits_uuid_v7_spec_w : type_of% (epoch_ms_fits_uuid_v7_spec 1000#u64) :=
  epoch_ms_fits_uuid_v7_spec 1000#u64
theorem epoch_ms_saturating_add_spec_w : type_of% (epoch_ms_saturating_add_spec 1000#u64 50#u64) :=
  epoch_ms_saturating_add_spec 1000#u64 50#u64
theorem mono_ms_saturating_add_spec_w : type_of% (mono_ms_saturating_add_spec 1000#u64 50#u64) :=
  mono_ms_saturating_add_spec 1000#u64 50#u64
theorem boot_ms_saturating_add_spec_w : type_of% (boot_ms_saturating_add_spec 1000#u64 50#u64) :=
  boot_ms_saturating_add_spec 1000#u64 50#u64
theorem ttl_ms_new_spec_w : type_of% (ttl_ms_new_spec 1000#u32) := ttl_ms_new_spec 1000#u32
theorem mono_deadline_is_expired_spec_w : type_of% (mono_deadline_is_expired_spec 2000#u64 2500#u64) :=
  mono_deadline_is_expired_spec 2000#u64 2500#u64
theorem mono_deadline_is_reached_spec_w : type_of% (mono_deadline_is_reached_spec 2000#u64 2000#u64) :=
  mono_deadline_is_reached_spec 2000#u64 2000#u64
theorem mono_deadline_remaining_spec_w : type_of% (mono_deadline_remaining_spec 2000#u64 1500#u64) :=
  mono_deadline_remaining_spec 2000#u64 1500#u64
theorem epoch_deadline_is_expired_spec_w : type_of% (epoch_deadline_is_expired_spec 2000#u64 2500#u64) :=
  epoch_deadline_is_expired_spec 2000#u64 2500#u64
theorem epoch_deadline_remaining_spec_w : type_of% (epoch_deadline_remaining_spec 2000#u64 1500#u64) :=
  epoch_deadline_remaining_spec 2000#u64 1500#u64
theorem entropy62_try_new_spec_w : type_of% (entropy62_try_new_spec 42#u64) :=
  entropy62_try_new_spec 42#u64
theorem entropy62_from_u64_masked_spec_w : type_of% (entropy62_from_u64_masked_spec 42#u64) :=
  entropy62_from_u64_masked_spec 42#u64
theorem entropy62_from_be_bytes_spec_w : type_of% (entropy62_from_be_bytes_spec sampleEntropyBytes) :=
  entropy62_from_be_bytes_spec sampleEntropyBytes
theorem evaluate_expiry_unbounded_w : type_of% (evaluate_expiry_spec (some sampleV7) 0#u32 1000#u64) :=
  evaluate_expiry_spec (some sampleV7) 0#u32 1000#u64
theorem evaluate_expiry_live_w :
    type_of% (evaluate_expiry_spec (some sampleV7) 1000#u32 0x0189c7a68a3c#u64) :=
  evaluate_expiry_spec (some sampleV7) 1000#u32 0x0189c7a68a3c#u64
theorem evaluate_expiry_missing_id_w : type_of% (evaluate_expiry_spec none 1000#u32 1000#u64) :=
  evaluate_expiry_spec none 1000#u32 1000#u64
theorem uuid_is_expired_at_refines_w :
    type_of% (uuid_is_expired_at_refines sampleV7 (some 1000#u32) 0x0189c7a68a3c#u64) :=
  uuid_is_expired_at_refines sampleV7 (some 1000#u32) 0x0189c7a68a3c#u64
theorem attributes_ref_is_expired_at_refines_w :
    type_of% (attributes_ref_is_expired_at_refines sampleRef 0x0189c7a68a3c#u64) :=
  attributes_ref_is_expired_at_refines sampleRef 0x0189c7a68a3c#u64
theorem attributes_owned_is_expired_at_refines_w :
    type_of% (attributes_owned_is_expired_at_refines sampleOwned 0x0189c7a68a3c#u64) :=
  attributes_owned_is_expired_at_refines sampleOwned 0x0189c7a68a3c#u64
theorem time_constants_spec_w : type_of% time_constants_spec := time_constants_spec
theorem epoch_ms_max_uuid_v7_spec_w : type_of% epoch_ms_max_uuid_v7_spec := epoch_ms_max_uuid_v7_spec
theorem entropy62_max_spec_w : type_of% entropy62_max_spec := entropy62_max_spec
theorem epoch_ms_ops_spec_w : type_of% (epoch_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32) :=
  epoch_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32
theorem mono_ms_ops_spec_w : type_of% (mono_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32) :=
  mono_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32
theorem boot_ms_ops_spec_w : type_of% (boot_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32) :=
  boot_ms_ops_spec 1000#u64 500#u64 250#u64 1000#u32
theorem duration_ms_ops_spec_w :
    type_of% (duration_ms_ops_spec 1000#u64 500#u64 2#u32 1000#u32 (some 100#u64) (some 200#u64)) :=
  duration_ms_ops_spec 1000#u64 500#u64 2#u32 1000#u32 (some 100#u64) (some 200#u64)
theorem ttl_ms_ops_spec_w : type_of% (ttl_ms_ops_spec 5#u32 1000#u32) :=
  ttl_ms_ops_spec 5#u32 1000#u32
theorem mono_deadline_ops_spec_w :
    type_of% (mono_deadline_ops_spec 1000#u64 2000#u64 1500#u64 500#u64 (some 2000#u64) none) :=
  mono_deadline_ops_spec 1000#u64 2000#u64 1500#u64 500#u64 (some 2000#u64) none
theorem epoch_deadline_ops_spec_w :
    type_of% (epoch_deadline_ops_spec 1000#u64 2000#u64 1500#u64 500#u64 1000#u32 (some 2000#u64) none) :=
  epoch_deadline_ops_spec 1000#u64 2000#u64 1500#u64 500#u64 1000#u32 (some 2000#u64) none
theorem expiry_status_accessors_spec_w :
    type_of% (expiry_status_accessors_spec (.Live 2000#u64 500#u64)) :=
  expiry_status_accessors_spec (.Live 2000#u64 500#u64)
theorem uuid_created_at_spec_w : type_of% (uuid_created_at_spec sampleV7) :=
  uuid_created_at_spec sampleV7
theorem uuid_remaining_ttl_at_spec_w :
    type_of% (uuid_remaining_ttl_at_spec sampleV7 (some 1000#u32) 0x0189c7a68a3c#u64) :=
  uuid_remaining_ttl_at_spec sampleV7 (some 1000#u32) 0x0189c7a68a3c#u64
theorem uuid_issuer_last_issued_at_spec_w :
    type_of% (uuid_issuer_last_issued_at_spec ⟨none, 0#u64⟩) :=
  uuid_issuer_last_issued_at_spec ⟨none, 0#u64⟩
theorem header_ttl_ms_spec_w : type_of% (header_ttl_ms_spec sampleRef) :=
  header_ttl_ms_spec sampleRef
theorem header_remaining_ttl_at_spec_w :
    type_of% (header_remaining_ttl_at_spec sampleRef 0x0189c7a68a3c#u64) :=
  header_remaining_ttl_at_spec sampleRef 0x0189c7a68a3c#u64
theorem owned_ttl_ms_spec_w : type_of% (owned_ttl_ms_spec sampleOwned) :=
  owned_ttl_ms_spec sampleOwned
theorem owned_remaining_ttl_at_spec_w :
    type_of% (owned_remaining_ttl_at_spec sampleOwned 0x0189c7a68a3c#u64) :=
  owned_remaining_ttl_at_spec sampleOwned 0x0189c7a68a3c#u64
theorem epoch_ms_clone_spec_w : type_of% (epoch_ms_clone_spec 1000#u64) :=
  epoch_ms_clone_spec 1000#u64
theorem mono_ms_clone_spec_w : type_of% (mono_ms_clone_spec 1000#u64) :=
  mono_ms_clone_spec 1000#u64
theorem boot_ms_clone_spec_w : type_of% (boot_ms_clone_spec 1000#u64) :=
  boot_ms_clone_spec 1000#u64
theorem duration_ms_clone_spec_w : type_of% (duration_ms_clone_spec 500#u64) :=
  duration_ms_clone_spec 500#u64
theorem ttl_ms_clone_spec_w : type_of% (ttl_ms_clone_spec 1000#u32) :=
  ttl_ms_clone_spec 1000#u32
theorem mono_deadline_clone_spec_w : type_of% (mono_deadline_clone_spec 2000#u64) :=
  mono_deadline_clone_spec 2000#u64
theorem epoch_deadline_clone_spec_w : type_of% (epoch_deadline_clone_spec 2000#u64) :=
  epoch_deadline_clone_spec 2000#u64
theorem entropy62_clone_spec_w : type_of% (entropy62_clone_spec 42#u64) :=
  entropy62_clone_spec 42#u64
theorem expiry_status_clone_spec_w : type_of% (expiry_status_clone_spec (.Live 2000#u64 500#u64)) :=
  expiry_status_clone_spec (.Live 2000#u64 500#u64)

end Witness

end UpCoreTime
