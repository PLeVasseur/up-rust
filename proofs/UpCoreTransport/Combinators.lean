-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Wire

/-!
# Scoped envelope and zero-copy loan combinators

Exact behavioral specifications for:
* Shared loan-settlement helpers (`settle_slot_write`, `settle_publish_outcome`,
  `settle_tx_publish_outcome`, `finish_return_outcome`, `settle_transform_loans`).
* Sanitized span copying and envelope sealing (`span_at`, `copy_one_sanitized_span`,
  `put_sanitized_span`, `seal_enveloped_payload`).
* Unified enveloped reader and writer helpers (`VerifiedInner` instances,
  `enveloped_read_verified`, `enveloped_inspect_{loan,rx}`, `enveloped_receive_{on,rx_on}`,
  `enveloped_write_{slot,checked}`, `enveloped_finish_on`, `enveloped_publish_{on,ref_on,tx_on}`).
* All seven scoped loan combinators: `WireInPlaceReader`, `EnvelopedWriter`,
  `EnvelopedNativeWriter`, `VerifiedReader`, `EnvelopedNativeReader`,
  `EnvelopedInPlaceReader`, and `EnvelopedTransform` (`re_seal`, `re_seal_sanitized`,
  `strip`, `protect`, `apply_slot`, `apply_disjoint_on`,
  `transform_on`, `receive_and_transform_on`, `bridge_into_slot`, `bridge_on`).
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes UpCorePlatform

namespace UpCoreTransport

/-! ## Totality bundles for generic codecs, envelopes, and verified decoders -/

/-- Every `WireEnvelope` method returns cleanly, with a valid power-of-two payload alignment. -/
structure EnvTotal {E : Type} (ei : wire.WireEnvelope E) : Prop where
  header_len : ∀ e, ∃ h, ei.header_len e = ok h
  payload_align : ∀ e, ∃ a, ei.payload_align e = ok a ∧ PowerOfTwoWf a
  seal_in_place : ∀ e h b l, ∃ r e' h', ei.seal_in_place e h b l = ok (r, e', h')

/-- Every `USerializedWireCore` method returns cleanly. -/
structure WireCoreTotal {W M : Type} (w : wire.USerializedWireCore W M) : Prop where
  wire_format : ∀ c, ∃ f, w.wire_format c = ok f
  encode : ∀ c m out, ∃ x, w.encode c m out = ok x
  decode_into : ∀ c bytes out, ∃ r out', w.decode_into c bytes out = ok (r, out')

/-- Every `UNativeWire` method returns cleanly. -/
structure NativeWireTotal {W N : Type} (w : wire.UNativeWire W N) : Prop where
  layout_id : ∀ c, ∃ id, w.layout_id c = ok id
  write_into : ∀ c v out, ∃ x, w.write_into c v out = ok x
  inspect : ∀ c bytes, ∃ r, w.inspect c bytes = ok r

/-! ## Shared loan-settlement helpers -/

theorem settle_slot_write_spec (slot : Slice U8) (cap : U32)
    (res : core.result.Result U32 status.UStatusCode) :
    ∃ r out, loan.cursor.settle_slot_write slot cap res = ok (r, out) ∧
      match res with
      | .Err e =>
        r = .Err (.Writer (refusalStatus e)) ∧ out.val = List.replicate slot.val.length 0#u8
      | .Ok written =>
        if written.val ≤ cap.val then
          r = .Ok written ∧ out.val = zeroTailList slot.val written.val
        else
          r = .Err (.Overclaim written cap) ∧ out.val = List.replicate slot.val.length 0#u8 := by
  unfold loan.cursor.settle_slot_write
  cases res with
  | Err e =>
    let z : Slice U8 := Slice.from (List.replicate slot.val.length 0#u8) (by simp)
    exact ⟨.Err (.Writer (refusalStatus e)), z,
      by simp [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed, z],
      rfl, by simp [z]⟩
  | Ok written =>
    by_cases hle : written ≤ cap
    · have hle' : written.val ≤ cap.val := by scalar_tac
      obtain ⟨out, hz, hzv⟩ := loan_zero_tail_spec slot (UScalar.cast .Usize written)
      refine ⟨.Ok written, out, by simp [hle, lift, hz], ?_⟩
      simp only [hle', ↓reduceIte, true_and]
      rwa [cast_u32_usize] at hzv
    · have hle' : ¬ written.val ≤ cap.val := by scalar_tac
      let z : Slice U8 := Slice.from (List.replicate slot.val.length 0#u8) (by simp)
      exact ⟨.Err (.Overclaim written cap), z, by simp [hle, wipe_slice_spec, z], by simp [hle', z]⟩

theorem settle_publish_outcome_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (port : P) (tx : lease.TxReservation) (outcome : core.result.Result U32 loan.WriteFault) :
    ∃ r port', loan.cursor.settle_publish_outcome z port tx outcome = ok (r, port') ∧
      match outcome with
      | .Ok n => ∃ cr, z.commit_loan port tx (some n) = ok (cr, port') ∧
          r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
      | .Err f => ∃ ar, z.abort_loan port tx = ok (ar, port') ∧
          r = .Err (.Write f (match ar with | .Ok _ => none | .Err d => some d)) := by
  unfold loan.cursor.settle_publish_outcome
  cases outcome with
  | Ok n =>
    obtain ⟨⟨cr, port'⟩, hcom⟩ := hz.commit port tx (some n)
    cases cr <;> exact ⟨_, port', by simp [hcom], _, hcom, rfl⟩
  | Err f =>
    obtain ⟨⟨ar, port'⟩, hab⟩ := hz.abort port tx
    cases ar <;> exact ⟨_, port', by simp [hab], _, hab, rfl⟩

theorem settle_tx_publish_outcome_spec {P : Type}
    (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (port : P) (tx : lease.TxReservation) (outcome : core.result.Result U32 loan.WriteFault) :
    ∃ r port', loan.cursor.settle_tx_publish_outcome t port tx outcome = ok (r, port') ∧
      match outcome with
      | .Ok n => ∃ cr, t.commit_tx port tx (some n) = ok (cr, port') ∧
          r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
      | .Err f => ∃ ar, t.abort_tx port tx = ok (ar, port') ∧
          r = .Err (.Write f (match ar with | .Ok _ => none | .Err d => some d)) := by
  unfold loan.cursor.settle_tx_publish_outcome
  cases outcome with
  | Ok n =>
    obtain ⟨⟨cr, port'⟩, hcom⟩ := ht.commit port tx (some n)
    cases cr <;> exact ⟨_, port', by simp [hcom], _, hcom, rfl⟩
  | Err f =>
    obtain ⟨⟨ar, port'⟩, hab⟩ := ht.abort port tx
    cases ar <;> exact ⟨_, port', by simp [hab], _, hab, rfl⟩

theorem finish_return_outcome_spec (ret : core.result.Result Unit transport.ReturnRefused)
    (outcome : loan.AcquiredOutcome) :
    loan.cursor.finish_return_outcome ret outcome =
      ok (match ret with
          | .Err d => .Err ⟨outcome, d⟩
          | .Ok _ => .Ok (match outcome with
              | .Frame => .Frame
              | .AccessFailed c => .Failed (.Access c)
              | .ReaderFailed c => .Failed (.Reader c))) := by
  unfold loan.cursor.finish_return_outcome
  cases ret with
  | Err d => rfl
  | Ok _ => cases outcome <;> rfl

theorem settle_transform_loans_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (port : P) (rx : lease.RxLease) (tx : lease.TxReservation)
    (txHasPayload : Bool) (ans : core.result.Result U32 status.UStatusCode) :
    ∃ r port', loan.transform.settle_transform_loans z port rx tx txHasPayload ans = ok (r, port') ∧
      ∃ port1 cause written txRefused rxRefused,
        (match ans with
         | .Ok n =>
           cause = none ∧ written = n ∧
             ∃ cr, z.commit_loan port tx (if txHasPayload then some n else none) = ok (cr, port1) ∧
               txRefused = match cr with | .Ok _ => none | .Err d => some d
         | .Err e =>
           cause = some (refusalStatus e) ∧ written = 0#u32 ∧
             ∃ ar, z.abort_loan port tx = ok (ar, port1) ∧
               txRefused = match ar with | .Ok _ => none | .Err d => some d) ∧
        (∃ rr, z.return_loan port1 rx = ok (rr, port') ∧
          rxRefused = match rr with | .Ok _ => none | .Err d => some d) ∧
        r = if cause.isNone && txRefused.isNone && rxRefused.isNone then .Ok written
            else .Err ⟨cause, txRefused, rxRefused⟩ := by
  unfold loan.transform.settle_transform_loans
  cases ans with
  | Ok n =>
    have hcl : (if txHasPayload = true then (ok (some n) : Result (Option U32)) else ok none) =
        ok (if txHasPayload then some n else none) := by cases txHasPayload <;> rfl
    obtain ⟨⟨cr, port1⟩, hcom⟩ := hz.commit port tx (if txHasPayload then some n else none)
    obtain ⟨⟨rr, port2⟩, hret⟩ := hz.return_loan port1 rx
    simp only [hcl, bind_ok, hcom, uncurry_apply_pair]
    cases cr with
    | Ok _ =>
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr with
      | Ok _ =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, none, n, none, none, ⟨rfl, rfl, .Ok (), rfl, rfl⟩, ⟨.Ok (), hret, rfl⟩, by simp⟩
      | Err dr =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, none, n, none, some dr, ⟨rfl, rfl, .Ok (), rfl, rfl⟩, ⟨.Err dr, hret, rfl⟩, by simp⟩
    | Err dt =>
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr with
      | Ok _ =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, none, n, some dt, none, ⟨rfl, rfl, .Err dt, rfl, rfl⟩, ⟨.Ok (), hret, rfl⟩, by simp⟩
      | Err dr =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, none, n, some dt, some dr, ⟨rfl, rfl, .Err dt, rfl, rfl⟩, ⟨.Err dr, hret, rfl⟩, by simp⟩
  | Err e =>
    obtain ⟨⟨ar, port1⟩, hab⟩ := hz.abort port tx
    obtain ⟨⟨rr, port2⟩, hret⟩ := hz.return_loan port1 rx
    simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok, hab, uncurry_apply_pair]
    cases ar with
    | Ok _ =>
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr with
      | Ok _ =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, some (refusalStatus e), 0#u32, none, none, ⟨rfl, rfl, .Ok (), rfl, rfl⟩,
          ⟨.Ok (), hret, rfl⟩, by simp⟩
      | Err dr =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, some (refusalStatus e), 0#u32, none, some dr, ⟨rfl, rfl, .Ok (), rfl, rfl⟩,
          ⟨.Err dr, hret, rfl⟩, by simp⟩
    | Err dt =>
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr with
      | Ok _ =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, some (refusalStatus e), 0#u32, some dt, none, ⟨rfl, rfl, .Err dt, rfl, rfl⟩,
          ⟨.Ok (), hret, rfl⟩, by simp⟩
      | Err dr =>
        exact ⟨_, port2, by simp [core.option.Option.is_none]; rfl,
          port1, some (refusalStatus e), 0#u32, some dt, some dr, ⟨rfl, rfl, .Err dt, rfl, rfl⟩,
          ⟨.Err dr, hret, rfl⟩, by simp⟩

/-! ## Sanitized span copy and enveloped payload sealing -/

theorem span_at_spec (spans : Slice (Usize × Usize)) (idx : Usize) :
    loan.transform.span_at spans idx = ok spans.val[idx.val]? := by
  unfold loan.transform.span_at
  simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq, bind_ok]
  cases spans.val[idx.val]? <;> rfl

theorem copy_one_sanitized_span_spec (output : Slice U8) (start : Usize) (inner : Slice U8)
    (offset len : Usize) :
    ∃ r out, loan.transform.copy_one_sanitized_span output start inner offset len = ok (r, out) ∧
      if offset.val + len.val ≤ inner.val.length then
        if start.val + offset.val + len.val ≤ output.val.length then
          r = .Ok () ∧
            out.val = overwrite output.val (inner.val.slice offset.val (offset.val + len.val))
              (start.val + offset.val)
        else r = .Err (codeOf .OutOfRange) ∧ out = output
      else r = .Err (codeOf .InvalidArgument) ∧ out = output := by
  unfold loan.transform.copy_one_sanitized_span
  have hmax_i : inner.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max inner
  have hmax_o : output.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max output
  have hadd1 := Usize.checked_add_bv_spec offset len
  cases hc1 : Usize.checked_add offset len with
  | none =>
    rw [hc1] at hadd1
    change Usize.max < offset.val + len.val at hadd1
    have hno : ¬ offset.val + len.val ≤ inner.val.length := by omega
    exact ⟨.Err (codeOf .InvalidArgument), output, by simp [lift, from_code_eq], by simp [hno]⟩
  | some stop =>
    rw [hc1] at hadd1
    obtain ⟨_, hstop, _⟩ := hadd1
    simp only [lift, bind_ok]
    by_cases hle : stop ≤ Slice.len inner
    · have hle' : offset.val + len.val ≤ inner.val.length := by
        have := Slice.len_val inner; scalar_tac
      have hcond1 : offset ≤ stop := by scalar_tac
      have hcond2 : stop.val ≤ inner.val.length := by omega
      let bytes : Slice U8 := .from (inner.val.slice offset stop) (by scalar_tac)
      have hbytes_len : bytes.val.length = len.val := by
        simp [bytes, List.slice, List.length_drop, List.length_take]; omega
      simp only [hle, ↓reduceIte, core.slice.Slice.get,
        core.slice.index.SliceIndexRangeUsizeSlice.get, Slice.length, hcond1, hcond2, and_self, bind_ok]
      have hadd2 := Usize.checked_add_bv_spec start offset
      cases hc2 : Usize.checked_add start offset with
      | none =>
        rw [hc2] at hadd2
        change Usize.max < start.val + offset.val at hadd2
        have hno : ¬ start.val + offset.val + len.val ≤ output.val.length := by omega
        exact ⟨.Err (codeOf .OutOfRange), output, by simp [from_code_eq], by simp [hle', hno]⟩
      | some off =>
        rw [hc2] at hadd2
        obtain ⟨_, hoff, _⟩ := hadd2
        obtain ⟨⟨b, out⟩, hcp, hspec⟩ := copy_into_spec output off bytes
        by_cases hfit : start.val + offset.val + len.val ≤ output.val.length
        · have hfit' : off.val + bytes.val.length ≤ output.val.length := by omega
          rw [ite_eq_left hfit'] at hspec
          obtain ⟨rfl, hout⟩ := hspec
          exact ⟨.Ok (), out, by simp [bytes, hcp], by
            simp only [hle', hfit, ↓reduceIte, true_and]
            simpa [bytes, hoff, hstop] using hout⟩
        · have hfit' : ¬ off.val + bytes.val.length ≤ output.val.length := by omega
          rw [ite_eq_right hfit'] at hspec
          obtain ⟨rfl, rfl⟩ := Prod.mk.inj hspec
          exact ⟨.Err (codeOf .OutOfRange), out, by simp [bytes, hcp, from_code_eq], by simp [hle', hfit]⟩
    · have hle' : ¬ offset.val + len.val ≤ inner.val.length := by
        have := Slice.len_val inner; scalar_tac
      exact ⟨.Err (codeOf .InvalidArgument), output, by simp [hle, from_code_eq], by simp [hle']⟩

/-- Pure byte-list semantics of applying covered spans in order onto a zero-initialized region. -/
def applySanitizedSpans (dst inner : List U8) (start : Nat) :
    List (Usize × Usize) → List U8 × Option status.UStatusCode
  | [] => (dst, none)
  | (offset, len) :: rest =>
    if offset.val + len.val ≤ inner.length then
      if start + offset.val + len.val ≤ dst.length then
        applySanitizedSpans
          (overwrite dst (inner.slice offset.val (offset.val + len.val)) (start + offset.val))
          inner start rest
      else (dst, some (codeOf .OutOfRange))
    else (dst, some (codeOf .InvalidArgument))

theorem put_sanitized_span_loop_unfold (output inner : Slice U8)
    (spans : Slice (Usize × Usize)) (start idx : Usize) (fault : Option status.UStatusCode) :
    loan.transform.put_sanitized_span_loop output inner spans start idx fault =
      (do let r ← loan.transform.put_sanitized_span_loop.body inner spans start output idx fault
          match r with
          | ControlFlow.cont (o, j, f) => loan.transform.put_sanitized_span_loop o inner spans start j f
          | ControlFlow.done x => ok x) := by
  rw [loan.transform.put_sanitized_span_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨o, j, f⟩ | x <;> rfl

theorem put_sanitized_span_loop_fault (output inner : Slice U8)
    (spans : Slice (Usize × Usize)) (start idx : Usize) (c : status.UStatusCode) :
    loan.transform.put_sanitized_span_loop output inner spans start idx (some c) = ok (output, some c) := by
  rw [put_sanitized_span_loop_unfold]
  unfold loan.transform.put_sanitized_span_loop.body
  by_cases h : idx < Slice.len spans <;> simp [h, core.option.Option.is_none]

theorem put_sanitized_span_loop_spec (inner : Slice U8) (spans : Slice (Usize × Usize))
    (start : Usize) :
    ∀ (k : Nat) (idx : Usize) (output : Slice U8),
      spans.val.length - idx.val = k → idx.val ≤ spans.val.length →
      ∃ out fault,
        loan.transform.put_sanitized_span_loop output inner spans start idx none = ok (out, fault) ∧
        (out.val, fault) = applySanitizedSpans output.val inner.val start.val (spans.val.drop idx.val) := by
  intro k
  induction k with
  | zero =>
    intro idx output hk hle
    rw [put_sanitized_span_loop_unfold]
    unfold loan.transform.put_sanitized_span_loop.body
    have hge : ¬ idx < Slice.len spans := by have := Slice.len_val spans; scalar_tac
    have hdrop : spans.val.drop idx.val = [] := List.drop_eq_nil_of_le (by omega)
    exact ⟨output, none, by simp [hge], by simp [hdrop, applySanitizedSpans]⟩
  | succ k ih =>
    intro idx output hk hle
    rw [put_sanitized_span_loop_unfold]
    have hlt : idx < Slice.len spans := by have := Slice.len_val spans; scalar_tac
    have hlt' : idx.val < spans.val.length := by omega
    have hmax : spans.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max spans
    have hj : (core.num.Usize.wrapping_add idx 1#usize).val = idx.val + 1 := by
      rw [UpCoreStatusHex.usize_wadd _ _ (by rw [show (1#usize).val = 1 from rfl]; omega)]; rfl
    rcases hp : spans.val[idx.val] with ⟨offset, len⟩
    have hget : spans.val[idx.val]? = some (offset, len) := by
      rw [List.getElem?_eq_getElem hlt', hp]
    have hdrop : spans.val.drop idx.val = (offset, len) :: spans.val.drop (idx.val + 1) := by
      rw [← List.cons_getElem_drop_succ (h := hlt'), hp]
    obtain ⟨r, out1, hcopy, hcspec⟩ := copy_one_sanitized_span_spec output start inner offset len
    have hbody : loan.transform.put_sanitized_span_loop.body inner spans start output idx none =
        ok (ControlFlow.cont (out1, core.num.Usize.wrapping_add idx 1#usize,
          match (generalizing := false) r with | .Ok _ => none | .Err c => some c)) := by
      unfold loan.transform.put_sanitized_span_loop.body
      rw [ite_eq_left hlt]
      simp only [core.option.Option.is_none, Option.isNone_none, ↓reduceIte]
      rw [span_at_spec, hget, bind_ok]
      change (Std.bind (Std.bind (loan.transform.copy_one_sanitized_span output start inner offset len) fun p =>
        Std.bind (match p.1 with | .Ok _ => ok none | .Err code => ok (some code)) fun o1 =>
          ok (p.2, o1)) fun q =>
        Std.bind (lift (core.num.Usize.wrapping_add idx 1#usize)) fun idx1 =>
          ok (ControlFlow.cont (q.1, idx1, q.2))) = _
      rw [hcopy, bind_ok]
      cases r <;> (dsimp only; rw [bind_ok, bind_ok, lift, bind_ok])
    rw [hbody, bind_ok]
    by_cases h1 : offset.val + len.val ≤ inner.val.length
    · by_cases h2 : start.val + offset.val + len.val ≤ output.val.length
      · simp only [h1, h2, ↓reduceIte] at hcspec
        obtain ⟨rfl, hout1⟩ := hcspec
        obtain ⟨out2, fault, hrec, hval⟩ :=
          ih (core.num.Usize.wrapping_add idx 1#usize) out1 (by rw [hj]; omega) (by rw [hj]; omega)
        refine ⟨out2, fault, hrec, ?_⟩
        rw [hdrop, applySanitizedSpans, ite_eq_left h1, ite_eq_left h2, ← hout1]
        simpa [hj] using hval
      · simp only [h1, h2, ↓reduceIte] at hcspec
        obtain ⟨rfl, rfl⟩ := hcspec
        have hf := put_sanitized_span_loop_fault out1 inner spans start
          (core.num.Usize.wrapping_add idx 1#usize) (codeOf .OutOfRange)
        exact ⟨out1, some (codeOf .OutOfRange), hf,
          by rw [hdrop, applySanitizedSpans, ite_eq_left h1, ite_eq_right h2]⟩
    · simp only [h1, ↓reduceIte] at hcspec
      obtain ⟨rfl, rfl⟩ := hcspec
      have hf := put_sanitized_span_loop_fault out1 inner spans start
        (core.num.Usize.wrapping_add idx 1#usize) (codeOf .InvalidArgument)
      exact ⟨out1, some (codeOf .InvalidArgument), hf,
        by rw [hdrop, applySanitizedSpans, ite_eq_right h1]⟩

theorem put_sanitized_span_spec (c : loan.SlotCursor) (output inner : Slice U8)
    (spans : Slice (Usize × Usize)) :
    ∃ r c' out, loan.transform.put_sanitized_span c output inner spans = ok (r, c', out) ∧
      if ¬ c.overrun ∧ c.written.val + inner.val.length ≤ 4294967295 ∧
          c.written.val + inner.val.length ≤ output.val.length then
        c'.written.val = c.written.val + inner.val.length ∧ c'.overrun = false ∧
        ∃ fault, (out.val, fault) =
            applySanitizedSpans (overwrite output.val (List.replicate inner.val.length 0#u8) c.written.val)
              inner.val c.written.val spans.val ∧
          r = match fault with
              | none => .Ok ⟨c.written, Slice.len inner⟩
              | some code => .Err code
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = output := by
  unfold loan.transform.put_sanitized_span
  obtain ⟨rz, c1, out1, hz, hzspec⟩ := slot_cursor_put_zeros_spec c output (Slice.len inner)
  simp only [slot_cursor_written_spec, bind_ok, hz]
  rw [Slice.len_val] at hzspec
  by_cases hcond : ¬ c.overrun ∧ c.written.val + inner.val.length ≤ 4294967295 ∧
      c.written.val + inner.val.length ≤ output.val.length
  · rw [ite_eq_left hcond] at hzspec
    obtain ⟨rfl, hw, hov, hout1⟩ := hzspec
    obtain ⟨out2, fault, hloop, hval⟩ :=
      put_sanitized_span_loop_spec inner spans c.written spans.val.length 0#usize out1
        (by simp) (Nat.zero_le _)
    have hstep : (let (r, cursor1, output1) := (core.result.Result.Ok (), c1, out1);
        match r with
        | core.result.Result.Ok _ =>
          Std.bind (loan.transform.put_sanitized_span_loop output1 inner spans c.written 0#usize none) fun p =>
            match p.2 with
            | none => ok (core.result.Result.Ok (loan.cursor.WrittenSpan.mk c.written (Slice.len inner)), cursor1, p.1)
            | some code => ok (core.result.Result.Err code, cursor1, p.1)
        | core.result.Result.Err code => ok (core.result.Result.Err code, cursor1, output1)) =
        ok (match (generalizing := false) fault with
            | none => .Ok (loan.cursor.WrittenSpan.mk c.written (Slice.len inner))
            | some code => .Err code, c1, out2) := by
      change (Std.bind (loan.transform.put_sanitized_span_loop out1 inner spans c.written 0#usize none) fun p =>
        match p.2 with
        | none => ok (core.result.Result.Ok (loan.cursor.WrittenSpan.mk c.written (Slice.len inner)), c1, p.1)
        | some code => ok (core.result.Result.Err code, c1, p.1)) = _
      rw [hloop, bind_ok]
      cases fault <;> rfl
    refine ⟨match fault with
        | none => .Ok (loan.cursor.WrittenSpan.mk c.written (Slice.len inner))
        | some code => .Err code,
      c1, out2, hstep, ?_⟩
    rw [ite_eq_left hcond]
    exact ⟨hw, hov, fault, by simpa [hout1] using hval, rfl⟩
  · rw [ite_eq_right hcond] at hzspec
    obtain ⟨rfl, hov, rfl⟩ := hzspec
    exact ⟨.Err (codeOf .OutOfRange), c1, out1, rfl, by rw [ite_eq_right hcond]; exact ⟨rfl, hov, rfl⟩⟩

theorem seal_enveloped_payload_spec {E : Type} (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (env : E) (output inner : Slice U8) (spans : Slice (Usize × Usize)) (sanitize : Bool) :
    ∃ r env' out', loan.transform.seal_enveloped_payload ei env output inner spans sanitize = ok (r, env', out') ∧
      ∃ hlen rres c1 out1,
        ei.header_len env = ok hlen ∧
        loan.cursor.SlotCursor.impl.reserve_span ⟨0#usize, false⟩ output hlen = ok (rres, c1, out1) ∧
        match rres with
        | .Err code => r = .Err code ∧ env' = env ∧ out' = cleared out1
        | .Ok hdrSpan =>
          ∃ pa ral c2 out2,
            ei.payload_align env = ok pa ∧
            loan.cursor.SlotCursor.impl.align_to c1 out1 pa = ok (ral, c2, out2) ∧
            match ral with
            | .Err code => r = .Err code ∧ env' = env ∧ out' = cleared out2
            | .Ok _ =>
              ∃ rb c3 out3,
                (if sanitize then loan.transform.put_sanitized_span c2 out2 inner spans
                 else loan.cursor.SlotCursor.impl.put_slice_span c2 out2 inner) = ok (rb, c3, out3) ∧
                match rb with
                | .Err code => r = .Err code ∧ env' = env ∧ out' = cleared out3
                | .Ok body => loan.cursor.seal_cursor_envelope ei env out3 c3 hdrSpan body = ok (r, env', out') := by
  unfold loan.transform.seal_enveloped_payload
  obtain ⟨hlen, hh⟩ := he.header_len env
  obtain ⟨rres, c1, out1, hres, -⟩ := slot_cursor_reserve_span_spec ⟨0#usize, false⟩ output hlen
  cases rres with
  | Err code =>
    exact ⟨.Err code, env, cleared out1, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres],
      hlen, .Err code, c1, out1, hh, hres, rfl, rfl, rfl⟩
  | Ok hdrSpan =>
    obtain ⟨pa, hpa, hwf⟩ := he.payload_align env
    obtain ⟨ral, c2, out2, hal, -⟩ := slot_cursor_align_to_spec c1 out1 pa hwf
    cases ral with
    | Err code =>
      exact ⟨.Err code, env, cleared out2, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres, hpa, hal],
        hlen, .Ok hdrSpan, c1, out1, hh, hres, pa, .Err code, c2, out2, hpa, hal, rfl, rfl, rfl⟩
    | Ok pad =>
      cases sanitize with
      | true =>
        obtain ⟨rb, c3, out3, hps, -⟩ := put_sanitized_span_spec c2 out2 inner spans
        cases rb with
        | Err code =>
          exact ⟨.Err code, env, cleared out3, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres, hpa, hal, hps],
            hlen, .Ok hdrSpan, c1, out1, hh, hres, pa, .Ok pad, c2, out2, hpa, hal,
            .Err code, c3, out3, hps, rfl, rfl, rfl⟩
        | Ok body =>
          obtain ⟨r, env', out', hseal, -⟩ :=
            seal_cursor_envelope_spec ei he.seal_in_place env out3 c3 hdrSpan body
          exact ⟨r, env', out', by simp [slot_cursor_new_spec, hh, hres, hpa, hal, hps, hseal],
            hlen, .Ok hdrSpan, c1, out1, hh, hres, pa, .Ok pad, c2, out2, hpa, hal,
            .Ok body, c3, out3, hps, hseal⟩
      | false =>
        obtain ⟨rb, c3, out3, hps, -⟩ := slot_cursor_put_slice_span_spec c2 out2 inner
        cases rb with
        | Err code =>
          exact ⟨.Err code, env, cleared out3, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres, hpa, hal, hps],
            hlen, .Ok hdrSpan, c1, out1, hh, hres, pa, .Ok pad, c2, out2, hpa, hal,
            .Err code, c3, out3, hps, rfl, rfl, rfl⟩
        | Ok body =>
          obtain ⟨r, env', out', hseal, -⟩ :=
            seal_cursor_envelope_spec ei he.seal_in_place env out3 c3 hdrSpan body
          exact ⟨r, env', out', by simp [slot_cursor_new_spec, hh, hres, hpa, hal, hps, hseal],
            hlen, .Ok hdrSpan, c1, out1, hh, hres, pa, .Ok pad, c2, out2, hpa, hal,
            .Ok body, c3, out3, hps, hseal⟩

/-! ## Unified enveloped readers (`VerifiedInner` and `enveloped_*`) -/

theorem loan_reader_inner_spec {R : Type} (lr : loan.LoanReader R)
    (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (m : frame.FrameMetaRef) (inner : Slice U8) (out : R) :
    ∃ r out',
      (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr).apply_verified () m inner out =
        ok (r, out') ∧
      loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified lr () m inner out =
        ok (r, out') ∧
      ∃ desc, frame.FrameMetaRef.impl.describe m.attributes (some inner) m.format = ok desc ∧
        match desc with
        | .Err e => r = .Err e ∧ out' = out
        | .Ok body => DescribesRef body (some inner) ∧ body.attributes = m.attributes ∧
            body.format = m.format ∧ ∃ rr, lr.read out body (some inner) = ok (rr, out') ∧
              r = match rr with | .Ok _ => .Ok () | .Err e => .Err (refusalStatus e) := by
  obtain ⟨desc, len, hd, hl, he⟩ := frame_ref_describe_spec m.attributes (some inner) m.format
  simp only [loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified,
    frame_ref_attributes_spec, frame_ref_wire_format_spec, hd, bind_ok, and_self_left]
  cases len with
  | Err e => subst desc; exact ⟨_, out, rfl, _, rfl, rfl, rfl⟩
  | Ok l =>
    subst desc
    have hlen : l.map (·.val) = some inner.val.length := by
      unfold LenOut at hl
      split at hl <;> first | contradiction | split at hl
      · obtain ⟨_, heq, h⟩ := hl
        cases heq
        simpa [Slice.len_val] using h
      · contradiction
    obtain ⟨rr, out', hread⟩ := hlr out ⟨m.attributes, l, m.format⟩ (some inner)
    cases rr <;> exact ⟨_, out', by simp [hread, not_exposed_spec, commit_status_spec, notExposed],
      _, rfl, hlen, rfl, rfl, _, hread, rfl⟩

theorem native_inner_spec {W N : Type} (w : wire.UNativeWire W N) (hw : NativeWireTotal w)
    (copy : core.marker.Copy N) (ni : loan.readers.NativeInner W N)
    (m : frame.FrameMetaRef) (inner : Slice U8) (out : N) :
    ∃ r out',
      (loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner w copy).apply_verified ni m inner out =
        ok (r, out') ∧
      loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified w copy ni m inner out =
        ok (r, out') ∧
      ∃ ir, wire.inspect_checked w copy ni.codec ni.layout_id inner = ok ir ∧
        match ir with
        | .Ok v => r = .Ok () ∧ out' = v
        | .Err e => r = .Err e ∧ out' = out := by
  obtain ⟨cid, hcid⟩ := hw.layout_id ni.codec
  obtain ⟨ir, hir, -⟩ :=
    inspect_checked_spec w copy ni.codec ni.layout_id inner cid hcid (hw.inspect ni.codec inner)
  cases ir with
  | Ok v =>
    exact ⟨.Ok (), v,
      by simp [loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified, hir],
      by simp [loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified, hir],
      .Ok v, hir, rfl, rfl⟩
  | Err e =>
    exact ⟨.Err e, out,
      by simp [loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified, hir],
      by simp [loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified, hir],
      .Err e, hir, rfl, rfl⟩

theorem serialized_inner_spec {W M : Type} (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (codec : W) (m : frame.FrameMetaRef) (inner : Slice U8) (out : M) :
    ∃ r out',
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w).apply_verified codec m inner out =
        ok (r, out') ∧
      loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified w codec m inner out =
        ok (r, out') ∧
      wire.decode_into_checked w codec m.format inner out = ok (r, out') := by
  obtain ⟨cfmt, hfmt⟩ := hw.wire_format codec
  obtain ⟨r, out', hdec, -⟩ :=
    decode_into_checked_spec w codec m.format inner out cfmt hfmt (hw.decode_into codec inner out)
  exact ⟨r, out',
    by simp [loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified,
      frame_ref_wire_format_spec, hdec],
    by simp [loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner.apply_verified,
      frame_ref_wire_format_spec, hdec],
    hdec⟩

theorem enveloped_read_verified_spec {V D Out : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (di : loan.readers.VerifiedInner D Out)
    (hd : ∀ d m s o, ∃ r o', di.apply_verified d m s o = ok (r, o'))
    (verifier : V) (lastVerified : Option wire.VerifiedSpan) (decoder : D) (out : Out)
    (metaRef : frame.FrameMetaRef) (bytes : Option (Slice U8)) :
    ∃ r v' span' out',
      loan.readers.enveloped_read_verified vi di verifier lastVerified decoder out metaRef bytes =
        ok (r, v', span', out') ∧
      ∃ vr,
        loan.readers.verify_frame_span vi verifier bytes none = ok (vr, v', span') ∧
        match vr with
        | .Err code => r = .Err code ∧ out' = out
        | .Ok none => out' = out ∧
            ∃ st, span' = some (.HeaderOnly st) ∧ r = .Err (refusalStatus st)
        | .Ok (some innerBytes) =>
            di.apply_verified decoder metaRef innerBytes out = ok (r, out') := by
  unfold loan.readers.enveloped_read_verified
  obtain ⟨vr, v', span', hvf, hvspec⟩ := verify_frame_span_spec vi hv verifier bytes none
  simp only [hvf, bind_ok]
  cases vr with
  | Err code =>
    exact ⟨.Err code, v', span', out, rfl, .Err code, rfl, rfl, rfl⟩
  | Ok innerOpt =>
    cases innerOpt with
    | none =>
      have hho : ∃ st, span' = some (.HeaderOnly st) := by
        cases bytes with
        | none => cases hvspec.1
        | some payload =>
          obtain ⟨sr, _, hsr⟩ := hvspec
          cases sr with
          | Err _ => cases hsr.1
          | Ok sp =>
            cases sp with
            | HeaderOnly st => exact ⟨st, hsr.2⟩
            | Payload off len =>
              by_cases hfit : off.val + len.val ≤ payload.val.length
              · simp only [hfit, ↓reduceIte] at hsr
                obtain ⟨_, hcontra, -⟩ := hsr
                cases hcontra
              · simp only [hfit, ↓reduceIte] at hsr
                cases hsr.1
      obtain ⟨st, hsp⟩ := hho
      subst hsp
      exact ⟨.Err (refusalStatus st), v', some (.HeaderOnly st), out,
        by simp [header_only_status_or_internal_spec], .Ok none, rfl, rfl, st, rfl, rfl⟩
    | some innerBytes =>
      obtain ⟨r, out', happ⟩ := hd decoder metaRef innerBytes out
      exact ⟨r, v', span', out', by simp [happ], .Ok (some innerBytes), rfl, happ⟩

theorem enveloped_inspect_loan_spec {V D Out : Type} {N T : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (di : loan.readers.VerifiedInner D Out)
    (hd : ∀ d m s o, ∃ r o', di.apply_verified d m s o = ok (r, o'))
    (verifier : V) (lastVerified : Option wire.VerifiedSpan) (decoder : D) (out : Out)
    (meta_ : core.result.Result (frame.FrameMeta N T) status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode) :
    ∃ outcome v' span' out',
      loan.readers.enveloped_inspect_loan vi di verifier lastVerified decoder out meta_ payload =
        ok (outcome, v', span', out') ∧
      match meta_, payload with
      | .Err e, _ => outcome = .AccessFailed (refusalStatus e) ∧ v' = verifier ∧ span' = none ∧ out' = out
      | .Ok _, .Err e => outcome = .AccessFailed (refusalStatus e) ∧ v' = verifier ∧ span' = none ∧ out' = out
      | .Ok h, .Ok p =>
        (¬ Describes h p → outcome = .AccessFailed (codeOf .Internal) ∧ v' = verifier ∧ span' = none ∧ out' = out) ∧
        (Describes h p →
          ∃ r, loan.readers.enveloped_read_verified vi di verifier none decoder out
              (frameMetaRefView h) p = ok (r, v', span', out') ∧
            outcome = match r with | .Ok _ => .Frame | .Err e => .ReaderFailed (refusalStatus e)) := by
  unfold loan.readers.enveloped_inspect_loan
  cases meta_ with
  | Err e =>
    exact ⟨_, verifier, none, out,
      by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl, rfl, rfl⟩
  | Ok h =>
    cases payload with
    | Err e =>
      exact ⟨_, verifier, none, out,
        by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl, rfl, rfl⟩
    | Ok p =>
      obtain ⟨b, hb, hiff⟩ := describes_spec h p
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ Describes h p := by intro hdesc; have := hiff.mpr hdesc; cases this
        exact ⟨.AccessFailed (codeOf .Internal), verifier, none, out,
          by simp [from_code_eq], fun _ => ⟨rfl, rfl, rfl, rfl⟩, fun hdesc => absurd hdesc hnd⟩
      | true =>
        have hdesc : Describes h p := hiff.mp rfl
        obtain ⟨r, v', span', out', hrv, -⟩ :=
          enveloped_read_verified_spec vi hv di hd verifier none decoder out (frameMetaRefView h) p
        cases r with
        | Ok _ =>
          exact ⟨.Frame, v', span', out', by simp [as_frame_ref_eq, hrv],
            fun hnd => absurd hdesc hnd, fun _ => ⟨.Ok (), hrv, rfl⟩⟩
        | Err e =>
          exact ⟨.ReaderFailed (refusalStatus e), v', span', out',
            by simp [as_frame_ref_eq, hrv, not_exposed_spec, commit_status_spec, notExposed],
            fun hnd => absurd hdesc hnd, fun _ => ⟨.Err e, hrv, rfl⟩⟩

theorem enveloped_inspect_rx_spec {V D Out : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (di : loan.readers.VerifiedInner D Out)
    (hd : ∀ d m s o, ∃ r o', di.apply_verified d m s o = ok (r, o'))
    (verifier : V) (lastVerified : Option wire.VerifiedSpan) (decoder : D) (out : Out)
    (meta_ : core.result.Result frame.FrameMetaRef status.UStatusCode)
    (payload : core.result.Result (Option (Slice U8)) status.UStatusCode) :
    ∃ outcome v' span' out',
      loan.readers.enveloped_inspect_rx vi di verifier lastVerified decoder out meta_ payload =
        ok (outcome, v', span', out') ∧
      match meta_, payload with
      | .Err e, _ => outcome = .AccessFailed (refusalStatus e) ∧ v' = verifier ∧ span' = none ∧ out' = out
      | .Ok _, .Err e => outcome = .AccessFailed (refusalStatus e) ∧ v' = verifier ∧ span' = none ∧ out' = out
      | .Ok h, .Ok p =>
        (¬ DescribesRef h p → outcome = .AccessFailed (codeOf .Internal) ∧ v' = verifier ∧ span' = none ∧ out' = out) ∧
        (DescribesRef h p →
          ∃ r, loan.readers.enveloped_read_verified vi di verifier none decoder out h p =
              ok (r, v', span', out') ∧
            outcome = match r with | .Ok _ => .Frame | .Err e => .ReaderFailed (refusalStatus e)) := by
  unfold loan.readers.enveloped_inspect_rx
  cases meta_ with
  | Err e =>
    exact ⟨_, verifier, none, out,
      by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl, rfl, rfl⟩
  | Ok h =>
    cases payload with
    | Err e =>
      exact ⟨_, verifier, none, out,
        by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl, rfl, rfl⟩
    | Ok p =>
      obtain ⟨b, hb, hiff⟩ := frame_ref_describes_spec h p
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ DescribesRef h p := by intro hdesc; have := hiff.mpr hdesc; cases this
        exact ⟨.AccessFailed (codeOf .Internal), verifier, none, out,
          by simp [from_code_eq], fun _ => ⟨rfl, rfl, rfl, rfl⟩, fun hdesc => absurd hdesc hnd⟩
      | true =>
        have hdesc : DescribesRef h p := hiff.mp rfl
        obtain ⟨r, v', span', out', hrv, -⟩ :=
          enveloped_read_verified_spec vi hv di hd verifier none decoder out h p
        cases r with
        | Ok _ =>
          exact ⟨.Frame, v', span', out', by simp [hrv],
            fun hnd => absurd hdesc hnd, fun _ => ⟨.Ok (), hrv, rfl⟩⟩
        | Err e =>
          exact ⟨.ReaderFailed (refusalStatus e), v', span', out',
            by simp [hrv, not_exposed_spec, commit_status_spec, notExposed],
            fun hnd => absurd hdesc hnd, fun _ => ⟨.Err e, hrv, rfl⟩⟩

theorem enveloped_receive_on_spec {P V D Out : Type} {N T : Usize}
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (di : loan.readers.VerifiedInner D Out)
    (hd : ∀ d m s o, ∃ r o', di.apply_verified d m s o = ok (r, o'))
    (port : P) (route : frame.RouteHandle) (mark : frame.DrainMark)
    (verifier : V) (lastVerified : Option wire.VerifiedSpan) (decoder : D) (out : Out) :
    ∃ r port' v' span' out',
      loan.readers.enveloped_receive_on z vi di port (route, mark) verifier lastVerified decoder out =
        ok (r, port', v', span', out') ∧
      ∃ pr port1, z.try_receive_loan port route mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok .Empty => r = .Ok .Empty ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome rr,
            z.lease_meta port1 rx = ok dm ∧ z.view port1 rx = ok dv ∧
            loan.readers.enveloped_inspect_loan vi di verifier none decoder out dm dv =
              ok (outcome, v', span', out') ∧
            z.return_loan port1 rx = ok (rr, port') ∧
            loan.cursor.finish_return_outcome rr outcome = ok r := by
  unfold loan.readers.enveloped_receive_on
  obtain ⟨⟨pr, port1⟩, hpoll⟩ := hz.try_receive port route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, port1, verifier, none, out,
      by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty =>
      exact ⟨_, port1, verifier, none, out, rfl, _, _, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | WorkLimit =>
      exact ⟨_, port1, verifier, none, out, rfl, _, _, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hz.lease_meta port1 rx
      obtain ⟨dv, hdv⟩ := hz.view port1 rx
      obtain ⟨outcome, v', span', out', hins, -⟩ :=
        enveloped_inspect_loan_spec vi hv di hd verifier none decoder out dm dv
      obtain ⟨⟨rr, port2⟩, hret⟩ := hz.return_loan port1 rx
      exact ⟨_, port2, v', span', out',
        by simp [hdm, hdv, hins, hret, finish_return_outcome_spec],
        .Ok (.Frame rx), port1, rfl, dm, dv, outcome, rr,
        hdm, hdv, hins, hret, finish_return_outcome_spec rr outcome⟩

theorem enveloped_receive_rx_on_spec {P V D Out : Type}
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (di : loan.readers.VerifiedInner D Out)
    (hd : ∀ d m s o, ∃ r o', di.apply_verified d m s o = ok (r, o'))
    (port : P) (route : frame.RxRoute) (mark : frame.DrainMark)
    (verifier : V) (lastVerified : Option wire.VerifiedSpan) (decoder : D) (out : Out) :
    ∃ r port' v' span' out',
      loan.readers.enveloped_receive_rx_on rx_inst vi di port (route, mark) verifier lastVerified decoder out =
        ok (r, port', v', span', out') ∧
      ∃ pr port1, rx_inst.try_receive_rx port route mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Ok (.Failed (.Poll (refusalStatus e))) ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok .Empty => r = .Ok .Empty ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧
            port' = port1 ∧ v' = verifier ∧ span' = none ∧ out' = out
        | .Ok (.Frame rx) =>
          ∃ dm dv outcome rr,
            rx_inst.rx_meta_ref port1 rx = ok dm ∧ rx_inst.rx_view port1 rx = ok dv ∧
            loan.readers.enveloped_inspect_rx vi di verifier none decoder out dm dv =
              ok (outcome, v', span', out') ∧
            rx_inst.return_rx port1 rx = ok (rr, port') ∧
            loan.cursor.finish_return_outcome rr outcome = ok r := by
  unfold loan.readers.enveloped_receive_rx_on
  obtain ⟨⟨pr, port1⟩, hpoll⟩ := hrx.try_receive port route mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, port1, verifier, none, out,
      by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty =>
      exact ⟨_, port1, verifier, none, out, rfl, _, _, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | WorkLimit =>
      exact ⟨_, port1, verifier, none, out, rfl, _, _, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨dm, hdm⟩ := hrx.meta_ref port1 rx
      obtain ⟨dv, hdv⟩ := hrx.view port1 rx
      obtain ⟨outcome, v', span', out', hins, -⟩ :=
        enveloped_inspect_rx_spec vi hv di hd verifier none decoder out dm dv
      obtain ⟨⟨rr, port2⟩, hret⟩ := hrx.return_rx port1 rx
      exact ⟨_, port2, v', span', out',
        by simp [hdm, hdv, hins, hret, finish_return_outcome_spec],
        .Ok (.Frame rx), port1, rfl, dm, dv, outcome, rr,
        hdm, hdv, hins, hret, finish_return_outcome_spec rr outcome⟩

/-! ## `WireInPlaceReader`, `VerifiedReader`, `EnvelopedNativeReader`, `EnvelopedInPlaceReader` -/

theorem wire_in_place_reader_new_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (codec : W) (out : M) :
    loan.readers.WireInPlaceReader.impl.new w codec out = ok ({ codec, out }, fun r => r.out) := rfl

theorem wire_in_place_reader_read_into_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (hw : WireCoreTotal w) (self : loan.readers.WireInPlaceReader W M)
    (metaRef : frame.FrameMetaRef) (bytes : Option (Slice U8)) :
    ∃ r self1,
      loan.readers.WireInPlaceReader.impl.read_into w self metaRef bytes =
        ok (r, self1, fun s => { self with out := s.out }) ∧
      self1.codec = self.codec ∧
      ∃ v' span',
        loan.readers.enveloped_read_verified wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
          (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
          () none self.codec self.out metaRef bytes = ok (r, v', span', self1.out) := by
  unfold loan.readers.WireInPlaceReader.impl.read_into
  obtain ⟨r, v', span', out', hrv, -⟩ :=
    enveloped_read_verified_spec wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
      (fun v s => ⟨_, v, (no_envelope_verify_span_spec v s).2⟩)
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      () none self.codec self.out metaRef bytes
  exact ⟨r, { self with out := out' }, by simp [hrv], rfl, v', span', hrv⟩

theorem wire_in_place_reader_receive_on_spec {W M P : Type} {N T : Usize}
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (self : loan.readers.WireInPlaceReader W M) (port : P) (route : frame.RouteHandle)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.WireInPlaceReader.impl.receive_on w z self port route mark =
        ok (r, self1, fun s => { self with out := s.out }, port') ∧
      self1.codec = self.codec ∧
      ∃ v' span',
        loan.readers.enveloped_receive_on z wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
          (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
          port (route, mark) () none self.codec self.out = ok (r, port', v', span', self1.out) := by
  unfold loan.readers.WireInPlaceReader.impl.receive_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_on_spec z hz wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
      (fun v s => ⟨_, v, (no_envelope_verify_span_spec v s).2⟩)
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      port route mark () none self.codec self.out
  exact ⟨r, { self with out := out' }, port', by simp [hrec], rfl, v', span', hrec⟩

theorem wire_in_place_reader_receive_rx_on_spec {W M P : Type}
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (self : loan.readers.WireInPlaceReader W M) (port : P) (route : frame.RxRoute)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.WireInPlaceReader.impl.receive_rx_on w rx_inst self port route mark =
        ok (r, self1, fun s => { self with out := s.out }, port') ∧
      self1.codec = self.codec ∧
      ∃ v' span',
        loan.readers.enveloped_receive_rx_on rx_inst wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
          (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
          port (route, mark) () none self.codec self.out = ok (r, port', v', span', self1.out) := by
  unfold loan.readers.WireInPlaceReader.impl.receive_rx_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_rx_on_spec rx_inst hrx wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify
      (fun v s => ⟨_, v, (no_envelope_verify_span_spec v s).2⟩)
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      port route mark () none self.codec self.out
  exact ⟨r, { self with out := out' }, port', by simp [hrec], rfl, v', span', hrec⟩

theorem verified_reader_new_spec {V R : Type} (vi : wire.WireEnvelopeVerify V)
    (verifier : V) (inner : R) :
    loan.readers.VerifiedReader.impl.new vi verifier inner =
      ok ({ verifier, inner, last_verified := none }, fun vr => (vr.verifier, vr.inner)) := rfl

theorem verified_reader_last_verified_spec {V R : Type} (vi : wire.WireEnvelopeVerify V)
    (self : loan.readers.VerifiedReader V R) :
    loan.readers.VerifiedReader.impl.last_verified vi self = ok self.last_verified := rfl

theorem verified_reader_header_only_status_spec {V R : Type} (vi : wire.WireEnvelopeVerify V)
    (self : loan.readers.VerifiedReader V R) :
    loan.readers.VerifiedReader.impl.header_only_status vi self =
      ok (match self.last_verified with | some (.HeaderOnly c) => some c | _ => none) := by
  unfold loan.readers.VerifiedReader.impl.header_only_status
  exact header_only_from_span_spec self.last_verified

theorem verified_reader_read_verified_spec {V R : Type} (vi : wire.WireEnvelopeVerify V)
    (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (lr : loan.LoanReader R) (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (self : loan.readers.VerifiedReader V R) (metaRef : frame.FrameMetaRef) (bytes : Option (Slice U8)) :
    ∃ r self1,
      loan.readers.VerifiedReader.impl.read_verified vi lr self metaRef bytes =
        ok (r, self1, fun s => { s with last_verified := self.last_verified }) ∧
      loan.readers.enveloped_read_verified vi
        (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
        self.verifier self.last_verified () self.inner metaRef bytes =
        ok (r, self1.verifier, self1.last_verified, self1.inner) := by
  unfold loan.readers.VerifiedReader.impl.read_verified
  obtain ⟨r, v', span', out', hrv, -⟩ :=
    enveloped_read_verified_spec vi hv
      (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := loan_reader_inner_spec lr hlr m s o; exact ⟨r, o', h⟩)
      self.verifier self.last_verified () self.inner metaRef bytes
  exact ⟨r, { verifier := v', inner := out', last_verified := span' }, by simp [hrv], hrv⟩

theorem verified_reader_receive_on_spec {V R P : Type} {N T : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (lr : loan.LoanReader R) (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (self : loan.readers.VerifiedReader V R) (port : P) (route : frame.RouteHandle)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.VerifiedReader.impl.receive_on vi lr z self port route mark =
        ok (r, self1, fun s => { s with last_verified := self.last_verified }, port') ∧
      loan.readers.enveloped_receive_on z vi
        (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
        port (route, mark) self.verifier self.last_verified () self.inner =
        ok (r, port', self1.verifier, self1.last_verified, self1.inner) := by
  unfold loan.readers.VerifiedReader.impl.receive_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_on_spec z hz vi hv
      (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := loan_reader_inner_spec lr hlr m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified () self.inner
  exact ⟨r, { verifier := v', inner := out', last_verified := span' }, port', by simp [hrec], hrec⟩

theorem verified_reader_receive_rx_on_spec {V R P : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (lr : loan.LoanReader R) (hlr : ∀ r m p, ∃ out r', lr.read r m p = ok (out, r'))
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (self : loan.readers.VerifiedReader V R) (port : P) (route : frame.RxRoute)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.VerifiedReader.impl.receive_rx_on vi lr rx_inst self port route mark =
        ok (r, self1, fun s => { s with last_verified := self.last_verified }, port') ∧
      loan.readers.enveloped_receive_rx_on rx_inst vi
        (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
        port (route, mark) self.verifier self.last_verified () self.inner =
        ok (r, port', self1.verifier, self1.last_verified, self1.inner) := by
  unfold loan.readers.VerifiedReader.impl.receive_rx_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_rx_on_spec rx_inst hrx vi hv
      (loan.readers.LoanReaderInner.Insts.Up_coreLoanReadersVerifiedInner lr)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := loan_reader_inner_spec lr hlr m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified () self.inner
  exact ⟨r, { verifier := v', inner := out', last_verified := span' }, port', by simp [hrec], hrec⟩

theorem enveloped_native_reader_new_spec {V W N : Type} (vi : wire.WireEnvelopeVerify V)
    (w : wire.UNativeWire W N) (verifier : V) (codec : W) (layoutId : U32) (out : N) :
    loan.readers.EnvelopedNativeReader.impl.new vi w verifier codec layoutId out =
      ok ({ verifier, codec, layout_id := layoutId, out, last_verified := none },
        fun r => (r.verifier, r.out)) := rfl

theorem enveloped_native_reader_last_verified_spec {V W N : Type} (vi : wire.WireEnvelopeVerify V)
    (w : wire.UNativeWire W N) (self : loan.readers.EnvelopedNativeReader V W N) :
    loan.readers.EnvelopedNativeReader.impl.last_verified vi w self = ok self.last_verified := rfl

theorem enveloped_native_reader_header_only_status_spec {V W N : Type}
    (vi : wire.WireEnvelopeVerify V) (w : wire.UNativeWire W N)
    (self : loan.readers.EnvelopedNativeReader V W N) :
    loan.readers.EnvelopedNativeReader.impl.header_only_status vi w self =
      ok (match self.last_verified with | some (.HeaderOnly c) => some c | _ => none) := by
  unfold loan.readers.EnvelopedNativeReader.impl.header_only_status
  exact header_only_from_span_spec self.last_verified

theorem enveloped_native_reader_read_native_spec {V W N : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.UNativeWire W N) (hw : NativeWireTotal w) (copy : core.marker.Copy N)
    (self : loan.readers.EnvelopedNativeReader V W N) (bytes : Option (Slice U8)) :
    ∃ r self1,
      loan.readers.EnvelopedNativeReader.impl.read_native vi w copy self bytes =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }) ∧
      self1.codec = self.codec ∧ self1.layout_id = self.layout_id ∧
      ∃ vr v' span',
        loan.readers.verify_frame_span vi self.verifier bytes self.last_verified = ok (vr, v', span') ∧
        self1.verifier = v' ∧ self1.last_verified = span' ∧
        match vr with
        | .Err code => r = .Err code ∧ self1.out = self.out
        | .Ok none => self1.out = self.out ∧
            ∃ st, span' = some (.HeaderOnly st) ∧ r = .Err (refusalStatus st)
        | .Ok (some innerBytes) =>
          ∃ ir, wire.inspect_checked w copy self.codec self.layout_id innerBytes = ok ir ∧
            match ir with
            | .Ok v => r = .Ok () ∧ self1.out = v
            | .Err code => r = .Err code ∧ self1.out = self.out := by
  unfold loan.readers.EnvelopedNativeReader.impl.read_native
  obtain ⟨vr, v', span', hvf, hvspec⟩ := verify_frame_span_spec vi hv self.verifier bytes self.last_verified
  simp only [hvf, bind_ok]
  cases vr with
  | Err code =>
    exact ⟨.Err code, { self with verifier := v', last_verified := span' }, rfl, rfl, rfl,
      .Err code, v', span', rfl, rfl, rfl, rfl, rfl⟩
  | Ok innerOpt =>
    cases innerOpt with
    | none =>
      have hho : ∃ st, span' = some (.HeaderOnly st) := by
        cases bytes with
        | none => cases hvspec.1
        | some payload =>
          obtain ⟨sr, _, hsr⟩ := hvspec
          cases sr with
          | Err _ => cases hsr.1
          | Ok sp =>
            cases sp with
            | HeaderOnly st => exact ⟨st, hsr.2⟩
            | Payload off len =>
              by_cases hfit : off.val + len.val ≤ payload.val.length
              · simp only [hfit, ↓reduceIte] at hsr
                obtain ⟨_, hcontra, -⟩ := hsr
                cases hcontra
              · simp only [hfit, ↓reduceIte] at hsr
                cases hsr.1
      obtain ⟨st, hsp⟩ := hho
      subst hsp
      exact ⟨.Err (refusalStatus st), { self with verifier := v', last_verified := some (.HeaderOnly st) },
        by simp [header_only_status_or_internal_spec], rfl, rfl, .Ok none, v', some (.HeaderOnly st),
        rfl, rfl, rfl, rfl, st, rfl, rfl⟩
    | some innerBytes =>
      obtain ⟨cid, hcid⟩ := hw.layout_id self.codec
      obtain ⟨ir, hir, -⟩ :=
        inspect_checked_spec w copy self.codec self.layout_id innerBytes cid hcid (hw.inspect self.codec innerBytes)
      cases ir with
      | Ok v =>
        exact ⟨.Ok (), { self with verifier := v', out := v, last_verified := span' },
          by simp [hir], rfl, rfl, .Ok (some innerBytes), v', span', rfl, rfl, rfl,
          .Ok v, hir, rfl, rfl⟩
      | Err code =>
        exact ⟨.Err code, { self with verifier := v', last_verified := span' },
          by simp [hir], rfl, rfl, .Ok (some innerBytes), v', span', rfl, rfl, rfl,
          .Err code, hir, rfl, rfl⟩

theorem enveloped_native_reader_receive_on_spec {V W N P : Type} {TC TR : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.UNativeWire W N) (hw : NativeWireTotal w) (copy : core.marker.Copy N)
    (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (self : loan.readers.EnvelopedNativeReader V W N) (port : P) (route : frame.RouteHandle)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.EnvelopedNativeReader.impl.receive_on vi w copy z self port route mark =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }, port') ∧
      self1.codec = self.codec ∧ self1.layout_id = self.layout_id ∧
      loan.readers.enveloped_receive_on z vi
        (loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner w copy)
        port (route, mark) self.verifier self.last_verified
        { codec := self.codec, layout_id := self.layout_id } self.out =
        ok (r, port', self1.verifier, self1.last_verified, self1.out) := by
  unfold loan.readers.EnvelopedNativeReader.impl.receive_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_on_spec z hz vi hv
      (loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner w copy)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := native_inner_spec w hw copy d m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified
      { codec := self.codec, layout_id := self.layout_id } self.out
  exact ⟨r, { self with verifier := v', out := out', last_verified := span' }, port',
    by simp [hrec], rfl, rfl, hrec⟩

theorem enveloped_native_reader_receive_rx_on_spec {V W N P : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.UNativeWire W N) (hw : NativeWireTotal w) (copy : core.marker.Copy N)
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (self : loan.readers.EnvelopedNativeReader V W N) (port : P) (route : frame.RxRoute)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.EnvelopedNativeReader.impl.receive_rx_on vi w copy rx_inst self port route mark =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }, port') ∧
      self1.codec = self.codec ∧ self1.layout_id = self.layout_id ∧
      loan.readers.enveloped_receive_rx_on rx_inst vi
        (loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner w copy)
        port (route, mark) self.verifier self.last_verified
        { codec := self.codec, layout_id := self.layout_id } self.out =
        ok (r, port', self1.verifier, self1.last_verified, self1.out) := by
  unfold loan.readers.EnvelopedNativeReader.impl.receive_rx_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_rx_on_spec rx_inst hrx vi hv
      (loan.readers.NativeInner.Insts.Up_coreLoanReadersVerifiedInner w copy)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := native_inner_spec w hw copy d m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified
      { codec := self.codec, layout_id := self.layout_id } self.out
  exact ⟨r, { self with verifier := v', out := out', last_verified := span' }, port',
    by simp [hrec], rfl, rfl, hrec⟩

theorem enveloped_in_place_reader_new_spec {V W M : Type} (vi : wire.WireEnvelopeVerify V)
    (w : wire.USerializedWireCore W M) (verifier : V) (codec : W) (out : M) :
    loan.readers.EnvelopedInPlaceReader.impl.new vi w verifier codec out =
      ok ({ verifier, codec, out, last_verified := none }, fun r => (r.verifier, r.out)) := rfl

theorem enveloped_in_place_reader_last_verified_spec {V W M : Type}
    (vi : wire.WireEnvelopeVerify V) (w : wire.USerializedWireCore W M)
    (self : loan.readers.EnvelopedInPlaceReader V W M) :
    loan.readers.EnvelopedInPlaceReader.impl.last_verified vi w self = ok self.last_verified := rfl

theorem enveloped_in_place_reader_header_only_status_spec {V W M : Type}
    (vi : wire.WireEnvelopeVerify V) (w : wire.USerializedWireCore W M)
    (self : loan.readers.EnvelopedInPlaceReader V W M) :
    loan.readers.EnvelopedInPlaceReader.impl.header_only_status vi w self =
      ok (match self.last_verified with | some (.HeaderOnly c) => some c | _ => none) := by
  unfold loan.readers.EnvelopedInPlaceReader.impl.header_only_status
  exact header_only_from_span_spec self.last_verified

theorem enveloped_in_place_reader_read_into_spec {V W M : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (self : loan.readers.EnvelopedInPlaceReader V W M) (metaRef : frame.FrameMetaRef)
    (bytes : Option (Slice U8)) :
    ∃ r self1,
      loan.readers.EnvelopedInPlaceReader.impl.read_into vi w self metaRef bytes =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }) ∧
      self1.codec = self.codec ∧
      loan.readers.enveloped_read_verified vi
        (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
        self.verifier self.last_verified self.codec self.out metaRef bytes =
        ok (r, self1.verifier, self1.last_verified, self1.out) := by
  unfold loan.readers.EnvelopedInPlaceReader.impl.read_into
  obtain ⟨r, v', span', out', hrv, -⟩ :=
    enveloped_read_verified_spec vi hv
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      self.verifier self.last_verified self.codec self.out metaRef bytes
  exact ⟨r, { self with verifier := v', out := out', last_verified := span' }, by simp [hrv], rfl, hrv⟩

theorem enveloped_in_place_reader_receive_on_spec {V W M P : Type} {TC TR : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (self : loan.readers.EnvelopedInPlaceReader V W M) (port : P) (route : frame.RouteHandle)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.EnvelopedInPlaceReader.impl.receive_on vi w z self port route mark =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }, port') ∧
      self1.codec = self.codec ∧
      loan.readers.enveloped_receive_on z vi
        (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
        port (route, mark) self.verifier self.last_verified self.codec self.out =
        ok (r, port', self1.verifier, self1.last_verified, self1.out) := by
  unfold loan.readers.EnvelopedInPlaceReader.impl.receive_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_on_spec z hz vi hv
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified self.codec self.out
  exact ⟨r, { self with verifier := v', out := out', last_verified := span' }, port',
    by simp [hrec], rfl, hrec⟩

theorem enveloped_in_place_reader_receive_rx_on_spec {V W M P : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (rx_inst : transport.UZeroCopyRx P) (hrx : RxTotal rx_inst)
    (self : loan.readers.EnvelopedInPlaceReader V W M) (port : P) (route : frame.RxRoute)
    (mark : frame.DrainMark) :
    ∃ r self1 port',
      loan.readers.EnvelopedInPlaceReader.impl.receive_rx_on vi w rx_inst self port route mark =
        ok (r, self1, fun s => { self with verifier := s.verifier, out := s.out }, port') ∧
      self1.codec = self.codec ∧
      loan.readers.enveloped_receive_rx_on rx_inst vi
        (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
        port (route, mark) self.verifier self.last_verified self.codec self.out =
        ok (r, port', self1.verifier, self1.last_verified, self1.out) := by
  unfold loan.readers.EnvelopedInPlaceReader.impl.receive_rx_on
  obtain ⟨r, port', v', span', out', hrec, -⟩ :=
    enveloped_receive_rx_on_spec rx_inst hrx vi hv
      (loan.readers.SerializedInner.Insts.Up_coreLoanReadersVerifiedInner w)
      (fun d m s o => by obtain ⟨r, o', h, -⟩ := serialized_inner_spec w hw d m s o; exact ⟨r, o', h⟩)
      port route mark self.verifier self.last_verified self.codec self.out
  exact ⟨r, { self with verifier := v', out := out', last_verified := span' }, port',
    by simp [hrec], rfl, hrec⟩

/-! ## Unified enveloped writers (`enveloped_*`, `EnvelopedWriter`, `EnvelopedNativeWriter`) -/

theorem enveloped_write_slot_spec {E B : Type} (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (env : E) (body : B) (slot : Slice U8) :
    ∃ r env' out,
      loan.writers.enveloped_write_slot ei ep env body slot = ok (r, env', out) ∧
      ∃ hlen rres c1 s1,
        ei.header_len env = ok hlen ∧
        loan.cursor.SlotCursor.impl.reserve_span ⟨0#usize, false⟩ slot hlen = ok (rres, c1, s1) ∧
        match rres with
        | .Err code => r = .Err code ∧ env' = env ∧ out = cleared s1
        | .Ok hdrSpan =>
          ∃ pa ral c2 s2,
            ei.payload_align env = ok pa ∧
            loan.cursor.SlotCursor.impl.align_to c1 s1 pa = ok (ral, c2, s2) ∧
            match ral with
            | .Err code => r = .Err code ∧ env' = env ∧ out = cleared s2
            | .Ok _ =>
              ∃ rb c3 s3,
                loan.cursor.SlotCursor.impl.write_tail_with ep c2 s2 body = ok (rb, c3, s3) ∧
                match rb with
                | .Err code => r = .Err code ∧ env' = env ∧ out = cleared s3
                | .Ok bodySpan =>
                  loan.cursor.seal_cursor_envelope ei env s3 c3 hdrSpan bodySpan = ok (r, env', out) := by
  unfold loan.writers.enveloped_write_slot
  obtain ⟨hlen, hh⟩ := he.header_len env
  obtain ⟨rres, c1, s1, hres, -⟩ := slot_cursor_reserve_span_spec ⟨0#usize, false⟩ slot hlen
  cases rres with
  | Err code =>
    exact ⟨.Err code, env, cleared s1, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres],
      hlen, .Err code, c1, s1, hh, hres, rfl, rfl, rfl⟩
  | Ok hdrSpan =>
    obtain ⟨pa, hpa, hwf⟩ := he.payload_align env
    obtain ⟨ral, c2, s2, hal, -⟩ := slot_cursor_align_to_spec c1 s1 pa hwf
    cases ral with
    | Err code =>
      exact ⟨.Err code, env, cleared s2, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres, hpa, hal],
        hlen, .Ok hdrSpan, c1, s1, hh, hres, pa, .Err code, c2, s2, hpa, hal, rfl, rfl, rfl⟩
    | Ok pad =>
      obtain ⟨rb, c3, s3, hwt, -⟩ := slot_cursor_write_tail_with_spec ep c2 s2 body (hep body)
      cases rb with
      | Err code =>
        exact ⟨.Err code, env, cleared s3, by simp [refuse_slot_spec, slot_cursor_new_spec, hh, hres, hpa, hal, hwt],
          hlen, .Ok hdrSpan, c1, s1, hh, hres, pa, .Ok pad, c2, s2, hpa, hal,
          .Err code, c3, s3, hwt, rfl, rfl, rfl⟩
      | Ok bodySpan =>
        obtain ⟨r, env', out, hseal, -⟩ :=
          seal_cursor_envelope_spec ei he.seal_in_place env s3 c3 hdrSpan bodySpan
        exact ⟨r, env', out, by simp [slot_cursor_new_spec, hh, hres, hpa, hal, hwt, hseal],
          hlen, .Ok hdrSpan, c1, s1, hh, hres, pa, .Ok pad, c2, s2, hpa, hal,
          .Ok bodySpan, c3, s3, hwt, hseal⟩

theorem enveloped_write_checked_spec {E B : Type} (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (env : E) (body : B) (slot : core.result.Result (Slice U8) status.UStatusCode) (cap : U32) :
    ∃ r env' slot',
      loan.writers.enveloped_write_checked ei ep env body slot cap = ok (r, env', slot') ∧
      match slot with
      | .Err e => r = .Err (.Slot (refusalStatus e)) ∧ env' = env ∧ slot' = .Err e
      | .Ok s =>
        if s.val.length ≠ cap.val then
          r = .Err (.Slot (codeOf .Internal)) ∧ env' = env ∧ slot' = .Ok s
        else
          ∃ wr s1,
            loan.writers.enveloped_write_slot ei ep env body s = ok (wr, env', s1) ∧
            slot' = .Ok s1 ∧
            r = match wr with | .Ok n => .Ok n | .Err e => .Err (.Writer e) := by
  unfold loan.writers.enveloped_write_checked
  cases slot with
  | Err e =>
    exact ⟨.Err (.Slot (refusalStatus e)), env, .Err e,
      by simp [not_exposed_spec, commit_status_spec, notExposed], rfl, rfl, rfl⟩
  | Ok s =>
    simp only [lift, bind_ok]
    by_cases hne : Slice.len s != UScalar.cast .Usize cap
    · have hne' : s.val.length ≠ cap.val := by
        intro heq; apply bne_iff_ne.mp hne
        apply UScalar.eq_of_val_eq
        rw [Slice.len_val, cast_u32_usize]; exact heq
      exact ⟨.Err (.Slot (codeOf .Internal)), env, .Ok s, by simp [hne, from_code_eq], by simp [hne']⟩
    · have heq : s.val.length = cap.val := by
        have h1 : Slice.len s = UScalar.cast .Usize cap := by
          by_contra h; exact hne (bne_iff_ne.mpr h)
        have h2 := congrArg UScalar.val h1
        rwa [Slice.len_val, cast_u32_usize] at h2
      obtain ⟨wr, env', s1, hws, -⟩ := enveloped_write_slot_spec ei he ep hep env body s
      simp only [hne, heq, ne_eq, not_true_eq_false, ↓reduceIte, hws, bind_ok, uncurry_apply_pair]
      cases wr <;> exact ⟨_, env', .Ok s1, rfl, _, s1, rfl, rfl, rfl⟩

theorem enveloped_finish_on_spec {P E B : Type} {N T : Usize}
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (port : P) (tx : lease.TxReservation) (plen : Option U32) (env : E) (body : B) :
    ∃ r port' env',
      loan.writers.enveloped_finish_on z ei ep port tx plen env body = ok (r, port', env') ∧
      match plen with
      | none => ∃ cr, z.commit_loan port tx none = ok (cr, port') ∧ env' = env ∧
          r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
      | some cap =>
        ∃ sr sback outcome sr1,
          z.slot_mut port tx = ok (sr, sback) ∧
          loan.writers.enveloped_write_checked ei ep env body sr cap = ok (outcome, env', sr1) ∧
          loan.cursor.settle_publish_outcome z (sback sr1) tx outcome = ok (r, port') := by
  unfold loan.writers.enveloped_finish_on
  cases plen with
  | none =>
    obtain ⟨⟨cr, port1⟩, hcom⟩ := hz.commit port tx none
    cases cr <;> exact ⟨_, port1, env, by simp [hcom], _, hcom, rfl, rfl⟩
  | some cap =>
    obtain ⟨⟨sr, sback⟩, hsl⟩ := hz.slot_mut port tx
    obtain ⟨outcome, env', sr1, hwc, -⟩ := enveloped_write_checked_spec ei he ep hep env body sr cap
    obtain ⟨r, port2, hset, -⟩ := settle_publish_outcome_spec z hz (sback sr1) tx outcome
    exact ⟨r, port2, env', by simp [hsl, hwc, hset], sr, sback, outcome, sr1, hsl, hwc, hset⟩

theorem enveloped_publish_on_spec {P E B : Type} {N T : Usize}
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (port : P) (route : frame.RouteHandle) (m : frame.FrameMeta N T) (env : E) (body : B) :
    ∃ r port' env',
      loan.writers.enveloped_publish_on z ei ep port route m env body = ok (r, port', env') ∧
      ∃ rr port1, z.reserve_loan port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ env' = env
        | .Ok tx =>
            loan.writers.enveloped_finish_on z ei ep port1 tx m.payload_len env body =
              ok (r, port', env') := by
  unfold loan.writers.enveloped_publish_on
  obtain ⟨⟨rr, port1⟩, hres⟩ := hz.reserve port route m
  simp only [hres, bind_ok, uncurry_apply_pair]
  cases rr with
  | Err e =>
    exact ⟨_, port1, env, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    obtain ⟨r, port2, env', hfin, -⟩ :=
      enveloped_finish_on_spec z hz ei he ep hep port1 tx m.payload_len env body
    exact ⟨r, port2, env', by simp [frame_payload_len_spec, hfin], .Ok tx, port1, rfl, hfin⟩

theorem enveloped_publish_ref_on_spec {P E B : Type} {N T : Usize}
    (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit P)
    (hrs : ∀ p h m, ∃ rr p1, rs.reserve_loan_ref p h m = ok (rr, p1))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (port : P) (route : frame.RouteHandle) (m : frame.FrameMetaRef) (env : E) (body : B) :
    ∃ r port' env',
      loan.writers.enveloped_publish_ref_on z rs ei ep port route m env body = ok (r, port', env') ∧
      ∃ rr port1, rs.reserve_loan_ref port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ env' = env
        | .Ok tx =>
            loan.writers.enveloped_finish_on z ei ep port1 tx m.payload_len env body =
              ok (r, port', env') := by
  unfold loan.writers.enveloped_publish_ref_on
  obtain ⟨rr, port1, hres⟩ := hrs port route m
  simp only [hres, bind_ok, uncurry_apply_pair]
  cases rr with
  | Err e =>
    exact ⟨_, port1, env, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    obtain ⟨r, port2, env', hfin, -⟩ :=
      enveloped_finish_on_spec z hz ei he ep hep port1 tx m.payload_len env body
    exact ⟨r, port2, env', by simp [frame_ref_payload_len_spec, hfin], .Ok tx, port1, rfl, hfin⟩

theorem enveloped_publish_tx_on_spec {P E B : Type}
    (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ep : loan.cursor.EnvelopedPayload B)
    (hep : ∀ b s, ∃ r s', ep.write_tail b s = ok (r, s'))
    (port : P) (route : frame.TxRoute) (m : frame.FrameMetaRef) (env : E) (body : B) :
    ∃ r port' env',
      loan.writers.enveloped_publish_tx_on t ei ep port route m env body = ok (r, port', env') ∧
      ∃ rr port1, t.reserve_tx_ref port route m = ok (rr, port1) ∧
        match rr with
        | .Err e => r = .Err (.Reserve (refusalStatus e)) ∧ port' = port1 ∧ env' = env
        | .Ok tx =>
          match m.payload_len with
          | none => ∃ cr, t.commit_tx port1 tx none = ok (cr, port') ∧ env' = env ∧
              r = match cr with | .Ok _ => .Ok () | .Err d => .Err (.Commit d)
          | some cap =>
            ∃ sr sback outcome sr1,
              t.tx_slot_mut port1 tx = ok (sr, sback) ∧
              loan.writers.enveloped_write_checked ei ep env body sr cap = ok (outcome, env', sr1) ∧
              loan.cursor.settle_tx_publish_outcome t (sback sr1) tx outcome = ok (r, port') := by
  unfold loan.writers.enveloped_publish_tx_on
  obtain ⟨⟨rr, port1⟩, hres⟩ := ht.reserve port route m
  simp only [hres, bind_ok, uncurry_apply_pair]
  cases rr with
  | Err e =>
    exact ⟨_, port1, env, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl, rfl⟩
  | Ok tx =>
    simp only [frame_ref_payload_len_spec, bind_ok]
    cases hm : m.payload_len with
    | none =>
      obtain ⟨⟨cr, port2⟩, hcom⟩ := ht.commit port1 tx none
      cases cr <;> exact ⟨_, port2, env, by simp [hcom], .Ok tx, port1, rfl, _, hcom, rfl, rfl⟩
    | some cap =>
      obtain ⟨⟨sr, sback⟩, hsl⟩ := ht.slot_mut port1 tx
      obtain ⟨outcome, env', sr1, hwc, -⟩ := enveloped_write_checked_spec ei he ep hep env body sr cap
      obtain ⟨r, port3, hset, -⟩ := settle_tx_publish_outcome_spec t ht (sback sr1) tx outcome
      exact ⟨r, port3, env', by simp [hsl, hwc, hset],
        .Ok tx, port1, rfl, sr, sback, outcome, sr1, hsl, hwc, hset⟩

theorem enveloped_writer_new_spec {E W M : Type} (ei : wire.WireEnvelope E)
    (w : wire.USerializedWireCore W M) (env : E) (codec : W) (msg : M) :
    loan.writers.EnvelopedWriter.impl.new ei w env codec msg =
      ok ({ envelope := env, codec, message := msg }, fun ew => ew.envelope) := rfl

theorem enveloped_writer_write_slot_spec {E W M : Type} (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (w : wire.USerializedWireCore W M) (hw : WireCoreTotal w)
    (self : loan.writers.EnvelopedWriter E W M) (slot : Slice U8) :
    ∃ r self1 out,
      loan.writers.EnvelopedWriter.impl.write_slot ei w self slot =
        ok (r, self1, fun s => { self with envelope := s.envelope }, out) ∧
      self1.codec = self.codec ∧ self1.message = self.message ∧
      loan.writers.enveloped_write_slot ei
        (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
        self.envelope { codec := self.codec, message := self.message } slot =
        ok (r, self1.envelope, out) := by
  unfold loan.writers.EnvelopedWriter.impl.write_slot
  obtain ⟨r, env', out, hws, -⟩ :=
    enveloped_write_slot_spec ei he
      (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => by
        obtain ⟨⟨er, s'⟩, h, -⟩ := encode_checked_spec w b.codec b.message s (hw.encode b.codec b.message s)
        exact ⟨er, s', h⟩)
      self.envelope { codec := self.codec, message := self.message } slot
  exact ⟨r, { self with envelope := env' }, out, by simp [hws], rfl, rfl, hws⟩

theorem check_format_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (codec : W) (len : Option U32) (fmt cfmt : frame.WireFormatId)
    (hfmt : w.wire_format codec = ok cfmt) :
    loan.writers.check_format w codec len fmt =
      ok (if len.isSome ∧ cfmt ≠ fmt then .Err (.Reserve (codeOf .InvalidArgument)) else .Ok ()) := by
  cases len with
  | none => rfl
  | some _ =>
    simp only [loan.writers.check_format, is_some_eq, Option.isSome_some, ↓reduceIte, hfmt,
      bind_ok, wire_format_ne_eq, decide_eq_true_eq, true_and,
      status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq]
    split <;> rfl

theorem enveloped_writer_publish_on_spec {E W M P : Type} {N T : Usize}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.USerializedWireCore W M)
    (hw : WireCoreTotal w) (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (self : loan.writers.EnvelopedWriter E W M) (port : P) (route : frame.RouteHandle)
    (m : frame.FrameMeta N T) :
    ∃ fmt, w.wire_format self.codec = ok fmt ∧ ∃ r self1 port',
      loan.writers.EnvelopedWriter.impl.publish_on ei w z self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.message = self.message ∧
      if m.payload_len.isSome ∧ fmt ≠ m.format then
        r = .Err (.Reserve (codeOf .InvalidArgument)) ∧ self1 = self ∧ port' = port
      else
        loan.writers.enveloped_publish_on z ei
          (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
          port route m self.envelope { codec := self.codec, message := self.message } =
          ok (r, port', self1.envelope) := by
  obtain ⟨fmt, hfmt⟩ := hw.wire_format self.codec
  refine ⟨fmt, hfmt, ?_⟩
  unfold loan.writers.EnvelopedWriter.impl.publish_on
  rw [frame_payload_len_spec, bind_ok, frame_wire_format_spec, bind_ok,
    check_format_spec w self.codec _ _ fmt hfmt, bind_ok]
  by_cases h : m.payload_len.isSome ∧ fmt ≠ m.format
  · simp only [ite_eq_left h]
    exact ⟨_, self, port, rfl, rfl, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_on_spec z hz ei he
      (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => by
        obtain ⟨⟨er, s'⟩, h, -⟩ := encode_checked_spec w b.codec b.message s (hw.encode b.codec b.message s)
        exact ⟨er, s', h⟩)
      port route m self.envelope { codec := self.codec, message := self.message }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

theorem enveloped_writer_publish_ref_on_spec {E W M P : Type} {N T : Usize}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.USerializedWireCore W M)
    (hw : WireCoreTotal w) (z : transport.UZeroCopyTransportCore P N T) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit P)
    (hrs : ∀ p h m, ∃ rr p1, rs.reserve_loan_ref p h m = ok (rr, p1))
    (self : loan.writers.EnvelopedWriter E W M) (port : P) (route : frame.RouteHandle)
    (m : frame.FrameMetaRef) :
    ∃ fmt, w.wire_format self.codec = ok fmt ∧ ∃ r self1 port',
      loan.writers.EnvelopedWriter.impl.publish_ref_on ei w z rs self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.message = self.message ∧
      if m.payload_len.isSome ∧ fmt ≠ m.format then
        r = .Err (.Reserve (codeOf .InvalidArgument)) ∧ self1 = self ∧ port' = port
      else
        loan.writers.enveloped_publish_ref_on z rs ei
          (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
          port route m self.envelope { codec := self.codec, message := self.message } =
          ok (r, port', self1.envelope) := by
  obtain ⟨fmt, hfmt⟩ := hw.wire_format self.codec
  refine ⟨fmt, hfmt, ?_⟩
  unfold loan.writers.EnvelopedWriter.impl.publish_ref_on
  rw [frame_ref_payload_len_spec, bind_ok, frame_ref_wire_format_spec, bind_ok,
    check_format_spec w self.codec _ _ fmt hfmt, bind_ok]
  by_cases h : m.payload_len.isSome ∧ fmt ≠ m.format
  · simp only [ite_eq_left h]
    exact ⟨_, self, port, rfl, rfl, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_ref_on_spec z hz rs hrs ei he
      (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => by
        obtain ⟨⟨er, s'⟩, h, -⟩ := encode_checked_spec w b.codec b.message s (hw.encode b.codec b.message s)
        exact ⟨er, s', h⟩)
      port route m self.envelope { codec := self.codec, message := self.message }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

theorem enveloped_writer_publish_tx_on_spec {E W M P : Type}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.USerializedWireCore W M)
    (hw : WireCoreTotal w) (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (self : loan.writers.EnvelopedWriter E W M) (port : P) (route : frame.TxRoute)
    (m : frame.FrameMetaRef) :
    ∃ fmt, w.wire_format self.codec = ok fmt ∧ ∃ r self1 port',
      loan.writers.EnvelopedWriter.impl.publish_tx_on ei w t self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.message = self.message ∧
      if m.payload_len.isSome ∧ fmt ≠ m.format then
        r = .Err (.Reserve (codeOf .InvalidArgument)) ∧ self1 = self ∧ port' = port
      else
        loan.writers.enveloped_publish_tx_on t ei
          (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
          port route m self.envelope { codec := self.codec, message := self.message } =
          ok (r, port', self1.envelope) := by
  obtain ⟨fmt, hfmt⟩ := hw.wire_format self.codec
  refine ⟨fmt, hfmt, ?_⟩
  unfold loan.writers.EnvelopedWriter.impl.publish_tx_on
  rw [frame_ref_payload_len_spec, bind_ok, frame_ref_wire_format_spec, bind_ok,
    check_format_spec w self.codec _ _ fmt hfmt, bind_ok]
  by_cases h : m.payload_len.isSome ∧ fmt ≠ m.format
  · simp only [ite_eq_left h]
    exact ⟨_, self, port, rfl, rfl, rfl, rfl, rfl, rfl⟩
  simp only [ite_eq_right h]
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_tx_on_spec t ht ei he
      (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => by
        obtain ⟨⟨er, s'⟩, h, -⟩ := encode_checked_spec w b.codec b.message s (hw.encode b.codec b.message s)
        exact ⟨er, s', h⟩)
      port route m self.envelope { codec := self.codec, message := self.message }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

theorem enveloped_native_writer_new_spec {E W N : Type} (ei : wire.WireEnvelope E)
    (w : wire.UNativeWire W N) (env : E) (codec : W) (val : N) :
    loan.writers.EnvelopedNativeWriter.impl.new ei w env codec val =
      ok ({ envelope := env, codec, value := val }, fun ew => ew.envelope) := rfl

theorem enveloped_native_writer_write_slot_spec {E W N : Type} (ei : wire.WireEnvelope E)
    (he : EnvTotal ei) (w : wire.UNativeWire W N) (hw : NativeWireTotal w)
    (self : loan.writers.EnvelopedNativeWriter E W N) (slot : Slice U8) :
    ∃ r self1 out,
      loan.writers.EnvelopedNativeWriter.impl.write_slot ei w self slot =
        ok (r, self1, fun s => { self with envelope := s.envelope }, out) ∧
      self1.codec = self.codec ∧ self1.value = self.value ∧
      loan.writers.enveloped_write_slot ei
        (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
        self.envelope { codec := self.codec, value := self.value } slot =
        ok (r, self1.envelope, out) := by
  unfold loan.writers.EnvelopedNativeWriter.impl.write_slot
  obtain ⟨r, env', out, hws, -⟩ :=
    enveloped_write_slot_spec ei he
      (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => native_tail_total w b s (hw.write_into b.codec b.value))
      self.envelope { codec := self.codec, value := self.value } slot
  exact ⟨r, { self with envelope := env' }, out, by simp [hws], rfl, rfl, hws⟩

theorem enveloped_native_writer_publish_on_spec {E W N P : Type} {TC TR : Usize}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.UNativeWire W N)
    (hw : NativeWireTotal w) (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (self : loan.writers.EnvelopedNativeWriter E W N) (port : P) (route : frame.RouteHandle)
    (m : frame.FrameMeta TC TR) :
    ∃ r self1 port',
      loan.writers.EnvelopedNativeWriter.impl.publish_on ei w z self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.value = self.value ∧
      loan.writers.enveloped_publish_on z ei
        (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
        port route m self.envelope { codec := self.codec, value := self.value } =
        ok (r, port', self1.envelope) := by
  unfold loan.writers.EnvelopedNativeWriter.impl.publish_on
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_on_spec z hz ei he
      (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => native_tail_total w b s (hw.write_into b.codec b.value))
      port route m self.envelope { codec := self.codec, value := self.value }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

theorem enveloped_native_writer_publish_ref_on_spec {E W N P : Type} {TC TR : Usize}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.UNativeWire W N)
    (hw : NativeWireTotal w) (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (rs : transport.UZeroCopyRefSubmit P)
    (hrs : ∀ p h m, ∃ rr p1, rs.reserve_loan_ref p h m = ok (rr, p1))
    (self : loan.writers.EnvelopedNativeWriter E W N) (port : P) (route : frame.RouteHandle)
    (m : frame.FrameMetaRef) :
    ∃ r self1 port',
      loan.writers.EnvelopedNativeWriter.impl.publish_ref_on ei w z rs self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.value = self.value ∧
      loan.writers.enveloped_publish_ref_on z rs ei
        (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
        port route m self.envelope { codec := self.codec, value := self.value } =
        ok (r, port', self1.envelope) := by
  unfold loan.writers.EnvelopedNativeWriter.impl.publish_ref_on
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_ref_on_spec z hz rs hrs ei he
      (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => native_tail_total w b s (hw.write_into b.codec b.value))
      port route m self.envelope { codec := self.codec, value := self.value }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

theorem enveloped_native_writer_publish_tx_on_spec {E W N P : Type}
    (ei : wire.WireEnvelope E) (he : EnvTotal ei) (w : wire.UNativeWire W N)
    (hw : NativeWireTotal w) (t : transport.UZeroCopyTx P) (ht : TxTotal t)
    (self : loan.writers.EnvelopedNativeWriter E W N) (port : P) (route : frame.TxRoute)
    (m : frame.FrameMetaRef) :
    ∃ r self1 port',
      loan.writers.EnvelopedNativeWriter.impl.publish_tx_on ei w t self port route m =
        ok (r, self1, fun s => { self with envelope := s.envelope }, port') ∧
      self1.codec = self.codec ∧ self1.value = self.value ∧
      loan.writers.enveloped_publish_tx_on t ei
        (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
        port route m self.envelope { codec := self.codec, value := self.value } =
        ok (r, port', self1.envelope) := by
  unfold loan.writers.EnvelopedNativeWriter.impl.publish_tx_on
  obtain ⟨r, port', env', hpub, -⟩ :=
    enveloped_publish_tx_on_spec t ht ei he
      (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w)
      (fun b s => native_tail_total w b s (hw.write_into b.codec b.value))
      port route m self.envelope { codec := self.codec, value := self.value }
  exact ⟨r, { self with envelope := env' }, port', by simp [hpub], rfl, rfl, hpub⟩

/-! ## `EnvelopedTransform` -/

theorem enveloped_transform_re_seal_spec {V E : Type} (vi : wire.WireEnvelopeVerify V)
    (ei : wire.WireEnvelope E) (verifier : V) (env : E) :
    ∃ et back,
      loan.transform.EnvelopedTransform.impl.re_seal vi ei verifier env = ok (et, back) ∧
      et.verifier = some verifier ∧ et.envelope = some env ∧
      et.covered_spans.val = [] ∧ et.sanitize = false ∧ et.last_verified = none ∧
      ∀ v' e' cs san lv, back ⟨some v', some e', cs, san, lv⟩ = (v', e') := by
  unfold loan.transform.EnvelopedTransform.impl.re_seal
  simp only [lift, bind_ok]
  refine ⟨_, _, rfl, rfl, rfl, ?_, rfl, rfl, fun _ _ _ _ _ => rfl⟩
  simp [Array.to_slice, Std.Array.empty]

theorem enveloped_transform_re_seal_sanitized_spec {V E : Type} (vi : wire.WireEnvelopeVerify V)
    (ei : wire.WireEnvelope E) (verifier : V) (env : E) (spans : Slice (Usize × Usize)) :
    ∃ et back,
      loan.transform.EnvelopedTransform.impl.re_seal_sanitized vi ei verifier env spans = ok (et, back) ∧
      et.verifier = some verifier ∧ et.envelope = some env ∧
      et.covered_spans = spans ∧ et.sanitize = true ∧ et.last_verified = none ∧
      ∀ v' e' cs san lv, back ⟨some v', some e', cs, san, lv⟩ = (v', e') :=
  ⟨_, _, rfl, rfl, rfl, rfl, rfl, rfl, fun _ _ _ _ _ => rfl⟩

theorem enveloped_transform_strip_spec {V : Type} (vi : wire.WireEnvelopeVerify V) (verifier : V) :
    ∃ et back,
      loan.transform.EnvelopedTransformAVNoEnvelope.impl.strip vi verifier = ok (et, back) ∧
      et.verifier = some verifier ∧ et.envelope = none ∧
      et.covered_spans.val = [] ∧ et.sanitize = false ∧ et.last_verified = none ∧
      ∀ v' cs san lv, back ⟨some v', none, cs, san, lv⟩ = v' := by
  unfold loan.transform.EnvelopedTransformAVNoEnvelope.impl.strip
  simp only [lift, bind_ok]
  refine ⟨_, _, rfl, rfl, rfl, ?_, rfl, rfl, fun _ _ _ _ => rfl⟩
  simp [Array.to_slice, Std.Array.empty]

theorem enveloped_transform_protect_spec {E : Type} (ei : wire.WireEnvelope E) (env : E) :
    ∃ et back,
      loan.transform.EnvelopedTransformANoEnvelopeE.impl.protect ei env = ok (et, back) ∧
      et.verifier = none ∧ et.envelope = some env ∧
      et.covered_spans.val = [] ∧ et.sanitize = false ∧ et.last_verified = none ∧
      ∀ e' cs san lv, back ⟨none, some e', cs, san, lv⟩ = e' := by
  unfold loan.transform.EnvelopedTransformANoEnvelopeE.impl.protect
  simp only [lift, bind_ok]
  refine ⟨_, _, rfl, rfl, rfl, ?_, rfl, rfl, fun _ _ _ _ => rfl⟩
  simp [Array.to_slice, Std.Array.empty]

theorem enveloped_transform_last_verified_spec {V E : Type} (self : loan.transform.EnvelopedTransform V E) :
    loan.transform.EnvelopedTransform.impl.last_verified self = ok self.last_verified := rfl

theorem enveloped_transform_header_only_status_spec {V E : Type}
    (self : loan.transform.EnvelopedTransform V E) :
    loan.transform.EnvelopedTransform.impl.header_only_status self =
      ok (match self.last_verified with | some (.HeaderOnly c) => some c | _ => none) := by
  unfold loan.transform.EnvelopedTransform.impl.header_only_status
  exact header_only_from_span_spec self.last_verified

/-- Pure postcondition for writing a verified inner slice into an output slot under `envelope`. -/
def EmitTransformed {E : Type} (ei : wire.WireEnvelope E)
    (envOpt : Option E) (spans : Slice (Usize × Usize)) (sanitize : Bool)
    (slice output : Slice U8)
    (r : core.result.Result U32 status.UStatusCode) (envOpt' : Option E) (out' : Slice U8) : Prop :=
  match envOpt with
  | none =>
    envOpt' = none ∧
    ∃ rp c1 copied, loan.SlotCursor.impl.put_slice ⟨0#usize, false⟩ output slice = ok (rp, c1, copied) ∧
      match rp with
      | .Err code => r = .Err code ∧ out' = cleared copied
      | .Ok _ => loan.cursor.finish_slot copied c1 = ok (r, out')
  | some env =>
    ∃ env', envOpt' = some env' ∧
      loan.transform.seal_enveloped_payload ei env output slice spans sanitize = ok (r, env', out')

theorem enveloped_transform_apply_slot_spec {V E : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (self : loan.transform.EnvelopedTransform V E) (input : Option (Slice U8)) (output : Slice U8) :
    ∃ r self1 back out',
      loan.transform.EnvelopedTransform.impl.apply_slot vi ei self input output = ok (r, self1, back, out') ∧
      self1.covered_spans = self.covered_spans ∧ self1.sanitize = self.sanitize ∧
      match self.verifier with
      | none =>
        self1.verifier = none ∧ self1.last_verified = none ∧
        match input with
        | none => r = .Err (codeOf .InvalidArgument) ∧ self1.envelope = self.envelope ∧ out' = cleared output
        | some slice =>
          EmitTransformed ei self.envelope self.covered_spans self.sanitize slice output
            r self1.envelope out'
      | some verifier =>
        ∃ vr v' span',
          loan.readers.verify_frame_span vi verifier input none = ok (vr, v', span') ∧
          self1.verifier = some v' ∧ self1.last_verified = span' ∧
          match vr with
          | .Err code => r = .Err code ∧ self1.envelope = self.envelope ∧ out' = cleared output
          | .Ok none => self1.envelope = self.envelope ∧ out' = cleared output ∧
              ∃ st, span' = some (.HeaderOnly st) ∧ r = .Err (refusalStatus st)
          | .Ok (some slice) =>
            EmitTransformed ei self.envelope self.covered_spans self.sanitize slice output
              r self1.envelope out' := by
  rcases self with ⟨v_opt, e_opt, cs, san, lv⟩
  unfold loan.transform.EnvelopedTransform.impl.apply_slot EmitTransformed
  cases v_opt with
  | none =>
    cases input with
    | none =>
      simp only [from_code_eq, refuse_slot_spec, bind_ok, uncurry_apply_pair]
      exact ⟨.Err (codeOf .InvalidArgument), ⟨none, e_opt, cs, san, none⟩, _, cleared output,
        rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
    | some slice =>
      cases e_opt with
      | none =>
        obtain ⟨rp, c1, out1, hp, -⟩ := slot_cursor_put_slice_spec ⟨0#usize, false⟩ output slice
        simp only [slot_cursor_new_spec, bind_ok, hp, refuse_slot_spec, uncurry_apply_pair]
        cases rp with
        | Err code =>
          exact ⟨.Err code, ⟨none, none, cs, san, none⟩, _, cleared out1, rfl, rfl, rfl,
            rfl, rfl, rfl, .Err code, c1, out1, rfl, rfl, rfl⟩
        | Ok _ =>
          obtain ⟨rf, out2, hf, -⟩ := finish_slot_spec out1 c1
          simp only [hf, bind_ok, uncurry_apply_pair]
          exact ⟨rf, ⟨none, none, cs, san, none⟩, _, out2, rfl, rfl, rfl,
            rfl, rfl, rfl, .Ok (), c1, out1, rfl, hf⟩
      | some env =>
        obtain ⟨r, env', out', hseal, -⟩ :=
          seal_enveloped_payload_spec ei he env output slice cs san
        simp only [hseal, bind_ok, uncurry_apply_pair]
        exact ⟨r, ⟨none, some env', cs, san, none⟩, _, out',
          rfl, rfl, rfl, rfl, rfl, env', rfl, rfl⟩
  | some verifier =>
    obtain ⟨vr, v', span', hvf, hvspec⟩ := verify_frame_span_spec vi hv verifier input none
    simp only [hvf, refuse_slot_spec, bind_ok, uncurry_apply_pair]
    cases vr with
    | Err code =>
      exact ⟨.Err code, ⟨some v', e_opt, cs, san, span'⟩, _, cleared output,
        rfl, rfl, rfl, .Err code, v', span', rfl, rfl, rfl, rfl, rfl, rfl⟩
    | Ok innerOpt =>
      cases innerOpt with
      | none =>
        have hho : ∃ st, span' = some (.HeaderOnly st) := by
          cases input with
          | none => cases hvspec.1
          | some payload =>
            obtain ⟨sr, _, hsr⟩ := hvspec
            cases sr with
            | Err _ => cases hsr.1
            | Ok sp =>
              cases sp with
              | HeaderOnly st => exact ⟨st, hsr.2⟩
              | Payload off len =>
                by_cases hfit : off.val + len.val ≤ payload.val.length
                · simp only [hfit, ↓reduceIte] at hsr
                  obtain ⟨_, hcontra, -⟩ := hsr
                  cases hcontra
                · simp only [hfit, ↓reduceIte] at hsr
                  cases hsr.1
        obtain ⟨st, hsp⟩ := hho
        subst hsp
        simp only [header_only_status_or_internal_spec, bind_ok]
        exact ⟨.Err (refusalStatus st),
          ⟨some v', e_opt, cs, san, some (.HeaderOnly st)⟩, _, cleared output,
          rfl, rfl, rfl, .Ok none, v', some (.HeaderOnly st), rfl, rfl, rfl, rfl, rfl, st, rfl, rfl⟩
      | some slice =>
        cases e_opt with
        | none =>
          obtain ⟨rp, c1, out1, hp, -⟩ := slot_cursor_put_slice_spec ⟨0#usize, false⟩ output slice
          simp only [slot_cursor_new_spec, bind_ok, hp, uncurry_apply_pair]
          cases rp with
          | Err code =>
            exact ⟨.Err code, ⟨some v', none, cs, san, span'⟩, _, cleared out1,
              rfl, rfl, rfl, .Ok (some slice), v', span', rfl, rfl, rfl, rfl, .Err code, c1, out1, hp, rfl, rfl⟩
          | Ok _ =>
            obtain ⟨rf, out2, hf, -⟩ := finish_slot_spec out1 c1
            simp only [hf, bind_ok, uncurry_apply_pair]
            exact ⟨rf, ⟨some v', none, cs, san, span'⟩, _, out2,
              rfl, rfl, rfl, .Ok (some slice), v', span', rfl, rfl, rfl, rfl, .Ok (), c1, out1, hp, hf⟩
        | some env =>
          obtain ⟨r, env', out', hseal, -⟩ :=
            seal_enveloped_payload_spec ei he env output slice cs san
          simp only [hseal, bind_ok, uncurry_apply_pair]
          exact ⟨r, ⟨some v', some env', cs, san, span'⟩,
            _, out', rfl, rfl, rfl, .Ok (some slice), v', span', rfl, rfl, rfl, env', rfl, hseal⟩

theorem enveloped_transform_apply_disjoint_on_spec {V E P : Type}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (ds : loan.transform.UZeroCopyDisjointSlots P)
    (hds : ∀ p rx tx, ∃ r back, ds.disjoint_slots_mut p rx tx = ok (r, back))
    (self : loan.transform.EnvelopedTransform V E) (port : P) (rx : lease.RxLease)
    (tx : lease.TxReservation) :
    ∃ r self1 back port',
      loan.transform.EnvelopedTransform.impl.apply_disjoint_on vi ei ds self port rx tx =
        ok (r, self1, back, port') ∧
      ∃ dr dback, ds.disjoint_slots_mut port rx tx = ok (dr, dback) ∧
        match dr with
        | .Err e => r = .Err (refusalStatus e) ∧ self1 = { self with last_verified := none } ∧ port' = dback (.Err e)
        | .Ok (output, rxBytes, rxHasPayload) =>
          ∃ b1 out',
            loan.transform.EnvelopedTransform.impl.apply_slot vi ei { self with last_verified := none }
              (if rxHasPayload then some rxBytes else none) output = ok (r, self1, b1, out') ∧
            port' = dback (.Ok (out', rxBytes, rxHasPayload)) := by
  unfold loan.transform.EnvelopedTransform.impl.apply_disjoint_on
  obtain ⟨dr, dback, hdm⟩ := hds port rx tx
  simp only [hdm, bind_ok, uncurry_apply_pair]
  cases dr with
  | Err e =>
    simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok]
    exact ⟨_, { self with last_verified := none }, _, dback (.Err e), rfl, .Err e, dback, rfl, rfl, rfl, rfl⟩
  | Ok t =>
    rcases t with ⟨output, rxBytes, rxHasPayload⟩
    obtain ⟨r, self1, b1, out', hap, -⟩ :=
      enveloped_transform_apply_slot_spec vi hv ei he { self with last_verified := none }
        (if rxHasPayload then some rxBytes else none) output
    cases rxHasPayload <;>
      simp only [Bool.false_eq_true, ↓reduceIte] at hap <;>
      simp only [Bool.false_eq_true, ↓reduceIte, hap, bind_ok, uncurry_apply_pair] <;>
      exact ⟨r, self1, _, _, rfl, _, dback, rfl, b1, out', hap, rfl⟩

theorem enveloped_transform_transform_on_spec {V E P : Type} {TC TR : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (ds : loan.transform.UZeroCopyDisjointSlots P)
    (hds : ∀ p rx tx, ∃ r back, ds.disjoint_slots_mut p rx tx = ok (r, back))
    (self : loan.transform.EnvelopedTransform V E) (port : P) (rx : lease.RxLease)
    (tx : lease.TxReservation) (txHasPayload : Bool) :
    ∃ r self1 back port',
      loan.transform.EnvelopedTransform.impl.transform_on vi ei z ds self port rx tx txHasPayload =
        ok (r, self1, back, port') ∧
      ∃ ans b1 port1,
        loan.transform.EnvelopedTransform.impl.apply_disjoint_on vi ei ds self port rx tx =
          ok (ans, self1, b1, port1) ∧
        loan.transform.settle_transform_loans z port1 rx tx txHasPayload ans = ok (r, port') := by
  unfold loan.transform.EnvelopedTransform.impl.transform_on
  obtain ⟨ans, self1, b1, port1, had, -⟩ :=
    enveloped_transform_apply_disjoint_on_spec vi hv ei he ds hds self port rx tx
  obtain ⟨r, port2, hset, -⟩ := settle_transform_loans_spec z hz port1 rx tx txHasPayload ans
  simp only [had, hset, bind_ok, uncurry_apply_pair]
  exact ⟨r, self1, _, port2, rfl, ans, b1, port1, rfl, hset⟩

theorem enveloped_transform_receive_and_transform_on_spec {V E P : Type} {TC TR : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (z : transport.UZeroCopyTransportCore P TC TR) (hz : ZcTotal z)
    (ds : loan.transform.UZeroCopyDisjointSlots P)
    (hds : ∀ p rx tx, ∃ r back, ds.disjoint_slots_mut p rx tx = ok (r, back))
    (self : loan.transform.EnvelopedTransform V E) (port : P)
    (rxRoute : frame.RouteHandle) (mark : frame.DrainMark)
    (txRoute : frame.RouteHandle) (txMeta : frame.FrameMeta TC TR) :
    ∃ r self1 back port',
      loan.transform.EnvelopedTransform.impl.receive_and_transform_on vi ei z ds self port
        rxRoute mark txRoute txMeta = ok (r, self1, back, port') ∧
      ∃ pr port1, z.try_receive_loan port rxRoute mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Err ⟨some (refusalStatus e), none, none⟩ ∧ self1 = { self with last_verified := none } ∧ port' = port1
        | .Ok .Empty => r = .Ok .Empty ∧ self1 = { self with last_verified := none } ∧ port' = port1
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ self1 = { self with last_verified := none } ∧ port' = port1
        | .Ok (.Frame rx) =>
          ∃ rr port2, z.reserve_loan port1 txRoute txMeta = ok (rr, port2) ∧
            match rr with
            | .Err e =>
              ∃ ret, z.return_loan port2 rx = ok (ret, port') ∧ self1 = { self with last_verified := none } ∧
                r = .Err ⟨some (refusalStatus e), none,
                  match ret with | .Ok _ => none | .Err d => some d⟩
            | .Ok tx =>
              ∃ tr b1,
                loan.transform.EnvelopedTransform.impl.transform_on vi ei z ds { self with last_verified := none } port2 rx tx
                  txMeta.payload_len.isSome = ok (tr, self1, b1, port') ∧
                r = match tr with | .Ok w => .Ok (.Transformed w) | .Err f => .Err f := by
  unfold loan.transform.EnvelopedTransform.impl.receive_and_transform_on
  obtain ⟨rpr, port1, hpr, pr, port0, hpoll, hspec⟩ :=
    poll_and_reserve_transform_spec z hz port rxRoute mark txRoute txMeta
  simp only [hpr, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    obtain ⟨rfl, rfl⟩ := hspec
    exact ⟨_, { self with last_verified := none }, _, port1, rfl, .Err e, port1, hpoll, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty =>
      obtain ⟨rfl, rfl⟩ := hspec
      exact ⟨.Ok .Empty, { self with last_verified := none }, _, port1, rfl, .Ok .Empty, port1, hpoll, rfl, rfl, rfl⟩
    | WorkLimit =>
      obtain ⟨rfl, rfl⟩ := hspec
      exact ⟨.Ok .WorkLimit, { self with last_verified := none }, _, port1, rfl, .Ok .WorkLimit, port1, hpoll, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨rr, port2, hres, hrr⟩ := hspec
      cases rr with
      | Err e =>
        obtain ⟨ret, hret, rfl⟩ := hrr
        exact ⟨_, { self with last_verified := none }, _, port1, rfl, .Ok (.Frame rx), port0, hpoll, .Err e, port2, hres, ret, hret, rfl, rfl⟩
      | Ok tx =>
        obtain ⟨rfl, hpeq⟩ := hrr
        subst hpeq
        obtain ⟨tr, self1, b1, port3, hto, -⟩ :=
          enveloped_transform_transform_on_spec vi hv ei he z hz ds hds { self with last_verified := none } port1 rx tx
            txMeta.payload_len.isSome
        simp only [frame_payload_len_spec, core.option.Option.is_some, hto, bind_ok, uncurry_apply_pair]
        cases tr with
        | Ok w =>
          exact ⟨.Ok (.Transformed w), self1, _, port3, rfl,
            .Ok (.Frame rx), port0, hpoll, .Ok tx, port1, hres, .Ok w, b1, hto, rfl⟩
        | Err f =>
          exact ⟨.Err f, self1, _, port3, rfl,
            .Ok (.Frame rx), port0, hpoll, .Ok tx, port1, hres, .Err f, b1, hto, rfl⟩

theorem enveloped_transform_bridge_into_slot_spec {V E P1 P2 : Type} {RN RM TN TM : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (z1 : transport.UZeroCopyTransportCore P1 RN RM) (hz1 : ZcTotal z1)
    (z2 : transport.UZeroCopyTransportCore P2 TN TM) (hz2 : ZcTotal z2)
    (self : loan.transform.EnvelopedTransform V E) (rxPort : P1) (rx : lease.RxLease)
    (txPort : P2) (tx : lease.TxReservation) :
    ∃ r self1 back txPort',
      loan.transform.EnvelopedTransform.impl.bridge_into_slot vi ei z1 z2 self rxPort rx txPort tx =
        ok (r, self1, back, txPort') ∧
      ∃ dm dv, z1.lease_meta rxPort rx = ok dm ∧ z1.view rxPort rx = ok dv ∧
        match dm with
        | .Err e => r = .Err (refusalStatus e) ∧ self1 = { self with last_verified := none } ∧ txPort' = txPort
        | .Ok m =>
          match dv with
          | .Err e => r = .Err (refusalStatus e) ∧ self1 = { self with last_verified := none } ∧ txPort' = txPort
          | .Ok bytes =>
            (¬ Describes m bytes → r = .Err (codeOf .Internal) ∧ self1 = { self with last_verified := none } ∧ txPort' = txPort) ∧
            (Describes m bytes →
              ∃ sr sback, z2.slot_mut txPort tx = ok (sr, sback) ∧
                match sr with
                | .Err e => r = .Err (refusalStatus e) ∧ self1 = { self with last_verified := none } ∧ txPort' = sback (.Err e)
                | .Ok slot =>
                  ∃ b1 slot1,
                    loan.transform.EnvelopedTransform.impl.apply_slot vi ei
                      { self with last_verified := none } bytes slot = ok (r, self1, b1, slot1) ∧
                    txPort' = sback (.Ok slot1)) := by
  unfold loan.transform.EnvelopedTransform.impl.bridge_into_slot
  obtain ⟨dm, hdm⟩ := hz1.lease_meta rxPort rx
  obtain ⟨dv, hdv⟩ := hz1.view rxPort rx
  simp only [hdm, bind_ok]
  cases dm with
  | Err e =>
    simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok]
    exact ⟨_, { self with last_verified := none }, _, txPort, rfl, .Err e, dv, rfl, hdv, rfl, rfl, rfl⟩
  | Ok m =>
    simp only [hdv, bind_ok]
    cases dv with
    | Err e =>
      simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok]
      exact ⟨_, { self with last_verified := none }, _, txPort, rfl, .Ok m, .Err e, rfl, rfl, rfl, rfl, rfl⟩
    | Ok bytes =>
      obtain ⟨b, hb, hiff⟩ := describes_spec m bytes
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ Describes m bytes := by intro hdesc; have := hiff.mpr hdesc; cases this
        simp only [from_code_eq, bind_ok]
        exact ⟨.Err (codeOf .Internal), { self with last_verified := none }, _, txPort, rfl,
          .Ok m, .Ok bytes, rfl, rfl, fun _ => ⟨rfl, rfl, rfl⟩, fun hdesc => absurd hdesc hnd⟩
      | true =>
        have hdesc : Describes m bytes := hiff.mp rfl
        obtain ⟨⟨sr, sback⟩, hsl⟩ := hz2.slot_mut txPort tx
        simp only [hsl, bind_ok, uncurry_apply_pair]
        cases sr with
        | Err e =>
          simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok]
          exact ⟨_, { self with last_verified := none }, _, sback (.Err e), rfl,
            .Ok m, .Ok bytes, rfl, rfl, fun hnd => absurd hdesc hnd,
            fun _ => ⟨.Err e, sback, rfl, rfl, rfl, rfl⟩⟩
        | Ok slot =>
          obtain ⟨r, self1, b1, slot1, hap, -⟩ :=
            enveloped_transform_apply_slot_spec vi hv ei he { self with last_verified := none } bytes slot
          simp only [hap, bind_ok, uncurry_apply_pair]
          exact ⟨r, self1, _, sback (.Ok slot1), rfl,
            .Ok m, .Ok bytes, rfl, rfl, fun hnd => absurd hdesc hnd,
            fun _ => ⟨.Ok slot, sback, rfl, b1, slot1, hap, rfl⟩⟩

theorem enveloped_transform_bridge_on_spec {V E P1 P2 : Type} {RN RM TN TM : Usize}
    (vi : wire.WireEnvelopeVerify V) (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (ei : wire.WireEnvelope E) (he : EnvTotal ei)
    (z1 : transport.UZeroCopyTransportCore P1 RN RM) (hz1 : ZcTotal z1)
    (z2 : transport.UZeroCopyTransportCore P2 TN TM) (hz2 : ZcTotal z2)
    (self : loan.transform.EnvelopedTransform V E) (rxPort : P1) (rx : lease.RxLease)
    (txPort : P2) (tx : lease.TxReservation) (txHasPayload : Bool) :
    ∃ r self1 back rxPort' txPort',
      loan.transform.EnvelopedTransform.impl.bridge_on vi ei z1 z2 self rxPort rx txPort tx txHasPayload =
        ok (r, self1, back, rxPort', txPort') ∧
      ∃ ans b1 txPort1,
        loan.transform.EnvelopedTransform.impl.bridge_into_slot vi ei z1 z2 self rxPort rx txPort tx =
          ok (ans, self1, b1, txPort1) ∧
        loan.transform.settle_bridge_loans z1 z2 rxPort rx txPort1 tx txHasPayload ans =
          ok (r, rxPort', txPort') := by
  unfold loan.transform.EnvelopedTransform.impl.bridge_on
  obtain ⟨ans, self1, b1, txPort1, hbi, -⟩ :=
    enveloped_transform_bridge_into_slot_spec vi hv ei he z1 hz1 z2 hz2 self rxPort rx txPort tx
  obtain ⟨r, rxPort', txPort', hsb, -⟩ :=
    settle_bridge_loans_spec z1 hz1 z2 hz2 rxPort rx txPort1 tx txHasPayload ans
  simp only [hbi, hsb, bind_ok, uncurry_apply_pair]
  exact ⟨r, self1, _, rxPort', txPort', rfl, ans, b1, txPort1, rfl, hsb⟩

end UpCoreTransport
