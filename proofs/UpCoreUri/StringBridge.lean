-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Common

/-!
# Pure Lean String / `List Char` / `List UInt8` bridges for `UUri` spec functions

Universal lemmas over ALL `s : String` (ASCII and non-ASCII) connecting:
- `String.splitOn` (for 1-byte ASCII separators `'.'`, `':'`, and `"::"`) to list splitters,
- `String.takeWhile` to `List.takeWhile`,
- `String.toNat?` and `Nat.repr` to decimal octet validity,
- `UUri.hostOnly` / `ipvFutureSpec` and ASCII-only necessity proofs.
-/

namespace UpCoreUri

set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## UTF-8 byte-offset model on `List Char` -/

def utf8Len : List Char → Nat
  | [] => 0
  | c :: cs => c.utf8Size + utf8Len cs

@[simp] theorem utf8Len_nil : utf8Len [] = 0 := rfl
@[simp] theorem utf8Len_cons (c : Char) (cs : List Char) :
    utf8Len (c :: cs) = c.utf8Size + utf8Len cs := rfl

theorem utf8Len_append (l₁ l₂ : List Char) :
    utf8Len (l₁ ++ l₂) = utf8Len l₁ + utf8Len l₂ := by
  induction l₁ with
  | nil => simp
  | cons c cs ih => simp [ih, Nat.add_assoc]

theorem char_utf8Size_pos (c : Char) : 0 < c.utf8Size := by
  unfold Char.utf8Size; dsimp only
  split
  · omega
  · split
    · omega
    · split <;> omega

theorem char_utf8Size_ascii (c : Char) (hc : c.toNat < 128) : c.utf8Size = 1 := by
  unfold Char.utf8Size; dsimp only
  have hle : c.val ≤ 127 := by
    change c.val.toNat ≤ 127
    have : c.val.toNat = c.toNat := rfl
    omega
  simp [hle]

theorem utf8Len_eq_utf8ByteSize (s : String) : utf8Len s.toList = s.utf8ByteSize := by
  have h1 : ∀ l : List Char, (l.utf8Encode).size = utf8Len l := by
    intro l
    induction l with
    | nil => rfl
    | cons c cs ih =>
      have hch : (String.utf8EncodeChar c).length = c.utf8Size := by
        unfold String.utf8EncodeChar Char.utf8Size
        dsimp only
        have hnat : c.toNat = c.val.toNat := rfl
        by_cases h1 : c.val.toNat ≤ 127
        · have hc1 : c.val ≤ 127 := h1
          have ht1 : c.toNat ≤ 127 := h1
          simp [h1, ht1, hc1]
        · have hc1 : ¬ c.val ≤ 127 := h1
          have ht1 : ¬ c.toNat ≤ 127 := h1
          simp only [h1, ht1, hc1, ↓reduceIte]
          by_cases h2 : c.val.toNat ≤ 2047
          · have hc2 : c.val ≤ 2047 := h2
            have ht2 : c.toNat ≤ 2047 := h2
            simp [h1, ht1, hc1, h2, ht2, hc2]
          · have hc2 : ¬ c.val ≤ 2047 := h2
            have ht2 : ¬ c.toNat ≤ 2047 := h2
            simp only [h1, ht1, hc1, h2, ht2, hc2, ↓reduceIte]
            by_cases h3 : c.val.toNat ≤ 65535
            · have hc3 : c.val ≤ 65535 := h3
              have ht3 : c.toNat ≤ 65535 := h3
              simp [h1, ht1, hc1, h2, ht2, hc2, h3, ht3, hc3]
            · have hc3 : ¬ c.val ≤ 65535 := h3
              have ht3 : ¬ c.toNat ≤ 65535 := h3
              simp [h1, ht1, hc1, h2, ht2, hc2, h3, ht3, hc3]
      simp only [List.utf8Encode, List.flatMap_cons, list_toByteArray_eq, toByteArray_size,
        List.length_append, hch, utf8Len_cons]
      have ih' : (cs.flatMap String.utf8EncodeChar).length = utf8Len cs := by
        simpa [List.utf8Encode, list_toByteArray_eq, toByteArray_size] using ih
      omega
  have h2 : s.toByteArray = s.toList.utf8Encode := by
    have := String.toByteArray_ofList (l := s.toList)
    rwa [String.ofList_toList] at this
  have h3 : s.utf8ByteSize = s.toByteArray.size := rfl
  rw [h3, h2, h1]

theorem utf8GetAux_append (pre suf : List Char) (k : Nat) :
    String.Pos.Raw.utf8GetAux (pre ++ suf) ⟨k⟩ ⟨k + utf8Len pre⟩ = suf.headD default := by
  induction pre generalizing k with
  | nil =>
    cases suf with
    | nil => simp [String.Pos.Raw.utf8GetAux]
    | cons c cs => simp [String.Pos.Raw.utf8GetAux]
  | cons c cs ih =>
    simp only [List.cons_append, utf8Len_cons]
    unfold String.Pos.Raw.utf8GetAux
    have hpos := char_utf8Size_pos c
    have hne : (⟨k⟩ : String.Pos.Raw) ≠ ⟨k + (c.utf8Size + utf8Len cs)⟩ := by
      intro h; have := congrArg String.Pos.Raw.byteIdx h; dsimp at this; omega
    simp only [hne, ↓reduceIte]
    have hadd : (⟨k⟩ : String.Pos.Raw) + c = ⟨k + c.utf8Size⟩ := rfl
    rw [hadd]
    have heq : k + (c.utf8Size + utf8Len cs) = (k + c.utf8Size) + utf8Len cs := by omega
    rw [heq]
    exact ih (k + c.utf8Size)

theorem pos_raw_get_split (s : String) (pre suf : List Char) (h : s.toList = pre ++ suf) :
    String.Pos.Raw.get s ⟨utf8Len pre⟩ = suf.headD default := by
  unfold String.Pos.Raw.get
  rw [h]
  simpa using utf8GetAux_append pre suf 0

theorem pos_raw_atEnd_split (s : String) (pre suf : List Char) (h : s.toList = pre ++ suf) :
    String.Pos.Raw.atEnd s ⟨utf8Len pre⟩ = suf.isEmpty := by
  unfold String.Pos.Raw.atEnd; dsimp only
  rw [← utf8Len_eq_utf8ByteSize, h, utf8Len_append]
  cases suf with
  | nil => simp
  | cons c cs =>
    have hpos := char_utf8Size_pos c
    simp only [utf8Len_cons, List.isEmpty_cons, decide_eq_false_iff_not, ge_iff_le]
    omega

theorem pos_raw_next_split (s : String) (pre : List Char) (c : Char) (suf : List Char)
    (h : s.toList = pre ++ c :: suf) :
    String.Pos.Raw.next s ⟨utf8Len pre⟩ = ⟨utf8Len (pre ++ [c])⟩ := by
  unfold String.Pos.Raw.next
  rw [pos_raw_get_split s pre (c :: suf) h]
  simp only [List.headD_cons, utf8Len_append, utf8Len_cons, utf8Len_nil, Nat.add_zero]
  rfl

theorem extract_go2_append (mid tail : List Char) (k : Nat) :
    String.Pos.Raw.extract.go₂ (mid ++ tail) ⟨k⟩ ⟨k + utf8Len mid⟩ = mid := by
  induction mid generalizing k with
  | nil =>
    cases tail with
    | nil => simp [String.Pos.Raw.extract.go₂]
    | cons c cs => simp [String.Pos.Raw.extract.go₂]
  | cons c cs ih =>
    simp only [List.cons_append, utf8Len_cons]
    unfold String.Pos.Raw.extract.go₂
    have hpos := char_utf8Size_pos c
    have hne : (⟨k⟩ : String.Pos.Raw) ≠ ⟨k + (c.utf8Size + utf8Len cs)⟩ := by
      intro h; have := congrArg String.Pos.Raw.byteIdx h; dsimp at this; omega
    simp only [hne, ↓reduceIte]
    have hadd : (⟨k⟩ : String.Pos.Raw) + c = ⟨k + c.utf8Size⟩ := rfl
    rw [hadd]
    have heq : k + (c.utf8Size + utf8Len cs) = (k + c.utf8Size) + utf8Len cs := by omega
    rw [heq, ih (k + c.utf8Size)]

theorem extract_go1_append (pre mid tail : List Char) (k : Nat) :
    String.Pos.Raw.extract.go₁ (pre ++ mid ++ tail) ⟨k⟩ ⟨k + utf8Len pre⟩
      ⟨k + utf8Len pre + utf8Len mid⟩ = mid := by
  induction pre generalizing k with
  | nil =>
    simp only [List.nil_append, utf8Len_nil, Nat.add_zero]
    cases mid with
    | nil =>
      cases tail with
      | nil => simp [String.Pos.Raw.extract.go₁]
      | cons c cs => simp [String.Pos.Raw.extract.go₁, String.Pos.Raw.extract.go₂]
    | cons c cs =>
      simp only [List.cons_append, String.Pos.Raw.extract.go₁, ↓reduceIte]
      exact extract_go2_append (c :: cs) tail k
  | cons c cs ih =>
    simp only [List.cons_append, utf8Len_cons]
    unfold String.Pos.Raw.extract.go₁
    have hpos := char_utf8Size_pos c
    have hne : (⟨k⟩ : String.Pos.Raw) ≠ ⟨k + (c.utf8Size + utf8Len cs)⟩ := by
      intro h; have := congrArg String.Pos.Raw.byteIdx h; dsimp at this; omega
    simp only [hne, ↓reduceIte]
    have hadd : (⟨k⟩ : String.Pos.Raw) + c = ⟨k + c.utf8Size⟩ := rfl
    rw [hadd]
    have heq1 : k + (c.utf8Size + utf8Len cs) = (k + c.utf8Size) + utf8Len cs := by omega
    rw [heq1]
    exact ih (k + c.utf8Size)

theorem pos_raw_extract_split (s : String) (pre mid tail : List Char)
    (h : s.toList = pre ++ mid ++ tail) :
    String.Pos.Raw.extract s ⟨utf8Len pre⟩ ⟨utf8Len (pre ++ mid)⟩ = String.ofList mid := by
  unfold String.Pos.Raw.extract; dsimp only
  rw [utf8Len_append]
  cases mid with
  | nil =>
    simp only [utf8Len_nil, Nat.add_zero, ge_iff_le, le_refl, ↓reduceIte]
  | cons c cs =>
    have hpos := char_utf8Size_pos c
    have hlt : ¬ (utf8Len pre ≥ utf8Len pre + utf8Len (c :: cs)) := by
      simp only [utf8Len_cons]; omega
    simp only [hlt, ↓reduceIte, h]
    congr 1
    simpa using extract_go1_append pre (c :: cs) tail 0

/-! ## `String.splitOn` for 1-byte ASCII separators (`"."`, `":"`) -/

def splitCharAux (sep : Char) (cur : List Char) : List Char → List (List Char)
  | [] => [cur.reverse]
  | c :: cs =>
    if c = sep then cur.reverse :: splitCharAux sep [] cs
    else splitCharAux sep (c :: cur) cs

theorem splitCharAux_eq_splitOnPPrepend (sep : Char) (cur l : List Char) :
    splitCharAux sep cur l = List.splitOnPPrepend (fun x => x == sep) l cur := by
  induction l generalizing cur with
  | nil => rfl
  | cons c cs ih =>
    unfold splitCharAux List.splitOnPPrepend
    by_cases hc : c = sep
    · subst hc; simp [ih]
    · have hne : (c == sep) = false := beq_false_of_ne hc
      simp [hc, hne, ih]

theorem splitCharAux_eq_splitOn (sep : Char) (l : List Char) :
    splitCharAux sep [] l = l.splitOn sep :=
  splitCharAux_eq_splitOnPPrepend sep [] l

theorem splitOnAux_singleton_ascii (s : String) (sepChar : Char) (hc : sepChar.toNat < 128) :
    ∀ (suf : List Char) (pre cur : List Char) (r : List String),
      s.toList = pre ++ cur ++ suf →
      s.splitOnAux (String.singleton sepChar) ⟨utf8Len pre⟩ ⟨utf8Len (pre ++ cur)⟩ 0 r =
        r.reverse ++ (splitCharAux sepChar cur.reverse suf).map String.ofList := by
  have hsep_toList : (String.singleton sepChar).toList = [sepChar] := by
    simp [String.toList_singleton]
  have hsep_size : (String.singleton sepChar).utf8ByteSize = 1 := by
    rw [← utf8Len_eq_utf8ByteSize, hsep_toList]
    simp [char_utf8Size_ascii sepChar hc]
  have hsep_get : String.Pos.Raw.get (String.singleton sepChar) 0 = sepChar := by
    have := pos_raw_get_split (String.singleton sepChar) [] [sepChar] (by simpa using hsep_toList)
    simpa using this
  have hsep_next : String.Pos.Raw.next (String.singleton sepChar) 0 = ⟨1⟩ := by
    have := pos_raw_next_split (String.singleton sepChar) [] sepChar [] (by simpa using hsep_toList)
    simpa [char_utf8Size_ascii sepChar hc] using this
  have hsep_atEnd : String.Pos.Raw.atEnd (String.singleton sepChar) ⟨1⟩ = true := by
    unfold String.Pos.Raw.atEnd; simp [hsep_size]
  intro suf
  induction suf with
  | nil =>
    intro pre cur r h
    rw [String.splitOnAux.eq_def]
    have hat : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur)⟩ = true := by
      simpa using pos_raw_atEnd_split s (pre ++ cur) [] (by simpa using h)
    have hext := pos_raw_extract_split s pre cur [] h
    simp [hat, hext, splitCharAux]
  | cons c cs ih =>
    intro pre cur r h
    rw [String.splitOnAux.eq_def]
    have hat : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur)⟩ = false := by
      simpa using pos_raw_atEnd_split s (pre ++ cur) (c :: cs) (by simpa using h)
    have hget : String.Pos.Raw.get s ⟨utf8Len (pre ++ cur)⟩ = c := by
      simpa using pos_raw_get_split s (pre ++ cur) (c :: cs) (by simpa using h)
    have hnext : String.Pos.Raw.next s ⟨utf8Len (pre ++ cur)⟩ = ⟨utf8Len (pre ++ cur ++ [c])⟩ := by
      simpa [List.append_assoc] using pos_raw_next_split s (pre ++ cur) c cs (by simpa [List.append_assoc] using h)
    simp only [hat, Bool.false_eq_true, ↓reduceIte, hget, hsep_get]
    by_cases hceq : c = sepChar
    · subst hceq
      simp only [beq_self_eq_true, ↓reduceIte, hnext, hsep_next, hsep_atEnd]
      have hunoff : (⟨utf8Len (pre ++ cur ++ [c])⟩ : String.Pos.Raw).unoffsetBy ⟨1⟩ =
          ⟨utf8Len (pre ++ cur)⟩ := by
        simp only [String.Pos.Raw.unoffsetBy, utf8Len_append, utf8Len_cons, utf8Len_nil,
          char_utf8Size_ascii c hc]
        congr 1
      rw [hunoff, pos_raw_extract_split s pre cur (c :: cs) h]
      have hrec := ih (pre ++ cur ++ [c]) [] (String.ofList cur :: r) (by
        simpa [List.append_assoc] using h)
      simpa [splitCharAux, List.append_assoc] using hrec
    · have hne : (c == sepChar) = false := beq_false_of_ne hceq
      simp only [hne, Bool.false_eq_true, ↓reduceIte]
      have hunoff : (⟨utf8Len (pre ++ cur)⟩ : String.Pos.Raw).unoffsetBy 0 = ⟨utf8Len (pre ++ cur)⟩ := by
        simp [String.Pos.Raw.unoffsetBy]
      rw [hunoff, hnext]
      have hrec := ih pre (cur ++ [c]) r (by simpa [List.append_assoc] using h)
      simpa [splitCharAux, hceq, List.append_assoc] using hrec

theorem splitOn_singleton_ascii (s : String) (c : Char) (hc : c.toNat < 128) :
    s.splitOn (String.singleton c) = (s.toList.splitOn c).map String.ofList := by
  have hne : (String.singleton c == "") = false := by
    apply beq_false_of_ne
    intro h
    have := congrArg String.toList h
    simp [String.toList_singleton] at this
  unfold String.splitOn
  simp only [hne, Bool.false_eq_true, ↓reduceIte]
  have h := splitOnAux_singleton_ascii s c hc s.toList [] [] [] (by simp)
  simpa [splitCharAux_eq_splitOn] using h

theorem splitOn_dot (s : String) :
    s.splitOn "." = (s.toList.splitOn '.').map String.ofList :=
  splitOn_singleton_ascii s '.' (by decide)

theorem splitOn_colon (s : String) :
    s.splitOn ":" = (s.toList.splitOn ':').map String.ofList :=
  splitOn_singleton_ascii s ':' (by decide)

/-! ## `String.splitOn "::"` -/

def splitDoubleColonAux (cur : List Char) : List Char → List (List Char)
  | [] => [cur.reverse]
  | [c] => [(c :: cur).reverse]
  | c1 :: c2 :: cs =>
    if c1 = ':' ∧ c2 = ':' then cur.reverse :: splitDoubleColonAux [] cs
    else splitDoubleColonAux (c1 :: cur) (c2 :: cs)

def splitDoubleColon (l : List Char) : List (List Char) := splitDoubleColonAux [] l

theorem splitOnAux_double_colon (s : String) :
    ∀ (n : Nat) (suf pre cur : List Char) (r : List String),
      suf.length = n →
      s.toList = pre ++ cur ++ suf →
      s.splitOnAux "::" ⟨utf8Len pre⟩ ⟨utf8Len (pre ++ cur)⟩ 0 r =
        r.reverse ++ (splitDoubleColonAux cur.reverse suf).map String.ofList := by
  have hsep_toList : ("::").toList = [':', ':'] := rfl
  have hsep_size : ("::").utf8ByteSize = 2 := by
    rw [← utf8Len_eq_utf8ByteSize, hsep_toList]; decide
  have hsep_get0 : String.Pos.Raw.get "::" 0 = ':' := by
    have := pos_raw_get_split "::" [] [':', ':'] rfl; simpa using this
  have hsep_next0 : String.Pos.Raw.next "::" 0 = ⟨1⟩ := by
    have := pos_raw_next_split "::" [] ':' [':'] rfl
    simpa [char_utf8Size_ascii ':' (by decide)] using this
  have hsep_atEnd1 : String.Pos.Raw.atEnd "::" ⟨1⟩ = false := by
    unfold String.Pos.Raw.atEnd; simp [hsep_size]
  have hsep_get1 : String.Pos.Raw.get "::" ⟨1⟩ = ':' := by
    have := pos_raw_get_split "::" [':'] [':'] rfl
    simpa [char_utf8Size_ascii ':' (by decide)] using this
  have hsep_next1 : String.Pos.Raw.next "::" ⟨1⟩ = ⟨2⟩ := by
    have := pos_raw_next_split "::" [':'] ':' [] rfl
    simpa [char_utf8Size_ascii ':' (by decide)] using this
  have hsep_atEnd2 : String.Pos.Raw.atEnd "::" ⟨2⟩ = true := by
    unfold String.Pos.Raw.atEnd; simp [hsep_size]
  have hcolon_sz : (':' : Char).utf8Size = 1 := char_utf8Size_ascii ':' (by decide)
  intro n
  induction n using Nat.strong_induction_on with
  | _ n ih =>
  intro suf pre cur r hlen h
  cases suf with
  | nil =>
    rw [String.splitOnAux.eq_def]
    have hat : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur)⟩ = true := by
      simpa using pos_raw_atEnd_split s (pre ++ cur) [] (by simpa using h)
    have hext := pos_raw_extract_split s pre cur [] h
    simp [hat, hext, splitDoubleColonAux]
  | cons c cs =>
    rw [String.splitOnAux.eq_def]
    have hat : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur)⟩ = false := by
      simpa using pos_raw_atEnd_split s (pre ++ cur) (c :: cs) (by simpa using h)
    have hget : String.Pos.Raw.get s ⟨utf8Len (pre ++ cur)⟩ = c := by
      simpa using pos_raw_get_split s (pre ++ cur) (c :: cs) (by simpa using h)
    have hnext : String.Pos.Raw.next s ⟨utf8Len (pre ++ cur)⟩ = ⟨utf8Len (pre ++ cur ++ [c])⟩ := by
      simpa [List.append_assoc] using pos_raw_next_split s (pre ++ cur) c cs (by simpa [List.append_assoc] using h)
    simp only [hat, Bool.false_eq_true, ↓reduceIte, hget, hsep_get0]
    by_cases hc : c = ':'
    · subst hc
      simp only [beq_self_eq_true, ↓reduceIte, hnext, hsep_next0, hsep_atEnd1, Bool.false_eq_true]
      cases cs with
      | nil =>
        rw [String.splitOnAux.eq_def]
        have hat1 : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur ++ [':'])⟩ = true := by
          simpa [List.append_assoc] using pos_raw_atEnd_split s (pre ++ cur ++ [':']) [] (by simpa [List.append_assoc] using h)
        have hext : String.Pos.Raw.extract s ⟨utf8Len pre⟩ ⟨utf8Len (pre ++ cur ++ [':'])⟩ =
            String.ofList (cur ++ [':']) := by
          simpa [List.append_assoc] using pos_raw_extract_split s pre (cur ++ [':']) [] (by simpa [List.append_assoc] using h)
        simp only [hat1, ↓reduceIte, hext]
        simp [splitDoubleColonAux]
      | cons c2 cs2 =>
        rw [String.splitOnAux.eq_def]
        have hat1 : String.Pos.Raw.atEnd s ⟨utf8Len (pre ++ cur ++ [':'])⟩ = false := by
          simpa [List.append_assoc] using pos_raw_atEnd_split s (pre ++ cur ++ [':']) (c2 :: cs2) (by simpa [List.append_assoc] using h)
        have hget1 : String.Pos.Raw.get s ⟨utf8Len (pre ++ cur ++ [':'])⟩ = c2 := by
          simpa [List.append_assoc] using pos_raw_get_split s (pre ++ cur ++ [':']) (c2 :: cs2) (by simpa [List.append_assoc] using h)
        simp only [hat1, Bool.false_eq_true, ↓reduceIte, hget1, hsep_get1]
        by_cases hc2 : c2 = ':'
        · subst hc2
          have hnext1 : String.Pos.Raw.next s ⟨utf8Len (pre ++ cur ++ [':'])⟩ =
              ⟨utf8Len (pre ++ cur ++ [':', ':'])⟩ := by
            simpa [List.append_assoc] using
              pos_raw_next_split s (pre ++ cur ++ [':']) ':' cs2 (by simpa [List.append_assoc] using h)
          simp only [beq_self_eq_true, ↓reduceIte, hnext1, hsep_next1, hsep_atEnd2]
          have hunoff : (⟨utf8Len (pre ++ cur ++ [':', ':'])⟩ : String.Pos.Raw).unoffsetBy ⟨2⟩ =
              ⟨utf8Len (pre ++ cur)⟩ := by
            simp only [String.Pos.Raw.unoffsetBy, utf8Len_append, utf8Len_cons, utf8Len_nil, hcolon_sz]
            congr 1
          rw [hunoff, pos_raw_extract_split s pre cur (':' :: ':' :: cs2) h]
          have hrec := ih cs2.length (by simp at hlen; omega) cs2 (pre ++ cur ++ [':', ':']) []
            (String.ofList cur :: r) rfl (by simpa [List.append_assoc] using h)
          simpa [splitDoubleColonAux, List.append_assoc] using hrec
        · have hne2 : (c2 == ':') = false := beq_false_of_ne hc2
          simp only [hne2, Bool.false_eq_true, ↓reduceIte]
          have hunoff : (⟨utf8Len (pre ++ cur ++ [':'])⟩ : String.Pos.Raw).unoffsetBy ⟨1⟩ =
              ⟨utf8Len (pre ++ cur)⟩ := by
            simp only [String.Pos.Raw.unoffsetBy, utf8Len_append, utf8Len_cons, utf8Len_nil, hcolon_sz]
            congr 1
          rw [hunoff, hnext]
          have hlen2 : (c2 :: cs2).length < n := by simp at hlen ⊢; omega
          have hrec := ih (c2 :: cs2).length hlen2 (c2 :: cs2) pre (cur ++ [':']) r rfl
            (by simpa [List.append_assoc] using h)
          simpa [splitDoubleColonAux, hc2, List.append_assoc] using hrec
    · have hne : (c == ':') = false := beq_false_of_ne hc
      simp only [hne, Bool.false_eq_true, ↓reduceIte]
      have hunoff : (⟨utf8Len (pre ++ cur)⟩ : String.Pos.Raw).unoffsetBy 0 = ⟨utf8Len (pre ++ cur)⟩ := by
        simp [String.Pos.Raw.unoffsetBy]
      rw [hunoff, hnext]
      have hrec := ih cs.length (by simp at hlen; omega) cs pre (cur ++ [c]) r rfl
        (by simpa [List.append_assoc] using h)
      cases cs with
      | nil =>
        simpa [splitDoubleColonAux, List.append_assoc] using hrec
      | cons c2 cs2 =>
        simpa [splitDoubleColonAux, hc, List.append_assoc] using hrec

theorem splitOn_double_colon (s : String) :
    s.splitOn "::" = (splitDoubleColon s.toList).map String.ofList := by
  have hne : (("::" : String) == "") = false := rfl
  unfold String.splitOn
  simp only [hne, Bool.false_eq_true, ↓reduceIte]
  have h := splitOnAux_double_colon s s.toList.length s.toList [] [] [] rfl (by simp)
  simpa [splitDoubleColon] using h

/-! ## `String.takeWhile` to `List.takeWhile` -/

private theorem list_takeWhile_of_split {α} (p : α → Bool) (a b : List α)
    (ha : ∀ x ∈ a, p x = true) (hb : ∀ x, b.head? = some x → p x = false) :
    (a ++ b).takeWhile p = a := by
  induction a with
  | nil =>
    cases b with
    | nil => rfl
    | cons x xs =>
      simp [List.takeWhile, hb x rfl]
  | cons y ys ih =>
    simp [List.takeWhile, ha y List.mem_cons_self, ih (fun x hx => ha x (List.mem_cons_of_mem y hx))]

theorem string_takeWhile_toList (s : String) (p : Char → Bool) :
    (s.takeWhile p).copy.toList = s.toList.takeWhile p := by
  have happ : (s.takeWhile p).copy.toList ++ (s.dropWhile p).copy.toList = s.toList := by
    rw [← String.toList_append, String.takeWhile_append_dropWhile]
  have hall : ∀ c ∈ (s.takeWhile p).copy.toList, p c = true := by
    have h1 := String.all_takeWhile (s := s) (pat := p)
    rw [String.Slice.all_bool_eq] at h1
    exact List.all_eq_true.mp h1
  have hhead : ∀ c, (s.dropWhile p).copy.toList.head? = some c → p c = false := by
    intro c hc
    have h1 := String.startsWith_dropWhile (s := s) (pat := p)
    rw [String.Slice.startsWith_bool_eq_head?, hc] at h1
    simpa using h1
  rw [← happ]
  exact (list_takeWhile_of_split p _ _ hall hhead).symm

/-! ## Decimal IPv4 octet bridge (`String.toNat?` + `toString`) -/

def ipv4OctetSpec (x : String) : Bool :=
  x.toList.all Char.isDigit && x.toNat?.any fun n => n < 256 && toString n == x

def ipv4OctetChars : List Char → Bool
  | [c0] => c0.isDigit
  | [c0, c1] => c0.isDigit && c1.isDigit && c0 != '0'
  | [c0, c1, c2] =>
    c0.isDigit && c1.isDigit && c2.isDigit && c0 != '0' &&
      decide (100 * (c0.toNat - 48) + 10 * (c1.toNat - 48) + (c2.toNat - 48) < 256)
  | _ => false

private theorem isDigit_ne_underscore (c : Char) (h : c.isDigit = true) : c ≠ '_' := by
  intro heq; subst heq; revert h; decide

private theorem digit_bounds (c : Char) (h : c.isDigit = true) :
    48 ≤ c.toNat ∧ c.toNat ≤ 57 := by
  simp only [Char.isDigit, Bool.and_eq_true, decide_eq_true_eq] at h
  exact h

private theorem digit_char_of_sub (c : Char) (h : c.isDigit = true) :
    (c.toNat - 48).digitChar = c := by
  have ⟨h1, h2⟩ := digit_bounds c h
  have hmem : c.toNat ∈ [48, 49, 50, 51, 52, 53, 54, 55, 56, 57] := by
    simp only [List.mem_cons, List.not_mem_nil, or_false]; omega
  have hc : c = Char.ofNat c.toNat := (Char.ofNat_toNat c).symm
  rw [hc]
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  rcases List.mem_cons.mp hmem with h0 | hmem; · rw [h0]; rfl
  have h0 := List.mem_singleton.mp hmem; rw [h0]; rfl

private theorem toNat?_of_all_digits (x : String) (hne : x.toList ≠ [])
    (hall : x.toList.all Char.isDigit = true) :
    x.toNat? = some (x.toList.foldl (fun n c => n * 10 + (c.toNat - 48)) 0) := by
  have hd : ∀ c ∈ x.toList, c.isDigit = true := List.all_eq_true.mp hall
  have hnu : ∀ c ∈ x.toList, c ≠ '_' := fun c hc => isDigit_ne_underscore c (hd c hc)
  have hcopy : x.toSlice.copy = x := String.copy_toSlice
  have hisNat : x.toSlice.isNat = true := by
    rw [String.Slice.isNat_iff, hcopy]
    refine ⟨?_, ?_, ?_, ?_, ?_⟩
    · cases h1 : x.toSlice.isEmpty
      · rfl
      · exfalso
        have hsz := String.Slice.isEmpty_iff.mp h1
        have hlen := utf8Len_eq_utf8ByteSize x
        cases hl : x.toList with
        | nil => exact hne hl
        | cons c cs =>
          have hpos := char_utf8Size_pos c
          rw [hl] at hlen
          simp only [utf8Len_cons] at hlen
          change x.utf8ByteSize = 0 at hsz
          omega
    · intro c hc; exact Or.inl (hd c hc)
    · intro hsub
      obtain ⟨l₁, l₂, heq⟩ := hsub
      have hmem : '_' ∈ x.toList := by rw [← heq]; simp
      exact hnu '_' hmem rfl
    · intro hhead
      cases hl : x.toList with
      | nil => exact hne hl
      | cons c cs =>
        rw [hl] at hhead; simp at hhead; exact hnu c (hl ▸ List.mem_cons_self) hhead
    · intro hlast
      exact hnu '_' (List.mem_of_getLast? hlast) rfl
  unfold String.toNat? String.Slice.toNat?
  simp only [hisNat, ↓reduceIte]
  rw [String.Slice.foldl_eq_foldl_toList, hcopy]
  congr 1
  have hfold : ∀ (l : List Char) (init : Nat), (∀ c ∈ l, c ≠ '_') →
      l.foldl (fun n c => if c = '_' then n else n * 10 + (c.toNat - ('0' : Char).toNat)) init =
      l.foldl (fun n c => n * 10 + (c.toNat - 48)) init := by
    intro l
    induction l with
    | nil => intro _ _; rfl
    | cons c cs ih =>
      intro init h'
      simp only [List.foldl_cons, h' c List.mem_cons_self, ↓reduceIte]
      exact ih _ (fun y hy => h' y (List.mem_cons_of_mem c hy))
  exact hfold x.toList 0 hnu

private theorem nat_repr_two_digits (c0 c1 : Char) (h0 : c0.isDigit = true) (h1 : c1.isDigit = true)
    (hne : c0 ≠ '0') :
    (Nat.repr (10 * (c0.toNat - 48) + (c1.toNat - 48))).toList = [c0, c1] := by
  have ⟨a0, b0⟩ := digit_bounds c0 h0
  have ⟨a1, b1⟩ := digit_bounds c1 h1
  have hgt0 : 48 < c0.toNat := by
    have : c0.toNat ≠ 48 := fun heq => hne (by
      have : c0 = Char.ofNat c0.toNat := (Char.ofNat_toNat c0).symm
      rw [this, heq])
    omega
  set n := 10 * (c0.toNat - 48) + (c1.toNat - 48)
  have hge : 10 ≤ n := by omega
  have hdiv : n / 10 = c0.toNat - 48 := by omega
  have hmod : n % 10 = c1.toNat - 48 := by omega
  rw [Nat.repr_of_ge hge, hdiv, hmod, Nat.repr_of_lt (by omega),
    String.toList_append, String.toList_singleton, String.toList_singleton,
    digit_char_of_sub c0 h0, digit_char_of_sub c1 h1]
  rfl

private theorem nat_repr_three_digits (c0 c1 c2 : Char)
    (h0 : c0.isDigit = true) (h1 : c1.isDigit = true) (h2 : c2.isDigit = true) (hne : c0 ≠ '0') :
    (Nat.repr (100 * (c0.toNat - 48) + 10 * (c1.toNat - 48) + (c2.toNat - 48))).toList = [c0, c1, c2] := by
  have ⟨a0, b0⟩ := digit_bounds c0 h0
  have ⟨a1, b1⟩ := digit_bounds c1 h1
  have ⟨a2, b2⟩ := digit_bounds c2 h2
  have hgt0 : 48 < c0.toNat := by
    have : c0.toNat ≠ 48 := fun heq => hne (by
      have : c0 = Char.ofNat c0.toNat := (Char.ofNat_toNat c0).symm
      rw [this, heq])
    omega
  set n := 100 * (c0.toNat - 48) + 10 * (c1.toNat - 48) + (c2.toNat - 48)
  have hge : 10 ≤ n := by omega
  have hdiv : n / 10 = 10 * (c0.toNat - 48) + (c1.toNat - 48) := by omega
  have hmod : n % 10 = c2.toNat - 48 := by omega
  rw [Nat.repr_of_ge hge, hdiv, hmod, String.toList_append,
    nat_repr_two_digits c0 c1 h0 h1 hne, String.toList_singleton, digit_char_of_sub c2 h2]
  rfl

private theorem nat_repr_head_ne_zero (n : Nat) (hn : 0 < n) :
    (Nat.repr n).toList.head? ≠ some '0' := by
  induction n using Nat.strong_induction_on with
  | _ n ih =>
  by_cases h10 : n < 10
  · rw [Nat.repr_of_lt h10, String.toList_singleton]
    simp only [List.head?_cons, ne_eq, Option.some.injEq]
    have hmem : n ∈ [1, 2, 3, 4, 5, 6, 7, 8, 9] := by
      simp only [List.mem_cons, List.not_mem_nil, or_false]; omega
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    rcases List.mem_cons.mp hmem with rfl | hmem; · decide
    have := List.mem_singleton.mp hmem; subst this; decide
  · rw [Nat.repr_of_ge (by omega), String.toList_append]
    have hdpos : 0 < n / 10 := by omega
    have hlt : n / 10 < n := by omega
    have hne : (Nat.repr (n / 10)).toList ≠ [] := by
      intro he
      have hne_str : Nat.repr (n / 10) ≠ "" := Nat.repr_ne_empty
      apply hne_str
      rw [← String.ofList_toList (s := Nat.repr (n / 10)), he]
    cases hl : (Nat.repr (n / 10)).toList with
    | nil => exact absurd hl hne
    | cons c cs =>
      have := ih (n / 10) hlt hdpos
      rw [hl] at this
      simpa using this

private theorem nat_repr_length_le_of_lt_256 (n : Nat) (hn : n < 256) :
    (Nat.repr n).toList.length ≤ 3 := by
  by_cases h10 : n < 10
  · rw [Nat.repr_of_lt h10, String.toList_singleton]; simp
  · rw [Nat.repr_of_ge (by omega), String.toList_append, List.length_append, String.toList_singleton]
    by_cases h100 : n / 10 < 10
    · rw [Nat.repr_of_lt h100, String.toList_singleton]; simp
    · rw [Nat.repr_of_ge (by omega), String.toList_append, List.length_append, String.toList_singleton]
      have h1000 : n / 10 / 10 < 10 := by omega
      rw [Nat.repr_of_lt h1000, String.toList_singleton]; simp

theorem ipv4OctetSpec_eq_chars (x : String) :
    ipv4OctetSpec x = ipv4OctetChars x.toList := by
  unfold ipv4OctetSpec
  cases hl : x.toList with
  | nil =>
    have hx : x = "" := by
      apply String.toList_injective; simpa using hl
    subst hx
    have hnone : ("" : String).toNat? = none := by
      unfold String.toNat? String.Slice.toNat?
      have hfn : ("" : String).toSlice.isNat = false := by
        cases h : ("" : String).toSlice.isNat
        · rfl
        · exfalso; have := (String.Slice.isNat_iff.mp h).1; revert this; decide
      simp [hfn]
    simp [hnone, ipv4OctetChars]
  | cons c0 tl =>
    by_cases hall : (c0 :: tl).all Char.isDigit = true
    · have hne : x.toList ≠ [] := by rw [hl]; simp
      have hnat := toNat?_of_all_digits x hne (by rw [hl]; exact hall)
      rw [hnat, hl]
      simp only [hall, Bool.true_and, Option.any_some]
      set n := (c0 :: tl).foldl (fun a c => a * 10 + (c.toNat - 48)) 0
      have toString_eq : toString n = Nat.repr n := rfl
      rw [toString_eq]
      cases tl with
      | nil =>
        have h0 : c0.isDigit = true := by simpa using hall
        have ⟨a0, b0⟩ := digit_bounds c0 h0
        have hn : n = c0.toNat - 48 := by simp [n]
        have hrepr : Nat.repr n = x := by
          apply String.toList_injective
          rw [hl, hn, Nat.repr_of_lt (by omega), String.toList_singleton, digit_char_of_sub c0 h0]
        rw [hrepr, hn]
        simp [ipv4OctetChars, h0, show c0.toNat - 48 < 256 by omega]
      | cons c1 tl2 =>
        cases tl2 with
        | nil =>
          have h0 : c0.isDigit = true := by simp at hall; exact hall.1
          have h1 : c1.isDigit = true := by simp at hall; exact hall.2
          have ⟨a0, b0⟩ := digit_bounds c0 h0
          have ⟨a1, b1⟩ := digit_bounds c1 h1
          have hn : n = 10 * (c0.toNat - 48) + (c1.toNat - 48) := by simp [n]; omega
          by_cases hz : c0 = '0'
          · subst hz
            have hne_repr : Nat.repr n ≠ x := by
              intro heq
              have hlen := congrArg (fun s => s.toList.length) heq
              rw [hl] at hlen
              have hlt10 : n < 10 := by rw [hn]; change 10 * (48 - 48) + (c1.toNat - 48) < 10; omega
              rw [Nat.repr_of_lt hlt10, String.toList_singleton] at hlen
              simp at hlen
            simp [ipv4OctetChars, h0, h1, beq_false_of_ne hne_repr]
          · have hrepr : Nat.repr n = x := by
              apply String.toList_injective
              rw [hl, hn]; exact nat_repr_two_digits c0 c1 h0 h1 hz
            have hlt : n < 256 := by omega
            simp [ipv4OctetChars, h0, h1, hz, hrepr, hlt]
        | cons c2 tl3 =>
          cases tl3 with
          | nil =>
            have h0 : c0.isDigit = true := by simp at hall; exact hall.1
            have h1 : c1.isDigit = true := by simp at hall; exact hall.2.1
            have h2 : c2.isDigit = true := by simp at hall; exact hall.2.2
            have ⟨a0, b0⟩ := digit_bounds c0 h0
            have ⟨a1, b1⟩ := digit_bounds c1 h1
            have ⟨a2, b2⟩ := digit_bounds c2 h2
            have hn : n = 100 * (c0.toNat - 48) + 10 * (c1.toNat - 48) + (c2.toNat - 48) := by
              simp [n]; omega
            by_cases hz : c0 = '0'
            · subst hz
              have hne_repr : Nat.repr n ≠ x := by
                intro heq
                have hhd := congrArg (fun s => s.toList.head?) heq
                rw [hl] at hhd
                by_cases hn0 : n = 0
                · rw [hn0] at heq
                  have hlen := congrArg (fun s => s.toList.length) heq
                  rw [hl] at hlen
                  have h1' : (Nat.repr 0).toList.length = 1 := rfl
                  have h3' : [ '0', c1, c2 ].length = 3 := rfl
                  omega
                · exact nat_repr_head_ne_zero n (by omega) (by simpa using hhd)
              simp [ipv4OctetChars, h0, h1, h2, beq_false_of_ne hne_repr]
            · have hrepr : Nat.repr n = x := by
                apply String.toList_injective
                rw [hl, hn]; exact nat_repr_three_digits c0 c1 c2 h0 h1 h2 hz
              rw [hrepr, hn]
              have hbn : (c0 != '0') = true := by simp [hz]
              simp [ipv4OctetChars, h0, h1, h2, hbn]
          | cons c3 tl4 =>
            simp only [ipv4OctetChars]
            by_cases hlt : n < 256
            · have hne_repr : Nat.repr n ≠ x := by
                intro heq
                have hlen := congrArg (fun s => s.toList.length) heq
                rw [hl] at hlen
                have hle3 := nat_repr_length_le_of_lt_256 n hlt
                have hge4 : 4 ≤ (c0 :: c1 :: c2 :: c3 :: tl4).length := by simp
                omega
              simp [hlt, beq_false_of_ne hne_repr]
            · simp [hlt]
    · have hfalse : (c0 :: tl).all Char.isDigit = false := by
        cases h : (c0 :: tl).all Char.isDigit <;> simp_all
      simp only [hfalse, Bool.false_and]
      cases tl with
      | nil => simp [ipv4OctetChars]; simpa using hfalse
      | cons c1 tl2 =>
        cases tl2 with
        | nil =>
          simp only [List.all_cons, List.all_nil, Bool.and_true] at hfalse
          simp [ipv4OctetChars, hfalse]
        | cons c2 tl3 =>
          cases tl3 with
          | nil =>
            simp only [List.all_cons, List.all_nil, Bool.and_true] at hfalse
            simp only [ipv4OctetChars, Bool.false_eq]
            cases hc0 : c0.isDigit <;> cases hc1 : c1.isDigit <;> cases hc2 : c2.isDigit <;> simp_all
          | cons c3 tl4 => rfl

/-! ## `ipvFutureSpec` & `hostOnly` unfolding + ASCII-necessity theorems -/

def ipvFutureSpec (s : String) : Bool :=
  let version := (s.drop 1).toString.takeWhile Char.isHexDigit
  let tail := (s.drop (version.toString.length + 1)).toString
  (s.startsWith "v" || s.startsWith "V") && !version.isEmpty &&
    tail.startsWith "." && tail.length > 1 &&
    (tail.drop 1).toString.toList.all ipvFutureTailCharSpec

theorem hostOnly_eq_spec (s : String) :
    UPProtocol.Basics.UUri.hostOnly s =
      if s.startsWith "[" && s.endsWith "]" then
        let inside := ((s.drop 1).dropEnd 1).toString
        UPProtocol.Basics.UUri.ipv6 inside || ipvFutureSpec inside
      else s == UPProtocol.Basics.UUri.anyAuthority ||
        (!s.isEmpty && s.toList.all UPProtocol.Basics.UUri.hostChar) := by
  rfl

theorem ipv4OctetChars_ascii (l : List Char) (h : ipv4OctetChars l = true) :
    ∀ c ∈ l, c.toNat < 128 := by
  have hd : ∀ c : Char, c.isDigit = true → c.toNat < 128 := fun c hc => by
    have := digit_bounds c hc; omega
  cases l with
  | nil => simp [ipv4OctetChars] at h
  | cons c0 l1 =>
    cases l1 with
    | nil =>
      simp only [ipv4OctetChars] at h
      intro c hc; simp at hc; subst hc; exact hd c h
    | cons c1 l2 =>
      cases l2 with
      | nil =>
        simp only [ipv4OctetChars, Bool.and_eq_true] at h
        intro c hc; simp at hc; rcases hc with rfl | rfl
        · exact hd c h.1.1
        · exact hd c h.1.2
      | cons c2 l3 =>
        cases l3 with
        | nil =>
          simp only [ipv4OctetChars, Bool.and_eq_true] at h
          intro c hc; simp at hc; rcases hc with rfl | rfl | rfl
          · exact hd c h.1.1.1.1
          · exact hd c h.1.1.1.2
          · exact hd c h.1.1.2
        | cons _ _ => simp [ipv4OctetChars] at h

theorem splitOn_mem_of_ne {α} [BEq α] [LawfulBEq α] (sep : α) (l : List α) (x : α)
    (hmem : x ∈ l) (hne : x ≠ sep) : ∃ part ∈ l.splitOn sep, x ∈ part := by
  have hgo : ∀ (cur rest : List α), (x ∈ cur ∨ x ∈ rest) →
      ∃ part ∈ List.splitOnPPrepend (fun y => y == sep) rest cur, x ∈ part := by
    intro cur rest
    induction rest generalizing cur with
    | nil =>
      intro h; simp only [List.not_mem_nil, or_false] at h
      exact ⟨cur.reverse, List.mem_singleton.mpr rfl, List.mem_reverse.mpr h⟩
    | cons y ys ih =>
      intro h
      unfold List.splitOnPPrepend
      by_cases hy : y = sep
      · subst hy
        simp only [beq_self_eq_true, ↓reduceIte]
        rcases h with hcur | hrest
        · exact ⟨cur.reverse, List.mem_cons_self, List.mem_reverse.mpr hcur⟩
        · rcases List.mem_cons.mp hrest with rfl | hys
          · exact absurd rfl hne
          · obtain ⟨p, hp, hx⟩ := ih [] (Or.inr hys)
            exact ⟨p, List.mem_cons_of_mem _ hp, hx⟩
      · have hfy : (y == sep) = false := beq_false_of_ne hy
        simp only [hfy, Bool.false_eq_true, ↓reduceIte]
        rcases h with hcur | hrest
        · exact ih (y :: cur) (Or.inl (List.mem_cons_of_mem y hcur))
        · rcases List.mem_cons.mp hrest with rfl | hys
          · exact ih (x :: cur) (Or.inl List.mem_cons_self)
          · exact ih (y :: cur) (Or.inr hys)
  exact hgo [] l (Or.inr hmem)

theorem splitDoubleColon_mem_of_ne_colon (l : List Char) (c : Char)
    (hmem : c ∈ l) (hne : c ≠ ':') : ∃ part ∈ splitDoubleColon l, c ∈ part := by
  have hgo : ∀ (n : Nat) (cur rest : List Char), rest.length = n → (c ∈ cur ∨ c ∈ rest) →
      ∃ part ∈ splitDoubleColonAux cur rest, c ∈ part := by
    intro n
    induction n using Nat.strong_induction_on with
    | _ n ih =>
    intro cur rest hlen h
    match rest with
    | [] =>
      simp only [List.not_mem_nil, or_false] at h
      exact ⟨cur.reverse, List.mem_singleton.mpr rfl, List.mem_reverse.mpr h⟩
    | [x] =>
      unfold splitDoubleColonAux
      refine ⟨(x :: cur).reverse, List.mem_singleton.mpr rfl, List.mem_reverse.mpr ?_⟩
      rcases h with hcur | hrest
      · exact List.mem_cons_of_mem x hcur
      · have heq := List.mem_singleton.mp hrest; subst heq; exact List.mem_cons_self
    | x1 :: x2 :: xs =>
      unfold splitDoubleColonAux
      by_cases hcc : x1 = ':' ∧ x2 = ':'
      · simp only [hcc, and_self, ↓reduceIte]
        rcases h with hcur | hrest
        · exact ⟨cur.reverse, List.mem_cons_self, List.mem_reverse.mpr hcur⟩
        · rcases List.mem_cons.mp hrest with rfl | hrest2
          · exact absurd hcc.1 hne
          · rcases List.mem_cons.mp hrest2 with rfl | hxs
            · exact absurd hcc.2 hne
            · obtain ⟨p, hp, hcp⟩ := ih xs.length (by simp at hlen; omega) [] xs rfl (Or.inr hxs)
              exact ⟨p, List.mem_cons_of_mem _ hp, hcp⟩
      · simp only [hcc, ↓reduceIte]
        have hlt : (x2 :: xs).length < n := by simp at hlen ⊢; omega
        apply ih (x2 :: xs).length hlt (x1 :: cur) (x2 :: xs) rfl
        rcases h with hcur | hrest
        · exact Or.inl (List.mem_cons_of_mem x1 hcur)
        · rcases List.mem_cons.mp hrest with rfl | hrest2
          · exact Or.inl List.mem_cons_self
          · exact Or.inr hrest2
  exact hgo l.length [] l rfl (Or.inr hmem)

theorem ipv4Tail_ascii (s : String) (h : UPProtocol.Basics.UUri.ipv4Tail s = true) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  unfold UPProtocol.Basics.UUri.ipv4Tail at h
  rw [splitOn_dot] at h
  have hall := (Bool.and_eq_true _ _).mp h |>.2
  have hall' := List.all_eq_true.mp hall
  intro c hc
  by_cases hdot : c = '.'
  · subst hdot; decide
  · obtain ⟨part, hpmem, hcpart⟩ := splitOn_mem_of_ne '.' s.toList c hc hdot
    have hp : ipv4OctetSpec (String.ofList part) = true :=
      hall' (String.ofList part) (List.mem_map_of_mem hpmem)
    rw [ipv4OctetSpec_eq_chars, String.toList_ofList] at hp
    exact ipv4OctetChars_ascii part hp c hcpart

theorem h16_ascii (s : String) (h : UPProtocol.Basics.UUri.h16 s = true) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  unfold UPProtocol.Basics.UUri.h16 at h
  simp only [Bool.and_eq_true, List.all_eq_true] at h
  intro c hc
  exact isHexDigit_ascii c (h.2 c hc)

theorem groups_ascii (s : String) (allowV4 : Bool) (n : Nat)
    (h : UPProtocol.Basics.UUri.groups s allowV4 = some n) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  unfold UPProtocol.Basics.UUri.groups at h
  by_cases hemp : s.isEmpty = true
  · have hsz : s.utf8ByteSize = 0 := by simpa [String.isEmpty] using hemp
    have hl : s.toList = [] := by
      have hlen := utf8Len_eq_utf8ByteSize s
      cases h1 : s.toList with
      | nil => rfl
      | cons c cs =>
        have hpos := char_utf8Size_pos c
        rw [h1] at hlen; simp only [utf8Len_cons] at hlen; omega
    intro c hc; rw [hl] at hc; cases hc
  · simp only [hemp, Bool.false_eq_true, ↓reduceIte, splitOn_colon] at h
    intro c hc
    by_cases hcol : c = ':'
    · subst hcol; decide
    · obtain ⟨part, hpmem, hcpart⟩ := splitOn_mem_of_ne ':' s.toList c hc hcol
      set parts := s.toList.splitOn ':'
      cases hparts : parts.getLast? with
      | none =>
        have hnil : parts = [] := List.getLast?_eq_none_iff.mp hparts
        rw [hnil] at hpmem; cases hpmem
      | some last =>
        have hmap_last : (parts.map String.ofList).getLast? = some (String.ofList last) := by
          rw [List.getLast?_map, hparts]; rfl
        have hdrop : (parts.map String.ofList).dropLast = parts.dropLast.map String.ofList :=
          (List.map_dropLast).symm
        have hsplit : parts = parts.dropLast ++ [last] := by
          have hne : parts ≠ [] := fun hnil => by rw [hnil] at hparts; cases hparts
          have hl : parts.getLast hne = last := by
            rw [List.getLast?_eq_getLast_of_ne_nil hne] at hparts
            exact Option.some.inj hparts
          rw [← hl]
          exact (List.dropLast_append_getLast hne).symm
        simp only [hmap_last, Option.bind_some, hdrop, List.all_map, Function.comp_def] at h
        cases hg : parts.dropLast.all (fun x => UPProtocol.Basics.UUri.h16 (String.ofList x))
        · rw [hg] at h; cases h
        · rw [hsplit] at hpmem
          rcases List.mem_append.mp hpmem with hdl | hlst
          · have hh := List.all_eq_true.mp hg part hdl
            exact h16_ascii (String.ofList part) hh c (by simpa using hcpart)
          · have heq := List.mem_singleton.mp hlst
            subst heq
            simp only [hg, guard, ↓reduceIte, pure, Option.pure_def, Bind.bind, Option.bind_some] at h
            by_cases hh : UPProtocol.Basics.UUri.h16 (String.ofList part) = true
            · exact h16_ascii (String.ofList part) hh c (by simpa using hcpart)
            · simp only [hh, ↓reduceIte] at h
              cases hv4 : (allowV4 && UPProtocol.Basics.UUri.ipv4Tail (String.ofList part))
              · rw [hv4] at h; cases h
              · simp only [Bool.and_eq_true] at hv4
                exact ipv4Tail_ascii (String.ofList part) hv4.2 c (by simpa using hcpart)

theorem ipv6_ascii (s : String) (h : UPProtocol.Basics.UUri.ipv6 s = true) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  unfold UPProtocol.Basics.UUri.ipv6 at h
  rw [splitOn_double_colon] at h
  intro c hc
  by_cases hcol : c = ':'
  · subst hcol; decide
  · obtain ⟨part, hpmem, hcpart⟩ := splitDoubleColon_mem_of_ne_colon s.toList c hc hcol
    match hs : splitDoubleColon s.toList with
    | [] => rw [hs] at hpmem; cases hpmem
    | [a] =>
      rw [hs] at h hpmem
      have heq := List.mem_singleton.mp hpmem; subst heq
      simp only [List.map_cons, List.map_nil, beq_iff_eq] at h
      exact groups_ascii (String.ofList part) true 8 h c (by simpa using hcpart)
    | [a, b] =>
      rw [hs] at h hpmem
      simp only [List.map_cons, List.map_nil, Option.any_eq_true] at h
      obtain ⟨l, hl, r, hr, _⟩ := h
      simp only [List.mem_cons, List.not_mem_nil, or_false] at hpmem
      rcases hpmem with rfl | rfl
      · exact groups_ascii (String.ofList part) false l hl c (by simpa using hcpart)
      · exact groups_ascii (String.ofList part) true r hr c (by simpa using hcpart)
    | _ :: _ :: _ :: _ =>
      rw [hs] at h; simp at h

private theorem mem_takeWhile_true {α} (p : α → Bool) (l : List α) (x : α)
    (h : x ∈ l.takeWhile p) : p x = true := by
  induction l with
  | nil => simp at h
  | cons y ys ih =>
    unfold List.takeWhile at h
    cases hy : p y
    · simp [hy] at h
    · simp only [hy, ↓reduceIte, List.mem_cons] at h
      rcases h with rfl | h'
      · exact hy
      · exact ih h'

theorem ipvFutureSpec_ascii (s : String) (h : ipvFutureSpec s = true) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  unfold ipvFutureSpec at h
  simp only [Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at h
  obtain ⟨⟨⟨⟨hv, _⟩, hdot⟩, _⟩, htail⟩ := h
  set ver : String := ((s.drop 1).toString.takeWhile Char.isHexDigit).copy
  have hver_list : ver.toList = (s.toList.drop 1).takeWhile Char.isHexDigit := by
    have hdrop1 : (s.drop 1).toString.toList = s.toList.drop 1 := String.toList_copy_drop
    rw [show ver = ((s.drop 1).toString.takeWhile Char.isHexDigit).copy from rfl,
      string_takeWhile_toList, hdrop1]
  have hdrop_ver : (s.drop (ver.length + 1)).toString.toList = s.toList.drop (ver.length + 1) :=
    String.toList_copy_drop
  have hdrop_tail : ((s.drop (ver.length + 1)).toString.drop 1).toString.toList =
      s.toList.drop (ver.length + 2) := by
    have h1 : ((s.drop (ver.length + 1)).toString.drop 1).copy.toList =
        (s.drop (ver.length + 1)).toString.toList.drop 1 := String.toList_copy_drop
    change ((s.drop (ver.length + 1)).toString.drop 1).copy.toList = _
    rw [h1, hdrop_ver, List.drop_drop, Nat.add_assoc]
  have hdot_pref : ['.'] <+: s.toList.drop (ver.length + 1) := by
    have hdot' : (s.drop (ver.length + 1)).toString.startsWith "." = true := hdot
    have := String.startsWith_string_iff.mp hdot'
    simpa [hdrop_ver] using this
  have hv_pref : ['v'] <+: s.toList ∨ ['V'] <+: s.toList := by
    rcases hv with h1' | h2'
    · exact Or.inl (String.startsWith_string_iff.mp h1')
    · exact Or.inr (String.startsWith_string_iff.mp h2')
  have hs_split : s.toList =
      s.toList.take 1 ++ (s.toList.drop 1).take ver.length ++
      ((s.toList.drop (ver.length + 1)).take 1 ++ s.toList.drop (ver.length + 2)) := by
    have ha : (s.toList.drop 1).take ver.length ++ (s.toList.drop 1).drop ver.length = s.toList.drop 1 :=
      List.take_append_drop _ _
    have hb : (s.toList.drop (ver.length + 1)).take 1 ++
        (s.toList.drop (ver.length + 1)).drop 1 = s.toList.drop (ver.length + 1) :=
      List.take_append_drop _ _
    rw [List.drop_drop] at hb
    have hcomm : 1 + ver.length = ver.length + 1 := Nat.add_comm _ _
    have hcomm2 : ver.length + 1 + 1 = ver.length + 2 := by omega
    rw [hcomm2] at hb
    rw [hb, List.append_assoc, ← hcomm, ← List.drop_drop, ha, List.take_append_drop]
  intro c hc
  rw [hs_split] at hc
  simp only [List.mem_append] at hc
  rcases hc with (h0 | h2) | (h3 | h4)
  · rcases hv_pref with ⟨t, ht⟩ | ⟨t, ht⟩
    · rw [← ht] at h0; simp at h0; subst h0; decide
    · rw [← ht] at h0; simp at h0; subst h0; decide
  · have hlen_ver : ver.length = ((s.toList.drop 1).takeWhile Char.isHexDigit).length := by
      rw [← hver_list]; rfl
    have htake : (s.toList.drop 1).take ver.length = (s.toList.drop 1).takeWhile Char.isHexDigit := by
      rw [hlen_ver]
      obtain ⟨rest, hrest⟩ := List.takeWhile_prefix (p := Char.isHexDigit) (l := s.toList.drop 1)
      conv_lhs => arg 2; rw [← hrest]
      exact List.take_left
    rw [htake] at h2
    exact isHexDigit_ascii c (mem_takeWhile_true Char.isHexDigit _ c h2)
  · obtain ⟨t, ht⟩ := hdot_pref
    rw [← ht] at h3; simp at h3; subst h3; decide
  · have htail' : ((s.drop (ver.length + 1)).toString.drop 1).toString.toList.all ipvFutureTailCharSpec = true :=
      htail
    rw [hdrop_tail] at htail'
    exact ipvFutureTailCharSpec_ascii c (List.all_eq_true.mp htail' c h4)

private theorem bracket_split (s : String) (h1 : s.startsWith "[" = true) (h2 : s.endsWith "]" = true) :
    (s.toList = ['['] ∧ False) ∨
      ∃ mid, s.toList = '[' :: (mid ++ [']']) ∧ ((s.drop 1).dropEnd 1).toString.toList = mid := by
  have hp := String.startsWith_string_iff.mp h1
  have hsuf : "]".toList <:+ s.toList := by
    have := String.Slice.endsWith_string_iff.mp (by rw [String.endsWith_toSlice]; exact h2)
    rwa [String.copy_toSlice] at this
  obtain ⟨t1, ht1⟩ := hp
  obtain ⟨t2, ht2⟩ := hsuf
  have hin : ((s.drop 1).dropEnd 1).toString.toList = (s.toList.drop 1).take ((s.toList.drop 1).length - 1) := by
    change ((s.drop 1).dropEnd 1).copy.toList = _
    rw [String.Slice.toList_copy_dropEnd, String.toList_copy_drop]
  cases hl : s.toList with
  | nil => rw [hl] at ht1; simp at ht1
  | cons first rest =>
    have hfirst : first = '[' := by rw [hl] at ht1; simp at ht1; exact ht1.1.symm
    cases hrev : rest.reverse with
    | nil =>
      have : rest = [] := List.reverse_eq_nil_iff.mp hrev
      rw [hl, this] at ht2
      have hlast : (t2 ++ [']']).getLast? = ([first]).getLast? := by
        change (t2 ++ "]".toList).getLast? = _; rw [ht2]
      simp [hfirst] at hlast
    | cons last midRev =>
      have hrest : rest = midRev.reverse ++ [last] := by
        have := congrArg List.reverse hrev; simpa using this
      have hlast : last = ']' := by
        have hgl1 : (t2 ++ [']']).getLast? = some ']' := by simp
        have hgl2 : ((first :: midRev.reverse) ++ [last]).getLast? = some last :=
          List.getLast?_append_of_ne_nil (first :: midRev.reverse) (by simp)
        have heq_list : t2 ++ [']'] = (first :: midRev.reverse) ++ [last] := by
          change t2 ++ "]".toList = _; rw [ht2, hl, hrest]; rfl
        rw [heq_list, hgl2] at hgl1
        exact Option.some.inj hgl1
      refine Or.inr ⟨midRev.reverse, by simp [hfirst, hrest, hlast], ?_⟩
      rw [hin, hl, List.drop_succ_cons, List.drop_zero, hrest]; simp [List.take_left]

theorem hostOnly_ascii (s : String) (h : UPProtocol.Basics.UUri.hostOnly s = true) :
    ∀ c ∈ s.toList, c.toNat < 128 := by
  rw [hostOnly_eq_spec] at h
  by_cases hbr : (s.startsWith "[" && s.endsWith "]") = true
  · simp only [hbr, ↓reduceIte, Bool.or_eq_true] at h
    simp only [Bool.and_eq_true] at hbr
    rcases bracket_split s hbr.1 hbr.2 with ⟨_, hf⟩ | ⟨mid, hmid_s, hmid_in⟩
    · exact False.elim hf
    · have hinside_ascii : ∀ c ∈ mid, c.toNat < 128 := by
        rw [← hmid_in]
        rcases h with h6 | hf
        · exact ipv6_ascii _ h6
        · exact ipvFutureSpec_ascii _ hf
      intro c hc
      rw [hmid_s] at hc
      simp only [List.mem_cons, List.mem_append, List.mem_singleton, List.not_mem_nil, or_false] at hc
      rcases hc with rfl | hcm | rfl
      · decide
      · exact hinside_ascii c hcm
      · decide
  · simp only [hbr, Bool.false_eq_true, ↓reduceIte, Bool.or_eq_true, beq_iff_eq,
      Bool.and_eq_true, List.all_eq_true] at h
    rcases h with rfl | ⟨_, hall⟩
    · intro c hc
      have : c = '*' := by simpa [UPProtocol.Basics.UUri.anyAuthority] using hc
      subst this; decide
    · intro c hc; exact hostChar_ascii c (hall c hc)

/-- Convenience: `hostOnly` also never allows `'/'`. -/
theorem hostOnly_no_slash (s : String) (h : UPProtocol.Basics.UUri.hostOnly s = true) :
    !s.toList.contains '/' = true := by
  suffices hnot : '/' ∉ s.toList by
    cases hc : s.toList.contains '/'
    · rfl
    · exact absurd (List.contains_iff_mem.mp hc) hnot
  intro hmem
  rw [hostOnly_eq_spec] at h
  by_cases hbr : (s.startsWith "[" && s.endsWith "]") = true
  · simp only [hbr, ↓reduceIte, Bool.or_eq_true] at h
    simp only [Bool.and_eq_true] at hbr
    rcases bracket_split s hbr.1 hbr.2 with ⟨_, hf⟩ | ⟨mid, hmid_s, hmid_in⟩
    · exact False.elim hf
    · have hslash_in : '/' ∈ ((s.drop 1).dropEnd 1).toString.toList := by
        rw [hmid_in]
        rw [hmid_s] at hmem
        simp only [List.mem_cons, List.mem_append, List.mem_singleton, List.not_mem_nil, or_false] at hmem
        rcases hmem with h1 | h2 | h3
        · cases h1
        · exact h2
        · cases h3
      set ins := ((s.drop 1).dropEnd 1).toString
      rcases h with h6 | hf
      · unfold UPProtocol.Basics.UUri.ipv6 at h6
        rw [splitOn_double_colon] at h6
        obtain ⟨part, hpmem, hcpart⟩ := splitDoubleColon_mem_of_ne_colon ins.toList '/' hslash_in (by decide)
        have hgrp_no_slash : ∀ (p : List Char) (av4 : Bool) (n : Nat),
            UPProtocol.Basics.UUri.groups (String.ofList p) av4 = some n → '/' ∉ p := by
          intro p av4 n hg hsl
          unfold UPProtocol.Basics.UUri.groups at hg
          by_cases hemp : (String.ofList p).isEmpty = true
          · have hsz : (String.ofList p).utf8ByteSize = 0 := by simpa [String.isEmpty] using hemp
            have hlen := utf8Len_eq_utf8ByteSize (String.ofList p)
            rw [String.toList_ofList] at hlen
            cases p with
            | nil => cases hsl
            | cons c cs => have := char_utf8Size_pos c; simp only [utf8Len_cons] at hlen; omega
          · simp only [hemp, Bool.false_eq_true, ↓reduceIte, splitOn_colon, String.toList_ofList] at hg
            obtain ⟨seg, hsmem, hcseg⟩ := splitOn_mem_of_ne ':' p '/' hsl (by decide)
            set parts := p.splitOn ':'
            cases hparts : parts.getLast? with
            | none => rw [List.getLast?_eq_none_iff.mp hparts] at hsmem; cases hsmem
            | some last =>
              have hmap_last : (parts.map String.ofList).getLast? = some (String.ofList last) := by
                rw [List.getLast?_map, hparts]; rfl
              have hdrop : (parts.map String.ofList).dropLast = parts.dropLast.map String.ofList :=
                (List.map_dropLast).symm
              have hsplit : parts = parts.dropLast ++ [last] := by
                have hne : parts ≠ [] := fun hnil => by rw [hnil] at hparts; cases hparts
                have hl : parts.getLast hne = last := by
                  rw [List.getLast?_eq_getLast_of_ne_nil hne] at hparts; exact Option.some.inj hparts
                rw [← hl]; exact (List.dropLast_append_getLast hne).symm
              simp only [hmap_last, Option.bind_some, hdrop, List.all_map, Function.comp_def] at hg
              cases hdl : parts.dropLast.all (fun x => UPProtocol.Basics.UUri.h16 (String.ofList x))
              · rw [hdl] at hg; cases hg
              · rw [hsplit] at hsmem
                rcases List.mem_append.mp hsmem with h1 | h2
                · have hh := List.all_eq_true.mp hdl seg h1
                  unfold UPProtocol.Basics.UUri.h16 at hh
                  simp only [Bool.and_eq_true, List.all_eq_true, String.toList_ofList] at hh
                  have := hh.2 '/' hcseg; revert this; decide
                · have heq := List.mem_singleton.mp h2; subst heq
                  simp only [hdl, guard, ↓reduceIte, pure, Option.pure_def, Bind.bind, Option.bind_some] at hg
                  by_cases hh : UPProtocol.Basics.UUri.h16 (String.ofList seg) = true
                  · unfold UPProtocol.Basics.UUri.h16 at hh
                    simp only [Bool.and_eq_true, List.all_eq_true, String.toList_ofList] at hh
                    have := hh.2 '/' hcseg; revert this; decide
                  · simp only [hh, ↓reduceIte] at hg
                    cases hv4 : (av4 && UPProtocol.Basics.UUri.ipv4Tail (String.ofList seg))
                    · rw [hv4] at hg; cases hg
                    · simp only [Bool.and_eq_true] at hv4
                      have hv4' := hv4.2
                      unfold UPProtocol.Basics.UUri.ipv4Tail at hv4'
                      rw [splitOn_dot, String.toList_ofList] at hv4'
                      have hall := List.all_eq_true.mp ((Bool.and_eq_true _ _).mp hv4').2
                      obtain ⟨oct, homem, hcoct⟩ := splitOn_mem_of_ne '.' seg '/' hcseg (by decide)
                      have hoct := hall (String.ofList oct) (List.mem_map_of_mem homem)
                      have hd := List.all_eq_true.mp ((Bool.and_eq_true _ _).mp hoct).1 '/' (by simpa using hcoct)
                      revert hd; decide
        match hs : splitDoubleColon ins.toList with
        | [] => rw [hs] at hpmem; cases hpmem
        | [a] =>
          rw [hs] at h6 hpmem
          have heq := List.mem_singleton.mp hpmem; subst heq
          simp only [List.map_cons, List.map_nil, beq_iff_eq] at h6
          exact hgrp_no_slash part true 8 h6 hcpart
        | [a, b] =>
          rw [hs] at h6 hpmem
          simp only [List.map_cons, List.map_nil, Option.any_eq_true] at h6
          obtain ⟨l, hl, r, hr, _⟩ := h6
          simp only [List.mem_cons, List.not_mem_nil, or_false] at hpmem
          rcases hpmem with rfl | rfl
          · exact hgrp_no_slash part false l hl hcpart
          · exact hgrp_no_slash part true r hr hcpart
        | _ :: _ :: _ :: _ => rw [hs] at h6; simp at h6
      · unfold ipvFutureSpec at hf
        simp only [Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at hf
        obtain ⟨⟨⟨⟨hv, _⟩, hdot⟩, _⟩, htail⟩ := hf
        set ver : String := ((ins.drop 1).toString.takeWhile Char.isHexDigit).copy
        have hver_list : ver.toList = (ins.toList.drop 1).takeWhile Char.isHexDigit := by
          have hdrop1 : (ins.drop 1).toString.toList = ins.toList.drop 1 := String.toList_copy_drop
          rw [show ver = ((ins.drop 1).toString.takeWhile Char.isHexDigit).copy from rfl,
            string_takeWhile_toList, hdrop1]
        have hdrop_ver : (ins.drop (ver.length + 1)).toString.toList = ins.toList.drop (ver.length + 1) :=
          String.toList_copy_drop
        have hdrop_tail : ((ins.drop (ver.length + 1)).toString.drop 1).toString.toList =
            ins.toList.drop (ver.length + 2) := by
          have h1 : ((ins.drop (ver.length + 1)).toString.drop 1).copy.toList =
              (ins.drop (ver.length + 1)).toString.toList.drop 1 := String.toList_copy_drop
          change ((ins.drop (ver.length + 1)).toString.drop 1).copy.toList = _
          rw [h1, hdrop_ver, List.drop_drop, Nat.add_assoc]
        have hdot_pref : ['.'] <+: ins.toList.drop (ver.length + 1) := by
          have hdot' : (ins.drop (ver.length + 1)).toString.startsWith "." = true := hdot
          have := String.startsWith_string_iff.mp hdot'
          simpa [hdrop_ver] using this
        have hv_pref : ['v'] <+: ins.toList ∨ ['V'] <+: ins.toList := by
          rcases hv with h1' | h2'
          · exact Or.inl (String.startsWith_string_iff.mp h1')
          · exact Or.inr (String.startsWith_string_iff.mp h2')
        have hs_split : ins.toList =
            ins.toList.take 1 ++ (ins.toList.drop 1).take ver.length ++
            ((ins.toList.drop (ver.length + 1)).take 1 ++ ins.toList.drop (ver.length + 2)) := by
          have ha : (ins.toList.drop 1).take ver.length ++ (ins.toList.drop 1).drop ver.length = ins.toList.drop 1 :=
            List.take_append_drop _ _
          have hb : (ins.toList.drop (ver.length + 1)).take 1 ++
              (ins.toList.drop (ver.length + 1)).drop 1 = ins.toList.drop (ver.length + 1) :=
            List.take_append_drop _ _
          rw [List.drop_drop] at hb
          have hcomm : 1 + ver.length = ver.length + 1 := Nat.add_comm _ _
          have hcomm2 : ver.length + 1 + 1 = ver.length + 2 := by omega
          rw [hcomm2] at hb
          rw [hb, List.append_assoc, ← hcomm, ← List.drop_drop, ha, List.take_append_drop]
        rw [hs_split] at hslash_in
        simp only [List.mem_append] at hslash_in
        rcases hslash_in with (h0 | h2) | (h3 | h4)
        · rcases hv_pref with ⟨t, ht⟩ | ⟨t, ht⟩
          · rw [← ht] at h0; simp at h0
          · rw [← ht] at h0; simp at h0
        · have hlen_ver : ver.length = ((ins.toList.drop 1).takeWhile Char.isHexDigit).length := by
            rw [← hver_list]; rfl
          have htake : (ins.toList.drop 1).take ver.length = (ins.toList.drop 1).takeWhile Char.isHexDigit := by
            rw [hlen_ver]
            obtain ⟨rest, hrest⟩ := List.takeWhile_prefix (p := Char.isHexDigit) (l := ins.toList.drop 1)
            conv_lhs => arg 2; rw [← hrest]
            exact List.take_left
          rw [htake] at h2
          have := mem_takeWhile_true Char.isHexDigit _ '/' h2; revert this; decide
        · obtain ⟨t, ht⟩ := hdot_pref; rw [← ht] at h3; simp at h3
        · have htail' : ((ins.drop (ver.length + 1)).toString.drop 1).toString.toList.all ipvFutureTailCharSpec = true :=
            htail
          rw [hdrop_tail] at htail'
          have := List.all_eq_true.mp htail' '/' h4; revert this; decide
  · simp only [hbr, Bool.false_eq_true, ↓reduceIte, Bool.or_eq_true, beq_iff_eq,
      Bool.and_eq_true, List.all_eq_true] at h
    rcases h with rfl | ⟨_, hall⟩
    · simp [UPProtocol.Basics.UUri.anyAuthority] at hmem
    · have := hall '/' hmem; revert this; decide

end UpCoreUri
