-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Common

/-!
# Traceparent: a positional reading of `traceValueWithPolicy`

The specification splits the header on `-` and checks field widths. The Rust validator checks
fixed positions instead. `traceValueWithPolicy_eq` proves the two readings equal on every list of
characters, for both named extension policies.
-/

open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- The specification's lowercase hexadecimal test (`traceField`). -/
def lowerHex (c : Char) : Bool := c.isDigit || ('a' ≤ c && c ≤ 'f')

/-- The specification's header character domain (`headerChars`). -/
def visible (c : Char) : Bool := 0x21 ≤ c.toNat && c.toNat ≤ 0x7e

/-- The digit zero. -/
def isZero (c : Char) : Bool := c == '0'

/-- Every position of `s..e` exists and holds a character satisfying `p`. -/
def seg (p : Char → Bool) (l : List Char) (s e : Nat) : Bool :=
  decide (∀ i, s ≤ i → i < e → ∃ c, l[i]? = some c ∧ p c = true)

/-- Position `i` holds `c`. -/
def isAt (l : List Char) (i : Nat) (c : Char) : Bool := decide (l[i]? = some c)

/-- `vv-<32 hex>-<16 hex>-<2 hex>` at fixed positions. -/
def layout (l : List Char) : Bool :=
  seg lowerHex l 0 2 && isAt l 2 '-' && seg lowerHex l 3 35 && isAt l 35 '-' &&
    seg lowerHex l 36 52 && isAt l 52 '-' && seg lowerHex l 53 55

/-- Both version digits are `c`. -/
def versionIs (l : List Char) (c : Char) : Bool := isAt l 0 c && isAt l 1 c

/-- The trace ID or the parent ID is all zero. -/
def zeroId (l : List Char) : Bool := seg isZero l 3 35 || seg isZero l 36 52

/-- The named policies on an extension of a header of `n` characters. -/
def extensionOk (strict : Bool) (n : Nat) : Bool := !strict || n != 56

/-- What follows the flags. -/
def tailOk (strict : Bool) (l : List Char) : Bool :=
  l.length == 55 || (isAt l 55 '-' && !versionIs l '0' && extensionOk strict l.length)

/-- The positional validator. -/
def posTrace (strict : Bool) (l : List Char) : Bool :=
  decide (55 ≤ l.length) && seg visible l 0 l.length && layout l && !zeroId l &&
    !versionIs l 'f' && tailOk strict l

/-- The two extension policies named by the specification. -/
def policyOf (strict : Bool) : TraceExtensionPolicy :=
  if strict then nonEmptyExtensionPolicy else knownPrefixPolicy

/-! ## Segments as fields -/

theorem seg_iff (p : Char → Bool) (l : List Char) (s n : Nat) :
    seg p l s (s + n) = true ↔
      ((l.drop s).take n).length = n ∧ ∀ c ∈ (l.drop s).take n, p c = true := by
  simp only [seg, decide_eq_true_eq]
  constructor
  · intro h
    have hlen : ((l.drop s).take n).length = n := by
      simp only [List.length_take, List.length_drop]
      by_cases hn : n = 0
      · omega
      · obtain ⟨c, hc, _⟩ := h (s + n - 1) (by omega) (by omega)
        have : s + n - 1 < l.length := by
          by_contra hh
          rw [List.getElem?_eq_none (by omega)] at hc
          cases hc
        omega
    refine ⟨hlen, ?_⟩
    intro c hc
    rw [List.mem_iff_getElem?] at hc
    obtain ⟨j, hj⟩ := hc
    rw [List.getElem?_take] at hj
    split at hj
    · rw [List.getElem?_drop] at hj
      obtain ⟨c', hc', hp⟩ := h (s + j) (by omega) (by omega)
      rw [hj] at hc'
      cases hc'
      exact hp
    · cases hj
  · rintro ⟨hlen, hall⟩ i hi1 hi2
    have hj : i - s < ((l.drop s).take n).length := by omega
    refine ⟨((l.drop s).take n)[i - s], ?_, hall _ (List.getElem_mem hj)⟩
    have h := List.getElem?_eq_getElem hj
    simp only [List.getElem?_take, show i - s < n from by omega, ↓reduceIte,
      List.getElem?_drop] at h
    rw [← h]
    congr 1
    omega

/-- A lowercase hexadecimal field of exact width at the head of `L`. -/
def Field (L : List Char) (n : Nat) : Prop :=
  (L.take n).length = n ∧ ∀ c ∈ L.take n, lowerHex c = true

theorem layout_iff (l : List Char) :
    layout l = true ↔
      Field l 2 ∧ l[2]? = some '-' ∧ Field (l.drop 3) 32 ∧ (l.drop 3)[32]? = some '-' ∧
      Field (l.drop 36) 16 ∧ (l.drop 36)[16]? = some '-' ∧ Field (l.drop 53) 2 := by
  have h0 := seg_iff lowerHex l 0 2
  have h1 := seg_iff lowerHex l 3 32
  have h2 := seg_iff lowerHex l 36 16
  have h3 := seg_iff lowerHex l 53 2
  simp only [List.drop_zero, Nat.zero_add, Nat.reduceAdd] at h0 h1 h2 h3
  simp only [layout, Bool.and_eq_true, h0, h1, h2, h3, isAt, decide_eq_true_eq, Field,
    List.getElem?_drop, Nat.reduceAdd, and_assoc]

theorem headerChars_eq (l : List Char) : headerChars l = seg visible l 0 l.length := by
  have h := seg_iff visible l 0 l.length
  simp only [List.drop_zero, Nat.zero_add, List.take_length, true_and] at h
  rw [Bool.eq_iff_iff, h]
  simp [headerChars, visible]

/-! ## Splitting -/

theorem lowerHex_ne_dash {c : Char} (h : lowerHex c = true) : c ≠ '-' := by
  rintro rfl
  revert h
  decide

theorem Field.not_mem {L : List Char} {n : Nat} (h : Field L n) : '-' ∉ L.take n := fun hm =>
  lowerHex_ne_dash (h.2 _ hm) rfl

theorem splitOn_of_not_mem : ∀ {a : List Char}, '-' ∉ a → a.splitOn '-' = [a]
  | [], _ => by simp [List.splitOn]
  | c :: a, h => by
    have hc : c ≠ '-' := fun e => h (by simp [e])
    have ih := splitOn_of_not_mem (a := a) (fun e => h (by simp [e]))
    simp only [List.splitOn] at ih ⊢
    rw [List.splitOnP_cons_eq_ite_modifyHead, ih]
    simp [hc]

theorem splitOn_append_cons : ∀ {a : List Char} (b : List Char), '-' ∉ a →
    (a ++ '-' :: b).splitOn '-' = a :: b.splitOn '-'
  | [], b, _ => by simp [List.splitOn, List.splitOnP_cons_eq_ite_modifyHead]
  | c :: a, b, h => by
    have hc : c ≠ '-' := fun e => h (by simp [e])
    have ih := splitOn_append_cons (a := a) b (fun e => h (by simp [e]))
    simp only [List.splitOn, List.cons_append] at ih ⊢
    rw [List.splitOnP_cons_eq_ite_modifyHead, ih]
    simp [hc]

theorem splitOn_head : ∀ M : List Char, ∃ rest, M.splitOn '-' = M.takeWhile (· != '-') :: rest
  | [] => ⟨[], by simp [List.splitOn]⟩
  | c :: M => by
    obtain ⟨rest, ih⟩ := splitOn_head M
    simp only [List.splitOn] at ih ⊢
    rw [List.splitOnP_cons_eq_ite_modifyHead, ih]
    by_cases hc : c = '-'
    · exact ⟨M.takeWhile (· != '-') :: rest, by simp [hc]⟩
    · exact ⟨rest, by simp [hc]⟩

theorem compose (L : List Char) (n : Nat) (h : L[n]? = some '-') :
    L.take n ++ '-' :: L.drop (n + 1) = L := by
  have hn : n < L.length := by
    by_contra hh
    rw [List.getElem?_eq_none (by omega)] at h
    cases h
  have he : L[n] = '-' := by
    rw [List.getElem?_eq_getElem hn] at h
    exact Option.some.inj h
  rw [← he, ← List.drop_eq_getElem_cons hn, List.take_append_drop]

theorem decomp {L a R : List Char} {n : Nat} (h : L = a ++ '-' :: R) (hn : a.length = n) :
    L.take n = a ∧ L[n]? = some '-' ∧ L.drop (n + 1) = R := by
  subst h
  refine ⟨List.take_left' hn, ?_, ?_⟩
  · rw [List.getElem?_append_right (by omega)]
    simp [hn]
  · have : a ++ '-' :: R = (a ++ ['-']) ++ R := by simp
    rw [this]
    exact List.drop_left' (by simp [hn])

theorem splitOn_of_layout {l : List Char} (h : layout l = true) :
    l.splitOn '-' =
      l.take 2 :: (l.drop 3).take 32 :: (l.drop 36).take 16 :: (l.drop 53).splitOn '-' := by
  obtain ⟨f0, d0, f1, d1, f2, d2, _⟩ := (layout_iff l).mp h
  have e0 := compose l 2 d0
  have e1 := compose (l.drop 3) 32 d1
  have e2 := compose (l.drop 36) 16 d2
  simp only [List.drop_drop, Nat.reduceAdd] at e0 e1 e2
  have s0 := splitOn_append_cons (a := l.take 2) (l.drop 3) f0.not_mem
  have s1 := splitOn_append_cons (a := (l.drop 3).take 32) (l.drop 36) f1.not_mem
  have s2 := splitOn_append_cons (a := (l.drop 36).take 16) (l.drop 53) f2.not_mem
  rw [e0] at s0
  rw [e1] at s1
  rw [e2] at s2
  rw [s0, s1, s2]

theorem tail_cases (R : List Char) (hf : Field R 2) :
    (R.drop 2 = [] ∧ R.splitOn '-' = [R.take 2]) ∨
    (∃ Y, R.drop 2 = '-' :: Y ∧ R.splitOn '-' = R.take 2 :: Y.splitOn '-') ∨
    (∃ c Y g rest, R.drop 2 = c :: Y ∧ c ≠ '-' ∧ R.splitOn '-' = g :: rest ∧ 2 < g.length) := by
  have e := List.take_append_drop 2 R
  cases hX : R.drop 2 with
  | nil =>
    left
    rw [hX, List.append_nil] at e
    refine ⟨rfl, ?_⟩
    have := splitOn_of_not_mem hf.not_mem
    rw [e] at this ⊢
    exact this
  | cons c Y =>
    right
    rw [hX] at e
    by_cases hc : c = '-'
    · left
      subst hc
      refine ⟨Y, rfl, ?_⟩
      have := splitOn_append_cons Y hf.not_mem
      rwa [e] at this
    · right
      obtain ⟨rest, hr⟩ := splitOn_head R
      refine ⟨c, Y, _, rest, rfl, hc, hr, ?_⟩
      have hp : ∀ a ∈ R.take 2, (a != '-') = true := fun a ha => by
        simpa using lowerHex_ne_dash (hf.2 a ha)
      rw [← e, List.takeWhile_append_of_pos hp, List.length_append, hf.1]
      simp [hc]

/-! ## The specification on a split header -/

/-- The checks `traceValueWithPolicy` runs once the header has at least four fields. -/
def specBody (policy : TraceExtensionPolicy) (v trace parent flags : List Char)
    (rest : List (List Char)) : Bool :=
  traceField 2 v && v != ['f', 'f'] &&
  (if v == ['0', '0'] then rest.isEmpty
   else policy v (match rest with
     | [] => none
     | _ => some (String.ofList (List.intercalate ['-'] rest)))) &&
  traceField 32 trace && trace.any (· != '0') &&
  traceField 16 parent && parent.any (· != '0') && traceField 2 flags

theorem spec_eq (policy : TraceExtensionPolicy) (l : List Char) :
    traceValueWithPolicy policy (String.ofList l) =
      (headerChars l && match l.splitOn '-' with
        | v :: t :: p :: f :: rest => specBody policy v t p f rest
        | _ => false) := by
  simp only [traceValueWithPolicy, String.toList_ofList, specBody]
  rfl

theorem traceField_iff (n : Nat) (cs : List Char) :
    traceField n cs = true ↔ cs.length = n ∧ ∀ c ∈ cs, lowerHex c = true := by
  simp [traceField, lowerHex]

theorem Field.traceField {L : List Char} {n : Nat} (h : Field L n) :
    traceField n (L.take n) = true := (traceField_iff _ _).mpr h

theorem intercalate_cons_cons (a b : List Char) (r : List (List Char)) :
    ['-'].intercalate (a :: b :: r) = a ++ '-' :: ['-'].intercalate (b :: r) := by
  simp [List.intercalate, List.intersperse]

theorem intercalate_tail (f : List Char) (rest : List (List Char)) :
    ∃ X, ['-'].intercalate (f :: rest) = f ++ X := by
  cases rest with
  | nil => exact ⟨[], by simp [List.intercalate, List.intersperse]⟩
  | cons b r => exact ⟨_, intercalate_cons_cons f b r⟩

theorem layout_of_split {l v t p f : List Char} {rest : List (List Char)}
    (hs : l.splitOn '-' = v :: t :: p :: f :: rest)
    (hv : traceField 2 v = true) (ht : traceField 32 t = true)
    (hp : traceField 16 p = true) (hf : traceField 2 f = true) : layout l = true := by
  rw [traceField_iff] at hv ht hp hf
  obtain ⟨X, hX⟩ := intercalate_tail f rest
  have hl : l = v ++ '-' :: (t ++ '-' :: (p ++ '-' :: (f ++ X))) := by
    have h := List.intercalate_splitOn (xs := l) '-'
    rw [hs, intercalate_cons_cons, intercalate_cons_cons, intercalate_cons_cons, hX] at h
    exact h.symm
  obtain ⟨a0, b0, c0⟩ := decomp hl hv.1
  simp only [Nat.reduceAdd] at c0
  obtain ⟨a1, b1, c1⟩ := decomp c0 ht.1
  simp only [List.drop_drop, Nat.reduceAdd] at c1
  obtain ⟨a2, b2, c2⟩ := decomp c1 hp.1
  simp only [List.drop_drop, Nat.reduceAdd] at c2
  have a3 : (l.drop 53).take 2 = f := by rw [c2]; exact List.take_left' hf.1
  refine (layout_iff l).mpr ⟨?_, b0, ?_, b1, ?_, b2, ?_⟩
  · exact ⟨by rw [a0]; exact hv.1, by rw [a0]; exact hv.2⟩
  · exact ⟨by rw [a1]; exact ht.1, by rw [a1]; exact ht.2⟩
  · exact ⟨by rw [a2]; exact hp.1, by rw [a2]; exact hp.2⟩
  · exact ⟨by rw [a3]; exact hf.1, by rw [a3]; exact hf.2⟩

/-! ## The two readings agree -/

theorem take2_beq (l : List Char) (c : Char) (h : (l.take 2).length = 2) :
    (l.take 2 == [c, c]) = versionIs l c := by
  obtain ⟨a, b, hab⟩ := List.length_eq_two.mp h
  have h0 : l[0]? = some a := by
    have := congrArg (fun x => x[0]?) hab
    simpa [List.getElem?_take] using this
  have h1 : l[1]? = some b := by
    have := congrArg (fun x => x[1]?) hab
    simpa [List.getElem?_take] using this
  rw [hab, Bool.eq_iff_iff]
  simp [versionIs, isAt, h0, h1]

theorem any_nonzero (l : List Char) (s n : Nat) (hlen : ((l.drop s).take n).length = n) :
    ((l.drop s).take n).any (· != '0') = !seg isZero l s (s + n) := by
  rw [List.any_eq_not_all_not]
  congr 1
  rw [Bool.eq_iff_iff, seg_iff, List.all_eq_true]
  simp [hlen, isZero]

theorem policy_none (strict : Bool) (v : List Char) : policyOf strict v none = true := by
  cases strict <;> simp [policyOf, knownPrefixPolicy, nonEmptyExtensionPolicy]

theorem policy_some (strict : Bool) (v Y : List Char) :
    policyOf strict v (some (String.ofList Y)) = (!strict || !Y.isEmpty) := by
  cases strict <;> cases Y <;>
    simp [policyOf, knownPrefixPolicy, nonEmptyExtensionPolicy, String.ofList_eq_empty_iff]

/-- `traceValueWithPolicy` under either named policy is the positional validator. -/
theorem traceValueWithPolicy_eq (strict : Bool) (l : List Char) :
    traceValueWithPolicy (policyOf strict) (String.ofList l) = posTrace strict l := by
  rw [spec_eq]
  by_cases hL : layout l = true
  · obtain ⟨f0, d0, f1, d1, f2, d2, f3⟩ := (layout_iff l).mp hL
    have hlen : 55 ≤ l.length := by
      have := f3.1
      simp only [List.length_take, List.length_drop] at this
      omega
    have hvf : (l.take 2 != ['f', 'f']) = !versionIs l 'f' := by
      simp [bne, take2_beq l 'f' f0.1]
    have hv0 := take2_beq l '0' f0.1
    have hz1 := any_nonzero l 3 32 f1.1
    have hz2 := any_nonzero l 36 16 f2.1
    simp only [Nat.reduceAdd] at hz1 hz2
    have hd55 : l.drop 55 = (l.drop 53).drop 2 := by simp [List.drop_drop]
    rw [splitOn_of_layout hL]
    simp only [posTrace, hL, decide_eq_true hlen, ← headerChars_eq, zeroId, Bool.true_and,
      Bool.and_true]
    rcases tail_cases (l.drop 53) f3 with ⟨hX, hs3⟩ | ⟨Y, hX, hs3⟩ | ⟨c, Y, g, rest, hX, hc, hs3, hg⟩
    · have h55 : l.length = 55 := by
        rw [← hd55] at hX
        have := congrArg List.length hX
        simp only [List.length_drop, List.length_nil] at this
        omega
      rw [hs3]
      simp only [specBody, f0.traceField, f1.traceField, f2.traceField, f3.traceField, hvf, hv0,
        hz1, hz2, List.isEmpty_nil, policy_none, tailOk, h55, beq_self_eq_true,
        Bool.true_or, Bool.and_true, Bool.true_and, ite_self, Bool.not_or]
      cases headerChars l <;> cases versionIs l 'f' <;>
        cases seg isZero l 3 35 <;> cases seg isZero l 36 52 <;> rfl
    · rw [← hd55] at hX
      have h56 : 56 ≤ l.length := by
        have := congrArg List.length hX
        simp only [List.length_drop, List.length_cons] at this
        omega
      have hat : isAt l 55 '-' = true := by
        have := congrArg (fun x => x[0]?) hX
        simp only [List.getElem?_drop, Nat.add_zero, List.getElem?_cons_zero] at this
        simp [isAt, this]
      have hY : Y = l.drop 56 := by
        have := congrArg List.tail hX
        simpa [List.drop_drop] using this.symm
      have hYe : Y.isEmpty = (l.length == 56) := by
        rw [hY, Bool.eq_iff_iff]
        simp only [List.isEmpty_iff, List.drop_eq_nil_iff, beq_iff_eq]
        omega
      obtain ⟨r0, rs, hr⟩ : ∃ r0 rs, Y.splitOn '-' = r0 :: rs := by
        cases h : Y.splitOn '-' with
        | nil => exact absurd h (List.splitOn_ne_nil _ _)
        | cons r0 rs => exact ⟨r0, rs, rfl⟩
      have hint : ['-'].intercalate (r0 :: rs) = Y := by
        rw [← hr]; exact List.intercalate_splitOn '-'
      rw [hs3, hr]
      have hne : (l.length == 55) = false := by
        rw [Bool.eq_false_iff]; simp only [ne_eq, beq_iff_eq]; omega
      have hbne : (l.length != 56) = !(l.length == 56) := rfl
      simp only [specBody, f0.traceField, f1.traceField, f2.traceField, f3.traceField, hvf, hv0,
        hz1, hz2, List.isEmpty_cons, hint, policy_some, hYe, tailOk, hat, hne, extensionOk, hbne,
        Bool.false_or, Bool.and_true, Bool.true_and, Bool.not_or]
      generalize (l.length == 56) = q
      cases headerChars l <;> cases versionIs l 'f' <;> cases versionIs l '0' <;>
        cases seg isZero l 3 35 <;> cases seg isZero l 36 52 <;> cases strict <;>
        cases q <;> simp
    · rw [← hd55] at hX
      have h56 : 56 ≤ l.length := by
        have := congrArg List.length hX
        simp only [List.length_drop, List.length_cons] at this
        omega
      have hat : isAt l 55 '-' = false := by
        have := congrArg (fun x => x[0]?) hX
        simp only [List.getElem?_drop, Nat.add_zero, List.getElem?_cons_zero] at this
        simp [isAt, this, hc]
      have hne : (l.length == 55) = false := by
        rw [Bool.eq_false_iff]; simp only [ne_eq, beq_iff_eq]; omega
      have hflags : traceField 2 g = false := by
        rw [Bool.eq_false_iff, ne_eq, traceField_iff]
        intro h; omega
      rw [hs3]
      simp only [specBody, hflags, tailOk, hat, hne, Bool.and_false, Bool.false_and,
        Bool.or_false]
  · have hpos : posTrace strict l = false := by
      simp [posTrace, hL]
    rw [hpos]
    split
    · rename_i v t p f rest hs
      cases hb : specBody (policyOf strict) v t p f rest with
      | false => simp
      | true =>
        exfalso
        apply hL
        simp only [specBody, Bool.and_eq_true] at hb
        exact layout_of_split hs hb.1.1.1.1.1.1.1 hb.1.1.1.1.2 hb.1.1.2 hb.2
    · simp

end UpCoreAttributes
