-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Eq

/-!
# `up_core::lease`: slot custody

A table is described by the list of its cells (`t.cells.val`). Each theorem says which cell an
operation reads, which one it writes and with what, and which refusal it returns. The custody laws
follow: a stale token, or a token of another origin, changes nothing; a used token is refused
afterwards; every return to `Free` advances the generation modulo 2^64; and a drain mark
leaves out every later commit. `UpCoreTransport.Refine` relates the same table to the pool of
`UPProtocol.Spec.Transport.ZeroCopy`.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex

namespace UpCoreTransport

deriving instance DecidableEq for lease.LeaseState
deriving instance DecidableEq for frame.RouteHandle

open UpCoreStatusHex.lease

/-! ## Scalars and slices -/

@[simp] theorem slice_get_eq {α} (s : Slice α) (i : Usize) :
    core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice α) s i = ok (s.val[i.val]?) := by
  simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]

@[simp] theorem array_get_eq {α} {N : Usize} (a : Std.Array α N) (i : Usize) :
    core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice α) (Array.to_slice a) i =
      ok (a.val[i.val]?) := by
  rw [slice_get_eq]; simp [Array.to_slice]

theorem array_len {α} {N : Usize} (a : Std.Array α N) : a.val.length = N.val := a.property

/-! ## Status codes -/

/-- The `UStatusCode` of a canonical code (the value `UStatusCode::from_code` returns). -/
def codeOf : status.UCode → status.UStatusCode
  | .Ok => { raw := 0#i32 }
  | .Cancelled => { raw := 1#i32 }
  | .Unknown => { raw := 2#i32 }
  | .InvalidArgument => { raw := 3#i32 }
  | .DeadlineExceeded => { raw := 4#i32 }
  | .NotFound => { raw := 5#i32 }
  | .AlreadyExists => { raw := 6#i32 }
  | .PermissionDenied => { raw := 7#i32 }
  | .ResourceExhausted => { raw := 8#i32 }
  | .FailedPrecondition => { raw := 9#i32 }
  | .Aborted => { raw := 10#i32 }
  | .OutOfRange => { raw := 11#i32 }
  | .Unimplemented => { raw := 12#i32 }
  | .Internal => { raw := 13#i32 }
  | .Unavailable => { raw := 14#i32 }
  | .DataLoss => { raw := 15#i32 }
  | .Unauthenticated => { raw := 16#i32 }

theorem from_code_eq (c : status.UCode) : status.UStatusCode.impl.from_code c = ok (codeOf c) := by
  cases c <;> simp [status.UStatusCode.impl.from_code, status.UCode.impl.to_i32, codeOf]

/-- The numeric status agrees with the spec's canonical code for all 17 variants. -/
theorem codeOf_anchor (c : status.UCode) :
    absI32 (codeOf c).raw = Int32.ofNat (absUCode c).toNat := by
  cases c <;> rfl

theorem codeOf_inj {a b : status.UCode} (h : codeOf a = codeOf b) : a = b := by
  cases a <;> cases b <;> first | rfl | simp [codeOf] at h

theorem refused_eq : lease.refused = ok (codeOf .FailedPrecondition) := from_code_eq _

/-- An erroneous success in a transport's error channel fails closed. -/
def refusalStatus (e : status.UStatusCode) : status.UStatusCode :=
  if e.raw = 0#i32 then codeOf .Internal else e

theorem refusal_nonzero (e : status.UStatusCode) : (refusalStatus e).raw ≠ 0#i32 := by
  unfold refusalStatus
  split
  · decide
  · assumption

theorem normalize_refusal_spec (e : status.UStatusCode) :
    lease.normalize_refusal e = ok (refusalStatus e) := by
  by_cases h : e.raw = 0#i32 <;>
    simp [lease.normalize_refusal, status.UStatusCode.impl.is_ok,
      status.UStatusCode.impl.INTERNAL, from_code_eq, refusalStatus, h]

theorem commit_exposure_clone_spec (e : lease.CommitExposure) :
    lease.CommitExposure.Insts.CoreCloneClone.clone e = ok e ∧
    lease.CommitExposure.Insts.CoreMarkerCopy.cloneInst.clone e = ok e :=
  ⟨rfl, rfl⟩

theorem release_outcome_clone_spec (r : lease.ReleaseOutcome) :
    lease.ReleaseOutcome.Insts.CoreCloneClone.clone r = ok r ∧
    lease.ReleaseOutcome.Insts.CoreMarkerCopy.cloneInst.clone r = ok r :=
  ⟨rfl, rfl⟩

/-- Nonzero status code produced by failing closed `OK` to `INTERNAL`. -/
def refusalNonZero (e : status.UStatusCode) : status.NonZeroStatusCode :=
  ⟨(refusalStatus e).raw⟩

/-- Bare `UStatusCode` fallback that strips exposure safely: `Uncertain` collapses to
non-retryable `UNKNOWN` (`FaultClass.Integrity`). -/
def bareStatusOfExposure (s : status.UStatusCode) : lease.CommitExposure → status.UStatusCode
  | .NotExposed => s
  | .Uncertain => codeOf .Unknown

/-- Nonzero status fallback that masks exposure safely: `Uncertain` collapses to
non-retryable `NonZeroStatusCode::UNKNOWN` (`2`, `FaultClass.Integrity`). -/
def bareNonZeroOfExposure (nz : status.NonZeroStatusCode) :
    lease.CommitExposure → status.NonZeroStatusCode
  | .NotExposed => nz
  | .Uncertain => ⟨2#i32⟩

theorem unknown_not_retryable :
    status.UStatusCode.impl.is_retryable (codeOf .Unknown) = ok false ∧
    status.UStatusCode.impl.fault_class (codeOf .Unknown) = ok (some .Integrity) := by
  have h := status_code_fault_class_spec (codeOf .Unknown)
  have hfc : statusCodeFaultClass (codeOf .Unknown).raw = some .Integrity := by
    unfold statusCodeFaultClass nonzeroFaultClass codeOf
    have hu : ({ code := absI32 2#i32 } : UPProtocol.Basics.UStatus).ucode? = some .unknown := by
      rw [ucode?_absI32]; decide
    simp [hu, specUCodeFaultClass]
  refine ⟨?_, ?_⟩
  · rw [h.2.1, hfc]; rfl
  · rw [h.1, hfc]

theorem nonzero_unknown_not_retryable :
    status.NonZeroStatusCode.impl.is_retryable ⟨2#i32⟩ = ok false ∧
    status.NonZeroStatusCode.impl.fault_class ⟨2#i32⟩ = ok .Integrity := by
  have h := nonzero_fault_class_spec ⟨2#i32⟩
  have hfc : nonzeroFaultClass 2#i32 = .Integrity := by
    unfold nonzeroFaultClass
    have hu : ({ code := absI32 2#i32 } : UPProtocol.Basics.UStatus).ucode? = some .unknown := by
      rw [ucode?_absI32]; decide
    simp [hu, specUCodeFaultClass]
  refine ⟨?_, ?_⟩
  · rw [h.2.1, hfc]; rfl
  · rw [h.1, hfc]

/-- Settled error constructed from any `UStatusCode` and `CommitExposure` (failing closed on `OK`). -/
def settledOf (e : status.UStatusCode) (exp : lease.CommitExposure) : lease.SettledCommitError :=
  ⟨refusalNonZero e, exp⟩

/-- Settled pre-exposure refusal (`NotExposed`), failing closed on `OK`. -/
def settledNotExposed (e : status.UStatusCode) : lease.SettledCommitError :=
  settledOf e .NotExposed

/-- Settled post-exposure refusal (`Uncertain`), failing closed on `OK`. -/
def settledUncertain (e : status.UStatusCode) : lease.SettledCommitError :=
  settledOf e .Uncertain

theorem settled_commit_error_clone_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.Insts.CoreCloneClone.clone e = ok e ∧
    lease.SettledCommitError.Insts.CoreMarkerCopy.cloneInst.clone e = ok e :=
  ⟨rfl, rfl⟩

theorem settled_commit_error_new_spec (code : status.UStatusCode) (exp : lease.CommitExposure) :
    lease.SettledCommitError.impl.new code exp =
      ok (if code.raw = 0#i32 then none else some ⟨⟨code.raw⟩, exp⟩) := by
  unfold lease.SettledCommitError.impl.new
  rw [nonzero_from_status_spec, bind_ok]
  by_cases h : code.raw = 0#i32 <;> simp [h]

theorem settled_commit_error_from_nonzero_spec (nz : status.NonZeroStatusCode)
    (exp : lease.CommitExposure) :
    lease.SettledCommitError.impl.from_nonzero nz exp = ok ⟨nz, exp⟩ := rfl

theorem settled_commit_error_not_exposed_spec (code : status.UStatusCode) :
    lease.SettledCommitError.impl.not_exposed code = ok (settledNotExposed code) ∧
      (settledNotExposed code).status.raw ≠ 0#i32 := by
  obtain ⟨nz, hnz, hraw, hne⟩ := nonzero_from_status_or_internal_spec code
  have hnz_eq : nz = refusalNonZero code := by
    cases nz; simp only [refusalNonZero, refusalStatus, codeOf, status.NonZeroStatusCode.mk.injEq]
    by_cases hc : code.raw = 0#i32 <;> simpa [hc] using hraw
  subst hnz_eq
  exact ⟨by unfold lease.SettledCommitError.impl.not_exposed; rw [hnz, bind_ok]; rfl, hne⟩

theorem settled_commit_error_uncertain_spec (code : status.UStatusCode) :
    lease.SettledCommitError.impl.uncertain code = ok (settledUncertain code) ∧
      (settledUncertain code).status.raw ≠ 0#i32 := by
  obtain ⟨nz, hnz, hraw, hne⟩ := nonzero_from_status_or_internal_spec code
  have hnz_eq : nz = refusalNonZero code := by
    cases nz; simp only [refusalNonZero, refusalStatus, codeOf, status.NonZeroStatusCode.mk.injEq]
    by_cases hc : code.raw = 0#i32 <;> simpa [hc] using hraw
  subst hnz_eq
  exact ⟨by unfold lease.SettledCommitError.impl.uncertain; rw [hnz, bind_ok]; rfl, hne⟩

/-- `SettledCommitError::nonzero_status` fails closed to non-retryable `UNKNOWN` whenever
exposure is `Uncertain`, preserving the stored nonzero status only when `NotExposed`. -/
theorem settled_commit_error_nonzero_status_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.nonzero_status e =
      ok (bareNonZeroOfExposure e.status e.exposure) ∧
    (e.exposure = .Uncertain →
      lease.SettledCommitError.impl.nonzero_status e = ok ⟨2#i32⟩) := by
  have hmain : lease.SettledCommitError.impl.nonzero_status e =
      ok (bareNonZeroOfExposure e.status e.exposure) := by
    unfold lease.SettledCommitError.impl.nonzero_status bareNonZeroOfExposure
    cases e.exposure with
    | NotExposed => rfl
    | Uncertain => simp [status.NonZeroStatusCode.impl.UNKNOWN]
  exact ⟨hmain, fun hu => by rw [hmain, hu]; rfl⟩

/-- `SettledCommitError::status` delegates to `nonzero_status().as_status_code()`, failing
closed to non-retryable `UNKNOWN` whenever exposure is `Uncertain`. -/
theorem settled_commit_error_status_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.status e =
      ok (bareStatusOfExposure ⟨e.status.raw⟩ e.exposure) ∧
    (e.exposure = .Uncertain →
      lease.SettledCommitError.impl.status e = ok (codeOf .Unknown)) := by
  have hmain : lease.SettledCommitError.impl.status e =
      ok (bareStatusOfExposure ⟨e.status.raw⟩ e.exposure) := by
    unfold lease.SettledCommitError.impl.status bareStatusOfExposure
    rw [(settled_commit_error_nonzero_status_spec e).1, bind_ok]
    cases e.exposure <;> rfl
  exact ⟨hmain, fun hu => by rw [hmain, hu]; rfl⟩

/-- Diagnostic-only accessor preserving the underlying transport nonzero status verbatim. -/
theorem settled_commit_error_raw_status_for_diagnostics_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.raw_status_for_diagnostics e = ok e.status := rfl

theorem settled_commit_error_exposure_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.exposure e = ok e.exposure := rfl

theorem settled_commit_error_is_uncertain_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.is_uncertain e =
      ok (match e.exposure with | .NotExposed => false | .Uncertain => true) := by
  unfold lease.SettledCommitError.impl.is_uncertain
  cases e.exposure <;> rfl

/-- `SettledCommitError::is_safe_to_retry` is unconditionally `false` for `Uncertain` exposure,
even when the underlying status is retryable (for example `UNAVAILABLE`). -/
theorem settled_commit_error_is_safe_to_retry_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.is_safe_to_retry e =
      ok (match e.exposure with
          | .NotExposed => decide (nonzeroFaultClass e.status.raw = .Transient ∨
              nonzeroFaultClass e.status.raw = .Capacity)
          | .Uncertain => false) := by
  unfold lease.SettledCommitError.impl.is_safe_to_retry
  cases e.exposure with
  | NotExposed => exact (nonzero_fault_class_spec e.status).2.1
  | Uncertain => rfl

theorem uncertain_never_safe_to_retry (e : lease.SettledCommitError)
    (h : e.exposure = .Uncertain) :
    lease.SettledCommitError.impl.is_safe_to_retry e = ok false := by
  rw [settled_commit_error_is_safe_to_retry_spec, h]

theorem settled_commit_error_fault_class_spec (e : lease.SettledCommitError) :
    lease.SettledCommitError.impl.fault_class e =
      ok (match e.exposure with
          | .Uncertain => .Integrity
          | .NotExposed => nonzeroFaultClass e.status.raw) := by
  unfold lease.SettledCommitError.impl.fault_class
  cases e.exposure with
  | Uncertain => rfl
  | NotExposed => exact (nonzero_fault_class_spec e.status).1

/-- Converting `SettledCommitError` to a bare `UStatusCode` delegates to `status()`, failing
closed to non-retryable `UNKNOWN` whenever exposure is `Uncertain`. -/
theorem status_from_settled_commit_error_spec (e : lease.SettledCommitError) :
    status.UStatusCode.Insts.CoreConvertFromSettledCommitError.from e =
      ok (bareStatusOfExposure ⟨e.status.raw⟩ e.exposure) ∧
    status.UStatusCode.Insts.CoreConvertFromSettledCommitError.1 e =
      ok (bareStatusOfExposure ⟨e.status.raw⟩ e.exposure) ∧
    (e.exposure = .Uncertain →
      status.UStatusCode.Insts.CoreConvertFromSettledCommitError.from e = ok (codeOf .Unknown)) := by
  have hmain : status.UStatusCode.Insts.CoreConvertFromSettledCommitError.from e =
      ok (bareStatusOfExposure ⟨e.status.raw⟩ e.exposure) :=
    (settled_commit_error_status_spec e).1
  exact ⟨hmain, hmain, fun hu => by rw [hmain, hu]; rfl⟩

/-- `LeaseError::new` fails closed on `OK` and keeps any optional returned token with `NotExposed`. -/
theorem lease_error_new_spec {T : Type _} (e : status.UStatusCode) (tok : Option T) :
    lease.LeaseError.impl.new e tok = ok ⟨refusalStatus e, .NotExposed, tok⟩ ∧
      (refusalStatus e).raw ≠ 0#i32 :=
  ⟨by simp [lease.LeaseError.impl.new, normalize_refusal_spec], refusal_nonzero e⟩

/-- A `LeaseError` whose token was consumed before exposure (`NotExposed`, not returned). -/
def leaseConsumed {T : Type _} (e : status.UStatusCode) : lease.LeaseError T :=
  ⟨refusalStatus e, .NotExposed, none⟩

/-- A `LeaseError` whose reservation was consumed with `CommitExposure.Uncertain`. -/
def leaseUncertain {T : Type _} (e : status.UStatusCode) : lease.LeaseError T :=
  ⟨refusalStatus e, .Uncertain, none⟩

theorem lease_error_consumed_spec (T : Type _) (e : status.UStatusCode) :
    lease.LeaseError.impl.consumed T e = ok (leaseConsumed (T := T) e) := by
  simp [lease.LeaseError.impl.consumed, lease_error_new_spec, leaseConsumed]

theorem lease_error_returned_spec {T : Type _} (e : status.UStatusCode) (tok : T) :
    lease.LeaseError.impl.returned e tok = ok ⟨refusalStatus e, .NotExposed, some tok⟩ := by
  simp [lease.LeaseError.impl.returned, lease_error_new_spec]

theorem lease_error_uncertain_spec (T : Type _) (e : status.UStatusCode) :
    lease.LeaseError.impl.uncertain T e = ok (leaseUncertain (T := T) e) ∧
      (refusalStatus e).raw ≠ 0#i32 :=
  ⟨by simp [lease.LeaseError.impl.uncertain, normalize_refusal_spec, leaseUncertain],
    refusal_nonzero e⟩

/-- `LeaseError::status` fails closed to non-retryable `UNKNOWN` whenever exposure is
`Uncertain`, preserving the stored status only when `NotExposed`. -/
theorem lease_error_status_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.status err =
      ok (bareStatusOfExposure err.status err.exposure) ∧
    (err.exposure = .Uncertain →
      lease.LeaseError.impl.status err = ok (codeOf .Unknown)) := by
  have hmain : lease.LeaseError.impl.status err =
      ok (bareStatusOfExposure err.status err.exposure) := by
    unfold lease.LeaseError.impl.status bareStatusOfExposure
    cases err.exposure with
    | NotExposed => rfl
    | Uncertain => simp [status.UStatusCode.impl.UNKNOWN, from_code_eq]
  exact ⟨hmain, fun hu => by rw [hmain, hu]; rfl⟩

theorem lease_error_exposure_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.exposure err = ok err.exposure := rfl

theorem lease_error_is_uncertain_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.is_uncertain err =
      ok (match err.exposure with | .NotExposed => false | .Uncertain => true) := by
  unfold lease.LeaseError.impl.is_uncertain
  cases err.exposure <;> rfl

/-- `LeaseError::settled` preserves both nonzero status and `CommitExposure` verbatim
(`Uncertain` never becomes `NotExposed`). -/
theorem lease_error_settled_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.settled err = ok (settledOf err.status err.exposure) ∧
      (settledOf err.status err.exposure).exposure = err.exposure ∧
      (settledOf err.status err.exposure).status.raw ≠ 0#i32 := by
  obtain ⟨nz, hnz, hraw, hne⟩ := nonzero_from_status_or_internal_spec err.status
  have hnz_eq : nz = refusalNonZero err.status := by
    cases nz; simp only [refusalNonZero, refusalStatus, codeOf, status.NonZeroStatusCode.mk.injEq]
    by_cases hc : err.status.raw = 0#i32 <;> simpa [hc] using hraw
  subst hnz_eq
  exact ⟨by unfold lease.LeaseError.impl.settled; rw [hnz, bind_ok]; rfl, rfl, hne⟩

theorem lease_error_into_settled_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.into_settled err = ok (settledOf err.status err.exposure) :=
  (lease_error_settled_spec err).1

theorem settled_from_lease_error_spec {T : Type _} (err : lease.LeaseError T) :
    lease.SettledCommitError.Insts.CoreConvertFromLeaseError.from err =
      ok (settledOf err.status err.exposure) ∧
    (lease.SettledCommitError.Insts.CoreConvertFromLeaseError T).1 err =
      ok (settledOf err.status err.exposure) :=
  ⟨(lease_error_settled_spec err).1, (lease_error_settled_spec err).1⟩

theorem lease_error_token_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.token err = ok err.token := by
  unfold lease.LeaseError.impl.token
  cases err.token <;> rfl

theorem lease_error_into_token_spec {T : Type _} (err : lease.LeaseError T) :
    lease.LeaseError.impl.into_token err = ok err.token := rfl

/-- Converting `LeaseError<T>` to a bare `UStatusCode` delegates to `status()`, failing closed
to non-retryable `UNKNOWN` whenever exposure is `Uncertain`. -/
theorem lease_error_from_spec {T : Type _} (err : lease.LeaseError T) :
    status.UStatusCode.Insts.CoreConvertFromLeaseError.from err =
      ok (bareStatusOfExposure err.status err.exposure) ∧
    (status.UStatusCode.Insts.CoreConvertFromLeaseError T).1 err =
      ok (bareStatusOfExposure err.status err.exposure) ∧
    (err.exposure = .Uncertain →
      status.UStatusCode.Insts.CoreConvertFromLeaseError.from err = ok (codeOf .Unknown)) := by
  have hmain : status.UStatusCode.Insts.CoreConvertFromLeaseError.from err =
      ok (bareStatusOfExposure err.status err.exposure) :=
    (lease_error_status_spec err).1
  exact ⟨hmain, hmain, fun hu => by rw [hmain, hu]; rfl⟩

/-- No bare-code accessor on `SettledCommitError` or `LeaseError<T>` reports a retryable
status class under `CommitExposure::Uncertain`. -/
theorem uncertain_accessors_never_retryable {T : Type _}
    (e : lease.SettledCommitError) (he : e.exposure = .Uncertain)
    (err : lease.LeaseError T) (herr : err.exposure = .Uncertain) :
    (do let s ← lease.SettledCommitError.impl.status e; status.UStatusCode.impl.is_retryable s) =
      ok false ∧
    (do let nz ← lease.SettledCommitError.impl.nonzero_status e;
        status.NonZeroStatusCode.impl.is_retryable nz) = ok false ∧
    (do let s ← lease.LeaseError.impl.status err; status.UStatusCode.impl.is_retryable s) =
      ok false := by
  refine ⟨?_, ?_, ?_⟩
  · rw [(settled_commit_error_status_spec e).2 he, bind_ok, unknown_not_retryable.1]
  · rw [(settled_commit_error_nonzero_status_spec e).2 he, bind_ok, nonzero_unknown_not_retryable.1]
  · rw [(lease_error_status_spec err).2 herr, bind_ok, unknown_not_retryable.1]

theorem origin_eq_eq (a b : frame.TransportOrigin) :
    frame.TransportOrigin.Insts.CoreCmpPartialEqTransportOrigin.eq a b = ok (decide (a = b)) := rfl

theorem origin_ne_eq (a b : frame.TransportOrigin) :
    core.cmp.PartialEq.ne.trait_default frame.TransportOrigin.Insts.CoreCmpPartialEqTransportOrigin
      a b = ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default,
    origin_eq_eq]
  by_cases h : a = b <;> simp [h]

def rejectTx (o : frame.TransportOrigin) (r : TxReservation) : lease.LeaseError TxReservation :=
  ⟨codeOf .FailedPrecondition, .NotExposed, if r.origin = o then none else some r⟩

def rejectRx (o : frame.TransportOrigin) (r : RxLease) : lease.LeaseError RxLease :=
  ⟨codeOf .FailedPrecondition, .NotExposed, if r.origin = o then none else some r⟩

theorem reject_tx_spec (o : frame.TransportOrigin) (r : TxReservation) :
    lease.LeaseErrorTxReservation.impl.rejected_tx o r = ok (rejectTx o r) := by
  unfold lease.LeaseErrorTxReservation.impl.rejected_tx rejectTx
  simp only [lease.TxReservation.impl.origin, origin_ne_eq, bind_ok]
  by_cases h : r.origin = o
  · simp [h, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq,
      lease_error_consumed_spec, leaseConsumed, refusalStatus, codeOf]
  · simp [h, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq,
      lease_error_returned_spec, refusalStatus, codeOf]

theorem reject_rx_spec (o : frame.TransportOrigin) (r : RxLease) :
    lease.LeaseErrorRxLease.impl.rejected_rx o r = ok (rejectRx o r) := by
  unfold lease.LeaseErrorRxLease.impl.rejected_rx rejectRx
  simp only [lease.RxLease.impl.origin, origin_ne_eq, bind_ok]
  by_cases h : r.origin = o
  · simp [h, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq,
      lease_error_consumed_spec, leaseConsumed, refusalStatus, codeOf]
  · simp [h, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq,
      lease_error_returned_spec, refusalStatus, codeOf]

/-! ## Equality, copies and getters -/

theorem lease_state_eq_eq (a b : LeaseState) :
    LeaseState.Insts.CoreCmpPartialEqLeaseState.eq a b = ok (decide (a = b)) := by
  cases a <;> cases b <;> rfl

theorem lease_state_ne_eq (a b : LeaseState) :
    core.cmp.PartialEq.ne.trait_default LeaseState.Insts.CoreCmpPartialEqLeaseState a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default,
    lease_state_eq_eq]
  cases a <;> cases b <;> simp

theorem route_handle_eq_eq (a b : frame.RouteHandle) :
    frame.RouteHandle.Insts.CoreCmpPartialEqRouteHandle.eq a b = ok (decide (a = b)) := by
  unfold frame.RouteHandle.Insts.CoreCmpPartialEqRouteHandle.eq
  rcases a with ⟨o, i, g⟩; rcases b with ⟨o', i', g'⟩
  simp only [origin_eq_eq, bind_ok, frame.RouteHandle.mk.injEq]
  by_cases h1 : o = o' <;> by_cases h2 : i = i' <;> by_cases h3 : g = g' <;> simp [h1, h2, h3]

theorem route_handle_ne_eq (a b : frame.RouteHandle) :
    core.cmp.PartialEq.ne.trait_default frame.RouteHandle.Insts.CoreCmpPartialEqRouteHandle a b =
      ok (decide (a ≠ b)) := by
  simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default,
    route_handle_eq_eq]
  by_cases h : a = b <;> simp [h]

/-! ## Cell-level helpers -/

/-- The cell that a token names: issued by this table, at `slot`, in state `st` and at generation
`g`. -/
def liveCell {N : Usize} (t : LeaseTable N) (own : Bool) (o : frame.TransportOrigin) (slot : Nat) (g : U64)
    (st : LeaseState) : Option Cell :=
  if own = true ∧ o = t.origin then
    match t.cells.val[slot]? with
    | some c => if c.state = st ∧ c.generation = g then some c else none
    | none => none
  else none

theorem live_eq {N : Usize} (t : LeaseTable N) (own : Bool) (o : frame.TransportOrigin) (slot : U32) (g : U64)
    (st : LeaseState) :
    LeaseTable.impl.live t own o slot g st = ok (liveCell t own o slot.val g st) := by
  unfold LeaseTable.impl.live liveCell
  simp only [origin_ne_eq, lift, bind_ok, array_get_eq, cast_u32_usize, lease_state_eq_eq]
  cases own
  · simp
  by_cases ho : o = t.origin
  · simp only [ho, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
    cases hc : t.cells.val[slot.val]? with
    | none => rfl
    | some c =>
      by_cases h1 : c.state = st <;> by_cases h2 : c.generation = g <;> simp [h1, h2]
  · simp [ho]

theorem liveCell_some {N : Usize} {t : LeaseTable N} {own : Bool} {o : frame.TransportOrigin} {slot : Nat}
    {g : U64} {st : LeaseState} {c : Cell} (h : liveCell t own o slot g st = some c) :
    o = t.origin ∧ t.cells.val[slot]? = some c ∧ c.state = st ∧ c.generation = g := by
  unfold liveCell at h
  split_ifs at h with ho
  split at h
  · rename_i c' hc
    split_ifs at h with hh
    · cases h; exact ⟨ho.2, hc, hh.1, hh.2⟩
  · cases h

/-- A token of another origin is never live. -/
theorem liveCell_foreign {N : Usize} (t : LeaseTable N) {own : Bool} {o : frame.TransportOrigin} (slot : Nat)
    (g : U64) (st : LeaseState) (h : o ≠ t.origin) : liveCell t own o slot g st = none := by
  simp [liveCell, h]

theorem set_opt_none {α} : ∀ (l : List α) (i : Nat), l.set_opt i none = l
  | [], _ => rfl
  | _ :: _, 0 => by simp [List.set_opt]
  | _ :: t, i + 1 => by simp [List.set_opt, set_opt_none t i]

/-- Store a cell: the cell list is `List.set` (no effect out of range); the sequence is kept. -/
theorem store_spec {N : Usize} (t : LeaseTable N) (slot : U32) (c : Cell) :
    ∃ t', LeaseTable.impl.store t slot c = ok t' ∧ t'.cells.val = t.cells.val.set slot.val c ∧
      t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin := by
  unfold LeaseTable.impl.store
  simp only [lift, Array.to_slice_mut, Array.to_slice, bind_ok, cast_u32_usize,
    core.slice.Slice.get_mut, core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq]
  by_cases hb : slot.val < t.cells.val.length
  · simp [List.getElem?_eq_getElem hb, Slice.set_opt, set_opt_some, Array.from_slice]
  · have : t.cells.val.length ≤ slot.val := by omega
    simp [List.getElem?_eq_none this, Slice.set_opt, Array.from_slice, List.set_eq_of_length_le this,
      set_opt_none]

/-! ## Recycling a slot -/

/-- The route of a slot that nobody holds. -/
def noRoute : frame.RouteHandle := ⟨0#u32, 0#u32, 0#u32⟩

theorem no_route_eq : lease.NO_ROUTE = ok noRoute := by
  simp only [lease.NO_ROUTE]; rfl


/-- The physical tag is the low 64 bits of the logical tenure. -/
abbrev cycleSize : Nat := 18446744073709551616

def Recycled (c c' : Cell) : Prop :=
  c'.route = noRoute ∧ c'.capacity = 0#u32 ∧ c'.len = 0#u32 ∧ c'.sequence = 0#u64 ∧
  c'.state = .Free ∧ c'.generation.val = (c.generation.val + 1) % cycleSize

theorem recycled_spec (c : Cell) : ∃ c', lease.recycled c = ok c' ∧ Recycled c c' := by
  unfold lease.recycled
  simp only [lift, no_route_eq, bind_ok]
  refine ⟨_,rfl,rfl,rfl,rfl,rfl,rfl,?_⟩
  simp [cycleSize, U64.size, U64.numBits_def]

theorem Recycled.not_live {c c' : Cell} (h : Recycled c c') :
    c'.state ≠ .Reserved ∧ c'.state ≠ .Ready ∧ c'.state ≠ .Loaned := by
  simp [h.2.2.2.2.1]

/-! ## Scanning loops -/

theorem first_free_loop_unfold {N : Usize} (t : LeaseTable N) (i : Usize) :
    LeaseTable.impl.first_free_loop t i =
      (do let r ← LeaseTable.impl.first_free_loop.body t i
          match r with
          | ControlFlow.cont j => LeaseTable.impl.first_free_loop t j
          | ControlFlow.done x => ok x) := by
  rw [LeaseTable.impl.first_free_loop, loop.eq_1]
  congr 1; funext r; rcases r with j | x <;> rfl

/-- `r` is the first free slot at or after `i`, or `none` when there is none. -/
def FirstFree (l : List Cell) (i : Nat) (r : Option Usize) : Prop :=
  match r with
  | some j => i ≤ j.val ∧ (∃ c, l[j.val]? = some c ∧ c.state = .Free) ∧
      ∀ k c, i ≤ k → k < j.val → l[k]? = some c → c.state ≠ .Free
  | none => ∀ k c, i ≤ k → l[k]? = some c → c.state ≠ .Free

theorem first_free_loop_spec {N : Usize} (t : LeaseTable N) :
    ∀ (m : Nat) (i : Usize), N.val - i.val = m → i.val ≤ N.val →
      ∃ r, LeaseTable.impl.first_free_loop t i = ok r ∧ FirstFree t.cells.val i.val r := by
  intro m
  induction m with
  | zero =>
    intro i hm hle
    rw [first_free_loop_unfold]; unfold LeaseTable.impl.first_free_loop.body
    have h : ¬ i < N := by scalar_tac
    refine ⟨none, by simp [h], ?_⟩
    intro k c hk hc
    have : t.cells.val.length ≤ k := by rw [array_len]; omega
    rw [List.getElem?_eq_none this] at hc; cases hc
  | succ m ih =>
    intro i hm hle
    rw [first_free_loop_unfold]; unfold LeaseTable.impl.first_free_loop.body
    have h : i < N := by scalar_tac
    have hb : i.val < t.cells.val.length := by rw [array_len]; scalar_tac
    have hg : t.cells.val[i.val]? = some (t.cells.val[i.val]'hb) := List.getElem?_eq_getElem hb
    simp only [h, ↓reduceIte, lift, bind_ok, array_get_eq, hg, lease_state_eq_eq]
    by_cases hf : (t.cells.val[i.val]'hb).state = .Free
    · refine ⟨some i, by simp [hf], le_refl _, ⟨_, hg, hf⟩, ?_⟩
      intro k c hk hk2; omega
    · have hadd := Usize.checked_add_bv_spec i 1#usize
      cases hc : Usize.checked_add i 1#usize with
      | none => rw [hc] at hadd; simp only at hadd; scalar_tac
      | some j =>
        rw [hc] at hadd
        obtain ⟨_, hj, _⟩ := hadd
        have hj' : j.val = i.val + 1 := by simpa using hj
        obtain ⟨r, hr, hp⟩ := ih j (by omega) (by omega)
        refine ⟨r, by simp [hf, hr], ?_⟩
        cases r with
        | none =>
          intro k c hk hkc
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hkc; cases hkc; exact hf
          · exact hp k c (by omega) hkc
        | some jj =>
          obtain ⟨h1, h2, h3⟩ := hp
          refine ⟨by omega, h2, ?_⟩
          intro k c hk hk2 hkc
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hkc; cases hkc; exact hf
          · exact h3 k c (by omega) hk2 hkc

theorem first_free_spec {N : Usize} (t : LeaseTable N) :
    ∃ r, LeaseTable.impl.first_free t = ok r ∧ FirstFree t.cells.val 0 r := by
  obtain ⟨r, hr, hp⟩ := first_free_loop_spec t _ 0#usize rfl (by simp)
  exact ⟨r, hr, by simpa using hp⟩

/-! ## Reservation -/

/-- The cell a reservation writes into a free cell `c`. -/
def reservedCell (c : Cell) (route : frame.RouteHandle) (capacity : U32) : Cell :=
  { c with state := .Reserved, route := route, capacity := capacity, len := 0#u32,
           sequence := 0#u64 }

theorem getElem?_lt {α} {l : List α} {i : Nat} {x : α} (h : l[i]? = some x) : i < l.length :=
  (List.getElem?_eq_some_iff.mp h).1

theorem getElem?_val {α} {l : List α} {i : Nat} {x : α} (h : l[i]? = some x) :
    l[i]'(getElem?_lt h) = x :=
  (List.getElem?_eq_some_iff.mp h).2

/-- `reserve` claims the first free slot at its current generation, or refuses with the table
unchanged: `ResourceExhausted` when no slot is free, `OutOfRange` when the first free slot does
not fit a `u32` index. -/
theorem reserve_spec {N : Usize} (t : LeaseTable N) (route : frame.RouteHandle) (capacity : U32) :
    ∃ r t', LeaseTable.impl.reserve t route capacity = ok (r, t') ∧
      match r with
      | .Ok res => ∃ c, t.cells.val[res.slot.val]? = some c ∧ c.state = .Free ∧
          (∀ k c', k < res.slot.val → t.cells.val[k]? = some c' → c'.state ≠ .Free) ∧
          res.origin = t.origin ∧ res.generation = c.generation ∧ res.is_local = true ∧ res.capacity = capacity ∧
          t'.cells.val = t.cells.val.set res.slot.val (reservedCell c route capacity) ∧
          t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin
      | .Err e => t' = t ∧
          ((e = codeOf .ResourceExhausted ∧
            ∀ (k : Nat) (c : Cell), t.cells.val[k]? = some c → c.state ≠ .Free) ∨
           (e = codeOf .OutOfRange ∧ 4294967295 < N.val)) := by
  unfold LeaseTable.impl.reserve
  obtain ⟨o, ho, hp⟩ := first_free_spec t
  rw [ho, bind_ok]
  cases o with
  | none =>
    refine ⟨.Err (codeOf .ResourceExhausted), t, by simp [from_code_eq], rfl,
      Or.inl ⟨rfl, fun k c hc => hp k c (Nat.zero_le _) hc⟩⟩
  | some j =>
    obtain ⟨-, ⟨c, hc, hfree⟩, hfirst⟩ := hp
    have hb : j.val < t.cells.val.length := getElem?_lt hc
    have hN : j.val < N.val := by rwa [array_len] at hb
    by_cases hj : 4294967295 < j.val
    · refine ⟨.Err (codeOf .OutOfRange), t,
        by simp [usize_to_u32_of_gt j hj, from_code_eq], rfl, Or.inr ⟨rfl, by omega⟩⟩
    · have hj' : j.val ≤ 4294967295 := by omega
      have hcast := cast_usize_u32 j hj'
      obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t (UScalar.cast .U32 j) (reservedCell c route capacity)
      refine ⟨.Ok { is_local := true, origin := t.origin, slot := UScalar.cast .U32 j, generation := c.generation, capacity := capacity }, t',
        ?_, c, ?_, hfree, ?_, rfl, rfl, rfl, rfl, ?_, hseq, horig⟩
      · simp only [reservedCell] at ht'
        simp only [usize_to_u32_of_le j hj', lift, bind_ok, array_get_eq, hc, ht', horig]
      · simp only [hcast]; exact hc
      · intro k c' hk hkc; simp only [hcast] at hk; exact hfirst k c' (Nat.zero_le _) hk hkc
      · rw [hcells, hcast]

/-! ## Handle checks and transitions -/

/-- Capacity is part of a TX grant. The underlying key alone also names RX loans. -/
def liveTx {N : Usize} (t : LeaseTable N) (res : TxReservation) : Option Cell :=
  match liveCell t res.is_local res.origin res.slot.val res.generation .Reserved with
  | some c => if res.capacity = c.capacity then some c else none
  | none => none

theorem live_tx_eq {N : Usize} (t : LeaseTable N) (res : TxReservation) :
    LeaseTable.impl.live_tx t res = ok (liveTx t res) := by
  unfold LeaseTable.impl.live_tx liveTx
  rw [live_eq, bind_ok]
  cases liveCell t res.is_local res.origin res.slot.val res.generation .Reserved with
  | none => rfl
  | some c => by_cases h : res.capacity = c.capacity <;> simp [h]

theorem liveTx_some {N : Usize} {t : LeaseTable N} {res : TxReservation} {c : Cell}
    (h : liveTx t res = some c) :
    liveCell t res.is_local res.origin res.slot.val res.generation .Reserved = some c ∧
      res.capacity = c.capacity := by
  unfold liveTx at h
  cases he : liveCell t res.is_local res.origin res.slot.val res.generation .Reserved with
  | none => rw [he] at h; cases h
  | some x =>
    rw [he] at h
    by_cases hc : res.capacity = x.capacity
    · simp [hc] at h
      subst x
      exact ⟨rfl,hc⟩
    · simp [hc] at h

theorem reserved_spec {N : Usize} (t : LeaseTable N) (res : TxReservation) :
    LeaseTable.impl.reserved t res =
      ok (match liveTx t res with
          | some c => .Ok (c.route, c.capacity)
          | none => .Err (codeOf .FailedPrecondition)) := by
  unfold LeaseTable.impl.reserved
  rw [live_tx_eq]
  cases liveTx t res <;> simp [refused_eq]

theorem ready_len_spec {N : Usize} (t : LeaseTable N) (loan : RxLease) :
    LeaseTable.impl.ready_len t loan =
      ok (match liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | some c => .Ok c.len
          | none => .Err (codeOf .FailedPrecondition)) := by
  unfold LeaseTable.impl.ready_len
  rw [live_eq]
  cases liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned <;> simp [refused_eq]

/-- `abort`: a live reservation's slot is recycled; a stale or foreign one is refused with the
table unchanged. -/
theorem abort_spec {N : Usize} (t : LeaseTable N) (res : TxReservation) :
    ∃ r t', LeaseTable.impl.abort t res = ok (r, t') ∧
      match liveTx t res with
      | none => r = .Err (rejectTx t.origin res) ∧ t' = t
      | some c => r = .Ok () ∧ ∃ c', Recycled c c' ∧
          t'.cells.val = t.cells.val.set res.slot.val c' ∧ t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin := by
  unfold LeaseTable.impl.abort
  rw [live_tx_eq]
  cases h : liveTx t res with
  | none => exact ⟨_, _, by simp [reject_tx_spec], rfl, rfl⟩
  | some c =>
    obtain ⟨c', hc', hr⟩ := recycled_spec c
    obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t res.slot c'
    exact ⟨_, _, by simp [hc', ht'], rfl, c', hr, hcells, hseq, horig⟩

/-- `release`: a live loan's slot is recycled; a stale or foreign one is refused with the table
unchanged. -/
theorem release_spec {N : Usize} (t : LeaseTable N) (loan : RxLease) :
    ∃ r t', LeaseTable.impl.release t loan = ok (r, t') ∧
      match liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (rejectRx t.origin loan) ∧ t' = t
      | some c => r = .Ok () ∧ ∃ c', Recycled c c' ∧
          t'.cells.val = t.cells.val.set loan.slot.val c' ∧ t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin := by
  unfold LeaseTable.impl.release
  rw [live_eq]
  cases h : liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨_, _, by simp [reject_rx_spec], rfl, rfl⟩
  | some c =>
    obtain ⟨c', hc', hr⟩ := recycled_spec c
    obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t loan.slot c'
    exact ⟨_, _, by simp [hc', ht'], rfl, c', hr, hcells, hseq, horig⟩

/-- `unloan`: a live loan's slot is `Ready` again with every other field (sequence included)
kept; a stale or foreign loan is refused with the table unchanged. -/
theorem unloan_spec {N : Usize} (t : LeaseTable N) (loan : RxLease) :
    ∃ r t', LeaseTable.impl.unloan t loan = ok (r, t') ∧
      match liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (rejectRx t.origin loan) ∧ t' = t
      | some c => r = .Ok () ∧ t'.cells.val = t.cells.val.set loan.slot.val { c with state := .Ready } ∧
          t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin := by
  unfold LeaseTable.impl.unloan
  rw [live_eq]
  cases h : liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨_, _, by simp [reject_rx_spec], rfl, rfl⟩
  | some c =>
    obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t loan.slot { c with state := .Ready }
    exact ⟨_, _, by simp [ht'], rfl, hcells, hseq, horig⟩

/-- `commit`: a live reservation whose length fits becomes `Ready` with the table's next
sequence, which then advances by one. A longer payload (`InvalidArgument`) or a spent sequence
(`ResourceExhausted`) recycles the slot: the reservation is consumed either way. A stale or
foreign reservation is refused with the table unchanged. -/
theorem commit_spec {N : Usize} (t : LeaseTable N) (res : TxReservation) (len : U32) :
    ∃ r t', LeaseTable.impl.commit t res len = ok (r, t') ∧
      match liveTx t res with
      | none => r = .Err (rejectTx t.origin res) ∧ t' = t
      | some c =>
        if c.capacity.val < len.val then
          r = .Err (leaseConsumed (codeOf .InvalidArgument)) ∧ ∃ c', Recycled c c' ∧
            t'.cells.val = t.cells.val.set res.slot.val c' ∧ t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin
        else if t.next_sequence.val = U64.max then
          r = .Err (leaseConsumed (codeOf .ResourceExhausted)) ∧ ∃ c', Recycled c c' ∧
            t'.cells.val = t.cells.val.set res.slot.val c' ∧ t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin
        else
          r = .Ok () ∧
            t'.cells.val = t.cells.val.set res.slot.val
              { c with state := .Ready, len := len, sequence := t.next_sequence } ∧
            t'.next_sequence.val = t.next_sequence.val + 1 ∧ t'.origin = t.origin := by
  unfold LeaseTable.impl.commit
  rw [live_tx_eq]
  cases h : liveTx t res with
  | none => exact ⟨_, _, by simp [reject_tx_spec], rfl, rfl⟩
  | some c =>
    simp only [bind_ok]
    by_cases hl : c.capacity.val < len.val
    · have hgt : len > c.capacity := by scalar_tac
      obtain ⟨c', hc', hr⟩ := recycled_spec c
      obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t res.slot c'
      refine ⟨.Err (leaseConsumed (codeOf .InvalidArgument)), t', by simp [hgt, hc', ht', from_code_eq, lease_error_consumed_spec], ?_⟩
      simp only [hl, ↓reduceIte]
      exact ⟨trivial, c', hr, hcells, hseq, horig⟩
    · have hgt : ¬ len > c.capacity := by scalar_tac
      have hadd := U64.checked_add_bv_spec t.next_sequence 1#u64
      cases hs : U64.checked_add t.next_sequence 1#u64 with
      | none =>
        rw [hs] at hadd; simp only at hadd
        have hmax : t.next_sequence.val = U64.max := by
          have := t.next_sequence.hBounds; scalar_tac
        obtain ⟨c', hc', hr⟩ := recycled_spec c
        obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t res.slot c'
        refine ⟨.Err (leaseConsumed (codeOf .ResourceExhausted)), t', by simp [hgt, lift, hc', ht', from_code_eq, lease_error_consumed_spec], ?_⟩
        simp only [hl, ↓reduceIte, hmax]
        exact ⟨trivial, c', hr, hcells, hseq, horig⟩
      | some z =>
        rw [hs] at hadd
        obtain ⟨hz1, hz2, _⟩ := hadd
        have hne : t.next_sequence.val ≠ U64.max := by scalar_tac
        obtain ⟨t', ht', hcells, hseq, horig⟩ :=
          store_spec t res.slot { c with state := .Ready, len := len, sequence := t.next_sequence }
        refine ⟨.Ok (), { t' with next_sequence := z }, by simp [hgt, lift, ht'], ?_⟩
        simp only [hl, ↓reduceIte, hne]
        exact ⟨trivial, hcells, by simpa using hz2, horig⟩

/-! ## Receiving: the oldest ready slot of a route below a drain mark -/

/-- A cell a receiver of `route` may take under drain mark `mark`. -/
def Eligible (c : Cell) (route : frame.RouteHandle) (mark : U64) : Prop :=
  c.state = .Ready ∧ c.route = route ∧ c.sequence.val < mark.val

instance (c : Cell) (route : frame.RouteHandle) (mark : U64) : Decidable (Eligible c route mark) := by
  unfold Eligible; infer_instance

/-- The sequence of an eligible cell, else the `NONE_READY` sentinel `U64.max`. -/
def readySeq (c : Cell) (route : frame.RouteHandle) (mark : U64) : Nat :=
  if Eligible c route mark then c.sequence.val else U64.max

theorem none_ready_val : lease.NONE_READY.val = U64.max := by
  simp [lease.NONE_READY, U64.max, U64.numBits_def]

theorem ready_sequence_spec (c : Cell) (route : frame.RouteHandle) (mark : U64) :
    ∃ r, lease.ready_sequence c route mark = ok r ∧ r.val = readySeq c route mark := by
  unfold lease.ready_sequence readySeq Eligible
  simp only [lease_state_ne_eq, route_handle_ne_eq, bind_ok]
  by_cases h1 : c.state = .Ready
  · by_cases h2 : c.route = route
    · by_cases h3 : c.sequence.val < mark.val
      · have : ¬ c.sequence ≥ mark := by scalar_tac
        simp [h1, h2, h3, this]
      · have : c.sequence ≥ mark := by scalar_tac
        simp [h1, h2, h3, this, none_ready_val]
    · simp [h1, h2, none_ready_val]
  · simp [h1, none_ready_val]

theorem readySeq_le_max (c : Cell) (route : frame.RouteHandle) (mark : U64) : readySeq c route mark ≤ U64.max := by
  unfold readySeq; split_ifs
  · have := c.sequence.hBounds; scalar_tac
  · exact le_refl _

theorem readySeq_lt_max {c : Cell} {route : frame.RouteHandle} {mark : U64} :
    readySeq c route mark < U64.max ↔ Eligible c route mark := by
  unfold readySeq
  constructor
  · intro h; split_ifs at h with he
    · exact he
    · omega
  · intro he; simp only [he, ↓reduceIte]
    have := mark.hBounds; unfold Eligible at he; scalar_tac

/-- Loop invariant of the single-pass `oldest_ready` scan after inspecting indices `0 .. i`. -/
def BestSoFar (l : List Cell) (route : frame.RouteHandle) (mark : U64) (i : Nat)
    (bestSeq : U64) (bestIdx : Option Usize) : Prop :=
  match bestIdx with
  | none => bestSeq = lease.NONE_READY ∧
      ∀ k c, k < i → l[k]? = some c → ¬ Eligible c route mark
  | some j => j.val < i ∧ ∃ c, l[j.val]? = some c ∧ Eligible c route mark ∧
      c.sequence = bestSeq ∧
      ∀ k c', k < i → l[k]? = some c' → Eligible c' route mark → bestSeq.val ≤ c'.sequence.val

theorem oldest_ready_loop_unfold {N : Usize} (t : LeaseTable N) (route : frame.RouteHandle)
    (mark bestSeq : U64) (bestIdx : Option Usize) (i : Usize) :
    LeaseTable.impl.oldest_ready_loop t route mark bestSeq bestIdx i =
      (do let r ← LeaseTable.impl.oldest_ready_loop.body t route mark bestSeq bestIdx i
          match r with
          | ControlFlow.cont (b, idx, j) => LeaseTable.impl.oldest_ready_loop t route mark b idx j
          | ControlFlow.done x => ok x) := by
  rw [LeaseTable.impl.oldest_ready_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨b, idx, j⟩ | x <;> rfl

/-- `oldest_ready`: the index of an eligible cell whose sequence is minimal among eligible
cells, or `none` when no cell is eligible (computed in a single `O(N)` pass). -/
def Oldest (l : List Cell) (route : frame.RouteHandle) (mark : U64) (r : Option Usize) : Prop :=
  match r with
  | some j => ∃ c, l[j.val]? = some c ∧ Eligible c route mark ∧
      ∀ (k : Nat) (c' : Cell), l[k]? = some c' → Eligible c' route mark →
        c.sequence.val ≤ c'.sequence.val
  | none => ∀ (k : Nat) (c : Cell), l[k]? = some c → ¬ Eligible c route mark

theorem oldest_ready_loop_spec {N : Usize} (t : LeaseTable N) (route : frame.RouteHandle) (mark : U64) :
    ∀ (m : Nat) (bestSeq : U64) (bestIdx : Option Usize) (i : Usize),
      N.val - i.val = m → i.val ≤ N.val →
      BestSoFar t.cells.val route mark i.val bestSeq bestIdx →
      ∃ r, LeaseTable.impl.oldest_ready_loop t route mark bestSeq bestIdx i = ok r ∧
        Oldest t.cells.val route mark r := by
  intro m
  induction m with
  | zero =>
    intro bestSeq bestIdx i hm hle hinv
    rw [oldest_ready_loop_unfold]; unfold LeaseTable.impl.oldest_ready_loop.body
    have h : ¬ i < N := by scalar_tac
    have hiN : i.val = N.val := by omega
    refine ⟨bestIdx, by simp [h], ?_⟩
    cases bestIdx with
    | none =>
      intro k c hk
      have hlt : k < i.val := by have := getElem?_lt hk; rw [array_len] at this; omega
      exact hinv.2 k c hlt hk
    | some j =>
      obtain ⟨-, c, hc, he, hseq, hmin⟩ := hinv
      refine ⟨c, hc, he, ?_⟩
      intro k c' hk he'
      have hlt : k < i.val := by have := getElem?_lt hk; rw [array_len] at this; omega
      rw [hseq]; exact hmin k c' hlt hk he'
  | succ m ih =>
    intro bestSeq bestIdx i hm hle hinv
    rw [oldest_ready_loop_unfold]; unfold LeaseTable.impl.oldest_ready_loop.body
    have h : i < N := by scalar_tac
    have hb : i.val < t.cells.val.length := by rw [array_len]; scalar_tac
    have hg : t.cells.val[i.val]? = some (t.cells.val[i.val]'hb) := List.getElem?_eq_getElem hb
    obtain ⟨sq, hsq, hsqv⟩ := ready_sequence_spec (t.cells.val[i.val]'hb) route mark
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    by_cases hlt : sq < bestSeq
    · have hlt' : sq.val < bestSeq.val := by scalar_tac
      have hsq_lt_max : readySeq (t.cells.val[i.val]'hb) route mark < U64.max := by
        have := bestSeq.hBounds; rw [← hsqv]; scalar_tac
      have he_i : Eligible (t.cells.val[i.val]'hb) route mark := readySeq_lt_max.mp hsq_lt_max
      have hseq_i : (t.cells.val[i.val]'hb).sequence = sq := by
        apply UScalar.eq_of_val_eq
        rw [hsqv]; unfold readySeq; simp [he_i]
      have hinv' : BestSoFar t.cells.val route mark
          (core.num.Usize.wrapping_add i 1#usize).val sq (some i) := by
        rw [hw]
        refine ⟨by omega, t.cells.val[i.val]'hb, hg, he_i, hseq_i, ?_⟩
        intro k c' hk hkc he'
        by_cases hki : k = i.val
        · subst hki; rw [hg] at hkc; cases hkc; rw [hseq_i]
        · cases bestIdx with
          | none => exact absurd he' (hinv.2 k c' (by omega) hkc)
          | some _ =>
            have hle' := hinv.2.choose_spec.2.2.2 k c' (by omega) hkc he'
            omega
      obtain ⟨r, hr, hp⟩ := ih sq (some i) (core.num.Usize.wrapping_add i 1#usize)
        (by omega) (by omega) hinv'
      exact ⟨r, by simp [h, lift, hg, hsq, hlt', hr], hp⟩
    · have hge : bestSeq.val ≤ sq.val := by scalar_tac
      have hinv' : BestSoFar t.cells.val route mark
          (core.num.Usize.wrapping_add i 1#usize).val bestSeq bestIdx := by
        rw [hw]
        cases bestIdx with
        | none =>
          refine ⟨hinv.1, ?_⟩
          intro k c' hk hkc
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hkc; cases hkc
            intro he'
            have hltm := readySeq_lt_max.mpr he'
            have hmax : bestSeq.val = U64.max := by rw [hinv.1, none_ready_val]
            omega
          · exact hinv.2 k c' (by omega) hkc
        | some j =>
          obtain ⟨hj, c, hc, he, hseq, hmin⟩ := hinv
          refine ⟨by omega, c, hc, he, hseq, ?_⟩
          intro k c' hk hkc he'
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hkc; cases hkc
            have hsq_eq : sq.val = (t.cells.val[i.val]'hb).sequence.val := by
              rw [hsqv]; unfold readySeq; simp [he']
            omega
          · exact hmin k c' (by omega) hkc he'
      obtain ⟨r, hr, hp⟩ := ih bestSeq bestIdx (core.num.Usize.wrapping_add i 1#usize)
        (by omega) (by omega) hinv'
      exact ⟨r, by simp [h, lift, hg, hsq, show ¬ sq.val < bestSeq.val by omega, hr], hp⟩

theorem oldest_ready_spec {N : Usize} (t : LeaseTable N) (route : frame.RouteHandle) (mark : U64) :
    ∃ r, LeaseTable.impl.oldest_ready t route mark = ok r ∧ Oldest t.cells.val route mark r := by
  exact oldest_ready_loop_spec t route mark _ lease.NONE_READY none 0#usize rfl (by simp)
    ⟨rfl, fun _ _ hk => by scalar_tac⟩

/-- `take_ready` loans the oldest eligible cell of the route (state `Loaned`, everything else
kept), or returns `none` with the table unchanged when no cell is eligible (or, only for tables
of more than `2^32` slots, when that cell's index does not fit a `u32`). -/
theorem take_ready_spec {N : Usize} (t : LeaseTable N) (route : frame.RouteHandle) (mark : U64) :
    ∃ r t', LeaseTable.impl.take_ready t route mark = ok (r, t') ∧
      t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin ∧
      match r with
      | none => t' = t ∧
          ((∀ (k : Nat) (c : Cell), t.cells.val[k]? = some c → ¬ Eligible c route mark) ∨
           4294967296 < N.val)
      | some l => ∃ c, t.cells.val[l.slot.val]? = some c ∧ Eligible c route mark ∧
          l.origin = t.origin ∧ l.generation = c.generation ∧ l.is_local = true ∧
          (∀ (k : Nat) (c' : Cell), t.cells.val[k]? = some c' → Eligible c' route mark →
            c.sequence.val ≤ c'.sequence.val) ∧
          t'.cells.val = t.cells.val.set l.slot.val { c with state := .Loaned } := by
  unfold LeaseTable.impl.take_ready
  obtain ⟨o, ho, hp⟩ := oldest_ready_spec t route mark
  rw [ho, bind_ok]
  cases o with
  | none => exact ⟨none, t, by simp, rfl, rfl, rfl, Or.inl (by simpa [Oldest] using hp)⟩
  | some j =>
    obtain ⟨c, hc, he, hmin⟩ := hp
    have hb : j.val < t.cells.val.length := getElem?_lt hc
    by_cases hj : 4294967295 < j.val
    · refine ⟨none, t, by simp [usize_to_u32_of_gt j hj], rfl, rfl, rfl, Or.inr ?_⟩
      rw [array_len] at hb; omega
    · have hj' : j.val ≤ 4294967295 := by omega
      have hcast := cast_usize_u32 j hj'
      obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t (UScalar.cast .U32 j) { c with state := .Loaned }
      refine ⟨some { is_local := true, origin := t.origin, slot := UScalar.cast .U32 j, generation := c.generation }, t', ?_,
        hseq, horig, c, ?_, he, rfl, rfl, rfl, hmin, ?_⟩
      · simp only [usize_to_u32_of_le j hj', lift, bind_ok, array_get_eq, hc]
        simp [ht', horig]
      · simp only [hcast]; exact hc
      · rw [hcells, hcast]

/-! ## Queries, construction, copies -/

theorem free_slots_loop_unfold {N : Usize} (t : LeaseTable N) (count i : Usize) :
    LeaseTable.impl.free_slots_loop t count i =
      (do let r ← LeaseTable.impl.free_slots_loop.body t count i
          match r with
          | ControlFlow.cont (c, j) => LeaseTable.impl.free_slots_loop t c j
          | ControlFlow.done x => ok x) := by
  rw [LeaseTable.impl.free_slots_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨c, j⟩ | x <;> rfl

/-- The number of free cells. -/
def freeCount (l : List Cell) : Nat := l.countP (fun c => c.state = .Free)

theorem free_slots_loop_spec {N : Usize} (t : LeaseTable N) :
    ∀ (m : Nat) (count i : Usize), N.val - i.val = m → i.val ≤ N.val →
      count.val ≤ i.val →
      ∃ r, LeaseTable.impl.free_slots_loop t count i = ok r ∧
        r.val = count.val + freeCount (t.cells.val.drop i.val) := by
  intro m
  induction m with
  | zero =>
    intro count i hm hle _
    rw [free_slots_loop_unfold]; unfold LeaseTable.impl.free_slots_loop.body
    have h : ¬ i < N := by scalar_tac
    have hd : t.cells.val.drop i.val = [] := by
      apply List.drop_eq_nil_of_le; rw [array_len]; omega
    exact ⟨count, by simp [h], by rw [hd]; rfl⟩
  | succ m ih =>
    intro count i hm hle hci
    rw [free_slots_loop_unfold]; unfold LeaseTable.impl.free_slots_loop.body
    have h : i < N := by scalar_tac
    have hb : i.val < t.cells.val.length := by rw [array_len]; scalar_tac
    have hg : t.cells.val[i.val]? = some (t.cells.val[i.val]'hb) := List.getElem?_eq_getElem hb
    have hdrop : t.cells.val.drop i.val = t.cells.val[i.val]'hb :: t.cells.val.drop (i.val + 1) :=
      List.drop_eq_getElem_cons hb
    have hNmax : N.val ≤ Usize.max := by scalar_tac
    have hfc : freeCount (t.cells.val.drop i.val) = freeCount (t.cells.val.drop (i.val + 1)) +
        (if (t.cells.val[i.val]'hb).state = .Free then 1 else 0) := by
      rw [hdrop]; simp only [freeCount, List.countP_cons]; split_ifs <;> simp_all
    have hi1 := Usize.checked_add_bv_spec i 1#usize
    cases hc1 : Usize.checked_add i 1#usize with
    | none => rw [hc1] at hi1; simp only at hi1; scalar_tac
    | some j =>
      rw [hc1] at hi1
      obtain ⟨_, hj, _⟩ := hi1
      have hj' : j.val = i.val + 1 := by simpa using hj
      by_cases hf : (t.cells.val[i.val]'hb).state = .Free
      · have hc0 := Usize.checked_add_bv_spec count 1#usize
        cases hc2 : Usize.checked_add count 1#usize with
        | none => rw [hc2] at hc0; simp only at hc0; scalar_tac
        | some k =>
          rw [hc2] at hc0
          obtain ⟨_, hk, _⟩ := hc0
          have hk' : k.val = count.val + 1 := by simpa using hk
          obtain ⟨r, hr, hp⟩ := ih k j (by omega) (by omega) (by omega)
          refine ⟨r, by simp [h, lift, hg, lease_state_eq_eq, hf, hr], ?_⟩
          rw [hp, hk', hj', hfc]; simp [hf]; omega
      · obtain ⟨r, hr, hp⟩ := ih count j (by omega) (by omega) (by omega)
        refine ⟨r, by simp [h, lift, hg, lease_state_eq_eq, hf, hr], ?_⟩
        rw [hp, hj', hfc]; simp [hf]

theorem free_slots_spec {N : Usize} (t : LeaseTable N) :
    ∃ r, LeaseTable.impl.free_slots t = ok r ∧ r.val = freeCount t.cells.val := by
  obtain ⟨r, hr, hp⟩ := free_slots_loop_spec t _ 0#usize 0#usize rfl (by simp) (by simp)
  exact ⟨r, hr, by simpa using hp⟩

theorem state_spec {N : Usize} (t : LeaseTable N) (slot : Usize) :
    LeaseTable.impl.state t slot = ok ((t.cells.val[slot.val]?).map Cell.state) := by
  unfold LeaseTable.impl.state
  simp only [lift, bind_ok, array_get_eq]
  cases t.cells.val[slot.val]? <;> rfl

theorem drain_mark_spec {N : Usize} (t : LeaseTable N) :
    LeaseTable.impl.drain_mark t = ok t.next_sequence := rfl

theorem table_origin_spec {N : Usize} (t : LeaseTable N) :
    LeaseTable.impl.origin t = ok t.origin := rfl

/-- A cell that was never used. -/
def freshCell : Cell := ⟨.Free, 0#u64, noRoute, 0#u32, 0#u32, 0#u64⟩

theorem fresh_eq : lease.FRESH = ok freshCell := by
  simp only [lease.FRESH, no_route_eq, bind_ok]; rfl

/-- A new table: `N` free cells at generation zero and sequence zero, with the given origin. -/
theorem new_spec (N : Usize) (o : frame.TransportOrigin) :
    ∃ t, LeaseTable.impl.new N o = ok t ∧ t.origin = o ∧ t.next_sequence = 0#u64 ∧
      t.cells.val = List.replicate N.val freshCell ∧ freeCount t.cells.val = N.val := by
  refine ⟨_, by simp only [LeaseTable.impl.new, fresh_eq, bind_ok]; rfl, rfl, rfl,
    by simp [Array.repeat], ?_⟩
  simp [Array.repeat, freeCount, List.countP_replicate, freshCell]

/-- `discard` empties exactly a slot that is `Ready` on the given route, and reports whether it
did. A slot that a sender or receiver holds is never touched. -/
theorem discard_spec {N : Usize} (t : LeaseTable N) (slot : U32) (route : frame.RouteHandle) :
    ∃ r t', LeaseTable.impl.discard t slot route = ok (r, t') ∧
      t'.next_sequence = t.next_sequence ∧ t'.origin = t.origin ∧
      match t.cells.val[slot.val]? with
      | some c => if c.state = .Ready ∧ c.route = route then
            r = true ∧ ∃ c', Recycled c c' ∧ t'.cells.val = t.cells.val.set slot.val c'
          else r = false ∧ t' = t
      | none => r = false ∧ t' = t := by
  unfold LeaseTable.impl.discard
  simp only [lift, bind_ok, array_get_eq, cast_u32_usize]
  cases hc : t.cells.val[slot.val]? with
  | none => exact ⟨_, _, rfl, rfl, rfl, rfl, rfl⟩
  | some c =>
    simp only [lease_state_eq_eq, bind_ok]
    by_cases h1 : c.state = .Ready
    · simp only [h1, decide_true, ↓reduceIte, route_handle_eq_eq, bind_ok, true_and]
      by_cases h2 : c.route = route
      · obtain ⟨c', hc', hr⟩ := recycled_spec c
        obtain ⟨t', ht', hcells, hseq, horig⟩ := store_spec t slot c'
        exact ⟨true, t', by simp [h2, hc', ht'], hseq, horig, by simp [h2]; exact ⟨c', hr, hcells⟩⟩
      · exact ⟨false, t, by simp [h2], rfl, rfl, by simp [h2]⟩
    · exact ⟨false, t, by simp [h1], rfl, rfl, by simp [h1]⟩

theorem lease_state_clone_spec (s : LeaseState) :
    LeaseState.Insts.CoreCloneClone.clone s = ok s := rfl

theorem cell_clone_spec (c : Cell) : Cell.Insts.CoreCloneClone.clone c = ok c := rfl

theorem tx_issue_spec (o : frame.TransportOrigin) (s : U32) (g : U64) (c : U32) :
    TxReservation.impl.issue o s g c = ok ⟨false, o, s, g, c⟩ := rfl
theorem tx_origin_spec (r : TxReservation) : TxReservation.impl.origin r = ok r.origin := rfl
theorem tx_slot_spec (r : TxReservation) : TxReservation.impl.slot r = ok r.slot := rfl
theorem tx_generation_spec (r : TxReservation) : TxReservation.impl.generation r = ok r.generation := rfl
theorem tx_capacity_spec (r : TxReservation) : TxReservation.impl.capacity r = ok r.capacity := rfl
theorem rx_issue_spec (o : frame.TransportOrigin) (s : U32) (g : U64) :
    RxLease.impl.issue o s g = ok ⟨false, o, s, g⟩ := rfl
theorem rx_origin_spec (l : RxLease) : RxLease.impl.origin l = ok l.origin := rfl
theorem rx_slot_spec (l : RxLease) : RxLease.impl.slot l = ok l.slot := rfl
theorem rx_generation_spec (l : RxLease) : RxLease.impl.generation l = ok l.generation := rfl

/-! ## Custody laws -/

/-- A recycled cell is never live for any handle. -/
theorem liveCell_set_recycled {N : Usize} (t t' : LeaseTable N) (slot : Nat) {c c' : Cell}
    (hr : Recycled c c') (hcells : t'.cells.val = t.cells.val.set slot c') (own : Bool) (o : frame.TransportOrigin)
    (g : U64) (st : LeaseState)
    (hst : st = .Reserved ∨ st = .Ready ∨ st = .Loaned) :
    liveCell t' own o slot g st = none := by
  unfold liveCell
  rw [hcells]
  split_ifs with ho
  swap
  · rfl
  by_cases hb : slot < t.cells.val.length
  · rw [List.getElem?_set_self hb]
    have := hr.not_live
    simp only
    split_ifs with h
    · exfalso; rcases hst with rfl | rfl | rfl <;> simp_all
    · rfl
  · rw [List.getElem?_eq_none (by rw [List.length_set]; omega)]

/-- A mismatched capacity leaves even the next sequence and all credit unchanged. -/
theorem capacity_refused {N : Usize} (t : LeaseTable N) (res : TxReservation) (len : U32)
    {c : Cell} (found : liveCell t res.is_local res.origin res.slot.val res.generation .Reserved = some c)
    (bad : res.capacity ≠ c.capacity) :
    LeaseTable.impl.reserved t res = ok (.Err (codeOf .FailedPrecondition)) ∧
    LeaseTable.impl.commit t res len = ok (.Err (rejectTx t.origin res), t) ∧
    LeaseTable.impl.abort t res = ok (.Err (rejectTx t.origin res), t) := by
  have hd : liveTx t res = none := by simp [liveTx,found,bad]
  simp [LeaseTable.impl.commit, LeaseTable.impl.abort, reserved_spec, live_tx_eq, hd, reject_tx_spec]

/-- **A token of another origin is refused by every operation, and the table does not change**, even
when its slot and generation match. So two fresh tables never accept each other's tokens. -/
theorem foreign_reservation_refused {N : Usize} (t : LeaseTable N) (res : TxReservation) (len : U32)
    (h : res.origin ≠ t.origin) :
    LeaseTable.impl.reserved t res = ok (.Err (codeOf .FailedPrecondition)) ∧
    LeaseTable.impl.commit t res len = ok (.Err (rejectTx t.origin res), t) ∧
    LeaseTable.impl.abort t res = ok (.Err (rejectTx t.origin res), t) := by
  have hd : liveTx t res = none := by
    simp [liveTx, liveCell_foreign t (own := res.is_local) res.slot.val res.generation .Reserved h]
  refine ⟨by rw [reserved_spec, hd], ?_, ?_⟩
  · obtain ⟨r, t', h1, h2⟩ := commit_spec t res len
    rw [hd] at h2; rw [h1, h2.1, h2.2]
  · obtain ⟨r, t', h1, h2⟩ := abort_spec t res
    rw [hd] at h2; rw [h1, h2.1, h2.2]

theorem foreign_loan_refused {N : Usize} (t : LeaseTable N) (loan : RxLease)
    (h : loan.origin ≠ t.origin) :
    LeaseTable.impl.ready_len t loan = ok (.Err (codeOf .FailedPrecondition)) ∧
    LeaseTable.impl.unloan t loan = ok (.Err (rejectRx t.origin loan), t) ∧
    LeaseTable.impl.release t loan = ok (.Err (rejectRx t.origin loan), t) := by
  have hd := liveCell_foreign t (own := loan.is_local) loan.slot.val loan.generation .Loaned h
  refine ⟨by rw [ready_len_spec, hd], ?_, ?_⟩
  · obtain ⟨r, t', h1, h2⟩ := unloan_spec t loan
    rw [hd] at h2; rw [h1, h2.1, h2.2]
  · obtain ⟨r, t', h1, h2⟩ := release_spec t loan
    rw [hd] at h2; rw [h1, h2.1, h2.2]

/-- No double release: once a loan is released, releasing an equal loan again is refused and
changes nothing. -/
theorem release_twice_refused {N : Usize} (t : LeaseTable N) (loan : RxLease)
    {t' : LeaseTable N} (h : LeaseTable.impl.release t loan = ok (.Ok (), t')) :
    LeaseTable.impl.release t' loan = ok (.Err (rejectRx t'.origin loan), t') := by
  obtain ⟨r, t1, h1, hp⟩ := release_spec t loan
  rw [h1] at h; simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
  cases hl : liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rw [hl] at hp; cases hp.1
  | some c =>
    rw [hl] at hp
    obtain ⟨-, c', hrc, hcells, -⟩ := hp
    obtain ⟨r2, t2, h2, hp2⟩ := release_spec t1 loan
    rw [liveCell_set_recycled t t1 _ hrc hcells _ _ _ _ (Or.inr (Or.inr rfl))] at hp2
    rw [h2, hp2.1, hp2.2]

/-- No double abort or commit after an abort: the aborted reservation is refused. -/
theorem abort_then_stale {N : Usize} (t : LeaseTable N) (res : TxReservation)
    {t' : LeaseTable N} (h : LeaseTable.impl.abort t res = ok (.Ok (), t')) :
    LeaseTable.impl.abort t' res = ok (.Err (rejectTx t'.origin res), t') ∧
    liveTx t' res = none := by
  obtain ⟨r, t1, h1, hp⟩ := abort_spec t res
  rw [h1] at h; simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
  cases hl : liveTx t res with
  | none => rw [hl] at hp; cases hp.1
  | some c =>
    rw [hl] at hp
    obtain ⟨-, c', hrc, hcells, -⟩ := hp
    have hdead := liveCell_set_recycled t t1 _ hrc hcells res.is_local res.origin res.generation .Reserved (Or.inl rfl)
    obtain ⟨r2, t2, h2, hp2⟩ := abort_spec t1 res
    have invalid : liveTx t1 res = none := by simp [liveTx,hdead]
    rw [invalid] at hp2
    exact ⟨by rw [h2, hp2.1, hp2.2], invalid⟩

/-- Recycling is unconditional. Adjacent tenures differ even at full rollover. -/
theorem recycled_generation_fresh {c c' : Cell} (h : Recycled c c') :
    c'.state = .Free ∧ c.generation ≠ c'.generation := by
  obtain ⟨-, -, -, -, hs, hg⟩ := h
  refine ⟨hs, fun he => ?_⟩
  rw [he] at hg
  unfold cycleSize at hg
  omega

/-- Drain bound: a frame committed when the table's sequence was `s` is never eligible under a
drain mark taken at or before `s`. -/
theorem commit_after_mark_excluded {N : Usize} (t : LeaseTable N) (len : U32)
    (mark : U64) (hmark : mark.val ≤ t.next_sequence.val) (c : Cell) (route : frame.RouteHandle) :
    ¬ Eligible { c with state := .Ready, len := len, sequence := t.next_sequence } route mark := by
  rintro ⟨-, -, h⟩; simp only at h; omega

/-- The well-formedness invariant: every committed or loaned cell has a sequence below the
table's next sequence. -/
def SeqWf {N : Usize} (t : LeaseTable N) : Prop :=
  ∀ (k : Nat) (c : Cell), t.cells.val[k]? = some c → (c.state = .Ready ∨ c.state = .Loaned) →
    c.sequence.val < t.next_sequence.val

theorem new_wf (N : Usize) (o : frame.TransportOrigin) :
    ∃ t, LeaseTable.impl.new N o = ok t ∧ SeqWf t := by
  obtain ⟨t, ht, _, _, hc, _⟩ := new_spec N o
  refine ⟨t, ht, ?_⟩
  intro k c hk hs
  rw [hc] at hk
  have := List.mem_of_getElem? hk
  rw [List.eq_of_mem_replicate this] at hs
  simp [freshCell] at hs

/-- `commit` preserves `SeqWf`, so a drain mark taken from `next_sequence` bounds exactly the
frames already committed. -/
theorem commit_wf {N : Usize} (t : LeaseTable N) (res : TxReservation) (len : U32) (hw : SeqWf t) :
    ∃ r t', LeaseTable.impl.commit t res len = ok (r, t') ∧ SeqWf t' := by
  obtain ⟨r, t', h, hp⟩ := commit_spec t res len
  refine ⟨r, t', h, ?_⟩
  cases hl : liveTx t res with
  | none => rw [hl] at hp; rw [hp.2]; exact hw
  | some c =>
    rw [hl] at hp
    obtain ⟨-, hc0, -, -⟩ := liveCell_some (liveTx_some hl).1
    have hset : ∀ (x : Cell) (k : Nat) (c' : Cell),
        (t.cells.val.set res.slot.val x)[k]? = some c' → k ≠ res.slot.val → t.cells.val[k]? = some c' := by
      intro x k c' hk hne; rwa [List.getElem?_set_ne (Ne.symm hne)] at hk
    have hslot : res.slot.val < t.cells.val.length := getElem?_lt hc0
    by_cases h1 : c.capacity.val < len.val
    · simp only [h1, ↓reduceIte] at hp
      obtain ⟨-, c', hrc, hcells, hseq, -⟩ := hp
      intro k x hk hs
      rw [hseq]
      by_cases hkk : k = res.slot.val
      · subst hkk; rw [hcells, List.getElem?_set_self hslot] at hk
        simp only [Option.some.injEq] at hk; subst hk
        have := hrc.not_live; rcases hs with hs | hs <;> simp_all
      · rw [hcells] at hk; exact hw k x (hset _ k x hk hkk) hs
    · by_cases h2 : t.next_sequence.val = U64.max
      · simp only [h1, h2, ↓reduceIte] at hp
        obtain ⟨-, c', hrc, hcells, hseq, -⟩ := hp
        intro k x hk hs
        rw [hseq]
        by_cases hkk : k = res.slot.val
        · subst hkk; rw [hcells, List.getElem?_set_self hslot] at hk
          simp only [Option.some.injEq] at hk; subst hk
          have := hrc.not_live; rcases hs with hs | hs <;> simp_all
        · rw [hcells] at hk; exact hw k x (hset _ k x hk hkk) hs
      · simp only [h1, h2, ↓reduceIte] at hp
        obtain ⟨-, hcells, hseq, -⟩ := hp
        intro k x hk hs
        rw [hseq]
        by_cases hkk : k = res.slot.val
        · subst hkk; rw [hcells, List.getElem?_set_self hslot] at hk
          simp only [Option.some.injEq] at hk; subst hk; simp
        · rw [hcells] at hk; have := hw k x (hset _ k x hk hkk) hs; omega

/-! ## Static `.bss` placement and virgin-state origin binding -/

theorem lease_empty_const_spec (N : Usize) :
    LeaseTable.impl.EMPTY N = LeaseTable.impl.new N 0#u32 := by
  simp [LeaseTable.impl.EMPTY]

/-- Every cell at index `k ≥ i` is untouched (`Free`, generation zero). -/
def CellsPristineFrom {N : Usize} (a : Std.Array Cell N) (i : Nat) : Prop :=
  ∀ (k : Nat) (c : Cell), i ≤ k → a.val[k]? = some c → c.state = .Free ∧ c.generation = 0#u64

/-- A virgin `.bss` table: origin zero, zero commits, and every cell untouched. -/
def TablePristine {N : Usize} (t : LeaseTable N) : Prop :=
  t.origin = 0#u32 ∧ t.next_sequence = 0#u64 ∧ CellsPristineFrom t.cells 0

theorem lease_is_pristine_loop_unfold {N : Usize} (a : Std.Array Cell N) (i : Usize) :
    LeaseTable.impl.is_pristine_loop a i =
      (do let r ← LeaseTable.impl.is_pristine_loop.body a i
          match r with
          | ControlFlow.cont j => LeaseTable.impl.is_pristine_loop a j
          | ControlFlow.done x => ok x) := by
  rw [LeaseTable.impl.is_pristine_loop, loop.eq_1]
  congr 1; funext r; rcases r with j | x <;> rfl

theorem lease_is_pristine_loop_spec {N : Usize} (a : Std.Array Cell N) :
    ∀ (n : Nat) (i : Usize), N.val - i.val = n → i.val ≤ N.val →
      ∃ b, LeaseTable.impl.is_pristine_loop a i = ok b ∧ (b = true ↔ CellsPristineFrom a i.val) := by
  intro n
  induction n with
  | zero =>
    intro i hn hle
    rw [lease_is_pristine_loop_unfold]
    unfold LeaseTable.impl.is_pristine_loop.body
    have h : ¬ i < N := by scalar_tac
    refine ⟨true, by simp [h], by
      constructor
      · intro _ k c hk hget
        have : a.val.length ≤ k := by rw [array_len]; omega
        rw [List.getElem?_eq_none this] at hget; cases hget
      · intro _; rfl⟩
  | succ n ih =>
    intro i hn hle
    rw [lease_is_pristine_loop_unfold]
    unfold LeaseTable.impl.is_pristine_loop.body
    have h : i < N := by scalar_tac
    have hb : i.val < a.val.length := by rw [array_len]; scalar_tac
    have hg : a.val[i.val]? = some (a.val[i.val]'hb) := List.getElem?_eq_getElem hb
    generalize a.val[i.val]'hb = cell at hg
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    simp only [h, ↓reduceIte, lift, bind_ok, array_get_eq, hg]
    have hne : core.cmp.PartialEq.ne.trait_default
        lease.LeaseState.Insts.CoreCmpPartialEqLeaseState cell.state lease.LeaseState.Free =
        ok (decide (cell.state ≠ lease.LeaseState.Free)) := by
      simp only [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default,
        lease_state_eq_eq]
      by_cases hs : cell.state = .Free <;> simp [hs]
    rw [hne, bind_ok]
    by_cases hs : cell.state = .Free
    · simp only [hs, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
      by_cases hgen : cell.generation = 0#u64
      · simp only [hgen, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, bind_ok]
        obtain ⟨b, hb_eq, hbp⟩ := ih (core.num.Usize.wrapping_add i 1#usize) (by omega) (by omega)
        refine ⟨b, hb_eq, ?_⟩
        rw [hbp, hw]
        constructor
        · intro hrest k c hk hkc
          by_cases hki : k = i.val
          · subst hki; rw [hg] at hkc; cases hkc; exact ⟨hs, hgen⟩
          · exact hrest k c (by omega) hkc
        · intro hall k c hk hkc
          exact hall k c (by omega) hkc
      · simp only [bne_iff_ne, ne_eq, hgen, not_false_eq_true, ↓reduceIte, bind_ok]
        refine ⟨false, rfl, by
          constructor
          · intro hf; cases hf
          · intro hall; exact absurd (hall i.val cell (le_refl _) hg).2 hgen⟩
    · simp only [ne_eq, hs, not_false_eq_true, decide_true, ↓reduceIte, bind_ok]
      refine ⟨false, rfl, by
        constructor
        · intro hf; cases hf
        · intro hall; exact absurd (hall i.val cell (le_refl _) hg).1 hs⟩

theorem lease_is_pristine_spec {N : Usize} (t : LeaseTable N) :
    ∃ b, LeaseTable.impl.is_pristine t = ok b ∧ (b = true ↔ TablePristine t) := by
  unfold LeaseTable.impl.is_pristine TablePristine
  simp only [origin_ne_eq, bind_ok]
  by_cases ho : t.origin = 0#u32
  · simp only [ho, ne_eq, not_true_eq_false, decide_false, Bool.false_eq_true, ↓reduceIte]
    by_cases hseq : t.next_sequence = 0#u64
    · simp only [hseq, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte]
      obtain ⟨b, hb, hp⟩ := lease_is_pristine_loop_spec t.cells _ 0#usize rfl (by simp)
      refine ⟨b, hb, ?_⟩
      simpa using hp
    · simp only [bne_iff_ne, ne_eq, hseq, not_false_eq_true, ↓reduceIte]
      exact ⟨false, rfl, by simp⟩
  · simp only [ne_eq, ho, not_false_eq_true, decide_true, ↓reduceIte]
    exact ⟨false, rfl, by simp⟩

theorem lease_bind_origin_pristine_spec {N : Usize} (t : LeaseTable N) (o : frame.TransportOrigin) :
    ∃ r t', LeaseTable.impl.bind_origin_pristine t o = ok (r, t') ∧
      (TablePristine t → r = .Ok () ∧ t' = { t with origin := o }) ∧
      (¬ TablePristine t → r = .Err (codeOf .FailedPrecondition) ∧ t' = t) := by
  unfold LeaseTable.impl.bind_origin_pristine
  obtain ⟨b, hb, hp⟩ := lease_is_pristine_spec t
  rw [hb, bind_ok]
  by_cases hpr : TablePristine t
  · rw [hp.mpr hpr]
    exact ⟨.Ok (), { t with origin := o }, rfl, fun _ => ⟨rfl, rfl⟩, fun hn => absurd hpr hn⟩
  · have hbf : b = false := by cases b <;> [rfl; exact absurd (hp.mp rfl) hpr]
    rw [hbf]
    exact ⟨.Err (codeOf .FailedPrecondition), t, by simp [refused_eq],
      fun hp' => absurd hp' hpr, fun _ => ⟨rfl, rfl⟩⟩

theorem lease_clear_all_loop_unfold {N : Usize} (t : LeaseTable N) (i : Usize) :
    LeaseTable.impl.clear_all_loop t i =
      (do let r ← LeaseTable.impl.clear_all_loop.body t i
          match r with
          | ControlFlow.cont (t1, j) => LeaseTable.impl.clear_all_loop t1 j
          | ControlFlow.done x => ok x) := by
  rw [LeaseTable.impl.clear_all_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨t1, j⟩ | x <;> rfl

theorem lease_clear_all_loop_spec {N : Usize} :
    ∀ (m : Nat) (i : Usize) (t : LeaseTable N), N.val - i.val = m → i.val ≤ N.val →
      ∃ t', LeaseTable.impl.clear_all_loop t i = ok t' ∧
        t'.origin = t.origin ∧ t'.next_sequence = t.next_sequence ∧
        (∀ (k : Nat), k < i.val → t'.cells.val[k]? = t.cells.val[k]?) ∧
        (∀ (k : Nat) c, i.val ≤ k → t.cells.val[k]? = some c →
          ∃ c', t'.cells.val[k]? = some c' ∧ Recycled c c') := by
  intro m
  induction m with
  | zero =>
    intro i t hm hle
    rw [lease_clear_all_loop_unfold]; unfold LeaseTable.impl.clear_all_loop.body
    have h : ¬ i < N := by scalar_tac
    refine ⟨t, by simp [h], rfl, rfl, fun _ _ => rfl, ?_⟩
    intro k c hk hc
    have hlt := getElem?_lt hc; rw [array_len] at hlt; omega
  | succ m ih =>
    intro i t hm hle
    rw [lease_clear_all_loop_unfold]
    have h : i < N := by scalar_tac
    have hi : i.val < t.cells.val.length := by rw [array_len]; scalar_tac
    have hg : (Array.to_slice t.cells).val[i.val]? = some (t.cells.val[i.val]'hi) := by
      simp [Array.to_slice, List.getElem?_eq_getElem hi]
    obtain ⟨c1, hc1, hrec⟩ := recycled_spec (t.cells.val[i.val]'hi)
    have hw : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
      rw [usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; scalar_tac)]; rfl
    let t1 : LeaseTable N := { t with cells := t.cells.set i c1 }
    have hset : Array.from_slice t.cells ((Array.to_slice t.cells).set_opt i (some c1)) =
        t.cells.set i c1 := by
      apply Std.Array.ext
      rw [Array.from_slice_val _ _ (by rw [slice_set_some]; simp [Array.to_slice]),
        slice_set_some, Array.set_val_eq]
      simp [Array.to_slice]
    have hbody : LeaseTable.impl.clear_all_loop.body t i =
        ok (ControlFlow.cont (t1, core.num.Usize.wrapping_add i 1#usize)) := by
      unfold LeaseTable.impl.clear_all_loop.body
      simp only [h, ↓reduceIte, lift, Array.to_slice_mut, bind_ok, core.slice.Slice.get_mut,
        core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, uncurry_apply_pair, hg,
        hc1, hset, t1]
    obtain ⟨t', ht', horig, hseq, hlt, hge⟩ :=
      ih (core.num.Usize.wrapping_add i 1#usize) t1 (by rw [hw]; omega) (by rw [hw]; omega)
    refine ⟨t', by rw [hbody, bind_ok]; exact ht', horig, hseq, ?_, ?_⟩
    · intro k hk
      have h1 := hlt k (by rw [hw]; omega)
      have hne : k ≠ i.val := by omega
      simpa [t1, Array.set_val_eq, List.getElem?_set_ne (Ne.symm hne)] using h1
    · intro k c hk hc
      by_cases hki : k = i.val
      · subst hki
        have hc_eq : c = t.cells.val[i.val]'hi := by
          rw [List.getElem?_eq_getElem hi] at hc; cases hc; rfl
        subst hc_eq
        have h1 := hlt i.val (by rw [hw]; omega)
        simp only [t1, Array.set_val_eq, List.getElem?_set_self hi] at h1
        exact ⟨c1, h1, hrec⟩
      · have hc1' : t1.cells.val[k]? = some c := by
          simpa [t1, Array.set_val_eq, List.getElem?_set_ne (Ne.symm hki)] using hc
        exact hge k c (by rw [hw]; omega) hc1'

/-- `LeaseTable::loaned` returns `(route, capacity, len)` for a live loan and refuses stale/foreign loans. -/
theorem loaned_spec {N : Usize} (t : LeaseTable N) (loan : RxLease) :
    LeaseTable.impl.loaned t loan =
      ok (match liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | some c => .Ok (c.route, c.capacity, c.len)
          | none => .Err (codeOf .FailedPrecondition)) := by
  unfold LeaseTable.impl.loaned
  rw [live_eq, bind_ok]
  cases liveCell t loan.is_local loan.origin loan.slot.val loan.generation .Loaned <;>
    simp [refused_eq]

/-- `LeaseTable::clear_all` recycles every cell to `Free` with a fresh generation, invalidating
all outstanding tickets while preserving `origin` and `next_sequence`. -/
theorem lease_clear_all_spec {N : Usize} (t : LeaseTable N) :
    ∃ t', LeaseTable.impl.clear_all t = ok t' ∧
      t'.origin = t.origin ∧ t'.next_sequence = t.next_sequence ∧
      ∀ (k : Nat) c, t.cells.val[k]? = some c →
        ∃ c', t'.cells.val[k]? = some c' ∧ Recycled c c' := by
  obtain ⟨t', ht', horig, hseq, -, hge⟩ := lease_clear_all_loop_spec N.val 0#usize t (by simp) (by simp)
  exact ⟨t', ht', horig, hseq, fun k c hc => hge k c (Nat.zero_le _) hc⟩

end UpCoreTransport
