-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHex.Common
import UPProtocol.Spec.Basics.Status

/-!
# `up_core::status` refines the domain status vocabulary

* `UCode` refines `UPProtocol.UCode` with `UCode.toNat` and `UCode.ofNat?` (`Spec/Prelude.lean`).
* `RefusalCode` refines `RefusalCode` and `refusal?` (`Spec/Basics/Status.lean`).
* `UStatusCode` and `UStatus` refine the domain `UStatus`, `UStatus.ucode?` and `ofUCode`
  (`Spec/Basics/Status.lean`). Only the domain structure is used; no wire function is referenced.

`Rel r s` relates a borrowed Rust status to a spec status: the same signed number, the same
message bytes (`String.toByteArray`) and the same detail payloads in the same order.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics

namespace UpCoreStatusHex

/-! ## Abstraction functions -/

/-- Rust `UCode` as the spec's `UCode`. -/
def absUCode : status.UCode → UPProtocol.UCode
  | .Ok => .ok
  | .Cancelled => .cancelled
  | .Unknown => .unknown
  | .InvalidArgument => .invalidArgument
  | .DeadlineExceeded => .deadlineExceeded
  | .NotFound => .notFound
  | .AlreadyExists => .alreadyExists
  | .PermissionDenied => .permissionDenied
  | .ResourceExhausted => .resourceExhausted
  | .FailedPrecondition => .failedPrecondition
  | .Aborted => .aborted
  | .OutOfRange => .outOfRange
  | .Unimplemented => .unimplemented
  | .Internal => .internal
  | .Unavailable => .unavailable
  | .DataLoss => .dataLoss
  | .Unauthenticated => .unauthenticated

theorem absUCode_bijective : Function.Bijective absUCode := by
  constructor
  · intro a b h; cases a <;> cases b <;> first | rfl | cases h
  · intro y; cases y
    exacts [⟨.Ok, rfl⟩, ⟨.Cancelled, rfl⟩, ⟨.Unknown, rfl⟩, ⟨.InvalidArgument, rfl⟩,
      ⟨.DeadlineExceeded, rfl⟩, ⟨.NotFound, rfl⟩, ⟨.AlreadyExists, rfl⟩,
      ⟨.PermissionDenied, rfl⟩, ⟨.ResourceExhausted, rfl⟩, ⟨.FailedPrecondition, rfl⟩,
      ⟨.Aborted, rfl⟩, ⟨.OutOfRange, rfl⟩, ⟨.Unimplemented, rfl⟩, ⟨.Internal, rfl⟩,
      ⟨.Unavailable, rfl⟩, ⟨.DataLoss, rfl⟩, ⟨.Unauthenticated, rfl⟩]

theorem toNat_inj : ∀ a b : UPProtocol.UCode, a.toNat = b.toNat ↔ a = b := by
  intro a b; cases a <;> cases b <;> simp [UPProtocol.UCode.toNat]

/-- Rust `i32` as the spec's `Int32`. -/
def absI32 (x : I32) : Int32 := Int32.ofInt x.val

theorem absI32_toInt (x : I32) : (absI32 x).toInt = x.val := by
  unfold absI32
  rw [Int32.toInt_ofInt]
  have h := x.hBounds
  simp only [IScalarTy.I32_numBits_eq] at h
  apply Int.bmod_eq_of_le <;> simp [Int32.size] <;> omega

theorem absI32_inj {a b : I32} : absI32 a = absI32 b ↔ a = b := by
  constructor
  · intro h
    have := congrArg Int32.toInt h
    rw [absI32_toInt, absI32_toInt] at this
    exact IScalar.eq_of_val_eq this
  · rintro rfl; rfl

theorem absI32_eq_zero (x : I32) : absI32 x = 0 ↔ x.val = 0 := by
  constructor
  · intro h; have := congrArg Int32.toInt h; rw [absI32_toInt] at this; simpa using this
  · intro h; apply Int32.toInt_inj.mp; rw [absI32_toInt, h]; rfl

theorem ofUCode_eq (c : UPProtocol.UCode) : ofUCode c = Int32.ofInt (c.toNat : Int) := by
  cases c <;> rfl

/-- The spec's canonical code of a status whose number is `x`. -/
theorem ucode?_absI32 (x : I32) (m : Option String) (d : List Bytes) :
    ({ code := absI32 x, message := m, details := d } : UStatus).ucode? =
      if 0 ≤ x.val then UPProtocol.UCode.ofNat? x.val.toNat else none := by
  simp only [UStatus.ucode?, absI32_toInt]

/-- The `ucode.proto` enumerator names without the `UCODE_` prefix. -/
def protoName : UPProtocol.UCode → String
  | .ok => "OK"
  | .cancelled => "CANCELLED"
  | .unknown => "UNKNOWN"
  | .invalidArgument => "INVALID_ARGUMENT"
  | .deadlineExceeded => "DEADLINE_EXCEEDED"
  | .notFound => "NOT_FOUND"
  | .alreadyExists => "ALREADY_EXISTS"
  | .permissionDenied => "PERMISSION_DENIED"
  | .resourceExhausted => "RESOURCE_EXHAUSTED"
  | .failedPrecondition => "FAILED_PRECONDITION"
  | .aborted => "ABORTED"
  | .outOfRange => "OUT_OF_RANGE"
  | .unimplemented => "UNIMPLEMENTED"
  | .internal => "INTERNAL"
  | .unavailable => "UNAVAILABLE"
  | .dataLoss => "DATA_LOSS"
  | .unauthenticated => "UNAUTHENTICATED"

theorem protoName_injective : Function.Injective protoName := by
  intro a b h
  cases a <;> cases b <;> first | rfl | (exfalso; revert h; decide)

/-- A spec message as its UTF-8 bytes. -/
def utf8 (t : String) : List UInt8 := t.toByteArray.data.toList

/-- Rust message bytes as a spec message: both absent, or both present with the same bytes. -/
def MsgRel (m : Option Str) (t : Option String) : Prop := m.map absBytes = t.map utf8

/-- A Rust status and a spec status denote the same value. -/
def Rel (r : status.UStatus) (s : UStatus) : Prop :=
  absI32 r.status_code.raw = s.code ∧ MsgRel r.developer_message s.message ∧
    r.detail_payloads.val.map absBytes = s.details

theorem string_bytes_inj {a b : String}
    (h : a.toByteArray.data.toList = b.toByteArray.data.toList) : a = b := by
  apply String.toByteArray_inj.mp
  apply ByteArray.ext
  exact Array.toList_inj.mp h

theorem msgRel_eq {a b : Option Str} {A B : Option String} (ha : MsgRel a A) (hb : MsgRel b B) :
    a = b ↔ A = B := by
  unfold MsgRel at ha hb
  constructor
  · rintro rfl
    exact Option.map_injective (fun x y h => string_bytes_inj h) (ha.symm.trans hb)
  · rintro rfl
    exact Option.map_injective (fun x y h => absBytes_inj h) (ha.trans hb.symm)

theorem map_absBytes_inj {a b : List (Slice U8)} (h : a.map absBytes = b.map absBytes) : a = b := by
  induction a generalizing b with
  | nil => cases b <;> simp_all
  | cons x t ih =>
    cases b with
    | nil => simp at h
    | cons y u =>
      simp only [List.map_cons, List.cons.injEq] at h
      rw [absBytes_inj h.1, ih h.2]

/-! ## `UCode` -/

@[step]
theorem to_i32_spec (c : status.UCode) :
    status.UCode.impl.to_i32 c ⦃ r => r.val = ((absUCode c).toNat : Int) ⦄ := by
  cases c <;> simp [status.UCode.impl.to_i32, absUCode, UPProtocol.UCode.toNat]

theorem to_i32_absI32 {c : status.UCode} {r : I32} (h : r.val = ((absUCode c).toNat : Int)) :
    absI32 r = ofUCode (absUCode c) := by
  rw [ofUCode_eq, absI32, h]

@[step]
theorem from_i32_spec (raw : I32) :
    status.UCode.impl.from_i32 raw ⦃ r => r.map absUCode =
      ({ code := absI32 raw } : UStatus).ucode? ⦄ := by
  rw [ucode?_absI32]
  unfold status.UCode.impl.from_i32
  split
  all_goals try (simp only [WP.spec_ok]; decide)
  rename_i h0 h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11 h12 h13 h14 h15 h16
  simp only [WP.spec_ok, Option.map_none]
  split
  · rename_i hpos
    obtain ⟨n, hn⟩ : ∃ n : Nat, raw.val = n := ⟨raw.val.toNat, by omega⟩
    rw [hn, Int.toNat_natCast]
    by_cases h : n < 17
    · exfalso
      match n, h with
      | 0, _ => exact h0 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 1, _ => exact h1 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 2, _ => exact h2 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 3, _ => exact h3 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 4, _ => exact h4 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 5, _ => exact h5 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 6, _ => exact h6 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 7, _ => exact h7 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 8, _ => exact h8 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 9, _ => exact h9 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 10, _ => exact h10 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 11, _ => exact h11 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 12, _ => exact h12 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 13, _ => exact h13 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 14, _ => exact h14 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 15, _ => exact h15 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | 16, _ => exact h16 (IScalar.eq_of_val_eq (by rw [hn]; decide))
      | k + 17, h => omega
    · match n, h with
      | k + 17, _ => rfl
  · rfl

/-- Every canonical code round-trips through its number. -/
theorem from_i32_to_i32 (c : status.UCode) :
    ∃ r, status.UCode.impl.to_i32 c = ok r ∧ status.UCode.impl.from_i32 r = ok (some c) := by
  cases c <;> exact ⟨_, rfl, rfl⟩

@[step]
theorem is_ok_spec (c : status.UCode) :
    status.UCode.impl.is_ok c ⦃ r => r = decide (absUCode c = .ok) ⦄ := by
  cases c <;> simp [status.UCode.impl.is_ok, absUCode]

private theorem utf8EncodeChar_ascii_char (c : Char) (hc : c.toNat < 128) :
    String.utf8EncodeChar c = [UInt8.ofNat c.toNat] := by
  unfold String.utf8EncodeChar
  dsimp only
  have hle : c.val.toNat ≤ 127 := by
    have : c.val.toNat = c.toNat := rfl
    omega
  simp only [hle, ↓reduceIte]
  rfl

private theorem byteArray_toList_of_loop (bs : List UInt8) (acc : ByteArray) :
    (List.toByteArray.loop bs acc).data.toList = acc.data.toList ++ bs := by
  induction bs generalizing acc with
  | nil => simp [List.toByteArray.loop]
  | cons x xs ih =>
    simp only [List.toByteArray.loop, ih, ByteArray.push, _root_.Array.toList_push,
      List.append_assoc, List.singleton_append]

private theorem byteArray_toList_eq_data_local (b : ByteArray) : b.toList = b.data.toList := by
  have hloop : ∀ (i : Nat) (r : List UInt8), i ≤ b.size →
      ByteArray.toList.loop b i r = r.reverse ++ b.data.toList.drop i := by
    intro i r hi
    induction hn : b.size - i generalizing i r with
    | zero =>
      rw [ByteArray.toList.loop.eq_def]
      have hge : ¬ (i < b.size) := by omega
      simp only [hge, ↓reduceIte]
      have hlen : b.data.toList.length ≤ i := by
        have : b.size = b.data.toList.length := by cases b; simp [ByteArray.size]
        omega
      rw [List.drop_eq_nil_of_le hlen, List.append_nil]
    | succ k ih =>
      rw [ByteArray.toList.loop.eq_def]
      have hlt : i < b.size := by omega
      simp only [hlt, ↓reduceIte]
      rw [ih (i + 1) (b.get! i :: r) (by omega) (by omega)]
      rw [List.reverse_cons, List.append_assoc, List.singleton_append]
      have hlen : i < b.data.toList.length := by cases b; simpa [ByteArray.size] using hlt
      have hget : b.get! i = b.data.toList[i]'hlen := by
        cases b with | mk a =>
        have ha : i < a.size := by simpa [ByteArray.size] using hlt
        simp [ByteArray.get!, ha]
      rw [hget, ← List.drop_eq_getElem_cons hlen]
  unfold ByteArray.toList
  simpa using hloop 0 [] (Nat.zero_le _)

theorem absChars_toStr_ascii (s : String) (h : s.toByteArray.size ≤ U32.max)
    (hasc : s.toList.all (fun c => decide (c.toNat < 128)) = true) :
    absChars (toStr s h).val = s.toList := by
  have hba : s.toByteArray.toList = s.toList.map (fun c => UInt8.ofNat c.toNat) := by
    rw [← String.ofList_toList (s := s), String.toByteArray_ofList]
    simp only [List.utf8Encode]
    rw [byteArray_toList_eq_data_local]
    have hloop := byteArray_toList_of_loop (s.toList.flatMap String.utf8EncodeChar) ByteArray.empty
    change (List.toByteArray (s.toList.flatMap String.utf8EncodeChar)).data.toList = _
    rw [List.toByteArray, hloop]
    have hempty : ByteArray.empty.data.toList = [] := rfl
    rw [hempty, List.nil_append]
    clear h hloop hempty
    have hflat : ∀ l : List Char, l.all (fun c => decide (c.toNat < 128)) = true →
        l.flatMap String.utf8EncodeChar = l.map (fun c => UInt8.ofNat c.toNat) := by
      intro l hl
      induction l with
      | nil => rfl
      | cons c cs ih =>
        simp only [List.all_cons, Bool.and_eq_true, decide_eq_true_eq] at hl
        simp only [List.flatMap_cons, List.map_cons, utf8EncodeChar_ascii_char c hl.1,
          List.singleton_append, ih hl.2]
    rw [String.toList_ofList]
    exact hflat s.toList hasc
  unfold absChars toStr
  rw [Slice.from_val, hba, List.map_map, List.map_map]
  have hid : ∀ l : List Char, l.all (fun c => decide (c.toNat < 128)) = true →
      l.map (((fun x : U8 => Char.ofNat x.val) ∘ fun x : UInt8 => x.toBitVec#uscalar) ∘
        fun c : Char => UInt8.ofNat c.toNat) = l := by
    intro l hl
    induction l with
    | nil => rfl
    | cons c cs ih =>
      simp only [List.all_cons, Bool.and_eq_true, decide_eq_true_eq] at hl
      simp only [List.map_cons, Function.comp_apply, List.cons.injEq]
      refine ⟨?_, ih hl.2⟩
      have hv : ((UInt8.ofNat c.toNat).toBitVec#uscalar : U8).val = c.toNat := by
        change (UInt8.ofNat c.toNat).toNat = c.toNat
        rw [UInt8.toNat_ofNat', Nat.mod_eq_of_lt (by omega)]
      rw [hv, Char.ofNat_toNat]
  exact hid s.toList hasc

theorem as_str_spec (c : status.UCode) :
    status.UCode.impl.as_str c ⦃ r => absChars r.val = (protoName (absUCode c)).toList ⦄ := by
  cases c <;>
    (simp only [status.UCode.impl.as_str, WP.spec_ok, absUCode, protoName];
     exact absChars_toStr_ascii _ _ (by decide))

theorem ucode_eq_spec (a b : status.UCode) :
    status.UCode.Insts.CoreCmpPartialEqUCode.eq a b ⦃ r => r = decide (absUCode a = absUCode b) ⦄ := by
  unfold status.UCode.Insts.CoreCmpPartialEqUCode.eq
  step as ⟨x, hx⟩
  step as ⟨y, hy⟩
  simp only [decide_eq_decide]
  rw [← toNat_inj, ← Int.ofNat_inj, ← hx, ← hy]
  exact ⟨fun h => by rw [h], fun h => IScalar.eq_of_val_eq h⟩

theorem ucode_clone_spec (c : status.UCode) :
    status.UCode.Insts.CoreCloneClone.clone c ⦃ r => r = c ⦄ := by
  cases c <;> simp [status.UCode.Insts.CoreCloneClone.clone]

/-! ## `UStatusCode` -/

theorem status_code_from_raw_spec (raw : I32) :
    status.UStatusCode.impl.from_raw raw ⦃ r => r.raw = raw ⦄ := by
  simp [status.UStatusCode.impl.from_raw]

@[step]
theorem status_code_from_code_spec (c : status.UCode) :
    status.UStatusCode.impl.from_code c ⦃ r => absI32 r.raw = ofUCode (absUCode c) ⦄ := by
  unfold status.UStatusCode.impl.from_code
  step as ⟨x, hx⟩
  exact to_i32_absI32 hx

theorem status_code_from_spec (c : status.UCode) :
    status.UStatusCode.Insts.CoreConvertFromUCode.from c
      ⦃ r => absI32 r.raw = ofUCode (absUCode c) ⦄ := by
  unfold status.UStatusCode.Insts.CoreConvertFromUCode.from
  exact status_code_from_code_spec c

theorem status_code_raw_code_spec (s : status.UStatusCode) :
    status.UStatusCode.impl.raw_code s ⦃ r => r = s.raw ⦄ := by
  simp [status.UStatusCode.impl.raw_code]

@[step]
theorem status_code_canonical_code_spec (s : status.UStatusCode) :
    status.UStatusCode.impl.canonical_code s ⦃ r => r.map absUCode =
      ({ code := absI32 s.raw } : UStatus).ucode? ⦄ := by
  unfold status.UStatusCode.impl.canonical_code
  exact from_i32_spec s.raw

@[step]
theorem status_code_is_ok_spec (s : status.UStatusCode) :
    status.UStatusCode.impl.is_ok s ⦃ r => r = decide (absI32 s.raw = 0) ⦄ := by
  simp only [status.UStatusCode.impl.is_ok, WP.spec_ok, decide_eq_decide, absI32_eq_zero]
  constructor
  · intro h; rw [h]; rfl
  · intro h; exact IScalar.eq_of_val_eq (by rw [h]; rfl)

/-- Success is exactly the number whose canonical code is `ok`. -/
theorem ucode?_eq_ok_iff (x : I32) :
    ({ code := absI32 x } : UStatus).ucode? = some .ok ↔ absI32 x = 0 := by
  rw [ucode?_absI32, absI32_eq_zero]
  constructor
  · intro h
    split at h
    · rename_i hpos
      have : x.val.toNat = 0 := by
        match hk : x.val.toNat, h with
        | 0, _ => rfl
        | k + 1, h =>
          match k, h with
          | 0, h => cases h
          | 1, h => cases h
          | 2, h => cases h
          | 3, h => cases h
          | 4, h => cases h
          | 5, h => cases h
          | 6, h => cases h
          | 7, h => cases h
          | 8, h => cases h
          | 9, h => cases h
          | 10, h => cases h
          | 11, h => cases h
          | 12, h => cases h
          | 13, h => cases h
          | 14, h => cases h
          | 15, h => cases h
          | j + 16, h => cases h
      omega
    · cases h
  · intro h; simp [h]; rfl

theorem status_code_eq_spec (a b : status.UStatusCode) :
    status.UStatusCode.Insts.CoreCmpPartialEqUStatusCode.eq a b
      ⦃ r => r = decide (absI32 a.raw = absI32 b.raw) ⦄ := by
  simp only [status.UStatusCode.Insts.CoreCmpPartialEqUStatusCode.eq, WP.spec_ok, absI32_inj]

theorem status_code_clone_spec (s : status.UStatusCode) :
    status.UStatusCode.Insts.CoreCloneClone.clone s ⦃ r => r = s ⦄ := by
  simp [status.UStatusCode.Insts.CoreCloneClone.clone]

/-! ## `RefusalCode` -/

theorem refusal_from_code_spec (c : status.UCode) :
    status.RefusalCode.impl.from_code c ⦃ r => r.map (fun x => absUCode x.refused_code) =
      (refusal? (absUCode c)).map Subtype.val ⦄ := by
  unfold status.RefusalCode.impl.from_code
  step as ⟨b, hb⟩
  subst hb
  by_cases h : absUCode c = .ok <;> simp [h, refusal?]

/-- Every constructed refusal holds a non-success code. -/
theorem refusal_nonzero (c : status.UCode) (x : status.RefusalCode)
    (h : status.RefusalCode.impl.from_code c = ok (some x)) : absUCode x.refused_code ≠ .ok := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (refusal_from_code_spec c)
  rw [h] at hr
  have hrx : some x = r := by simpa using hr
  subst hrx
  simp only [Option.map_some, refusal?] at hp
  split at hp
  · rename_i hne
    simp only [Option.map_some, Option.some.injEq] at hp
    rw [hp]; exact hne
  · cases hp

theorem refusal_code_spec (x : status.RefusalCode) :
    status.RefusalCode.impl.code x ⦃ r => r = x.refused_code ⦄ := by
  simp [status.RefusalCode.impl.code]

theorem refusal_eq_spec (a b : status.RefusalCode) :
    status.RefusalCode.Insts.CoreCmpPartialEqRefusalCode.eq a b
      ⦃ r => r = decide (absUCode a.refused_code = absUCode b.refused_code) ⦄ := by
  unfold status.RefusalCode.Insts.CoreCmpPartialEqRefusalCode.eq
  exact ucode_eq_spec _ _

theorem refusal_clone_spec (x : status.RefusalCode) :
    status.RefusalCode.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [status.RefusalCode.Insts.CoreCloneClone.clone]

/-! ## `UStatus` constructors and accessors -/

theorem empty_details :
    lift (Array.to_slice (Std.Array.empty (Slice U8))) ⦃ s => s.val = [] ⦄ := by
  simp [lift, Array.to_slice, Std.Array.empty]

@[step]
theorem ustatus_from_code_spec (c : status.UCode) :
    status.UStatus.impl.from_code c ⦃ r => Rel r { code := ofUCode (absUCode c) } ∧
      r.developer_message = none ∧ r.detail_payloads.val = [] ⦄ := by
  unfold status.UStatus.impl.from_code
  step as ⟨x, hx⟩
  simp only [lift, bind_ok, WP.spec_ok, Array.to_slice, Std.Array.empty]
  refine ⟨⟨hx, rfl, ?_⟩, ?_, ?_⟩ <;> simp

theorem ustatus_success_spec :
    status.UStatus.impl.success ⦃ r => Rel r { code := ofUCode .ok } ∧
      r.developer_message = none ∧ r.detail_payloads.val = [] ⦄ := by
  unfold status.UStatus.impl.success
  exact ustatus_from_code_spec .Ok

theorem ustatus_with_message_spec (c : status.UCode) (message : Str) :
    status.UStatus.impl.with_message c message ⦃ r =>
      (∀ m : String, absBytes message = utf8 m →
        Rel r { code := ofUCode (absUCode c), message := some m }) ∧
      r.developer_message = some message ∧ r.detail_payloads.val = [] ⦄ := by
  unfold status.UStatus.impl.with_message
  step as ⟨x, hx⟩
  simp only [lift, bind_ok, WP.spec_ok, Array.to_slice, Std.Array.empty]
  refine ⟨fun m hm => ⟨hx, congrArg some hm, ?_⟩, ?_, ?_⟩ <;> simp

theorem ustatus_from_raw_spec (raw : I32) (message : Option Str) :
    status.UStatus.impl.from_raw raw message ⦃ r =>
      (∀ m : Option String, MsgRel message m → Rel r { code := absI32 raw, message := m }) ∧
      r.status_code.raw = raw ∧ r.developer_message = message ∧ r.detail_payloads.val = [] ⦄ := by
  simp only [status.UStatus.impl.from_raw, status.UStatusCode.impl.from_raw, lift, bind_ok, WP.spec_ok,
    Array.to_slice, Std.Array.empty]
  refine ⟨fun m hm => ⟨?_, hm, ?_⟩, ?_, ?_, ?_⟩ <;> simp

theorem ustatus_with_details_spec (code : status.UStatusCode) (message : Option Str)
    (details : Slice (Slice U8)) :
    status.UStatus.impl.with_details code message details ⦃ r =>
      (∀ m : Option String, MsgRel message m →
        Rel r { code := absI32 code.raw, message := m, details := details.val.map absBytes }) ∧
      r.status_code = code ∧ r.developer_message = message ∧ r.detail_payloads = details ⦄ := by
  simp only [status.UStatus.impl.with_details, WP.spec_ok]
  refine ⟨fun m hm => ⟨?_, hm, ?_⟩, ?_, ?_, ?_⟩ <;> simp

theorem ustatus_code_spec (s : status.UStatus) :
    status.UStatus.impl.code s ⦃ r => r = s.status_code ⦄ := by
  simp [status.UStatus.impl.code]

theorem ustatus_raw_code_spec (s : status.UStatus) :
    status.UStatus.impl.raw_code s ⦃ r => ∀ S, Rel s S → absI32 r = S.code ⦄ := by
  simp only [status.UStatus.impl.raw_code, status.UStatusCode.impl.raw_code, WP.spec_ok]
  intro S h; exact h.1

theorem ustatus_canonical_code_spec (s : status.UStatus) :
    status.UStatus.impl.canonical_code s ⦃ r => ∀ S, Rel s S → r.map absUCode = S.ucode? ⦄ := by
  unfold status.UStatus.impl.canonical_code
  apply WP.spec_mono (status_code_canonical_code_spec s.status_code)
  intro r hr S hS
  rw [hr]
  simp only [UStatus.ucode?, hS.1]

theorem ustatus_is_ok_spec (s : status.UStatus) :
    status.UStatus.impl.is_ok s ⦃ r => ∀ S, Rel s S → r = decide (S.ucode? = some .ok) ⦄ := by
  unfold status.UStatus.impl.is_ok
  apply WP.spec_mono (status_code_is_ok_spec s.status_code)
  intro r hr S hS
  rw [hr, decide_eq_decide, ← ucode?_eq_ok_iff]
  simp only [UStatus.ucode?, hS.1]

theorem ustatus_message_spec (s : status.UStatus) :
    status.UStatus.impl.message s ⦃ r => r = s.developer_message ∧ ∀ S, Rel s S → MsgRel r S.message ⦄ := by
  simp only [status.UStatus.impl.message, WP.spec_ok]
  exact ⟨by simp, fun S h => h.2.1⟩

theorem ustatus_details_spec (s : status.UStatus) :
    status.UStatus.impl.details s ⦃ r => r = s.detail_payloads ∧
      ∀ S, Rel s S → r.val.map absBytes = S.details ⦄ := by
  simp only [status.UStatus.impl.details, WP.spec_ok]
  exact ⟨by simp, fun S h => h.2.2⟩

theorem ustatus_into_result_spec (s : status.UStatus) :
    status.UStatus.impl.into_result s ⦃ r => ∀ S, Rel s S →
      (S.ucode? = some .ok → r = .Ok ()) ∧ (S.ucode? ≠ some .ok → r = .Err s) ⦄ := by
  unfold status.UStatus.impl.into_result
  step with ustatus_is_ok_spec s as ⟨b, hb⟩
  split
  · rename_i h
    simp only [WP.spec_ok]
    intro S hS
    have hbS := hb S hS
    rw [h] at hbS
    have hok : S.ucode? = some .ok := by simpa using hbS.symm
    exact ⟨fun _ => by simp, fun hne => absurd hok hne⟩
  · rename_i h
    simp only [WP.spec_ok]
    intro S hS
    have hbS := hb S hS
    have hok : S.ucode? ≠ some .ok := by
      intro hc; rw [hc] at hbS; exact h (by simpa using hbS)
    exact ⟨fun hc => absurd hc hok, fun _ => by simp⟩

theorem ustatus_clone_spec (s : status.UStatus) :
    status.UStatus.Insts.CoreCloneClone.clone s ⦃ r => r = s ⦄ := by
  simp [status.UStatus.Insts.CoreCloneClone.clone]

/-! ## Equality -/

theorem bytes_eq_loop_unfold (i : Usize) (a b : Slice U8) :
    status.bytes_eq_loop i a b =
      (do let r ← status.bytes_eq_loop.body a b i
          match r with
          | ControlFlow.cont j => status.bytes_eq_loop j a b
          | ControlFlow.done x => ok x) := by
  rw [status.bytes_eq_loop, loop.eq_1]
  congr 1
  funext r
  cases r <;> rfl

theorem bytes_eq_loop_spec (a b : Slice U8) (hlen : a.length = b.length) :
    ∀ (t : Nat) (i : Usize), a.length - i.val = t → i.val ≤ a.length →
      a.val.take i.val = b.val.take i.val →
      status.bytes_eq_loop i a b ⦃ r => r = decide (a.val = b.val) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ht hi hpre
  rw [bytes_eq_loop_unfold]
  unfold status.bytes_eq_loop.body
  simp only [core.slice.Slice.get,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  by_cases hin : i.val < a.length
  · have hla : i.val < a.val.length := by simpa [Slice.length] using hin
    have hlb : i.val < b.val.length := by simp [Slice.length] at hlen; omega
    rw [List.getElem?_eq_getElem hla, List.getElem?_eq_getElem hlb]
    simp only
    by_cases hne : ((a.val[i.val]) != (b.val[i.val])) = true
    · simp only [hne, ↓reduceIte, bind_ok, WP.spec_ok]
      symm
      simp only [decide_eq_false_iff_not]
      intro heq
      simp [heq] at hne
    · have heq : a.val[i.val] = b.val[i.val] := by
        simpa only [bne_iff_ne, ne_eq, Decidable.not_not] using hne
      simp only [hne, Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
      have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
        apply usize_wadd
        have h1 := slice_len_le_max a
        rw [show (1#usize).val = 1 from rfl]
        omega
      apply ih (a.length - (core.num.Usize.wrapping_add i 1#usize).val) (by omega) _ rfl
        (by omega)
      rw [hj, List.take_succ_eq_append_getElem hla, List.take_succ_eq_append_getElem hlb, hpre,
        heq]
  · have hge : a.val.length ≤ i.val := by simp [Slice.length] at hin; omega
    have hgb : b.val.length ≤ i.val := by simp [Slice.length] at hlen hin; omega
    rw [List.getElem?_eq_none hge]
    simp only [bind_ok, WP.spec_ok]
    symm
    simp only [decide_eq_true_eq]
    rw [← List.take_of_length_le hge, ← List.take_of_length_le hgb, hpre]

@[step]
theorem bytes_eq_spec (a b : Slice U8) :
    status.bytes_eq a b ⦃ r => r = decide (a = b) ⦄ := by
  unfold status.bytes_eq
  simp only [Slice.len]
  split
  · rename_i h
    simp only [WP.spec_ok]
    symm
    simp only [decide_eq_false_iff_not]
    intro heq; subst heq; simp at h
  · rename_i h
    have hlen : a.length = b.length := by
      simp only [bne_iff_ne, ne_eq, Decidable.not_not] at h
      have := congrArg (·.val) h
      simpa [Slice.length] using this
    apply WP.spec_mono (bytes_eq_loop_spec a b hlen _ 0#usize rfl (by simp) (by simp))
    intro r hr
    rw [hr, decide_eq_decide, Slice.eq_iff]

theorem drop_eq_iff {α} {l1 l2 : List α} {i : Nat} (h1 : i < l1.length) (h2 : i < l2.length) :
    l1.drop i = l2.drop i ↔ l1[i] = l2[i] ∧ l1.drop (i + 1) = l2.drop (i + 1) := by
  rw [List.drop_eq_getElem_cons h1, List.drop_eq_getElem_cons h2]
  exact List.cons.injEq _ _ _ _ ▸ Iff.rfl

/-- The production instance checks two indexed payloads. A missing payload on
either side is a mismatch, even if both slices are exhausted. -/
theorem detail_pair_eq_spec (a b : Slice (Slice U8)) (i : Usize) :
    Shared0SliceShared1SliceU8.Insts.Up_coreStatusDetailEq.detail_pair_eq a b i ⦃ r =>
      r = match a.val[i.val]?, b.val[i.val]? with
          | some x, some y => decide (x = y)
          | _, _ => false ⦄ := by
  unfold Shared0SliceShared1SliceU8.Insts.Up_coreStatusDetailEq.detail_pair_eq
  simp only [core.slice.Slice.get,
    core.slice.index.Usize.get, bind_ok, Slice.getElem?_Usize_eq]
  cases a.val[i.val]? <;> cases b.val[i.val]? <;> simp only [WP.spec_ok]
  exact bytes_eq_spec _ _

private abbrev detailEq := Shared0SliceShared1SliceU8.Insts.Up_coreStatusDetailEq

theorem compare_pairs_loop_unfold (a b : Slice (Slice U8)) (i : Usize) :
    status.compare_pairs_loop detailEq a b (Slice.len a) i =
      (do let r ← status.compare_pairs_loop.body detailEq a b (Slice.len a) i
          match r with
          | ControlFlow.cont j => status.compare_pairs_loop detailEq a b (Slice.len a) j
          | ControlFlow.done x => ok x) := by
  rw [status.compare_pairs_loop, loop.eq_1]
  congr 1
  funext r
  cases r <;> rfl

/-- At index i only the remaining suffixes need comparison. Each successful
step consumes one pair, so the measure is the number of remaining pairs. -/
theorem compare_pairs_loop_spec (a b : Slice (Slice U8)) (hlen : a.length = b.length) :
    ∀ (t : Nat) (i : Usize), a.length - i.val = t → i.val ≤ a.length →
      status.compare_pairs_loop detailEq a b (Slice.len a) i
        ⦃ r => r = decide (a.val.drop i.val = b.val.drop i.val) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro i ht hi
  rw [compare_pairs_loop_unfold]
  unfold status.compare_pairs_loop.body
  by_cases hin : i < Slice.len a
  · rw [ite_eq_left hin]
    have hla : i.val < a.val.length := by
      change i.val < (Slice.len a).val at hin
      simpa [Slice.len, Slice.length] using hin
    have hlb : i.val < b.val.length := by simp [Slice.length] at hlen; omega
    have hlt : i.val < a.length := by simpa [Slice.length] using hla
    obtain ⟨e, he, hp⟩ := ok_of_spec (detail_pair_eq_spec a b i)
    rw [List.getElem?_eq_getElem hla, List.getElem?_eq_getElem hlb] at hp
    have hstep : detailEq.detail_pair_eq a b i = ok (decide (a.val[i.val] = b.val[i.val])) := by
      rw [← show e = decide (a.val[i.val] = b.val[i.val]) from hp]
      exact he
    rw [hstep]
    by_cases heq : a.val[i.val] = b.val[i.val]
    · simp only [bind_ok, decide_eq_true_eq, ite_eq_left heq, lift]
      have hj : (core.num.Usize.wrapping_add i 1#usize).val = i.val + 1 := by
        apply usize_wadd
        have h1 := slice_len_le_max a
        rw [show (1#usize).val = 1 from rfl]
        omega
      apply WP.spec_mono (ih (a.length - (core.num.Usize.wrapping_add i 1#usize).val)
        (by omega) _ rfl (by omega))
      intro r hr
      rw [hr, hj, decide_eq_decide, drop_eq_iff hla hlb]
      simp [heq]
    · simp only [bind_ok, decide_eq_true_eq, ite_eq_right heq, WP.spec_ok]
      symm
      rw [decide_eq_false_iff_not, drop_eq_iff hla hlb]
      simp [heq]
  · rw [ite_eq_right hin]
    change ¬ i.val < (Slice.len a).val at hin
    have hge : a.val.length ≤ i.val := by simpa [Slice.len, Slice.length] using Nat.le_of_not_gt hin
    have hgb : b.val.length ≤ i.val := by simp [Slice.length] at hlen; omega
    simp [List.drop_of_length_le hge, List.drop_of_length_le hgb]

theorem compare_pairs_spec (a b : Slice (Slice U8)) (hlen : a.length = b.length) :
    status.compare_pairs detailEq a b (Slice.len a) ⦃ r => r = decide (a.val = b.val) ⦄ := by
  unfold status.compare_pairs
  apply WP.spec_mono (compare_pairs_loop_spec a b hlen _ 0#usize rfl (by simp))
  intro r hr
  simpa using hr

@[step]
theorem details_eq_spec (a b : Slice (Slice U8)) :
    status.details_eq a b ⦃ r => r = decide (a.val = b.val) ⦄ := by
  unfold status.details_eq
  dsimp only
  split
  · rename_i h
    simp only [WP.spec_ok]
    symm
    simp only [decide_eq_false_iff_not]
    intro heq
    simp only [bne_iff_ne, ne_eq] at h
    apply h
    apply UScalar.eq_of_val_eq
    simp [Slice.len, heq]
  · rename_i h
    have hlen : a.length = b.length := by
      simp only [bne_iff_ne, ne_eq, Decidable.not_not] at h
      have := congrArg (·.val) h
      simpa [Slice.len, Slice.length] using this
    exact compare_pairs_spec a b hlen

@[step]
theorem message_eq_spec (a b : Option Str) :
    status.message_eq a b ⦃ r => r = decide (a = b) ⦄ := by
  unfold status.message_eq
  cases a with
  | none => cases b <;> simp
  | some x =>
    cases b with
    | none => simp
    | some y =>
      simp only
      step with str_as_bytes_spec as ⟨s1, h1⟩
      step with str_as_bytes_spec as ⟨s2, h2⟩
      subst h1 h2
      apply WP.spec_mono (bytes_eq_spec _ _)
      intro r hr
      rw [hr, decide_eq_decide]
      exact ⟨fun h => by rw [h], fun h => Option.some.inj h⟩

theorem ustatus_eq_spec (a b : status.UStatus) :
    status.UStatus.Insts.CoreCmpPartialEqUStatus.eq a b ⦃ r =>
      r = decide (a.status_code.raw = b.status_code.raw ∧
        a.developer_message = b.developer_message ∧ a.detail_payloads.val = b.detail_payloads.val) ∧
      ∀ A B, Rel a A → Rel b B → r = decide (A = B) ⦄ := by
  unfold status.UStatus.Insts.CoreCmpPartialEqUStatus.eq
  have key : ∀ A B, Rel a A → Rel b B →
      (A = B ↔ a.status_code.raw = b.status_code.raw ∧
        a.developer_message = b.developer_message ∧ a.detail_payloads.val = b.detail_payloads.val) := by
    intro A B hA hB
    obtain ⟨ac, am, ad⟩ := hA
    obtain ⟨bc, bm, bd⟩ := hB
    rcases A with ⟨Ac, Am, Ad⟩
    rcases B with ⟨Bc, Bm, Bd⟩
    simp only at ac am ad bc bm bd
    simp only [UStatus.mk.injEq]
    rw [← ac, ← bc, ← ad, ← bd, absI32_inj, ← msgRel_eq am bm]
    exact ⟨fun ⟨h1, h2, h3⟩ => ⟨h1, h2, map_absBytes_inj h3⟩,
      fun ⟨h1, h2, h3⟩ => ⟨h1, h2, by rw [h3]⟩⟩
  step with status_code_eq_spec as ⟨c, hc⟩
  split
  · rename_i h1
    subst hc
    simp only [decide_eq_true_eq, absI32_inj] at h1
    step as ⟨m, hm⟩
    subst hm
    split
    · rename_i h2
      simp only [decide_eq_true_eq] at h2
      apply WP.spec_mono (details_eq_spec _ _)
      intro r hr
      refine ⟨by rw [hr]; simp [h1, h2], fun A B hA hB => ?_⟩
      rw [hr, decide_eq_decide, key A B hA hB]
      simp [h1, h2]
    · rename_i h2
      simp only [decide_eq_true_eq] at h2
      simp only [WP.spec_ok]
      refine ⟨by simp [h2], fun A B hA hB => ?_⟩
      symm; simp only [decide_eq_false_iff_not]
      rw [key A B hA hB]; tauto
  · rename_i h1
    subst hc
    simp only [decide_eq_true_eq, absI32_inj] at h1
    simp only [WP.spec_ok]
    refine ⟨by simp [h1], fun A B hA hB => ?_⟩
    symm; simp only [decide_eq_false_iff_not]
    rw [key A B hA hB]; tauto

/-! ## Fault classification, `NonZeroStatusCode`, `RefusalCode`, and canonical constants -/

instance : DecidableEq status.FaultClass := fun a b => by
  cases a <;> cases b <;> first | exact isTrue rfl | exact isFalse (fun h => by cases h)

theorem fault_class_as_u8_spec (f : status.FaultClass) :
    status.FaultClass.impl.as_u8 f =
      ok (match f with
          | .Transient => 1#u8
          | .Capacity => 2#u8
          | .ProtocolViolation => 3#u8
          | .Security => 4#u8
          | .Unsupported => 5#u8
          | .Integrity => 6#u8) := by
  cases f <;> rfl

theorem fault_class_predicates_spec (f : status.FaultClass) :
    status.FaultClass.impl.is_retryable f = ok (decide (f = .Transient ∨ f = .Capacity)) ∧
    status.FaultClass.impl.is_capacity f = ok (decide (f = .Capacity)) ∧
    status.FaultClass.impl.is_protocol_violation f = ok (decide (f = .ProtocolViolation)) ∧
    status.FaultClass.impl.is_security f = ok (decide (f = .Security)) ∧
    status.FaultClass.impl.is_integrity_fault f = ok (decide (f = .Integrity)) := by
  cases f <;> refine ⟨?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [status.FaultClass.impl.is_retryable, status.FaultClass.impl.is_capacity,
      status.FaultClass.impl.is_protocol_violation, status.FaultClass.impl.is_security,
      status.FaultClass.impl.is_integrity_fault]

/-- Canonical fault class for each `UCode` (`none` for `Ok`). -/
def ucodeFaultClass : status.UCode → Option status.FaultClass
  | .Ok => none
  | .Cancelled | .Unimplemented => some .Unsupported
  | .Unknown | .Internal | .DataLoss => some .Integrity
  | .InvalidArgument | .NotFound | .AlreadyExists | .FailedPrecondition | .OutOfRange =>
      some .ProtocolViolation
  | .DeadlineExceeded | .Aborted | .Unavailable => some .Transient
  | .PermissionDenied | .Unauthenticated => some .Security
  | .ResourceExhausted => some .Capacity

theorem ucode_fault_class_spec (c : status.UCode) :
    status.UCode.impl.fault_class c = ok (ucodeFaultClass c) := by
  cases c <;> rfl

theorem ucode_fault_predicates_spec (c : status.UCode) :
    status.UCode.impl.is_retryable c =
      ok (decide (ucodeFaultClass c = some .Transient ∨ ucodeFaultClass c = some .Capacity)) ∧
    status.UCode.impl.is_capacity c = ok (decide (ucodeFaultClass c = some .Capacity)) ∧
    status.UCode.impl.is_protocol_violation c =
      ok (decide (ucodeFaultClass c = some .ProtocolViolation)) ∧
    status.UCode.impl.is_security c = ok (decide (ucodeFaultClass c = some .Security)) ∧
    status.UCode.impl.is_integrity_fault c = ok (decide (ucodeFaultClass c = some .Integrity)) := by
  cases c <;> refine ⟨?_, ?_, ?_, ?_, ?_⟩ <;>
    simp [status.UCode.impl.is_retryable, status.UCode.impl.is_capacity,
      status.UCode.impl.is_protocol_violation, status.UCode.impl.is_security,
      status.UCode.impl.is_integrity_fault, status.UCode.impl.fault_class,
      status.FaultClass.impl.is_retryable, status.FaultClass.impl.is_capacity,
      status.FaultClass.impl.is_protocol_violation, status.FaultClass.impl.is_security,
      status.FaultClass.impl.is_integrity_fault, ucodeFaultClass]

theorem ustatus_code_constants_spec :
    status.UStatusCode.impl.CANCELLED = ok ⟨1#i32⟩ ∧
    status.UStatusCode.impl.UNKNOWN = ok ⟨2#i32⟩ ∧
    status.UStatusCode.impl.DEADLINE_EXCEEDED = ok ⟨4#i32⟩ ∧
    status.UStatusCode.impl.ALREADY_EXISTS = ok ⟨6#i32⟩ ∧
    status.UStatusCode.impl.PERMISSION_DENIED = ok ⟨7#i32⟩ ∧
    status.UStatusCode.impl.ABORTED = ok ⟨10#i32⟩ ∧
    status.UStatusCode.impl.UNIMPLEMENTED = ok ⟨12#i32⟩ ∧
    status.UStatusCode.impl.UNAVAILABLE = ok ⟨14#i32⟩ ∧
    status.UStatusCode.impl.DATA_LOSS = ok ⟨15#i32⟩ ∧
    status.UStatusCode.impl.UNAUTHENTICATED = ok ⟨16#i32⟩ := by
  simp [status.UStatusCode.impl.CANCELLED, status.UStatusCode.impl.UNKNOWN,
    status.UStatusCode.impl.DEADLINE_EXCEEDED, status.UStatusCode.impl.ALREADY_EXISTS,
    status.UStatusCode.impl.PERMISSION_DENIED, status.UStatusCode.impl.ABORTED,
    status.UStatusCode.impl.UNIMPLEMENTED, status.UStatusCode.impl.UNAVAILABLE,
    status.UStatusCode.impl.DATA_LOSS, status.UStatusCode.impl.UNAUTHENTICATED,
    status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

theorem refusal_code_constants_spec :
    status.RefusalCode.impl.CANCELLED = ⟨.Cancelled⟩ ∧
    status.RefusalCode.impl.UNKNOWN = ⟨.Unknown⟩ ∧
    status.RefusalCode.impl.INVALID_ARGUMENT = ⟨.InvalidArgument⟩ ∧
    status.RefusalCode.impl.DEADLINE_EXCEEDED = ⟨.DeadlineExceeded⟩ ∧
    status.RefusalCode.impl.NOT_FOUND = ⟨.NotFound⟩ ∧
    status.RefusalCode.impl.ALREADY_EXISTS = ⟨.AlreadyExists⟩ ∧
    status.RefusalCode.impl.PERMISSION_DENIED = ⟨.PermissionDenied⟩ ∧
    status.RefusalCode.impl.RESOURCE_EXHAUSTED = ⟨.ResourceExhausted⟩ ∧
    status.RefusalCode.impl.FAILED_PRECONDITION = ⟨.FailedPrecondition⟩ ∧
    status.RefusalCode.impl.ABORTED = ⟨.Aborted⟩ ∧
    status.RefusalCode.impl.OUT_OF_RANGE = ⟨.OutOfRange⟩ ∧
    status.RefusalCode.impl.UNIMPLEMENTED = ⟨.Unimplemented⟩ ∧
    status.RefusalCode.impl.INTERNAL = ⟨.Internal⟩ ∧
    status.RefusalCode.impl.UNAVAILABLE = ⟨.Unavailable⟩ ∧
    status.RefusalCode.impl.DATA_LOSS = ⟨.DataLoss⟩ ∧
    status.RefusalCode.impl.UNAUTHENTICATED = ⟨.Unauthenticated⟩ := by
  simp [status.RefusalCode.impl.CANCELLED, status.RefusalCode.impl.UNKNOWN,
    status.RefusalCode.impl.INVALID_ARGUMENT, status.RefusalCode.impl.DEADLINE_EXCEEDED,
    status.RefusalCode.impl.NOT_FOUND, status.RefusalCode.impl.ALREADY_EXISTS,
    status.RefusalCode.impl.PERMISSION_DENIED, status.RefusalCode.impl.RESOURCE_EXHAUSTED,
    status.RefusalCode.impl.FAILED_PRECONDITION, status.RefusalCode.impl.ABORTED,
    status.RefusalCode.impl.OUT_OF_RANGE, status.RefusalCode.impl.UNIMPLEMENTED,
    status.RefusalCode.impl.INTERNAL, status.RefusalCode.impl.UNAVAILABLE,
    status.RefusalCode.impl.DATA_LOSS, status.RefusalCode.impl.UNAUTHENTICATED]

theorem nonzero_status_code_constants_spec :
    status.NonZeroStatusCode.impl.CANCELLED = ⟨1#i32⟩ ∧
    status.NonZeroStatusCode.impl.UNKNOWN = ⟨2#i32⟩ ∧
    status.NonZeroStatusCode.impl.INVALID_ARGUMENT = ⟨3#i32⟩ ∧
    status.NonZeroStatusCode.impl.DEADLINE_EXCEEDED = ⟨4#i32⟩ ∧
    status.NonZeroStatusCode.impl.NOT_FOUND = ⟨5#i32⟩ ∧
    status.NonZeroStatusCode.impl.ALREADY_EXISTS = ⟨6#i32⟩ ∧
    status.NonZeroStatusCode.impl.PERMISSION_DENIED = ⟨7#i32⟩ ∧
    status.NonZeroStatusCode.impl.RESOURCE_EXHAUSTED = ⟨8#i32⟩ ∧
    status.NonZeroStatusCode.impl.FAILED_PRECONDITION = ⟨9#i32⟩ ∧
    status.NonZeroStatusCode.impl.ABORTED = ⟨10#i32⟩ ∧
    status.NonZeroStatusCode.impl.OUT_OF_RANGE = ⟨11#i32⟩ ∧
    status.NonZeroStatusCode.impl.UNIMPLEMENTED = ⟨12#i32⟩ ∧
    status.NonZeroStatusCode.impl.INTERNAL = ⟨13#i32⟩ ∧
    status.NonZeroStatusCode.impl.UNAVAILABLE = ⟨14#i32⟩ ∧
    status.NonZeroStatusCode.impl.DATA_LOSS = ⟨15#i32⟩ ∧
    status.NonZeroStatusCode.impl.UNAUTHENTICATED = ⟨16#i32⟩ := by
  simp [status.NonZeroStatusCode.impl.CANCELLED, status.NonZeroStatusCode.impl.UNKNOWN,
    status.NonZeroStatusCode.impl.INVALID_ARGUMENT, status.NonZeroStatusCode.impl.DEADLINE_EXCEEDED,
    status.NonZeroStatusCode.impl.NOT_FOUND, status.NonZeroStatusCode.impl.ALREADY_EXISTS,
    status.NonZeroStatusCode.impl.PERMISSION_DENIED, status.NonZeroStatusCode.impl.RESOURCE_EXHAUSTED,
    status.NonZeroStatusCode.impl.FAILED_PRECONDITION, status.NonZeroStatusCode.impl.ABORTED,
    status.NonZeroStatusCode.impl.OUT_OF_RANGE, status.NonZeroStatusCode.impl.UNIMPLEMENTED,
    status.NonZeroStatusCode.impl.INTERNAL, status.NonZeroStatusCode.impl.UNAVAILABLE,
    status.NonZeroStatusCode.impl.DATA_LOSS, status.NonZeroStatusCode.impl.UNAUTHENTICATED]

theorem nonzero_from_raw_spec (raw : I32) :
    status.NonZeroStatusCode.impl.from_raw raw =
      ok (if raw = 0#i32 then none else some ⟨raw⟩) := by
  unfold status.NonZeroStatusCode.impl.from_raw
  split_ifs <;> rfl

theorem nonzero_from_code_spec (c : status.UCode) :
    ∃ r, status.NonZeroStatusCode.impl.from_code c = ok r ∧
      (c = .Ok → r = none) ∧
      (c ≠ .Ok → ∃ nz, r = some nz ∧ absI32 nz.raw = ofUCode (absUCode c) ∧ nz.raw ≠ 0#i32) := by
  cases c <;>
    simp only [status.NonZeroStatusCode.impl.from_code, status.UCode.impl.is_ok,
      status.UCode.impl.to_i32, bind_ok, ↓reduceIte, Bool.false_eq_true]
  · exact ⟨none, rfl, fun _ => rfl, fun h => absurd rfl h⟩
  all_goals
    exact ⟨_, rfl, (fun h => by cases h), fun _ => ⟨_, rfl, by decide, by decide⟩⟩

theorem nonzero_from_refusal_spec (rc : status.RefusalCode) :
    ∃ nz, status.NonZeroStatusCode.impl.from_refusal rc = ok nz ∧
      absI32 nz.raw = ofUCode (absUCode rc.refused_code) := by
  rcases rc with ⟨c⟩
  cases c <;>
    simp only [status.NonZeroStatusCode.impl.from_refusal, status.RefusalCode.impl.code,
      status.UCode.impl.to_i32, bind_ok, ok.injEq, exists_eq_left'] <;>
    decide

theorem nonzero_from_status_spec (s : status.UStatusCode) :
    status.NonZeroStatusCode.impl.from_status s =
      ok (if s.raw = 0#i32 then none else some ⟨s.raw⟩) :=
  nonzero_from_raw_spec s.raw

theorem nonzero_from_status_or_internal_spec (s : status.UStatusCode) :
    ∃ nz, status.NonZeroStatusCode.impl.from_status_or_internal s = ok nz ∧
      nz.raw = (if s.raw = 0#i32 then 13#i32 else s.raw) ∧ nz.raw ≠ 0#i32 := by
  unfold status.NonZeroStatusCode.impl.from_status_or_internal status.UStatusCode.impl.is_ok
  by_cases h : s.raw = 0#i32
  · exact ⟨⟨13#i32⟩, by simp [h, status.NonZeroStatusCode.impl.INTERNAL], by simp [h], by decide⟩
  · exact ⟨⟨s.raw⟩, by simp [h], by simp [h], h⟩

/-- Canonical fault class for each `UPProtocol.UCode` (`none` for `.ok`). -/
def specUCodeFaultClass : UPProtocol.UCode → Option status.FaultClass
  | .ok => none
  | .cancelled | .unimplemented => some .Unsupported
  | .unknown | .internal | .dataLoss => some .Integrity
  | .invalidArgument | .notFound | .alreadyExists | .failedPrecondition | .outOfRange =>
      some .ProtocolViolation
  | .deadlineExceeded | .aborted | .unavailable => some .Transient
  | .permissionDenied | .unauthenticated => some .Security
  | .resourceExhausted => some .Capacity

private theorem specUCodeFaultClass_absUCode (c : status.UCode) :
    specUCodeFaultClass (absUCode c) = ucodeFaultClass c := by
  cases c <;> rfl

/-- Exact fault class assigned to a `NonZeroStatusCode` from its raw code (unknown or zero raw
codes fail closed to `.Integrity`). -/
def nonzeroFaultClass (raw : I32) : status.FaultClass :=
  ((({ code := absI32 raw } : UStatus).ucode?).bind specUCodeFaultClass).getD .Integrity

/-- Exact fault class assigned to a `UStatusCode` (`none` for `0`, otherwise `some (nonzeroFaultClass raw)`). -/
def statusCodeFaultClass (raw : I32) : Option status.FaultClass :=
  if raw = 0#i32 then none else some (nonzeroFaultClass raw)

private theorem statusCodeFaultClass_eq_capacity_iff (raw : I32) :
    statusCodeFaultClass raw = some .Capacity ↔ raw = 8#i32 := by
  unfold statusCodeFaultClass nonzeroFaultClass
  by_cases h0 : raw = 0#i32
  · simp only [h0, ↓reduceIte, reduceCtorEq, false_iff]
    decide
  · simp only [h0, ↓reduceIte, Option.some.injEq]
    cases hu : ({ code := absI32 raw } : UStatus).ucode? with
    | none =>
      simp only [Option.bind_none, Option.getD_none, reduceCtorEq, false_iff]
      intro h8; subst h8
      have hcap : ({ code := absI32 8#i32 } : UStatus).ucode? = some .resourceExhausted := by
        rw [ucode?_absI32]; decide
      rw [hcap] at hu; cases hu
    | some c =>
      cases c with
      | resourceExhausted =>
        simp only [Option.bind_some, specUCodeFaultClass, Option.getD_some, true_iff]
        rw [ucode?_absI32] at hu
        by_cases hge : 0 ≤ raw.val
        · simp only [hge, ↓reduceIte] at hu
          have hv : raw.val = 8 := by
            have hnat : raw.val.toNat = 8 := by
              unfold UPProtocol.UCode.ofNat? at hu
              cases hn : raw.val.toNat with
              | zero => rw [hn] at hu; cases hu
              | succ n =>
                match n with
                | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 =>
                  rw [hn] at hu; cases hu
                | 7 => rfl
                | n' + 16 => rw [hn] at hu; cases hu
            omega
          exact IScalar.eq_of_val_eq hv
        · simp only [hge, ↓reduceIte] at hu; cases hu
      | ok | cancelled | unknown | invalidArgument | deadlineExceeded | notFound | alreadyExists
      | permissionDenied | failedPrecondition | aborted | outOfRange | unimplemented | internal
      | unavailable | dataLoss | unauthenticated =>
        simp only [Option.bind_some, specUCodeFaultClass, Option.getD_none, Option.getD_some,
          reduceCtorEq, false_iff]
        intro h8; subst h8
        have hcap : ({ code := absI32 8#i32 } : UStatus).ucode? = some .resourceExhausted := by
          rw [ucode?_absI32]; decide
        rw [hcap] at hu; cases hu

theorem nonzero_accessors_spec (nz : status.NonZeroStatusCode) :
    status.NonZeroStatusCode.impl.raw_code nz = ok nz.raw ∧
    status.NonZeroStatusCode.impl.as_status_code nz = ok ⟨nz.raw⟩ ∧
    (∃ c, status.NonZeroStatusCode.impl.canonical_code nz = ok c ∧
      c.map absUCode = ({ code := absI32 nz.raw } : UStatus).ucode?) ∧
    (∃ rc, status.NonZeroStatusCode.impl.refusal_code nz = ok rc ∧
      rc.map (fun x => absUCode x.refused_code) =
        (({ code := absI32 nz.raw } : UStatus).ucode?.bind refusal?).map Subtype.val) := by
  obtain ⟨c, hc, hcm⟩ := ok_of_spec (from_i32_spec nz.raw)
  refine ⟨rfl, rfl, ⟨c, hc, hcm⟩, ?_⟩
  unfold status.NonZeroStatusCode.impl.refusal_code
  rw [hc, bind_ok, ← hcm]
  cases c with
  | none => exact ⟨none, rfl, rfl⟩
  | some code =>
    obtain ⟨rc, hrc, hrcm⟩ := ok_of_spec (refusal_from_code_spec code)
    exact ⟨rc, hrc, by simpa using hrcm⟩

theorem nonzero_fault_class_spec (nz : status.NonZeroStatusCode) :
    status.NonZeroStatusCode.impl.fault_class nz = ok (nonzeroFaultClass nz.raw) ∧
    status.NonZeroStatusCode.impl.is_retryable nz =
      ok (decide (nonzeroFaultClass nz.raw = .Transient ∨ nonzeroFaultClass nz.raw = .Capacity)) ∧
    status.NonZeroStatusCode.impl.is_capacity nz =
      ok (decide (nonzeroFaultClass nz.raw = .Capacity)) ∧
    status.NonZeroStatusCode.impl.is_protocol_violation nz =
      ok (decide (nonzeroFaultClass nz.raw = .ProtocolViolation)) ∧
    status.NonZeroStatusCode.impl.is_security nz =
      ok (decide (nonzeroFaultClass nz.raw = .Security)) ∧
    status.NonZeroStatusCode.impl.is_integrity_fault nz =
      ok (decide (nonzeroFaultClass nz.raw = .Integrity)) := by
  obtain ⟨c, hc, hcm⟩ := ok_of_spec (from_i32_spec nz.raw)
  have hfc : status.NonZeroStatusCode.impl.fault_class nz = ok (nonzeroFaultClass nz.raw) := by
    unfold status.NonZeroStatusCode.impl.fault_class nonzeroFaultClass
    rw [hc, bind_ok, ← hcm]
    cases c with
    | none => rfl
    | some code =>
      dsimp only
      rw [ucode_fault_class_spec, bind_ok, Option.map_some, Option.bind_some,
        specUCodeFaultClass_absUCode]
      cases ucodeFaultClass code <;> rfl
  obtain ⟨h1, h2, h3, h4, h5⟩ := fault_class_predicates_spec (nonzeroFaultClass nz.raw)
  refine ⟨hfc, ?_, ?_, ?_, ?_, ?_⟩
  · unfold status.NonZeroStatusCode.impl.is_retryable; rw [hfc, bind_ok]; exact h1
  · unfold status.NonZeroStatusCode.impl.is_capacity; rw [hfc, bind_ok]; exact h2
  · unfold status.NonZeroStatusCode.impl.is_protocol_violation; rw [hfc, bind_ok]; exact h3
  · unfold status.NonZeroStatusCode.impl.is_security; rw [hfc, bind_ok]; exact h4
  · unfold status.NonZeroStatusCode.impl.is_integrity_fault; rw [hfc, bind_ok]; exact h5

theorem refusal_code_to_nonzero_and_faults_spec (rc : status.RefusalCode) :
    (∃ nz, status.RefusalCode.impl.to_nonzero rc = ok nz ∧
      absI32 nz.raw = ofUCode (absUCode rc.refused_code)) ∧
    status.RefusalCode.impl.fault_class rc =
      ok ((ucodeFaultClass rc.refused_code).getD .Integrity) ∧
    status.RefusalCode.impl.is_retryable rc =
      ok (decide (ucodeFaultClass rc.refused_code = some .Transient ∨
        ucodeFaultClass rc.refused_code = some .Capacity)) ∧
    status.RefusalCode.impl.is_capacity rc =
      ok (decide (ucodeFaultClass rc.refused_code = some .Capacity)) ∧
    status.RefusalCode.impl.is_protocol_violation rc =
      ok (decide (ucodeFaultClass rc.refused_code = some .ProtocolViolation)) ∧
    status.RefusalCode.impl.is_security rc =
      ok (decide (ucodeFaultClass rc.refused_code = some .Security)) ∧
    status.RefusalCode.impl.is_integrity_fault rc =
      ok (decide (ucodeFaultClass rc.refused_code = some .Integrity)) := by
  refine ⟨nonzero_from_refusal_spec rc, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · unfold status.RefusalCode.impl.fault_class
    rw [ucode_fault_class_spec, bind_ok]
    cases ucodeFaultClass rc.refused_code <;> rfl
  · exact (ucode_fault_predicates_spec rc.refused_code).1
  · exact (ucode_fault_predicates_spec rc.refused_code).2.1
  · exact (ucode_fault_predicates_spec rc.refused_code).2.2.1
  · exact (ucode_fault_predicates_spec rc.refused_code).2.2.2.1
  · exact (ucode_fault_predicates_spec rc.refused_code).2.2.2.2

theorem status_code_refusal_and_nonzero_spec (s : status.UStatusCode) :
    status.UStatusCode.impl.to_nonzero s =
      ok (if s.raw = 0#i32 then none else some ⟨s.raw⟩) ∧
    (∃ rc, status.UStatusCode.impl.refusal_code s = ok rc ∧
      rc.map (fun x => absUCode x.refused_code) =
        (({ code := absI32 s.raw } : UStatus).ucode?.bind refusal?).map Subtype.val) := by
  refine ⟨nonzero_from_raw_spec s.raw, ?_⟩
  obtain ⟨c, hc, hcm⟩ := ok_of_spec (status_code_canonical_code_spec s)
  unfold status.UStatusCode.impl.refusal_code
  rw [hc, bind_ok, ← hcm]
  cases c with
  | none => exact ⟨none, rfl, rfl⟩
  | some code =>
    obtain ⟨rc, hrc, hrcm⟩ := ok_of_spec (refusal_from_code_spec code)
    exact ⟨rc, hrc, by simpa using hrcm⟩

theorem status_code_fault_class_spec (s : status.UStatusCode) :
    status.UStatusCode.impl.fault_class s = ok (statusCodeFaultClass s.raw) ∧
    status.UStatusCode.impl.is_retryable s =
      ok (decide (statusCodeFaultClass s.raw = some .Transient ∨
        statusCodeFaultClass s.raw = some .Capacity)) ∧
    status.UStatusCode.impl.is_capacity s =
      ok (decide (statusCodeFaultClass s.raw = some .Capacity)) ∧
    status.UStatusCode.impl.is_protocol_violation s =
      ok (decide (statusCodeFaultClass s.raw = some .ProtocolViolation)) ∧
    status.UStatusCode.impl.is_security s =
      ok (decide (statusCodeFaultClass s.raw = some .Security)) ∧
    status.UStatusCode.impl.is_integrity_fault s =
      ok (decide (statusCodeFaultClass s.raw = some .Integrity)) := by
  obtain ⟨c, hc, hcm⟩ := ok_of_spec (status_code_canonical_code_spec s)
  have hfc : status.UStatusCode.impl.fault_class s = ok (statusCodeFaultClass s.raw) := by
    unfold status.UStatusCode.impl.fault_class statusCodeFaultClass nonzeroFaultClass
    by_cases h0 : s.raw = 0#i32
    · simp [h0]
    · simp only [h0, ↓reduceIte, hc, bind_ok, ← hcm]
      cases c with
      | none => rfl
      | some code =>
        dsimp only
        rw [ucode_fault_class_spec, Option.map_some, Option.bind_some, specUCodeFaultClass_absUCode]
        cases hcode : code with
        | Ok =>
          exfalso
          rw [hcode] at hcm
          have := (ucode?_eq_ok_iff s.raw).mp hcm.symm
          exact h0 (IScalar.eq_of_val_eq ((absI32_eq_zero s.raw).mp this))
        | Cancelled | Unknown | InvalidArgument | DeadlineExceeded | NotFound | AlreadyExists
        | PermissionDenied | ResourceExhausted | FailedPrecondition | Aborted | OutOfRange
        | Unimplemented | Internal | Unavailable | DataLoss | Unauthenticated =>
          rfl
  refine ⟨hfc, ?_, ?_, ?_, ?_, ?_⟩
  · unfold status.UStatusCode.impl.is_retryable
    rw [hfc, bind_ok]
    cases h : statusCodeFaultClass s.raw with
    | none => rfl
    | some f => simpa using (fault_class_predicates_spec f).1
  · unfold status.UStatusCode.impl.is_capacity
    rw [decide_eq_decide.mpr (statusCodeFaultClass_eq_capacity_iff s.raw)]
  · unfold status.UStatusCode.impl.is_protocol_violation
    rw [hfc, bind_ok]
    cases h : statusCodeFaultClass s.raw with
    | none => rfl
    | some f => simpa using (fault_class_predicates_spec f).2.2.1
  · unfold status.UStatusCode.impl.is_security
    rw [hfc, bind_ok]
    cases h : statusCodeFaultClass s.raw with
    | none => rfl
    | some f => simpa using (fault_class_predicates_spec f).2.2.2.1
  · unfold status.UStatusCode.impl.is_integrity_fault
    rw [hfc, bind_ok]
    cases h : statusCodeFaultClass s.raw with
    | none => rfl
    | some f => simpa using (fault_class_predicates_spec f).2.2.2.2

theorem ustatus_with_code_message_spec (code : status.UStatusCode) (msg : Str) :
    ∃ r, status.UStatus.impl.with_code_message code msg = ok r ∧
      r.status_code = code ∧ r.developer_message = some msg ∧ r.detail_payloads.val = [] := by
  let d : Slice (Slice U8) := Array.to_slice (Std.Array.empty (Slice U8))
  let r0 : status.UStatus := { status_code := code, developer_message := some msg, detail_payloads := d }
  refine ⟨r0, by simp [r0, d, status.UStatus.impl.with_code_message, lift], rfl, rfl, ?_⟩
  simp [r0, d, Array.to_slice, Std.Array.empty]

theorem fault_class_clone_spec (f : status.FaultClass) :
    status.FaultClass.Insts.CoreCloneClone.clone f = ok f := rfl

theorem nonzero_status_code_clone_spec (nz : status.NonZeroStatusCode) :
    status.NonZeroStatusCode.Insts.CoreCloneClone.clone nz = ok nz := rfl

end UpCoreStatusHex
