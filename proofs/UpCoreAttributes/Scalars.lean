-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Trace

/-!
# Message types, priorities and encoding identifiers
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## Abstractions -/

/-- Rust `Option<UMessageType>` as the specification's `UMessageType`: `None` is the unset
kind. -/
def absKind : Option attributes.kind.UMessageType → UMessageType
  | none => .unspecified
  | some .Publish => .publish
  | some .Request => .request
  | some .Response => .response
  | some .Notification => .notification

/-- Rust `Option<UPriority>` as the specification's `UPriority`: `None` is the unset class. -/
def absPriority : Option attributes.kind.UPriority → UPriority
  | none => .unspecified
  | some .CS0 => .cs0
  | some .CS1 => .cs1
  | some .CS2 => .cs2
  | some .CS3 => .cs3
  | some .CS4 => .cs4
  | some .CS5 => .cs5
  | some .CS6 => .cs6

/-- A Rust `RefusalCode` is a `UCode` behind a private field. Only `RefusalCode::from_code`
builds one, and it never builds `Ok` (C4 `refusal_nonzero`). -/
def RefusalWf (c : status.RefusalCode) : Prop := absUCode c.refused_code ≠ .ok

/-- A well-formed Rust `RefusalCode` as the specification's subtype of non-`ok` codes. -/
def absRefusal (c : status.RefusalCode) (h : RefusalWf c) : RefusalCode :=
  ⟨absUCode c.refused_code, h⟩

/-- Rust `EncodingClass` as the specification's. -/
def absEncodingClass : attributes.encoding.EncodingClass → Registry.EncodingClass
  | .Contract => .contract
  | .Registry => .registry
  | .Reserved => .reserved
  | .PrivateUse => .privateUse

/-! ## `Int32` literals -/

theorem absI32_eq_0 (n : I32) : absI32 n = 0 ↔ n = 0#i32 := by
  rw [show (0 : Int32) = absI32 0#i32 by decide, absI32_inj]
theorem absI32_eq_1 (n : I32) : absI32 n = 1 ↔ n = 1#i32 := by
  rw [show (1 : Int32) = absI32 1#i32 by decide, absI32_inj]
theorem absI32_eq_2 (n : I32) : absI32 n = 2 ↔ n = 2#i32 := by
  rw [show (2 : Int32) = absI32 2#i32 by decide, absI32_inj]
theorem absI32_eq_3 (n : I32) : absI32 n = 3 ↔ n = 3#i32 := by
  rw [show (3 : Int32) = absI32 3#i32 by decide, absI32_inj]
theorem absI32_eq_4 (n : I32) : absI32 n = 4 ↔ n = 4#i32 := by
  rw [show (4 : Int32) = absI32 4#i32 by decide, absI32_inj]
theorem absI32_eq_5 (n : I32) : absI32 n = 5 ↔ n = 5#i32 := by
  rw [show (5 : Int32) = absI32 5#i32 by decide, absI32_inj]
theorem absI32_eq_6 (n : I32) : absI32 n = 6 ↔ n = 6#i32 := by
  rw [show (6 : Int32) = absI32 6#i32 by decide, absI32_inj]
theorem absI32_eq_7 (n : I32) : absI32 n = 7 ↔ n = 7#i32 := by
  rw [show (7 : Int32) = absI32 7#i32 by decide, absI32_inj]

/-! ## Message types -/

theorem message_type_to_i32_spec (k : attributes.kind.UMessageType) :
    ∃ r, attributes.kind.UMessageType.impl.to_i32 k = ok r ∧
      absI32 r = (descriptor (absKind (some k))).1 := by
  cases k <;> exact ⟨_, rfl, by decide⟩

theorem as_cloud_event_str_spec (k : attributes.kind.UMessageType) :
    ∃ r, attributes.kind.UMessageType.impl.as_cloud_event_str k = ok r ∧
      some (absString r) = (descriptor (absKind (some k))).2 := by
  have hstr : ∀ (s : String) (h : s.toByteArray.size ≤ U32.max),
      s.toList.all (fun c => decide (c.toNat < 128)) = true →
      absString (toStr s h) = s := by
    intro s h hasc
    change String.ofList (absChars (toStr s h).val) = s
    rw [absChars_toStr_ascii s h hasc, String.ofList_toList]
  cases k <;> refine ⟨_, rfl, ?_⟩ <;>
    (simp only [absKind, descriptor]; rw [hstr _ _ (by decide)])

/-- `from_i32` reads `kind?`, and its only error is `UnknownMessageType`. -/
theorem message_type_from_i32_spec (n : I32) :
    ∃ r, attributes.kind.UMessageType.impl.from_i32 n = ok r ∧
      (okValue r).map absKind = kind? (absI32 n) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.UnknownMessageType := by
  unfold attributes.kind.UMessageType.impl.from_i32
  simp only [kind?, absI32_eq_0, absI32_eq_1, absI32_eq_2, absI32_eq_3, absI32_eq_4]
  split
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · rename_i h0 h1 h2 h3 h4
    have n0 : ¬ n = 0#i32 := fun h => h0 h
    have n1 : ¬ n = 1#i32 := fun h => h1 h
    have n2 : ¬ n = 2#i32 := fun h => h2 h
    have n3 : ¬ n = 3#i32 := fun h => h3 h
    have n4 : ¬ n = 4#i32 := fun h => h4 h
    exact ⟨_, rfl, by simp [okValue, n0, n1, n2, n3, n4], by simp⟩

theorem message_type_as_wire_u8_spec (k : attributes.kind.UMessageType) :
    ∃ r, attributes.kind.UMessageType.impl.as_wire_u8 k = ok r ∧
      Int32.ofNat r.val = (descriptor (absKind (some k))).1 := by
  cases k <;> exact ⟨_, rfl, by decide⟩

/-- `from_wire_u8` matches `kind?` on byte discriminants `0..=4` and refuses `5..=255`
with `UnknownMessageType`. -/
theorem message_type_from_wire_u8_spec (raw : U8) :
    ∃ r, attributes.kind.UMessageType.impl.from_wire_u8 raw = ok r ∧
      (okValue r).map absKind = kind? (Int32.ofNat raw.val) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.UnknownMessageType := by
  unfold attributes.kind.UMessageType.impl.from_wire_u8
  have hval : ∀ (k : U8), raw = k ↔ Int32.ofNat raw.val = Int32.ofNat k.val := by
    intro k
    constructor
    · rintro rfl; rfl
    · intro h
      have h1 : raw.val < 256 := raw.hBounds
      have h2 : k.val < 256 := k.hBounds
      have h3 : (Int32.ofNat raw.val).toBitVec.toNat = (Int32.ofNat k.val).toBitVec.toNat :=
        congrArg (fun x => x.toBitVec.toNat) h
      have h4 : (Int32.ofNat raw.val).toBitVec.toNat = raw.val % 2 ^ 32 := rfl
      have h5 : (Int32.ofNat k.val).toBitVec.toNat = k.val % 2 ^ 32 := rfl
      rw [h4, h5] at h3
      apply UScalar.eq_of_val_eq
      omega
  unfold kind?
  split
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · exact ⟨_, rfl, by decide, by simp⟩
  · rename_i h0 h1 h2 h3 h4
    have n0 : Int32.ofNat raw.val ≠ 0 := fun h => h0 ((hval 0#u8).mpr h)
    have n1 : Int32.ofNat raw.val ≠ 1 := fun h => h1 ((hval 1#u8).mpr h)
    have n2 : Int32.ofNat raw.val ≠ 2 := fun h => h2 ((hval 2#u8).mpr h)
    have n3 : Int32.ofNat raw.val ≠ 3 := fun h => h3 ((hval 3#u8).mpr h)
    have n4 : Int32.ofNat raw.val ≠ 4 := fun h => h4 ((hval 4#u8).mpr h)
    exact ⟨_, rfl, by simp [okValue, n0, n1, n2, n3, n4], by simp⟩

/-! ## Priorities -/

/-- `rank` as a number. -/
def rankOf (p : attributes.kind.UPriority) : U8 :=
  match p with
  | .CS0 => 1#u8
  | .CS1 => 2#u8
  | .CS2 => 3#u8
  | .CS3 => 4#u8
  | .CS4 => 5#u8
  | .CS5 => 6#u8
  | .CS6 => 7#u8

theorem rank_eq (p : attributes.kind.UPriority) :
    attributes.kind.UPriority.impl.rank p = ok (rankOf p) := by cases p <;> rfl

theorem rankOf_val (p : attributes.kind.UPriority) :
    (rankOf p).val = (absPriority (some p)).rank := by cases p <;> rfl

theorem rank_spec (p : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.impl.rank p = ok r ∧ r.val = (absPriority (some p)).rank :=
  ⟨_, rank_eq p, rankOf_val p⟩

theorem priority_to_i32_spec (p : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.impl.to_i32 p = ok r ∧
      absI32 r = Int32.ofNat (absPriority (some p)).rank := by
  unfold attributes.kind.UPriority.impl.to_i32
  rw [rank_eq]
  simp only [bind_ok]
  cases p <;> exact ⟨_, rfl, by decide⟩

/-- `Ord` is the order of the specification's ranks. -/
theorem priority_cmp_spec (a b : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.Insts.CoreCmpOrd.cmp a b = ok r ∧
      r = compare (absPriority (some a)).rank (absPriority (some b)).rank ∧
      (r ≠ .gt ↔ absPriority (some a) ≤ absPriority (some b)) := by
  unfold attributes.kind.UPriority.Insts.CoreCmpOrd.cmp
  rw [rank_eq, rank_eq]
  simp only [bind_ok]
  refine ⟨compare (absPriority (some a)).rank (absPriority (some b)).rank, ?_, rfl, ?_⟩
  · cases a <;> cases b <;> rfl
  · cases a <;> cases b <;> decide

theorem priority_partial_cmp_spec (a b : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.Insts.CoreCmpPartialOrdUPriority.partial_cmp a b = ok r ∧
      r = some (compare (absPriority (some a)).rank (absPriority (some b)).rank) := by
  unfold attributes.kind.UPriority.Insts.CoreCmpPartialOrdUPriority.partial_cmp
  obtain ⟨r, hr, hc, _⟩ := priority_cmp_spec a b
  rw [hr, hc]
  exact ⟨_, by simp only [bind_ok], rfl⟩

theorem is_rpc_eligible_eq (p : attributes.kind.UPriority) :
    attributes.kind.UPriority.impl.is_rpc_eligible p =
      ok (absPriority (some p)).isRpcEligible := by
  unfold attributes.kind.UPriority.impl.is_rpc_eligible
  rw [rank_eq]
  simp only [bind_ok, Result.ok.injEq]
  cases p <;> decide

/-- A chosen class is never the unset class, so the specification's `some .unspecified` has no
Rust counterpart. -/
theorem originate_spec (p : Option attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.impl.originate p = ok r ∧
      Int32.ofNat (absPriority (some r)).rank =
        originatePriority (p.map fun c => absPriority (some c)) := by
  cases p with
  | none => exact ⟨_, rfl, by decide⟩
  | some q => exact ⟨_, rfl, rfl⟩

theorem effective_i32_spec (n : I32) :
    ∃ r, attributes.kind.UPriority.impl.effective_i32 n = ok r ∧
      absI32 r = effectivePriority (absI32 n) := by
  unfold attributes.kind.UPriority.impl.effective_i32
  simp only [effectivePriority, absI32_eq_0]
  split_ifs
  · exact ⟨_, rfl, by decide⟩
  · exact ⟨_, rfl, rfl⟩

theorem is_rpc_priority_eq (n : I32) :
    attributes.kind.is_rpc_priority n = ok (rpcPriority (absI32 n)) := by
  have e : rpcPriority (absI32 n) = decide (n = 5#i32 ∨ n = 6#i32 ∨ n = 7#i32) := by
    rw [Bool.eq_iff_iff]
    simp [rpcPriority, absI32_eq_5, absI32_eq_6, absI32_eq_7, or_assoc]
  rw [e]
  unfold attributes.kind.is_rpc_priority
  by_cases h5 : n = 5#i32 <;> by_cases h6 : n = 6#i32 <;> simp [h5, h6]

theorem priorityInDomain_eq (n : I32) :
    priorityInDomain (absI32 n) = decide (0 ≤ n.val ∧ n.val ≤ 7) := by
  have h0 : (0 : Int32) ≤ absI32 n ↔ 0 ≤ n.val := by
    rw [show (0 : Int32) = absI32 0#i32 by decide, absI32_le]; rfl
  have h7 : absI32 n ≤ 7 ↔ n.val ≤ 7 := by
    rw [show (7 : Int32) = absI32 7#i32 by decide, absI32_le]; rfl
  simp only [priorityInDomain, h0, h7]

theorem is_known_priority_eq (n : I32) :
    attributes.kind.is_known_priority n = ok (priorityInDomain (absI32 n)) := by
  unfold attributes.kind.is_known_priority
  rw [priorityInDomain_eq]
  by_cases a : 0#i32 ≤ n <;> by_cases b : n ≤ 7#i32 <;> simp [a, b] <;> scalar_tac

/-- `from_i32` succeeds exactly on the priority domain, returns the class with that number,
and its only error is `UnknownPriority`. -/
theorem priority_from_i32_spec (n : I32) :
    ∃ r, attributes.kind.UPriority.impl.from_i32 n = ok r ∧
      (okValue r).isSome = priorityInDomain (absI32 n) ∧
      (∀ p, r = .Ok p → Int32.ofNat (absPriority p).rank = absI32 n) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.UnknownPriority := by
  unfold attributes.kind.UPriority.impl.from_i32
  rw [priorityInDomain_eq]
  split
  case h_9 =>
    rename_i h0 h1 h2 h3 h4 h5 h6 h7
    refine ⟨_, rfl, ?_, by simp, by simp⟩
    simp only [okValue, Option.isSome_none]
    symm
    rw [decide_eq_false_iff_not]
    intro hh
    have hn : n = 0#i32 ∨ n = 1#i32 ∨ n = 2#i32 ∨ n = 3#i32 ∨ n = 4#i32 ∨ n = 5#i32 ∨
        n = 6#i32 ∨ n = 7#i32 := by scalar_tac
    rcases hn with h | h | h | h | h | h | h | h
    · exact h0 h
    · exact h1 h
    · exact h2 h
    · exact h3 h
    · exact h4 h
    · exact h5 h
    · exact h6 h
    · exact h7 h
  all_goals exact ⟨_, rfl, by decide, by intro p hp; cases hp; decide, by simp⟩

/-! ## Encoding identifiers -/

/-- `class` computes `encodingClass`. -/
theorem encoding_class_spec (n : attributes.encoding.EncodingId) :
    ∃ r, attributes.encoding.EncodingId.impl.class n = ok r ∧
      absEncodingClass r = Registry.encodingClass (absU16 n) := by
  unfold attributes.encoding.EncodingId.impl.class
  simp only [Registry.encodingClass, absU16]
  by_cases h0 : n = 0#u16
  · have : n.val = 0 := by scalar_tac
    exact ⟨.Contract, by simp [h0], by simp [this, absEncodingClass]⟩
  · have h0' : ¬ n.val = 0 := by scalar_tac
    by_cases h1 : n < 57344#u16
    · have : n.val < 0xE000 := by scalar_tac
      exact ⟨.Registry, by simp [h0, h1], by simp [h0', this, absEncodingClass]⟩
    · have h1' : ¬ n.val < 0xE000 := by scalar_tac
      by_cases h2 : n < 61440#u16
      · have : n.val < 0xF000 := by scalar_tac
        exact ⟨.Reserved, by simp [h0, h1, h2], by simp [h0', h1', this, absEncodingClass]⟩
      · have h2' : ¬ n.val < 0xF000 := by scalar_tac
        by_cases h3 : n = 65535#u16
        · have : n.val = 0xFFFF := by scalar_tac
          exact ⟨.Reserved, by simp [h3], by simp [this, absEncodingClass]⟩
        · have h3' : ¬ n.val = 0xFFFF := by scalar_tac
          exact ⟨.PrivateUse, by simp [h0, h1, h2, h3],
            by simp [h0', h1', h2', h3', absEncodingClass]⟩

/-- Narrow a 32-bit encoding number to `Id16`. -/
def narrow (x : Scalar32) : Option Id16 := if h : x.val < 65536 then some ⟨x.val, h⟩ else none

theorem encoding_max_eq : attributes.encoding.ENCODING_MAX = 65535#u32 := by
  unfold attributes.encoding.ENCODING_MAX; rfl

theorem encoding_max_val : attributes.encoding.ENCODING_MAX.val = 65535 := by
  rw [encoding_max_eq]; rfl

/-- `from_u32` narrows one 32-bit number, and its only error is `EncodingTooWide`. -/
theorem encoding_from_u32_spec (n : U32) :
    ∃ r, attributes.encoding.EncodingId.impl.from_u32 n = ok r ∧
      (okValue r).map absU16 = narrow (absU32 n) ∧
      ∀ e, r = .Err e → e = attributes.UAttributesError.EncodingTooWide := by
  unfold attributes.encoding.EncodingId.impl.from_u32
  rw [encoding_max_eq]
  by_cases h : n ≤ 65535#u32
  · have h' : n.val < 65536 := by scalar_tac
    let narrowed := core.num.U16.from_le_bytes (Array.make 2#usize [leOctet n.val 0, leOctet n.val 1])
    have hc : narrowed.val = n.val := by
      simp only [narrowed, u16_from_le_bytes_val, leOctet_val]
      omega
    refine ⟨.Ok narrowed,
      by simp [h, lift, u32_to_le_bytes_0, u32_to_le_bytes_1, narrowed], ?_, by simp⟩
    simp only [okValue, Option.map_some, narrow, absU32, h', ↓reduceDIte, Option.some.injEq,
      absU16]
    exact Fin.ext hc
  · have h' : ¬ n.val < 65536 := by scalar_tac
    exact ⟨.Err .EncodingTooWide, by simp [h], by simp [okValue, narrow, absU32, h'], by simp⟩

theorem encoding_to_u32_spec (n : U16) :
    ∃ r, attributes.encoding.EncodingId.impl.to_u32 n = ok r ∧ absU32 r = Fin.ofNat _ (absU16 n).val := by
  refine ⟨_, rfl, ?_⟩
  have hc : (UScalar.cast UScalarTy.U32 n).val = n.val := by
    apply UScalar.cast_val_mod_pow_greater_numBits_eq; simp
  have hn := n.hBounds
  apply Fin.ext
  simp only [absU32, absU16, hc, Fin.val_ofNat]
  simp at hn
  omega

/-- `EncodingId::CONTRACT` is the bilateral contract encoding. -/
theorem contract_class : attributes.encoding.EncodingId.impl.CONTRACT = 0#u16 ∧
    Registry.encodingClass (absU16 attributes.encoding.EncodingId.impl.CONTRACT) = .contract := by
  unfold attributes.encoding.EncodingId.impl.CONTRACT
  exact ⟨rfl, by decide⟩

theorem encoding_from_u16_spec (n : U16) :
    ∃ r, attributes.encoding.EncodingId.Insts.CoreConvertFromU16.from n = ok r ∧
      absU16 r = absU16 n := ⟨_, rfl, rfl⟩

end UpCoreAttributes
