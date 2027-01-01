-- SPDX-License-Identifier: Apache-2.0
import UpCore.Funs
import UPProtocol.Proof.Platform.AeneasBridge

/-!
# Shared refinement vocabulary

`ok_of_spec` turns Aeneas's total-correctness triple `m ⦃ r => P r ⦄` into the plain statement
`∃ r, m = ok r ∧ P r`: the extracted Rust function terminates without panic, overflow or
divergence, and its result satisfies `P`.
-/

open Aeneas Aeneas.Std Result

namespace UpCoreStatusHex

theorem ok_of_spec {α} {m : Result α} {p : α → Prop} (h : WP.spec m p) : ∃ r, m = ok r ∧ p r := by
  revert h
  refine Result.cases (motive := fun m => WP.spec m p → ∃ r, m = ok r ∧ p r) m ?_ ?_ ?_
  · intro r h; exact ⟨r, rfl, by simpa using h⟩
  · intro i k h; simp at h
  · intro h; simp at h

/-- Rust `&[u8]` as the spec's `Bytes` (`List UInt8`). -/
def absBytes (s : Slice U8) : List UInt8 := s.val.map fun x => UInt8.ofNat x.val

/-- ASCII text: each byte is the character with that code point. -/
def absChars (s : List U8) : List Char := s.map fun x => Char.ofNat x.val

/-- The successful value of a Rust `Result`, forgetting the error. -/
def okValue {α ε} : core.result.Result α ε → Option α
  | .Ok a => some a
  | .Err _ => none

/-- The error of a Rust `Result`, forgetting the successful value. -/
def errValue {α ε} : core.result.Result α ε → Option ε
  | .Ok _ => none
  | .Err e => some e

@[simp] theorem okValue_ok {α ε} (a : α) : okValue (core.result.Result.Ok a : core.result.Result α ε) = some a := rfl
@[simp] theorem okValue_err {α ε} (e : ε) : okValue (core.result.Result.Err e : core.result.Result α ε) = none := rfl
@[simp] theorem errValue_ok {α ε} (a : α) : errValue (core.result.Result.Ok a : core.result.Result α ε) = none := rfl
@[simp] theorem errValue_err {α ε} (e : ε) : errValue (core.result.Result.Err e : core.result.Result α ε) = some e := rfl

@[simp] theorem absBytes_length (s : Slice U8) : (absBytes s).length = s.length := by
  simp [absBytes, Slice.length]

theorem u8_ofNat_inj {a b : U8} (h : UInt8.ofNat a.val = UInt8.ofNat b.val) : a = b := by
  have ha := a.hBounds
  have hb := b.hBounds
  have h1 : (UInt8.ofNat a.val).toNat = (UInt8.ofNat b.val).toNat := by rw [h]
  simp only [UInt8.toNat_ofNat'] at h1
  simp only [UScalarTy.U8_numBits_eq] at ha hb
  apply UScalar.eq_of_val_eq
  have : (2 : Nat) ^ 8 = 256 := by norm_num
  rw [this] at ha hb
  omega

theorem map_u8_inj {l1 l2 : List U8}
    (h : l1.map (fun x => UInt8.ofNat x.val) = l2.map (fun x => UInt8.ofNat x.val)) : l1 = l2 := by
  induction l1 generalizing l2 with
  | nil => cases l2 <;> simp_all
  | cons a t ih =>
    cases l2 with
    | nil => simp at h
    | cons b u =>
      simp only [List.map_cons, List.cons.injEq] at h
      rw [u8_ofNat_inj h.1, ih h.2]

theorem absBytes_inj {a b : Slice U8} (h : absBytes a = absBytes b) : a = b := by
  apply Slice.ext
  exact map_u8_inj h

theorem u64_size : U64.size = 2 ^ 64 := by rw [U64.size_def, U64.numBits_def]; rfl
theorem u32_size : U32.size = 2 ^ 32 := by rw [U32.size_def, U32.numBits_def]; rfl
theorem u16_size : U16.size = 2 ^ 16 := by rw [U16.size_def, U16.numBits_def]; rfl
theorem u8_size : U8.size = 2 ^ 8 := by rw [U8.size_def, U8.numBits_def]; rfl

open UPProtocol.Platform

/-- Select a width from the extracted scalar parameter, without assuming the build host. -/
theorem realized_width : ∃ w : WordWidth, UScalarTy.Usize.numBits = w.bits := by
  rw [UScalarTy.Usize_numBits_eq]
  rcases System.Platform.numBits_eq with h | h
  · exact ⟨.bits32, h⟩
  · exact ⟨.bits64, h⟩

theorem usize_size_ge : 2 ^ 32 ≤ UScalar.size .Usize := by
  obtain ⟨w, hw⟩ := realized_width
  rw [UScalar.size_def, hw]
  exact UPProtocol.Proof.Platform.AeneasBridge.usize_size_ge w

theorem usize_max_eq : Usize.max + 1 = UScalar.size .Usize := by
  obtain ⟨w, hw⟩ := realized_width
  rw [Usize.max_def, Usize.numBits_def, UScalar.size_def, hw]
  exact UPProtocol.Proof.Platform.AeneasBridge.usize_max_eq w

/-- A bounded wrapping sum agrees with its mathematical value. -/
theorem usize_wadd (a b : Usize) (h : a.val + b.val ≤ Usize.max) :
    (core.num.Usize.wrapping_add a b).val = a.val + b.val := by
  obtain ⟨w, hw⟩ := realized_width
  rw [core.num.Usize.wrapping_add_val_eq, UScalar.size_def, hw]
  rw [Usize.max_def, Usize.numBits_def, hw] at h
  exact UPProtocol.Proof.Platform.AeneasBridge.usize_wadd w h

theorem slice_len_le_max {α : Type} (s : Slice α) : s.length ≤ Usize.max := by
  obtain ⟨w, hw⟩ := realized_width
  have h : s.val.length < UScalar.size .Usize := by
    rw [← usize_max_eq]
    exact Nat.lt_succ_of_le s.property
  rw [UScalar.size_def, hw] at h
  rw [Usize.max_def, Usize.numBits_def, hw]
  exact UPProtocol.Proof.Platform.AeneasBridge.slice_len_le_max w s.val h

@[simp] theorem cast_u32_usize (x : U32) : (UScalar.cast .Usize x).val = x.val := by
  apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp

theorem cast_usize_u32 (x : Usize) (h : x.val ≤ 4294967295) :
    (UScalar.cast .U32 x).val = x.val := by
  rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by simp; omega)

/-- Exact specification of `platform::usize_to_u32`. -/
theorem usize_to_u32_eq (n : Usize) :
    platform.usize_to_u32 n =
      ok (if n ≤ 4294967295#usize then some (UScalar.cast .U32 n) else none) := by
  unfold platform.usize_to_u32
  by_cases h : n ≤ 4294967295#usize <;> simp [h, lift]

theorem usize_to_u32_of_le (n : Usize) (h : n.val ≤ 4294967295) :
    platform.usize_to_u32 n = ok (some (UScalar.cast .U32 n)) := by
  rw [usize_to_u32_eq]
  have h' : n ≤ 4294967295#usize := by scalar_tac
  simp [h']

theorem usize_to_u32_of_gt (n : Usize) (h : 4294967295 < n.val) :
    platform.usize_to_u32 n = ok none := by
  rw [usize_to_u32_eq]
  have h' : ¬ n ≤ 4294967295#usize := by scalar_tac
  simp [h']

/-- The `k`-th little-endian byte of a natural number as a `U8`. -/
def leOctet (n k : Nat) : U8 := UScalar.mk (BitVec.ofNat 8 (n / 256 ^ k))

@[simp] theorem leOctet_val (n k : Nat) : (leOctet n k).val = (n / 256 ^ k) % 256 := by
  simp [leOctet, UScalar.val]

private theorem fromLEBytes_u8_cons (b : U8) (bs : List U8) :
    (BitVec.fromLEBytes (b.bv :: bs.map U8.bv)).toNat =
      b.val + 256 * (BitVec.fromLEBytes (bs.map U8.bv)).toNat := by
  have hr := (BitVec.fromLEBytes (bs.map U8.bv)).isLt
  simp only [List.length_map] at hr
  rw [BitVec.fromLEBytes]
  simp only [BitVec.toNat_or, BitVec.toNat_setWidth, BitVec.toNat_shiftLeft, List.length_cons,
    List.length_map]
  have hx : b.bv.toNat < 2 ^ 8 := b.bv.isLt
  set v := (BitVec.fromLEBytes (List.map U8.bv bs)).toNat
  set P := (2 : Nat) ^ (8 * bs.length)
  have hpow : (2 : Nat) ^ (8 * (bs.length + 1)) = P * 256 := by
    rw [Nat.mul_succ, Nat.pow_add]
  rw [hpow]
  have hP1 : 1 ≤ P := Nat.one_le_two_pow
  have h1 : b.bv.toNat % (P * 256) = b.bv.toNat := Nat.mod_eq_of_lt (by nlinarith)
  have h2 : v % (P * 256) = v := Nat.mod_eq_of_lt (by nlinarith)
  have h3 : (v <<< 8) % (P * 256) = v * 256 := by
    rw [Nat.shiftLeft_eq]; exact Nat.mod_eq_of_lt (by nlinarith)
  rw [h1, h2, h3, Nat.lor_comm, show v * 256 = 2 ^ 8 * v by ring,
    ← Nat.two_pow_add_eq_or_of_lt hx]
  change 256 * v + b.val = b.val + 256 * v
  omega

theorem u16_from_le_bytes_val (b0 b1 : U8) :
    (core.num.U16.from_le_bytes (Array.make 2#usize [b0, b1])).val = b0.val + 256 * b1.val := by
  have h1 := fromLEBytes_u8_cons b0 [b1]
  have h2 := fromLEBytes_u8_cons b1 []
  change (BitVec.fromLEBytes ([b0, b1].map U8.bv)).toNat = b0.val + 256 * b1.val
  rw [List.map_cons, h1, List.map_cons, h2]
  change b0.val + 256 * (b1.val + 256 * 0) = b0.val + 256 * b1.val
  omega

theorem u32_from_le_bytes_val (b0 b1 b2 b3 : U8) :
    (core.num.U32.from_le_bytes (Array.make 4#usize [b0, b1, b2, b3])).val =
      b0.val + 256 * b1.val + 65536 * b2.val + 16777216 * b3.val := by
  have h1 := fromLEBytes_u8_cons b0 [b1, b2, b3]
  have h2 := fromLEBytes_u8_cons b1 [b2, b3]
  have h3 := fromLEBytes_u8_cons b2 [b3]
  have h4 := fromLEBytes_u8_cons b3 []
  change (BitVec.fromLEBytes ([b0, b1, b2, b3].map U8.bv)).toNat =
    b0.val + 256 * b1.val + 65536 * b2.val + 16777216 * b3.val
  rw [List.map_cons, h1, List.map_cons, h2, List.map_cons, h3, List.map_cons, h4]
  change b0.val + 256 * (b1.val + 256 * (b2.val + 256 * (b3.val + 256 * 0))) =
    b0.val + 256 * b1.val + 65536 * b2.val + 16777216 * b3.val
  omega

private theorem bitvec_toLEBytes_getElem? :
    ∀ (k : Nat) {w : Nat} (bv : BitVec w), 8 * (k + 1) ≤ w →
      (BitVec.toLEBytes bv)[k]? = some (BitVec.ofNat 8 (bv.toNat / 256 ^ k))
  | 0, w, bv, hw => by
    rw [BitVec.toLEBytes, ite_eq_left_of_eq_true _ _ (eq_true (by omega))]
    simp only [List.getElem?_cons_zero, Option.some.injEq]
    apply BitVec.eq_of_toNat_eq
    simp [BitVec.toNat_setWidth]
  | k + 1, w, bv, hw => by
    rw [BitVec.toLEBytes, ite_eq_left_of_eq_true _ _ (eq_true (by omega))]
    simp only [List.getElem?_cons_succ]
    rw [bitvec_toLEBytes_getElem? k ((bv >>> 8).setWidth (w - 8)) (by omega)]
    congr 1
    apply BitVec.eq_of_toNat_eq
    simp only [BitVec.toNat_ofNat, BitVec.toNat_setWidth, BitVec.toNat_ushiftRight,
      Nat.shiftRight_eq_div_pow]
    have hlt : bv.toNat / 2 ^ 8 < 2 ^ (w - 8) := by
      have hb : bv.toNat < 2 ^ (w - 8) * 2 ^ 8 := by
        rw [← Nat.pow_add, show (w - 8) + 8 = w by omega]; exact bv.isLt
      exact Nat.div_lt_of_lt_mul (by rwa [Nat.mul_comm] at hb)
    rw [Nat.mod_eq_of_lt hlt, Nat.div_div_eq_div_mul,
      show (2 : Nat) ^ 8 * 256 ^ k = 256 ^ (k + 1) by rw [Nat.pow_succ']; ring]

private theorem array_toLEBytes_index {w : Nat} {n : Usize} (bv : BitVec w) (hprop : _)
    (i : Usize) (hi : 8 * (i.val + 1) ≤ w) :
    Array.index_usize (Array.from (bv.toLEBytes.map (@UScalar.mk .U8)) hprop : Array U8 n) i =
      ok (leOctet bv.toNat i.val) := by
  simp only [Array.index_usize, Array.getElem?_Usize_eq, Array.from_val, List.getElem?_map,
    bitvec_toLEBytes_getElem? i.val bv hi, Option.map_some, leOctet]

theorem u16_to_le_bytes_0 (x : U16) :
    Array.index_usize (core.num.U16.to_le_bytes x) 0#usize = ok (leOctet x.val 0) :=
  array_toLEBytes_index x.bv _ 0#usize (by decide)

theorem u32_to_le_bytes_0 (x : U32) :
    Array.index_usize (core.num.U32.to_le_bytes x) 0#usize = ok (leOctet x.val 0) :=
  array_toLEBytes_index x.bv _ 0#usize (by decide)

theorem u32_to_le_bytes_1 (x : U32) :
    Array.index_usize (core.num.U32.to_le_bytes x) 1#usize = ok (leOctet x.val 1) :=
  array_toLEBytes_index x.bv _ 1#usize (by decide)

theorem u32_to_le_bytes_2 (x : U32) :
    Array.index_usize (core.num.U32.to_le_bytes x) 2#usize = ok (leOctet x.val 2) :=
  array_toLEBytes_index x.bv _ 2#usize (by decide)

theorem u32_to_le_bytes_3 (x : U32) :
    Array.index_usize (core.num.U32.to_le_bytes x) 3#usize = ok (leOctet x.val 3) :=
  array_toLEBytes_index x.bv _ 3#usize (by decide)

theorem u64_to_le_bytes_0 (x : U64) :
    Array.index_usize (core.num.U64.to_le_bytes x) 0#usize = ok (leOctet x.val 0) :=
  array_toLEBytes_index x.bv _ 0#usize (by decide)

theorem u64_to_le_bytes_1 (x : U64) :
    Array.index_usize (core.num.U64.to_le_bytes x) 1#usize = ok (leOctet x.val 1) :=
  array_toLEBytes_index x.bv _ 1#usize (by decide)

theorem u64_to_le_bytes_2 (x : U64) :
    Array.index_usize (core.num.U64.to_le_bytes x) 2#usize = ok (leOctet x.val 2) :=
  array_toLEBytes_index x.bv _ 2#usize (by decide)

theorem u64_to_le_bytes_3 (x : U64) :
    Array.index_usize (core.num.U64.to_le_bytes x) 3#usize = ok (leOctet x.val 3) :=
  array_toLEBytes_index x.bv _ 3#usize (by decide)

/-- Filling a byte slice with a constant `b` replaces every element with `b`. -/
theorem slice_fill_u8_eq (out : Slice U8) (b : U8) :
    core.slice.Slice.fill core.clone.CloneU8 out b =
      ok (Slice.from (List.replicate out.val.length b) (by simp)) := by
  obtain ⟨s, hs, _, hv⟩ := ok_of_spec (core.slice.Slice.fill.spec core.clone.CloneU8 out b
    (by change WP.spec (ok b) _; exact (WP.spec_ok _).mpr rfl))
  rw [hs]
  congr 1
  apply Slice.ext
  simpa using hv

theorem usize_sat_sub_val (a b : Usize) :
    (core.num.Usize.saturating_sub a b).val = a.val - b.val := by
  simp only [core.num.Usize.saturating_sub, UScalar.saturating_sub, UScalar.val,
    BitVec.toNat_ofNat, Nat.zero_max]
  apply Nat.mod_eq_of_lt
  exact Nat.lt_of_le_of_lt (Nat.sub_le a.bv.toNat b.bv.toNat) a.hBounds

theorem val_sat_sub (a b : U64) : (core.num.U64.saturating_sub a b).val = a.val - b.val := by
  change (BitVec.ofNat 64 (max 0 (a.val - b.val))).toNat = a.val - b.val
  rw [BitVec.toNat_ofNat]
  have : a.val < 2 ^ 64 := by scalar_tac
  omega

theorem val_sat_add (a b : U64) :
    (core.num.U64.saturating_add a b).val = min U64.max (a.val + b.val) := by
  change (BitVec.ofNat 64 (min (UScalar.max .U64) (a.val + b.val))).toNat = min U64.max (a.val + b.val)
  rw [BitVec.toNat_ofNat]
  have h1 : UScalar.max .U64 = 18446744073709551615 := by scalar_tac
  have h2 : U64.max = 18446744073709551615 := U64.max_eq
  omega

/-- `str::as_bytes` returns the UTF-8 bytes that Aeneas uses to represent `str`. -/
@[step]
theorem str_as_bytes_spec (s : Str) : core.str.Str.impl.as_bytes s ⦃ r => r = s ⦄ := by
  unfold core.str.Str.impl.as_bytes
  exact (WP.spec_ok (x := (s : Slice U8))).mpr rfl

/-! ## Shared slice update, copy, and wipe primitives -/

theorem set_opt_some {α} : ∀ (l : List α) (i : Nat) (x : α), l.set_opt i (some x) = l.set i x
  | [], _, _ => rfl
  | _ :: _, 0, _ => by simp [List.set_opt]
  | _ :: t, i + 1, x => by simp [List.set_opt, set_opt_some t i x]

theorem slice_set_some {α} (s : Slice α) (i : Usize) (x : α) :
    (s.set_opt i (some x)).val = s.val.set i.val x := by
  rw [Slice.set_opt_val_eq, set_opt_some]

theorem set_mid {α} (P R : List α) (z x : α) : (P ++ z :: R).set P.length x = P ++ x :: R := by
  rw [List.set_append_right _ _ (by omega)]; simp

/-- `bytes` written over `dst` at `offset` (lengths kept). -/
def overwrite (dst bytes : List U8) (offset : Nat) : List U8 :=
  dst.take offset ++ bytes ++ dst.drop (offset + bytes.length)

theorem overwrite_length (dst bytes : List U8) (off : Nat) (h : off + bytes.length ≤ dst.length) :
    (overwrite dst bytes off).length = dst.length := by
  unfold overwrite; simp only [List.length_append, List.length_take, List.length_drop]; omega

theorem overwrite_step (dst bytes : List U8) (off i : Nat) (hi : i < bytes.length)
    (hfit : off + bytes.length ≤ dst.length) :
    (overwrite dst (bytes.take i) off).set (off + i) (bytes[i]'hi) =
      overwrite dst (bytes.take (i + 1)) off := by
  unfold overwrite
  have hT : (bytes.take i).length = i := by simp; omega
  have hT1 : (bytes.take (i + 1)).length = i + 1 := by simp; omega
  rw [hT, hT1]
  have hlt : off + i < dst.length := by omega
  rw [List.drop_eq_getElem_cons hlt, List.take_add_one, List.getElem?_eq_getElem hi]
  have hlen : off + i = (dst.take off ++ bytes.take i).length := by simp; omega
  have key : ∀ (P R : List U8) (z x : U8) (n : Nat), n = P.length → (P ++ z :: R).set n x = P ++ x :: R := by
    intro P R z x n hn; subst hn; exact set_mid P R z x
  rw [key _ _ _ _ _ hlen]
  simp only [Option.toList_some, List.append_assoc, List.singleton_append,
    show off + i + 1 = off + (i + 1) by omega]

private theorem list_setSlice_eq_overwrite (dst bytes : List U8) (off : Nat)
    (hfit : off + bytes.length ≤ dst.length) :
    List.setSlice! dst off bytes = overwrite dst bytes off := by
  unfold overwrite
  apply List.ext_getElem
  · simp only [List.length_setSlice!, List.length_append, List.length_take, List.length_drop]; omega
  · intro j hj1 hj2
    have hj : j < dst.length := by rwa [List.length_setSlice!] at hj1
    have htake : (dst.take off).length = off := by simp; omega
    by_cases h1 : j < off
    · have hp : (List.setSlice! dst off bytes)[j]'hj1 = dst[j]'hj := by simp_lists
      rw [hp, List.getElem_append_left (by simp; omega), List.getElem_append_left (by omega)]
      exact (List.getElem_take).symm
    · by_cases h2 : j < off + bytes.length
      · have hm : (List.setSlice! dst off bytes)[j]'hj1 = bytes[j - off]'(by omega) := by
          simp_lists
        rw [hm, List.getElem_append_left (by simp; omega), List.getElem_append_right (by omega)]
        congr 1; omega
      · have hs : (List.setSlice! dst off bytes)[j]'hj1 = dst[j]'hj := by simp_lists
        rw [hs, List.getElem_append_right (by simp; omega)]
        simp only [List.length_append, htake, List.getElem_drop]
        congr 1; omega

/-- `copy_into` writes `bytes` at `offset` and reports `true`, or reports `false` with `dst`
unchanged when the range does not fit. -/
theorem copy_into_spec (dst : Slice U8) (offset : Usize) (bytes : Slice U8) :
    ∃ r, transport.copy_into dst offset bytes = ok r ∧
      if offset.val + bytes.val.length ≤ dst.val.length then
        r.1 = true ∧ r.2.val = overwrite dst.val bytes.val offset.val
      else r = (false, dst) := by
  unfold transport.copy_into
  have hadd := Usize.checked_add_bv_spec offset (Slice.len bytes)
  have hlen : (Slice.len bytes).val = bytes.val.length := Slice.len_val bytes
  have hdl : (Slice.len dst).val = dst.val.length := Slice.len_val dst
  cases hc : Usize.checked_add offset (Slice.len bytes) with
  | none =>
    rw [hc] at hadd; simp only at hadd
    have hmax : dst.val.length ≤ Usize.max := slice_len_le_max dst
    have : ¬ offset.val + bytes.val.length ≤ dst.val.length := by omega
    exact ⟨(false, dst), by simp [lift, hc], by simp [this]⟩
  | some stop =>
    rw [hc] at hadd
    obtain ⟨_, hs, _⟩ := hadd
    have hsval : stop.val = offset.val + bytes.val.length := by omega
    simp only [lift, hc, bind_ok, core.slice.Slice.get_mut,
      core.slice.index.SliceIndexRangeUsizeSlice.get_mut, Slice.length]
    by_cases hf : offset.val + bytes.val.length ≤ dst.val.length
    · have hcond : offset ≤ stop ∧ stop.val ≤ dst.val.length := ⟨by scalar_tac, by omega⟩
      have hslice_len : (dst.val.slice offset.val stop.val).length = bytes.val.length := by
        simp [List.slice, List.length_drop, List.length_take]; omega
      have heq_len :
          Slice.len (Slice.from (dst.val.slice offset.val stop.val) (by scalar_tac)) =
            Slice.len bytes := by
        apply UScalar.eq_of_val_eq
        simp [hslice_len]
      have hbytes_len : bytes.val.length = stop.val - offset.val := by omega
      refine ⟨(true, Slice.from (List.setSlice! dst.val offset.val bytes.val) (by simp)), ?_, ?_⟩
      · simp only [hcond, and_self, ↓reduceIte, bind_ok, uncurry_apply_pair,
          core.slice.Slice.copy_from_slice, heq_len, hbytes_len, ↓reduceDIte]
      · simp only [hf, ↓reduceIte, true_and, Slice.from_val]
        exact list_setSlice_eq_overwrite dst.val bytes.val offset.val hf
    · have hcond : ¬ (offset ≤ stop ∧ stop.val ≤ dst.val.length) := by
        intro ⟨_, h2⟩; omega
      refine ⟨(false, dst), ?_, by simp [hf]⟩
      simp only [hcond, ↓reduceIte, bind_ok]
      rfl

/-- Keep the first `k` bytes of `xs` and zero every remaining byte. -/
def zeroTailList (xs : List U8) (k : Nat) : List U8 :=
  xs.take k ++ List.replicate (xs.length - k) 0#u8

theorem zeroTailList_length (xs : List U8) (k : Nat) :
    (zeroTailList xs k).length = xs.length := by
  unfold zeroTailList
  simp only [List.length_append, List.length_take, List.length_replicate]
  omega

/-- `transport::zero_tail` preserves the first `start` bytes and zeroes every trailing byte. -/
theorem zero_tail_spec (slot : Slice U8) (start : Usize) :
    ∃ out, transport.zero_tail slot start = ok out ∧ out.val = zeroTailList slot.val start.val := by
  unfold transport.zero_tail
  by_cases hs : start < Slice.len slot
  · have hlt : start.val < slot.val.length := by scalar_tac
    have hle : start ≤ slot.length := by simp [Slice.length]; omega
    obtain ⟨⟨⟨head, tail⟩, back⟩, hsplit, hhead_len, htail_len, hhead_val, htail_val, hback⟩ :=
      ok_of_spec (core.slice.Slice.split_at_mut.spec slot start hle)
    let tail1 : Slice U8 := Slice.from (List.replicate tail.val.length 0#u8) (by simp)
    have htail1_len : tail1.length = slot.length - start.val := by
      simp [tail1, Slice.length, htail_val, List.length_drop]
    obtain ⟨hbv, _⟩ := hback head tail1 hhead_len htail1_len
    refine ⟨back (head, tail1),
      by simp only [hs, ↓reduceIte, hsplit, bind_ok, slice_fill_u8_eq, tail1]; rfl, ?_⟩
    rw [hbv, hhead_val]
    simp [tail1, htail_val, zeroTailList]
  · have hge : slot.val.length ≤ start.val := by scalar_tac
    refine ⟨slot, by simp [hs], ?_⟩
    unfold zeroTailList
    rw [List.take_of_length_le hge, show slot.val.length - start.val = 0 by omega]
    simp

end UpCoreStatusHex
