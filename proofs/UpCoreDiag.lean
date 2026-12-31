-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreStatusHex.Anchors
import UpCoreStatusHex.ValuePack
import UpCoreTransport.Loopback
import UpCoreTransport.Loan
import UPProtocol.Spec.Basics.Status

/-!
# Packed diagnostics (`FaultCode`, `FaultCounters`, `FaultRing`, `FaultTelemetry`),
# `LoopbackSnapshot`, and loan/commit fault projections
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreTransport

namespace UpCoreDiag

theorem diag_constants_spec :
    diag.U32_MAX.val = U32.max ∧
    diag.RING_CAP_LIMIT.val = 65535 ∧
    diag.DOMAIN_STATUS.val = 0 ∧
    diag.DOMAIN_HEX.val = 1 ∧
    diag.DOMAIN_UUID.val = 2 ∧
    diag.DOMAIN_URI.val = 3 ∧
    diag.DOMAIN_ENDPOINT.val = 4 ∧
    diag.DOMAIN_TRACE_PARENT.val = 5 ∧
    diag.DOMAIN_ATTRIBUTES.val = 6 ∧
    diag.DOMAIN_VALIDATION.val = 7 ∧
    diag.DOMAIN_TRANSPORT.val = 8 ∧
    diag.DOMAIN_BINDING.val = 9 ∧
    diag.DOMAIN_WIRE_E2E.val = 16 ∧
    diag.DOMAIN_WIRE_NATIVE.val = 17 ∧
    diag.DOMAIN_WIRE_PROTOBUF.val = 18 ∧
    diag.DOMAIN_WIRE_XCDR2.val = 19 ∧
    diag.DOMAIN_STREAMER.val = 32 ∧
    diag.DOMAIN_SUBSCRIPTION.val = 33 ∧
    diag.DOMAIN_SOMEIP.val = 48 ∧
    diag.DOMAIN_SOMEIP_MAX.val = 53 ∧
    diag.DOMAIN_OEM_MIN.val = 240 ∧
    diag.DOMAIN_OEM_MAX.val = 255 ∧
    diag.DETAIL_SEND_REFUSAL.val = 128 ∧
    diag.DETAIL_TTL_EXPIRED.val = 255 ∧
    diag.SAT_TRANSIENT.val = 1 ∧
    diag.SAT_CAPACITY.val = 2 ∧
    diag.SAT_PROTOCOL_VIOLATION.val = 4 ∧
    diag.SAT_SECURITY.val = 8 ∧
    diag.SAT_UNSUPPORTED.val = 16 ∧
    diag.SAT_INTEGRITY.val = 32 ∧
    diag.SAT_EXPOSURE_UNCERTAIN.val = 64 ∧
    diag.SAT_TTL_EXPIRED.val = 128 ∧
    diag.SAT_E2E_CORRUPT.val = 256 ∧
    diag.SAT_E2E_REPLAY.val = 512 ∧
    diag.FaultCode.impl.NONE = 0#u32 ∧
    diag.FaultCode.impl.NON_CANONICAL_UCODE.val = 255 ∧
    diag.FaultCode.impl.FLAG_RETRYABLE.val = 1 ∧
    diag.FaultCode.impl.FLAG_CAPACITY.val = 2 ∧
    diag.FaultCode.impl.FLAG_PROTOCOL.val = 4 ∧
    diag.FaultCode.impl.FLAG_SECURITY.val = 8 ∧
    diag.FaultCode.impl.FLAG_INTEGRITY.val = 16 ∧
    diag.FaultCode.impl.FLAG_EXPOSURE_UNCERTAIN.val = 32 := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_,
    ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [diag.U32_MAX, diag.RING_CAP_LIMIT, diag.DOMAIN_STATUS, diag.DOMAIN_HEX, diag.DOMAIN_UUID,
      diag.DOMAIN_URI, diag.DOMAIN_ENDPOINT, diag.DOMAIN_TRACE_PARENT, diag.DOMAIN_ATTRIBUTES,
      diag.DOMAIN_VALIDATION, diag.DOMAIN_TRANSPORT, diag.DOMAIN_BINDING, diag.DOMAIN_WIRE_E2E,
      diag.DOMAIN_WIRE_NATIVE, diag.DOMAIN_WIRE_PROTOBUF, diag.DOMAIN_WIRE_XCDR2,
      diag.DOMAIN_STREAMER, diag.DOMAIN_SUBSCRIPTION, diag.DOMAIN_SOMEIP, diag.DOMAIN_SOMEIP_MAX,
      diag.DOMAIN_OEM_MIN, diag.DOMAIN_OEM_MAX, diag.DETAIL_SEND_REFUSAL, diag.DETAIL_TTL_EXPIRED,
      diag.SAT_TRANSIENT, diag.SAT_CAPACITY, diag.SAT_PROTOCOL_VIOLATION, diag.SAT_SECURITY,
      diag.SAT_UNSUPPORTED, diag.SAT_INTEGRITY, diag.SAT_EXPOSURE_UNCERTAIN, diag.SAT_TTL_EXPIRED,
      diag.SAT_E2E_CORRUPT, diag.SAT_E2E_REPLAY, diag.FaultCode.impl.NONE,
      diag.FaultCode.impl.NON_CANONICAL_UCODE, diag.FaultCode.impl.FLAG_RETRYABLE,
      diag.FaultCode.impl.FLAG_CAPACITY, diag.FaultCode.impl.FLAG_PROTOCOL,
      diag.FaultCode.impl.FLAG_SECURITY, diag.FaultCode.impl.FLAG_INTEGRITY,
      diag.FaultCode.impl.FLAG_EXPOSURE_UNCERTAIN, U32.max_eq]

/-- Joint bridge theorem: `FaultCode::from_ucode` maps `UCode.Ok` to `FaultCode::NONE` and maps
every canonical refusal code to a non-empty `FaultCode` whose decoded `u_code` round-trips back to
the pinned `UPProtocol.Basics.UCode` (`refusal? (absUCode c)`). -/
theorem fault_code_from_ucode_refines (c : status.UCode) :
    ∃ fc, diag.FaultCode.impl.from_ucode c = ok fc ∧
      (fc = 0#u32 ↔ (refusal? (absUCode c)).isNone) ∧
      (∀ rc, refusal? (absUCode c) = some rc →
        diag.FaultCode.impl.u_code fc = ok (some c) ∧
        (∃ raw : U8, diag.FaultCode.impl.ucode_raw fc = ok raw ∧
          Int32.ofNat raw.val = ofUCode rc.val)) := by
  have hucr : ∀ x : diag.FaultCode,
      diag.FaultCode.impl.ucode_raw x ⦃ raw => raw.val = (x.val / 256) % 256 ⦄ := by
    intro x
    unfold diag.FaultCode.impl.ucode_raw
    step*
  cases hc : c with
  | Ok =>
    refine ⟨0#u32, by simp [diag.FaultCode.impl.from_ucode, status.UCode.impl.fault_class,
      diag.FaultCode.impl.NONE], by simp [absUCode, refusal?], fun rc h => by simp [absUCode, refusal?] at h⟩
  | _ =>
    simp only [diag.FaultCode.impl.from_ucode, status.UCode.impl.fault_class,
      status.UCode.impl.to_i32, status.FaultClass.impl.flags,
      diag.DOMAIN_STATUS, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
      diag.FaultCode.impl.FLAG_PROTOCOL, diag.FaultCode.impl.FLAG_SECURITY,
      diag.FaultCode.impl.FLAG_INTEGRITY, lift, bind_ok]
    obtain ⟨fc, hfc, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
    obtain ⟨raw, hraw, hrawv⟩ := ok_of_spec (hucr fc)
    refine ⟨fc, hfc, ?_, ?_⟩
    · simp only [absUCode, refusal?]
      refine ⟨fun h0 => by rw [h0] at hval; revert hval; decide, fun h => by simp at h⟩
    · intro rc hrc
      have hrc_val : rc.val = absUCode c := by
        rw [hc]
        simp only [absUCode, refusal?] at hrc
        cases hrc; rfl
      have hraw_eq : raw.val = (absUCode c).toNat := by
        rw [hc, hrawv, hval]; simp only [absUCode]; decide
      refine ⟨?_, ⟨raw, hraw, ?_⟩⟩
      · unfold diag.FaultCode.impl.u_code
        rw [hraw]; simp only [lift, bind_ok]
        have hnz : raw ≠ 0#u8 := fun hz => by rw [hz, hc] at hraw_eq; revert hraw_eq; decide
        have hi32 : (UScalar.hcast .I32 raw).val = ((absUCode c).toNat : Int) := by
          rw [UScalar.hcast_val_eq, hraw_eq, hc]; decide
        obtain ⟨o, ho, ho_eq⟩ := ok_of_spec (from_i32_spec (UScalar.hcast .I32 raw))
        simp only [hnz, ↓reduceIte, ho]
        have hc_eq : o.map absUCode = some (absUCode c) := by
          rw [ho_eq]; simp [absI32, hi32, UStatus.ucode?, absUCode, hc]; decide
        cases o with
        | none => cases hc_eq
        | some c' =>
          cases c' <;> simp [absUCode, hc] at hc_eq
          rfl
      · rw [hraw_eq, hrc_val, hc]; simp [ofUCode]

theorem fault_code_pack_and_accessors_spec (d det uc fl : U8) (fc : diag.FaultCode)
    (r : status.RefusalCode) (nz : status.NonZeroStatusCode)
    (sc : status.UStatusCode) :
    (∃ p, diag.FaultCode.impl.pack d det uc fl = ok p) ∧
    diag.FaultCode.impl.from_u32 fc = ok fc ∧
    diag.FaultCode.impl.to_u32 fc = ok fc ∧
    diag.FaultCode.impl.is_empty fc = ok (decide (fc = 0#u32)) ∧
    (∃ v, diag.FaultCode.impl.domain fc = ok v) ∧
    (∃ v, diag.FaultCode.impl.detail fc = ok v) ∧
    (∃ v, diag.FaultCode.impl.ucode_raw fc = ok v) ∧
    (∃ v, diag.FaultCode.impl.flags fc = ok v) ∧
    (∃ o, diag.FaultCode.impl.u_code fc = ok o) ∧
    (∃ b, diag.FaultCode.impl.is_integrity_fault fc = ok b) ∧
    (∃ b, diag.FaultCode.impl.is_security fc = ok b) ∧
    (∃ b, diag.FaultCode.impl.is_protocol_violation fc = ok b) ∧
    (∃ b, diag.FaultCode.impl.is_capacity fc = ok b) ∧
    (∃ b, diag.FaultCode.impl.is_retryable fc = ok b) ∧
    (∃ b, diag.FaultCode.impl.is_exposure_uncertain fc = ok b) ∧
    (∃ o, diag.FaultCode.impl.fault_class fc = ok o) ∧
    (∃ f, diag.FaultCode.impl.from_refusal r = ok f) ∧
    (∃ f, diag.FaultCode.impl.for_domain_refusal d det r = ok f) ∧
    (∃ f, diag.FaultCode.impl.for_domain_nonzero d det nz = ok f) ∧
    (∃ f, diag.FaultCode.impl.from_nonzero nz = ok f) ∧
    (∃ f, diag.FaultCode.impl.from_status_code sc = ok f) ∧
    (∃ f, diag.FaultCode.impl.ttl_expired = ok f ∧ f ≠ 0#u32) := by
  have hpack : ∀ a b c e : U8, ∃ p, diag.FaultCode.impl.pack a b c e = ok p := by
    intro a b c e
    have hwp : diag.FaultCode.impl.pack a b c e ⦃ _ => True ⦄ := by
      unfold diag.FaultCode.impl.pack; step*
    exact (ok_of_spec hwp).elim fun p hp => ⟨p, hp.1⟩
  have hdom : ∃ v, diag.FaultCode.impl.domain fc = ok v := by
    have hwp : diag.FaultCode.impl.domain fc ⦃ _ => True ⦄ := by
      unfold diag.FaultCode.impl.domain; step*
    exact (ok_of_spec hwp).elim fun v hv => ⟨v, hv.1⟩
  have hdet : ∃ v, diag.FaultCode.impl.detail fc = ok v := by
    have hwp : diag.FaultCode.impl.detail fc ⦃ _ => True ⦄ := by
      unfold diag.FaultCode.impl.detail; step*
    exact (ok_of_spec hwp).elim fun v hv => ⟨v, hv.1⟩
  have hucr : ∃ v, diag.FaultCode.impl.ucode_raw fc = ok v := by
    have hwp : diag.FaultCode.impl.ucode_raw fc ⦃ _ => True ⦄ := by
      unfold diag.FaultCode.impl.ucode_raw; step*
    exact (ok_of_spec hwp).elim fun v hv => ⟨v, hv.1⟩
  have huc : ∃ o, diag.FaultCode.impl.u_code fc = ok o := by
    unfold diag.FaultCode.impl.u_code
    obtain ⟨raw, hraw⟩ := hucr
    rw [hraw]; simp only [bind_ok]
    split_ifs
    · exact ⟨none, rfl⟩
    · simp only [lift, bind_ok]
      obtain ⟨o, ho, _⟩ := ok_of_spec (from_i32_spec (UScalar.hcast .I32 raw))
      exact ⟨o, ho⟩
  have hfdnz : ∀ (dom dt : U8) (n : status.NonZeroStatusCode),
      ∃ f, diag.FaultCode.impl.for_domain_nonzero dom dt n = ok f := by
    intro dom dt n
    unfold diag.FaultCode.impl.for_domain_nonzero status.NonZeroStatusCode.impl.canonical_code
    obtain ⟨o, ho, _⟩ := ok_of_spec (from_i32_spec n.raw)
    rw [ho]; simp only [bind_ok]
    cases o with
    | none => exact hpack dom dt diag.FaultCode.impl.NON_CANONICAL_UCODE diag.FaultCode.impl.FLAG_INTEGRITY
    | some code =>
      obtain ⟨i, hi, _⟩ := ok_of_spec (to_i32_spec code)
      obtain ⟨cl, hcl⟩ := (UpCoreStatusHex.ValuePack.nonzero_status_code_constants_and_methods_spec
        n code sc).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
      obtain ⟨fl', hfl'⟩ := (UpCoreStatusHex.ValuePack.fault_class_spec cl).2.1
      dsimp only
      rw [hi, hcl]; simp only [lift, bind_ok]
      rw [hfl']; simp only [bind_ok]
      exact hpack dom dt (IScalar.hcast .U8 i) fl'
  refine ⟨hpack d det uc fl, rfl, rfl, rfl, hdom, hdet, hucr,
    by simp only [diag.FaultCode.impl.flags, lift, bind_ok]; exact ⟨_, rfl⟩, huc,
    by simp only [diag.FaultCode.impl.is_integrity_fault, lift, bind_ok]; exact ⟨_, rfl⟩,
    by simp only [diag.FaultCode.impl.is_security, lift, bind_ok]; exact ⟨_, rfl⟩,
    by simp only [diag.FaultCode.impl.is_protocol_violation, lift, bind_ok]; exact ⟨_, rfl⟩,
    by simp only [diag.FaultCode.impl.is_capacity, lift, bind_ok]; exact ⟨_, rfl⟩,
    by simp only [diag.FaultCode.impl.is_retryable, lift, bind_ok]; exact ⟨_, rfl⟩,
    by simp only [diag.FaultCode.impl.is_exposure_uncertain, lift, bind_ok]; exact ⟨_, rfl⟩,
    ?_, ?_, ?_, hfdnz d det nz, hfdnz diag.DOMAIN_STATUS 0#u8 nz, ?_, ?_⟩
  · unfold diag.FaultCode.impl.fault_class diag.FaultCode.impl.is_empty
      diag.FaultCode.impl.is_integrity_fault diag.FaultCode.impl.is_capacity
      diag.FaultCode.impl.is_retryable diag.FaultCode.impl.is_protocol_violation
      diag.FaultCode.impl.is_security
    simp only [lift, bind_ok]
    split_ifs <;> exact ⟨_, rfl⟩
  · obtain ⟨f, hf, _⟩ := fault_code_from_ucode_refines r.refused_code
    exact ⟨f, by simpa [diag.FaultCode.impl.from_refusal, status.RefusalCode.impl.code] using hf⟩
  · unfold diag.FaultCode.impl.for_domain_refusal status.RefusalCode.impl.code
    obtain ⟨i, hi, _⟩ := ok_of_spec (to_i32_spec r.refused_code)
    obtain ⟨cl, hcl⟩ := (UpCoreStatusHex.ValuePack.refusal_code_constants_and_methods_spec r).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
    obtain ⟨fl', hfl'⟩ := (UpCoreStatusHex.ValuePack.fault_class_spec cl).2.1
    simp only [bind_ok]
    rw [hi, hcl]; simp only [lift, bind_ok]
    rw [hfl']; simp only [bind_ok]
    exact hpack d det (IScalar.hcast .U8 i) fl'
  · unfold diag.FaultCode.impl.from_status_code status.UStatusCode.impl.to_nonzero
      status.NonZeroStatusCode.impl.from_raw
    split_ifs
    · simp only [bind_ok]; exact ⟨_, rfl⟩
    · simp only [bind_ok]; unfold diag.FaultCode.impl.from_nonzero
      exact hfdnz diag.DOMAIN_STATUS 0#u8 { raw := sc.raw }
  · simp only [diag.FaultCode.impl.ttl_expired, diag.FaultCode.impl.for_domain_refusal,
      status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
      status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
      diag.DOMAIN_VALIDATION, diag.DETAIL_TTL_EXPIRED, status.RefusalCode.impl.DEADLINE_EXCEEDED,
      diag.FaultCode.impl.FLAG_RETRYABLE, lift, bind_ok]
    obtain ⟨p, hp, hval⟩ := UpCoreStatusHex.ValuePack.fault_code_pack_val _ _ _ _
    exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩

private theorem wp_ok {α : Type _} (v : α) : ok v ⦃ _ => True ⦄ := by simp [WP.spec_ok]

private theorem wp_ite {α : Type _} (p : Prop) [Decidable p] (t e : Result α)
    (ht : t ⦃ _ => True ⦄) (he : e ⦃ _ => True ⦄) : (if p then t else e) ⦃ _ => True ⦄ := by
  by_cases h : p <;> simp [h, ht, he]

private theorem wp_bind {α β : Type _} (m : Result α) (k : α → Result β)
    (hm : m ⦃ _ => True ⦄) (hk : ∀ z, k z ⦃ _ => True ⦄) : Std.bind m k ⦃ _ => True ⦄ := by
  obtain ⟨z, hz, _⟩ := ok_of_spec hm; rw [hz, bind_ok]; exact hk z

theorem fault_counters_and_helpers_spec (fcl : status.FaultClass) (idx : Usize) (fc : diag.FaultCode)
    (c : diag.FaultCounters) (ts : time.MonoMs) (tag : U32) :
    (∃ b, diag.FaultCounters.impl.class_bucket fcl = ok b ∧ b.val < 6) ∧
    (∃ c', diag.FaultCounters.impl.bump_bucket c idx = ok c' ∧
      (∀ slot, c.counts.val[idx.val]? = some slot →
        (slot = diag.U32_MAX → c'.counts.val[idx.val]? = some slot) ∧
        (slot ≠ diag.U32_MAX → c'.saturated_mask = c.saturated_mask))) ∧
    (∃ b, diag.is_ttl_expired_code fc = ok b) ∧
    (∃ e, diag.FaultCounters.impl.new = ok e ∧ diag.FaultCounters.impl.EMPTY = ok e ∧
      e.saturated_mask = 0#u16 ∧ e.sticky_flags = 0#u16) ∧
    diag.FaultCounters.impl.has_saturated c = ok (c.saturated_mask != 0#u16) ∧
    (∃ c0, diag.FaultCounters.impl.clear c = ok c0 ∧ c0.saturated_mask = 0#u16) ∧
    (∃ c1, diag.FaultCounters.impl.record c fc = ok c1 ∧
      (diag.FaultCounters.Insts.Up_coreDiagFaultObserver).on_fault c ts fc tag = ok c1 ∧
      diag.FaultCounters.Insts.Up_coreDiagFaultObserver.on_fault c ts fc tag = ok c1) := by
  have hcb : ∀ cl : status.FaultClass, ∃ b, diag.FaultCounters.impl.class_bucket cl = ok b ∧ b.val < 6 := by
    have hcast : ∀ x : U8, x.val < 6 → (UScalar.cast .Usize x).val < 6 := fun x hx => by scalar_tac
    intro cl
    cases cl <;> (
      simp only [diag.FaultCounters.impl.class_bucket, status.FaultClass.impl.as_u8, lift, bind_ok]
      exact ⟨_, rfl, hcast _ (by decide)⟩)
  have hbump : ∀ (cnt : diag.FaultCounters) (i : Usize),
      ∃ c', diag.FaultCounters.impl.bump_bucket cnt i = ok c' ∧
        (∀ slot, cnt.counts.val[i.val]? = some slot →
          (slot = diag.U32_MAX → c'.counts.val[i.val]? = some slot) ∧
          (slot ≠ diag.U32_MAX → c'.saturated_mask = cnt.saturated_mask)) := by
    intro cnt i
    unfold diag.FaultCounters.impl.bump_bucket
    simp only [lift, bind_ok, Array.to_slice_mut, uncurry_apply_pair,
      core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
    cases h : (Array.to_slice cnt.counts).val[i.val]? with
    | none =>
      refine ⟨_, rfl, fun slot hs => ?_⟩
      simp only [Array.val_to_slice] at h
      rw [hs] at h; cases h
    | some slot =>
      have hlt : i.val < cnt.counts.val.length := by
        simp only [Array.val_to_slice] at h
        by_contra hge
        rw [List.getElem?_eq_none (Nat.le_of_not_lt hge)] at h
        cases h
      by_cases hmax : slot = diag.U32_MAX
      · simp only [hmax, ↓reduceIte]
        refine ⟨_, rfl, fun s hs => ?_⟩
        simp only [Array.val_to_slice] at h
        rw [hs, Option.some.injEq] at h; subst h
        refine ⟨fun _ => ?_, fun hne => absurd hmax hne⟩
        simp [Array.from_slice, Slice.set_opt_val_eq, set_opt_some, List.getElem?_set_self hlt, hmax]
      · simp only [hmax, ↓reduceIte]
        refine ⟨_, rfl, fun s hs => ?_⟩
        simp only [Array.val_to_slice] at h
        rw [hs, Option.some.injEq] at h; subst h
        exact ⟨fun heq => absurd heq hmax, fun _ => rfl⟩
  have httl : ∃ b, diag.is_ttl_expired_code fc = ok b := by
    obtain ⟨dm, hdm⟩ := (fault_code_pack_and_accessors_spec 0#u8 0#u8 0#u8 0#u8 fc
      status.RefusalCode.impl.INTERNAL
      status.NonZeroStatusCode.impl.INTERNAL { raw := 0#i32 }).2.2.2.2.1
    obtain ⟨dt, hdt⟩ := (fault_code_pack_and_accessors_spec 0#u8 0#u8 0#u8 0#u8 fc
      status.RefusalCode.impl.INTERNAL
      status.NonZeroStatusCode.impl.INTERNAL { raw := 0#i32 }).2.2.2.2.2.1
    unfold diag.is_ttl_expired_code
    rw [hdm]; simp only [bind_ok]
    rw [hdt]; simp only [bind_ok]
    split_ifs <;> exact ⟨_, rfl⟩
  have hrec : ∃ c1, diag.FaultCounters.impl.record c fc = ok c1 := by
    have hwp : diag.FaultCounters.impl.record c fc ⦃ _ => True ⦄ := by
      have hcbwp : ∀ cl, diag.FaultCounters.impl.class_bucket cl ⦃ _ => True ⦄ := fun cl => by
        obtain ⟨b, hb, _⟩ := hcb cl; rw [hb]; simp [WP.spec_ok]
      have hbwp : ∀ cnt i, diag.FaultCounters.impl.bump_bucket cnt i ⦃ _ => True ⦄ := fun cnt i => by
        obtain ⟨c', hc', _⟩ := hbump cnt i; rw [hc']; simp [WP.spec_ok]
      have hdomwp : diag.FaultCode.impl.domain fc ⦃ _ => True ⦄ := by
        unfold diag.FaultCode.impl.domain; step*
      have hdetwp : diag.FaultCode.impl.detail fc ⦃ _ => True ⦄ := by
        unfold diag.FaultCode.impl.detail; step*
      have hflwp : diag.FaultCode.impl.flags fc ⦃ _ => True ⦄ := by
        simp [diag.FaultCode.impl.flags, lift, WP.spec_ok]
      have hfcwp : diag.FaultCode.impl.fault_class fc ⦃ _ => True ⦄ := by
        obtain ⟨o, ho⟩ := (fault_code_pack_and_accessors_spec 0#u8 0#u8 0#u8 0#u8 fc
          status.RefusalCode.impl.INTERNAL
          status.NonZeroStatusCode.impl.INTERNAL { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
        rw [ho]; simp [WP.spec_ok]
      have hexpwp : diag.FaultCode.impl.is_exposure_uncertain fc ⦃ _ => True ⦄ := by
        simp [diag.FaultCode.impl.is_exposure_uncertain, lift, WP.spec_ok]
      have httlwp : diag.is_ttl_expired_code fc ⦃ _ => True ⦄ := by
        obtain ⟨b, hb⟩ := httl; rw [hb]; simp [WP.spec_ok]
      have hempwp : diag.FaultCode.impl.is_empty fc ⦃ _ => True ⦄ := by
        simp [diag.FaultCode.impl.is_empty, WP.spec_ok]
      unfold diag.FaultCounters.impl.record
      step with hempwp
      apply wp_ite; · exact wp_ok _
      step with hflwp; step; step; step with hfcwp as ⟨o⟩
      apply wp_bind
      · cases o with
        | none => exact wp_ok _
        | some cl => step with hcbwp; exact hbwp _ _
      · intro self1
        step with hexpwp
        apply wp_bind
        · apply wp_ite
          · exact hbwp _ _
          · exact wp_ok _
        · intro self2
          step with httlwp
          apply wp_bind
          · apply wp_ite
            · exact hbwp _ _
            · exact wp_ok _
          · intro self3
            step with hdomwp
            apply wp_ite; swap; · exact wp_ok _
            step with hdetwp
            repeat (first | with_reducible apply wp_ok | exact hbwp _ _ | with_reducible apply wp_ite)
    exact (ok_of_spec hwp).elim fun c1 h => ⟨c1, h.1⟩
  obtain ⟨c1, hc1⟩ := hrec
  exact ⟨hcb fcl, hbump c idx, httl,
    ⟨_, rfl, by simp [diag.FaultCounters.impl.EMPTY, diag.FaultCounters.impl.new], rfl, rfl⟩,
    rfl, ⟨_, rfl, rfl⟩, ⟨c1, hc1, hc1, hc1⟩⟩

theorem ring_anchors_and_entries_spec (ts : time.MonoMs) (fc : diag.FaultCode) (tag : U32) :
    (Tuple.Insts.Up_coreDiagRingAnchor.EMPTY = () ∧
      (Tuple.Insts.Up_coreDiagRingAnchor).EMPTY = ok () ∧
      Tuple.Insts.Up_coreDiagRingAnchor.clear_timestamp () = ok () ∧
      (Tuple.Insts.Up_coreDiagRingAnchor).clear_timestamp () = ok () ∧
      Tuple.Insts.Up_coreDiagRingAnchor.record_timestamp () ts = ok () ∧
      (Tuple.Insts.Up_coreDiagRingAnchor).record_timestamp () ts = ok ()) ∧
    (time.MonoMs.Insts.Up_coreDiagRingAnchor.EMPTY = ok 0#u64 ∧
      (time.MonoMs.Insts.Up_coreDiagRingAnchor).EMPTY = ok 0#u64 ∧
      time.MonoMs.Insts.Up_coreDiagRingAnchor.clear_timestamp ts = ok 0#u64 ∧
      (time.MonoMs.Insts.Up_coreDiagRingAnchor).clear_timestamp ts = ok 0#u64 ∧
      time.MonoMs.Insts.Up_coreDiagRingAnchor.record_timestamp ts ts = ok ts ∧
      (time.MonoMs.Insts.Up_coreDiagRingAnchor).record_timestamp ts ts = ok ts) ∧
    (∃ e, diag.FaultEntry.impl.EMPTY = ok e ∧
      diag.FaultEntry.Insts.Up_coreDiagFaultRingEntryTuple.EMPTY = ok e ∧
      (diag.FaultEntry.Insts.Up_coreDiagFaultRingEntryTuple).EMPTY = ok e) ∧
    (diag.FaultEntry.Insts.Up_coreDiagFaultRingEntryTuple.encode ts fc tag =
        ok { timestamp := ts, code := fc, source_tag := tag } ∧
      (diag.FaultEntry.Insts.Up_coreDiagFaultRingEntryTuple).encode ts fc tag =
        ok { timestamp := ts, code := fc, source_tag := tag }) ∧
    (diag.CompactFaultEntry.impl.EMPTY.at_lo_ms = 0#u32 ∧
      diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.EMPTY = diag.CompactFaultEntry.impl.EMPTY ∧
      (diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs).EMPTY = ok diag.CompactFaultEntry.impl.EMPTY) ∧
    (∃ c, diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.encode ts fc tag = ok c ∧
      (diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs).encode ts fc tag = ok c ∧
      c.code = fc) := by
  refine ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl⟩,
    ⟨by simp [time.MonoMs.Insts.Up_coreDiagRingAnchor.EMPTY, time.MonoMs.impl.from_millis],
      by simp [time.MonoMs.Insts.Up_coreDiagRingAnchor.EMPTY, time.MonoMs.impl.from_millis],
      by simp [time.MonoMs.Insts.Up_coreDiagRingAnchor.clear_timestamp, time.MonoMs.impl.from_millis],
      by simp [time.MonoMs.Insts.Up_coreDiagRingAnchor.clear_timestamp, time.MonoMs.impl.from_millis],
      rfl, rfl⟩,
    (by simp only [diag.FaultEntry.impl.EMPTY, diag.FaultEntry.Insts.Up_coreDiagFaultRingEntryTuple.EMPTY,
      time.MonoMs.impl.from_millis, diag.FaultCode.impl.NONE, bind_ok]; exact ⟨_, rfl, rfl, rfl⟩), ⟨rfl, rfl⟩,
    ⟨by simp [diag.CompactFaultEntry.impl.EMPTY],
      by simp [diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.EMPTY],
      by simp [diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.EMPTY]⟩,
    by simp only [diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.encode,
         time.MonoMs.impl.as_millis, lift, bind_ok]; exact ⟨_, rfl, rfl, rfl⟩⟩

private theorem ring_copy_into_loop_unfold {E A : Type _} {N : Usize}
    (inst : diag.FaultRingEntry E A) (a : A) (es : Array E N) (ov : U32) (hd ln : U16)
    (dst : Slice E) (lim idx : Usize) :
    diag.FaultRing.impl.copy_into_loop inst a es ov hd ln dst lim idx =
      (do
        let r ← diag.FaultRing.impl.copy_into_loop.body inst a es ov hd ln lim dst idx
        match r with
        | .cont (dst1, idx1) => diag.FaultRing.impl.copy_into_loop inst a es ov hd ln dst1 lim idx1
        | .done res => ok res) := by
  rw [diag.FaultRing.impl.copy_into_loop, loop.eq_1]
  congr 1; funext r; cases r with
  | cont x => cases x; rfl
  | done v => rfl

private theorem ring_clear_loop_unfold {E A : Type _} {N : Usize}
    (inst : diag.FaultRingEntry E A) (ring : diag.FaultRing E A N) (idx : Usize) :
    diag.FaultRing.impl.clear_loop inst ring idx =
      (do
        let r ← diag.FaultRing.impl.clear_loop.body inst ring idx
        match r with
        | .cont (ring1, idx1) => diag.FaultRing.impl.clear_loop inst ring1 idx1
        | .done res => ok res) := by
  rw [diag.FaultRing.impl.clear_loop, loop.eq_1]
  congr 1; funext r; cases r with
  | cont x => cases x; rfl
  | done v => rfl

private theorem ring_entry_oldest_ok {E A : Type _} {N : Usize}
    (inst : diag.FaultRingEntry E A) (ring : diag.FaultRing E A N) (off : Usize) :
    ∃ o, diag.FaultRing.impl.entry_from_oldest inst ring off = ok o := by
  have hwp : diag.FaultRing.impl.entry_from_oldest inst ring off ⦃ _ => True ⦄ := by
    have hcap : diag.FaultRing.impl.capacity inst ring ⦃ _ => True ⦄ := by
      unfold diag.FaultRing.impl.capacity; split_ifs <;> simp [WP.spec_ok]
    have hget : ∀ (s : Slice E) (idx : Usize),
        core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice E) s idx ⦃ _ => True ⦄ := by
      intro s idx
      simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq, WP.spec_ok]
    unfold diag.FaultRing.impl.entry_from_oldest
    step
    apply wp_ite; · exact wp_ok _
    apply wp_ite; · exact wp_ok _
    step with hcap
    apply wp_bind
    · apply wp_ite <;> exact wp_ok _
    · intro start
      step
      apply wp_bind
      · apply wp_ite <;> exact wp_ok _
      · intro idx
        step
        step with hget as ⟨o⟩
        cases o <;> exact wp_ok _
  exact (ok_of_spec hwp).elim fun o h => ⟨o, h.1⟩

theorem fault_ring_telemetry_and_observers_spec {E A : Type} {N : Usize}
    (inst : diag.FaultRingEntry E A)
    (hEmpty : ∃ e, inst.EMPTY = ok e)
    (hAnchorEmpty : ∃ a, inst.RingAnchorInst.EMPTY = ok a)
    (hAnchorRec : ∀ a t, ∃ a', inst.RingAnchorInst.record_timestamp a t = ok a')
    (hAnchorClr : ∀ a, ∃ a', inst.RingAnchorInst.clear_timestamp a = ok a')
    (hEnc : ∀ t c s, ∃ e, inst.encode t c s = ok e)
    (ring : diag.FaultRing E A N) (cr : diag.FaultRing diag.CompactFaultEntry time.MonoMs N)
    (tel : diag.FaultTelemetry E A N) (ctel : diag.FaultTelemetry diag.CompactFaultEntry time.MonoMs N)
    (ts : time.MonoMs) (fc : diag.FaultCode) (tag : U32) (off : Usize) (dst : Slice E)
    (noop : diag.NoopObserver) :
    (∃ r0, diag.FaultRing.impl.new N inst = ok r0 ∧ diag.FaultRing.impl.EMPTY N inst = ok r0 ∧
      r0.len = 0#u16 ∧ r0.overwritten = 0#u32) ∧
    (∃ cap, diag.FaultRing.impl.capacity inst ring = ok cap ∧ cap.val = min N.val 65535) ∧
    diag.FaultRing.impl.len inst ring = ok (UScalar.cast .Usize ring.len) ∧
    diag.FaultRing.impl.is_empty inst ring = ok (decide (ring.len = 0#u16)) ∧
    diag.FaultRing.impl.overwritten inst ring = ok ring.overwritten ∧
    (∃ r1, diag.FaultRing.impl.record inst ring ts fc tag = ok r1 ∧
      (diag.FaultRing.Insts.Up_coreDiagFaultObserver N inst).on_fault ring ts fc tag = ok r1 ∧
      diag.FaultRing.Insts.Up_coreDiagFaultObserver.on_fault inst ring ts fc tag = ok r1) ∧
    (∃ o, diag.FaultRing.impl.entry_from_oldest inst ring off = ok o) ∧
    (∃ o, diag.FaultRing.impl.entry_from_newest inst ring off = ok o) ∧
    (∃ res, diag.FaultRing.impl.copy_into inst ring dst = ok res ∧
      res.1.val = min (UScalar.cast .Usize ring.len).val dst.val.length) ∧
    (∃ rc, diag.FaultRing.impl.clear inst ring = ok rc ∧ rc.len = 0#u16 ∧ rc.overwritten = 0#u32) ∧
    diag.FaultRingCompactFaultEntryMonoMsN.impl.last_timestamp cr = ok cr.anchor ∧
    (∃ cr1, diag.FaultRingCompactFaultEntryMonoMsN.impl.record_compact cr ts fc = ok cr1) ∧
    (∃ t0, diag.FaultTelemetry.impl.new N inst = ok t0 ∧ diag.FaultTelemetry.impl.EMPTY N inst = ok t0) ∧
    (∃ t1, diag.FaultTelemetry.impl.record inst tel ts fc tag = ok t1 ∧
      (diag.FaultTelemetry.Insts.Up_coreDiagFaultObserver N inst).on_fault tel ts fc tag = ok t1 ∧
      diag.FaultTelemetry.Insts.Up_coreDiagFaultObserver.on_fault inst tel ts fc tag = ok t1) ∧
    (∃ t2, diag.FaultTelemetry.impl.clear inst tel = ok t2) ∧
    (∃ ct1, diag.FaultTelemetryCompactFaultEntryMonoMsN.impl.record_compact ctel ts fc = ok ct1) ∧
    ((diag.NoopObserver.Insts.Up_coreDiagFaultObserver).on_fault noop ts fc tag = ok noop ∧
      diag.NoopObserver.Insts.Up_coreDiagFaultObserver.on_fault noop ts fc tag = ok noop) := by
  obtain ⟨e0, he0⟩ := hEmpty
  obtain ⟨a0, ha0⟩ := hAnchorEmpty
  have hnew : ∃ r0, diag.FaultRing.impl.new N inst = ok r0 ∧ diag.FaultRing.impl.EMPTY N inst = ok r0 ∧
      r0.len = 0#u16 ∧ r0.overwritten = 0#u32 := by
    unfold diag.FaultRing.impl.EMPTY diag.FaultRing.impl.new
    rw [he0]; simp only [bind_ok]
    rw [ha0]; simp only [bind_ok]
    exact ⟨_, rfl, rfl, rfl, rfl⟩
  have hcap : ∃ cap, diag.FaultRing.impl.capacity inst ring = ok cap ∧ cap.val = min N.val 65535 := by
    unfold diag.FaultRing.impl.capacity
    have hlim : diag.RING_CAP_LIMIT.val = 65535 := diag_constants_spec.2.1
    split_ifs with hgt
    · have : 65535 < N.val := by have := (UScalar.lt_equiv diag.RING_CAP_LIMIT N).mp hgt; omega
      exact ⟨diag.RING_CAP_LIMIT, rfl, by omega⟩
    · have : N.val ≤ 65535 := by
        have hnot : ¬ 65535 < N.val := fun h => hgt ((UScalar.lt_equiv diag.RING_CAP_LIMIT N).mpr (by omega))
        omega
      exact ⟨N, rfl, by omega⟩
  have hrecGen : ∀ {E' A' : Type} (i' : diag.FaultRingEntry E' A')
      (_ : ∀ a t, ∃ a', i'.RingAnchorInst.record_timestamp a t = ok a')
      (_ : ∀ t c s, ∃ e, i'.encode t c s = ok e)
      (rg : diag.FaultRing E' A' N) (t : time.MonoMs) (c : diag.FaultCode) (s : U32),
      ∃ r1, diag.FaultRing.impl.record i' rg t c s = ok r1 := by
    intro E' A' i' har henc rg t c s
    unfold diag.FaultRing.impl.record diag.FaultRing.impl.capacity diag.FaultCode.impl.is_empty
    simp only [bind_ok]
    split_ifs
    · exact ⟨rg, rfl⟩
    · exact ⟨rg, rfl⟩
    all_goals
      obtain ⟨a1, ha1⟩ := har rg.anchor t
      obtain ⟨sl, hsl⟩ := henc t c s
      simp only [lift, bind_ok, ha1, Array.to_slice_mut, uncurry_apply_pair,
        core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
      cases (Array.to_slice rg.entries).val[(UScalar.cast .Usize rg.head).val]? <;>
        (simp only [hsl, bind_ok]; split_ifs <;> (simp only [bind_ok]; exact ⟨_, rfl⟩))
  have hrec := hrecGen inst hAnchorRec hEnc ring ts fc tag
  obtain ⟨r1, hr1⟩ := hrec
  have hclr : ∃ rc, diag.FaultRing.impl.clear inst ring = ok rc ∧ rc.len = 0#u16 ∧ rc.overwritten = 0#u32 := by
    have hloop : ∀ k (rg : diag.FaultRing E A N) (idx : Usize),
        idx.val + k = N.val → ∃ rg', diag.FaultRing.impl.clear_loop inst rg idx = ok rg' := by
      intro k
      induction k with
      | zero =>
        intro rg idx hidx
        rw [ring_clear_loop_unfold]; unfold diag.FaultRing.impl.clear_loop.body
        have hge : ¬ idx < N := fun h => by have := (UScalar.lt_equiv idx N).mp h; omega
        exact ⟨rg, by simp [hge]⟩
      | succ k ih =>
        intro rg idx hidx
        rw [ring_clear_loop_unfold]; unfold diag.FaultRing.impl.clear_loop.body
        have hlt : idx < N := (UScalar.lt_equiv idx N).mpr (by omega)
        have hmax : N.val ≤ Usize.max := by scalar_tac
        let idx1 := core.num.Usize.wrapping_add idx 1#usize
        have hidx1 : idx1.val = idx.val + 1 := by
          rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
        simp only [hlt, ↓reduceIte, lift, bind_ok, Array.to_slice_mut, uncurry_apply_pair,
          core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
        cases (Array.to_slice rg.entries).val[idx.val]? with
        | none =>
          obtain ⟨rg', hrg'⟩ := ih { rg with entries := Array.from_slice rg.entries ((Array.to_slice rg.entries).set_opt idx none) } idx1 (by omega)
          exact ⟨rg', by simpa [idx1] using hrg'⟩
        | some _ =>
          simp only [he0, bind_ok]
          obtain ⟨rg', hrg'⟩ := ih { rg with entries := Array.from_slice rg.entries ((Array.to_slice rg.entries).set_opt idx (some e0)) } idx1 (by omega)
          exact ⟨rg', by simpa [idx1] using hrg'⟩
    unfold diag.FaultRing.impl.clear
    obtain ⟨rg1, hrg1⟩ := hloop N.val ring 0#usize (by rw [show (0#usize).val = 0 from rfl]; omega)
    obtain ⟨a1, ha1⟩ := hAnchorClr rg1.anchor
    rw [hrg1]; simp only [bind_ok]
    rw [ha1]; simp only [bind_ok]
    exact ⟨_, rfl, rfl, rfl⟩
  have hcopy : ∃ res, diag.FaultRing.impl.copy_into inst ring dst = ok res ∧
      res.1.val = min (UScalar.cast .Usize ring.len).val dst.val.length := by
    have hloop : ∀ (lim : Usize) (k : Nat) (d : Slice E) (idx : Usize),
        idx.val + k = lim.val →
        ∃ d', diag.FaultRing.impl.copy_into_loop inst ring.anchor ring.entries ring.overwritten
          ring.head ring.len d lim idx = ok d' := by
      intro lim k
      induction k with
      | zero =>
        intro d idx hidx
        rw [ring_copy_into_loop_unfold]; unfold diag.FaultRing.impl.copy_into_loop.body
        have hge : ¬ idx < lim := fun h => by have := (UScalar.lt_equiv idx lim).mp h; omega
        exact ⟨d, by simp [hge]⟩
      | succ k ih =>
        intro d idx hidx
        rw [ring_copy_into_loop_unfold]; unfold diag.FaultRing.impl.copy_into_loop.body
        have hlt : idx < lim := (UScalar.lt_equiv idx lim).mpr (by omega)
        have hmax : lim.val ≤ Usize.max := by scalar_tac
        let idx1 := core.num.Usize.wrapping_add idx 1#usize
        have hidx1 : idx1.val = idx.val + 1 := by
          rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
        obtain ⟨eo, heo⟩ := ring_entry_oldest_ok inst
          { anchor := ring.anchor, entries := ring.entries, overwritten := ring.overwritten,
            head := ring.head, len := ring.len } idx
        simp only [hlt, ↓reduceIte, heo, bind_ok]
        cases eo with
        | none =>
          obtain ⟨d', hd'⟩ := ih d idx1 (by omega)
          exact ⟨d', by simpa [idx1, lift] using hd'⟩
        | some e =>
          simp only [core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq,
            bind_ok, lift]
          cases d.val[idx.val]? with
          | none =>
            obtain ⟨d', hd'⟩ := ih (d.set_opt idx none) idx1 (by omega)
            exact ⟨d', by simpa [idx1] using hd'⟩
          | some _ =>
            obtain ⟨d', hd'⟩ := ih (d.set_opt idx (some e)) idx1 (by omega)
            exact ⟨d', by simpa [idx1] using hd'⟩
    unfold diag.FaultRing.impl.copy_into
    simp only [lift, bind_ok]
    split_ifs with hlt
    · have hltv : (UScalar.cast .Usize ring.len).val < dst.val.length := by
        have := (UScalar.lt_equiv (UScalar.cast .Usize ring.len) (Slice.len dst)).mp hlt
        simpa [Slice.len_val] using this
      obtain ⟨d', hd'⟩ := hloop (UScalar.cast .Usize ring.len) (UScalar.cast .Usize ring.len).val dst 0#usize
        (by rw [show (0#usize).val = 0 from rfl]; omega)
      simp only [bind_ok]; rw [hd']; simp only [bind_ok]; exact ⟨_, rfl, by dsimp only; omega⟩
    · have hgev : dst.val.length ≤ (UScalar.cast .Usize ring.len).val := by
        have hnot : ¬ (UScalar.cast .Usize ring.len).val < dst.val.length := fun h =>
          hlt ((UScalar.lt_equiv (UScalar.cast .Usize ring.len) (Slice.len dst)).mpr (by simpa [Slice.len_val] using h))
        omega
      obtain ⟨d', hd'⟩ := hloop (Slice.len dst) (Slice.len dst).val dst 0#usize
        (by rw [show (0#usize).val = 0 from rfl]; omega)
      simp only [bind_ok]; rw [hd']; simp only [bind_ok]; exact ⟨_, rfl, by dsimp only; rw [Slice.len_val]; simp only [Slice.length]; omega⟩
  have htelRecGen : ∀ {E' A' : Type} (i' : diag.FaultRingEntry E' A')
      (_ : ∀ a t, ∃ a', i'.RingAnchorInst.record_timestamp a t = ok a')
      (_ : ∀ t c s, ∃ e, i'.encode t c s = ok e)
      (tl : diag.FaultTelemetry E' A' N) (t : time.MonoMs) (c : diag.FaultCode) (s : U32),
      ∃ t1, diag.FaultTelemetry.impl.record i' tl t c s = ok t1 := by
    intro E' A' i' har henc tl t c s
    unfold diag.FaultTelemetry.impl.record diag.FaultCode.impl.is_empty
    simp only [bind_ok]
    split_ifs
    · exact ⟨tl, rfl⟩
    · obtain ⟨c1, hc1, _⟩ := (fault_counters_and_helpers_spec .Transient 0#usize c tl.counters
        t s).2.2.2.2.2.2
      obtain ⟨rg1, hrg1⟩ := hrecGen i' har henc tl.ring t c s
      rw [hc1]; simp only [bind_ok]
      rw [hrg1]; simp only [bind_ok]
      exact ⟨_, rfl⟩
  obtain ⟨t1, ht1⟩ := htelRecGen inst hAnchorRec hEnc tel ts fc tag
  refine ⟨hnew, hcap, rfl, rfl, rfl, ⟨r1, hr1, hr1, hr1⟩, ring_entry_oldest_ok inst ring off, ?_,
    hcopy, hclr, rfl, ?_, ?_, ⟨t1, ht1, ht1, ht1⟩, ?_, ?_, ⟨rfl, rfl⟩⟩
  · unfold diag.FaultRing.impl.entry_from_newest
    simp only [lift, bind_ok]
    split_ifs
    · exact ⟨none, rfl⟩
    · exact ring_entry_oldest_ok inst ring _
  · exact hrecGen diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs
      (fun _ t => ⟨t, rfl⟩)
      (fun t c _ => by
        simp only [diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.encode,
          time.MonoMs.impl.as_millis, lift, bind_ok]
        exact ⟨_, rfl⟩)
      cr ts fc 0#u32
  · obtain ⟨r0, hr0, hr0e, _, _⟩ := hnew
    unfold diag.FaultTelemetry.impl.EMPTY diag.FaultTelemetry.impl.new
    rw [hr0e]; simp only [diag.FaultCounters.impl.EMPTY, diag.FaultCounters.impl.new, bind_ok]
    exact ⟨_, rfl, rfl⟩
  · obtain ⟨rc, hrc, _, _⟩ := hclr
    unfold diag.FaultTelemetry.impl.clear
    have hloop : ∀ k (rg : diag.FaultRing E A N) (idx : Usize),
        idx.val + k = N.val → ∃ rg', diag.FaultRing.impl.clear_loop inst rg idx = ok rg' := by
      intro k
      induction k with
      | zero =>
        intro rg idx hidx
        rw [ring_clear_loop_unfold]; unfold diag.FaultRing.impl.clear_loop.body
        have hge : ¬ idx < N := fun h => by have := (UScalar.lt_equiv idx N).mp h; omega
        exact ⟨rg, by simp [hge]⟩
      | succ k ih =>
        intro rg idx hidx
        rw [ring_clear_loop_unfold]; unfold diag.FaultRing.impl.clear_loop.body
        have hlt : idx < N := (UScalar.lt_equiv idx N).mpr (by omega)
        have hmax : N.val ≤ Usize.max := by scalar_tac
        let idx1 := core.num.Usize.wrapping_add idx 1#usize
        have hidx1 : idx1.val = idx.val + 1 := by
          rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
        simp only [hlt, ↓reduceIte, lift, bind_ok, Array.to_slice_mut, uncurry_apply_pair,
          core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
        cases (Array.to_slice rg.entries).val[idx.val]? with
        | none =>
          obtain ⟨rg', hrg'⟩ := ih { rg with entries := Array.from_slice rg.entries ((Array.to_slice rg.entries).set_opt idx none) } idx1 (by omega)
          exact ⟨rg', by simpa [idx1] using hrg'⟩
        | some _ =>
          simp only [he0, bind_ok]
          obtain ⟨rg', hrg'⟩ := ih { rg with entries := Array.from_slice rg.entries ((Array.to_slice rg.entries).set_opt idx (some e0)) } idx1 (by omega)
          exact ⟨rg', by simpa [idx1] using hrg'⟩
    obtain ⟨rg1, hrg1⟩ := hloop N.val tel.ring 0#usize (by rw [show (0#usize).val = 0 from rfl]; omega)
    obtain ⟨a1, ha1⟩ := hAnchorClr rg1.anchor
    simp only [diag.FaultCounters.impl.clear, diag.FaultRing.impl.clear, hrg1, ha1, bind_ok]
    exact ⟨_, rfl⟩
  · exact htelRecGen diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs
      (fun _ t => ⟨t, rfl⟩)
      (fun t c _ => by
        simp only [diag.CompactFaultEntry.Insts.Up_coreDiagFaultRingEntryMonoMs.encode,
          time.MonoMs.impl.as_millis, lift, bind_ok]
        exact ⟨_, rfl⟩)
      ctel ts fc 0#u32

private theorem loopback_snapshot_loop_unfold {S B N M : Usize}
    (lb : loopback.Loopback S B N M) (f r rd l : U16) (idx : Usize) :
    loopback.Loopback.impl.snapshot_loop lb f r rd l idx =
      (do
        let res ← loopback.Loopback.impl.snapshot_loop.body lb f r rd l idx
        match res with
        | .cont (f1, r1, rd1, l1, idx1) => loopback.Loopback.impl.snapshot_loop lb f1 r1 rd1 l1 idx1
        | .done out => ok out) := by
  rw [loopback.Loopback.impl.snapshot_loop, loop.eq_1]
  congr 1; funext x; cases x with
  | cont y => rcases y with ⟨f1, r1, rd1, l1, idx1⟩; rfl
  | done v => rfl

theorem loopback_snapshot_and_transport_faults_spec {S B N M : Usize}
    (lb : loopback.Loopback S B N M) (snap : loopback.LoopbackSnapshot)
    (b24 : Array U8 24#usize) (n16 : U16)
    (wf : loan.WriteFault) (rf : loan.ReceiveFault)
    (nz : status.NonZeroStatusCode) (exp : transport.Exposure)
    (sce : transport.SettledCommitError) :
    (∃ b, loopback.clamp_u8 n16 = ok b ∧ b.val = min n16.val 255) ∧
    loopback.LoopbackSnapshot.impl.EMPTY.slots_total = 0#u16 ∧
    (∃ raw, loopback.LoopbackSnapshot.impl.to_le_bytes snap = ok raw) ∧
    (∃ s2, loopback.LoopbackSnapshot.impl.from_le_bytes b24 = ok s2) ∧
    (∃ c8, loopback.LoopbackSnapshot.impl.compact_8b snap = ok c8) ∧
    (∃ sn, loopback.Loopback.impl.snapshot lb = ok sn) ∧
    (∃ lb1, loopback.Loopback.impl.reset_peaks lb = ok lb1) ∧
    (∃ sc, loan.cursor.WriteFault.impl.to_status_code wf = ok sc) ∧
    (∃ nzw, loan.cursor.WriteFault.impl.nonzero_status wf = ok nzw) ∧
    (∃ fcw, loan.cursor.WriteFault.impl.fault_code wf = ok fcw) ∧
    (∃ sc, loan.cursor.ReceiveFault.impl.to_status_code rf = ok sc) ∧
    (∃ nzr, loan.cursor.ReceiveFault.impl.nonzero_status rf = ok nzr) ∧
    (∃ fcr, loan.cursor.ReceiveFault.impl.fault_code rf = ok fcr) ∧
    transport.SettledCommitError.impl.from_nonzero nz exp = ok { status := nz, exposure := exp } ∧
    (∃ b, transport.SettledCommitError.impl.is_safe_to_retry sce = ok b) ∧
    (∃ fc, transport.SettledCommitError.impl.fault_class sce = ok fc) ∧
    (∃ code, transport.SettledCommitError.impl.fault_code sce = ok code) := by
  have hcl8 : ∀ x : U16, ∃ b, loopback.clamp_u8 x = ok b ∧ b.val = min x.val 255 := by
    intro x
    unfold loopback.clamp_u8
    split_ifs with hgt
    · have : 255 < x.val := (UScalar.lt_equiv 255#u16 x).mp hgt
      exact ⟨255#u8, rfl, by rw [show (255#u8).val = 255 from rfl]; omega⟩
    · have hle : x.val ≤ 255 := by
        have hnot : ¬ 255 < x.val := fun h => hgt ((UScalar.lt_equiv 255#u16 x).mpr h); omega
      exact ⟨UScalar.cast .U8 x, rfl, by rw [UScalar.cast_val_eq]; simp; omega⟩
  have href : ∀ c : status.UStatusCode, ∃ sc, loan.refusal_status c = ok sc := fun c => by
    unfold loan.refusal_status status.UStatusCode.impl.is_ok
    simp only [bind_ok]
    split_ifs
    · simp only [status.UStatusCode.impl.from_code, status.UCode.impl.to_i32, bind_ok]; exact ⟨_, rfl⟩
    · exact ⟨c, rfl⟩
  have hwf_sc : ∃ sc, loan.WriteFault.impl.status wf = ok sc := by
    cases wf with
    | Slot c => exact href c
    | Writer c => exact href c
    | Overclaim _ _ =>
      simp only [loan.WriteFault.impl.status, status.UStatusCode.impl.from_code,
        status.UCode.impl.to_i32, bind_ok]
      exact ⟨_, rfl⟩
  have hrf_sc : ∃ sc, loan.ReceiveFault.impl.status rf = ok sc := by
    unfold loan.ReceiveFault.impl.status
    cases rf with
    | Poll c => simp only [bind_ok]; exact href c
    | Access c => simp only [bind_ok]; exact href c
    | Reader c => simp only [bind_ok]; exact href c
  obtain ⟨wsc, hwsc⟩ := hwf_sc
  obtain ⟨rsc, hrsc⟩ := hrf_sc
  let nzw := refusalNonZero wsc
  let nzr := refusalNonZero rsc
  have hnzw : status.NonZeroStatusCode.impl.from_status_or_internal wsc = ok nzw :=
    nonzero_from_status_or_internal_spec wsc
  have hnzr : status.NonZeroStatusCode.impl.from_status_or_internal rsc = ok nzr :=
    nonzero_from_status_or_internal_spec rsc
  refine ⟨hcl8 n16, by simp [loopback.LoopbackSnapshot.impl.EMPTY], ?_, ?_, ?_, ?_, ?_,
    ⟨wsc, hwsc⟩, ⟨nzw, by simp [loan.cursor.WriteFault.impl.nonzero_status, hwsc, hnzw]⟩, ?_,
    ⟨rsc, hrsc⟩, ⟨nzr, by simp [loan.cursor.ReceiveFault.impl.nonzero_status, hrsc, hnzr]⟩, ?_,
    rfl, ?_, ?_, ?_⟩
  · have hwp : loopback.LoopbackSnapshot.impl.to_le_bytes snap ⦃ _ => True ⦄ := by
      unfold loopback.LoopbackSnapshot.impl.to_le_bytes; repeat' step
    exact (ok_of_spec hwp).elim fun r h => ⟨r, h.1⟩
  · have hwp : loopback.LoopbackSnapshot.impl.from_le_bytes b24 ⦃ _ => True ⦄ := by
      unfold loopback.LoopbackSnapshot.impl.from_le_bytes; repeat' step
    exact (ok_of_spec hwp).elim fun r h => ⟨r, h.1⟩
  · have hwp : loopback.LoopbackSnapshot.impl.compact_8b snap ⦃ _ => True ⦄ := by
      have hcwp : ∀ x, loopback.clamp_u8 x ⦃ _ => True ⦄ := fun x => by
        obtain ⟨b, hb, _⟩ := hcl8 x; rw [hb]; simp [WP.spec_ok]
      unfold loopback.LoopbackSnapshot.impl.compact_8b
      apply wp_bind
      · apply wp_ite <;> exact wp_ok _
      · intro exhausted_clamped
        step; step; step
        step with hcwp; step with hcwp; step with hcwp
        step with hcwp; step with hcwp; step with hcwp
    exact (ok_of_spec hwp).elim fun r h => ⟨r, h.1⟩
  · have hloop : ∀ k (f r rd l : U16) (idx : Usize),
        idx.val + k = S.val →
        ∃ out, loopback.Loopback.impl.snapshot_loop lb f r rd l idx = ok out := by
      intro k
      induction k with
      | zero =>
        intro f r rd l idx hidx
        rw [loopback_snapshot_loop_unfold]; unfold loopback.Loopback.impl.snapshot_loop.body
        have hge : ¬ idx < S := fun h => by have := (UScalar.lt_equiv idx S).mp h; omega
        simp only [hge, ↓reduceIte, bind_ok]; exact ⟨_, rfl⟩
      | succ k ih =>
        intro f r rd l idx hidx
        rw [loopback_snapshot_loop_unfold]; unfold loopback.Loopback.impl.snapshot_loop.body
        have hlt : idx < S := (UScalar.lt_equiv idx S).mpr (by omega)
        have hmax : S.val ≤ Usize.max := by scalar_tac
        let idx1 := core.num.Usize.wrapping_add idx 1#usize
        have hidx1 : idx1.val = idx.val + 1 := by
          rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
        have hst : ∃ o, lease.LeaseTable.impl.state lb.lanes idx = ok o := by
          unfold lease.LeaseTable.impl.state
          simp only [lift, bind_ok, core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
          cases (Array.to_slice lb.lanes.cells).val[idx.val]? <;> exact ⟨_, rfl⟩
        obtain ⟨o, ho⟩ := hst
        simp only [hlt, ↓reduceIte, ho, bind_ok, lift]
        cases o with
        | none =>
          obtain ⟨out, hout⟩ := ih f r rd l idx1 (by omega)
          exact ⟨out, by simpa [idx1] using hout⟩
        | some st =>
          cases st <;>
            (obtain ⟨out, hout⟩ := ih _ _ _ _ idx1 (by omega); exact ⟨out, by simpa [idx1] using hout⟩)
    unfold loopback.Loopback.impl.snapshot
    obtain ⟨⟨lb1, f, r, rd, l⟩, hl⟩ := hloop S.val 0#u16 0#u16 0#u16 0#u16 0#usize
      (by rw [show (0#usize).val = 0 from rfl]; omega)
    obtain ⟨c16, hc16, _⟩ := clamp_u16_spec S
    obtain ⟨orc, horc, _⟩ := open_route_count_spec lb1
    rw [hl]; simp only [bind_ok]
    rw [hc16]; simp only [bind_ok]
    change ∃ sn, (do
      let i1 ← loopback.Loopback.impl.open_route_count lb1
      ok ({ slots_total := c16, slots_free := f, slots_reserved := r, slots_ready := rd,
            slots_loaned := l, peak_in_use := lb1.peak_in_use, open_routes := i1,
            peak_routes := lb1.peak_routes, reserve_exhausted := lb1.reserve_exhausted,
            frames_discarded := lb1.frames_discarded } : loopback.LoopbackSnapshot)) = ok sn
    rw [horc]; simp only [bind_ok]
    exact ⟨_, rfl⟩
  · unfold loopback.Loopback.impl.reset_peaks
    obtain ⟨fr, hfr, _⟩ := free_slots_spec lb.lanes
    obtain ⟨c16, hc16, _⟩ := clamp_u16_spec (core.num.Usize.saturating_sub S fr)
    obtain ⟨orc, horc, _⟩ := open_route_count_spec { lb with peak_in_use := c16 }
    rw [hfr]; simp only [lift, bind_ok]
    rw [hc16]; simp only [bind_ok]
    rw [horc]; simp only [bind_ok]
    exact ⟨_, rfl⟩
  · unfold loan.cursor.WriteFault.impl.fault_code
    have hnz : loan.cursor.WriteFault.impl.nonzero_status wf = ok nzw := by
      simp [loan.cursor.WriteFault.impl.nonzero_status, hwsc, hnzw]
    cases wf <;> (
      simp only [bind_ok]
      rw [hnz]; simp only [bind_ok]
      exact (fault_code_pack_and_accessors_spec diag.DOMAIN_TRANSPORT _ 0#u8 0#u8 0#u32
        status.RefusalCode.impl.INTERNAL nzw { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1)
  · unfold loan.cursor.ReceiveFault.impl.fault_code
    have hnz : loan.cursor.ReceiveFault.impl.nonzero_status rf = ok nzr := by
      simp [loan.cursor.ReceiveFault.impl.nonzero_status, hrsc, hnzr]
    cases rf <;> (
      simp only [bind_ok]
      rw [hnz]; simp only [bind_ok]
      exact (fault_code_pack_and_accessors_spec diag.DOMAIN_TRANSPORT _ 0#u8 0#u8 0#u32
        status.RefusalCode.impl.INTERNAL nzr { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1)
  · unfold transport.SettledCommitError.impl.is_safe_to_retry
    cases sce.exposure with
    | Uncertain => simp only [bind_ok]; exact ⟨false, rfl⟩
    | NotExposed =>
      simp only [bind_ok]
      exact (UpCoreStatusHex.ValuePack.nonzero_status_code_constants_and_methods_spec
        sce.status .Ok { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  · unfold transport.SettledCommitError.impl.fault_class
    cases sce.exposure with
    | Uncertain => exact ⟨.Integrity, rfl⟩
    | NotExposed =>
      exact (UpCoreStatusHex.ValuePack.nonzero_status_code_constants_and_methods_spec
        sce.status .Ok { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
  · have hwp : transport.SettledCommitError.impl.fault_code sce ⦃ _ => True ⦄ := by
      have hpack_wp : ∀ a b c e, diag.FaultCode.impl.pack a b c e ⦃ _ => True ⦄ := fun a b c e => by
        obtain ⟨p, hp⟩ := (fault_code_pack_and_accessors_spec a b c e 0#u32
          status.RefusalCode.impl.INTERNAL sce.status { raw := 0#i32 }).1
        rw [hp]; simp [WP.spec_ok]
      have hcl_wp : status.NonZeroStatusCode.impl.fault_class sce.status ⦃ _ => True ⦄ := by
        obtain ⟨cl, hcl⟩ := (UpCoreStatusHex.ValuePack.nonzero_status_code_constants_and_methods_spec
          sce.status .Ok { raw := 0#i32 }).2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.2.1
        rw [hcl]; simp [WP.spec_ok]
      have hfl_wp : ∀ cl, status.FaultClass.impl.flags cl ⦃ _ => True ⦄ := fun cl => by
        obtain ⟨fl, hfl⟩ := (UpCoreStatusHex.ValuePack.fault_class_spec cl).2.1
        rw [hfl]; simp [WP.spec_ok]
      have hcan_wp : status.NonZeroStatusCode.impl.canonical_code sce.status ⦃ _ => True ⦄ := by
        obtain ⟨o, ho, _⟩ := ok_of_spec (from_i32_spec sce.status.raw)
        rw [show status.NonZeroStatusCode.impl.canonical_code sce.status = ok o from ho]; simp [WP.spec_ok]
      have hi_wp : ∀ c, status.UCode.impl.to_i32 c ⦃ _ => True ⦄ := fun c => by
        obtain ⟨i, hi, _⟩ := ok_of_spec (to_i32_spec c); rw [hi]; simp [WP.spec_ok]
      unfold transport.SettledCommitError.impl.fault_code
      apply wp_bind
      · cases sce.exposure with
        | NotExposed => step with hcl_wp; step with hfl_wp
        | Uncertain => step
      · rintro ⟨det, fl⟩
        step with hcan_wp as ⟨o⟩
        apply wp_bind
        · cases o with
          | none => exact wp_ok _
          | some c => step with hi_wp
        · intro uc; exact hpack_wp _ _ _ _
    exact (ok_of_spec hwp).elim fun code h => ⟨code, h.1⟩

end UpCoreDiag
