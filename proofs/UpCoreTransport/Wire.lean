-- SPDX-License-Identifier: Apache-2.0
import UpCoreTransport.Frame

/-!
# `up_core::wire`: fail-closed framing, `NoEnvelope`, and codec/envelope composition

* `wire::fail_closed` turns an erroneous `OK` status in an error channel into `INTERNAL` and
  preserves every non-`OK` status, anchored to `UPProtocol.Basics.UCode`.
* `NoEnvelope` has zero header and trailer overhead, accepts only empty header/trailer buffers in
  `seal`, and returns the whole frame untouched in `verify`.
* `encode_framed` leaves `out` untouched when `out.len < header_len + trailer_len`
  (`RESOURCE_EXHAUSTED`), wipes all of `out` to zero bytes and fails closed on any codec refusal,
  over-reported body length (`INTERNAL`), or envelope seal refusal, and on success lays out
  `header ++ body[0..written] ++ trailer ++ zeros(out.len - total)` with `total = head + written + tail`.
* `decode_framed` rejects overhead overflow (`OUT_OF_RANGE`) and short frames (`INVALID_ARGUMENT`)
  before touching `verify` or `decode_into`, and fails closed on any `verify` or `decode_into` error.
* `encode_decode_framed_roundtrip` composes `encode_framed` and `decode_framed` for any
  length-preserving codec and envelope whose `verify` recovers the sealed body.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex

namespace UpCoreTransport

open UpCoreStatusHex.wire

/-! ## Fail-closed status normalization -/

theorem wire_fail_closed_spec (e : status.UStatusCode) :
    wire.fail_closed e = ok (refusalStatus e) ∧
      (refusalStatus e).raw ≠ 0#i32 ∧
      absI32 (refusalStatus (codeOf .Ok)).raw = Int32.ofNat (absUCode .Internal).toNat := by
  refine ⟨?_, refusal_nonzero e, ?_⟩
  · by_cases h : e.raw = 0#i32 <;>
      simp [wire.fail_closed, status.UStatusCode.impl.is_ok, status.UStatusCode.impl.INTERNAL,
        from_code_eq, refusalStatus, h]
  · simp only [refusalStatus, codeOf]; decide

/-! ## `NoEnvelope` -/

theorem no_envelope_clone_spec (e : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.CoreCloneClone.clone e = ok e := rfl

theorem no_envelope_eq_spec (a b : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.CoreCmpPartialEqNoEnvelope.eq a b = ok true := rfl

theorem no_envelope_ne_spec (a b : wire.NoEnvelope) :
    core.cmp.PartialEq.ne.trait_default wire.NoEnvelope.Insts.CoreCmpPartialEqNoEnvelope a b =
      ok false := by
  simp [core.cmp.PartialEq.ne.trait_default, core.cmp.PartialEq.ne.default, no_envelope_eq_spec]

theorem no_envelope_header_len_spec (e : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.header_len e = ok 0#usize := rfl

theorem no_envelope_trailer_len_spec (e : wire.NoEnvelope) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.trailer_len e = ok 0#usize := rfl

theorem no_envelope_verify_spec (e : wire.NoEnvelope) (f : Slice U8) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.verify e f = ok (.Ok f) := rfl

theorem no_envelope_seal_spec (e : wire.NoEnvelope) (header payload trailer : Slice U8) :
    wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.seal e header payload trailer =
      ok ((if header.val.isEmpty ∧ trailer.val.isEmpty then .Ok ()
           else .Err (codeOf .InvalidArgument)), header, trailer) := by
  unfold wire.NoEnvelope.Insts.Up_coreWireWireEnvelope.seal core.slice.Slice.is_empty
  cases hh : header.val <;> cases ht : trailer.val <;>
    simp [hh, ht, status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq]

/-! ## `encode_framed` and `decode_framed` -/

/-- Exact framing contract for a `WireCodec` and `WireEnvelope` whose slice operations preserve
buffer lengths (the invariant of Rust `&mut [u8]`). -/
def WirePairTotal {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E) (codec : C) (envelope : E) : Prop :=
  (∃ h, ei.header_len envelope = ok h) ∧
  (∃ t, ei.trailer_len envelope = ok t) ∧
  (∀ msg (buf : Slice U8),
    ∃ r buf', ci.encode codec msg buf = ok (r, buf') ∧ buf'.val.length = buf.val.length) ∧
  (∀ (hdr body trl : Slice U8),
    ∃ r hdr' trl', ei.«seal» envelope hdr body trl = ok (r, hdr', trl') ∧
      hdr'.val.length = hdr.val.length ∧ trl'.val.length = trl.val.length) ∧
  (∀ (f : Slice U8), ∃ r, ei.verify envelope f = ok r) ∧
  (∀ (payload : Slice U8) (out : M), ∃ r out', ci.decode_into codec payload out = ok (r, out'))

private theorem list_drop_take_append3 {α : Type} (a b c : List α) (n : Nat)
    (hn : n ≤ b.length) :
    ((a ++ b ++ c).take (a.length + n)).drop a.length = b.take n := by
  apply List.ext_getElem
  · simp [List.length_drop, List.length_take]; omega
  · intro i hi1 hi2
    have hi : i < n := by simp [List.length_take] at hi2; omega
    simp only [List.getElem_drop, List.getElem_take]
    rw [List.getElem_append_left (by simp; omega),
      List.getElem_append_right (by omega)]
    congr 1; omega

/-- `encode_framed`:
* If `out.len < head + tail`, leaves `out` untouched and returns `RESOURCE_EXHAUSTED`.
* Otherwise invokes `codec.encode` on `out[head .. out.len - tail]`.
  * On codec refusal: wipes all of `out` to zeros and fails closed (`refusalStatus`).
  * On `written > max_body`: wipes all of `out` to zeros and returns `INTERNAL`.
  * Otherwise invokes `envelope.seal` on `(header, body[0..written], trailer)` of lengths
    `(head, written, tail)`:
    * On seal refusal: wipes all of `out` to zeros and fails closed (`refusalStatus`).
    * On success: returns `total = head + written + tail`, places `header' ++ body[0..written] ++ trailer'`
      at the front of `out`, and zeroes every byte in `out[total..out.len]`. -/
theorem encode_framed_spec {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (msg : M) (out : Slice U8)
    (htot : WirePairTotal ci ei codec envelope) :
    ∃ r out' head tail,
      ei.header_len envelope = ok head ∧
      ei.trailer_len envelope = ok tail ∧
      wire.encode_framed ci ei codec envelope msg out = ok (r, out') ∧
      out'.val.length = out.val.length ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      if out.val.length < head.val + tail.val then
        r = .Err (codeOf .ResourceExhausted) ∧ out' = out
      else
        ∃ body_room rc body1,
          body_room.val = (out.val.take (out.val.length - tail.val)).drop head.val ∧
          body_room.val.length = out.val.length - head.val - tail.val ∧
          ci.encode codec msg body_room = ok (rc, body1) ∧
          match rc with
          | .Err code =>
            r = .Err (refusalStatus code) ∧ out'.val = List.replicate out.val.length 0#u8
          | .Ok written =>
            if out.val.length - head.val - tail.val < written.val then
              r = .Err (codeOf .Internal) ∧ out'.val = List.replicate out.val.length 0#u8
            else
              ∃ hdr body trl rs hdr1 trl1,
                hdr.val = out.val.take head.val ∧
                hdr.val.length = head.val ∧
                body.val = body1.val.take written.val ∧
                trl.val.length = tail.val ∧
                ei.«seal» envelope hdr body trl = ok (rs, hdr1, trl1) ∧
                match rs with
                | .Err code =>
                  r = .Err (refusalStatus code) ∧ out'.val = List.replicate out.val.length 0#u8
                | .Ok () =>
                  ∃ total, r = .Ok total ∧ total.val = head.val + written.val + tail.val ∧
                    out'.val = hdr1.val ++ body1.val.take written.val ++ trl1.val ++
                      List.replicate (out.val.length - total.val) 0#u8 := by
  obtain ⟨head, hhead⟩ := htot.1
  obtain ⟨tail, htail⟩ := htot.2.1
  have hsub := Usize.checked_sub_bv_spec (Slice.len out) tail
  have hout_len : (Slice.len out).val = out.val.length := Slice.len_val out
  cases hcs : Usize.checked_sub (Slice.len out) tail with
  | none =>
    rw [hcs] at hsub
    have hlt : out.val.length < tail.val := by rw [← hout_len]; exact hsub
    have hlt_sum : out.val.length < head.val + tail.val := by omega
    refine ⟨.Err (codeOf .ResourceExhausted), out, head, tail, hhead, htail,
      by simp [wire.encode_framed, hhead, htail, lift, hcs,
        status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
      rfl, (fun e he => by cases he; decide), ?_⟩
    simp [hlt_sum]
  | some payload_end =>
    rw [hcs] at hsub
    obtain ⟨htail_le, hpe_val, -⟩ := hsub
    have htail_le' : tail.val ≤ out.val.length := by rwa [hout_len] at htail_le
    have hpe_val' : payload_end.val = out.val.length - tail.val := by rwa [hout_len] at hpe_val
    by_cases hgt : head > payload_end
    · have hgt_val : payload_end.val < head.val := by scalar_tac
      have hlt_sum : out.val.length < head.val + tail.val := by omega
      refine ⟨.Err (codeOf .ResourceExhausted), out, head, tail, hhead, htail,
        by simp [wire.encode_framed, hhead, htail, lift, hcs, hgt_val,
          status.UStatusCode.impl.RESOURCE_EXHAUSTED, from_code_eq],
        rfl, (fun e he => by cases he; decide), ?_⟩
      simp [hlt_sum]
    · have hhead_le : head.val ≤ payload_end.val := by scalar_tac
      have hnot_gt_val : ¬ payload_end.val < head.val := by omega
      have hfit_sum : ¬ out.val.length < head.val + tail.val := by omega
      have hpe_le_out : payload_end ≤ out.length := by simp [Slice.length]; omega
      obtain ⟨⟨⟨prefix_and_body, trailing⟩, back0⟩, hsp0, hpb_len, htr_len, hpb_val, htr_val, hback0⟩ :=
        ok_of_spec (core.slice.Slice.split_at_mut.spec out payload_end hpe_le_out)
      have hhead_le_pb : head ≤ prefix_and_body.length := by
        simp [Slice.length, hpb_val, List.length_take]; omega
      obtain ⟨⟨⟨pref, body_room⟩, back1⟩, hsp1, hpr_len, hbr_len, hpr_val, hbr_val, hback1⟩ :=
        ok_of_spec (core.slice.Slice.split_at_mut.spec prefix_and_body head hhead_le_pb)
      have hbr_len_nat : body_room.val.length = out.val.length - head.val - tail.val := by
        rw [hbr_val, hpb_val, List.length_drop, List.length_take]; omega
      have hpr_val' : pref.val = out.val.take head.val := by
        rw [hpr_val, hpb_val, List.take_take, Nat.min_eq_left hhead_le]
      obtain ⟨rc, body1, henc, hbody1_len⟩ := htot.2.2.1 msg body_room
      have hbody1_len' : body1.length = prefix_and_body.length - head.val := by
        simpa [Slice.length] using hbody1_len.trans (by simpa [Slice.length] using hbr_len)
      obtain ⟨hpb1_val, hpb1_len⟩ := hback1 pref body1 hpr_len hbody1_len'
      set pb1 := back1 (pref, body1)
      have hpb1_len' : pb1.length = payload_end.val := by
        rw [hpb1_len, hpb_len]
      obtain ⟨hout1_val, hout1_len⟩ := hback0 pb1 trailing hpb1_len' htr_len
      set out1 := back0 (pb1, trailing)
      have hout1_len_nat : out1.val.length = out.val.length := by
        simpa [Slice.length] using hout1_len
      have hout1_bytes : out1.val = pref.val ++ body1.val ++ trailing.val := by
        rw [hout1_val, hpb1_val]
      cases rc with
      | Err code =>
        refine ⟨.Err (refusalStatus code),
          Slice.from (List.replicate out1.val.length 0#u8) (by simp), head, tail, hhead, htail,
          ?_, by simp [hout1_len_nat], (fun e he => by cases he; exact refusal_nonzero code), ?_⟩
        · unfold wire.encode_framed
          simp only [hhead, htail, lift, hcs, hgt, ↓reduceIte, uncurry_apply_pair,
            hsp0, hsp1, henc, bind_ok, slice_fill_u8_eq, (wire_fail_closed_spec code).1, pb1, out1]
        · simp only [hfit_sum, ↓reduceIte]
          exact ⟨body_room, .Err code, body1, by rw [hbr_val, hpb_val, hpe_val'], hbr_len_nat,
            henc, rfl, by simp [hout1_len_nat]⟩
      | Ok written =>
        have hmax_val : (Slice.len body_room).val = out.val.length - head.val - tail.val := by
          simpa [Slice.len_val] using hbr_len_nat
        by_cases hwr : written > Slice.len body_room
        · have hwr_gt : out.val.length - head.val - tail.val < written.val := by
            rw [← hmax_val]; scalar_tac
          refine ⟨.Err (codeOf .Internal),
            Slice.from (List.replicate out1.val.length 0#u8) (by simp), head, tail, hhead, htail,
            ?_, by simp [hout1_len_nat], (fun e he => by cases he; decide), ?_⟩
          · unfold wire.encode_framed
            simp only [hhead, htail, lift, hcs, hgt, ↓reduceIte, uncurry_apply_pair,
              hsp0, hsp1, henc, hwr, bind_ok, slice_fill_u8_eq,
              status.UStatusCode.impl.INTERNAL, from_code_eq, pb1, out1]
          · simp only [hfit_sum, ↓reduceIte]
            exact ⟨body_room, .Ok written, body1, by rw [hbr_val, hpb_val, hpe_val'], hbr_len_nat,
              henc, by simp [hwr_gt, hout1_len_nat]⟩
        · have hwr_le : written.val ≤ out.val.length - head.val - tail.val := by
            have : written.val ≤ (Slice.len body_room).val := by scalar_tac
            omega
          have hnot_gt : ¬ out.val.length - head.val - tail.val < written.val := by omega
          have hout_max : out.val.length ≤ Usize.max := slice_len_le_max out
          have hadd1 := Usize.checked_add_bv_spec head written
          cases hca1 : Usize.checked_add head written with
          | none =>
            rw [hca1] at hadd1; simp only at hadd1; omega
          | some body_end =>
            rw [hca1] at hadd1
            obtain ⟨_, hbe_val, _⟩ := hadd1
            have hbe_val' : body_end.val = head.val + written.val := by simpa using hbe_val
            have hadd2 := Usize.checked_add_bv_spec body_end tail
            cases hca2 : Usize.checked_add body_end tail with
            | none =>
              rw [hca2] at hadd2; simp only at hadd2; omega
            | some total =>
              rw [hca2] at hadd2
              obtain ⟨_, htot_val, _⟩ := hadd2
              have htot_val' : total.val = head.val + written.val + tail.val := by
                have : total.val = body_end.val + tail.val := by simpa using htot_val
                omega
              have htot_le_out1 : total ≤ out1.length := by
                simp [Slice.length, hout1_len_nat]; omega
              obtain ⟨⟨⟨used, rest⟩, back2⟩, hsp2, hused_len, hrest_len, hused_val, hrest_val, hback2⟩ :=
                ok_of_spec (core.slice.Slice.split_at_mut.spec out1 total htot_le_out1)
              let rest1 : Slice U8 := Slice.from (List.replicate rest.val.length 0#u8) (by simp)
              have hrest1_len : rest1.length = out1.length - total.val := by
                simp [rest1, Slice.length, hrest_val, List.length_drop, hout1_len_nat]
              have hbe_le_used : body_end ≤ used.length := by
                simp [Slice.length, hused_val, List.length_take, hout1_len_nat]; omega
              obtain ⟨⟨⟨before_tr, trailer⟩, back3⟩, hsp3, hbt_len, htrl_len, hbt_val, htrl_val, hback3⟩ :=
                ok_of_spec (core.slice.Slice.split_at_mut.spec used body_end hbe_le_used)
              have hhead_le_bt : head ≤ before_tr.length := by
                simp [Slice.length, hbt_val, List.length_take, hused_val, hout1_len_nat]; omega
              obtain ⟨⟨⟨header, body⟩, back4⟩, hsp4, hhdr_len, hbd_len, hhdr_val, hbd_val, hback4⟩ :=
                ok_of_spec (core.slice.Slice.split_at_mut.spec before_tr head hhead_le_bt)
              have hpr_len_nat : pref.val.length = head.val := by
                rw [hpr_val', List.length_take]; omega
              have hhdr_bytes : header.val = out.val.take head.val := by
                rw [hhdr_val, hbt_val, hused_val, List.take_take, List.take_take,
                  Nat.min_eq_left (by omega), Nat.min_eq_left (by omega), hout1_bytes,
                  List.append_assoc, List.take_append_of_le_length (by omega),
                  List.take_of_length_le (by omega), hpr_val']
              have hhdr_len_nat : header.val.length = head.val := by
                rw [hhdr_bytes, List.length_take]; omega
              have htrl_len_nat : trailer.val.length = tail.val := by
                simpa [Slice.length, hused_len, hbe_val', htot_val'] using htrl_len
              have hbody_bytes : body.val = body1.val.take written.val := by
                rw [hbd_val, hbt_val, hused_val, List.take_take, Nat.min_eq_left (by omega),
                  hout1_bytes, hbe_val', ← hpr_len_nat]
                exact list_drop_take_append3 pref.val body1.val trailing.val written.val (by omega)
              obtain ⟨rs, hdr1, trl1, hseal, hhdr1_len, htrl1_len⟩ :=
                htot.2.2.2.1 header body trailer
              have hhdr1_len' : hdr1.length = head.val := by
                simpa [Slice.length] using hhdr1_len.trans (by simpa [Slice.length] using hhdr_len)
              have htrl1_len' : trl1.length = used.length - body_end.val := by
                simpa [Slice.length] using htrl1_len.trans (by simpa [Slice.length] using htrl_len)
              obtain ⟨hbt1_val, hbt1_len⟩ := hback4 hdr1 body hhdr1_len' hbd_len
              set bt1 := back4 (hdr1, body)
              have hbt1_len' : bt1.length = body_end.val := by rw [hbt1_len, hbt_len]
              obtain ⟨hused1_val, hused1_len⟩ := hback3 bt1 trl1 hbt1_len' htrl1_len'
              set used1 := back3 (bt1, trl1)
              have hused1_len' : used1.length = total.val := by rw [hused1_len, hused_len]
              obtain ⟨hout2_val, hout2_len⟩ := hback2 used1 rest1 hused1_len' hrest1_len
              set out2 := back2 (used1, rest1)
              have hout2_len_nat : out2.val.length = out.val.length := by
                simpa [Slice.length, hout1_len_nat] using hout2_len
              cases rs with
              | Ok u =>
                cases u
                refine ⟨.Ok total, out2, head, tail, hhead, htail, ?_, hout2_len_nat,
                  (fun _ h => by cases h), ?_⟩
                · unfold wire.encode_framed
                  simp only [hhead, htail, lift, hcs, hgt, ↓reduceIte, uncurry_apply_pair,
                    hsp0, hsp1, henc, hwr, hca1, hca2, hsp2, slice_fill_u8_eq, hsp3, hsp4,
                    hseal, bind_ok, pb1, out1, rest1, bt1, used1, out2]
                · simp only [hfit_sum, ↓reduceIte]
                  refine ⟨body_room, .Ok written, body1, by rw [hbr_val, hpb_val, hpe_val'],
                    hbr_len_nat, henc, ?_⟩
                  simp only [hnot_gt, ↓reduceIte]
                  refine ⟨header, body, trailer, .Ok (), hdr1, trl1, hhdr_bytes, hhdr_len_nat,
                    hbody_bytes, htrl_len_nat, hseal, total, rfl, htot_val', ?_⟩
                  rw [hout2_val, hused1_val, hbt1_val, hbody_bytes]
                  simp [rest1, hrest_val, hout1_len_nat, List.append_assoc]
              | Err code =>
                refine ⟨.Err (refusalStatus code),
                  Slice.from (List.replicate out2.val.length 0#u8) (by simp), head, tail,
                  hhead, htail, ?_, by simp [hout2_len_nat],
                  (fun e he => by cases he; exact refusal_nonzero code), ?_⟩
                · unfold wire.encode_framed
                  simp only [hhead, htail, lift, hcs, hgt, ↓reduceIte, uncurry_apply_pair,
                    hsp0, hsp1, henc, hwr, hca1, hca2, hsp2, slice_fill_u8_eq, hsp3, hsp4,
                    hseal, bind_ok, (wire_fail_closed_spec code).1,
                    pb1, out1, rest1, bt1, used1, out2]
                · simp only [hfit_sum, ↓reduceIte]
                  refine ⟨body_room, .Ok written, body1, by rw [hbr_val, hpb_val, hpe_val'],
                    hbr_len_nat, henc, ?_⟩
                  simp only [hnot_gt, ↓reduceIte]
                  refine ⟨header, body, trailer, .Err code, hdr1, trl1, hhdr_bytes, hhdr_len_nat,
                    hbody_bytes, htrl_len_nat, hseal, rfl, by simp [hout2_len_nat]⟩

/-- `decode_framed`:
* If `head + tail` overflows `Usize`, returns `OUT_OF_RANGE` with `out` untouched.
* If `frame.len < head + tail`, returns `INVALID_ARGUMENT` before `verify` with `out` untouched.
* Otherwise calls `envelope.verify frame`, failing closed on error (`out` untouched), and then
  `codec.decode_into payload out`, failing closed on error. -/
theorem decode_framed_spec {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (f : Slice U8) (out : M)
    (htot : WirePairTotal ci ei codec envelope) :
    ∃ r out' head tail,
      ei.header_len envelope = ok head ∧
      ei.trailer_len envelope = ok tail ∧
      wire.decode_framed ci ei codec envelope f out = ok (r, out') ∧
      (∀ e, r = .Err e → e.raw ≠ 0#i32) ∧
      if Usize.max < head.val + tail.val then
        r = .Err (codeOf .OutOfRange) ∧ out' = out
      else if f.val.length < head.val + tail.val then
        r = .Err (codeOf .InvalidArgument) ∧ out' = out
      else
        ∃ rv, ei.verify envelope f = ok rv ∧
          match rv with
          | .Err code => r = .Err (refusalStatus code) ∧ out' = out
          | .Ok payload =>
            ∃ rd, ci.decode_into codec payload out = ok (rd, out') ∧
              match rd with
              | .Ok () => r = .Ok ()
              | .Err code => r = .Err (refusalStatus code) := by
  obtain ⟨head, hhead⟩ := htot.1
  obtain ⟨tail, htail⟩ := htot.2.1
  have hadd := Usize.checked_add_bv_spec head tail
  cases hca : Usize.checked_add head tail with
  | none =>
    rw [hca] at hadd; simp only at hadd
    have hov : Usize.max < head.val + tail.val := by scalar_tac
    refine ⟨.Err (codeOf .OutOfRange), out, head, tail, hhead, htail,
      by simp [wire.decode_framed, hhead, htail, lift, hca,
        status.UStatusCode.impl.OUT_OF_RANGE, from_code_eq],
      (fun e he => by cases he; decide), ?_⟩
    simp [hov]
  | some overhead =>
    rw [hca] at hadd
    obtain ⟨_, hov_val, _⟩ := hadd
    have hov_eq : overhead.val = head.val + tail.val := by simpa using hov_val
    have hno_ov : ¬ Usize.max < head.val + tail.val := by scalar_tac
    by_cases hshort : Slice.len f < overhead
    · have hshort_nat : f.val.length < head.val + tail.val := by
        have := Slice.len_val f; scalar_tac
      have hshort_ov : f.val.length < overhead.val := by omega
      refine ⟨.Err (codeOf .InvalidArgument), out, head, tail, hhead, htail,
        by unfold wire.decode_framed; simp only [hhead, htail, lift, hca, hshort, ↓reduceIte,
          status.UStatusCode.impl.INVALID_ARGUMENT, from_code_eq, bind_ok],
        (fun e he => by cases he; decide), ?_⟩
      simp [hno_ov, hshort_nat]
    · have hge_nat : ¬ f.val.length < head.val + tail.val := by
        have := Slice.len_val f; scalar_tac
      obtain ⟨rv, hrv⟩ := htot.2.2.2.2.1 f
      cases rv with
      | Err code =>
        refine ⟨.Err (refusalStatus code), out, head, tail, hhead, htail,
          by unfold wire.decode_framed; simp only [hhead, htail, lift, hca, hshort, ↓reduceIte,
            hrv, (wire_fail_closed_spec code).1, bind_ok],
          (fun e he => by cases he; exact refusal_nonzero code), ?_⟩
        simp only [hno_ov, hge_nat, ↓reduceIte]
        exact ⟨.Err code, hrv, rfl, trivial⟩
      | Ok payload =>
        obtain ⟨rd, out1, hrd⟩ := htot.2.2.2.2.2 payload out
        cases rd with
        | Ok u =>
          cases u
          refine ⟨.Ok (), out1, head, tail, hhead, htail,
            by unfold wire.decode_framed; simp only [hhead, htail, lift, hca, hshort, ↓reduceIte,
              hrv, hrd, bind_ok, uncurry_apply_pair],
            (fun _ h => by cases h), ?_⟩
          simp only [hno_ov, hge_nat, ↓reduceIte]
          exact ⟨.Ok payload, hrv, .Ok (), hrd, trivial⟩
        | Err code =>
          refine ⟨.Err (refusalStatus code), out1, head, tail, hhead, htail,
            by unfold wire.decode_framed; simp only [hhead, htail, lift, hca, hshort, ↓reduceIte,
              hrv, hrd, (wire_fail_closed_spec code).1, bind_ok, uncurry_apply_pair],
            (fun e he => by cases he; exact refusal_nonzero code), ?_⟩
          simp only [hno_ov, hge_nat, ↓reduceIte]
          exact ⟨.Ok payload, hrv, .Err code, hrd, rfl⟩

/-- `NoEnvelope` pairs cleanly with any length-preserving total `WireCodec`. -/
theorem wire_pair_no_envelope {C M : Type} (ci : wire.WireCodec C M) (codec : C)
    (henc : ∀ msg (buf : Slice U8),
      ∃ r buf', ci.encode codec msg buf = ok (r, buf') ∧ buf'.val.length = buf.val.length)
    (hdec : ∀ (payload : Slice U8) (out : M), ∃ r out', ci.decode_into codec payload out = ok (r, out')) :
    WirePairTotal ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec () :=
  ⟨⟨0#usize, rfl⟩, ⟨0#usize, rfl⟩, henc,
    fun hdr body trl => ⟨_, hdr, trl, no_envelope_seal_spec () hdr body trl, rfl, rfl⟩,
    fun f => ⟨.Ok f, rfl⟩, hdec⟩

/-- `encode_framed` with `NoEnvelope` passes the entire buffer to `codec.encode`, succeeds on exact
fit (including `out.len = 0`), zeroes trailing bytes, and wipes the whole buffer on any failure. -/
theorem encode_framed_no_envelope_spec {C M : Type} (ci : wire.WireCodec C M)
    (codec : C) (msg : M) (out : Slice U8)
    (htot : WirePairTotal ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec ()) :
    ∃ r out' rc body1,
      ci.encode codec msg out = ok (rc, body1) ∧
      wire.encode_framed ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec () msg out =
        ok (r, out') ∧
      out'.val.length = out.val.length ∧
      match rc with
      | .Err code =>
        r = .Err (refusalStatus code) ∧ out'.val = List.replicate out.val.length 0#u8
      | .Ok written =>
        if out.val.length < written.val then
          r = .Err (codeOf .Internal) ∧ out'.val = List.replicate out.val.length 0#u8
        else
          r = .Ok written ∧
            out'.val = body1.val.take written.val ++ List.replicate (out.val.length - written.val) 0#u8 := by
  obtain ⟨r, out', head, tail, hhead, htail, hcall, hlen, -, hpost⟩ :=
    encode_framed_spec ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec () msg out htot
  have hh : head = 0#usize := by
    change ok 0#usize = ok head at hhead
    simp only [ok.injEq] at hhead; exact hhead.symm
  have ht : tail = 0#usize := by
    change ok 0#usize = ok tail at htail
    simp only [ok.injEq] at htail; exact htail.symm
  subst hh; subst ht
  simp only [show (0#usize).val = 0 from rfl, Nat.add_zero, Nat.not_lt_zero, ↓reduceIte,
    Nat.sub_zero, List.take_length, List.drop_zero] at hpost
  obtain ⟨body_room, rc, body1, hbr, -, henc, hrc⟩ := hpost
  have hbr_eq : body_room = out := by apply Slice.ext; exact hbr
  rw [hbr_eq] at henc
  refine ⟨r, out', rc, body1, henc, hcall, hlen, ?_⟩
  cases rc with
  | Err code => exact hrc
  | Ok written =>
    by_cases hw : out.val.length < written.val
    · simpa [hw] using hrc
    · simp only [hw, ↓reduceIte] at hrc ⊢
      obtain ⟨hdr, body, trl, rs, hdr1, trl1, -, hhl, -, htl, hseal, hrs⟩ := hrc
      rw [no_envelope_seal_spec] at hseal
      have he1 : hdr.val.isEmpty = true := List.isEmpty_iff_length_eq_zero.mpr hhl
      have he2 : trl.val.isEmpty = true := List.isEmpty_iff_length_eq_zero.mpr htl
      simp only [he1, he2, and_self, ↓reduceIte, ok.injEq, Prod.mk.injEq] at hseal
      obtain ⟨rfl, rfl, rfl⟩ := hseal
      obtain ⟨total, rfl, htv, hout'⟩ := hrs
      have hteq : total = written := UScalar.eq_of_val_eq (by omega)
      subst hteq
      have hhdr_nil : hdr.val = [] := List.eq_nil_of_length_eq_zero hhl
      have htrl_nil : trl.val = [] := List.eq_nil_of_length_eq_zero htl
      refine ⟨rfl, ?_⟩
      simpa [hhdr_nil, htrl_nil] using hout'

/-- `decode_framed` with `NoEnvelope` forwards any frame (including empty 0-byte frames) directly
to `codec.decode_into` and fails closed on codec error. -/
theorem decode_framed_no_envelope_spec {C M : Type} (ci : wire.WireCodec C M)
    (codec : C) (f : Slice U8) (out : M)
    (htot : WirePairTotal ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec ()) :
    ∃ r out' rd,
      ci.decode_into codec f out = ok (rd, out') ∧
      wire.decode_framed ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec () f out =
        ok (r, out') ∧
      match rd with
      | .Ok () => r = .Ok ()
      | .Err code => r = .Err (refusalStatus code) := by
  obtain ⟨r, out', head, tail, hhead, htail, hcall, -, hpost⟩ :=
    decode_framed_spec ci wire.NoEnvelope.Insts.Up_coreWireWireEnvelope codec () f out htot
  have hh : head = 0#usize := by
    change ok 0#usize = ok head at hhead
    simp only [ok.injEq] at hhead; exact hhead.symm
  have ht : tail = 0#usize := by
    change ok 0#usize = ok tail at htail
    simp only [ok.injEq] at htail; exact htail.symm
  subst hh; subst ht
  simp only [show (0#usize).val = 0 from rfl, Nat.add_zero, Nat.not_lt_zero, ↓reduceIte] at hpost
  obtain ⟨rv, hrv, hrd⟩ := hpost
  have hrv_eq : rv = .Ok f := by
    change ok (.Ok f) = ok rv at hrv
    simp only [ok.injEq] at hrv; exact hrv.symm
  subst hrv_eq
  obtain ⟨rd, hd, hres⟩ := hrd
  exact ⟨r, out', rd, hd, hcall, hres⟩

/-- Framed round-trip: if `encode_framed` succeeds with `total` bytes and `verify` recovers the
sealed body slice from the `total`-byte frame while `decode_into` decodes that body back to `msg`,
then `decode_framed` on the `total`-byte frame succeeds and recovers `msg`. -/
theorem encode_decode_framed_roundtrip {C E M : Type}
    (ci : wire.WireCodec C M) (ei : wire.WireEnvelope E)
    (codec : C) (envelope : E) (msg init : M) (out : Slice U8)
    (htot : WirePairTotal ci ei codec envelope)
    {total : Usize} {out' : Slice U8}
    (henc : wire.encode_framed ci ei codec envelope msg out = ok (.Ok total, out'))
    (hverify : ∀ (head tail : Usize) (hdr1 body trl1 : Slice U8) (frameSlice : Slice U8),
      ei.header_len envelope = ok head → ei.trailer_len envelope = ok tail →
      hdr1.val.length = head.val → trl1.val.length = tail.val →
      (∃ hdr trl, hdr.val.length = head.val ∧ trl.val.length = tail.val ∧
        ei.«seal» envelope hdr body trl = ok (.Ok (), hdr1, trl1)) →
      frameSlice.val = hdr1.val ++ body.val ++ trl1.val →
      ei.verify envelope frameSlice = ok (.Ok body))
    (hdecode : ∀ (body : Slice U8),
      (∃ body_room body1 written,
        body_room.val.length ≤ out.val.length ∧
        ci.encode codec msg body_room = ok (.Ok written, body1) ∧
        body.val = body1.val.take written.val) →
      ci.decode_into codec body init = ok (.Ok (), msg)) :
    ∃ (frameSlice : Slice U8),
      frameSlice.val = out'.val.take total.val ∧
      wire.decode_framed ci ei codec envelope frameSlice init = ok (.Ok (), msg) := by
  obtain ⟨r, out2, head, tail, hhead, htail, hcall, hlen, -, hpost⟩ :=
    encode_framed_spec ci ei codec envelope msg out htot
  rw [henc] at hcall; simp only [ok.injEq, Prod.mk.injEq] at hcall
  obtain ⟨rfl, rfl⟩ := hcall
  by_cases hlt : out.val.length < head.val + tail.val
  · simp [hlt] at hpost
  · simp only [hlt, ↓reduceIte] at hpost
    obtain ⟨body_room, rc, body1, -, hbr_len, henc_c, hrc⟩ := hpost
    cases rc with
    | Err _ => cases hrc.1
    | Ok written =>
      by_cases hwr : out.val.length - head.val - tail.val < written.val
      · simp [hwr] at hrc
      · simp only [hwr, ↓reduceIte] at hrc
        obtain ⟨hdr, body, trl, rs, hdr1, trl1, -, hhl, hbd, htl, hseal, hrs⟩ := hrc
        cases rs with
        | Err _ => cases hrs.1
        | Ok u =>
          cases u
          obtain ⟨total2, hteq, htv, hout'⟩ := hrs
          cases hteq
          have htot_le : total.val ≤ out.val.length := by omega
          let frameSlice : Slice U8 := Slice.from (out'.val.take total.val)
            (by rw [List.length_take, hlen]; exact Nat.le_trans (Nat.min_le_right _ _) (slice_len_le_max out))
          have hhdr1_len : hdr1.val.length = head.val := by
            obtain ⟨_, _, _, hs', hl1, _⟩ := htot.2.2.2.1 hdr body trl
            rw [hseal] at hs'; simp only [ok.injEq, Prod.mk.injEq] at hs'
            obtain ⟨_, rfl, _⟩ := hs'; omega
          have htrl1_len : trl1.val.length = tail.val := by
            obtain ⟨_, _, _, hs', _, hl2⟩ := htot.2.2.2.1 hdr body trl
            rw [hseal] at hs'; simp only [ok.injEq, Prod.mk.injEq] at hs'
            obtain ⟨_, _, rfl⟩ := hs'; omega
          have hbd_len : body.val.length = written.val := by
            obtain ⟨_, _, he', hbl⟩ := htot.2.2.1 msg body_room
            rw [henc_c] at he'; simp only [ok.injEq, Prod.mk.injEq] at he'
            obtain ⟨_, rfl⟩ := he'
            rw [hbd, List.length_take]; omega
          have hframe_eq : frameSlice.val = hdr1.val ++ body.val ++ trl1.val := by
            simp only [frameSlice, Slice.from_val]
            rw [hout', hbd, List.take_append_of_le_length (by
              simp [List.length_append, hhdr1_len, htrl1_len, ← hbd, hbd_len]; omega),
              List.take_of_length_le (by
                simp [List.length_append, hhdr1_len, htrl1_len, ← hbd, hbd_len]; omega)]
          have hflen : frameSlice.val.length = total.val := by
            rw [hframe_eq]; simp [List.length_append, hhdr1_len, htrl1_len, hbd_len]; omega
          obtain ⟨rd, outd, head2, tail2, hh2, ht2, hdec_call, -, hdpost⟩ :=
            decode_framed_spec ci ei codec envelope frameSlice init htot
          rw [hhead] at hh2; simp only [ok.injEq] at hh2; subst hh2
          rw [htail] at ht2; simp only [ok.injEq] at ht2; subst ht2
          have hout_max : out.val.length ≤ Usize.max := slice_len_le_max out
          have hno_ov : ¬ Usize.max < head.val + tail.val := by omega
          have hno_short : ¬ frameSlice.val.length < head.val + tail.val := by omega
          simp only [hno_ov, hno_short, ↓reduceIte] at hdpost
          obtain ⟨rv, hrv, hdec_post⟩ := hdpost
          rw [hverify head tail hdr1 body trl1 frameSlice hhead htail hhdr1_len htrl1_len
            ⟨hdr, trl, hhl, htl, hseal⟩ hframe_eq] at hrv
          simp only [ok.injEq] at hrv; subst hrv
          obtain ⟨rd2, hrd2, hres2⟩ := hdec_post
          have hdec_ok := hdecode body ⟨body_room, body1, written, by omega, henc_c, hbd⟩
          rw [hdec_ok] at hrd2; simp only [ok.injEq, Prod.mk.injEq] at hrd2
          obtain ⟨rfl, rfl⟩ := hrd2
          subst hres2
          exact ⟨frameSlice, by simp [frameSlice], hdec_call⟩

end UpCoreTransport
