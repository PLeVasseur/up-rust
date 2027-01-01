-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.TracePure

/-!
# Traceparent: the extracted validator computes the specification

A byte string denotes the string whose characters are its bytes, each read as the character with
that code point. A traceparent accepted by the specification is ASCII, and every non-ASCII byte
denotes a character outside the header character domain, so this reading agrees with UTF-8 on
every accepted value and refuses every other one.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
/-- The Rust rules enum as the specification's policy function. -/
def absRules : attributes.trace.TraceRules → TraceExtensionPolicy
  | .KnownPrefix => knownPrefixPolicy
  | .NonEmptyExtension => nonEmptyExtensionPolicy

/-- Whether the rules refuse an empty extension. -/
def strictOf : attributes.trace.TraceRules → Bool
  | .KnownPrefix => false
  | .NonEmptyExtension => true

theorem absRules_eq (p : attributes.trace.TraceRules) : absRules p = policyOf (strictOf p) := by
  cases p <;> rfl

/-- The character predicate of a byte class. -/
def classPred : attributes.trace.ByteClass → Char → Bool
  | .LowerHex => lowerHex
  | .Visible => visible
  | .Zero => isZero

/-! ## Bytes as characters -/

theorem lowerHex_ofNat : ∀ n, n < 256 →
    lowerHex (Char.ofNat n) = decide ((48 ≤ n ∧ n ≤ 57) ∨ (97 ≤ n ∧ n ≤ 102)) := by
  intro n hn
  have htn := toNat_ofNat_byte n hn
  unfold lowerHex Char.isDigit
  simp only [Char.le_def, UInt32.le_iff_toNat_le, Char.toNat] at htn ⊢
  change (48 ≤ (Char.ofNat n).val.toNat && (Char.ofNat n).val.toNat ≤ 57 ||
    97 ≤ (Char.ofNat n).val.toNat && (Char.ofNat n).val.toNat ≤ 102) = _
  rw [htn]
  by_cases h1 : 48 ≤ n <;> by_cases h2 : n ≤ 57 <;> by_cases h3 : 97 ≤ n <;> by_cases h4 : n ≤ 102 <;>
    simp [h1, h2, h3, h4]

theorem visible_ofNat : ∀ n, n < 256 →
    visible (Char.ofNat n) = decide (33 ≤ n ∧ n ≤ 126) := by
  intro n hn
  unfold visible
  rw [toNat_ofNat_byte n hn]
  by_cases h1 : 33 ≤ n <;> by_cases h2 : n ≤ 126 <;> simp [h1, h2]

theorem isZero_ofNat : ∀ n, n < 256 → isZero (Char.ofNat n) = decide (n = 48) := by
  intro n hn
  have htn := toNat_ofNat_byte n hn
  unfold isZero
  rw [Bool.eq_iff_iff]
  simp only [beq_iff_eq, decide_eq_true_eq]
  constructor
  · intro h; rw [← htn, h]; rfl
  · intro h; subst h; rfl

/-! ## Text access -/

theorem get_eq (s : Slice U8) (i : Usize) :
    core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice U8) s i = ok (s.val[i.val]?) := by
  simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]

theorem get_eq32 (s : Slice U32) (i : Usize) :
    core.slice.Slice.get (core.slice.index.SliceIndexUsizeSlice U32) s i = ok (s.val[i.val]?) := by
  simp only [core.slice.Slice.get, core.slice.index.Usize.get, Slice.getElem?_Usize_eq]

/-! ## Segments -/

theorem seg_of_le {p : Char → Bool} {l : List Char} {s e : Nat} (h : e ≤ s) :
    seg p l s e = true := by
  simp only [seg, decide_eq_true_eq]
  intro i h1 h2
  omega

theorem seg_step {p : Char → Bool} {l : List Char} {s e : Nat} (h : s < e) :
    seg p l s e = ((l[s]?).any p && seg p l (s + 1) e) := by
  rw [Bool.eq_iff_iff]
  simp only [seg, decide_eq_true_eq, Bool.and_eq_true, Option.any_eq_true]
  constructor
  · intro hh
    refine ⟨?_, fun i h1 h2 => hh i (by omega) h2⟩
    obtain ⟨c, hc, hp⟩ := hh s (Nat.le_refl s) h
    exact ⟨c, hc, hp⟩
  · rintro ⟨⟨c, hc, hp⟩, hh⟩ i h1 h2
    by_cases hi : i = s
    · subst hi; exact ⟨c, hc, hp⟩
    · exact hh i (by omega) h2

theorem is_in_class_eq (b : U8) (c : attributes.trace.ByteClass) :
    attributes.trace.is_in_class b c = ok (classPred c (absByte b)) := by
  have hb := u8_lt b
  unfold attributes.trace.is_in_class
  cases c
  · simp only [classPred, absByte, lowerHex_ofNat _ hb]
    by_cases h1 : 48#u8 ≤ b <;> by_cases h2 : b ≤ 57#u8 <;> by_cases h3 : 97#u8 ≤ b <;>
      by_cases h4 : b ≤ 102#u8 <;> simp [h1, h2, h3, h4] <;> scalar_tac
  · simp only [classPred, absByte, visible_ofNat _ hb]
    by_cases h1 : 33#u8 ≤ b <;> by_cases h2 : b ≤ 126#u8 <;> simp [h1, h2] <;> scalar_tac
  · simp only [classPred, absByte, isZero_ofNat _ hb]
    by_cases h1 : b = 48#u8 <;> simp [h1]
    scalar_tac

theorem is_run_loop_unfold (t : Slice U8) (e : Usize) (c : attributes.trace.ByteClass)
    (i : Usize) :
    attributes.trace.is_run_loop t e c i =
      (do let r ← attributes.trace.is_run_loop.body t e c i
          match r with
          | ControlFlow.cont j => attributes.trace.is_run_loop t e c j
          | ControlFlow.done x => ok x) := by
  rw [attributes.trace.is_run_loop, loop.eq_1]
  congr 1
  funext r
  rcases r with j | x <;> rfl

theorem is_run_loop_eq (t : Slice U8) (e : Usize) (c : attributes.trace.ByteClass) :
    ∀ (k : Nat) (i : Usize), e.val - i.val = k →
      attributes.trace.is_run_loop t e c i = ok (seg (classPred c) (absText t) i.val e.val) := by
  intro k
  induction k with
  | zero =>
    intro i hk
    rw [is_run_loop_unfold]
    unfold attributes.trace.is_run_loop.body
    have h : ¬ i < e := by scalar_tac
    simp only [h, ↓reduceIte, bind_ok]
    rw [seg_of_le (by omega)]
  | succ k ih =>
    intro i hk
    rw [is_run_loop_unfold]
    unfold attributes.trace.is_run_loop.body
    have h : i < e := by scalar_tac
    have h' : i.val < e.val := by omega
    simp only [h, ↓reduceIte, get_eq, bind_ok]
    rw [seg_step h', absText_getElem?]
    cases hb : t.val[i.val]? with
    | none => simp
    | some b =>
      simp only [is_in_class_eq, bind_ok, Option.map_some, Option.any_some]
      by_cases hp : classPred c (absByte b) = true
      · have hadd := Usize.checked_add_bv_spec i 1#usize
        cases hc : Usize.checked_add i 1#usize with
        | none =>
          rw [hc] at hadd
          simp only at hadd
          scalar_tac
        | some j =>
          rw [hc] at hadd
          simp only at hadd
          obtain ⟨_, hj, _⟩ := hadd
          have hj' : j.val = i.val + 1 := by simpa using hj
          simp only [hp, ↓reduceIte, lift, bind_ok, Bool.true_and]
          rw [ih j (by omega), hj']
      · simp [hp]

theorem is_run_eq (t : Slice U8) (s e : Usize) (c : attributes.trace.ByteClass) :
    attributes.trace.is_run t s e c = ok (seg (classPred c) (absText t) s.val e.val) :=
  is_run_loop_eq t e c _ s rfl

theorem has_byte_eq (t : Slice U8) (i : Usize) (x : U8) :
    attributes.trace.has_byte t i x = ok (isAt (absText t) i.val (absByte x)) := by
  unfold attributes.trace.has_byte
  simp only [get_eq, bind_ok, isAt, absText_getElem?]
  cases t.val[i.val]? with
  | none => simp
  | some b =>
    simp only [Option.map_some, Option.some.injEq, absByte_inj]

/-! ## The validator -/

theorem has_header_characters_eq (t : Slice U8) :
    attributes.trace.has_header_characters t = ok (headerChars (absText t)) := by
  unfold attributes.trace.has_header_characters
  simp only [is_run_eq, classPred]
  rw [headerChars_eq, absText_length]
  rfl

theorem absByte_dash : absByte 45#u8 = '-' := by decide
theorem absByte_zero : absByte 48#u8 = '0' := by decide
theorem absByte_f : absByte 102#u8 = 'f' := by decide

def separators (l : List Char) : Bool := isAt l 2 '-' && isAt l 35 '-' && isAt l 52 '-'

def hexFields (l : List Char) : Bool :=
  seg lowerHex l 0 2 && seg lowerHex l 3 35 && seg lowerHex l 36 52 && seg lowerHex l 53 55

theorem has_separators_eq (t : Slice U8) :
    attributes.trace.has_separators t = ok (separators (absText t)) := by
  unfold attributes.trace.has_separators
  simp only [has_byte_eq, bind_ok, absByte_dash, separators]
  split_ifs <;> simp_all

theorem has_hex_fields_eq (t : Slice U8) :
    attributes.trace.has_hex_fields t = ok (hexFields (absText t)) := by
  unfold attributes.trace.has_hex_fields
  simp only [is_run_eq, bind_ok, classPred, hexFields]
  split_ifs <;> simp_all

theorem layout_parts (l : List Char) : layout l = (separators l && hexFields l) := by
  simp only [layout, separators, hexFields, Bool.and_assoc, Bool.and_left_comm, Bool.and_comm]

theorem has_version_eq (t : Slice U8) (d : U8) :
    attributes.trace.has_version t d = ok (versionIs (absText t) (absByte d)) := by
  unfold attributes.trace.has_version
  simp only [has_byte_eq, bind_ok, versionIs]
  split_ifs <;> simp_all

theorem accepts_extension_eq (rules : attributes.trace.TraceRules) (n : Usize) :
    attributes.trace.TraceRules.impl.accepts_extension rules n =
      ok (extensionOk (strictOf rules) n.val) := by
  unfold attributes.trace.TraceRules.impl.accepts_extension
  cases rules
  · simp [strictOf, extensionOk]
  · simp only [strictOf, extensionOk, Bool.not_true, Bool.false_or]
    congr 1

abbrev TraceVerdict := core.result.Result Unit attributes.trace.TraceParentError

/-- Version 00 forbids any tail. Later versions distinguish an unmarked suffix
from an empty, marked extension rejected by the selected policy. -/
def tailVerdict (strict : Bool) (l : List Char) : TraceVerdict :=
  if l.length = 55 then .Ok ()
  else if isAt l 55 '-' then
    if versionIs l '0' then .Err .InvalidExtension
    else if extensionOk strict l.length then .Ok () else .Err .EmptyExtension
  else .Err .InvalidExtension

theorem validate_tail_eq (rules : attributes.trace.TraceRules) (t : Slice U8) :
    attributes.trace.TraceRules.impl.validate_tail rules t =
      ok (tailVerdict (strictOf rules) (absText t)) := by
  have hlen : (Slice.len t).val = (absText t).length := by simp [Slice.len]
  have he : Slice.len t = 55#usize ↔ (absText t).length = 55 := by scalar_tac
  unfold attributes.trace.TraceRules.impl.validate_tail
  simp only [has_byte_eq, has_version_eq, accepts_extension_eq, bind_ok, absByte_dash,
    absByte_zero, tailVerdict, hlen, he]
  split_ifs <;> simp_all

theorem tailVerdict_ok (strict : Bool) (l : List Char) :
    tailVerdict strict l = .Ok () ↔ tailOk strict l = true := by
  unfold tailVerdict tailOk
  split_ifs <;> simp_all

/-- First diagnostic, independently expressed on the abstract characters. -/
def traceVerdict (strict : Bool) (l : List Char) : TraceVerdict :=
  if l.length < 55 then .Err .BadLength
  else if headerChars l then
    if separators l then
      if hexFields l then
        if versionIs l 'f' then .Err .ForbiddenVersion
        else if seg isZero l 3 35 then .Err .ZeroTraceId
        else if seg isZero l 36 52 then .Err .ZeroParentId
        else tailVerdict strict l
      else .Err .NonHex
    else .Err .BadSeparator
  else .Err .MalformedSyntax

theorem traceVerdict_ok (strict : Bool) (l : List Char) :
    traceVerdict strict l = .Ok () ↔ posTrace strict l = true := by
  simp only [traceVerdict, posTrace, ← headerChars_eq, layout_parts, zeroId]
  by_cases h : l.length < 55
  · simp [h, Nat.not_le.mpr h]
  · simp only [h, ↓reduceIte, decide_eq_true (Nat.le_of_not_lt h), Bool.true_and]
    split_ifs <;> simp_all [tailVerdict_ok]

theorem rules_validate_eq (rules : attributes.trace.TraceRules) (t : Slice U8) :
    attributes.trace.TraceRules.impl.validate rules t =
      ok (traceVerdict (strictOf rules) (absText t)) := by
  have hlen : (Slice.len t).val = (absText t).length := by simp [Slice.len]
  have hl : Slice.len t < 55#usize ↔ (absText t).length < 55 := by scalar_tac
  unfold attributes.trace.TraceRules.impl.validate
  simp only [hl, has_header_characters_eq, has_separators_eq, has_hex_fields_eq,
    has_version_eq, absByte_f, is_run_eq, classPred, validate_tail_eq, bind_ok, traceVerdict]
  split_ifs <;> simp_all

/-- The byte validator returns exactly the first cause, and succeeds precisely
when the split-field specification accepts the value. -/
theorem rules_validate_spec (rules : attributes.trace.TraceRules) (t : Slice U8) :
    ∃ r, attributes.trace.TraceRules.impl.validate rules t = ok r ∧
      r = traceVerdict (strictOf rules) (absText t) ∧
      (r = .Ok () ↔ traceValueWithPolicy (absRules rules) (absString t) = true) := by
  refine ⟨_, rules_validate_eq rules t, rfl, ?_⟩
  rw [absString, absRules_eq, traceValueWithPolicy_eq]
  exact traceVerdict_ok _ _

theorem trace_error_clone_spec (e : attributes.trace.TraceParentError) :
    ∃ r, attributes.trace.TraceParentError.Insts.CoreCloneClone.clone e = ok r ∧ r = e :=
  ⟨_, rfl, rfl⟩

/-- `TraceRules::accepts` is the success bit of the typed validation result. -/
theorem accepts_eq (rules : attributes.trace.TraceRules) (t : Slice U8) :
    attributes.trace.TraceRules.impl.accepts rules t =
      ok (traceValueWithPolicy (absRules rules) (absString t)) := by
  obtain ⟨r, hr, _, h⟩ := rules_validate_spec rules t
  unfold attributes.trace.TraceRules.impl.accepts
  rw [hr]
  cases r with
  | Ok u => simp [h.mp rfl]
  | Err e =>
    have hn : traceValueWithPolicy (absRules rules) (absString t) ≠ true := by
      intro hv
      exact absurd (h.mpr hv) (by simp)
    simp [hn]

/-- The default rules compute the send check `traceValue`. -/
theorem accepts_known_prefix_eq (t : Slice U8) :
    attributes.trace.TraceRules.impl.accepts .KnownPrefix t = ok (traceValue (absString t)) :=
  accepts_eq .KnownPrefix t

/-- `TraceRules::accepts_optional` computes `traceValueOptional`. -/
theorem accepts_optional_eq (rules : attributes.trace.TraceRules) (t : Slice U8) :
    attributes.trace.TraceRules.impl.accepts_optional rules t =
      ok (traceValueOptional (absRules rules) (absString t)) := by
  unfold attributes.trace.TraceRules.impl.accepts_optional
  simp only [core.slice.Slice.is_empty, bind_ok, accepts_eq, traceValueOptional]
  by_cases h : t.length = 0
  · have h' : absText t = [] := by
      apply List.eq_nil_of_length_eq_zero; simpa using h
    simp [h, absString, h']
  · have h' : absText t ≠ [] := by
      intro e
      have hv : t.val = [] := by simpa [absText] using e
      apply h
      simp [Slice.length, hv]
    have hs : (absString t).isEmpty = false := by
      simp [absString, String.ofList_eq_empty_iff, h']
    simp [h, hs]

theorem trace_parent_error_refusal_code_spec (e : attributes.trace.TraceParentError) :
    attributes.trace.TraceParentError.impl.refusal_code e =
      ok status.RefusalCode.impl.INVALID_ARGUMENT := rfl

theorem trace_parent_error_to_status_code_spec (e : attributes.trace.TraceParentError) :
    attributes.trace.TraceParentError.impl.to_status_code e = ok ⟨3#i32⟩ := by
  simp [attributes.trace.TraceParentError.impl.to_status_code,
    attributes.trace.TraceParentError.impl.refusal_code,
    status.RefusalCode.impl.to_status_code, status.RefusalCode.impl.INVALID_ARGUMENT,
    status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

end UpCoreAttributes
