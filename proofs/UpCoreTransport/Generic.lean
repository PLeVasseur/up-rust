-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Frame

/-!
# `up_core::transport` and `up_core::wire`: laws for every transport and every codec

Traits are extracted as records of functions. The helpers are proved for every zero-copy transport
whose methods return (`ZcTotal`), and the wire wrappers for every codec whose methods return.

* `copy_into` writes exactly `bytes` at `offset`, or refuses and leaves `dst` unchanged.
* `publish_copy` commits only after a successful write. A failed write aborts the same reservation.
* `deliver_copy` preserves the acquired loan on short output. A retry uses `deliver_loan`
  directly and only returns the loan to the transport after a successful copy.
* `encode_checked` and `write_checked` never report more bytes than the output holds,
  `inspect_checked` never reads bytes of another layout, and `layout_admits` is exactly its test.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

/-! ## Generic zero-copy helpers -/

/-- A zero-copy transport whose methods used by the helpers always return. -/
structure ZcTotal {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M) : Prop where
  reserve : ∀ s r m, ∃ x, z.reserve_loan s r m = ok x
  slot_mut : ∀ s t, ∃ x, z.slot_mut s t = ok x
  commit : ∀ s t w, ∃ x, z.commit_loan s t w = ok x
  abort : ∀ s t, ∃ x, z.abort_loan s t = ok x
  try_receive : ∀ s r m, ∃ x, z.try_receive_loan s r m = ok x
  view : ∀ s l, ∃ x, z.view s l = ok x
  lease_meta : ∀ s l, ∃ x, z.lease_meta s l = ok x
  return_loan : ∀ s l, ∃ x, z.return_loan s l = ok x

/-! ## Refusal construction and custody -/

/-- No accepted refusal has status zero. A returned ticket rules out exposure.
An invalid combination returns the input ticket unchanged. -/
theorem handoff_new_spec (e : status.UStatusCode) (x : transport.Exposure)
    (t : Option lease.TxReservation) :
    transport.HandoffRefused.impl.new e x t =
      ok (if e.raw = 0#i32 then .Err t else
        match x, t with
        | .Uncertain, some _ => .Err t
        | _, _ => .Ok ⟨e, x, t⟩) := by
  by_cases h : e.raw = 0#i32 <;> cases x <;> cases t <;>
    simp [transport.HandoffRefused.impl.new, status.UStatusCode.impl.is_ok, h]

theorem handoff_invariant (e : status.UStatusCode) (x : transport.Exposure)
    (t : Option lease.TxReservation) (r : transport.HandoffRefused)
    (h : transport.HandoffRefused.impl.new e x t = ok (.Ok r)) :
    r.status.raw ≠ 0#i32 ∧ (r.reservation.isSome → r.exposure = .NotExposed) := by
  rw [handoff_new_spec] at h
  by_cases he : e.raw = 0#i32 <;> cases x <;> cases t <;> simp [he] at h <;>
    subst r <;> simp [he]

theorem commit_has_reservation_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.has_reservation e = ok e.reservation.isSome := by
  cases h : e.reservation <;> simp [transport.CommitRefused.impl.has_reservation, core.option.Option.is_some, h]
theorem commit_status_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.status e = ok e.status := rfl
theorem commit_exposure_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.exposure e = ok e.exposure := rfl
theorem commit_into_parts_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.into_parts e = ok (e.status, e.exposure, e.reservation) := rfl
/-- Fail-closed `NonZeroStatusCode`: maps `Ok` (`0`) to `Internal` (`13`), preserving nonzero codes. -/
def refusalNonZero (e : status.UStatusCode) : status.NonZeroStatusCode :=
  ⟨(refusalStatus e).raw⟩

theorem nonzero_from_status_or_internal_spec (e : status.UStatusCode) :
    status.NonZeroStatusCode.impl.from_status_or_internal e = ok (refusalNonZero e) := by
  unfold status.NonZeroStatusCode.impl.from_status_or_internal refusalNonZero refusalStatus
  by_cases h : e.raw = 0#i32 <;>
    simp [status.UStatusCode.impl.is_ok, status.NonZeroStatusCode.impl.INTERNAL, codeOf, h]

theorem commit_into_settled_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.into_settled e =
      ok (match e.reservation with
        | none => .Ok ⟨refusalNonZero e.status, e.exposure⟩
        | some _ => .Err e) := by
  cases h : e.reservation <;>
    simp [transport.CommitRefused.impl.into_settled, nonzero_from_status_or_internal_spec, h]

/-- A settled pre-exposure refusal, failing closed to `Internal` on `Ok`. -/
def settledNotExposed (e : status.UStatusCode) : transport.SettledCommitError :=
  ⟨refusalNonZero e, .NotExposed⟩

theorem settled_commit_status_spec (e : transport.SettledCommitError) :
    transport.SettledCommitError.impl.status e = ok ⟨e.status.raw⟩ := rfl
theorem settled_commit_nonzero_status_spec (e : transport.SettledCommitError) :
    transport.SettledCommitError.impl.nonzero_status e = ok e.status := rfl
theorem settled_commit_exposure_spec (e : transport.SettledCommitError) :
    transport.SettledCommitError.impl.exposure e = ok e.exposure := rfl

theorem settled_commit_new_spec (e : status.UStatusCode) (x : transport.Exposure) :
    transport.SettledCommitError.impl.new e x =
      ok (if e.raw = 0#i32 then none else some ⟨⟨e.raw⟩, x⟩) := by
  by_cases h : e.raw = 0#i32 <;>
    simp [transport.SettledCommitError.impl.new, status.UStatusCode.impl.to_nonzero,
      status.NonZeroStatusCode.impl.from_raw, h]

theorem settled_commit_not_exposed_spec (e : status.UStatusCode) :
    transport.SettledCommitError.impl.not_exposed e = ok (settledNotExposed e) := by
  unfold transport.SettledCommitError.impl.not_exposed settledNotExposed
  simp [nonzero_from_status_or_internal_spec]

theorem return_has_loan_spec (e : transport.ReturnRefused) :
    transport.ReturnRefused.impl.has_loan e = ok e.loan.isSome := by
  cases h : e.loan <;> simp [transport.ReturnRefused.impl.has_loan, core.option.Option.is_some, h]
theorem return_into_parts_spec (e : transport.ReturnRefused) :
    transport.ReturnRefused.impl.into_parts e = ok (e.status, e.loan) := rfl
theorem return_into_settled_spec (e : transport.ReturnRefused) :
    transport.ReturnRefused.impl.into_settled e =
      ok (match e.loan with
        | none => .Ok e.status
        | some _ => .Err e) := by
  cases h : e.loan <;> simp [transport.ReturnRefused.impl.into_settled, h]

theorem handoff_has_reservation_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.has_reservation e = ok e.reservation.isSome := by
  cases h : e.reservation <;> simp [transport.HandoffRefused.impl.has_reservation, core.option.Option.is_some, h]
theorem handoff_status_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.status e = ok e.status := rfl
theorem handoff_exposure_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.exposure e = ok e.exposure := rfl
theorem into_reservation_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.into_reservation e = ok e.reservation := rfl
theorem handoff_into_parts_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.into_parts e = ok (e.status, e.exposure, e.reservation) := rfl
theorem handoff_into_settled_spec (e : transport.HandoffRefused) :
    transport.HandoffRefused.impl.into_settled e =
      ok (match e.reservation with
        | none => .Ok ⟨refusalNonZero e.status, e.exposure⟩
        | some _ => .Err e) := by
  cases h : e.reservation <;>
    simp [transport.HandoffRefused.impl.into_settled, nonzero_from_status_or_internal_spec, h]

theorem handoff_not_exposed_spec (e : status.UStatusCode) (t : Option lease.TxReservation) :
    transport.HandoffRefused.impl.not_exposed e t = ok ⟨refusalStatus e, .NotExposed, t⟩ := by
  simp [transport.HandoffRefused.impl.not_exposed, not_exposed_spec, notExposed]

theorem delivery_error_status_spec (e : transport.DeliveryError) :
    transport.DeliveryError.impl.status e = ok (match e with
      | .Poll c => refusalStatus c
      | .Retained c _ => refusalStatus c
      | .Return r => r.status) := by
  cases e <;> simp [transport.DeliveryError.impl.status, not_exposed_spec,
    commit_status_spec, notExposed, transport.ReturnRefused.impl.status]

theorem delivery_error_has_loan_spec (e : transport.DeliveryError) :
    transport.DeliveryError.impl.has_loan e = ok (match e with
      | .Poll _ => false
      | .Retained _ _ => true
      | .Return r => r.loan.isSome) := by
  cases e with
  | Poll _ => rfl
  | Retained _ _ => rfl
  | Return r => exact return_has_loan_spec r

theorem delivery_error_into_loan_spec (e : transport.DeliveryError) :
    transport.DeliveryError.impl.into_loan e = ok (match e with
      | .Poll _ => none
      | .Retained _ l => some l
      | .Return r => r.loan) := by
  cases e <;> rfl

theorem delivery_error_into_parts_spec (e : transport.DeliveryError) :
    transport.DeliveryError.impl.into_parts e = ok (match e with
      | .Poll c => (refusalStatus c, none)
      | .Retained c l => (refusalStatus c, some l)
      | .Return r => (r.status, r.loan)) := by
  cases e <;> simp [transport.DeliveryError.impl.into_parts, not_exposed_spec,
    commit_status_spec, notExposed, return_into_parts_spec]

theorem delivery_error_into_settled_spec (e : transport.DeliveryError) :
    transport.DeliveryError.impl.into_settled e = ok (match e with
      | .Poll c => .Ok (refusalStatus c)
      | .Retained _ _ => .Err e
      | .Return r => match r.loan with
        | none => .Ok r.status
        | some _ => .Err e) := by
  cases e with
  | Poll c =>
    simp [transport.DeliveryError.impl.into_settled, not_exposed_spec,
      commit_status_spec, notExposed]
  | Retained _ _ => rfl
  | Return r =>
    simp only [transport.DeliveryError.impl.into_settled, return_into_settled_spec, bind_ok]
    cases r.loan <;> rfl

/-- What a payload leaves in the output: the payload bytes followed by zeroed tail bytes. -/
def written (p : Option (Slice U8)) (out : List U8) : List U8 :=
  match p with
  | none => List.replicate out.length 0#u8
  | some b => b.val ++ List.replicate (out.length - b.val.length) 0#u8

/-- The length of a payload, zero when it is absent. -/
def bytesLen (p : Option (Slice U8)) : Nat := (p.map (·.val.length)).getD 0

/-- Both views, shape and capacity are checked before any output is changed.
The receiver observes the active header, the exact payload, and zeroed trailing bytes on success. -/
theorem copy_frame_spec {N M : Usize}
    (v : core.result.Result (Option (Slice U8)) status.UStatusCode)
    (m : core.result.Result (frame.FrameMeta N M) status.UStatusCode)
    (mo : frame.FrameMeta N M) (po : Slice U8) :
    ∃ r, transport.copy_frame v m mo po = ok r ∧
      match v, m with
      | .Err e, _ => r = (.Err e, mo, po)
      | .Ok _, .Err e => r = (.Err e, mo, po)
      | .Ok p, .Ok d =>
        (¬ Describes d p → r = (.Err (codeOf .InvalidArgument), mo, po)) ∧
        (Describes d p → if bytesLen p ≤ po.val.length then
            r.1 = .Ok (.Frame d.payload_len) ∧ r.2.1 = canonFrame mo d ∧
              SameFrame r.2.1 d ∧ r.2.2.val = written p po.val
          else r = (.Err (codeOf .ResourceExhausted), mo, po)) := by
  unfold transport.copy_frame
  rcases v with p | e
  swap
  · exact ⟨_, rfl, rfl⟩
  rcases m with d | e
  swap
  · exact ⟨_, rfl, rfl⟩
  obtain ⟨b,hb,hi⟩ := describes_spec d p
  cases b with
  | false =>
    have hn : ¬ Describes d p := fun h => Bool.false_ne_true (hi.mpr h)
    exact ⟨_, by simp [hb,from_code_eq], fun _ => rfl, fun h => absurd h hn⟩
  | true =>
    have hd := hi.mp rfl
    simp only [hb, bind_ok, ↓reduceIte, frame_payload_len_spec]
    cases p with
    | none =>
      obtain ⟨o0, ho0, ho0v⟩ := loan_zero_tail_spec po 0#usize
      refine ⟨(.Ok (.Frame d.payload_len), canonFrame mo d, o0),
        by simp [ho0, write_to_spec], ?_⟩
      simp [hd, bytesLen, written, SameFrame_canonFrame, ho0v, zeroTailList]
    | some bytes =>
      by_cases large : Slice.len bytes > Slice.len po
      · have hn : ¬ bytes.val.length ≤ po.val.length := by
          have := Slice.len_val bytes; have := Slice.len_val po; scalar_tac
        exact ⟨(.Err (codeOf .ResourceExhausted),mo,po), by simp [large,from_code_eq], by simp [hd,bytesLen,hn]⟩
      · have hf : bytes.val.length ≤ po.val.length := by
          have := Slice.len_val bytes; have := Slice.len_val po; scalar_tac
        obtain ⟨⟨c,o⟩,hc,hp⟩ := copy_into_spec po 0#usize bytes
        simp only [show (0#usize).val = 0 from rfl, Nat.zero_add, hf, ↓reduceIte] at hp
        obtain ⟨rfl,ho⟩ := hp
        obtain ⟨o2, ho2, ho2v⟩ := loan_zero_tail_spec o (Slice.len bytes)
        have ho_len : o.val.length = po.val.length := by
          rw [ho, overwrite_length _ _ _ (by simp [hf])]
        have ho2_eq : o2.val = bytes.val ++ List.replicate (po.val.length - bytes.val.length) 0#u8 := by
          rw [ho2v, zeroTailList, ho_len, Slice.len_val, ho, overwrite]
          simp [List.take_left' (l₁ := bytes.val) rfl]
        exact ⟨(.Ok (.Frame d.payload_len), canonFrame mo d, o2),
          by simp [large, hc, ho2, write_to_spec],
          by simp [hd, bytesLen, hf, written, ho2_eq, SameFrame_canonFrame]⟩

/-- `write_at`: through the core's in-place `slot_mut`, copy `bytes` at `offset`; a range that
does not fit is refused with `OutOfRange` and the slot unchanged. -/
theorem write_at_spec {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z)
    (port : T) (res : lease.TxReservation) (offset : Usize) (bytes : Slice U8) :
    ∃ r, transport.write_at z port res offset bytes = ok r ∧
      ∃ sr back, z.slot_mut port res = ok (sr, back) ∧
        match sr with
        | .Err e => r = (.Err (refusalStatus e), back sr)
        | .Ok slot => if offset.val + bytes.val.length ≤ slot.val.length then
              ∃ s', s'.val = overwrite slot.val bytes.val offset.val ∧ r = (.Ok (), back (.Ok s'))
            else r = (.Err (codeOf .OutOfRange), back (.Ok slot)) := by
  obtain ⟨⟨sr, back⟩, hs⟩ := hz.slot_mut port res
  unfold transport.write_at
  rw [hs, bind_ok]
  cases sr with
  | Err e => exact ⟨_, by simp [not_exposed_spec, commit_status_spec, notExposed], _, _, rfl, rfl⟩
  | Ok slot =>
    obtain ⟨c, hc, hp⟩ := copy_into_spec slot offset bytes
    by_cases hf : offset.val + bytes.val.length ≤ slot.val.length
    · simp only [hf, ↓reduceIte] at hp
      obtain ⟨h1, h2⟩ := hp
      rcases c with ⟨cb, co⟩
      simp only at h1 h2; subst h1
      refine ⟨(.Ok (), back (.Ok co)), by simp [hc], _, _, rfl, ?_⟩
      simp only [hf, ↓reduceIte]; exact ⟨co, h2, rfl⟩
    · simp only [hf, ↓reduceIte] at hp
      rw [hp] at hc
      refine ⟨(.Err (codeOf .OutOfRange), back (.Ok slot)), by simp [hc, from_code_eq], _, _, rfl, ?_⟩
      simp only [hf, ↓reduceIte]

/-- **Two-phase publication, for every zero-copy transport.** A payload that does not match its
metadata or fails header validation is refused before any transport effect. Otherwise the slot is reserved with the
metadata; the payload is written in place; and `commit` runs, with the described length, only when
the write succeeded. A failed write aborts the same reservation. Every refusal before the commit is
`NotExposed`. -/
theorem publish_copy_spec {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z) (port : T) (route : frame.RouteHandle) (m : frame.FrameMeta N M)
    (p : Option (Slice U8)) :
    ∃ r, transport.publish_copy z port route m p = ok r ∧
      (¬ (Describes m p ∧ SendOK m) → r = (.Err (notExposed (codeOf .InvalidArgument)), port)) ∧
      (Describes m p ∧ SendOK m → ∃ rr port1, z.reserve_loan port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = (.Err (notExposed e), port1)
        | .Ok res =>
          match p with
          | none => z.commit_loan port1 res m.payload_len = ok r
          | some b => ∃ w port2, transport.write_at z port1 res 0#usize b = ok (w, port2) ∧
              match w with
              | .Ok _ => z.commit_loan port2 res m.payload_len = ok r
              | .Err e => ∃ a port3, z.abort_loan port2 res = ok (a, port3) ∧
                  r = (.Err (match a with | .Ok _ => notExposed e | .Err refusal => refusal), port3)) := by
  unfold transport.publish_copy
  obtain ⟨d, hd, hdi⟩ := describes_spec m p
  rw [hd, bind_ok]
  by_cases hD : Describes m p
  · rw [hdi.mpr hD]
    by_cases hs : SendOK m
    swap
    · exact ⟨_, by simp [validate_for_send_spec,hs,not_exposed_spec], fun _ => rfl,
        fun h => absurd h.2 hs⟩
    simp only [↓reduceIte, not_exposed_spec, frame_payload_len_spec, validate_for_send_spec, ite_eq_left hs, bind_ok]
    obtain ⟨⟨rr, port1⟩, hr⟩ := hz.reserve port route m
    cases rr with
    | Err e => exact ⟨_, by simp [hr], fun h => absurd ⟨hD,hs⟩ h, fun _ => ⟨_, _, hr, rfl⟩⟩
    | Ok res =>
      cases p with
      | none =>
        obtain ⟨x, hx⟩ := hz.commit port1 res m.payload_len
        exact ⟨x, by simp [hr, hx], fun h => absurd ⟨hD,hs⟩ h, fun _ => ⟨_, _, hr, hx⟩⟩
      | some b =>
        obtain ⟨⟨w, port2⟩, hw, -⟩ := write_at_spec z hz port1 res 0#usize b
        cases w with
        | Ok u =>
          obtain ⟨x, hx⟩ := hz.commit port2 res m.payload_len
          exact ⟨x, by simp [hr, hw, hx], fun h => absurd ⟨hD,hs⟩ h,
            fun _ => ⟨_, _, hr, _, _, hw, hx⟩⟩
        | Err e =>
          obtain ⟨⟨a, port3⟩, ha⟩ := hz.abort port2 res
          cases a <;> exact ⟨_, by simp [hr, hw, ha], fun h => absurd ⟨hD,hs⟩ h,
            fun _ => ⟨_, _, hr, _, _, hw, _, _, ha, rfl⟩⟩
  · have hf : d = false := by cases d; rfl; exact absurd (hdi.mp rfl) hD
    subst hf
    exact ⟨_, by simp [from_code_eq, not_exposed_spec], fun _ => rfl, fun h => absurd h.1 hD⟩

/-- Either rejection preserves the port and reports no exposure. -/
theorem publish_rejected {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z) (port : T) (route : frame.RouteHandle) (m : frame.FrameMeta N M)
    (p : Option (Slice U8)) (bad : ¬ Describes m p ∨ ¬ SendOK m) :
    transport.publish_copy z port route m p = ok (.Err (notExposed (codeOf .InvalidArgument)),port) := by
  obtain ⟨r,hr,hn,_⟩ := publish_copy_spec z hz port route m p
  rw [hr, hn (fun h => bad.elim (· h.1) (· h.2))]

theorem publish_success_admitted {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z) (port after : T) (route : frame.RouteHandle) (m : frame.FrameMeta N M)
    (p : Option (Slice U8)) (ok' : transport.publish_copy z port route m p = ok (.Ok (),after)) :
    Describes m p ∧ SendOK m := by
  obtain ⟨r,hr,hn,_⟩ := publish_copy_spec z hz port route m p
  by_contra h
  rw [hn h] at hr
  rw [ok'] at hr
  simp [ok.injEq] at hr

/-- A copy error preserves custody in the post-poll state. A successful copy
returns the loan exactly once, with a distinct result on late failure. -/
theorem deliver_loan_spec {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z) (port : T) (loan : lease.RxLease)
    (mo : frame.FrameMeta N M) (po : Slice U8) :
    ∃ r, transport.deliver_loan z port loan mo po = ok r ∧
      ∃ v d c m p, z.view port loan = ok v ∧ z.lease_meta port loan = ok d ∧
        transport.copy_frame v d mo po = ok (c, m, p) ∧
        match c with
        | .Err e => r = (.Err (.Retained (refusalStatus e) loan), port, m, p)
        | .Ok copied => ∃ rl port2, z.return_loan port loan = ok (rl, port2) ∧
            r = ((match rl with | .Ok _ => .Ok copied | .Err e => .Err (.Return e)), port2, m, p) := by
  obtain ⟨v, hv⟩ := hz.view port loan
  obtain ⟨d, hd⟩ := hz.lease_meta port loan
  obtain ⟨⟨c, m, p⟩, hc, -⟩ := copy_frame_spec v d mo po
  unfold transport.deliver_loan
  simp only [hv, hd, hc, bind_ok, uncurry_apply_pair]
  cases c with
  | Err e => exact ⟨_, by simp [not_exposed_spec, commit_status_spec, notExposed], v, d, _, _, _, rfl, rfl, hc, rfl⟩
  | Ok copied =>
    obtain ⟨⟨rl, port2⟩, hl⟩ := hz.return_loan port loan
    cases rl <;>
      exact ⟨_, by simp [hl], v, d, _, _, _, rfl, rfl, hc, _, _, hl, rfl⟩

/-- Empty and work limit are distinct. Only a frame proceeds to copying. -/
theorem deliver_copy_spec {T : Type} {N M : Usize} (z : transport.UZeroCopyTransportCore T N M)
    (hz : ZcTotal z) (port : T) (route : frame.RouteHandle) (mark : frame.DrainMark)
    (mo : frame.FrameMeta N M) (po : Slice U8) :
    ∃ r, transport.deliver_copy z port route mark mo po = ok r ∧
      ∃ rr port1, z.try_receive_loan port route mark = ok (rr, port1) ∧
        match rr with
        | .Err e => r = (.Err (.Poll (refusalStatus e)), port1, mo, po)
        | .Ok .Empty => r = (.Ok .Empty, port1, mo, po)
        | .Ok .WorkLimit => r = (.Ok .WorkLimit, port1, mo, po)
        | .Ok (.Frame loan) => transport.deliver_loan z port1 loan mo po = ok r := by
  unfold transport.deliver_copy
  obtain ⟨⟨rr, port1⟩, hr⟩ := hz.try_receive port route mark
  rw [hr, bind_ok]
  rcases rr with o | e
  swap
  · exact ⟨_, by simp [not_exposed_spec, commit_status_spec, notExposed], _, _, rfl, rfl⟩
  rcases o with loan | _ | _
  · obtain ⟨r, h, -⟩ := deliver_loan_spec z hz port1 loan mo po
    exact ⟨r, h, _, _, rfl, h⟩
  · exact ⟨_, rfl, _, _, rfl, rfl⟩
  · exact ⟨_, rfl, _, _, rfl, rfl⟩

/-- A short buffer preserves the original loan, both caller outputs, and the
entire post-poll transport. No assumption about a possible return is needed. -/
theorem short_delivery_preserves_frame {T : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore T N M) (before held : T)
    (route : frame.RouteHandle) (mark : frame.DrainMark) (loan : lease.RxLease)
    (d mo : frame.FrameMeta N M) (bytes po : Slice U8)
    (poll : z.try_receive_loan before route mark = ok (.Ok (.Frame loan), held))
    (view : z.view held loan = ok (.Ok (some bytes)))
    (hm : z.lease_meta held loan = ok (.Ok d))
    (shape : Describes d (some bytes)) (short : po.val.length < bytes.val.length) :
    let preserved : Result (core.result.Result transport.RxCopy transport.DeliveryError ×
        T × frame.FrameMeta N M × Slice U8) :=
      ok (.Err (.Retained (codeOf .ResourceExhausted) loan), held, mo, po)
    transport.deliver_copy z before route mark mo po = preserved ∧
      transport.deliver_loan z held loan mo po = preserved := by
  obtain ⟨r, hc, h⟩ := copy_frame_spec (.Ok (some bytes)) (.Ok d) mo po
  have he := h.2 shape
  have hn : ¬ bytesLen (some bytes) ≤ po.val.length := Nat.not_le.mpr short
  rw [ite_eq_right hn] at he
  rw [he] at hc
  simp [transport.deliver_copy, poll, transport.deliver_loan, view, hm, hc, not_exposed_spec,
    commit_status_spec, notExposed, refusalStatus, codeOf]

/-! ## Copies of the outcome types -/

theorem exposure_clone_spec (e : transport.Exposure) :
    transport.Exposure.Insts.CoreCloneClone.clone e = ok e := rfl
theorem rx_copy_clone_spec (e : transport.RxCopy) :
    transport.RxCopy.Insts.CoreCloneClone.clone e = ok e := rfl
theorem service_report_clone_spec (e : transport.ServiceReport) :
    transport.ServiceReport.Insts.CoreCloneClone.clone e = ok e := rfl

theorem commit_into_reservation_spec (e : transport.CommitRefused) :
    transport.CommitRefused.impl.into_reservation e = ok e.reservation := rfl

theorem return_status_spec (e : transport.ReturnRefused) :
    transport.ReturnRefused.impl.status e = ok e.status := rfl

theorem return_into_loan_spec (e : transport.ReturnRefused) :
    transport.ReturnRefused.impl.into_loan e = ok e.loan := rfl

theorem return_consumed_spec (e : status.UStatusCode) :
    transport.ReturnRefused.impl.consumed e = ok ⟨refusalStatus e, none⟩ := by
  simp [transport.ReturnRefused.impl.consumed, not_exposed_spec, notExposed]

/-! ## Wire contract

On any failure, discard the result and abort or rewrite all bytes before publication.
The entire destination is cleared even if the codec first changed some bytes. -/

def cleared (out : Slice U8) : Slice U8 :=
  Slice.from (List.replicate out.val.length 0#u8) (by simp)

/-- `encode_checked` preserves bounded success. Over-reporting and a zero refusal code
produce `Internal`, and every error clears the destination. -/
theorem encode_checked_spec {W M : Type} (w : wire.USerializedWireCore W M) (codec : W) (msg : M)
    (out : Slice U8) (hw : ∃ x, w.encode codec msg out = ok x) :
    ∃ r, wire.encode_checked w codec msg out = ok r ∧
      ∃ er out1, w.encode codec msg out = ok (er, out1) ∧
        match er with
        | .Ok used => if used.val ≤ out1.val.length then r = (er, out1)
            else r = (.Err (codeOf .Internal), cleared out1)
        | .Err e => r = (.Err (refusalStatus e), cleared out1) := by
  obtain ⟨⟨er, out1⟩, he⟩ := hw
  unfold wire.encode_checked
  rw [he, bind_ok]
  cases er with
  | Err e =>
    exact ⟨_, by simp [wipe_slice_spec, cleared, not_exposed_spec, commit_status_spec, notExposed],
      _, _, rfl, rfl⟩
  | Ok used =>
    have hl : (Slice.len out1).val = out1.val.length := Slice.len_val out1
    by_cases hu : used.val ≤ out1.val.length
    · exact ⟨(.Ok used, out1), by simp [hu], _, _, rfl, by simp [hu]⟩
    · exact ⟨(.Err (codeOf .Internal), cleared out1), by
        simp [hu, from_code_eq, wipe_slice_spec, cleared],
        _, _, rfl, by simp [hu]⟩

theorem encode_checked_bounded {W M : Type} (w : wire.USerializedWireCore W M) (codec : W) (msg : M)
    (out : Slice U8) (hw : ∃ x, w.encode codec msg out = ok x) {used : Usize} {out1 : Slice U8}
    (h : wire.encode_checked w codec msg out = ok (.Ok used, out1)) : used.val ≤ out1.val.length := by
  obtain ⟨r, hr, er, o1, he, hp⟩ := encode_checked_spec w codec msg out hw
  rw [h] at hr; simp only [ok.injEq] at hr; subst hr
  cases er with
  | Ok u =>
    by_cases hu : u.val ≤ o1.val.length
    · simp only [hu, ↓reduceIte, Prod.mk.injEq, core.result.Result.Ok.injEq] at hp
      obtain ⟨rfl, rfl⟩ := hp; exact hu
    · simp [hu] at hp
  | Err e => simp at hp

/-- `write_checked` preserves bounded success. Over-reporting and a zero refusal code
produce `Internal`, and every error clears the destination. -/
theorem write_checked_spec {W M : Type} (w : wire.UNativeWire W M) (codec : W) (msg : M)
    (out : Slice U8) (hw : ∃ x, w.write_into codec msg out = ok x) :
    ∃ r, wire.write_checked w codec msg out = ok r ∧
      ∃ er out1, w.write_into codec msg out = ok (er, out1) ∧
        match er with
        | .Ok used => if used.val ≤ out1.val.length then r = (er, out1)
            else r = (.Err (codeOf .Internal), cleared out1)
        | .Err e => r = (.Err (refusalStatus e), cleared out1) := by
  obtain ⟨⟨er, out1⟩, he⟩ := hw
  unfold wire.write_checked
  rw [he, bind_ok]
  cases er with
  | Err e =>
    exact ⟨_, by simp [wipe_slice_spec, cleared, not_exposed_spec, commit_status_spec, notExposed],
      _, _, rfl, rfl⟩
  | Ok used =>
    have hl : (Slice.len out1).val = out1.val.length := Slice.len_val out1
    by_cases hu : used.val ≤ out1.val.length
    · exact ⟨(.Ok used, out1), by simp [hu], _, _, rfl, by simp [hu]⟩
    · exact ⟨(.Err (codeOf .Internal), cleared out1), by
        simp [hu, from_code_eq, wipe_slice_spec, cleared],
        _, _, rfl, by simp [hu]⟩

theorem write_checked_bounded {W M : Type} (w : wire.UNativeWire W M) (codec : W) (msg : M)
    (out : Slice U8) (hw : ∃ x, w.write_into codec msg out = ok x) {used : Usize} {out1 : Slice U8}
    (h : wire.write_checked w codec msg out = ok (.Ok used, out1)) : used.val ≤ out1.val.length := by
  obtain ⟨r, hr, er, o1, he, hp⟩ := write_checked_spec w codec msg out hw
  rw [h] at hr; simp only [ok.injEq] at hr; subst hr
  cases er with
  | Ok u =>
    by_cases hu : u.val ≤ o1.val.length
    · simp only [hu, ↓reduceIte, Prod.mk.injEq, core.result.Result.Ok.injEq] at hp
      obtain ⟨rfl, rfl⟩ := hp; exact hu
    · simp [hu] at hp
  | Err e => simp at hp

/-- `inspect_checked` refuses a frame of another layout with `InvalidArgument` before the bytes
are inspected. A zero refusal code on the matching path becomes `Internal`. -/
theorem inspect_checked_spec {W A : Type} (w : wire.UNativeWire W A) (copy : core.marker.Copy A)
    (codec : W) (layout : U32)
    (bytes : Slice U8) (id : U32) (hid : w.layout_id codec = ok id)
    (hi : ∃ x, w.inspect codec bytes = ok x) :
    ∃ r, wire.inspect_checked w copy codec layout bytes = ok r ∧
      (layout ≠ id → r = .Err (codeOf .InvalidArgument)) ∧
      (layout = id → ∃ x, w.inspect codec bytes = ok x ∧
        r = match x with
            | .Ok v => .Ok v
            | .Err e => .Err (refusalStatus e)) := by
  obtain ⟨x, hx⟩ := hi
  unfold wire.inspect_checked
  rw [hid, bind_ok]
  by_cases h : layout = id
  · subst h
    cases x with
    | Ok v => exact ⟨_, by simp [hx], fun h => absurd rfl h, fun _ => ⟨_, hx, rfl⟩⟩
    | Err e => exact ⟨_, by simp [hx, not_exposed_spec, commit_status_spec, notExposed],
        fun h => absurd rfl h, fun _ => ⟨_, hx, rfl⟩⟩
  · exact ⟨_, by simp [h, from_code_eq], fun _ => rfl, fun h' => absurd h' h⟩

/-- Exact coherence and fit conditions of `layout_admits` (including ZSTs `SIZE = 0`). -/
theorem layout_admits_spec {L : Type} (u : wire.UpNativeLayout L) (len align : Usize)
    (init size al : Usize) (hi : u.INITIALIZED = ok init) (hs : u.SIZE = ok size)
    (ha : u.ALIGN = ok al) :
    wire.layout_admits u len align =
      ok (decide (init.val ≤ size.val ∧ size.val ≤ len.val ∧ align.val ≠ 0 ∧ 0 < al.val ∧
        al.val &&& (al.val - 1) = 0 ∧ align.val &&& (al.val - 1) = 0)) := by
  unfold wire.layout_admits
  rw [hi, hs, bind_ok, bind_ok]
  by_cases h1 : init > size
  · have h : ¬ init.val ≤ size.val := by scalar_tac
    simp [h1, h]
  have h1' : init.val ≤ size.val := by scalar_tac
  simp only [h1, ↓reduceIte, ha, bind_ok, lift]
  have hsub := Usize.checked_sub_bv_spec al 1#usize
  cases hc : Usize.checked_sub al 1#usize with
  | none =>
    rw [hc] at hsub
    have hz : al.val = 0 := by simp at hsub; omega
    simp [hz]
  | some mask =>
    rw [hc] at hsub
    obtain ⟨hm1, hm2, _⟩ := hsub
    have hm : mask.val = al.val - 1 := by simp at hm2; omega
    have hn : 0 < al.val := by simp at hm1; omega
    have zero (x : Usize) : x = 0#usize ↔ x.val = 0 :=
      ⟨fun h => by rw [h]; rfl, fun h => UScalar.eq_of_val_eq h⟩
    have small : len < size ↔ len.val < size.val := by scalar_tac
    simp [zero, UScalar.val_and, hm, hn, h1', small]
    split_ifs <;> simp_all

/-- For a power-of-two alignment `2^k`, the mask test is divisibility: no division is used. -/
theorem layout_mask_is_mod (x k : Nat) : x &&& (2 ^ k - 1) = x % 2 ^ k :=
  Nat.and_two_pow_sub_one_eq_mod x k

end UpCoreTransport
