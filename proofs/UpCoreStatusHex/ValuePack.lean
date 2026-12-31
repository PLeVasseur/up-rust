-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UpCoreStatusHex.Common
import UpCoreStatusHex.Anchors

/-!
# `FaultClass`, `NonZeroStatusCode`, status constants, and the 12-error `From`/`TryFrom` lattice
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics
open UpCoreStatusHex

namespace UpCoreStatusHex.ValuePack

theorem fault_code_pack_val (d det uc fl : U8) :
    ∃ p : diag.FaultCode, diag.FaultCode.impl.pack d det uc fl = ok p ∧
      p.val = d.val * 2 ^ 24 + det.val * 2 ^ 16 + uc.val * 2 ^ 8 + fl.val := by
  have hd : d.val < 256 := by scalar_tac
  have hdet : det.val < 256 := by scalar_tac
  have huc : uc.val < 256 := by scalar_tac
  have hfl : fl.val < 256 := by scalar_tac
  have hwp : diag.FaultCode.impl.pack d det uc fl ⦃ p =>
      p.val = d.val * 2 ^ 24 + det.val * 2 ^ 16 + uc.val * 2 ^ 8 + fl.val ⦄ := by
    unfold diag.FaultCode.impl.pack
    step*
    have hv1 : i1.val = d.val * 2 ^ 24 := by
      rw [i1_post, i_post, Nat.shiftLeft_eq, u32_size, show (UScalar.cast .U32 d).val = d.val by scalar_tac]
      exact Nat.mod_eq_of_lt (by omega)
    have hv3 : i3.val = det.val * 2 ^ 16 := by
      rw [i3_post, i2_post, Nat.shiftLeft_eq, u32_size, show (UScalar.cast .U32 det).val = det.val by scalar_tac]
      exact Nat.mod_eq_of_lt (by omega)
    have hv6 : i6.val = uc.val * 2 ^ 8 := by
      rw [i6_post, i5_post, Nat.shiftLeft_eq, u32_size, show (UScalar.cast .U32 uc).val = uc.val by scalar_tac]
      exact Nat.mod_eq_of_lt (by omega)
    have hv8 : i8.val = fl.val := by rw [i8_post]; scalar_tac
    have hor1 : i4.val = d.val * 2 ^ 24 + det.val * 2 ^ 16 := by
      rw [i4_post, UScalar.val_or, hv1, hv3]
      rw [show d.val * 2 ^ 24 = d.val <<< 24 by rw [Nat.shiftLeft_eq]]
      rw [← Nat.shiftLeft_add_eq_or_of_lt (by omega), Nat.shiftLeft_eq]
    have hor2 : i7.val = d.val * 2 ^ 24 + det.val * 2 ^ 16 + uc.val * 2 ^ 8 := by
      rw [i7_post, UScalar.val_or, hor1, hv6]
      rw [show d.val * 2 ^ 24 + det.val * 2 ^ 16 = (d.val * 2 ^ 8 + det.val) <<< 16 by rw [Nat.shiftLeft_eq]; ring]
      rw [← Nat.shiftLeft_add_eq_or_of_lt (by omega), Nat.shiftLeft_eq]
    rw [i9_post, UScalar.val_or, hor2, hv8]
    rw [show d.val * 2 ^ 24 + det.val * 2 ^ 16 + uc.val * 2 ^ 8 =
      (d.val * 2 ^ 16 + det.val * 2 ^ 8 + uc.val) <<< 8 by rw [Nat.shiftLeft_eq]; ring]
    rw [← Nat.shiftLeft_add_eq_or_of_lt (by omega), Nat.shiftLeft_eq]
  exact ok_of_spec hwp

theorem fault_class_spec (a : status.FaultClass) :
    (∃ u, status.FaultClass.impl.as_u8 a = ok u ∧ 1 ≤ u.val ∧ u.val ≤ 6) ∧
    (∃ f, status.FaultClass.impl.flags a = ok f) ∧
    (∃ r, status.FaultClass.impl.is_retryable a = ok r ∧ (r = true ↔ a = .Transient ∨ a = .Capacity)) ∧
    (∃ r, status.FaultClass.impl.is_capacity a = ok r ∧ (r = true ↔ a = .Capacity)) ∧
    (∃ r, status.FaultClass.impl.is_protocol_violation a = ok r ∧ (r = true ↔ a = .ProtocolViolation)) ∧
    (∃ r, status.FaultClass.impl.is_security a = ok r ∧ (r = true ↔ a = .Security)) ∧
    (∃ r, status.FaultClass.impl.is_integrity_fault a = ok r ∧ (r = true ↔ a = .Integrity)) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · cases a <;> exact ⟨_, rfl, by decide, by decide⟩
  · cases a <;> exact ⟨_, rfl⟩
  · cases a <;> exact ⟨_, rfl, by simp⟩
  · cases a <;> exact ⟨_, rfl, by simp⟩
  · cases a <;> exact ⟨_, rfl, by simp⟩
  · cases a <;> exact ⟨_, rfl, by simp⟩
  · cases a <;> exact ⟨_, rfl, by simp⟩

theorem ucode_value_pack_spec (c : status.UCode) :
    (∃ o, status.UCode.impl.fault_class c = ok o ∧ (o = none ↔ absUCode c = .ok)) ∧
    (∃ b, status.UCode.impl.is_retryable c = ok b) ∧
    (∃ b, status.UCode.impl.is_capacity c = ok b ∧ b = decide (absUCode c = .resourceExhausted)) ∧
    (∃ b, status.UCode.impl.is_protocol_violation c = ok b) ∧
    (∃ b, status.UCode.impl.is_security c = ok b) ∧
    (∃ b, status.UCode.impl.is_integrity_fault c = ok b) ∧
    (∃ fc, status.UCode.impl.fault_code c = ok fc ∧ (fc = 0#u32 ↔ absUCode c = .ok)) := by
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · cases c <;> exact ⟨_, rfl, by simp [absUCode]⟩
  · cases c <;> (simp only [status.UCode.impl.is_retryable, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_retryable, bind_ok]; exact ⟨_, rfl⟩)
  · cases c <;> (simp only [status.UCode.impl.is_capacity, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_capacity, bind_ok]; exact ⟨_, rfl, rfl⟩)
  · cases c <;> (simp only [status.UCode.impl.is_protocol_violation, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_protocol_violation, bind_ok]; exact ⟨_, rfl⟩)
  · cases c <;> (simp only [status.UCode.impl.is_security, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_security, bind_ok]; exact ⟨_, rfl⟩)
  · cases c <;> (simp only [status.UCode.impl.is_integrity_fault, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_integrity_fault, bind_ok]; exact ⟨_, rfl⟩)
  · cases c with
    | Ok =>
      exact ⟨0#u32, by simp [status.UCode.impl.fault_code, diag.FaultCode.impl.from_ucode,
        status.UCode.impl.fault_class, diag.FaultCode.impl.NONE], by simp [absUCode]⟩
    | _ =>
      simp only [status.UCode.impl.fault_code, diag.FaultCode.impl.from_ucode,
        status.UCode.impl.fault_class, status.UCode.impl.to_i32, status.FaultClass.impl.flags,
        diag.DOMAIN_STATUS, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
        diag.FaultCode.impl.FLAG_PROTOCOL, diag.FaultCode.impl.FLAG_SECURITY,
        diag.FaultCode.impl.FLAG_INTEGRITY, lift, bind_ok]
      obtain ⟨p, hp, hval⟩ := fault_code_pack_val _ _ _ _
      refine ⟨p, hp, ?_⟩
      simp only [absUCode]
      exact ⟨fun h0 => by rw [h0] at hval; revert hval; decide, fun h => by cases h⟩

theorem refusal_code_constants_and_methods_spec (r : status.RefusalCode) :
    status.RefusalCode.impl.CANCELLED.refused_code = .Cancelled ∧
    status.RefusalCode.impl.UNKNOWN.refused_code = .Unknown ∧
    status.RefusalCode.impl.INVALID_ARGUMENT.refused_code = .InvalidArgument ∧
    status.RefusalCode.impl.DEADLINE_EXCEEDED.refused_code = .DeadlineExceeded ∧
    status.RefusalCode.impl.NOT_FOUND.refused_code = .NotFound ∧
    status.RefusalCode.impl.ALREADY_EXISTS.refused_code = .AlreadyExists ∧
    status.RefusalCode.impl.PERMISSION_DENIED.refused_code = .PermissionDenied ∧
    status.RefusalCode.impl.FAILED_PRECONDITION.refused_code = .FailedPrecondition ∧
    status.RefusalCode.impl.ABORTED.refused_code = .Aborted ∧
    status.RefusalCode.impl.OUT_OF_RANGE.refused_code = .OutOfRange ∧
    status.RefusalCode.impl.UNIMPLEMENTED.refused_code = .Unimplemented ∧
    status.RefusalCode.impl.INTERNAL.refused_code = .Internal ∧
    status.RefusalCode.impl.UNAVAILABLE.refused_code = .Unavailable ∧
    status.RefusalCode.impl.DATA_LOSS.refused_code = .DataLoss ∧
    status.RefusalCode.impl.UNAUTHENTICATED.refused_code = .Unauthenticated ∧
    (∃ fc, status.RefusalCode.impl.fault_class r = ok fc) ∧
    (∃ b, status.RefusalCode.impl.is_retryable r = ok b) ∧
    (∃ b, status.RefusalCode.impl.is_capacity r = ok b) ∧
    (∃ b, status.RefusalCode.impl.is_protocol_violation r = ok b) ∧
    (∃ b, status.RefusalCode.impl.is_security r = ok b) ∧
    (∃ b, status.RefusalCode.impl.is_integrity_fault r = ok b) ∧
    (∃ fc, status.RefusalCode.impl.fault_code r = ok fc) ∧
    (∃ nz, status.RefusalCode.impl.to_nonzero r = ok nz ∧
      status.NonZeroStatusCode.impl.from_refusal r = ok nz) := by
  rcases r with ⟨rc⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_,
    ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp [status.RefusalCode.impl.CANCELLED]
  · simp [status.RefusalCode.impl.UNKNOWN]
  · simp [status.RefusalCode.impl.INVALID_ARGUMENT]
  · simp [status.RefusalCode.impl.DEADLINE_EXCEEDED]
  · simp [status.RefusalCode.impl.NOT_FOUND]
  · simp [status.RefusalCode.impl.ALREADY_EXISTS]
  · simp [status.RefusalCode.impl.PERMISSION_DENIED]
  · simp [status.RefusalCode.impl.FAILED_PRECONDITION]
  · simp [status.RefusalCode.impl.ABORTED]
  · simp [status.RefusalCode.impl.OUT_OF_RANGE]
  · simp [status.RefusalCode.impl.UNIMPLEMENTED]
  · simp [status.RefusalCode.impl.INTERNAL]
  · simp [status.RefusalCode.impl.UNAVAILABLE]
  · simp [status.RefusalCode.impl.DATA_LOSS]
  · simp [status.RefusalCode.impl.UNAUTHENTICATED]
  · cases rc <;> (simp only [status.RefusalCode.impl.fault_class, status.UCode.impl.fault_class, bind_ok]; exact ⟨_, rfl⟩)
  · cases rc <;> (simp only [status.RefusalCode.impl.is_retryable, status.UCode.impl.is_retryable,
      status.UCode.impl.fault_class, status.FaultClass.impl.is_retryable, bind_ok]; exact ⟨_, rfl⟩)
  · cases rc <;> (simp only [status.RefusalCode.impl.is_capacity, status.UCode.impl.is_capacity,
      status.UCode.impl.fault_class, status.FaultClass.impl.is_capacity, bind_ok]; exact ⟨_, rfl⟩)
  · cases rc <;> (simp only [status.RefusalCode.impl.is_protocol_violation, status.UCode.impl.is_protocol_violation,
      status.UCode.impl.fault_class, status.FaultClass.impl.is_protocol_violation, bind_ok]; exact ⟨_, rfl⟩)
  · cases rc <;> (simp only [status.RefusalCode.impl.is_security, status.UCode.impl.is_security,
      status.UCode.impl.fault_class, status.FaultClass.impl.is_security, bind_ok]; exact ⟨_, rfl⟩)
  · cases rc <;> (simp only [status.RefusalCode.impl.is_integrity_fault, status.UCode.impl.is_integrity_fault,
      status.UCode.impl.fault_class, status.FaultClass.impl.is_integrity_fault, bind_ok]; exact ⟨_, rfl⟩)
  · obtain ⟨fc, hfc, _⟩ := (ucode_value_pack_spec rc).2.2.2.2.2.2
    exact ⟨fc, by simp [status.RefusalCode.impl.fault_code, diag.FaultCode.impl.from_refusal,
      status.RefusalCode.impl.code, status.UCode.impl.fault_code] at hfc ⊢; exact hfc⟩
  · obtain ⟨i, hi, _⟩ := ok_of_spec (to_i32_spec rc)
    exact ⟨{ raw := i }, by simp [status.RefusalCode.impl.to_nonzero,
      status.NonZeroStatusCode.impl.from_refusal, status.RefusalCode.impl.code, hi],
      by simp [status.NonZeroStatusCode.impl.from_refusal, status.RefusalCode.impl.code, hi]⟩

theorem ustatus_code_constants_and_methods_spec (sc : status.UStatusCode) :
    status.UStatusCode.impl.OK = ok { raw := 0#i32 } ∧
    status.UStatusCode.impl.CANCELLED = ok { raw := 1#i32 } ∧
    status.UStatusCode.impl.UNKNOWN = ok { raw := 2#i32 } ∧
    status.UStatusCode.impl.INVALID_ARGUMENT = ok { raw := 3#i32 } ∧
    status.UStatusCode.impl.DEADLINE_EXCEEDED = ok { raw := 4#i32 } ∧
    status.UStatusCode.impl.NOT_FOUND = ok { raw := 5#i32 } ∧
    status.UStatusCode.impl.ALREADY_EXISTS = ok { raw := 6#i32 } ∧
    status.UStatusCode.impl.PERMISSION_DENIED = ok { raw := 7#i32 } ∧
    status.UStatusCode.impl.FAILED_PRECONDITION = ok { raw := 9#i32 } ∧
    status.UStatusCode.impl.ABORTED = ok { raw := 10#i32 } ∧
    status.UStatusCode.impl.OUT_OF_RANGE = ok { raw := 11#i32 } ∧
    status.UStatusCode.impl.UNIMPLEMENTED = ok { raw := 12#i32 } ∧
    status.UStatusCode.impl.INTERNAL = ok { raw := 13#i32 } ∧
    status.UStatusCode.impl.UNAVAILABLE = ok { raw := 14#i32 } ∧
    status.UStatusCode.impl.DATA_LOSS = ok { raw := 15#i32 } ∧
    status.UStatusCode.impl.UNAUTHENTICATED = ok { raw := 16#i32 } ∧
    (∃ o, status.UStatusCode.impl.refusal_code sc = ok o) ∧
    (∃ o, status.UStatusCode.impl.fault_class sc = ok o) ∧
    (∃ b, status.UStatusCode.impl.is_retryable sc = ok b) ∧
    status.UStatusCode.impl.is_capacity sc = ok (decide (sc.raw = 8#i32)) ∧
    (∃ b, status.UStatusCode.impl.is_protocol_violation sc = ok b) ∧
    (∃ b, status.UStatusCode.impl.is_security sc = ok b) ∧
    (∃ b, status.UStatusCode.impl.is_integrity_fault sc = ok b) ∧
    (∃ fc, status.UStatusCode.impl.fault_code sc = ok fc) := by
  obtain ⟨oc, hoc, _⟩ := ok_of_spec (status_code_canonical_code_spec sc)
  have hfc : ∃ o, status.UStatusCode.impl.fault_class sc = ok o := by
    unfold status.UStatusCode.impl.fault_class
    split_ifs
    · exact ⟨none, rfl⟩
    · rw [hoc]; simp only [bind_ok]; cases oc with
      | none => exact ⟨some .Integrity, rfl⟩
      | some c => cases c <;> exact ⟨_, rfl⟩
  obtain ⟨ofc, hofc⟩ := hfc
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_,
    ?_, ⟨ofc, hofc⟩, ?_, rfl, ?_, ?_, ?_, ?_⟩
  · simp [status.UStatusCode.impl.OK, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.CANCELLED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.UNKNOWN, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.INVALID_ARGUMENT, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.DEADLINE_EXCEEDED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.NOT_FOUND, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.ALREADY_EXISTS, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.PERMISSION_DENIED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.FAILED_PRECONDITION, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.ABORTED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.OUT_OF_RANGE, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.UNIMPLEMENTED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.INTERNAL, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.UNAVAILABLE, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.DATA_LOSS, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · simp [status.UStatusCode.impl.UNAUTHENTICATED, status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]
  · unfold status.UStatusCode.impl.refusal_code; rw [hoc]; simp only [bind_ok]; cases oc with
    | none => exact ⟨none, rfl⟩
    | some c => obtain ⟨o, ho, _⟩ := ok_of_spec (refusal_from_code_spec c); exact ⟨o, ho⟩
  · unfold status.UStatusCode.impl.is_retryable; rw [hofc]; simp only [bind_ok]; cases ofc with
    | none => exact ⟨false, rfl⟩
    | some fc => cases fc <;> exact ⟨_, rfl⟩
  · unfold status.UStatusCode.impl.is_protocol_violation; rw [hofc]; simp only [bind_ok]; cases ofc with
    | none => exact ⟨false, rfl⟩
    | some fc => cases fc <;> exact ⟨_, rfl⟩
  · unfold status.UStatusCode.impl.is_security; rw [hofc]; simp only [bind_ok]; cases ofc with
    | none => exact ⟨false, rfl⟩
    | some fc => cases fc <;> exact ⟨_, rfl⟩
  · unfold status.UStatusCode.impl.is_integrity_fault; rw [hofc]; simp only [bind_ok]; cases ofc with
    | none => exact ⟨false, rfl⟩
    | some fc => cases fc <;> exact ⟨_, rfl⟩
  · unfold status.UStatusCode.impl.fault_code diag.FaultCode.impl.from_status_code
      status.UStatusCode.impl.to_nonzero status.NonZeroStatusCode.impl.from_raw
    split_ifs
    · simp only [bind_ok]; exact ⟨_, rfl⟩
    · unfold diag.FaultCode.impl.from_nonzero diag.FaultCode.impl.for_domain_nonzero
        status.NonZeroStatusCode.impl.canonical_code status.NonZeroStatusCode.impl.fault_class
      obtain ⟨o, ho, _⟩ := ok_of_spec (from_i32_spec sc.raw)
      simp only [bind_ok, ho]
      cases o with
      | none =>
        obtain ⟨p, hp, _⟩ := fault_code_pack_val diag.DOMAIN_STATUS 0#u8
          diag.FaultCode.impl.NON_CANONICAL_UCODE diag.FaultCode.impl.FLAG_INTEGRITY
        exact ⟨p, hp⟩
      | some c =>
        cases c <;> (
          simp only [status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
            diag.DOMAIN_STATUS, diag.FaultCode.impl.FLAG_RETRYABLE,
            diag.FaultCode.impl.FLAG_CAPACITY, diag.FaultCode.impl.FLAG_PROTOCOL,
            diag.FaultCode.impl.FLAG_SECURITY, diag.FaultCode.impl.FLAG_INTEGRITY, lift, bind_ok]
          obtain ⟨p, hp, _⟩ := fault_code_pack_val _ _ _ _
          exact ⟨p, hp⟩)

theorem nonzero_status_code_constants_and_methods_spec (a : status.NonZeroStatusCode)
    (c : status.UCode) (sc : status.UStatusCode) :
    status.NonZeroStatusCode.impl.CANCELLED.raw = 1#i32 ∧
    status.NonZeroStatusCode.impl.UNKNOWN.raw = 2#i32 ∧
    status.NonZeroStatusCode.impl.INVALID_ARGUMENT.raw = 3#i32 ∧
    status.NonZeroStatusCode.impl.DEADLINE_EXCEEDED.raw = 4#i32 ∧
    status.NonZeroStatusCode.impl.NOT_FOUND.raw = 5#i32 ∧
    status.NonZeroStatusCode.impl.ALREADY_EXISTS.raw = 6#i32 ∧
    status.NonZeroStatusCode.impl.PERMISSION_DENIED.raw = 7#i32 ∧
    status.NonZeroStatusCode.impl.RESOURCE_EXHAUSTED.raw = 8#i32 ∧
    status.NonZeroStatusCode.impl.FAILED_PRECONDITION.raw = 9#i32 ∧
    status.NonZeroStatusCode.impl.ABORTED.raw = 10#i32 ∧
    status.NonZeroStatusCode.impl.OUT_OF_RANGE.raw = 11#i32 ∧
    status.NonZeroStatusCode.impl.UNIMPLEMENTED.raw = 12#i32 ∧
    status.NonZeroStatusCode.impl.UNAVAILABLE.raw = 14#i32 ∧
    status.NonZeroStatusCode.impl.DATA_LOSS.raw = 15#i32 ∧
    status.NonZeroStatusCode.impl.UNAUTHENTICATED.raw = 16#i32 ∧
    status.NonZeroStatusCode.impl.raw_code a = ok a.raw ∧
    (∃ o, status.NonZeroStatusCode.impl.canonical_code a = ok o) ∧
    (∃ o, status.NonZeroStatusCode.impl.refusal_code a = ok o) ∧
    (∃ fc, status.NonZeroStatusCode.impl.fault_class a = ok fc) ∧
    (∃ x, status.NonZeroStatusCode.impl.is_retryable a = ok x) ∧
    (∃ x, status.NonZeroStatusCode.impl.is_capacity a = ok x) ∧
    (∃ x, status.NonZeroStatusCode.impl.is_protocol_violation a = ok x) ∧
    (∃ x, status.NonZeroStatusCode.impl.is_security a = ok x) ∧
    (∃ x, status.NonZeroStatusCode.impl.is_integrity_fault a = ok x) ∧
    (∃ fc, status.NonZeroStatusCode.impl.fault_code a = ok fc) ∧
    (∃ o, status.NonZeroStatusCode.impl.from_code c = ok o ∧ (o = none ↔ absUCode c = .ok)) ∧
    (∃ o, status.NonZeroStatusCode.impl.from_status sc = ok o ∧ (o = none ↔ sc.raw = 0#i32)) := by
  obtain ⟨o, ho, _⟩ := ok_of_spec (from_i32_spec a.raw)
  have hfc : ∃ fc, status.NonZeroStatusCode.impl.fault_class a = ok fc := by
    unfold status.NonZeroStatusCode.impl.fault_class
    rw [ho]; simp only [bind_ok]; cases o with
    | none => exact ⟨.Integrity, rfl⟩
    | some code => cases code <;> (simp only [status.UCode.impl.fault_class, bind_ok]; exact ⟨_, rfl⟩)
  obtain ⟨fc, hfc_eq⟩ := hfc
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, rfl,
    ⟨o, ho⟩, ?_, ⟨fc, hfc_eq⟩, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp [status.NonZeroStatusCode.impl.CANCELLED]
  · simp [status.NonZeroStatusCode.impl.UNKNOWN]
  · simp [status.NonZeroStatusCode.impl.INVALID_ARGUMENT]
  · simp [status.NonZeroStatusCode.impl.DEADLINE_EXCEEDED]
  · simp [status.NonZeroStatusCode.impl.NOT_FOUND]
  · simp [status.NonZeroStatusCode.impl.ALREADY_EXISTS]
  · simp [status.NonZeroStatusCode.impl.PERMISSION_DENIED]
  · simp [status.NonZeroStatusCode.impl.RESOURCE_EXHAUSTED]
  · simp [status.NonZeroStatusCode.impl.FAILED_PRECONDITION]
  · simp [status.NonZeroStatusCode.impl.ABORTED]
  · simp [status.NonZeroStatusCode.impl.OUT_OF_RANGE]
  · simp [status.NonZeroStatusCode.impl.UNIMPLEMENTED]
  · simp [status.NonZeroStatusCode.impl.UNAVAILABLE]
  · simp [status.NonZeroStatusCode.impl.DATA_LOSS]
  · simp [status.NonZeroStatusCode.impl.UNAUTHENTICATED]
  · unfold status.NonZeroStatusCode.impl.refusal_code; rw [ho]; simp only [bind_ok]; cases o with
    | none => exact ⟨none, rfl⟩
    | some code => obtain ⟨ro, hro, _⟩ := ok_of_spec (refusal_from_code_spec code); exact ⟨ro, hro⟩
  · unfold status.NonZeroStatusCode.impl.is_retryable; rw [hfc_eq]; simp only [bind_ok]; cases fc <;> exact ⟨_, rfl⟩
  · unfold status.NonZeroStatusCode.impl.is_capacity; rw [hfc_eq]; simp only [bind_ok]; cases fc <;> exact ⟨_, rfl⟩
  · unfold status.NonZeroStatusCode.impl.is_protocol_violation; rw [hfc_eq]; simp only [bind_ok]; cases fc <;> exact ⟨_, rfl⟩
  · unfold status.NonZeroStatusCode.impl.is_security; rw [hfc_eq]; simp only [bind_ok]; cases fc <;> exact ⟨_, rfl⟩
  · unfold status.NonZeroStatusCode.impl.is_integrity_fault; rw [hfc_eq]; simp only [bind_ok]; cases fc <;> exact ⟨_, rfl⟩
  · unfold status.NonZeroStatusCode.impl.fault_code diag.FaultCode.impl.from_nonzero
      diag.FaultCode.impl.for_domain_nonzero status.NonZeroStatusCode.impl.canonical_code
    rw [ho]; simp only [bind_ok]
    cases o with
    | none =>
      obtain ⟨p, hp, _⟩ := fault_code_pack_val diag.DOMAIN_STATUS 0#u8
        diag.FaultCode.impl.NON_CANONICAL_UCODE diag.FaultCode.impl.FLAG_INTEGRITY
      exact ⟨p, hp⟩
    | some code =>
      rw [hfc_eq]; simp only [bind_ok]
      cases code <;> cases fc <;> (
        simp only [status.UCode.impl.to_i32, status.FaultClass.impl.flags,
          diag.DOMAIN_STATUS, diag.FaultCode.impl.FLAG_RETRYABLE, diag.FaultCode.impl.FLAG_CAPACITY,
          diag.FaultCode.impl.FLAG_PROTOCOL, diag.FaultCode.impl.FLAG_SECURITY,
          diag.FaultCode.impl.FLAG_INTEGRITY, lift, bind_ok]
        obtain ⟨p, hp, _⟩ := fault_code_pack_val _ _ _ _
        exact ⟨p, hp⟩)
  · cases c <;>
      (simp only [status.NonZeroStatusCode.impl.from_code, status.UCode.impl.is_ok,
        status.UCode.impl.to_i32, bind_ok]
       exact ⟨_, rfl, by simp [absUCode]⟩)
  · unfold status.NonZeroStatusCode.impl.from_status status.NonZeroStatusCode.impl.from_raw
    split_ifs with h0
    · exact ⟨none, rfl, by simp [h0]⟩
    · exact ⟨some { raw := sc.raw }, rfl, by simp [h0]⟩

theorem ustatus_from_and_hex_error_spec (sc : status.UStatusCode) (msg : Str) (he : hex.HexError) :
    (∃ st, status.UStatus.impl.with_code_message sc msg = ok st ∧
      st.status_code = sc ∧ st.developer_message = some msg) ∧
    (∃ rc, hex.HexError.impl.refusal_code he = ok rc ∧ rc.refused_code ≠ .Ok) ∧
    (∃ s, hex.HexError.impl.to_status_code he = ok s ∧ s.raw ≠ 0#i32) ∧
    (∃ fc, hex.HexError.impl.fault_code he = ok fc ∧ fc ≠ 0#u32) := by
  refine ⟨⟨status.UStatus.mk sc (some msg) (Std.Array.empty (Slice U8)).to_slice,
      by simp [status.UStatus.impl.with_code_message, lift], rfl, rfl⟩, ?_, ?_, ?_⟩
  · cases he <;> exact ⟨_, rfl, by
      simp [status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.OUT_OF_RANGE]⟩
  · cases he <;>
      (simp only [hex.HexError.impl.to_status_code, hex.HexError.impl.refusal_code,
        status.RefusalCode.impl.to_status_code,
        status.UStatusCode.impl.from_code, status.UCode.impl.to_i32,
        status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.OUT_OF_RANGE, bind_ok]
       exact ⟨_, rfl, by decide⟩)
  · cases he <;>
      (simp only [hex.HexError.impl.fault_code, hex.HexError.impl.refusal_code,
        diag.FaultCode.impl.for_domain_refusal,
        status.RefusalCode.impl.code, status.RefusalCode.impl.fault_class,
        status.UCode.impl.to_i32, status.UCode.impl.fault_class, status.FaultClass.impl.flags,
        diag.DOMAIN_HEX, diag.FaultCode.impl.FLAG_PROTOCOL,
        status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.OUT_OF_RANGE, lift, bind_ok]
       obtain ⟨p, hp, hval⟩ := fault_code_pack_val _ _ _ _
       exact ⟨p, hp, fun h0 => by rw [h0] at hval; revert hval; decide⟩)

theorem error_from_lattice_spec (wf : loan.WriteFault) (rf : loan.ReceiveFault) :
    ((status.NonZeroStatusCode.Insts.CoreConvertFromWriteFault).1 wf = loan.WriteFault.impl.nonzero_status wf ∧
      status.NonZeroStatusCode.Insts.CoreConvertFromWriteFault.from wf = loan.WriteFault.impl.nonzero_status wf) ∧
    ((status.UStatusCode.Insts.CoreConvertFromWriteFault).1 wf = loan.WriteFault.impl.to_status_code wf ∧
      status.UStatusCode.Insts.CoreConvertFromWriteFault.from wf = loan.WriteFault.impl.to_status_code wf) ∧
    ((status.NonZeroStatusCode.Insts.CoreConvertFromReceiveFault).1 rf = loan.ReceiveFault.impl.nonzero_status rf ∧
      status.NonZeroStatusCode.Insts.CoreConvertFromReceiveFault.from rf = loan.ReceiveFault.impl.nonzero_status rf) ∧
    ((status.UStatusCode.Insts.CoreConvertFromReceiveFault).1 rf = loan.ReceiveFault.impl.to_status_code rf ∧
      status.UStatusCode.Insts.CoreConvertFromReceiveFault.from rf = loan.ReceiveFault.impl.to_status_code rf) :=
  ⟨⟨rfl, rfl⟩, ⟨rfl, rfl⟩, ⟨rfl, rfl⟩, ⟨rfl, rfl⟩⟩

end UpCoreStatusHex.ValuePack
