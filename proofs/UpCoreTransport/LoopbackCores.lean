-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Loopback

/-!
# `up_core::transport` defaults and `Loopback` `Tx` / `Rx` implementations

* Generic `transport` helpers: `fail_closed`, `checked_commit_len`, `write_optional_payload`,
  `Tx::send`, `Rx::message`, and `Rx::recv`.
* Exact specifications for every `Tx` and `Rx` method on `Loopback`: `prepare_tx`, `retire_tx`,
  `reserve`, `slot_mut`, `commit` (including `zero_tail` and `SendOnly` immediate reclaim),
  `abort`, `prepare_rx`, `retire_rx`, `drain_mark`, `poll`, `meta`, `payload`, and `release`.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes

namespace UpCoreTransport

/-! ## Generic `up_core::transport` helpers and trait defaults -/

theorem transport_fail_closed_spec (code : status.UStatusCode) :
    transport.fail_closed code = ok (refusalStatus code) ∧ (refusalStatus code).raw ≠ 0#i32 := by
  refine ⟨?_, refusal_nonzero code⟩
  by_cases h : code.raw = 0#i32 <;>
    simp [transport.fail_closed, status.UStatusCode.impl.is_ok, status.UStatusCode.impl.INTERNAL,
      from_code_eq, refusalStatus, h]

theorem checked_commit_len_spec (expected : Option U32)
    (outcome : core.result.Result Usize status.UStatusCode) :
    ∃ r, transport.checked_commit_len expected outcome = ok r ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      match outcome with
      | .Err code => r = .Err (refusalStatus code)
      | .Ok len =>
        if 4294967295 < len.val then r = .Err (codeOf .OutOfRange)
        else match expected with
        | none => if len = 0#usize then r = .Ok none else r = .Err (codeOf .InvalidArgument)
        | some _ => r = .Ok (some (UScalar.cast .U32 len)) := by
  unfold transport.checked_commit_len
  cases outcome with
  | Err code =>
    exact ⟨.Err (refusalStatus code), by simp [(transport_fail_closed_spec code).1],
      (fun e he => by cases he; exact refusal_nonzero code), rfl⟩
  | Ok len =>
    by_cases hgt : 4294967295 < len.val
    · exact ⟨.Err (codeOf .OutOfRange),
        by simp [usize_to_u32_of_gt len hgt, status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
        (fun e he => by cases he; decide), by simp [hgt]⟩
    · have hle : len.val ≤ 4294967295 := by omega
      cases expected with
      | none =>
        by_cases hz : len = 0#usize
        · subst hz
          exact ⟨.Ok none, by simp [usize_to_u32_of_le 0#usize hle,
            show UScalar.cast .U32 0#usize = 0#u32 by apply UScalar.eq_of_val_eq; simp],
            (fun _ h => by cases h), by simp⟩
        · have hne : UScalar.cast .U32 len ≠ 0#u32 := fun heq => hz (UScalar.eq_of_val_eq (by
            have hv := congrArg UScalar.val heq
            rw [cast_usize_u32 len hle] at hv; exact hv))
          exact ⟨.Err (codeOf .InvalidArgument),
            by simp [usize_to_u32_of_le len hle, hne, status.UStatusCode.impl.INVALID_ARGUMENT,
              from_code_eq],
            (fun e he => by cases he; decide), by simp [hgt, hz]⟩
      | some _ =>
        exact ⟨.Ok (some (UScalar.cast .U32 len)), by simp [usize_to_u32_of_le len hle],
          (fun _ h => by cases h), by simp [hgt]⟩

theorem write_optional_payload_spec (slot : Slice U8) (payload : Option (Slice U8)) :
    ∃ r slot', transport.write_optional_payload slot payload = ok (r, slot') ∧
      match payload with
      | none => r = .Ok 0#usize ∧ slot' = slot
      | some bytes =>
        if bytes.val.length ≤ slot.val.length then
          r = .Ok (Slice.len bytes) ∧ slot'.val = overwrite slot.val bytes.val 0
        else
          r = .Err (codeOf .ResourceExhausted) ∧ slot' = slot := by
  unfold transport.write_optional_payload
  cases payload with
  | none => exact ⟨.Ok 0#usize, slot, rfl, rfl, rfl⟩
  | some bytes =>
    obtain ⟨⟨b, s'⟩, hcp, hp⟩ := copy_into_spec slot 0#usize bytes
    simp only [show (0#usize).val = 0 from rfl, Nat.zero_add] at hp
    by_cases hfit : bytes.val.length ≤ slot.val.length
    · rw [ite_eq_left hfit] at hp
      obtain ⟨rfl, hs'⟩ := hp
      exact ⟨.Ok (Slice.len bytes), s', by simp [hcp], by simp [hfit, hs']⟩
    · rw [ite_eq_right hfit] at hp
      simp only [Prod.mk.injEq] at hp
      obtain ⟨rfl, hs'⟩ := hp
      rw [hs'] at hcp
      exact ⟨.Err (codeOf .ResourceExhausted), slot,
        by simp [hcp, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
        by simp [hfit]⟩

/-- Totality contract for a `Tx` transport core. -/
def TxTotal {Self : Type} (inst : transport.Tx Self) : Prop :=
  (∀ s h m em, ∃ r s', inst.reserve s h m em = ok (r, s')) ∧
  (∀ s t, ∃ r back, inst.slot_mut s t = ok (r, back)) ∧
  (∀ s t w, ∃ r s', inst.commit s t w = ok (r, s')) ∧
  (∀ s t, ∃ r s', inst.abort s t = ok (r, s'))

/-- Totality contract for an `Rx` transport core. -/
def RxTotal {Self : Type} (inst : transport.Rx Self) : Prop :=
  (∀ s h mark, ∃ r s', inst.poll s h mark = ok (r, s')) ∧
  (∀ s l, ∃ r, inst.«meta» s l = ok r) ∧
  (∀ s l, ∃ r, inst.payload s l = ok r) ∧
  (∀ s l, ∃ r s', inst.release s l = ok (r, s'))

/-- `Tx::send` default implementation: converts `msg` to `FrameMetaRef`, validates it against the
pinned spec, reserves a slot with no encoded metadata, writes any payload, checks the commit
length, and commits (or aborts the reservation on any write/slot error). -/
theorem tx_send_default_spec {Self : Type} (inst : transport.Tx Self) (htot : TxTotal inst)
    (self : Self) (route : frame.RouteHandle) (msg : attributes.header.UMessage)
    (fmt : frame.WireFormatId) :
    ∃ r self', transport.Tx.send.default inst self route msg fmt = ok (r, self') ∧
      (∀ e, attributes.header.UMessage.impl.to_frame_meta_ref msg fmt = ok (.Err e) →
        r = .Err e ∧ self' = self) ∧
      (∀ fmr, attributes.header.UMessage.impl.to_frame_meta_ref msg fmt = ok (.Ok fmr) →
        (¬ SendOKRef fmr → r = .Err (codeOf .InvalidArgument) ∧ self' = self) ∧
        (SendOKRef fmr →
          ∃ rr s1, inst.reserve self route fmr none = ok (rr, s1) ∧
            match rr with
            | .Err code => r = .Err code ∧ self' = s1
            | .Ok token =>
              ∃ rs back, inst.slot_mut s1 token = ok (rs, back) ∧
                match rs with
                | .Err code => ∃ ra, inst.abort (back (.Err code)) token = ok (ra, self') ∧
                    r = .Err code
                | .Ok slot =>
                  ∃ ow slot1 rc,
                    transport.write_optional_payload slot msg.payload = ok (ow, slot1) ∧
                    transport.checked_commit_len fmr.payload_len ow = ok rc ∧
                    match rc with
                    | .Err code =>
                      ∃ ra, inst.abort (back (.Ok slot1)) token = ok (ra, self') ∧
                        r = .Err code
                    | .Ok wlen =>
                      ∃ rcm, inst.commit (back (.Ok slot1)) token wlen = ok (rcm, self') ∧
                        match rcm with
                        | .Ok () => r = .Ok ()
                        | .Err err => r = .Err err.status)) := by
  unfold transport.Tx.send.default
  obtain ⟨rm, hrm, -⟩ := umessage_to_frame_meta_ref_spec msg fmt
  cases rm with
  | Err code =>
    refine ⟨.Err code, self, by simp [hrm],
      fun e he => by rw [hrm] at he; simp only [ok.injEq, core.result.Result.Err.injEq] at he; exact ⟨congrArg _ he, rfl⟩,
      fun fmr hf => by rw [hrm] at hf; simp at hf⟩
  | Ok fmr =>
    by_cases hv : SendOKRef fmr
    case neg =>
      refine ⟨.Err (codeOf .InvalidArgument), self,
        by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_right hv, bind_ok],
        fun e he => by rw [hrm] at he; simp at he,
        fun fmr' hf => ?_⟩
      rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
      exact ⟨fun _ => ⟨rfl, rfl⟩, fun h => absurd h hv⟩
    obtain ⟨rr, s1, hres⟩ := htot.1 self route fmr none
    cases rr with
    | Err code =>
      refine ⟨.Err code, s1,
        by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_left hv, hres, bind_ok,
          uncurry_apply_pair],
        fun e he => by rw [hrm] at he; simp at he,
        fun fmr' hf => ?_⟩
      rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
      exact ⟨fun hn => absurd hv hn, fun _ => ⟨.Err code, s1, hres, rfl, rfl⟩⟩
    | Ok token =>
      obtain ⟨rs, back, hsm⟩ := htot.2.1 s1 token
      cases rs with
      | Err code =>
        obtain ⟨ra, s3, hab⟩ := htot.2.2.2 (back (.Err code)) token
        refine ⟨.Err code, s3,
          by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_left hv, hres, hsm, hab,
            bind_ok, uncurry_apply_pair],
          fun e he => by rw [hrm] at he; simp at he,
          fun fmr' hf => ?_⟩
        rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
        exact ⟨fun hn => absurd hv hn, fun _ => ⟨.Ok token, s1, hres, .Err code, back, hsm, ra, hab, rfl⟩⟩
      | Ok slot =>
        obtain ⟨ow, slot1, how, -⟩ := write_optional_payload_spec slot msg.payload
        obtain ⟨rc, hrc, -, -⟩ := checked_commit_len_spec fmr.payload_len ow
        cases rc with
        | Err code =>
          obtain ⟨ra, s3, hab⟩ := htot.2.2.2 (back (.Ok slot1)) token
          refine ⟨.Err code, s3,
            by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_left hv, hres, hsm, how,
              frame_ref_payload_len_spec, hrc, hab, bind_ok, uncurry_apply_pair],
            fun e he => by rw [hrm] at he; simp at he,
            fun fmr' hf => ?_⟩
          rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
          exact ⟨fun hn => absurd hv hn, fun _ =>
            ⟨.Ok token, s1, hres, .Ok slot, back, hsm, ow, slot1, .Err code, how, hrc, ra, hab, rfl⟩⟩
        | Ok wlen =>
          obtain ⟨rcm, s3, hcm⟩ := htot.2.2.1 (back (.Ok slot1)) token wlen
          cases rcm with
          | Ok u =>
            cases u
            refine ⟨.Ok (), s3,
              by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_left hv, hres, hsm, how,
                frame_ref_payload_len_spec, hrc, hcm, bind_ok, uncurry_apply_pair],
              fun e he => by rw [hrm] at he; simp at he,
              fun fmr' hf => ?_⟩
            rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
            exact ⟨fun hn => absurd hv hn, fun _ =>
              ⟨.Ok token, s1, hres, .Ok slot, back, hsm, ow, slot1, .Ok wlen, how, hrc, .Ok (), hcm, rfl⟩⟩
          | Err err =>
            refine ⟨.Err err.status, s3,
              by simp only [hrm, frame_ref_validate_for_send_spec, ite_eq_left hv, hres, hsm, how,
                frame_ref_payload_len_spec, hrc, hcm, lease_error_status_spec, bind_ok,
                uncurry_apply_pair],
              fun e he => by rw [hrm] at he; simp at he,
              fun fmr' hf => ?_⟩
            rw [hrm] at hf; simp only [ok.injEq, core.result.Result.Ok.injEq] at hf; subst hf
            exact ⟨fun hn => absurd hv hn, fun _ =>
              ⟨.Ok token, s1, hres, .Ok slot, back, hsm, ow, slot1, .Ok wlen, how, hrc, .Err err, hcm, rfl⟩⟩

/-- `Rx::message` default implementation: combines `meta` and `payload` into a borrowed `UMessage`. -/
theorem rx_message_default_spec {Self : Type} (inst : transport.Rx Self) (htot : RxTotal inst)
    (self : Self) (loan : lease.RxLease) :
    ∃ r, transport.Rx.message.default inst self loan = ok r ∧
      ∃ rm, inst.«meta» self loan = ok rm ∧
        match rm with
        | .Err e => r = .Err e
        | .Ok fmr =>
          ∃ rp, inst.payload self loan = ok rp ∧
            match rp with
            | .Err e => r = .Err e
            | .Ok p => r = .Ok ⟨some fmr.attributes, p⟩ := by
  unfold transport.Rx.message.default
  obtain ⟨rm, hrm⟩ := htot.2.1 self loan
  cases rm with
  | Err e => exact ⟨.Err e, by simp [hrm], .Err e, hrm, rfl⟩
  | Ok fmr =>
    obtain ⟨rp, hrp⟩ := htot.2.2.1 self loan
    cases rp with
    | Err e => exact ⟨.Err e, by simp [hrm, hrp], .Ok fmr, hrm, .Err e, hrp, rfl⟩
    | Ok p =>
      obtain ⟨ur', hur', rfl, -⟩ := attributes_ref_clone_spec fmr.attributes
      exact ⟨.Ok ⟨some fmr.attributes, p⟩,
        by simp [hrm, hrp, frame_ref_attributes_spec, hur', attributes.header.UMessage.impl.new],
        .Ok fmr, hrm, .Ok p, hrp, rfl⟩

/-- `Rx::recv` default implementation: polls, constructs `message`, invokes `visit` (failing closed
on error), and unconditionally releases any polled token. -/
theorem rx_recv_default_spec {Self T F : Type} (inst : transport.Rx Self) (htot : RxTotal inst)
    (hmsg : ∀ s l, ∃ rm, inst.message s l = ok rm)
    (fnInst : core.ops.function.FnOnce F attributes.header.UMessage
      (core.result.Result T status.UStatusCode))
    (self : Self) (route : frame.RouteHandle) (mark : frame.DrainMark) (visit : F)
    (hvis : ∀ m, ∃ rv, fnInst.call_once visit m = ok rv) :
    ∃ r self', transport.Rx.recv.default inst fnInst self route mark visit = ok (r, self') ∧
      ∃ rp s1, inst.poll self route mark = ok (rp, s1) ∧
        match rp with
        | .Err e => r = .Err e ∧ self' = s1
        | .Ok none => r = .Ok none ∧ self' = s1
        | .Ok (some token) =>
          ∃ rrel, inst.release s1 token = ok (rrel, self') ∧
            ∃ rmsg, inst.message s1 token = ok rmsg ∧
              match rmsg with
              | .Err e => r = .Err e
              | .Ok msg =>
                ∃ rv, fnInst.call_once visit msg = ok rv ∧
                  match rv with
                  | .Err code => r = .Err (refusalStatus code)
                  | .Ok val =>
                    match rrel with
                    | .Ok _ => r = .Ok (some val)
                    | .Err err => r = .Err err.status := by
  unfold transport.Rx.recv.default
  obtain ⟨rp, s1, hrp⟩ := htot.1 self route mark
  cases rp with
  | Err e => exact ⟨.Err e, s1, by simp [hrp], .Err e, s1, hrp, rfl, rfl⟩
  | Ok opt =>
    cases opt with
    | none => exact ⟨.Ok none, s1, by simp [hrp], .Ok none, s1, hrp, rfl, rfl⟩
    | some token =>
      obtain ⟨rmsg, hrmsg⟩ := hmsg s1 token
      obtain ⟨rrel, s2, hrel⟩ := htot.2.2.2 s1 token
      cases rmsg with
      | Err e =>
        cases rrel with
        | Ok u =>
          exact ⟨.Err e, s2, by simp [hrp, hrmsg, hrel],
            .Ok (some token), s1, hrp, .Ok u, hrel, .Err e, hrmsg, rfl⟩
        | Err err =>
          exact ⟨.Err e, s2, by simp [hrp, hrmsg, hrel],
            .Ok (some token), s1, hrp, .Err err, hrel, .Err e, hrmsg, rfl⟩
      | Ok msg =>
        obtain ⟨rv, hrv⟩ := hvis msg
        cases rv with
        | Err code =>
          cases rrel with
          | Ok u =>
            exact ⟨.Err (refusalStatus code), s2,
              by simp [hrp, hrmsg, hrv, (transport_fail_closed_spec code).1, hrel],
              .Ok (some token), s1, hrp, .Ok u, hrel, .Ok msg, hrmsg, .Err code, hrv, rfl⟩
          | Err err =>
            exact ⟨.Err (refusalStatus code), s2,
              by simp [hrp, hrmsg, hrv, (transport_fail_closed_spec code).1, hrel],
              .Ok (some token), s1, hrp, .Err err, hrel, .Ok msg, hrmsg, .Err code, hrv, rfl⟩
        | Ok val =>
          cases rrel with
          | Ok u =>
            exact ⟨.Ok (some val), s2, by simp [hrp, hrmsg, hrv, hrel],
              .Ok (some token), s1, hrp, .Ok u, hrel, .Ok msg, hrmsg, .Ok val, hrv, rfl⟩
          | Err err =>
            exact ⟨.Err err.status, s2,
              by simp [hrp, hrmsg, hrv, hrel, lease_error_status_spec],
              .Ok (some token), s1, hrp, .Err err, hrel, .Ok msg, hrmsg, .Ok val, hrv, rfl⟩

/-! ## `Loopback` `Tx` and `Rx` implementations -/

variable {S B N M : Usize}

abbrev lbTx (S B N M : Usize) : transport.Tx (LB S B N M) :=
  loopback.Loopback.Insts.Up_coreTransportTx S B N M
abbrev lbRx (S B N M : Usize) : transport.Rx (LB S B N M) :=
  loopback.Loopback.Insts.Up_coreTransportRx S B N M

open loopback.Loopback.Insts

theorem lb_prepare_tx_spec (lb : LB S B N M) (spec : frame.RouteSpec) (st : frame.RouteSetup) :
    ∃ r lb', Up_coreTransportTx.prepare_tx lb spec st = ok (r, lb') ∧
      ((directionAllows st.direction).1 = false → r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb) ∧
      ((directionAllows st.direction).1 = true →
        loopback.Loopback.impl.admit_route lb spec st = ok (r, lb')) := by
  unfold Up_coreTransportTx.prepare_tx
  simp only [setup_direction_spec, allows_send_spec, bind_ok]
  cases hd : (directionAllows st.direction).1 with
  | false =>
    exact ⟨.Err (codeOf .FailedPrecondition), lb,
      by simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq],
      fun _ => ⟨rfl, rfl⟩, fun h => by cases h⟩
  | true =>
    obtain ⟨r, lb', ha, -⟩ := admit_route_spec lb spec st
    exact ⟨r, lb', ha, (fun h => by cases h), fun _ => ha⟩

theorem lb_retire_tx_eq (lb : LB S B N M) (h : frame.RouteHandle) :
    Up_coreTransportTx.retire_tx lb h = loopback.Loopback.impl.retire_route lb h := rfl

theorem lb_prepare_rx_spec (lb : LB S B N M) (spec : frame.RouteSpec) (st : frame.RouteSetup) :
    ∃ r lb', Up_coreTransportRx.prepare_rx lb spec st = ok (r, lb') ∧
      ((directionAllows st.direction).2 = false → r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb) ∧
      ((directionAllows st.direction).2 = true →
        loopback.Loopback.impl.admit_route lb spec st = ok (r, lb')) := by
  unfold Up_coreTransportRx.prepare_rx
  simp only [setup_direction_spec, allows_receive_spec, bind_ok]
  cases hd : (directionAllows st.direction).2 with
  | false =>
    exact ⟨.Err (codeOf .FailedPrecondition), lb,
      by simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq],
      fun _ => ⟨rfl, rfl⟩, fun h => by cases h⟩
  | true =>
    obtain ⟨r, lb', ha, -⟩ := admit_route_spec lb spec st
    exact ⟨r, lb', ha, (fun h => by cases h), fun _ => ha⟩

theorem lb_retire_rx_eq (lb : LB S B N M) (h : frame.RouteHandle) :
    Up_coreTransportRx.retire_rx lb h = loopback.Loopback.impl.retire_route lb h := rfl

theorem lb_drain_profile_spec (lb : LB S B N M) (h : frame.RouteHandle) :
    Up_coreTransportRx.drain_profile lb h =
      ok (match openRoute lb h with
          | none => .Err (codeOf .NotFound)
          | some e =>
            if (directionAllows e.direction).2 = true then .Ok .CommitOrdered
            else .Err (codeOf .FailedPrecondition)) := by
  unfold Up_coreTransportRx.drain_profile
  rw [route_spec, bind_ok]
  cases openRoute lb h with
  | none => rfl
  | some e =>
    simp only [allows_receive_spec, bind_ok]
    cases (directionAllows e.direction).2 <;>
      simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq]

theorem lb_drain_mark_eq (lb : LB S B N M) :
    Up_coreTransportRx.drain_mark lb = ok lb.lanes.next_sequence := rfl

/-- `Tx::reserve` on `Loopback`: validates the route/header/size/text/encoded-metadata budgets via
`check_send_route`, claims a slot in `LeaseTable`, wipes its payload bytes to zero, writes
canonical metadata, stores any encoded metadata bytes, and records the route's access class. -/
theorem lb_reserve_spec (lb : LB S B N M) (h : frame.RouteHandle) (m : frame.FrameMetaRef)
    (encoded_meta : Option (Slice U8)) :
    ∃ r lb', Up_coreTransportTx.reserve lb h m encoded_meta = ok (r, lb') ∧
      ∃ rchk, loopback.Loopback.impl.check_send_route lb h m encoded_meta = ok rchk ∧
        match rchk with
        | .Err e => r = .Err e ∧ lb' = lb
        | .Ok (cap, acc) =>
          ∃ rr lt, lease.LeaseTable.impl.reserve lb.lanes h cap = ok (rr, lt) ∧
            match rr with
            | .Err e => r = .Err e ∧ lb' = lb
            | .Ok tok =>
              r = .Ok tok ∧
              lb'.lanes = lt ∧
              lb'.routes = lb.routes ∧
              lb'.next_commit_ack_loss = lb.next_commit_ack_loss ∧
              lb'.slots = lb.slots.set (UScalar.cast .Usize tok.slot) (zeroSlot B) ∧
              lb'.slot_access = lb.slot_access.set (UScalar.cast .Usize tok.slot) acc ∧
              (∀ k, k ≠ tok.slot.val → slotMeta lb' k = slotMeta lb k) ∧
              (tok.slot.val < S.val → ∃ mf, slotMeta lb' tok.slot.val = some mf ∧
                frameMetaRefView mf = m) ∧
              (∀ k, k ≠ tok.slot.val → lb'.encoded_metas.val[k]? = lb.encoded_metas.val[k]?) ∧
              (tok.slot.val < S.val → ∃ em, lb'.encoded_metas.val[tok.slot.val]? = some em ∧
                EncodedMetaStored em encoded_meta) := by
  unfold Up_coreTransportTx.reserve
  obtain ⟨rchk, hrchk, hchk⟩ := check_send_route_spec lb h m encoded_meta
  cases rchk with
  | Err e =>
    exact ⟨.Err e, lb, by simp [hrchk], .Err e, hrchk, rfl, rfl⟩
  | Ok info =>
    rcases info with ⟨cap, acc⟩
    have hfits : TokenFits N m.attributes ∧ TraceFits M m.attributes := by
      cases ho : openRoute lb h with
      | none => rw [ho] at hchk; cases hchk
      | some e =>
        rw [ho] at hchk
        have hok := hchk.2.2.2.2.2.2 cap acc rfl
        exact ⟨hok.2.2.2.2.2.2.2.1, hok.2.2.2.2.2.2.2.2.1⟩
    obtain ⟨rr, lt, hres, hresp⟩ := reserve_spec lb.lanes h cap
    cases rr with
    | Err e =>
      have hlt_eq : lt = lb.lanes := hresp.1
      subst hlt_eq
      exact ⟨.Err e, lb, by simp [hrchk, hres], .Ok (cap, acc), hrchk, .Err e, lb.lanes, hres,
        rfl, rfl⟩
    | Ok tok =>
      let idx := UScalar.cast .Usize tok.slot
      let lb1 : LB S B N M := { lb with lanes := lt, slots := lb.slots.set idx (zeroSlot B) }
      obtain ⟨lb2, hsm, hlanes2, hslots2, hem2, hacc2, hroutes2, hack2, hmeta_ne, hmeta_self⟩ :=
        set_meta_ref_spec lb1 idx m hfits.1 hfits.2
      obtain ⟨lb3, hsem, hlanes3, hslots3, hmetas3, hmp3, hacc3, hroutes3, hack3, hem_ne, hem_self⟩ :=
        set_encoded_meta_spec lb2 idx encoded_meta
      let lb4 : LB S B N M := { lb3 with slot_access := lb3.slot_access.set idx acc }
      have hsm_eq : ∀ k, slotMeta lb4 k = slotMeta lb2 k := by
        intro k; simp [slotMeta, lb4, hmetas3, hmp3]
      refine ⟨.Ok tok, lb4, ?_, .Ok (cap, acc), hrchk, .Ok tok, lt, hres,
        rfl, hlanes3.trans hlanes2, hroutes3.trans hroutes2, hack3.trans hack2,
        hslots3.trans hslots2, by simp only [lb4, hacc3, hacc2, lb1, idx], ?_, ?_, ?_, ?_⟩
      · simp only [hrchk, hres, uncurry_apply_pair, tx_slot_spec, lift, wipe_bytes_spec, bind_ok]
        change (do let self2 ← loopback.Loopback.impl.set_meta_ref lb1 idx m
                   let self3 ← loopback.Loopback.impl.set_encoded_meta self2 idx encoded_meta
                   let self4 ← loopback.Loopback.impl.set_slot_access self3 idx acc
                   ok (core.result.Result.Ok tok, self4)) = _
        rw [hsm]
        simp [hsem, set_slot_access_spec, lb4]
      · intro k hk
        rw [hsm_eq]
        exact hmeta_ne k (by rw [cast_u32_usize]; exact hk)
      · intro hltS
        rw [hsm_eq]
        simpa [idx, cast_u32_usize] using hmeta_self (by simp only [idx, cast_u32_usize]; exact hltS)
      · intro k hk
        have := hem_ne k (by simp only [idx, cast_u32_usize]; exact hk)
        simpa [lb4, hem2, lb1] using this
      · intro hltS
        simpa [lb4, idx, cast_u32_usize] using hem_self (by simp only [idx, cast_u32_usize]; exact hltS)

private theorem setSlice_zero_eq (dst bytes : List U8) (hfit : bytes.length ≤ dst.length) :
    List.setSlice! dst 0 bytes = bytes ++ dst.drop bytes.length := by
  apply List.ext_getElem
  · simp only [List.length_setSlice!, List.length_append, List.length_drop]; omega
  · intro j hj1 hj2
    have hj : j < dst.length := by rwa [List.length_setSlice!] at hj1
    by_cases h : j < bytes.length
    · have hm : (List.setSlice! dst 0 bytes)[j]'hj1 = bytes[j]'h := by simp_lists
      rw [hm, List.getElem_append_left h]
    · have hs : (List.setSlice! dst 0 bytes)[j]'hj1 = dst[j]'hj := by simp_lists
      rw [hs, List.getElem_append_right (by omega), List.getElem_drop]
      congr 1; omega

/-- `Tx::slot_mut` on `Loopback`: refuses non-live tokens with `FailedPrecondition` leaving `lb`
unchanged; for a live reservation whose capacity fits in `MTU`, lends `slot.bytes[0..cap]` and
preserves bytes `[cap..MTU]` on write-back. -/
theorem lb_slot_mut_spec (lb : LB S B N M) (res : lease.TxReservation) :
    ∃ sr back, Up_coreTransportTx.slot_mut lb res = ok (sr, back) ∧
      (∀ x, (back x).lanes = lb.lanes ∧ (back x).metas = lb.metas ∧
        (back x).meta_present = lb.meta_present ∧ (back x).encoded_metas = lb.encoded_metas ∧
        (back x).slot_access = lb.slot_access ∧ (back x).routes = lb.routes ∧
        (back x).next_commit_ack_loss = lb.next_commit_ack_loss) ∧
      match liveTx lb.lanes res with
      | none => sr = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some c => ∀ slot, lb.slots.val[res.slot.val]? = some slot → c.capacity.val ≤ B.val →
          ∃ b, sr = .Ok b ∧ b.val = slot.bytes.val.take c.capacity.val ∧
            ∀ b', b'.val.length = c.capacity.val →
              ∃ slot', (back (.Ok b')).slots.val = lb.slots.val.set res.slot.val slot' ∧
                slot'.bytes.val = b'.val ++ slot.bytes.val.drop c.capacity.val := by
  unfold Up_coreTransportTx.slot_mut
  rw [reserved_spec, bind_ok]
  cases hl : liveTx lb.lanes res with
  | none =>
    exact ⟨.Err (codeOf .FailedPrecondition), fun _ => lb, rfl,
      fun _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, rfl, fun _ => rfl⟩
  | some c =>
    simp only [tx_slot_spec, lift, Array.to_slice_mut, core.slice.Slice.get_mut,
      core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
      bind_ok, uncurry_apply_pair]
    cases hs : (Array.to_slice lb.slots).val[res.slot.val]? with
    | none =>
      have hs' : lb.slots.val[res.slot.val]? = none := by simpa [Array.to_slice] using hs
      refine ⟨.Err (codeOf .Internal),
        fun _ => { lb with slots := lb.slots.from_slice (lb.slots.to_slice.set_opt (UScalar.cast .Usize res.slot) none) },
        by simp [status.UStatusCode.impl.INTERNAL, from_code_eq],
        fun _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun slot hslot => by rw [hs'] at hslot; cases hslot⟩
    | some slot =>
      have hs' : lb.slots.val[res.slot.val]? = some slot := by simpa [Array.to_slice] using hs
      simp only [core.slice.index.SliceIndexRangeToUsizeSlice.get_mut, Slice.length, Array.to_slice,
        cast_u32_usize]
      by_cases hcap : c.capacity.val ≤ B.val
      · have hle_len : c.capacity.val ≤ slot.bytes.val.length := by rw [array_len]; exact hcap
        let room : Slice U8 := Slice.from (slot.bytes.val.slice 0 c.capacity.val)
          (by simp [List.slice, List.length_take]; scalar_tac)
        have hroom_val : room.val = slot.bytes.val.take c.capacity.val := by
          simp [room, List.slice]
        let backFn : core.result.Result (Slice U8) status.UStatusCode → LB S B N M := fun r1 =>
          let chosen : Slice U8 := match r1 with
            | .Ok s3 => s3
            | _ => Slice.from (slot.bytes.val.take c.capacity.val) (by simp [List.length_take]; scalar_tac)
          let newSlice : Slice U8 :=
            if chosen.val.length = c.capacity.val then
              Slice.from (List.setSlice! slot.bytes.val 0 chosen.val)
                (by rw [List.length_setSlice!, array_len]; scalar_tac)
            else Slice.from slot.bytes.val (by rw [array_len]; scalar_tac)
          let newSlots := lb.slots.from_slice
            ((Slice.from lb.slots.val (by rw [array_len]; scalar_tac)).set_opt (UScalar.cast .Usize res.slot)
              (some { bytes := slot.bytes.from_slice newSlice }))
          { lb with slots := newSlots }
        refine ⟨.Ok room, backFn, ?_, fun _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, ?_⟩
        · simp only [Slice.from_val, array_len, hcap, ↓reduceIte, bind_ok, uncurry_apply_pair,
            ok.injEq, Prod.mk.injEq]
          refine ⟨rfl, funext fun r1 => ?_⟩
          cases r1 with
          | Ok s3 =>
            by_cases hlen : s3.val.length = c.capacity.val <;> simp [backFn, hlen]
          | Err _ =>
            simp [backFn, List.slice]
        · intro slot0 hslot0 _
          rw [hs'] at hslot0; cases hslot0
          refine ⟨room, rfl, hroom_val, fun b' hb' => ?_⟩
          have hset_len : (List.setSlice! slot.bytes.val 0 b'.val).length = B.val := by
            rw [List.length_setSlice!, array_len]
          let bytes' : Std.Array U8 B := Array.from_slice slot.bytes
            (Slice.from (List.setSlice! slot.bytes.val 0 b'.val) (by rw [hset_len]; scalar_tac))
          refine ⟨⟨bytes'⟩, ?_, ?_⟩
          · have hfrom : lb.slots.from_slice ((Array.to_slice lb.slots).set_opt (UScalar.cast .Usize res.slot) (some ⟨bytes'⟩)) =
                lb.slots.set (UScalar.cast .Usize res.slot) ⟨bytes'⟩ := from_slice_set _ _ _
            have hstep : (backFn (.Ok b')).slots =
                lb.slots.set (UScalar.cast .Usize res.slot) ⟨bytes'⟩ := by
              simpa [backFn, hb', bytes', Array.to_slice] using hfrom
            rw [hstep, Array.set_val_eq, cast_u32_usize]
          · have hv := Array.from_slice_val slot.bytes
              (Slice.from (List.setSlice! slot.bytes.val 0 b'.val) (by rw [hset_len]; scalar_tac))
              (by simp [hset_len])
            change bytes'.val = _
            rw [hv, Slice.from_val, setSlice_zero_eq slot.bytes.val b'.val (by rw [hb']; exact hle_len), hb']
      · let errSlots := lb.slots.from_slice
          ((Slice.from lb.slots.val (by rw [array_len]; scalar_tac)).set_opt (UScalar.cast .Usize res.slot)
            (some { bytes := slot.bytes.from_slice (Slice.from slot.bytes.val (by rw [array_len]; scalar_tac)) }))
        refine ⟨.Err (codeOf .Internal), fun _ => { lb with slots := errSlots },
          by simp [hcap, status.UStatusCode.impl.INTERNAL, from_code_eq, errSlots],
          fun _ => ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, fun _ _ hle => absurd hle hcap⟩

/-- `Tx::abort` on `Loopback`: delegates to `LeaseTable::abort`, wiping the slot on success. -/
theorem lb_abort_spec (lb : LB S B N M) (res : lease.TxReservation) :
    ∃ r lt, lease.LeaseTable.impl.abort lb.lanes res = ok (r, lt) ∧
      Up_coreTransportTx.abort lb res = ok (r, match r with
        | .Ok _ => wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot)
        | .Err _ => { lb with lanes := lt }) := by
  unfold Up_coreTransportTx.abort
  obtain ⟨r, lt, ha, -⟩ := abort_spec lb.lanes res
  refine ⟨r, lt, ha, ?_⟩
  cases r with
  | Ok u =>
    cases u
    simp only [tx_slot_spec, lift, ha, uncurry_apply_pair, wipe_spec, bind_ok]
  | Err e =>
    simp only [tx_slot_spec, lift, ha, uncurry_apply_pair, bind_ok]

/-- Written payload byte length (`0` when payload is absent). -/
def writtenLen : Option U32 → U32
  | none => 0#u32
  | some n => n

/-- `Tx::commit` on `Loopback`:
* Non-live reservations are rejected via `rejectTx` leaving `lb` unchanged.
* Closed routes or unadmitted payload lengths abort & wipe the slot and return `leaseConsumed`.
* Valid commits zero the slot tail `[commit_bytes..MTU]`, advance the lease table, immediately
  discard and wipe on `SendOnly` routes, and when `next_commit_ack_loss ≠ 0` clear the fault flag
  and return `leaseUncertain` after exposure. -/
theorem lb_commit_spec (lb : LB S B N M) (res : lease.TxReservation) (w : Option U32) :
    ∃ r lb', Up_coreTransportTx.commit lb res w = ok (r, lb') ∧
      match liveTx lb.lanes res with
      | none => r = .Err (rejectTx lb.lanes.origin res) ∧ lb' = lb
      | some c =>
        match openRoute lb c.route with
        | none =>
          ∃ lt, lease.LeaseTable.impl.abort lb.lanes res = ok (.Ok (), lt) ∧
            r = .Err (leaseConsumed (codeOf .NotFound)) ∧
            lb' = wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot)
        | some e =>
          ∃ m, lb.metas.val[res.slot.val]? = some m ∧
            (Admits e.sizing m.payload_len w →
              ∃ slots1,
                (∀ k, k ≠ res.slot.val → slots1.val[k]? = lb.slots.val[k]?) ∧
                (∀ s0, lb.slots.val[res.slot.val]? = some s0 →
                  ∃ s1, slots1.val[res.slot.val]? = some s1 ∧
                    s1.bytes.val = zeroTailList s0.bytes.val (writtenLen w).val) ∧
                ∃ rc lt, lease.LeaseTable.impl.commit lb.lanes res (writtenLen w) = ok (rc, lt) ∧
                  let lb1 : LB S B N M :=
                    { lb with
                      lanes := lt,
                      slots := slots1,
                      metas := lb.metas.set (UScalar.cast .Usize res.slot) ({ m with payload_len := w }) }
                  match rc with
                  | .Ok () =>
                    if lb.next_commit_ack_loss ≠ 0#i32 then
                      r = .Err (leaseUncertain ⟨lb.next_commit_ack_loss⟩) ∧
                      if (directionAllows e.direction).2 = true then
                        lb' = { lb1 with next_commit_ack_loss := 0#i32 }
                      else
                        ∃ d lt', lease.LeaseTable.impl.discard lt res.slot c.route = ok (d, lt') ∧
                          lb' = wiped { lb1 with lanes := lt', next_commit_ack_loss := 0#i32 }
                            (UScalar.cast .Usize res.slot)
                    else
                      if (directionAllows e.direction).2 = true then
                        r = .Ok () ∧ lb' = lb1
                      else
                        ∃ d lt', lease.LeaseTable.impl.discard lt res.slot c.route = ok (d, lt') ∧
                          r = .Ok () ∧ lb' = wiped { lb1 with lanes := lt' } (UScalar.cast .Usize res.slot)
                  | .Err err =>
                    r = .Err err ∧
                    lb' = if err.token.isNone then wiped lb1 (UScalar.cast .Usize res.slot) else lb1) ∧
            (¬ Admits e.sizing m.payload_len w →
              ∃ lt, lease.LeaseTable.impl.abort lb.lanes res = ok (.Ok (), lt) ∧
                r = .Err (leaseConsumed (codeOf .InvalidArgument)) ∧
                lb' = wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot)) := by
  unfold Up_coreTransportTx.commit
  rw [reserved_spec, bind_ok]
  cases hl : liveTx lb.lanes res with
  | none =>
    exact ⟨.Err (rejectTx lb.lanes.origin res), lb,
      by simp [loopback_origin_spec, reject_tx_spec], rfl, rfl⟩
  | some c =>
    obtain ⟨-, hcell, -, -⟩ := liveCell_some (liveTx_some hl).1
    have hltS : res.slot.val < S.val := by have := getElem?_lt hcell; rwa [array_len] at this
    have hml : res.slot.val < lb.metas.val.length := by rw [array_len]; exact hltS
    have hsl : res.slot.val < lb.slots.val.length := by rw [array_len]; exact hltS
    have hm_get : lb.metas.val[res.slot.val]? = some (lb.metas.val[res.slot.val]'hml) :=
      List.getElem?_eq_getElem hml
    have hm_slice : (Array.to_slice lb.metas).val[res.slot.val]? =
        some (lb.metas.val[res.slot.val]'hml) := by simp [Array.to_slice, hm_get]
    have hs_get : lb.slots.val[res.slot.val]? = some (lb.slots.val[res.slot.val]'hsl) :=
      List.getElem?_eq_getElem hsl
    have hs_slice : (Array.to_slice lb.slots).val[res.slot.val]? =
        some (lb.slots.val[res.slot.val]'hsl) := by simp [Array.to_slice, hs_get]
    set m := lb.metas.val[res.slot.val]'hml
    set s0 := lb.slots.val[res.slot.val]'hsl
    simp only [uncurry_apply_pair, tx_slot_spec, lift, route_spec, bind_ok]
    cases ho : openRoute lb c.route with
    | none =>
      obtain ⟨ra, lt, hab, habp⟩ := abort_spec lb.lanes res
      rw [hl] at habp
      obtain ⟨rfl, -⟩ := habp
      refine ⟨.Err (leaseConsumed (codeOf .NotFound)),
        wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot),
        by simp [hab, wipe_spec, lease_error_consumed_spec],
        lt, hab, rfl, rfl⟩
    | some e =>
      obtain ⟨had_ok, had_err⟩ := record_written_spec m e.sizing w
      by_cases had : Admits e.sizing m.payload_len w
      · have hrw := had_ok had
        obtain ⟨tailOut, hzt, hzt_val⟩ :=
          zero_tail_spec (Array.to_slice s0.bytes) (UScalar.cast .Usize (writtenLen w))
        have hzt_len : tailOut.val.length = B.val := by
          rw [hzt_val, zeroTailList_length]; simp [Array.to_slice]
        let s1 : loopback.Slot B := ⟨Array.from_slice s0.bytes tailOut⟩
        have hs1_bytes : s1.bytes.val = zeroTailList s0.bytes.val (writtenLen w).val := by
          have hv := Array.from_slice_val s0.bytes tailOut hzt_len
          change (Array.from_slice s0.bytes tailOut).val = _
          rw [hv, hzt_val]; simp [Array.to_slice]
        let slots1 := lb.slots.set (UScalar.cast .Usize res.slot) s1
        have hslots1_ne : ∀ k, k ≠ res.slot.val → slots1.val[k]? = lb.slots.val[k]? := by
          intro k hk
          simp only [slots1, Array.set_val_eq, cast_u32_usize]
          exact List.getElem?_set_ne (Ne.symm hk)
        have hslots1_self : ∀ s, lb.slots.val[res.slot.val]? = some s →
            ∃ s', slots1.val[res.slot.val]? = some s' ∧
              s'.bytes.val = zeroTailList s.bytes.val (writtenLen w).val := by
          intro s hs; rw [hs_get] at hs; cases hs
          exact ⟨s1, by simp only [slots1, Array.set_val_eq, cast_u32_usize,
            List.getElem?_set_self hsl], hs1_bytes⟩
        obtain ⟨rc, lt, hcm, -⟩ := commit_spec lb.lanes res (writtenLen w)
        let metas1 := lb.metas.set (UScalar.cast .Usize res.slot) { m with payload_len := w }
        let lb1 : LB S B N M := { lb with lanes := lt, slots := slots1, metas := metas1 }
        cases rc with
        | Ok u =>
          cases u
          by_cases hack : lb.next_commit_ack_loss = 0#i32
          · cases hdir : (directionAllows e.direction).2 with
            | true =>
              refine ⟨.Ok (), lb1, ?_, m, hm_get,
                fun _ => ⟨slots1, hslots1_ne, hslots1_self, .Ok (), lt, hcm,
                  by simp [hack, hdir, lb1, metas1]⟩,
                fun hn => absurd had hn⟩
              simp only [allows_receive_spec, hdir, Array.to_slice_mut, core.slice.Slice.get_mut,
                core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
                uncurry_apply_pair, hm_slice, hrw, from_slice_set, hs_slice, bind_ok]
              dsimp only [lb1, metas1, slots1, s1]
              clear had_ok had_err had hrw hzt_val hzt_len hs1_bytes hslots1_ne hslots1_self
              cases w <;> simp only [writtenLen] at hzt hcm <;> simp [hzt, hcm, hack]
            | false =>
              obtain ⟨d, lt', hd, -⟩ := discard_spec lt res.slot c.route
              refine ⟨.Ok (), wiped { lb1 with lanes := lt' } (UScalar.cast .Usize res.slot),
                ?_, m, hm_get,
                fun _ => ⟨slots1, hslots1_ne, hslots1_self, .Ok (), lt, hcm,
                  by simp only [hack, ne_eq, not_true_eq_false, ↓reduceIte, hdir, Bool.false_eq_true]
                     exact ⟨d, lt', hd, trivial, by simp [lb1, metas1, hack]⟩⟩,
                fun hn => absurd had hn⟩
              simp only [allows_receive_spec, hdir, Array.to_slice_mut, core.slice.Slice.get_mut,
                core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
                uncurry_apply_pair, hm_slice, hrw, from_slice_set, hs_slice, wipe_spec, bind_ok]
              dsimp only [lb1, metas1, slots1, s1]
              clear had_ok had_err had hrw hzt_val hzt_len hs1_bytes hslots1_ne hslots1_self
              cases w <;> simp only [writtenLen] at hzt hcm <;> simp [hzt, hcm, hd, hack]
          · cases hdir : (directionAllows e.direction).2 with
            | true =>
              refine ⟨.Err (leaseUncertain ⟨lb.next_commit_ack_loss⟩),
                { lb1 with next_commit_ack_loss := 0#i32 }, ?_, m, hm_get,
                fun _ => ⟨slots1, hslots1_ne, hslots1_self, .Ok (), lt, hcm,
                  by simp [hack, hdir, lb1, metas1]⟩,
                fun hn => absurd had hn⟩
              simp only [allows_receive_spec, hdir, Array.to_slice_mut, core.slice.Slice.get_mut,
                core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
                uncurry_apply_pair, hm_slice, hrw, from_slice_set, hs_slice,
                status.UStatusCode.impl.from_raw, (lease_error_uncertain_spec _ _).1, bind_ok]
              dsimp only [lb1, metas1, slots1, s1]
              clear had_ok had_err had hrw hzt_val hzt_len hs1_bytes hslots1_ne hslots1_self
              cases w <;> simp only [writtenLen] at hzt hcm <;> simp [hzt, hcm, hack]
            | false =>
              obtain ⟨d, lt', hd, -⟩ := discard_spec lt res.slot c.route
              refine ⟨.Err (leaseUncertain ⟨lb.next_commit_ack_loss⟩),
                wiped { lb1 with lanes := lt', next_commit_ack_loss := 0#i32 } (UScalar.cast .Usize res.slot),
                ?_, m, hm_get,
                fun _ => ⟨slots1, hslots1_ne, hslots1_self, .Ok (), lt, hcm,
                  by simp only [ne_eq, hack, not_false_eq_true, ↓reduceIte, hdir, Bool.false_eq_true]
                     exact ⟨trivial, d, lt', hd, rfl⟩⟩,
                fun hn => absurd had hn⟩
              simp only [allows_receive_spec, hdir, Array.to_slice_mut, core.slice.Slice.get_mut,
                core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
                uncurry_apply_pair, hm_slice, hrw, from_slice_set, hs_slice, wipe_spec,
                status.UStatusCode.impl.from_raw, (lease_error_uncertain_spec _ _).1, bind_ok]
              dsimp only [lb1, metas1, slots1, s1]
              clear had_ok had_err had hrw hzt_val hzt_len hs1_bytes hslots1_ne hslots1_self
              cases w <;> simp only [writtenLen] at hzt hcm <;> simp [hzt, hcm, hd, hack]
        | Err err =>
          refine ⟨.Err err,
            if err.token.isNone then wiped lb1 (UScalar.cast .Usize res.slot) else lb1,
            ?_, m, hm_get,
            fun _ => ⟨slots1, hslots1_ne, hslots1_self, .Err err, lt, hcm, rfl, rfl⟩,
            fun hn => absurd had hn⟩
          simp only [allows_receive_spec, Array.to_slice_mut, core.slice.Slice.get_mut,
            core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
            uncurry_apply_pair, hm_slice, hrw, from_slice_set, hs_slice, lease_error_token_spec,
            bind_ok]
          dsimp only [lb1, metas1, slots1, s1]
          clear had_ok had_err had hrw hzt_val hzt_len hs1_bytes hslots1_ne hslots1_self
          rcases err with ⟨estatus, eexp, etok⟩
          cases w <;> simp only [writtenLen] at hzt hcm <;>
            cases etok <;> simp [hzt, hcm, core.option.Option.is_none, wipe_spec]
      · have hrw := had_err had
        obtain ⟨ra, lt, hab, habp⟩ := abort_spec lb.lanes res
        rw [hl] at habp
        obtain ⟨rfl, -⟩ := habp
        have hm_set_self : lb.metas.set (UScalar.cast .Usize res.slot) m = lb.metas := by
          apply Std.Array.ext
          rw [Array.set_val_eq, cast_u32_usize]
          exact List.set_getElem_self hml
        refine ⟨.Err (leaseConsumed (codeOf .InvalidArgument)),
          wiped { lb with lanes := lt } (UScalar.cast .Usize res.slot),
          ?_, m, hm_get, fun h => absurd h had, fun _ => ⟨lt, hab, rfl, rfl⟩⟩
        simp only [allows_receive_spec, Array.to_slice_mut, core.slice.Slice.get_mut,
          core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, cast_u32_usize,
          uncurry_apply_pair, hm_slice, hrw, from_slice_set, hm_set_self, hab, wipe_spec,
          lease_error_consumed_spec, bind_ok]

/-- `Rx::poll` on `Loopback`: checks route existence (`NotFound`) and receive direction
(`FailedPrecondition`), then takes the oldest eligible ready frame via `LeaseTable::take_ready`. -/
theorem lb_poll_spec (lb : LB S B N M) (h : frame.RouteHandle) (mark : frame.DrainMark) :
    ∃ r lb', Up_coreTransportRx.poll lb h mark = ok (r, lb') ∧
      match openRoute lb h with
      | none => r = .Err (codeOf .NotFound) ∧ lb' = lb
      | some e =>
        if (directionAllows e.direction).2 = true then
          ∃ o lt, lease.LeaseTable.impl.take_ready lb.lanes h mark = ok (o, lt) ∧
            r = .Ok o ∧ lb' = { lb with lanes := lt }
        else
          r = .Err (codeOf .FailedPrecondition) ∧ lb' = lb := by
  unfold Up_coreTransportRx.poll
  rw [route_spec, bind_ok]
  cases ho : openRoute lb h with
  | none => exact ⟨.Err (codeOf .NotFound), lb, rfl, rfl, rfl⟩
  | some e =>
    simp only [allows_receive_spec, bind_ok]
    cases hd : (directionAllows e.direction).2 with
    | false =>
      exact ⟨.Err (codeOf .FailedPrecondition), lb,
        by simp [status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq], rfl, rfl⟩
    | true =>
      obtain ⟨o, lt, ht, -⟩ := take_ready_spec lb.lanes h mark
      exact ⟨.Ok o, { lb with lanes := lt }, by simp [ht], o, lt, ht, rfl, rfl⟩

/-- `Rx::meta` on `Loopback`: returns the borrowed `FrameMetaRef` for a live loan whose metadata is
present. -/
theorem lb_meta_spec (lb : LB S B N M) (loan : lease.RxLease) :
    Up_coreTransportRx.meta lb loan =
      ok (match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | none => .Err (codeOf .FailedPrecondition)
          | some _ =>
            match slotMeta lb loan.slot.val with
            | some m => .Ok (frameMetaRefView m)
            | none => .Err (codeOf .Internal)) := by
  unfold Up_coreTransportRx.meta slotMeta
  rw [ready_len_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rfl
  | some c =>
    simp only [rx_slot_spec, lift, array_get_eq, cast_u32_usize, bind_ok,
      status.UStatusCode.impl.INTERNAL, from_code_eq]
    cases lb.meta_present.val[loan.slot.val]? with
    | none => rfl
    | some b =>
      cases lb.metas.val[loan.slot.val]? with
      | none => cases b <;> rfl
      | some m =>
        cases b with
        | false => rfl
        | true => simp [as_frame_ref_eq]

/-- `Rx::metadata_bytes` on `Loopback`: returns any original encoded metadata bytes captured at
`Tx::reserve` time for a live loan. -/
theorem lb_metadata_bytes_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ r, Up_coreTransportRx.metadata_bytes lb loan = ok r ∧
      match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (codeOf .FailedPrecondition)
      | some _ =>
        match lb.encoded_metas.val[loan.slot.val]? with
        | none => r = .Err (codeOf .Internal)
        | some em =>
          if em.present = false then r = .Ok none
          else em.len.val ≤ 256 →
            ∃ b, r = .Ok (some b) ∧ b.val = em.bytes.val.take em.len.val := by
  unfold Up_coreTransportRx.metadata_bytes
  rw [ready_len_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨.Err (codeOf .FailedPrecondition), rfl, rfl⟩
  | some c =>
    simp only [rx_slot_spec, lift, array_get_eq, cast_u32_usize, bind_ok,
      status.UStatusCode.impl.INTERNAL, from_code_eq]
    cases hem : lb.encoded_metas.val[loan.slot.val]? with
    | none => exact ⟨.Err (codeOf .Internal), rfl, rfl⟩
    | some em =>
      cases hp : em.present with
      | false => exact ⟨.Ok none, by simp [hp], by simp [hp]⟩
      | true =>
        simp only [hp, Bool.true_eq_false, ↓reduceIte, core.slice.Slice.get,
          core.slice.index.SliceIndexRangeToUsizeSlice.get, Slice.length, Array.to_slice,
          cast_u32_usize]
        by_cases hle : em.len.val ≤ 256
        · let view : Slice U8 := Slice.from (em.bytes.val.slice 0 em.len.val)
            (by simp [List.slice, List.length_take]; scalar_tac)
          refine ⟨.Ok (some view), by simp [hle, view],
            fun _ => ⟨view, rfl, by simp [view, List.slice]⟩⟩
        · exact ⟨.Err (codeOf .Internal), by simp [hle], fun h => absurd h hle⟩

/-- `Rx::lease_evidence` on `Loopback`: returns per-arrival alignment, extent, initialized length,
generation, and access class for a live loan. -/
theorem lb_lease_evidence_spec (lb : LB S B N M) (loan : lease.RxLease) :
    Up_coreTransportRx.lease_evidence lb loan =
      ok (match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
          | none => .Err (codeOf .FailedPrecondition)
          | some c =>
            match lb.slot_access.val[loan.slot.val]? with
            | none => .Err (codeOf .Internal)
            | some acc =>
              .Ok { payload_align := loopback.LOOPBACK_ALIGN, extent := c.capacity,
                    initialized_len := c.len, generation := loan.generation,
                    access_class := acc }) := by
  unfold Up_coreTransportRx.lease_evidence
  rw [loaned_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => rfl
  | some c =>
    simp only [rx_slot_spec, rx_generation_spec, lift, array_get_eq, cast_u32_usize, bind_ok,
      status.UStatusCode.impl.INTERNAL, from_code_eq]
    cases lb.slot_access.val[loan.slot.val]? <;> rfl

/-- `Rx::payload` on `Loopback`: refuses `SourceAccess` loans with `FailedPrecondition`; for a live
`Held` loan returns `none` for an absent payload, or `slot.bytes[0..len]` for a present payload of
length `len ≤ MTU`. -/
theorem lb_payload_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ r, Up_coreTransportRx.payload lb loan = ok r ∧
      match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (codeOf .FailedPrecondition)
      | some _ =>
        match lb.slot_access.val[loan.slot.val]? with
        | none => r = .Err (codeOf .Internal)
        | some .SourceAccess => r = .Err (codeOf .FailedPrecondition)
        | some .Held =>
          match slotMeta lb loan.slot.val with
          | none => r = .Err (codeOf .Internal)
          | some m =>
            match m.payload_len with
            | none => r = .Ok none
            | some l => ∀ slot, lb.slots.val[loan.slot.val]? = some slot → l.val ≤ B.val →
                ∃ b, r = .Ok (some b) ∧ b.val = slot.bytes.val.take l.val := by
  unfold Up_coreTransportRx.payload slotMeta
  rw [ready_len_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨.Err (codeOf .FailedPrecondition), rfl, rfl⟩
  | some c =>
    simp only [rx_slot_spec, lift, array_get_eq, cast_u32_usize, bind_ok,
      status.UStatusCode.impl.INTERNAL, status.UStatusCode.impl.FAILED_PRECONDITION, from_code_eq]
    cases hacc : lb.slot_access.val[loan.slot.val]? with
    | none => exact ⟨.Err (codeOf .Internal), rfl, rfl⟩
    | some acc =>
      cases acc with
      | SourceAccess => exact ⟨.Err (codeOf .FailedPrecondition), rfl, rfl⟩
      | Held =>
        cases hp : lb.meta_present.val[loan.slot.val]? with
        | none => exact ⟨.Err (codeOf .Internal), rfl, rfl⟩
        | some b =>
          cases hm : lb.metas.val[loan.slot.val]? with
          | none => exact ⟨.Err (codeOf .Internal), rfl, by cases b <;> rfl⟩
          | some m =>
            cases b with
            | false => exact ⟨.Err (codeOf .Internal), rfl, rfl⟩
            | true =>
              simp only [↓reduceIte, frame_payload_len_spec, bind_ok]
              cases hpl : m.payload_len with
              | none => exact ⟨.Ok none, rfl, rfl⟩
              | some l =>
                cases hs : lb.slots.val[loan.slot.val]? with
                | none => exact ⟨.Err (codeOf .Internal), rfl, fun _ h => by cases h⟩
                | some slot =>
                  simp only [core.slice.Slice.get, core.slice.index.SliceIndexRangeToUsizeSlice.get,
                    Slice.length, Array.to_slice, cast_u32_usize]
                  by_cases hle : l.val ≤ B.val
                  · let view : Slice U8 := Slice.from (slot.bytes.val.slice 0 l.val)
                      (by simp [List.slice, List.length_take]; scalar_tac)
                    refine ⟨.Ok (some view), by simp [hle, view], fun slot0 hslot0 _ => ?_⟩
                    cases hslot0
                    exact ⟨view, rfl, by simp [view, List.slice]⟩
                  · exact ⟨.Err (codeOf .Internal), by simp [hle], fun _ _ h => absurd h hle⟩

/-- `Rx::copy_payload_into` on `Loopback`: works for both `Held` and `SourceAccess` loans, copying
`slot.bytes[0..len]` into `dst[0..len]` or returning `ResourceExhausted` when `dst` is too small. -/
theorem lb_copy_payload_into_spec (lb : LB S B N M) (loan : lease.RxLease) (dst : Slice U8) :
    ∃ r dst', Up_coreTransportRx.copy_payload_into lb loan dst = ok (r, dst') ∧
      match liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
      | none => r = .Err (codeOf .FailedPrecondition) ∧ dst' = dst
      | some _ =>
        match slotMeta lb loan.slot.val with
        | none => r = .Err (codeOf .Internal) ∧ dst' = dst
        | some m =>
          match m.payload_len with
          | none => r = .Ok none ∧ dst' = dst
          | some l => ∀ slot, lb.slots.val[loan.slot.val]? = some slot → l.val ≤ B.val →
              if l.val ≤ dst.val.length then
                r = .Ok (some (UScalar.cast .Usize l)) ∧
                dst'.val = overwrite dst.val (slot.bytes.val.take l.val) 0
              else
                r = .Err (codeOf .ResourceExhausted) ∧ dst' = dst := by
  unfold Up_coreTransportRx.copy_payload_into slotMeta
  rw [ready_len_spec, bind_ok]
  cases hl : liveCell lb.lanes loan.is_local loan.origin loan.slot.val loan.generation .Loaned with
  | none => exact ⟨.Err (codeOf .FailedPrecondition), dst, rfl, rfl, rfl⟩
  | some c =>
    simp only [rx_slot_spec, lift, array_get_eq, cast_u32_usize, bind_ok,
      status.UStatusCode.impl.INTERNAL, status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq]
    cases hp : lb.meta_present.val[loan.slot.val]? with
    | none => exact ⟨.Err (codeOf .Internal), dst, rfl, rfl, rfl⟩
    | some b =>
      cases hm : lb.metas.val[loan.slot.val]? with
      | none => exact ⟨.Err (codeOf .Internal), dst, rfl, by cases b <;> exact ⟨rfl, rfl⟩⟩
      | some m =>
        cases b with
        | false => exact ⟨.Err (codeOf .Internal), dst, rfl, rfl, rfl⟩
        | true =>
          simp only [↓reduceIte, frame_payload_len_spec, bind_ok]
          cases hpl : m.payload_len with
          | none => exact ⟨.Ok none, dst, rfl, rfl, rfl⟩
          | some l =>
            cases hs : lb.slots.val[loan.slot.val]? with
            | none => exact ⟨.Err (codeOf .Internal), dst, rfl, fun _ h => by cases h⟩
            | some slot =>
              simp only [core.slice.Slice.get, core.slice.index.SliceIndexRangeToUsizeSlice.get,
                Slice.length, Array.to_slice, cast_u32_usize]
              by_cases hle : l.val ≤ B.val
              · let view : Slice U8 := Slice.from (slot.bytes.val.slice 0 l.val)
                  (by simp [List.slice, List.length_take]; scalar_tac)
                have hview_val : view.val = slot.bytes.val.take l.val := by simp [view, List.slice]
                have hview_len : view.val.length = l.val := by
                  rw [hview_val, List.length_take, array_len]; omega
                obtain ⟨⟨okcp, dst1⟩, hcp, hcpp⟩ := copy_into_spec dst 0#usize view
                simp only [show (0#usize).val = 0 from rfl, Nat.zero_add, hview_len] at hcpp
                by_cases hfit : l.val ≤ dst.val.length
                · rw [ite_eq_left hfit] at hcpp
                  obtain ⟨rfl, hdst1⟩ := hcpp
                  have hslen : Slice.len view = UScalar.cast .Usize l := by
                    apply UScalar.eq_of_val_eq
                    rw [Slice.len_val, Slice.length, hview_len, cast_u32_usize]
                  refine ⟨.Ok (some (UScalar.cast .Usize l)), dst1, ?_, fun slot0 hslot0 _ => ?_⟩
                  · simp only [Slice.from_val, array_len, hle, ↓reduceIte, bind_ok]
                    change (do let (b1, dst1) ← transport.copy_into dst 0#usize view
                               if b1 then ok (core.result.Result.Ok (some (Slice.len view)), dst1)
                               else ok (core.result.Result.Err (codeOf .ResourceExhausted), dst1)) = _
                    simp [hcp, hslen]
                  · cases hslot0
                    simp only [hfit, ↓reduceIte, hdst1, hview_val, and_self]
                · rw [ite_eq_right hfit] at hcpp
                  simp only [Prod.mk.injEq] at hcpp
                  obtain ⟨rfl, hdst_eq⟩ := hcpp
                  rw [hdst_eq] at hcp
                  refine ⟨.Err (codeOf .ResourceExhausted), dst, ?_, fun slot0 hslot0 _ => ?_⟩
                  · simp only [Slice.from_val, array_len, hle, ↓reduceIte, bind_ok]
                    change (do let (b1, dst1) ← transport.copy_into dst 0#usize view
                               if b1 then ok (core.result.Result.Ok (some (Slice.len view)), dst1)
                               else ok (core.result.Result.Err (codeOf .ResourceExhausted), dst1)) = _
                    simp [hcp]
                  · cases hslot0
                    simp only [hfit, ↓reduceIte, and_self]
              · exact ⟨.Err (codeOf .Internal), dst, by simp [hle], fun _ _ h => absurd h hle⟩

/-- `Rx::release` on `Loopback`: delegates to `LeaseTable::release`, wiping the slot and reporting
`ReleaseOutcome.ExclusiveScrubbed` on success. -/
theorem lb_release_spec (lb : LB S B N M) (loan : lease.RxLease) :
    ∃ r lt, lease.LeaseTable.impl.release lb.lanes loan = ok (r, lt) ∧
      Up_coreTransportRx.release lb loan = ok (
        match r with
        | .Ok _ => (.Ok .ExclusiveScrubbed, wiped { lb with lanes := lt } (UScalar.cast .Usize loan.slot))
        | .Err e => (.Err e, { lb with lanes := lt })) := by
  unfold Up_coreTransportRx.release
  obtain ⟨r, lt, hr, -⟩ := release_spec lb.lanes loan
  refine ⟨r, lt, hr, ?_⟩
  cases r with
  | Ok u =>
    cases u
    simp only [rx_slot_spec, lift, hr, uncurry_apply_pair, wipe_spec, bind_ok]
  | Err e =>
    simp only [rx_slot_spec, lift, hr, uncurry_apply_pair, bind_ok]

theorem lb_tx_inst_spec (S B N M : Usize) :
    TxTotal (lbTx S B N M) ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).prepare_tx =
      Up_coreTransportTx.prepare_tx ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).retire_tx =
      Up_coreTransportTx.retire_tx ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).reserve =
      Up_coreTransportTx.reserve ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).slot_mut =
      Up_coreTransportTx.slot_mut ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).commit =
      Up_coreTransportTx.commit ∧
    (loopback.Loopback.Insts.Up_coreTransportTx S B N M).abort =
      Up_coreTransportTx.abort :=
  ⟨⟨fun lb h m em => let ⟨r, lb', hr, _⟩ := lb_reserve_spec lb h m em; ⟨r, lb', hr⟩,
    fun lb t => let ⟨sr, back, hs, _⟩ := lb_slot_mut_spec lb t; ⟨sr, back, hs⟩,
    fun lb t w => let ⟨r, lb', hc, _⟩ := lb_commit_spec lb t w; ⟨r, lb', hc⟩,
    fun lb t => let ⟨r, _, _, ha⟩ := lb_abort_spec lb t; ⟨r, _, ha⟩⟩,
   rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem lb_rx_inst_spec (S B N M : Usize) :
    RxTotal (lbRx S B N M) ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).prepare_rx =
      Up_coreTransportRx.prepare_rx ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).retire_rx =
      Up_coreTransportRx.retire_rx ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).drain_profile =
      Up_coreTransportRx.drain_profile ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).drain_mark =
      Up_coreTransportRx.drain_mark ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).poll =
      Up_coreTransportRx.poll ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).«meta» =
      Up_coreTransportRx.meta ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).metadata_bytes =
      Up_coreTransportRx.metadata_bytes ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).lease_evidence =
      Up_coreTransportRx.lease_evidence ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).payload =
      Up_coreTransportRx.payload ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).copy_payload_into =
      Up_coreTransportRx.copy_payload_into ∧
    (loopback.Loopback.Insts.Up_coreTransportRx S B N M).release =
      Up_coreTransportRx.release :=
  ⟨⟨fun lb h mark => let ⟨r, lb', hp, _⟩ := lb_poll_spec lb h mark; ⟨r, lb', hp⟩,
    fun lb l => ⟨_, lb_meta_spec lb l⟩,
    fun lb l => let ⟨r, hp, _⟩ := lb_payload_spec lb l; ⟨r, hp⟩,
    fun lb l => let ⟨_, _, _, hr⟩ := lb_release_spec lb l; ⟨_, _, hr⟩⟩,
   rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Mismatched capacity on a live reservation is rejected by `slot_mut`, `commit`, and `abort`,
leaving the loopback completely unchanged. -/
theorem wrong_capacity_unchanged (lb : LB S B N M) (res : lease.TxReservation)
    (len : Option U32) {c : lease.Cell}
    (found : liveCell lb.lanes res.is_local res.origin res.slot.val res.generation .Reserved = some c)
    (wrong : res.capacity ≠ c.capacity) :
    let refused := codeOf .FailedPrecondition
    (∃ back, Up_coreTransportTx.slot_mut lb res = ok (.Err refused, back) ∧
      ∀ x, back x = lb) ∧
    Up_coreTransportTx.commit lb res len = ok (.Err (rejectTx lb.lanes.origin res), lb) ∧
    Up_coreTransportTx.abort lb res = ok (.Err (rejectTx lb.lanes.origin res), lb) := by
  have missing : liveTx lb.lanes res = none := by simp [liveTx, found, wrong]
  obtain ⟨sr, back, hs, -, hslot⟩ := lb_slot_mut_spec lb res
  rw [missing] at hslot
  obtain ⟨rfl, hback⟩ := hslot
  obtain ⟨rc, lb', hc, hcp⟩ := lb_commit_spec lb res len
  rw [missing] at hcp
  obtain ⟨rfl, hlb'⟩ := hcp
  rw [hlb'] at hc
  obtain ⟨ra, lt, hab, hlbab⟩ := lb_abort_spec lb res
  have hab_cap := (capacity_refused lb.lanes res (writtenLen len) found wrong).2.2
  rw [hab_cap] at hab; simp only [ok.injEq, Prod.mk.injEq] at hab
  obtain ⟨hra, hlt⟩ := hab
  subst hra
  have hlb_eq : ({ lb with lanes := lt } : LB S B N M) = lb := by
    cases lb; simp at hlt ⊢; exact hlt.symm
  rw [hlb_eq] at hlbab
  exact ⟨⟨back, hs, hback⟩, hc, hlbab⟩

end UpCoreTransport
