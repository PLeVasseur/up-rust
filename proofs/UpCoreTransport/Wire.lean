-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.SplitTxRx
import UpCorePlatform.Arch

/-!
# Wire inversion, checked framing envelopes, `SlotCursor` spans, `WireWriter`, and disjoint bridging

Exact behavioral specifications for:
* `PowerOfTwoAlign::ONE`, `WireEnvelope::payload_align` default, `wire_outer_extent`,
  `NoEnvelope` (`WireEnvelope` + `WireEnvelopeVerify`), `decode_into_checked`,
  `decode_view_checked`, `check_wire_format`, `inspect_view_checked`, `check_view_layout`,
  and `open_native_view`.
* Invariant-preserving `FrameMeta::decode_attributes_into` (preserving `FrameWf` and
  clearing partial writes on refusal).
* Zero-offset `SlotCursor` spans (`ReservedSpan`, `WrittenSpan`, `reserve_span`, `align_to`,
  `put_slice_span`, `encode_tail`, `write_native_tail`, `split_reserved_and_body`,
  `backfill`), `seal_cursor_envelope`, and `WireWriter`.
* `ReceiveFailure::new`, `header_only_from_span`, `verify_frame_span`,
  `settle_transform_output`, `settle_bridge_loans`, `bridge_into`, `bridge_with`,
  `receive_and_transform_with`, and `Loopback`'s `UZeroCopyDisjointSlots` implementation.
-/

open Aeneas Aeneas.Std Result
open UpCoreStatusHex UpCoreAttributes UpCorePlatform

namespace UpCoreTransport

/-! ## Platform alignment constant and wire framing helpers -/

theorem power_of_two_align_one_spec :
    platform.PowerOfTwoAlign.impl.ONE = 1#u32 ∧ PowerOfTwoWf platform.PowerOfTwoAlign.impl.ONE :=
  ⟨by unfold platform.PowerOfTwoAlign.impl.ONE; rfl,
   ⟨0, by decide, by simp [platform.PowerOfTwoAlign.impl.ONE]⟩⟩

theorem max_envelope_align_val : wire.MAX_ENVELOPE_ALIGN.val = 4096 := by
  simp [wire.MAX_ENVELOPE_ALIGN]

theorem wire_envelope_payload_align_default_spec {E : Type} (e : E) :
    wire.WireEnvelope.payload_align.default e = ok platform.PowerOfTwoAlign.impl.ONE := rfl

theorem no_envelope_header_len_spec (e : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.header_len e = ok 0#usize ∧
    (wire.NoEnvelope.Insts.Up_coreWireWireEnvelope).header_len e = ok 0#usize := ⟨rfl, rfl⟩

theorem no_envelope_payload_align_spec (e : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.payload_align e =
      ok platform.PowerOfTwoAlign.impl.ONE ∧
    (wire.NoEnvelope.Insts.Up_coreWireWireEnvelope).payload_align e =
      ok platform.PowerOfTwoAlign.impl.ONE := ⟨rfl, rfl⟩

theorem no_envelope_seal_in_place_spec (e : wire.NoEnvelope)
    (hdr body : Slice U8) (outerLen : Usize) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.seal_in_place e hdr body outerLen =
      ok (if hdr.val.isEmpty ∧ body.val.length = outerLen.val then .Ok ()
          else .Err (codeOf .InvalidArgument), e, hdr) := by
  unfold wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.seal_in_place
  simp only [core.slice.Slice.is_empty, Slice.length, List.isEmpty_iff_length_eq_zero]
  by_cases h1 : hdr.val.length = 0
  · have hlen : (Slice.len body = outerLen) ↔ body.val.length = outerLen.val := by
      constructor
      · intro heq; simpa [Slice.len_val] using congrArg UScalar.val heq
      · intro heq; apply UScalar.eq_of_val_eq; simpa [Slice.len_val] using heq
    by_cases h2 : body.val.length = outerLen.val
    · have hb : Slice.len body = outerLen := hlen.mpr h2
      simp [h1, h2, hb]
    · have hb : Slice.len body ≠ outerLen := fun heq => h2 (hlen.mp heq)
      simp [h1, h2, hb, from_code_eq]
  · simp [h1, from_code_eq]

theorem no_envelope_verify_span_spec (e : wire.NoEnvelope) (bytes : Slice U8) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify.verify_span e bytes =
      ok (.Ok (.Payload 0#usize (Slice.len bytes)), e) ∧
    (wire.NoEnvelope.Insts.Up_coreWireWireEnvelopeVerify).verify_span e bytes =
      ok (.Ok (.Payload 0#usize (Slice.len bytes)), e) := ⟨rfl, rfl⟩

theorem wire_outer_extent_spec {E : Type} (inst : wire.WireEnvelope E) (env : E) (innerLen : Usize)
    (a : platform.PowerOfTwoAlign) (ha : inst.payload_align env = ok a) (hwf : PowerOfTwoWf a)
    (hlen : Usize) (hh : inst.header_len env = ok hlen) :
    ∃ r, wire.wire_outer_extent inst env innerLen = ok r ∧
      if 4096 < (a : U32).val then r = .Err (codeOf .InvalidArgument)
      else
        match UpCorePlatform.rounded hlen.val (a : U32).val Usize.max with
        | none => r = .Err (codeOf .OutOfRange)
        | some off =>
          if off + innerLen.val ≤ Usize.max ∧ off + innerLen.val < 2 ^ 32 then
            ∃ total : Usize, r = .Ok total ∧ total.val = off + innerLen.val
          else r = .Err (codeOf .OutOfRange) := by
  unfold wire.wire_outer_extent
  rw [ha, bind_ok, alignment_bytes_spec, bind_ok]
  by_cases hgt : (a : U32) > wire.MAX_ENVELOPE_ALIGN
  · have hgt' : 4096 < (a : U32).val := by have := max_envelope_align_val; scalar_tac
    exact ⟨.Err (codeOf .InvalidArgument), by simp [hgt, from_code_eq], by simp [hgt']⟩
  · have hle : ¬ 4096 < (a : U32).val := by have := max_envelope_align_val; scalar_tac
    simp only [hgt, ↓reduceIte, hh, bind_ok]
    obtain ⟨ro, hro, hspec⟩ := round_up_usize_spec a hwf hlen
    rw [hro, bind_ok]
    cases ro with
    | none =>
      have hnone : UpCorePlatform.rounded hlen.val (a : U32).val Usize.max = none := by
        simpa using hspec.symm
      exact ⟨.Err (codeOf .OutOfRange), by simp [from_code_eq], by simp [hle, hnone]⟩
    | some off =>
      have hsome : UpCorePlatform.rounded hlen.val (a : U32).val Usize.max = some off.val := by
        simpa using hspec.symm
      have hadd := Usize.checked_add_bv_spec off innerLen
      cases hc : Usize.checked_add off innerLen with
      | none =>
        rw [hc] at hadd
        have hov : ¬ off.val + innerLen.val ≤ Usize.max := by
          change Usize.max < off.val + innerLen.val at hadd; omega
        exact ⟨.Err (codeOf .OutOfRange), by simp [lift, hc, from_code_eq], by simp [hle, hsome, hov]⟩
      | some total =>
        rw [hc] at hadd
        obtain ⟨hbound, htot, _⟩ := hadd
        simp only [lift, hc, bind_ok, (usize_to_u32_spec total).1]
        by_cases hu32 : total.val < 2 ^ 32
        · have hu32' : off.val + innerLen.val < 2 ^ 32 := by omega
          have hu32c : total.val < 4294967296 := hu32
          exact ⟨.Ok total, by simp [hu32c], by
            simp only [hle, ↓reduceIte, hsome, hbound, hu32', and_self]
            exact ⟨total, rfl, htot⟩⟩
        · have hu32c : ¬ total.val < 4294967296 := hu32
          have hno : ¬ (off.val + innerLen.val ≤ Usize.max ∧ off.val + innerLen.val < 2 ^ 32) := by omega
          exact ⟨.Err (codeOf .OutOfRange), by simp [hu32c, from_code_eq],
            by simp only [hle, ↓reduceIte, hsome, hno]⟩

private theorem wire_format_ne_spec (a b : frame.WireFormatId) :
    core.cmp.PartialEq.ne.trait_default
      frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId a b = ok (decide (a ≠ b)) := by
  change (do let eq ← frame.WireFormatId.Insts.CoreCmpPartialEqWireFormatId.eq a b; ok (decide (¬ eq = true))) = _
  rw [wire_format_eq_spec]
  by_cases h : a = b <;> simp [h]

theorem decode_into_checked_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (codec : W) (fmt : frame.WireFormatId) (bytes : Slice U8) (out : M)
    (cfmt : frame.WireFormatId) (hfmt : w.wire_format codec = ok cfmt)
    (hd : ∃ r out1, w.decode_into codec bytes out = ok (r, out1)) :
    ∃ r out', wire.decode_into_checked w codec fmt bytes out = ok (r, out') ∧
      (fmt ≠ cfmt → r = .Err (codeOf .InvalidArgument) ∧ out' = out) ∧
      (fmt = cfmt → ∃ dr, w.decode_into codec bytes out = ok (dr, out') ∧
        r = match dr with | .Ok _ => .Ok () | .Err e => .Err (refusalStatus e)) := by
  unfold wire.decode_into_checked
  rw [hfmt, bind_ok, wire_format_ne_spec, bind_ok]
  by_cases h : fmt = cfmt
  · subst h
    obtain ⟨dr, out1, hdec⟩ := hd
    cases dr with
    | Ok _ =>
      exact ⟨.Ok (), out1, by simp [hdec], fun hn => absurd rfl hn, fun _ => ⟨.Ok (), hdec, rfl⟩⟩
    | Err e =>
      exact ⟨.Err (refusalStatus e), out1,
        by simp [hdec, not_exposed_spec, commit_status_spec, notExposed],
        fun hn => absurd rfl hn, fun _ => ⟨.Err e, hdec, rfl⟩⟩
  · exact ⟨.Err (codeOf .InvalidArgument), out, by simp [h, from_code_eq],
      fun _ => ⟨rfl, rfl⟩, fun heq => absurd heq h⟩

theorem decode_view_checked_spec {W V : Type} (w : wire.USerializedWireView W V)
    (copy : core.marker.Copy V) (codec : W) (fmt : frame.WireFormatId) (bytes : Slice U8)
    (cfmt : frame.WireFormatId) (hfmt : w.wire_format codec = ok cfmt)
    (hd : ∃ r, w.decode_view codec bytes = ok r) :
    ∃ r, wire.decode_view_checked w copy codec fmt bytes = ok r ∧
      (fmt ≠ cfmt → r = .Err (codeOf .InvalidArgument)) ∧
      (fmt = cfmt → ∃ dr, w.decode_view codec bytes = ok dr ∧
        r = match dr with | .Ok v => .Ok v | .Err e => .Err (refusalStatus e)) := by
  unfold wire.decode_view_checked
  rw [hfmt, bind_ok, wire_format_ne_spec, bind_ok]
  by_cases h : fmt = cfmt
  · subst h
    obtain ⟨dr, hdec⟩ := hd
    cases dr with
    | Ok v =>
      exact ⟨.Ok v, by simp [hdec], fun hn => absurd rfl hn, fun _ => ⟨.Ok v, hdec, rfl⟩⟩
    | Err e =>
      exact ⟨.Err (refusalStatus e),
        by simp [hdec, not_exposed_spec, commit_status_spec, notExposed],
        fun hn => absurd rfl hn, fun _ => ⟨.Err e, hdec, rfl⟩⟩
  · exact ⟨.Err (codeOf .InvalidArgument), by simp [h, from_code_eq],
      fun _ => rfl, fun heq => absurd heq h⟩

theorem check_wire_format_spec {W V : Type} (w : wire.USerializedWireView W V)
    (codec : W) (fmt cfmt : frame.WireFormatId) (hfmt : w.wire_format codec = ok cfmt) :
    wire.check_wire_format w codec fmt =
      ok (if fmt = cfmt then .Ok () else .Err (codeOf .InvalidArgument)) := by
  unfold wire.check_wire_format
  rw [hfmt, bind_ok, wire_format_ne_spec, bind_ok]
  by_cases h : fmt = cfmt <;> simp [h, from_code_eq]

theorem inspect_view_checked_spec {W V : Type} (w : wire.UNativeWireView W V)
    (copy : core.marker.Copy V) (codec : W) (layout : U32) (bytes : Slice U8)
    (id : U32) (hid : w.layout_id codec = ok id)
    (hi : ∃ r, w.inspect_view codec bytes = ok r) :
    ∃ r, wire.inspect_view_checked w copy codec layout bytes = ok r ∧
      (layout ≠ id → r = .Err (codeOf .InvalidArgument)) ∧
      (layout = id → ∃ x, w.inspect_view codec bytes = ok x ∧
        r = match x with | .Ok v => .Ok v | .Err e => .Err (refusalStatus e)) := by
  obtain ⟨x, hx⟩ := hi
  unfold wire.inspect_view_checked
  rw [hid, bind_ok]
  by_cases h : layout = id
  · subst h
    cases x with
    | Ok v => exact ⟨_, by simp [hx], fun hn => absurd rfl hn, fun _ => ⟨_, hx, rfl⟩⟩
    | Err e => exact ⟨_, by simp [hx, not_exposed_spec, commit_status_spec, notExposed],
        fun hn => absurd rfl hn, fun _ => ⟨_, hx, rfl⟩⟩
  · exact ⟨_, by simp [h, from_code_eq], fun _ => rfl, fun heq => absurd heq h⟩

theorem check_view_layout_spec {W V : Type} (w : wire.UNativeWireView W V)
    (codec : W) (layout id : U32) (hid : w.layout_id codec = ok id) :
    wire.check_view_layout w codec layout =
      ok (if layout = id then .Ok () else .Err (codeOf .InvalidArgument)) := by
  unfold wire.check_view_layout
  rw [hid, bind_ok]
  by_cases h : layout = id <;> simp [h, from_code_eq]

theorem open_native_view_spec {V W A : Type}
    (vi : wire.WireEnvelopeVerify V) (wi : wire.UNativeWireView W A) (copy : core.marker.Copy A)
    (verifier : V) (codec : W) (layout id : U32) (bytes : Slice U8)
    (hv : ∃ sr v', vi.verify_span verifier bytes = ok (sr, v'))
    (hid : wi.layout_id codec = ok id)
    (hi : ∀ s, ∃ r, wi.inspect_view codec s = ok r) :
    ∃ r v', wire.open_native_view vi wi copy verifier codec layout bytes = ok (r, v') ∧
      ∃ sr, vi.verify_span verifier bytes = ok (sr, v') ∧
        match sr with
        | .Err e => r = .Err (refusalStatus e)
        | .Ok (.HeaderOnly c) => r = .Ok (.HeaderOnly c)
        | .Ok (.Payload off len) =>
          if off.val + len.val ≤ bytes.val.length then
            ∃ inner ir, inner.val = bytes.val.slice off.val (off.val + len.val) ∧
              wire.inspect_view_checked wi copy codec layout inner = ok ir ∧
              r = match ir with | .Ok v => .Ok (.Value v) | .Err c => .Err c
          else r = .Err (codeOf .Internal) := by
  unfold wire.open_native_view
  obtain ⟨sr, v', hv'⟩ := hv
  simp only [hv', bind_ok, uncurry_apply_pair]
  cases sr with
  | Err e =>
    exact ⟨.Err (refusalStatus e), v',
      by simp [not_exposed_spec, commit_status_spec, notExposed], .Err e, rfl, rfl⟩
  | Ok vs =>
    cases vs with
    | HeaderOnly c =>
      exact ⟨.Ok (.HeaderOnly c), v', rfl, .Ok (.HeaderOnly c), rfl, rfl⟩
    | Payload off len =>
      have hadd := Usize.checked_add_bv_spec off len
      cases hc : Usize.checked_add off len with
      | none =>
        rw [hc] at hadd
        change Usize.max < off.val + len.val at hadd
        have hmax : bytes.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max bytes
        have hno : ¬ off.val + len.val ≤ bytes.val.length := by omega
        exact ⟨.Err (codeOf .Internal), v', by simp [lift, hc, from_code_eq],
          .Ok (.Payload off len), rfl, by simp [hno]⟩
      | some stop =>
        rw [hc] at hadd
        obtain ⟨_, hstop, _⟩ := hadd
        simp only [lift, hc, bind_ok, core.slice.Slice.get,
          core.slice.index.SliceIndexRangeUsizeSlice.get]
        by_cases hfit : off.val + len.val ≤ bytes.val.length
        · have hcond : off.val ≤ stop.val ∧ stop.val ≤ bytes.val.length := by omega
          let inner : Slice U8 := .from (bytes.val.slice off stop) (by scalar_tac)
          obtain ⟨ir, hir, -⟩ := inspect_view_checked_spec wi copy codec layout inner id hid (hi inner)
          cases ir with
          | Ok val =>
            refine ⟨.Ok (.Value val), v', by simp [hcond, Slice.length, inner, hir],
              .Ok (.Payload off len), rfl, ?_⟩
            simp only [hfit, ↓reduceIte]
            exact ⟨inner, .Ok val, by simp [inner, hstop], hir, rfl⟩
          | Err c =>
            refine ⟨.Err c, v', by simp [hcond, Slice.length, inner, hir],
              .Ok (.Payload off len), rfl, ?_⟩
            simp only [hfit, ↓reduceIte]
            exact ⟨inner, .Err c, by simp [inner, hstop], hir, rfl⟩
        · have hcond : ¬ (off.val ≤ stop.val ∧ stop.val ≤ bytes.val.length) := by omega
          exact ⟨.Err (codeOf .Internal), v', by simp [hcond, Slice.length, from_code_eq],
            .Ok (.Payload off len), rfl, by simp [hfit]⟩

/-! ## Invariant-preserving `FrameMeta::decode_attributes_into` -/

private theorem decode_attributes_into_over_limit {W : Type} {N M : Usize}
    (w : wire.USerializedWireCore W (attributes.owned.UAttributes N M))
    (m : frame.FrameMeta N M) (codec : W) (bytes : Slice U8) (plen : Option Usize) :
    frame.FrameMeta.impl.decode_attributes_into w m codec bytes plen =
      (if ∃ n ∈ plen, 4294967295 < n.val then
        ok (core.result.Result.Err (codeOf .OutOfRange), m)
      else do
        let (r, u) ← w.decode_into codec bytes m.attributes
        match r with
        | .Ok _ => do
          let o ← attributes.owned.UAttributes.impl.encoding u
          let b := core.option.Option.is_some o
          let r1 ← frame.checked_len plen b
          match r1 with
          | .Ok checked => do
            let wfi ← w.wire_format codec
            ok (core.result.Result.Ok (), { attributes := u, payload_len := checked, format := wfi })
          | .Err refusal => do
            let self1 ← frame.FrameMeta.impl.clear { m with attributes := u }
            ok (core.result.Result.Err refusal, self1)
        | .Err refusal => do
          let self1 ← frame.FrameMeta.impl.clear { m with attributes := u }
          let cr ← transport.CommitRefused.impl.not_exposed refusal
          let uc ← transport.CommitRefused.impl.status cr
          ok (core.result.Result.Err uc, self1)) := by
  unfold frame.FrameMeta.impl.decode_attributes_into
  cases plen with
  | none => simp; rfl
  | some n =>
    have hm := max_frame_len_val
    by_cases h : n > frame.MAX_FRAME_LEN
    · have h' : 4294967295 < n.val := by scalar_tac
      simp [h, h', from_code_eq]
    · have h' : ¬ 4294967295 < n.val := by scalar_tac
      simp [h, h']; rfl

theorem decode_attributes_into_spec {W : Type} {N M : Usize}
    (w : wire.USerializedWireCore W (attributes.owned.UAttributes N M))
    (m : frame.FrameMeta N M) (codec : W) (bytes : Slice U8) (plen : Option Usize)
    (hd : ∃ r u, w.decode_into codec bytes m.attributes = ok (r, u))
    (cfmt : frame.WireFormatId) (hfmt : w.wire_format codec = ok cfmt) :
    ∃ r m', frame.FrameMeta.impl.decode_attributes_into w m codec bytes plen = ok (r, m') ∧
      if ∃ n ∈ plen, 4294967295 < n.val then
        r = .Err (codeOf .OutOfRange) ∧ m' = m
      else
        ∃ dr u, w.decode_into codec bytes m.attributes = ok (dr, u) ∧
          match dr with
          | .Err e => r = .Err (refusalStatus e) ∧ m' = clearedFrame { m with attributes := u }
          | .Ok _ =>
            ∃ lr, LenOut (absView (ownedView u)).encoding plen lr ∧
              match lr with
              | .Ok l => r = .Ok () ∧ m' = ⟨u, l, cfmt⟩ ∧ FrameWf m'
              | .Err e => r = .Err e ∧ m' = clearedFrame { m with attributes := u } := by
  simp only [decode_attributes_into_over_limit]
  by_cases hbig : ∃ n ∈ plen, 4294967295 < n.val
  · exact ⟨.Err (codeOf .OutOfRange), m, by rw [ite_eq_left hbig], by rw [ite_eq_left hbig]; exact ⟨rfl, rfl⟩⟩
  · obtain ⟨dr, u, hdec⟩ := hd
    simp only [hbig, ↓reduceIte, hdec, bind_ok, uncurry_apply_pair]
    cases dr with
    | Err e =>
      exact ⟨.Err (refusalStatus e), clearedFrame { m with attributes := u },
        by simp [frame_clear_spec, not_exposed_spec, commit_status_spec, notExposed],
        ⟨.Err e, u, rfl, rfl, rfl⟩⟩
    | Ok _ =>
      obtain ⟨lr, hcl, hlo⟩ := checked_len_spec plen (u.encoding.map absU16)
      rw [Option.isSome_map] at hcl
      simp only [attributes.owned.UAttributes.impl.encoding, is_some_eq, hcl, bind_ok]
      cases lr with
      | Err e =>
        exact ⟨.Err e, clearedFrame { m with attributes := u }, by simp [frame_clear_spec],
          ⟨.Ok (), u, rfl, .Err e, hlo, rfl, rfl⟩⟩
      | Ok l =>
        refine ⟨.Ok (), ⟨u, l, cfmt⟩, by simp [hfmt],
          ⟨.Ok (), u, rfl, .Ok l, hlo, rfl, rfl, hlo.wf⟩⟩

/-! ## `SlotCursor` spans, alignment, tail encoding, backfill, and `WireWriter` -/

theorem max_cursor_align_val : loan.cursor.MAX_CURSOR_ALIGN.val = 4096 := by
  simp [loan.cursor.MAX_CURSOR_ALIGN]

theorem reserved_span_len_spec (s : loan.cursor.ReservedSpan) :
    loan.cursor.ReservedSpan.impl.len s = ok s.len := rfl

theorem reserved_span_is_empty_spec (s : loan.cursor.ReservedSpan) :
    loan.cursor.ReservedSpan.impl.is_empty s = ok (decide (s.len = 0#usize)) := rfl

theorem written_span_len_spec (s : loan.cursor.WrittenSpan) :
    loan.cursor.WrittenSpan.impl.len s = ok s.len := rfl

theorem written_span_is_empty_spec (s : loan.cursor.WrittenSpan) :
    loan.cursor.WrittenSpan.impl.is_empty s = ok (decide (s.len = 0#usize)) := rfl

theorem slot_cursor_reserve_span_spec (c : loan.SlotCursor) (slot : Slice U8) (count : Usize) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.reserve_span c slot count = ok (r, c', out) ∧
      if ¬ c.overrun ∧ c.written.val + count.val ≤ 4294967295 ∧
          c.written.val + count.val ≤ slot.val.length then
        r = .Ok ⟨c.written, count⟩ ∧ c'.written.val = c.written.val + count.val ∧
          c'.overrun = false ∧
          out.val = overwrite slot.val (List.replicate count.val 0#u8) c.written.val
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.cursor.SlotCursor.impl.reserve_span
  obtain ⟨zr, c', out, hz, hspec⟩ := slot_cursor_put_zeros_spec c slot count
  simp only [hz, bind_ok, uncurry_apply_pair]
  split_ifs at hspec with hok
  · obtain ⟨rfl, hw, ho, hout⟩ := hspec
    exact ⟨.Ok ⟨c.written, count⟩, c', out, rfl, by rw [ite_eq_left hok]; exact ⟨rfl, hw, ho, hout⟩⟩
  · obtain ⟨rfl, ho, rfl⟩ := hspec
    exact ⟨.Err (codeOf .OutOfRange), c', out, rfl, by rw [ite_eq_right hok]; exact ⟨rfl, ho, rfl⟩⟩

theorem slot_cursor_align_to_spec (c : loan.SlotCursor) (slot : Slice U8)
    (a : platform.PowerOfTwoAlign) (hwf : PowerOfTwoWf a) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.align_to c slot a = ok (r, c', out) ∧
      if c.overrun then r = .Err (codeOf .OutOfRange) ∧ c' = c ∧ out = slot
      else if 4096 < (a : U32).val then
        r = .Err (codeOf .InvalidArgument) ∧ c'.overrun = true ∧ out = slot
      else
        match UpCorePlatform.rounded c.written.val (a : U32).val Usize.max with
        | none => r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot
        | some stop =>
          if stop ≤ 4294967295 ∧ stop ≤ slot.val.length then
            ∃ w : Usize, r = .Ok w ∧ c'.written = w ∧ w.val = stop ∧ c'.overrun = false ∧
              out.val = overwrite slot.val (List.replicate (stop - c.written.val) 0#u8) c.written.val
          else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.cursor.SlotCursor.impl.align_to
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), c, slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · simp only [ho, Bool.false_eq_true, ↓reduceIte, alignment_bytes_spec, bind_ok]
    by_cases hgt : (a : U32) > loan.cursor.MAX_CURSOR_ALIGN
    · have hgt' : 4096 < (a : U32).val := by have := max_cursor_align_val; scalar_tac
      exact ⟨.Err (codeOf .InvalidArgument), { c with overrun := true }, slot,
        by simp [hgt, from_code_eq], by simp [hgt']⟩
    · have hle : ¬ 4096 < (a : U32).val := by have := max_cursor_align_val; scalar_tac
      simp only [hgt, ↓reduceIte]
      obtain ⟨ro, hro, hspec⟩ := round_up_usize_spec a hwf c.written
      rw [hro, bind_ok]
      cases ro with
      | none =>
        have hnone : UpCorePlatform.rounded c.written.val (a : U32).val Usize.max = none := by
          simpa using hspec.symm
        exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
          by simp [from_code_eq], by simp [hle, hnone]⟩
      | some stop =>
        have hsome : UpCorePlatform.rounded c.written.val (a : U32).val Usize.max = some stop.val := by
          simpa using hspec.symm
        have hpos : 0 < (a : U32).val := by
          obtain ⟨k, _, he⟩ := hwf; rw [he]; positivity
        have hge : c.written.val ≤ stop.val := (rounded_exact hpos hsome).1
        by_cases hlim : stop ≤ loan.MAX_LOAN_LEN
        · have hlim' : stop.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
          let pad := core.num.Usize.wrapping_sub stop c.written
          have hpad : pad.val = stop.val - c.written.val := subIndex stop c.written hge
          obtain ⟨zr, c', out, hz, hzspec⟩ := slot_cursor_put_zeros_spec c slot pad
          simp only [hlim, ↓reduceIte, lift, bind_ok]
          have hsum : c.written.val + pad.val = stop.val := by omega
          by_cases hfit : stop.val ≤ slot.val.length
          · have hgood : ¬ c.overrun = true ∧ c.written.val + pad.val ≤ 4294967295 ∧
                c.written.val + pad.val ≤ slot.val.length := by
              exact ⟨by simp [ho], by omega, by omega⟩
            rw [ite_eq_left hgood] at hzspec
            obtain ⟨rfl, hw, ho', hout⟩ := hzspec
            refine ⟨.Ok c'.written, c', out, by simp [pad, hz], ?_⟩
            simp only [hle, ↓reduceIte, hsome, hlim', hfit, and_self]
            exact ⟨c'.written, rfl, rfl, by omega, ho', by rwa [hpad] at hout⟩
          · have hbad : ¬ (¬ c.overrun = true ∧ c.written.val + pad.val ≤ 4294967295 ∧
                c.written.val + pad.val ≤ slot.val.length) := by omega
            rw [ite_eq_right hbad] at hzspec
            obtain ⟨rfl, ho', rfl⟩ := hzspec
            exact ⟨.Err (codeOf .OutOfRange), c', out, by simp [pad, hz], by simp [hle, hsome, hfit, ho']⟩
        · have hlim' : ¬ stop.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
          exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
            by simp [hlim, from_code_eq], by simp [hle, hsome, hlim']⟩

theorem slot_cursor_put_slice_span_spec (c : loan.SlotCursor) (slot data : Slice U8) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.put_slice_span c slot data = ok (r, c', out) ∧
      if ¬ c.overrun ∧ c.written.val + data.val.length ≤ 4294967295 ∧
          c.written.val + data.val.length ≤ slot.val.length then
        r = .Ok ⟨c.written, Slice.len data⟩ ∧ c'.written.val = c.written.val + data.val.length ∧
          c'.overrun = false ∧ out.val = overwrite slot.val data.val c.written.val
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.cursor.SlotCursor.impl.put_slice_span
  obtain ⟨pr, c', out, hp, hspec⟩ := slot_cursor_put_slice_spec c slot data
  simp only [hp, bind_ok, uncurry_apply_pair]
  split_ifs at hspec with hok
  · obtain ⟨rfl, hw, ho, hout⟩ := hspec
    exact ⟨.Ok ⟨c.written, Slice.len data⟩, c', out, rfl, by rw [ite_eq_left hok]; exact ⟨rfl, hw, ho, hout⟩⟩
  · obtain ⟨rfl, ho, rfl⟩ := hspec
    exact ⟨.Err (codeOf .OutOfRange), c', out, rfl, by rw [ite_eq_right hok]; exact ⟨rfl, ho, rfl⟩⟩

theorem slot_cursor_write_tail_with_spec {B : Type} (ep : loan.cursor.EnvelopedPayload B)
    (c : loan.SlotCursor) (slot : Slice U8) (body : B)
    (hb : ∀ s, ∃ er t1, ep.write_tail body s = ok (er, t1)) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.write_tail_with ep c slot body = ok (r, c', out) ∧
      if c.overrun then r = .Err (codeOf .OutOfRange) ∧ c' = c ∧ out = slot
      else if slot.val.length < c.written.val then
        r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot
      else
        ∃ er tail1, ep.write_tail body (slot.drop c.written) = ok (er, tail1) ∧
          match er with
          | .Err e => r = .Err e ∧ c'.overrun = true
          | .Ok used =>
            if c.written.val + used.val ≤ 4294967295 ∧ c.written.val + used.val ≤ out.val.length then
              r = .Ok ⟨c.written, used⟩ ∧ c'.written.val = c.written.val + used.val ∧
                c'.overrun = false
            else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true := by
  unfold loan.cursor.SlotCursor.impl.write_tail_with
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), c, slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · simp only [ho, Bool.false_eq_true, ↓reduceIte, core.slice.Slice.get_mut,
      core.slice.index.SliceIndexRangeFromUsizeSlice.get_mut]
    by_cases hlt : slot.val.length < c.written.val
    · have hcond : ¬ c.written ≤ slot.length := by simp [Slice.length]; omega
      exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
        by simp [hcond, from_code_eq], by simp [hlt]⟩
    · have hcond : c.written ≤ slot.length := by simp [Slice.length]; omega
      simp only [hcond, ↓reduceIte, bind_ok]
      obtain ⟨er, tail1, hwr⟩ := hb (slot.drop c.written)
      simp only [hwr, bind_ok, uncurry_apply_pair]
      cases er with
      | Err e =>
        exact ⟨.Err e, { c with overrun := true }, _, rfl,
          by simp only [hlt, ↓reduceIte]; exact ⟨.Err e, tail1, rfl, rfl, trivial⟩⟩
      | Ok used =>
        have hadd := Usize.checked_add_bv_spec c.written used
        cases hc : Usize.checked_add c.written used with
        | none =>
          rw [hc] at hadd
          change Usize.max < c.written.val + used.val at hadd
          let out1 := (if h : tail1.length + slot.length - c.written.val ≤ Usize.max then
            Slice.from (tail1.val ++ slot.val.drop c.written.val) (by grind) else slot)
          have hmax : out1.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max out1
          have hno : ¬ (c.written.val + used.val ≤ 4294967295 ∧
              c.written.val + used.val ≤ out1.val.length) := by omega
          exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, out1,
            by simp only [lift, hc, bind_ok, from_code_eq]; rfl,
            by simp only [hlt, ↓reduceIte]; exact ⟨.Ok used, tail1, rfl, by dsimp; rw [ite_eq_right hno]; exact ⟨trivial, trivial⟩⟩⟩
        | some stop =>
          rw [hc] at hadd
          obtain ⟨_, hstop, _⟩ := hadd
          let out1 := (if h : tail1.length + slot.length - c.written.val ≤ Usize.max then
            Slice.from (tail1.val ++ slot.val.drop c.written.val) (by grind) else slot)
          by_cases hlim : stop ≤ loan.MAX_LOAN_LEN
          · have hlim' : c.written.val + used.val ≤ 4294967295 := by
              have := max_loan_len_val; scalar_tac
            by_cases hfit : stop ≤ Slice.len out1
            · have hfit' : c.written.val + used.val ≤ out1.val.length := by
                have := Slice.len_val out1; scalar_tac
              refine ⟨.Ok ⟨c.written, used⟩, { written := stop, overrun := false }, out1,
                by simp only [lift, hc, bind_ok, hlim, ↓reduceIte]; exact ite_eq_left hfit, ?_⟩
              simp only [hlt, ↓reduceIte]
              exact ⟨.Ok used, tail1, rfl, by simp [hlim', hfit', hstop]⟩
            · have hfit' : ¬ c.written.val + used.val ≤ out1.val.length := by
                have := Slice.len_val out1; scalar_tac
              refine ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, out1,
                by simp only [lift, hc, bind_ok, hlim, ↓reduceIte]; rw [ite_eq_right hfit]; simp only [from_code_eq, bind_ok]; rfl, ?_⟩
              simp only [hlt, ↓reduceIte]
              exact ⟨.Ok used, tail1, rfl, by dsimp; rw [ite_eq_right (by intro h; exact hfit' h.2)]; exact ⟨trivial, trivial⟩⟩
          · have hlim' : ¬ c.written.val + used.val ≤ 4294967295 := by
              have := max_loan_len_val; scalar_tac
            refine ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, out1,
              by simp only [lift, hc, bind_ok, hlim, ↓reduceIte, from_code_eq]; rfl, ?_⟩
            simp only [hlt, ↓reduceIte]
            exact ⟨.Ok used, tail1, rfl, by dsimp; rw [ite_eq_right (by intro h; exact hlim' h.1)]; exact ⟨trivial, trivial⟩⟩

theorem serialized_tail_write_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (st : loan.cursor.SerializedTail W M) (tail : Slice U8) :
    (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w).write_tail st tail =
      wire.encode_checked w st.codec st.message tail ∧
    loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload.write_tail w st tail =
      wire.encode_checked w st.codec st.message tail := ⟨rfl, rfl⟩

theorem native_tail_write_spec {W M : Type} (w : wire.UNativeWire W M)
    (nt : loan.cursor.NativeTail W M) (tail : Slice U8) :
    (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w).write_tail nt tail =
      wire.write_checked w nt.codec nt.value (cleared tail) ∧
    loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload.write_tail w nt tail =
      wire.write_checked w nt.codec nt.value (cleared tail) := by
  simp [loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload.write_tail,
    wipe_slice_spec, cleared]

theorem native_tail_total {W M : Type} (w : wire.UNativeWire W M)
    (nt : loan.cursor.NativeTail W M) (s : Slice U8)
    (hw : ∀ t, ∃ x, w.write_into nt.codec nt.value t = ok x) :
    ∃ er t, (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w).write_tail nt s =
      ok (er, t) := by
  rw [(native_tail_write_spec w nt s).1]
  obtain ⟨⟨er, t⟩, he, -⟩ := write_checked_spec w nt.codec nt.value (cleared s) (hw _)
  exact ⟨er, t, he⟩

theorem slot_cursor_encode_tail_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (c : loan.SlotCursor) (slot : Slice U8) (codec : W) (msg : M)
    (hw : ∀ s, ∃ x, w.encode codec msg s = ok x) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.encode_tail w c slot codec msg = ok (r, c', out) ∧
      if c.overrun then r = .Err (codeOf .OutOfRange) ∧ c' = c ∧ out = slot
      else if slot.val.length < c.written.val then
        r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot
      else
        ∃ er tail1, wire.encode_checked w codec msg (slot.drop c.written) = ok (er, tail1) ∧
          match er with
          | .Err e => r = .Err e ∧ c'.overrun = true
          | .Ok used =>
            if c.written.val + used.val ≤ 4294967295 ∧ c.written.val + used.val ≤ out.val.length then
              r = .Ok ⟨c.written, used⟩ ∧ c'.written.val = c.written.val + used.val ∧
                c'.overrun = false
            else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true := by
  unfold loan.cursor.SlotCursor.impl.encode_tail
  exact slot_cursor_write_tail_with_spec
    (loan.cursor.SerializedTail.Insts.Up_coreLoanCursorEnvelopedPayload w) c slot ⟨codec, msg⟩
    (fun s => by
      obtain ⟨⟨er, t1⟩, he, -⟩ := encode_checked_spec w codec msg s (hw s)
      exact ⟨er, t1, he⟩)

theorem slot_cursor_write_native_tail_spec {W M : Type} (w : wire.UNativeWire W M)
    (c : loan.SlotCursor) (slot : Slice U8) (codec : W) (val : M)
    (hw : ∀ s, ∃ x, w.write_into codec val s = ok x) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.write_native_tail w c slot codec val = ok (r, c', out) ∧
      if c.overrun then r = .Err (codeOf .OutOfRange) ∧ c' = c ∧ out = slot
      else if slot.val.length < c.written.val then
        r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot
      else
        ∃ er tail1, wire.write_checked w codec val (cleared (slot.drop c.written)) = ok (er, tail1) ∧
          match er with
          | .Err e => r = .Err e ∧ c'.overrun = true
          | .Ok used =>
            if c.written.val + used.val ≤ 4294967295 ∧ c.written.val + used.val ≤ out.val.length then
              r = .Ok ⟨c.written, used⟩ ∧ c'.written.val = c.written.val + used.val ∧
                c'.overrun = false
            else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true := by
  unfold loan.cursor.SlotCursor.impl.write_native_tail
  have h := slot_cursor_write_tail_with_spec
    (loan.cursor.NativeTail.Insts.Up_coreLoanCursorEnvelopedPayload w) c slot ⟨codec, val⟩
    (fun s => native_tail_total w ⟨codec, val⟩ s hw)
  rw [(native_tail_write_spec w ⟨codec, val⟩ (slot.drop c.written)).1] at h
  exact h

theorem slot_cursor_split_reserved_and_body_spec (c : loan.SlotCursor) (slot : Slice U8)
    (res : loan.cursor.ReservedSpan) (body : loan.cursor.WrittenSpan) :
    ∃ r back, loan.cursor.SlotCursor.impl.split_reserved_and_body c slot res body = ok (r, back) ∧
      if c.overrun ∨ slot.val.length < c.written.val then
        r = .Err (codeOf .OutOfRange) ∧ ∀ x, back x = slot
      else if res.start.val + res.len.val ≤ body.start.val ∧
          body.start.val + body.len.val ≤ c.written.val then
        ∃ hdr bytes, r = .Ok (hdr, bytes, c.written) ∧
          hdr.val.length = res.len.val ∧ bytes.val.length = body.len.val
      else r = .Err (codeOf .InvalidArgument) ∧ ∀ x, back x = slot := by
  unfold loan.cursor.SlotCursor.impl.split_reserved_and_body
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), fun _ => slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · simp only [ho, Bool.false_eq_true, ↓reduceIte]
    by_cases hw : c.written > Slice.len slot
    · have hw' : slot.val.length < c.written.val := by have := Slice.len_val slot; scalar_tac
      exact ⟨.Err (codeOf .OutOfRange), fun _ => slot, by simp [hw, from_code_eq], by simp [hw']⟩
    · have hw' : c.written.val ≤ slot.val.length := by have := Slice.len_val slot; scalar_tac
      have hno1 : ¬ (False ∨ slot.val.length < c.written.val) := by simp; omega
      simp only [hw, ↓reduceIte]
      have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
      have hadd1 := Usize.checked_add_bv_spec res.start res.len
      cases hc1 : Usize.checked_add res.start res.len with
      | none =>
        rw [hc1] at hadd1
        change Usize.max < res.start.val + res.len.val at hadd1
        have hbad : ¬ (res.start.val + res.len.val ≤ body.start.val ∧
            body.start.val + body.len.val ≤ c.written.val) := by omega
        exact ⟨.Err (codeOf .InvalidArgument), fun _ => slot, by simp [lift, from_code_eq],
          by rw [ite_eq_right hno1, ite_eq_right hbad]; exact ⟨rfl, fun _ => rfl⟩⟩
      | some stop =>
        rw [hc1] at hadd1
        obtain ⟨_, hstop, _⟩ := hadd1
        simp only [lift, bind_ok]
        by_cases hord : stop ≤ body.start
        · have hord' : res.start.val + res.len.val ≤ body.start.val := by scalar_tac
          have hadd2 := Usize.checked_add_bv_spec body.start body.len
          cases hc2 : Usize.checked_add body.start body.len with
          | none =>
            rw [hc2] at hadd2
            change Usize.max < body.start.val + body.len.val at hadd2
            have hbad : ¬ (res.start.val + res.len.val ≤ body.start.val ∧
                body.start.val + body.len.val ≤ c.written.val) := by omega
            exact ⟨.Err (codeOf .InvalidArgument), fun _ => slot,
              by simp [hord, from_code_eq],
              by rw [ite_eq_right hno1, ite_eq_right hbad]; exact ⟨rfl, fun _ => rfl⟩⟩
          | some stop1 =>
            rw [hc2] at hadd2
            obtain ⟨_, hstop1, _⟩ := hadd2
            by_cases hfin : stop1 ≤ c.written
            · have hfin' : body.start.val + body.len.val ≤ c.written.val := by scalar_tac
              have hstop_le : stop ≤ slot.length := by simp [Slice.length]; omega
              obtain ⟨⟨⟨head, tail⟩, sback⟩, hsplit, hhead_len, htail_len, hhead_val, htail_val, _⟩ :=
                UpCoreStatusHex.ok_of_spec (core.slice.Slice.split_at_mut.spec slot stop hstop_le)
              have hres_le : res.start ≤ head.length := by rw [hhead_len]; omega
              let relStart := core.num.Usize.wrapping_sub body.start stop
              let relStop := core.num.Usize.wrapping_sub stop1 stop
              have hrs : relStart.val = body.start.val - stop.val :=
                subIndex body.start stop (by scalar_tac)
              have hre : relStop.val = stop1.val - stop.val :=
                subIndex stop1 stop (by omega)
              have hrel1 : core.num.Usize.wrapping_sub body.start stop ≤ core.num.Usize.wrapping_sub stop1 stop := by
                change relStart ≤ relStop; scalar_tac
              have hrel2 : (core.num.Usize.wrapping_sub stop1 stop).val ≤ tail.val.length := by
                change relStop.val ≤ tail.val.length
                have := htail_len; simp only [Slice.length] at this; omega
              let hdr := head.drop res.start
              let bytes : Slice U8 := .from (tail.val.slice relStart relStop) (by scalar_tac)
              simp only [hord, ↓reduceIte, bind_ok, hfin, hsplit, uncurry_apply_pair,
                core.slice.Slice.get_mut,
                core.slice.index.SliceIndexRangeFromUsizeSlice.get_mut, hres_le,
                core.slice.Slice.get,
                core.slice.index.SliceIndexRangeUsizeSlice.get, Slice.length,
                hrel1, hrel2, and_self]
              refine ⟨.Ok (hdr, bytes, c.written), _, rfl, ?_⟩
              rw [ite_eq_right hno1, ite_eq_left ⟨hord', hfin'⟩]
              refine ⟨hdr, bytes, rfl, ?_, ?_⟩
              · simp [hdr, Slice.drop, hhead_val, List.length_drop, List.length_take]; omega
              · simp [bytes, List.slice, List.length_drop, List.length_take, htail_val]; omega
            · have hbad : ¬ (res.start.val + res.len.val ≤ body.start.val ∧
                  body.start.val + body.len.val ≤ c.written.val) := by scalar_tac
              exact ⟨.Err (codeOf .InvalidArgument), fun _ => slot,
                by simp [hord, hfin, from_code_eq],
                by rw [ite_eq_right hno1, ite_eq_right hbad]; exact ⟨rfl, fun _ => rfl⟩⟩
        · have hbad : ¬ (res.start.val + res.len.val ≤ body.start.val ∧
              body.start.val + body.len.val ≤ c.written.val) := by scalar_tac
          exact ⟨.Err (codeOf .InvalidArgument), fun _ => slot, by simp [hord, from_code_eq],
            by rw [ite_eq_right hno1, ite_eq_right hbad]; exact ⟨rfl, fun _ => rfl⟩⟩

theorem slot_cursor_backfill_spec (c : loan.SlotCursor) (slot : Slice U8)
    (res : loan.cursor.ReservedSpan) (bytes : Slice U8) :
    ∃ r c' out, loan.cursor.SlotCursor.impl.backfill c slot res bytes = ok (r, c', out) ∧
      if c.overrun then r = .Err (codeOf .OutOfRange) ∧ c' = c ∧ out = slot
      else if bytes.val.length ≠ res.len.val then
        r = .Err (codeOf .InvalidArgument) ∧ c'.overrun = true ∧ out = slot
      else if res.start.val + res.len.val ≤ c.written.val ∧
          res.start.val + res.len.val ≤ slot.val.length then
        r = .Ok () ∧ c' = c ∧ out.val = overwrite slot.val bytes.val res.start.val
      else r = .Err (codeOf .OutOfRange) ∧ c'.overrun = true ∧ out = slot := by
  unfold loan.cursor.SlotCursor.impl.backfill
  by_cases ho : c.overrun
  · exact ⟨.Err (codeOf .OutOfRange), c, slot, by simp [ho, from_code_eq], by simp [ho]⟩
  · simp only [ho, Bool.false_eq_true, ↓reduceIte]
    by_cases hlen : Slice.len bytes != res.len
    · have hlen' : bytes.val.length ≠ res.len.val := by
        intro heq; apply bne_iff_ne.mp hlen
        apply UScalar.eq_of_val_eq; simpa [Slice.len_val] using heq
      exact ⟨.Err (codeOf .InvalidArgument), { c with overrun := true }, slot,
        by simp [hlen, from_code_eq], by simp [hlen']⟩
    · have hlen' : bytes.val.length = res.len.val := by
        simpa [bne_iff_ne] using hlen
      simp only [hlen, Bool.false_eq_true, ↓reduceIte]
      have hmax : slot.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max slot
      have hadd := Usize.checked_add_bv_spec res.start res.len
      cases hc : Usize.checked_add res.start res.len with
      | none =>
        rw [hc] at hadd
        change Usize.max < res.start.val + res.len.val at hadd
        have hno : ¬ (res.start.val + res.len.val ≤ c.written.val ∧
            res.start.val + res.len.val ≤ slot.val.length) := by omega
        exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
          by simp [lift, from_code_eq],
          by simp only [hlen', ne_eq, not_true_eq_false, ↓reduceIte]; rw [ite_eq_right hno]; exact ⟨trivial, trivial, trivial⟩⟩
      | some stop =>
        rw [hc] at hadd
        obtain ⟨_, hstop, _⟩ := hadd
        simp only [lift, bind_ok]
        by_cases hw : stop ≤ c.written
        · by_cases hs : stop ≤ Slice.len slot
          · have hok : res.start.val + res.len.val ≤ c.written.val ∧
                res.start.val + res.len.val ≤ slot.val.length := by
              have := Slice.len_val slot; scalar_tac
            obtain ⟨⟨b, out⟩, hcp, hspec⟩ := copy_into_spec slot res.start bytes
            have hfit : res.start.val + bytes.val.length ≤ slot.val.length := by omega
            rw [ite_eq_left hfit] at hspec
            obtain ⟨rfl, hout⟩ := hspec
            exact ⟨.Ok (), c, out, by simp [hw, hs, hcp],
              by simp only [hlen', ne_eq, not_true_eq_false, ↓reduceIte]; rw [ite_eq_left hok]; exact ⟨trivial, trivial, hout⟩⟩
          · have hno : ¬ (res.start.val + res.len.val ≤ c.written.val ∧
                res.start.val + res.len.val ≤ slot.val.length) := by
              have := Slice.len_val slot; scalar_tac
            exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
              by simp [hw, hs, from_code_eq],
              by simp only [hlen', ne_eq, not_true_eq_false, ↓reduceIte]; rw [ite_eq_right hno]; exact ⟨trivial, trivial, trivial⟩⟩
        · have hno : ¬ (res.start.val + res.len.val ≤ c.written.val ∧
              res.start.val + res.len.val ≤ slot.val.length) := by scalar_tac
          exact ⟨.Err (codeOf .OutOfRange), { c with overrun := true }, slot,
            by simp [hw, from_code_eq],
            by simp only [hlen', ne_eq, not_true_eq_false, ↓reduceIte]; rw [ite_eq_right hno]; exact ⟨trivial, trivial, trivial⟩⟩

theorem refuse_slot_spec (slot : Slice U8) (code : status.UStatusCode) :
    loan.cursor.refuse_slot slot code = ok (.Err code, cleared slot) := by
  simp [loan.cursor.refuse_slot, wipe_slice_spec, cleared]

theorem finish_slot_spec (slot : Slice U8) (c : loan.SlotCursor) :
    ∃ r out, loan.cursor.finish_slot slot c = ok (r, out) ∧
      loan.SlotCursor.impl.finish c = ok r ∧
      match r with
      | .Err _ => out = cleared slot
      | .Ok len => out.val = zeroTailList slot.val len.val := by
  obtain ⟨r, hf, hr⟩ := slot_cursor_finish_spec c
  unfold loan.cursor.finish_slot
  simp only [hf, bind_ok]
  cases r with
  | Err e => exact ⟨.Err e, cleared slot, refuse_slot_spec slot e, rfl, rfl⟩
  | Ok len =>
    obtain ⟨out, hz, hv⟩ := loan_zero_tail_spec slot c.written
    have hlen : len.val = c.written.val := by
      split at hr
      · obtain ⟨_, h, hval⟩ := hr
        cases h
        exact hval
      · cases hr
    exact ⟨.Ok len, out, by simp [slot_cursor_written_spec, hz], rfl, by simpa only [hlen] using hv⟩

theorem seal_cursor_envelope_spec {E : Type} (ei : wire.WireEnvelope E)
    (hs : ∀ e h b l, ∃ r e' h', ei.seal_in_place e h b l = ok (r, e', h'))
    (env : E) (slot : Slice U8) (c : loan.SlotCursor)
    (res : loan.cursor.ReservedSpan) (body : loan.cursor.WrittenSpan) :
    ∃ r env' slot', loan.cursor.seal_cursor_envelope ei env slot c res body = ok (r, env', slot') ∧
      ∃ sr back, loan.cursor.SlotCursor.impl.split_reserved_and_body c slot res body = ok (sr, back) ∧
        match sr with
        | .Err code => r = .Err code ∧ env' = env ∧ slot' = cleared (back (.Err code))
        | .Ok (hdr, bbytes, outerLen) =>
          ∃ sres hdr1, ei.seal_in_place env hdr bbytes outerLen = ok (sres, env', hdr1) ∧
            let sealed := back (.Ok (hdr1, bbytes, outerLen))
            match sres with
            | .Err code => r = .Err (refusalStatus code) ∧ slot' = cleared sealed
            | .Ok _ => loan.cursor.finish_slot sealed c = ok (r, slot') := by
  unfold loan.cursor.seal_cursor_envelope
  obtain ⟨sr, back, hsp, -⟩ := slot_cursor_split_reserved_and_body_spec c slot res body
  simp only [hsp, bind_ok, uncurry_apply_pair]
  cases sr with
  | Err code =>
    exact ⟨.Err code, env, cleared (back (.Err code)), by simp [refuse_slot_spec],
      .Err code, back, rfl, rfl, rfl, rfl⟩
  | Ok t =>
    rcases t with ⟨hdr, bbytes, outerLen⟩
    obtain ⟨sres, env', hdr1, hseal⟩ := hs env hdr bbytes outerLen
    simp only [hseal, bind_ok, uncurry_apply_pair]
    cases sres with
    | Err code =>
      exact ⟨.Err (refusalStatus code), env', cleared (back (.Ok (hdr1, bbytes, outerLen))),
        by simp [not_exposed_spec, commit_status_spec, notExposed, refuse_slot_spec],
        .Ok (hdr, bbytes, outerLen), back, rfl, .Err code, hdr1, hseal, rfl, rfl⟩
    | Ok _ =>
      obtain ⟨fr, out, hfin, -⟩ := finish_slot_spec (back (.Ok (hdr1, bbytes, outerLen))) c
      exact ⟨fr, env', out, by simp [hfin],
        .Ok (hdr, bbytes, outerLen), back, rfl, .Ok (), hdr1, hseal, hfin⟩

theorem wire_writer_new_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (codec : W) (msg : M) :
    loan.cursor.WireWriter.impl.new w codec msg = ok ⟨codec, msg⟩ := rfl

theorem wire_writer_required_wire_format_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (ww : loan.cursor.WireWriter W M) {fmt : frame.WireFormatId}
    (hf : w.wire_format ww.codec = ok fmt) :
    (loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter w).required_wire_format ww = ok (some fmt) ∧
    loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.required_wire_format w ww = ok (some fmt) := by
  simp [loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.required_wire_format, hf]

theorem wire_writer_write_spec {W M : Type} (w : wire.USerializedWireCore W M)
    (ww : loan.cursor.WireWriter W M) (slot : Slice U8)
    (hw : ∃ x, w.encode ww.codec ww.message slot = ok x) :
    ∃ r out,
      (loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter w).write ww slot = ok (r, ww, out) ∧
      loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write w ww slot = ok (r, ww, out) ∧
      ∃ er encoded, wire.encode_checked w ww.codec ww.message slot = ok (er, encoded) ∧
        match er with
        | .Err e => r = .Err e ∧ out = encoded ∧ out.val = List.replicate encoded.val.length 0#u8
        | .Ok used =>
          if used.val ≤ 4294967295 then
            ∃ n : U32, r = .Ok n ∧ n.val = used.val ∧ out.val = zeroTailList encoded.val used.val
          else r = .Err (codeOf .OutOfRange) ∧ out = cleared encoded := by
  obtain ⟨⟨er, encoded⟩, henc, raw, buf, _, hs⟩ := encode_checked_spec w ww.codec ww.message slot hw
  cases er with
  | Err e =>
    have hbody : loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write w ww slot =
        ok (.Err e, ww, encoded) := by
      simp [loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write, henc]
    refine ⟨.Err e, encoded, hbody, hbody, .Err e, encoded, henc, rfl, rfl, ?_⟩
    have hclear : encoded = cleared buf := by
      cases raw with
      | Err _ => exact (Prod.mk.inj hs).2
      | Ok u =>
        by_cases hu : u.val ≤ buf.val.length
        · simp [hu] at hs
        · simp only [hu, ↓reduceIte] at hs
          exact (Prod.mk.inj hs).2
    simp [hclear, cleared]
  | Ok used =>
    by_cases hgt : used > loan.MAX_LOAN_LEN
    · have hle : ¬ used.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
      have hbody : loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write w ww slot =
          ok (.Err (codeOf .OutOfRange), ww, cleared encoded) := by
        simp only [loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write, henc, hgt,
          ↓reduceIte, bind_ok, uncurry_apply_pair, from_code_eq, refuse_slot_spec]
      exact ⟨_, _, hbody, hbody, .Ok used, encoded, henc, by simp [hle]⟩
    · have hle : used.val ≤ 4294967295 := by have := max_loan_len_val; scalar_tac
      obtain ⟨out, hz, hv⟩ := loan_zero_tail_spec encoded used
      have hbody : loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write w ww slot =
          ok (.Ok (UScalar.cast .U32 used), ww, out) := by
        simp only [loan.cursor.WireWriter.Insts.Up_coreLoanLoanWriter.write, henc, bind_ok,
          uncurry_apply_pair, hgt, ↓reduceIte, hz, lift]
      refine ⟨_, _, hbody, hbody, .Ok used, encoded, henc, ?_⟩
      simp only [hle, ↓reduceIte]
      exact ⟨_, rfl, cast_usize_u32 used hle, hv⟩

/-! ## Shared verification, transform-settlement, and cross-transport bridging helpers -/

theorem receive_failure_new_spec (outcome : loan.AcquiredOutcome) (rr : transport.ReturnRefused) :
    loan.ReceiveFailure.impl.new outcome rr = ok ⟨outcome, rr⟩ := rfl

theorem header_only_from_span_spec (span : Option wire.VerifiedSpan) :
    loan.readers.header_only_from_span span = ok (match span with
      | some (.HeaderOnly c) => some c
      | _ => none) := by
  cases span with
  | none => rfl
  | some vs => cases vs <;> rfl

theorem header_only_status_or_internal_spec (span : Option wire.VerifiedSpan) :
    loan.readers.header_only_status_or_internal span = ok (match span with
      | some (.HeaderOnly c) => refusalStatus c
      | _ => codeOf .Internal) := by
  unfold loan.readers.header_only_status_or_internal
  cases span with
  | none => exact from_code_eq .Internal
  | some vs =>
    cases vs with
    | Payload _ _ => exact from_code_eq .Internal
    | HeaderOnly c => exact refusal_status_spec c

theorem verify_frame_span_spec {V : Type} (vi : wire.WireEnvelopeVerify V)
    (hv : ∀ v s, ∃ r v', vi.verify_span v s = ok (r, v'))
    (verifier : V) (bytes : Option (Slice U8)) (prev : Option wire.VerifiedSpan) :
    ∃ r v' span', loan.readers.verify_frame_span vi verifier bytes prev = ok (r, v', span') ∧
      match bytes with
      | none => r = .Err (codeOf .InvalidArgument) ∧ v' = verifier ∧ span' = none
      | some payload =>
        ∃ sr, vi.verify_span verifier payload = ok (sr, v') ∧
          match sr with
          | .Err code => r = .Err (refusalStatus code) ∧ span' = none
          | .Ok (.HeaderOnly c) => r = .Ok none ∧ span' = some (.HeaderOnly c)
          | .Ok (.Payload off len) =>
            if off.val + len.val ≤ payload.val.length then
              ∃ inner, r = .Ok (some inner) ∧ span' = some (.Payload off len) ∧
                inner.val = payload.val.slice off.val (off.val + len.val)
            else r = .Err (codeOf .Internal) ∧ span' = none := by
  unfold loan.readers.verify_frame_span
  cases bytes with
  | none =>
    exact ⟨.Err (codeOf .InvalidArgument), verifier, none, by simp [from_code_eq], rfl, rfl, rfl⟩
  | some payload =>
    obtain ⟨sr, v', hvs⟩ := hv verifier payload
    simp only [hvs, bind_ok, uncurry_apply_pair]
    cases sr with
    | Err code =>
      exact ⟨.Err (refusalStatus code), v', none,
        by simp [not_exposed_spec, commit_status_spec, notExposed], .Err code, rfl, rfl, rfl⟩
    | Ok span =>
      cases span with
      | HeaderOnly c =>
        exact ⟨.Ok none, v', some (.HeaderOnly c), rfl, .Ok (.HeaderOnly c), rfl, rfl, rfl⟩
      | Payload off len =>
        have hadd := Usize.checked_add_bv_spec off len
        cases hc : Usize.checked_add off len with
        | none =>
          rw [hc] at hadd
          change Usize.max < off.val + len.val at hadd
          have hmax : payload.val.length ≤ Usize.max := UpCoreStatusHex.slice_len_le_max payload
          have hno : ¬ off.val + len.val ≤ payload.val.length := by omega
          exact ⟨.Err (codeOf .Internal), v', none, by simp [lift, hc, from_code_eq],
            .Ok (.Payload off len), rfl, by simp [hno]⟩
        | some stop =>
          rw [hc] at hadd
          obtain ⟨_, hstop, _⟩ := hadd
          simp only [lift, hc, bind_ok, core.slice.Slice.get,
            core.slice.index.SliceIndexRangeUsizeSlice.get]
          by_cases hfit : off.val + len.val ≤ payload.val.length
          · have hcond : off.val ≤ stop.val ∧ stop.val ≤ payload.val.length := by omega
            let inner : Slice U8 := .from (payload.val.slice off stop) (by scalar_tac)
            refine ⟨.Ok (some inner), v', some (.Payload off len),
              by simp [hcond, Slice.length, inner], .Ok (.Payload off len), rfl, ?_⟩
            simp only [hfit, ↓reduceIte]
            exact ⟨inner, rfl, trivial, by simp [inner, hstop]⟩
          · have hcond : ¬ (off.val ≤ stop.val ∧ stop.val ≤ payload.val.length) := by omega
            exact ⟨.Err (codeOf .Internal), v', none, by simp [hcond, Slice.length, from_code_eq],
              .Ok (.Payload off len), rfl, by simp [hfit]⟩

theorem settle_transform_output_spec (output : Slice U8)
    (res : core.result.Result U32 status.UStatusCode) :
    ∃ r out', loan.transform.settle_transform_output output res = ok (r, out') ∧
      match res with
      | .Err e => r = .Err (refusalStatus e) ∧ out'.val = List.replicate output.val.length 0#u8
      | .Ok n =>
        if n.val ≤ output.val.length then
          r = .Ok n ∧ out'.val = zeroTailList output.val n.val
        else
          r = .Err (codeOf .OutOfRange) ∧ out'.val = List.replicate output.val.length 0#u8 := by
  unfold loan.transform.settle_transform_output
  cases res with
  | Err e =>
    let z : Slice U8 := Slice.from (List.replicate output.val.length 0#u8) (by simp)
    exact ⟨.Err (refusalStatus e), z,
      by simp [wipe_slice_spec, not_exposed_spec, commit_status_spec, notExposed, z],
      rfl, by simp [z]⟩
  | Ok n =>
    simp only [platform.u32_to_usize, bind_ok]
    by_cases hle : UScalar.cast .Usize n ≤ Slice.len output
    · have hle' : n.val ≤ output.val.length := by
        have := Slice.len_val output; have := cast_u32_usize n; scalar_tac
      obtain ⟨out', hz, hzv⟩ := loan_zero_tail_spec output (UScalar.cast .Usize n)
      refine ⟨.Ok n, out', by simp [hle, hz], ?_⟩
      simp only [hle', ↓reduceIte, true_and]
      rwa [cast_u32_usize] at hzv
    · have hle' : ¬ n.val ≤ output.val.length := by
        have := Slice.len_val output; have := cast_u32_usize n; scalar_tac
      let z : Slice U8 := Slice.from (List.replicate output.val.length 0#u8) (by simp)
      exact ⟨.Err (codeOf .OutOfRange), z,
        by simp [hle, wipe_slice_spec, from_code_eq, z], by simp [hle', z]⟩

theorem settle_bridge_loans_spec {P1 P2 : Type} {RN RM TN TM : Usize}
    (z1 : transport.UZeroCopyTransportCore P1 RN RM) (hz1 : ZcTotal z1)
    (z2 : transport.UZeroCopyTransportCore P2 TN TM) (hz2 : ZcTotal z2)
    (rxPort : P1) (rx : lease.RxLease) (txPort : P2) (tx : lease.TxReservation)
    (txHasPayload : Bool) (ans : core.result.Result U32 status.UStatusCode) :
    ∃ r rxPort' txPort',
      loan.transform.settle_bridge_loans z1 z2 rxPort rx txPort tx txHasPayload ans = ok (r, rxPort', txPort') ∧
      ∃ cause written txRefused rxRefused,
        (match ans with
         | .Ok n =>
           cause = none ∧ written = n ∧
             ∃ cr, z2.commit_loan txPort tx (if txHasPayload then some n else none) = ok (cr, txPort') ∧
               txRefused = match cr with | .Ok _ => none | .Err d => some d
         | .Err e =>
           cause = some (refusalStatus e) ∧ written = 0#u32 ∧
             ∃ ar, z2.abort_loan txPort tx = ok (ar, txPort') ∧
               txRefused = match ar with | .Ok _ => none | .Err d => some d) ∧
        (∃ rr, z1.return_loan rxPort rx = ok (rr, rxPort') ∧
          rxRefused = match rr with | .Ok _ => none | .Err d => some d) ∧
        r = if cause.isNone && txRefused.isNone && rxRefused.isNone then .Ok written
            else .Err ⟨cause, txRefused, rxRefused⟩ := by
  unfold loan.transform.settle_bridge_loans
  cases ans with
  | Ok n =>
    have hcl : (if txHasPayload = true then (ok (some n) : Result (Option U32)) else ok none) =
        ok (if txHasPayload then some n else none) := by cases txHasPayload <;> rfl
    obtain ⟨⟨cr, txPort1⟩, hcom⟩ := hz2.commit txPort tx (if txHasPayload then some n else none)
    obtain ⟨⟨rr, rxPort1⟩, hret⟩ := hz1.return_loan rxPort rx
    simp only [hcl, bind_ok, hcom, uncurry_apply_pair]
    cases cr <;> (
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr <;>
        exact ⟨_, rxPort1, txPort1, by simp [core.option.Option.is_none]; rfl,
          none, n, _, _, ⟨rfl, rfl, _, rfl, rfl⟩, ⟨_, rfl, rfl⟩, by simp⟩)
  | Err e =>
    obtain ⟨⟨ar, txPort1⟩, hab⟩ := hz2.abort txPort tx
    obtain ⟨⟨rr, rxPort1⟩, hret⟩ := hz1.return_loan rxPort rx
    simp only [not_exposed_spec, commit_status_spec, notExposed, bind_ok, hab, uncurry_apply_pair]
    cases ar <;> (
      simp only [bind_ok, hret, uncurry_apply_pair]
      cases rr <;>
        exact ⟨_, rxPort1, txPort1, by simp [core.option.Option.is_none]; rfl,
          some (refusalStatus e), 0#u32, _, _, ⟨rfl, rfl, _, rfl, rfl⟩, ⟨_, rfl, rfl⟩, by simp⟩)

theorem bridge_into_spec {P1 P2 X : Type} {RN RM TN TM : Usize}
    (z1 : transport.UZeroCopyTransportCore P1 RN RM) (hz1 : ZcTotal z1)
    (z2 : transport.UZeroCopyTransportCore P2 TN TM) (hz2 : ZcTotal z2)
    (opInst : loan.LoanTransform X)
    (hop : ∀ x m i o, ∃ r x' o', opInst.apply x m i o = ok (r, x', o'))
    (rxPort : P1) (rx : lease.RxLease) (txPort : P2) (tx : lease.TxReservation) (op : X) :
    ∃ r txPort' op', loan.transform.bridge_into z1 z2 opInst rxPort rx txPort tx op = ok (r, txPort', op') ∧
      ∃ dm dv, z1.lease_meta rxPort rx = ok dm ∧ z1.view rxPort rx = ok dv ∧
        match dm with
        | .Err e => r = .Err (refusalStatus e) ∧ txPort' = txPort ∧ op' = op
        | .Ok m =>
          match dv with
          | .Err e => r = .Err (refusalStatus e) ∧ txPort' = txPort ∧ op' = op
          | .Ok bytes =>
            (¬ Describes m bytes → r = .Err (codeOf .Internal) ∧ txPort' = txPort ∧ op' = op) ∧
            (Describes m bytes →
              ∃ sr back, z2.slot_mut txPort tx = ok (sr, back) ∧
                match sr with
                | .Err e => r = .Err (refusalStatus e) ∧ txPort' = back (.Err e) ∧ op' = op
                | .Ok slot =>
                  ∃ cbRes slot1 slot2,
                    opInst.apply op (frameMetaRefView m) bytes slot = ok (cbRes, op', slot1) ∧
                    loan.transform.settle_transform_output slot1 cbRes = ok (r, slot2) ∧
                    txPort' = back (.Ok slot2)) := by
  unfold loan.transform.bridge_into
  obtain ⟨dm, hdm⟩ := hz1.lease_meta rxPort rx
  obtain ⟨dv, hdv⟩ := hz1.view rxPort rx
  simp only [hdm, bind_ok]
  cases dm with
  | Err e =>
    exact ⟨.Err (refusalStatus e), txPort, op,
      by simp [not_exposed_spec, commit_status_spec, notExposed], .Err e, dv, rfl, hdv, rfl, rfl, rfl⟩
  | Ok m =>
    simp only [hdv, bind_ok]
    cases dv with
    | Err e =>
      exact ⟨.Err (refusalStatus e), txPort, op,
        by simp [not_exposed_spec, commit_status_spec, notExposed], .Ok m, .Err e, rfl, rfl, rfl, rfl, rfl⟩
    | Ok bytes =>
      obtain ⟨b, hb, hiff⟩ := describes_spec m bytes
      simp only [hb, bind_ok]
      cases b with
      | false =>
        have hnd : ¬ Describes m bytes := by intro h; have := hiff.mpr h; cases this
        exact ⟨.Err (codeOf .Internal), txPort, op, by simp [from_code_eq],
          .Ok m, .Ok bytes, rfl, rfl, fun _ => ⟨rfl, rfl, rfl⟩, fun hd => absurd hd hnd⟩
      | true =>
        have hd : Describes m bytes := hiff.mp rfl
        obtain ⟨⟨sr, back⟩, hsl⟩ := hz2.slot_mut txPort tx
        simp only [hsl, bind_ok, uncurry_apply_pair]
        cases sr with
        | Err e =>
          exact ⟨.Err (refusalStatus e), back (.Err e), op,
            by simp [not_exposed_spec, commit_status_spec, notExposed],
            .Ok m, .Ok bytes, rfl, rfl, fun hnd => absurd hd hnd,
            fun _ => ⟨.Err e, back, rfl, rfl, rfl, rfl⟩⟩
        | Ok slot =>
          obtain ⟨cbRes, op', slot1, happ⟩ := hop op (frameMetaRefView m) bytes slot
          obtain ⟨r, slot2, hset, -⟩ := settle_transform_output_spec slot1 cbRes
          exact ⟨r, back (.Ok slot2), op',
            by simp [as_frame_ref_eq, happ, hset],
            .Ok m, .Ok bytes, rfl, rfl, fun hnd => absurd hd hnd,
            fun _ => ⟨.Ok slot, back, rfl, cbRes, slot1, slot2, happ, hset, rfl⟩⟩

theorem bridge_with_spec {P1 P2 X : Type} {RN RM TN TM : Usize}
    (z1 : transport.UZeroCopyTransportCore P1 RN RM) (hz1 : ZcTotal z1)
    (z2 : transport.UZeroCopyTransportCore P2 TN TM) (hz2 : ZcTotal z2)
    (opInst : loan.LoanTransform X)
    (hop : ∀ x m i o, ∃ r x' o', opInst.apply x m i o = ok (r, x', o'))
    (rxPort : P1) (rx : lease.RxLease) (txPort : P2) (tx : lease.TxReservation)
    (txHasPayload : Bool) (op : X) :
    ∃ r rxPort' txPort' op',
      loan.transform.bridge_with z1 z2 opInst rxPort rx txPort tx txHasPayload op =
        ok (r, rxPort', txPort', op') ∧
      ∃ ans txPort1,
        loan.transform.bridge_into z1 z2 opInst rxPort rx txPort tx op = ok (ans, txPort1, op') ∧
        loan.transform.settle_bridge_loans z1 z2 rxPort rx txPort1 tx txHasPayload ans =
          ok (r, rxPort', txPort') := by
  unfold loan.transform.bridge_with
  obtain ⟨ans, txPort1, op', hbi, -⟩ := bridge_into_spec z1 hz1 z2 hz2 opInst hop rxPort rx txPort tx op
  obtain ⟨r, rxPort', txPort', hsb, -⟩ :=
    settle_bridge_loans_spec z1 hz1 z2 hz2 rxPort rx txPort1 tx txHasPayload ans
  exact ⟨r, rxPort', txPort', op', by simp [hbi, hsb], ans, txPort1, hbi, hsb⟩

theorem poll_and_reserve_transform_spec {P : Type} {N M : Usize}
    (z : transport.UZeroCopyTransportCore P N M) (hz : ZcTotal z)
    (port : P) (rxRoute : frame.RouteHandle) (mark : frame.DrainMark)
    (txRoute : frame.RouteHandle) (txMeta : frame.FrameMeta N M) :
    ∃ r port',
      loan.transform.poll_and_reserve_transform z port rxRoute mark txRoute txMeta = ok (r, port') ∧
      ∃ pr port1,
        z.try_receive_loan port rxRoute mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Err ⟨some (refusalStatus e), none, none⟩ ∧ port' = port1
        | .Ok .Empty => r = .Ok .Empty ∧ port' = port1
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ port' = port1
        | .Ok (.Frame rx) =>
          ∃ rr port2,
            z.reserve_loan port1 txRoute txMeta = ok (rr, port2) ∧
            match rr with
            | .Err e =>
              ∃ ret, z.return_loan port2 rx = ok (ret, port') ∧
                r = .Err ⟨some (refusalStatus e), none,
                  match ret with | .Ok _ => none | .Err d => some d⟩
            | .Ok tx => r = .Ok (.Ready rx tx) ∧ port' = port2 := by
  unfold loan.transform.poll_and_reserve_transform
  obtain ⟨⟨pr, port1⟩, hpoll⟩ := hz.try_receive port rxRoute mark
  simp only [hpoll, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    exact ⟨_, port1, by simp [not_exposed_spec, commit_status_spec, notExposed],
      .Err e, port1, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty => exact ⟨.Ok .Empty, port1, rfl, .Ok .Empty, port1, rfl, rfl, rfl⟩
    | WorkLimit => exact ⟨.Ok .WorkLimit, port1, rfl, .Ok .WorkLimit, port1, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨⟨rr, port2⟩, hres⟩ := hz.reserve port1 txRoute txMeta
      simp only [hres, bind_ok, uncurry_apply_pair]
      cases rr with
      | Err e =>
        obtain ⟨⟨ret, port3⟩, hret⟩ := hz.return_loan port2 rx
        cases ret with
        | Ok _ =>
          exact ⟨_, port3,
            by simp [not_exposed_spec, commit_status_spec, notExposed, hret],
            .Ok (.Frame rx), port1, rfl, .Err e, port2, hres, .Ok (), hret, rfl⟩
        | Err d =>
          exact ⟨_, port3,
            by simp [not_exposed_spec, commit_status_spec, notExposed, hret],
            .Ok (.Frame rx), port1, rfl, .Err e, port2, hres, .Err d, hret, rfl⟩
      | Ok tx =>
        exact ⟨.Ok (.Ready rx tx), port2, rfl, .Ok (.Frame rx), port1, rfl, .Ok tx, port2, hres, rfl, rfl⟩

theorem receive_and_transform_with_spec {P X : Type} {N M : Usize}
    (tc : loan.UZeroCopyTransformCore P N M)
    (hz : ZcTotal tc.transportUZeroCopyTransportCoreInst)
    (opInst : loan.LoanTransform X)
    (ht : ∀ p rx tx x, ∃ out p' op', tc.transform_into opInst p rx tx x = ok (out, p', op'))
    (port : P) (rxRoute : frame.RouteHandle) (mark : frame.DrainMark)
    (txRoute : frame.RouteHandle) (txMeta : frame.FrameMeta N M) (op : X) :
    ∃ r port' op',
      loan.transform.receive_and_transform_with tc opInst port rxRoute mark txRoute txMeta op =
        ok (r, port', op') ∧
      ∃ pr port1,
        tc.transportUZeroCopyTransportCoreInst.try_receive_loan port rxRoute mark = ok (pr, port1) ∧
        match pr with
        | .Err e => r = .Err ⟨some (refusalStatus e), none, none⟩ ∧ port' = port1 ∧ op' = op
        | .Ok .Empty => r = .Ok .Empty ∧ port' = port1 ∧ op' = op
        | .Ok .WorkLimit => r = .Ok .WorkLimit ∧ port' = port1 ∧ op' = op
        | .Ok (.Frame rx) =>
          ∃ rr port2,
            tc.transportUZeroCopyTransportCoreInst.reserve_loan port1 txRoute txMeta = ok (rr, port2) ∧
            match rr with
            | .Err e =>
              ∃ ret, tc.transportUZeroCopyTransportCoreInst.return_loan port2 rx = ok (ret, port') ∧
                op' = op ∧
                r = .Err ⟨some (refusalStatus e), none,
                  match ret with | .Ok _ => none | .Err d => some d⟩
            | .Ok tx =>
              ∃ tr, loan.transform_with tc opInst port2 rx tx txMeta.payload_len.isSome op =
                  ok (tr, port', op') ∧
                r = match tr with | .Ok w => .Ok (.Transformed w) | .Err f => .Err f := by
  unfold loan.transform.receive_and_transform_with
  obtain ⟨rpr, port1, hpr, pr, port0, hpoll, hspec⟩ :=
    poll_and_reserve_transform_spec tc.transportUZeroCopyTransportCoreInst hz port rxRoute mark txRoute txMeta
  simp only [hpr, bind_ok, uncurry_apply_pair]
  cases pr with
  | Err e =>
    obtain ⟨rfl, rfl⟩ := hspec
    exact ⟨_, port1, op, rfl, .Err e, port1, hpoll, rfl, rfl, rfl⟩
  | Ok p =>
    cases p with
    | Empty =>
      obtain ⟨rfl, rfl⟩ := hspec
      exact ⟨.Ok .Empty, port1, op, rfl, .Ok .Empty, port1, hpoll, rfl, rfl, rfl⟩
    | WorkLimit =>
      obtain ⟨rfl, rfl⟩ := hspec
      exact ⟨.Ok .WorkLimit, port1, op, rfl, .Ok .WorkLimit, port1, hpoll, rfl, rfl, rfl⟩
    | Frame rx =>
      obtain ⟨rr, port2, hres, hrr⟩ := hspec
      cases rr with
      | Err e =>
        obtain ⟨ret, hret, rfl⟩ := hrr
        exact ⟨_, port1, op, rfl, .Ok (.Frame rx), port0, hpoll, .Err e, port2, hres, ret, hret, rfl, rfl⟩
      | Ok tx =>
        obtain ⟨rfl, hpeq⟩ := hrr
        subst hpeq
        obtain ⟨tr, port3, op', htw, -⟩ :=
          transform_with_spec tc hz opInst port1 rx tx txMeta.payload_len.isSome op (ht port1 rx tx op)
        cases tr with
        | Ok w =>
          exact ⟨.Ok (.Transformed w), port3, op',
            by simp [frame_payload_len_spec, htw],
            .Ok (.Frame rx), port0, hpoll, .Ok tx, port1, hres, .Ok w, htw, rfl⟩
        | Err f =>
          exact ⟨.Err f, port3, op',
            by simp [frame_payload_len_spec, htw],
            .Ok (.Frame rx), port0, hpoll, .Ok tx, port1, hres, .Err f, htw, rfl⟩

/-! ## `Loopback`'s `UZeroCopyDisjointSlots` implementation -/

theorem loopback_disjoint_slots_mut_spec {S B N M : Usize}
    (lb : LB S B N M) (rx : lease.RxLease) (tx : lease.TxReservation) (wf : Wf lb) :
    ∃ r back,
      (loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots S B N M).disjoint_slots_mut lb rx tx =
        ok (r, back) ∧
      loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots.disjoint_slots_mut lb rx tx =
        ok (r, back) ∧
      match liveCell lb.lanes rx.is_local rx.origin rx.slot.val rx.generation .Loaned,
            liveTx lb.lanes tx with
      | none, _ => r = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some _, none => r = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some _crx, some ctx =>
        rx.slot.val ≠ tx.slot.val ∧
        ∃ rxMeta rxSlot txSlot txOut rxIn,
          slotMeta lb rx.slot.val = some rxMeta ∧
          lb.slots.val[rx.slot.val]? = some rxSlot ∧
          lb.slots.val[tx.slot.val]? = some txSlot ∧
          r = .Ok (txOut, rxIn, rxMeta.payload_len.isSome) ∧
          txOut.val = txSlot.bytes.val.take ctx.capacity.val ∧
          rxIn.val = rxSlot.bytes.val.take (match rxMeta.payload_len with | none => 0 | some l => l.val) := by
  have hdef :
      (loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots S B N M).disjoint_slots_mut lb rx tx =
        loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots.disjoint_slots_mut lb rx tx := rfl
  rw [hdef]
  suffices h : ∃ r back,
      loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots.disjoint_slots_mut lb rx tx =
        ok (r, back) ∧
      match liveCell lb.lanes rx.is_local rx.origin rx.slot.val rx.generation .Loaned,
            liveTx lb.lanes tx with
      | none, _ => r = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some _, none => r = .Err (codeOf .FailedPrecondition) ∧ ∀ x, back x = lb
      | some _crx, some ctx =>
        rx.slot.val ≠ tx.slot.val ∧
        ∃ rxMeta rxSlot txSlot txOut rxIn,
          slotMeta lb rx.slot.val = some rxMeta ∧
          lb.slots.val[rx.slot.val]? = some rxSlot ∧
          lb.slots.val[tx.slot.val]? = some txSlot ∧
          r = .Ok (txOut, rxIn, rxMeta.payload_len.isSome) ∧
          txOut.val = txSlot.bytes.val.take ctx.capacity.val ∧
          rxIn.val = rxSlot.bytes.val.take (match rxMeta.payload_len with | none => 0 | some l => l.val) by
    obtain ⟨r, back, h1, h2⟩ := h
    exact ⟨r, back, h1, h1, h2⟩
  unfold loopback.Loopback.Insts.Up_coreLoanTransformUZeroCopyDisjointSlots.disjoint_slots_mut
  simp only [ready_len_spec, bind_ok]
  cases hrx : liveCell lb.lanes rx.is_local rx.origin rx.slot.val rx.generation .Loaned with
  | none =>
    exact ⟨.Err (codeOf .FailedPrecondition), fun _ => lb, rfl, rfl, fun _ => rfl⟩
  | some crx =>
    simp only [reserved_spec, bind_ok]
    cases htx : liveTx lb.lanes tx with
    | none =>
      exact ⟨.Err (codeOf .FailedPrecondition), fun _ => lb, rfl, rfl, fun _ => rfl⟩
    | some ctx =>
      have hlive_tx := liveTx_some htx
      have hcrx_cell : lb.lanes.cells.val[rx.slot.val]? = some crx ∧ crx.state = .Loaned := by
        obtain ⟨_, h2, h3, _⟩ := liveCell_some hrx
        exact ⟨h2, h3⟩
      have hctx_cell : lb.lanes.cells.val[tx.slot.val]? = some ctx ∧ ctx.state = .Reserved := by
        obtain ⟨_, h2, h3, _⟩ := liveCell_some hlive_tx.1
        exact ⟨h2, h3⟩
      have hne : rx.slot.val ≠ tx.slot.val := by
        intro heq
        rw [heq, hctx_cell.1] at hcrx_cell
        cases Option.some.inj hcrx_cell.1
        rw [hctx_cell.2] at hcrx_cell
        cases hcrx_cell.2
      have hrx_lt : rx.slot.val < S.val := by
        have := getElem?_lt hcrx_cell.1; rwa [array_len] at this
      have htx_lt : tx.slot.val < S.val := by
        have := getElem?_lt hctx_cell.1; rwa [array_len] at this
      have hrx_idx : (UScalar.cast .Usize rx.slot : Usize).val = rx.slot.val := cast_u32_usize _
      have htx_idx : (UScalar.cast .Usize tx.slot : Usize).val = tx.slot.val := cast_u32_usize _
      have htx_cap : (UScalar.cast .Usize ctx.capacity : Usize).val = ctx.capacity.val := cast_u32_usize _
      have hne_u : (UScalar.cast .Usize rx.slot : Usize) ≠ UScalar.cast .Usize tx.slot := by
        intro h; exact hne (by have := congrArg UScalar.val h; omega)
      have hrx_lt_S : ¬ (UScalar.cast .Usize rx.slot : Usize) ≥ S := by scalar_tac
      have htx_lt_S : ¬ (UScalar.cast .Usize tx.slot : Usize) ≥ S := by scalar_tac
      have hrx_inv := wf.2 rx.slot.val crx hcrx_cell.1
      have htx_inv := wf.2 tx.slot.val ctx hctx_cell.1
      obtain ⟨rxMeta, hslotMeta, hlen_rx, _⟩ := hrx_inv.2.1 (Or.inr hcrx_cell.2)
      have hpresent : lb.meta_present.val[rx.slot.val]? = some true ∧
          lb.metas.val[rx.slot.val]? = some rxMeta := by
        unfold slotMeta at hslotMeta
        cases hp : lb.meta_present.val[rx.slot.val]? with
        | none => simp [hp] at hslotMeta
        | some b =>
          cases b with
          | false => simp [hp] at hslotMeta
          | true =>
            cases hm : lb.metas.val[rx.slot.val]? with
            | none => simp [hp, hm] at hslotMeta
            | some m => simp [hp, hm] at hslotMeta; subst hslotMeta; exact ⟨rfl, rfl⟩
      obtain ⟨hpm_true, hmeta_at⟩ := hpresent
      have hcap_le : ctx.capacity.val ≤ B.val := htx_inv.1 (Or.inl hctx_cell.2)
      have hrx_meta_le : ∀ l, rxMeta.payload_len = some l → l.val ≤ B.val := by
        intro l hl
        have hcap_rx : crx.capacity.val ≤ B.val := hrx_inv.1 (Or.inr (Or.inr hcrx_cell.2))
        unfold metaLen at hlen_rx
        simp only [hl, Option.map_some, Option.getD_some] at hlen_rx
        omega
      have hslots_len : lb.slots.val.length = S.val := array_len lb.slots
      let rxSlot := lb.slots.val[rx.slot.val]'(by omega)
      let txSlot := lb.slots.val[tx.slot.val]'(by omega)
      have hrxSlot : lb.slots.val[rx.slot.val]? = some rxSlot := List.getElem?_eq_getElem (by omega)
      have htxSlot : lb.slots.val[tx.slot.val]? = some txSlot := List.getElem?_eq_getElem (by omega)
      have hrx_bytes_len : (Array.to_slice rxSlot.bytes).length = B.val := by
        simp [Array.to_slice, Slice.length]
      have htx_bytes_len : (Array.to_slice txSlot.bytes).length = B.val := by
        simp [Array.to_slice, Slice.length]
      have htx_le_B : (UScalar.cast .Usize ctx.capacity : Usize).val ≤ (Array.to_slice txSlot.bytes).length := by
        rw [htx_bytes_len, htx_cap]; exact hcap_le
      have hpm_slice : (Array.to_slice lb.meta_present).val[rx.slot.val]? = some true := by
        simpa [Array.to_slice] using hpm_true
      have hmeta_slice : (Array.to_slice lb.metas).val[rx.slot.val]? = some rxMeta := by
        simpa [Array.to_slice] using hmeta_at
      simp only [lease.RxLease.impl.slot, lease.TxReservation.impl.slot, lift, bind_ok,
        hne_u, ↓reduceIte, hrx_lt_S, htx_lt_S, slice_get_eq, hrx_idx, hpm_slice, hmeta_slice,
        frame_payload_len_spec, Array.to_slice_mut, uncurry_apply_pair]
      cases hpl : rxMeta.payload_len <;> (
        simp only [bind_ok, Option.isSome]
        have hrx_le_curr : (match rxMeta.payload_len with | none => 0 | some l => (UScalar.cast .Usize l : Usize).val) ≤
            (Array.to_slice rxSlot.bytes).length := by
          rw [hrx_bytes_len, hpl]
          first | exact Nat.zero_le _ | (dsimp; rw [cast_u32_usize]; exact hrx_meta_le _ hpl)
        simp only [hpl] at hrx_le_curr
        by_cases hlt : (UScalar.cast .Usize rx.slot : Usize) < UScalar.cast .Usize tx.slot
        · have hlt' : rx.slot.val < tx.slot.val := by scalar_tac
          have htx_le : (UScalar.cast .Usize tx.slot : Usize) ≤ (Array.to_slice lb.slots).length := by
            simp [Array.to_slice, Slice.length, hslots_len]; omega
          obtain ⟨⟨⟨lo, hi⟩, sback⟩, hsplit, hlo_len, hhi_len, hlo_val, hhi_val, _⟩ :=
            UpCoreStatusHex.ok_of_spec (core.slice.Slice.split_at_mut.spec (Array.to_slice lb.slots)
              (UScalar.cast .Usize tx.slot) htx_le)
          have hlo_get : lo.val[rx.slot.val]? = some rxSlot := by
            rw [List.getElem?_eq_getElem (by rw [hlo_val, List.length_take]; simp [Array.to_slice, hslots_len]; omega)]
            congr 1; simp [rxSlot, hlo_val, Array.to_slice, htx_idx]
          have hhi_get : hi.val[0]? = some txSlot := by
            rw [List.getElem?_eq_getElem (by rw [hhi_val, List.length_drop]; simp [Array.to_slice, hslots_len]; omega)]
            congr 1; simp [txSlot, hhi_val, Array.to_slice, htx_idx]
          simp only [hlt, ↓reduceIte, hsplit, bind_ok, uncurry_apply_pair,
            hlo_get, core.slice.Slice.get_mut, core.slice.index.Usize.get_mut,
            Slice.getElem?_Usize_eq, show (0#usize).val = 0 from rfl, hhi_get,
            core.slice.Slice.get, core.slice.index.SliceIndexRangeToUsizeSlice.get, hrx_le_curr,
            core.slice.index.SliceIndexRangeToUsizeSlice.get_mut, htx_le_B]
          refine ⟨_, _, rfl, hne, rxMeta, rxSlot, txSlot, _, _, hslotMeta, hrxSlot, htxSlot,
            by rw [hpl], ?_, ?_⟩
          · simp [Array.to_slice, htx_cap, List.slice]
          · simp [Array.to_slice, hpl, List.slice]
        · have hlt' : tx.slot.val < rx.slot.val := by scalar_tac
          have hrx_le : (UScalar.cast .Usize rx.slot : Usize) ≤ (Array.to_slice lb.slots).length := by
            simp [Array.to_slice, Slice.length, hslots_len]; omega
          obtain ⟨⟨⟨lo, hi⟩, sback⟩, hsplit, hlo_len, hhi_len, hlo_val, hhi_val, _⟩ :=
            UpCoreStatusHex.ok_of_spec (core.slice.Slice.split_at_mut.spec (Array.to_slice lb.slots)
              (UScalar.cast .Usize rx.slot) hrx_le)
          have hlo_get : lo.val[tx.slot.val]? = some txSlot := by
            rw [List.getElem?_eq_getElem (by rw [hlo_val, List.length_take]; simp [Array.to_slice, hslots_len]; omega)]
            congr 1; simp [txSlot, hlo_val, Array.to_slice, hrx_idx]
          have hhi_get : hi.val[0]? = some rxSlot := by
            rw [List.getElem?_eq_getElem (by rw [hhi_val, List.length_drop]; simp [Array.to_slice, hslots_len]; omega)]
            congr 1; simp [rxSlot, hhi_val, Array.to_slice, hrx_idx]
          simp only [hlt, ↓reduceIte, hsplit, bind_ok, uncurry_apply_pair, core.slice.Slice.get_mut,
            core.slice.index.Usize.get_mut, Slice.getElem?_Usize_eq, htx_idx, hlo_get,
            show (0#usize).val = 0 from rfl, hhi_get, core.slice.Slice.get,
            core.slice.index.SliceIndexRangeToUsizeSlice.get, hrx_le_curr,
            core.slice.index.SliceIndexRangeToUsizeSlice.get_mut, htx_le_B]
          refine ⟨_, _, rfl, hne, rxMeta, rxSlot, txSlot, _, _, hslotMeta, hrxSlot, htxSlot,
            by rw [hpl], ?_, ?_⟩
          · simp [Array.to_slice, htx_cap, List.slice]
          · simp [Array.to_slice, hpl, List.slice])

end UpCoreTransport
