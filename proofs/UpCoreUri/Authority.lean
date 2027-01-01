-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Host

/-!
# `AuthorityName` refinement proofs (`UpCoreUri.Proofs.Authority`)

Proves total correctness, representation-invariant (`AuthorityWf`) closure,
and exact capacity rejection for the public `AuthorityName` functions (`clone` is in `UUriModel`).
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## `copy_authority_range` -/

private theorem copy_authority_range_loop_unfold
    (bs : Slice U8) (start span_len : Usize) (buf : Array U8 128#usize) (idx : Usize) (copied : Bool) :
    UpCoreStatusHex.uri.authority.copy_authority_range_loop bs start span_len buf idx copied =
      (do let r ← UpCoreStatusHex.uri.authority.copy_authority_range_loop.body bs start span_len buf idx copied
          match r with
          | ControlFlow.cont (buf', idx', copied') =>
            UpCoreStatusHex.uri.authority.copy_authority_range_loop bs start span_len buf' idx' copied'
          | ControlFlow.done o => ok o) := by
  rw [UpCoreStatusHex.uri.authority.copy_authority_range_loop, loop.eq_1]
  congr 1; funext r; rcases r with ⟨buf', idx', copied'⟩ | o <;> rfl

private theorem copy_authority_range_loop_spec
    (bs : Slice U8) (start span_len : Usize)
    (hlen128 : span_len.val ≤ 128) (hsl : start.val + span_len.val ≤ bs.length) :
    ∀ (t : Nat) (buf : Array U8 128#usize) (idx : Usize),
      span_len.val - idx.val = t → (hil : idx.val ≤ span_len.val) →
      (∀ k (hk : k < idx.val), buf.val[k]'(by have := buf.property; scalar_tac) =
        bs.val[start.val + k]'(by simp only [Slice.length] at hsl; omega)) →
      UpCoreStatusHex.uri.authority.copy_authority_range_loop bs start span_len buf idx true ⦃ res =>
        res.2 = true ∧
        ∀ k (hk : k < span_len.val), res.1.val[k]'(by have := res.1.property; scalar_tac) =
          bs.val[start.val + k]'(by simp only [Slice.length] at hsl; omega) ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro buf idx ht hil hinv
  have hmax : bs.length ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [copy_authority_range_loop_unfold]
  unfold UpCoreStatusHex.uri.authority.copy_authority_range_loop.body
  by_cases hilt : idx.val < span_len.val
  · have hilt' : idx < span_len := by scalar_tac
    have hsi : (core.num.Usize.wrapping_add start idx).val = start.val + idx.val :=
      wrapping_add_usize_val start idx (by omega)
    have hbl : start.val + idx.val < bs.length := by omega
    simp only [hilt', ↓reduceIte, lift, bind_ok]
    step with byte_or_spec bs (core.num.Usize.wrapping_add start idx) 0#u8 as ⟨cur, hcur⟩
    have hbl_cast : (core.num.Usize.wrapping_add start idx).val < bs.length := by omega
    simp only [hbl_cast, ↓reduceDIte] at hcur
    step with write_byte_spec buf idx cur (by scalar_tac) as ⟨wb, hwrote, hbuf1⟩
    rcases wb with ⟨wrote, buf1⟩
    dsimp only at hwrote hbuf1
    subst hwrote
    change (do
      let r : ControlFlow (Array U8 128#usize × Usize × Bool) (Array U8 128#usize × Bool) ← (do
        let copied1 ← if true = true then ok true else ok false
        ok (ControlFlow.cont (buf1, core.num.Usize.wrapping_add idx 1#usize, copied1)))
      match r with
      | ControlFlow.cont (buf', idx', copied') =>
        UpCoreStatusHex.uri.authority.copy_authority_range_loop bs start span_len buf' idx' copied'
      | ControlFlow.done o => ok o) ⦃ _ ⦄
    simp only [↓reduceIte, bind_ok]
    set idx1 := core.num.Usize.wrapping_add idx 1#usize
    have hi1 : idx1.val = idx.val + 1 := by simpa [idx1, hu1] using wrapping_add_usize_val idx 1#usize (by omega)
    have hinv1 : ∀ k (hk : k < idx1.val), buf1.val[k]'(by have := buf1.property; scalar_tac) =
        bs.val[start.val + k]'(by simp only [Slice.length] at hsl; omega) := by
      intro k hk
      simp only [hbuf1, List.getElem_set]
      by_cases hkeq : idx.val = k
      · subst hkeq
        simp only [↓reduceIte, hcur]
        congr 1
      · simp only [hkeq, ↓reduceIte]; exact hinv k (by omega)
    exact ih (span_len.val - idx1.val) (by omega) buf1 idx1 rfl (by omega) hinv1
  · have hilt' : ¬ idx < span_len := by scalar_tac
    have hieq : idx.val = span_len.val := by omega
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok]
    exact ⟨trivial, fun k hk => hinv k (by omega)⟩

@[step]
theorem copy_authority_range_spec (bs : Slice U8) (start stop : Usize) :
    UpCoreStatusHex.uri.authority.copy_authority_range bs start stop ⦃ r =>
      if start.val > stop.val ∨ stop.val > bs.length then
        r = .Err .InvalidSyntax
      else if stop.val - start.val > 128 then
        r = .Err .AuthorityTooLong
      else
        ∃ a, r = .Ok a ∧ a.byte_len.val = stop.val - start.val ∧
          absAuthorityBytes a = absRange bs start.val stop.val ⦄ := by
  unfold UpCoreStatusHex.uri.authority.copy_authority_range
  by_cases h1 : start.val > stop.val
  · have h1' : start > stop := by scalar_tac
    simp only [h1', ↓reduceIte, WP.spec_ok, h1, true_or]
  · have h1' : ¬ start > stop := by scalar_tac
    simp only [h1', ↓reduceIte]
    by_cases h2 : stop.val > bs.length
    · have h2' : stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte, WP.spec_ok, h2, or_true]
    · have h2' : ¬ stop > Slice.len bs := by scalar_tac
      simp only [h2', ↓reduceIte, lift, bind_ok]
      have hss : start.val ≤ stop.val := by omega
      have hsl : stop.val ≤ bs.length := by omega
      set span_len := core.num.Usize.wrapping_sub stop start
      have hlen : span_len.val = stop.val - start.val := wrapping_sub_usize_val stop start hss
      have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
      by_cases h3 : stop.val - start.val > 128
      · have h3' : span_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
          change span_len.val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
        simp only [h3', ↓reduceIte, WP.spec_ok, h1, h2, or_self, h3]
      · have h3' : ¬ span_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
          change ¬ span_len.val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
        simp only [h3', ↓reduceIte]
        have hloop := copy_authority_range_loop_spec bs start span_len (by omega) (by omega)
          span_len.val (Array.repeat 128#usize 0#u8) 0#usize (by scalar_tac) (by scalar_tac)
          (by intro k hk; scalar_tac)
        step with hloop as ⟨buf1, copied, hcop, hbytes⟩
        subst hcop
        have hle32 : span_len.val ≤ 4294967295 := by omega
        have hcast32 : (UScalar.cast .U32 span_len).val = span_len.val :=
          UpCoreStatusHex.cast_usize_u32 span_len hle32
        let blen : U8 := UpCoreStatusHex.leOctet (UScalar.cast .U32 span_len).val 0
        have hcast : blen.val = span_len.val := by
          simp only [blen, UpCoreStatusHex.leOctet_val, hcast32]; omega
        simp only [↓reduceIte, UpCoreStatusHex.usize_to_u32_of_le span_len hle32, bind_ok,
          UpCoreStatusHex.u32_to_le_bytes_0, WP.spec_ok, h1, h2, or_self, h3]
        refine ⟨{ octets := buf1, byte_len := blen }, rfl, by
          change blen.val = stop.val - start.val; omega, ?_⟩
        apply List.ext_getElem
        · rw [absAuthorityBytes, hcast, absArrayBytes_length buf1 span_len.val (by scalar_tac),
            absRange_length bs start.val stop.val hss hsl]; omega
        · intro k hk1 hk2
          have hklt : k < span_len.val := by
            rw [absAuthorityBytes, hcast, absArrayBytes_length buf1 span_len.val (by scalar_tac)] at hk1
            exact hk1
          have ha1 := absArrayBytes_getElem buf1 span_len.val k hklt (by scalar_tac)
          have ha2 := absRange_getElem bs start.val stop.val k (by omega) hsl
          have ha3 := hbytes k hklt
          change (absArrayBytes buf1 blen.val)[k]'(by
            rw [hcast, absArrayBytes_length buf1 span_len.val (by scalar_tac)]; exact hklt) = _
          simp only [hcast]
          rw [ha1, ha3, ha2]

/-! ## `AuthorityName` constructors & accessors -/

@[step]
theorem AuthorityName.empty_spec :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.empty ⦃ a =>
      AuthorityWf a ∧ a.byte_len = 0#u8 ∧ absAuthorityBytes a = [] ∧ absAuthority a = "" ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.empty
  simp only [WP.spec_ok]
  have hb : absAuthorityBytes { octets := Array.repeat 128#usize 0#u8, byte_len := 0#u8 } = [] := by
    simp [absAuthorityBytes, absArrayBytes]
  have hv : (toByteArray []).IsValidUTF8 := isValidUTF8_of_ascii [] (by intro b h; cases h)
  have hle : (0#u8).val ≤ 128 := by decide
  refine ⟨⟨hle, by simpa [hb] using hv⟩, trivial, hb, ?_⟩
  unfold absAuthority
  simp only [hle, ↓reduceIte, hb, fromUTF8?_ascii [] (by intro b h; cases h)]
  rfl

@[step]
theorem AuthorityName.wildcard_spec :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.wildcard ⦃ a =>
      AuthorityWf a ∧ a.byte_len = 1#u8 ∧ absAuthorityBytes a = [42] ∧
      absAuthority a = UPProtocol.Basics.UUri.anyAuthority ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.wildcard
  step with Array.update_spec (Array.repeat 128#usize 0#u8) 0#usize UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE
    (by scalar_tac) as ⟨buf1, hbuf1⟩
  have h1val : (1#u8).val = 1 := rfl
  have hb : absAuthorityBytes { octets := buf1, byte_len := 1#u8 } = [42] := by
    apply List.ext_getElem
    · change (absArrayBytes buf1 (1#u8).val).length = 1
      rw [h1val, absArrayBytes_length buf1 1 (by scalar_tac)]
    · intro k hk1 hk2
      have hk0 : k = 0 := by
        change k < (absArrayBytes buf1 (1#u8).val).length at hk1
        rw [h1val, absArrayBytes_length buf1 1 (by scalar_tac)] at hk1; omega
      subst hk0
      have h1 := absArrayBytes_getElem buf1 1 0 (by omega) (by scalar_tac)
      change (absArrayBytes buf1 (1#u8).val)[0]'(by rw [h1val, absArrayBytes_length buf1 1 (by scalar_tac)]; omega) = 42
      simp only [h1val]
      rw [h1]
      have hget0 : buf1.val[0]'(by have := buf1.property; scalar_tac) = UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE := by
        simp [hbuf1]
      rw [hget0]
      apply UInt8.eq_of_toBitVec_eq; apply BitVec.eq_of_toNat_eq
      change (toUInt8 UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).toNat = 42
      rw [toUInt8_toNat, wildcard_authority_byte_val]
  have hasc : isAsciiBytes [42] := by intro b hm; simp at hm; subst hm; decide
  have hle : (1#u8).val ≤ 128 := by decide
  refine ⟨⟨hle, by simpa [hb] using isValidUTF8_of_ascii [42] hasc⟩, hb, ?_⟩
  unfold absAuthority
  simp only [hle, ↓reduceIte, hb, fromUTF8?_ascii [42] hasc]
  rfl

@[step]
theorem AuthorityName.from_utf8_bytes_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.from_utf8_bytes bs ⦃ r =>
      match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length ≤ 128 then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes bs ∧ absAuthority a = s
        else r = .Err .AuthorityTooLong ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.from_utf8_bytes
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  step with is_valid_utf8_spec bs as ⟨bv, hbv⟩
  cases hutf : String.fromUTF8? (toByteArray (absBytes bs)) with
  | none =>
    rw [hutf] at hbv; simp [hbv]
  | some s =>
    rw [hutf] at hbv; simp only [Option.isSome_some] at hbv
    simp only [hbv, ↓reduceIte]
    by_cases hgt : bs.length > 128
    · have hgt' : Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      simp [hgt', show ¬ bs.length ≤ 128 by omega]
    · have hgt' : ¬ Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change ¬ (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      simp only [hgt', ↓reduceIte]
      step with copy_authority_range_spec bs 0#usize (Slice.len bs) as ⟨rc, hrc⟩
      have hfull : absRange bs 0 (Slice.len bs).val = absBytes bs := by
        rw [slice_len_val]; exact absRange_full bs
      rw [hfull, slice_len_val] at hrc
      simp only [show ¬ 0 > bs.length by omega, show ¬ bs.length > bs.length by omega,
        or_self, ↓reduceIte, Nat.sub_zero, hgt] at hrc
      obtain ⟨a, hra, halen, hab⟩ := hrc
      simp only [show bs.length ≤ 128 by omega, ↓reduceIte]
      have hvalid : (toByteArray (absAuthorityBytes a)).IsValidUTF8 := by
        rw [hab]
        simp only [String.fromUTF8?] at hutf
        split at hutf
        · assumption
        · cases hutf
      have hle : a.byte_len.val ≤ 128 := by omega
      refine ⟨a, hra, ⟨hle, hvalid⟩, hab, ?_⟩
      unfold absAuthority
      simp [hle, hab, hutf]

@[step]
theorem AuthorityName.from_valid_bytes_spec (bs : Slice U8) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.from_valid_bytes bs ⦃ r =>
      match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length > 128 then
          r = .Err .AuthorityTooLong
        else if s.isEmpty ∨ UPProtocol.Basics.UUri.hostOnly s = true then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes bs ∧ absAuthority a = s
        else r = .Err .InvalidAuthority ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.from_valid_bytes
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  step with is_valid_utf8_spec bs as ⟨bv, hbv⟩
  cases hutf : String.fromUTF8? (toByteArray (absBytes bs)) with
  | none =>
    rw [hutf] at hbv; simp [hbv]
  | some s =>
    rw [hutf] at hbv; simp only [Option.isSome_some] at hbv
    simp only [hbv, ↓reduceIte]
    by_cases hgt : bs.length > 128
    · have hgt' : Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      simp [hgt', hgt]
    · have hgt' : ¬ Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change ¬ (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      simp only [hgt', hgt, ↓reduceIte]
      have hemp_spec : core.slice.Slice.is_empty bs = ok (decide (bs.length = 0)) := by
        unfold core.slice.Slice.is_empty; congr 1
      rw [hemp_spec]; simp only [bind_ok]
      have hfull : absRange bs 0 (Slice.len bs).val = absBytes bs := by
        rw [slice_len_val]; exact absRange_full bs
      have hbytes := toUTF8_toList_eq_bytes s (absBytes bs) hutf
      have hsz : s.utf8ByteSize = bs.length := by
        have : s.utf8ByteSize = s.toUTF8.toList.length := by rw [byteArray_toList_eq_data]; rfl
        rw [this, hbytes, absBytes_length]
      by_cases hlen0 : bs.length = 0
      · simp only [hlen0, decide_true, ↓reduceIte]
        step with copy_authority_range_spec bs 0#usize (Slice.len bs) as ⟨rc, hrc⟩
        rw [hfull, slice_len_val] at hrc
        simp only [show ¬ 0 > bs.length by omega, show ¬ bs.length > bs.length by omega,
          or_self, ↓reduceIte, Nat.sub_zero, hgt] at hrc
        obtain ⟨a, hra, halen, hab⟩ := hrc
        have hemp_s : s.isEmpty = true := by simp [String.isEmpty, hsz, hlen0]
        simp only [hemp_s, true_or, ↓reduceIte]
        have hvalid : (toByteArray (absAuthorityBytes a)).IsValidUTF8 := by
          rw [hab]; simp only [String.fromUTF8?] at hutf; split at hutf
          · assumption
          · cases hutf
        have hle : a.byte_len.val ≤ 128 := by omega
        refine ⟨a, hra, ⟨hle, hvalid⟩, hab, ?_⟩
        unfold absAuthority; simp [hle, hab, hutf]
      · simp only [hlen0, decide_false, Bool.false_eq_true, ↓reduceIte]
        step with is_valid_host_spec bs as ⟨bh, hbh⟩
        rw [hutf] at hbh; dsimp only at hbh
        have hne_s : s.isEmpty = false := by
          simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
        by_cases hho : UPProtocol.Basics.UUri.hostOnly s = true
        · rw [hho] at hbh
          simp only [hbh, hho, or_true, ↓reduceIte]
          step with copy_authority_range_spec bs 0#usize (Slice.len bs) as ⟨rc, hrc⟩
          rw [hfull, slice_len_val] at hrc
          simp only [show ¬ 0 > bs.length by omega, show ¬ bs.length > bs.length by omega,
            or_self, ↓reduceIte, Nat.sub_zero, hgt] at hrc
          obtain ⟨a, hra, halen, hab⟩ := hrc
          have hle : a.byte_len.val ≤ 128 := by omega
          have hvalid : (toByteArray (absAuthorityBytes a)).IsValidUTF8 := by
            rw [hab]; simp only [String.fromUTF8?] at hutf; split at hutf
            · assumption
            · cases hutf
          refine ⟨a, hra, ⟨hle, hvalid⟩, hab, ?_⟩
          unfold absAuthority; simp [hle, hab, hutf]
        · have hhof : UPProtocol.Basics.UUri.hostOnly s = false := by
            cases h : UPProtocol.Basics.UUri.hostOnly s <;> simp_all
          rw [hhof] at hbh
          simp [hbh, hne_s, hhof]

@[step]
theorem AuthorityName.len_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.len a ⦃ r => r.val = a.byte_len.val ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.len
  simp only [WP.spec_ok]
  rw [UScalar.cast_val_eq]
  have h1 : a.byte_len.val < 2 ^ UScalarTy.Usize.numBits := by have := a.byte_len.hBounds; scalar_tac
  exact Nat.mod_eq_of_lt h1

@[step]
theorem AuthorityName.is_empty_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.is_empty a ⦃ r =>
      r = (a.byte_len.val == 0) ∧ (AuthorityWf a → r = (absAuthority a).isEmpty) ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.is_empty
  simp only [WP.spec_ok]
  have h1 : (a.byte_len = 0#u8) ↔ a.byte_len.val = 0 := by
    constructor
    · intro h; rw [h]; rfl
    · intro h; exact UScalar.eq_of_val_eq h
  refine ⟨by rw [Bool.eq_iff_iff]; simp [h1], ?_⟩
  intro ⟨hle, hvalid⟩
  have hfrom : ∃ s, String.fromUTF8? (toByteArray (absAuthorityBytes a)) = some s := by
    simp [String.fromUTF8?, hvalid]
  obtain ⟨s, hs⟩ := hfrom
  have habs : absAuthority a = s := by unfold absAuthority; simp [hle, hs]
  rw [habs]
  have hbytes := toUTF8_toList_eq_bytes s (absAuthorityBytes a) hs
  have hsz : s.utf8ByteSize = a.byte_len.val := by
    have : s.utf8ByteSize = s.toUTF8.toList.length := by rw [byteArray_toList_eq_data]; rfl
    rw [this, hbytes, absAuthorityBytes, absArrayBytes_length a.octets a.byte_len.val (by scalar_tac)]
  rw [Bool.eq_iff_iff]
  simp [h1, String.isEmpty, hsz]

@[step]
theorem AuthorityName.is_wildcard_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.is_wildcard a ⦃ r =>
      r = (absAuthority a == UPProtocol.Basics.UUri.anyAuthority) ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.is_wildcard
  by_cases h1 : a.byte_len = 1#u8
  · simp only [h1, ↓reduceIte]
    have hidx : a.octets.index_usize 0#usize = ok (a.octets.val[0]'(by have := a.octets.property; scalar_tac)) := by
      simp [Array.index_usize]
    rw [hidx, bind_ok, WP.spec_ok]
    have h1val : (1#u8).val = 1 := rfl
    have hb_list : absAuthorityBytes a = [toUInt8 (a.octets.val[0]'(by have := a.octets.property; scalar_tac))] := by
      apply List.ext_getElem
      · change (absArrayBytes a.octets a.byte_len.val).length = 1
        rw [h1, h1val, absArrayBytes_length a.octets 1 (by scalar_tac)]
      · intro k hk1 hk2
        have hk0 : k = 0 := by
          change k < (absArrayBytes a.octets a.byte_len.val).length at hk1
          rw [h1, h1val, absArrayBytes_length a.octets 1 (by scalar_tac)] at hk1; omega
        subst hk0
        have := absArrayBytes_getElem a.octets 1 0 (by omega) (by scalar_tac)
        change (absArrayBytes a.octets a.byte_len.val)[0]'(by rw [h1, h1val, absArrayBytes_length a.octets 1 (by scalar_tac)]; omega) = _
        simp only [h1, h1val]; exact this
    have hle : a.byte_len.val ≤ 128 := by rw [h1]; decide
    by_cases hstar : a.octets.val[0]'(by have := a.octets.property; scalar_tac) = UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE
    · have h42 : toUInt8 (a.octets.val[0]'(by have := a.octets.property; scalar_tac)) = 42 := by
        rw [hstar]; apply UInt8.eq_of_toBitVec_eq; apply BitVec.eq_of_toNat_eq
        change (toUInt8 UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).toNat = 42
        rw [toUInt8_toNat, wildcard_authority_byte_val]
      have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
      have habs : absAuthority a = "*" := by
        unfold absAuthority; rw [hb_list, h42, fromUTF8?_ascii [42] hasc]; simp [hle]; rfl
      simp [hstar, habs, UPProtocol.Basics.UUri.anyAuthority]
    · simp only [hstar, decide_false]
      symm
      apply beq_false_of_ne
      intro heq
      have hne42 : toUInt8 (a.octets.val[0]'(by have := a.octets.property; scalar_tac)) ≠ 42 := fun h =>
        hstar (toUInt8_inj (by
          rw [h]; apply UInt8.eq_of_toBitVec_eq; apply BitVec.eq_of_toNat_eq
          change 42 = (toUInt8 UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).toNat
          rw [toUInt8_toNat, wildcard_authority_byte_val]))
      unfold absAuthority at heq
      simp only [hle, ↓reduceIte] at heq
      cases hutf : String.fromUTF8? (toByteArray (absAuthorityBytes a)) with
      | none => rw [hutf] at heq; exact absurd heq (by decide)
      | some s =>
        rw [hutf] at heq; subst heq
        have hbytes := toUTF8_toList_eq_bytes UPProtocol.Basics.UUri.anyAuthority (absAuthorityBytes a) hutf
        rw [hb_list] at hbytes
        have h42_eq : UPProtocol.Basics.UUri.anyAuthority.toUTF8.toList = [42] := by
          have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
          exact toUTF8_toList_eq_bytes "*" [42] (by simpa [asciiString, asciiChars] using fromUTF8?_ascii [42] hasc)
        rw [h42_eq] at hbytes
        exact hne42 (List.cons.inj hbytes).1.symm
  · simp only [h1, ↓reduceIte, WP.spec_ok]
    symm; apply beq_false_of_ne
    intro heq
    unfold absAuthority at heq
    by_cases hle : a.byte_len.val ≤ 128
    · simp only [hle, ↓reduceIte] at heq
      cases hutf : String.fromUTF8? (toByteArray (absAuthorityBytes a)) with
      | none => rw [hutf] at heq; exact absurd heq (by decide)
      | some s =>
        rw [hutf] at heq; subst heq
        have hbytes := toUTF8_toList_eq_bytes UPProtocol.Basics.UUri.anyAuthority (absAuthorityBytes a) hutf
        have hlen := congrArg List.length hbytes
        rw [absAuthorityBytes, absArrayBytes_length a.octets a.byte_len.val (by scalar_tac)] at hlen
        have h42_eq : UPProtocol.Basics.UUri.anyAuthority.toUTF8.toList = [42] := by
          have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
          exact toUTF8_toList_eq_bytes "*" [42] (by simpa [asciiString, asciiChars] using fromUTF8?_ascii [42] hasc)
        rw [h42_eq] at hlen; simp at hlen
        exact h1 (UScalar.eq_of_val_eq (by rw [hlen]; rfl))
    · simp only [hle, ↓reduceIte] at heq
      exact absurd heq (by decide)

/-- `AuthorityName::as_bytes` lends exactly the active bytes. The empty fallback needs
`byte_len > 128`, which `AuthorityWf` (kept by every constructor) excludes. -/
@[step]
theorem AuthorityName.as_bytes_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.as_bytes a ⦃ s =>
      absBytes s = if a.byte_len.val ≤ 128 then absAuthorityBytes a else [] ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.as_bytes
  simp only [lift, bind_ok]
  have hcast : (UScalar.cast .Usize a.byte_len).val = a.byte_len.val := by
    rw [UScalar.cast_val_eq]
    have h1 : a.byte_len.val < 2 ^ UScalarTy.Usize.numBits := by have := a.byte_len.hBounds; scalar_tac
    exact Nat.mod_eq_of_lt h1
  have hlen_s : a.octets.to_slice.length = 128 := by
    simp [Array.to_slice, Slice.from_val, Slice.length]
  unfold core.slice.Slice.get core.slice.index.SliceIndexRangeToUsizeSlice
    core.slice.index.SliceIndexRangeToUsizeSlice.get
  by_cases hle : a.byte_len.val ≤ 128
  · have hcond : (UScalar.cast .Usize a.byte_len).val ≤ a.octets.to_slice.length := by omega
    simp only [hcond, hle, ↓reduceIte, bind_ok, WP.spec_ok]
    simp [absBytes, absAuthorityBytes, absArrayBytes, Array.to_slice, Slice.from_val, List.slice,
      List.map_take, hcast]
  · have hcond : ¬ (UScalar.cast .Usize a.byte_len).val ≤ a.octets.to_slice.length := by omega
    simp only [hcond, hle, ↓reduceIte, bind_ok, WP.spec_ok]
    exact absBytes_empty_slice

theorem AuthorityWf.fromUTF8? {a : UpCoreStatusHex.uri.AuthorityName} (h : AuthorityWf a) :
    String.fromUTF8? (toByteArray (absAuthorityBytes a)) = some (absAuthority a) := by
  unfold absAuthority
  simp [h.1, String.fromUTF8?, h.2]

/-- `AuthorityName::as_str` is the authority's text. Both fallbacks need a value that breaks
`AuthorityWf`, which no constructor builds. -/
@[step]
theorem AuthorityName.as_str_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.as_str a ⦃ t =>
      (AuthorityWf a → absBytes t = absAuthorityBytes a ∧
        String.fromUTF8? (toByteArray (absBytes t)) = some (absAuthority a)) ∧
      (¬ AuthorityWf a → absBytes t = []) ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.as_str
  step with AuthorityName.as_bytes_spec a as ⟨s, hs⟩
  step with from_utf8_spec s as ⟨r, hr⟩
  by_cases hle : a.byte_len.val ≤ 128
  · simp only [hle, ↓reduceIte] at hs
    rw [hs] at hr
    by_cases hv : (toByteArray (absAuthorityBytes a)).IsValidUTF8
    · have hwf : AuthorityWf a := ⟨hle, hv⟩
      simp only [hv, ↓reduceIte] at hr
      subst hr
      exact (WP.spec_ok _).mpr ⟨fun _ => ⟨hs, by rw [hs]; exact hwf.fromUTF8?⟩, fun h => absurd hwf h⟩
    · simp only [hv, ↓reduceIte] at hr
      subst hr
      exact (WP.spec_ok _).mpr ⟨fun h => absurd h.2 hv, fun _ => absBytes_empty_str⟩
  · simp only [hle, ↓reduceIte] at hs
    rw [hs] at hr
    have hv : (toByteArray []).IsValidUTF8 := isValidUTF8_of_ascii [] (by intro b h; cases h)
    simp only [hv, ↓reduceIte] at hr
    subst hr
    exact (WP.spec_ok _).mpr ⟨fun h => absurd h.1 hle, fun _ => hs⟩

@[step]
theorem AuthorityName.is_valid_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.authority.AuthorityName.impl.is_valid a ⦃ r =>
      r = (decide ((absAuthority a).length ≤ 128) &&
           ((absAuthority a).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority a)) &&
           !(absAuthority a).toList.contains '/') ∧
      (r = true → AuthorityWf a) ⦄ := by
  unfold UpCoreStatusHex.uri.authority.AuthorityName.impl.is_valid
  simp only [lift, bind_ok]
  have hcast : (UScalar.cast .Usize a.byte_len).val = a.byte_len.val := by
    rw [UScalar.cast_val_eq]
    have h1 : a.byte_len.val < 2 ^ UScalarTy.Usize.numBits := by have := a.byte_len.hBounds; scalar_tac
    exact Nat.mod_eq_of_lt h1
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  by_cases hgt : a.byte_len.val > 128
  · have hgt' : UScalar.cast .Usize a.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (UScalar.cast .Usize a.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    have habs : absAuthority a = "/" := by
      unfold absAuthority; simp [show ¬ a.byte_len.val ≤ 128 by omega]
    simp [hgt', habs]
  · have hgt' : ¬ UScalar.cast .Usize a.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (UScalar.cast .Usize a.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    have hle : a.byte_len.val ≤ 128 := by omega
    simp only [hgt', ↓reduceIte]
    by_cases hz : a.byte_len.val = 0
    · have hz' : UScalar.cast .Usize a.byte_len = 0#usize := UScalar.eq_of_val_eq (by rw [hcast, usize_zero_val]; exact hz)
      have hb : absAuthorityBytes a = [] := by simp [absAuthorityBytes, absArrayBytes, hz]
      have habs : absAuthority a = "" := by
        unfold absAuthority; rw [hb, fromUTF8?_ascii [] (by intro b h; cases h)]
        simp only [hle, ↓reduceIte]; rfl
      have hwf : AuthorityWf a := ⟨hle, by rw [hb]; exact isValidUTF8_of_ascii [] (by intro b h; cases h)⟩
      simp [hz', habs, hwf]
    · have hz' : UScalar.cast .Usize a.byte_len ≠ 0#usize := fun h => hz (by
        have := congrArg UScalar.val h; rw [hcast, usize_zero_val] at this; exact this)
      simp only [hz', ↓reduceIte]
      step with is_valid_host_range_spec (Array.to_slice a.octets) 0#usize (UScalar.cast .Usize a.byte_len) as ⟨bh, hbh⟩
      have hrange : absRange (Array.to_slice a.octets) 0 a.byte_len.val = absAuthorityBytes a := by
        simp [absRange, absBytes, Array.to_slice, Slice.from_val, absAuthorityBytes, absArrayBytes]
      have hdec : decide (0 ≤ (UScalar.cast .Usize a.byte_len).val ∧
          (UScalar.cast .Usize a.byte_len).val ≤ (Array.to_slice a.octets).length) = true := by
        have hlen_s : (Array.to_slice a.octets).length = 128 := by
          simp [Array.to_slice, Slice.from_val, Slice.length]
        simp [hcast, hle]
      rw [hdec, Bool.true_and, hcast, hrange] at hbh
      have hlifted := utf8_match_eq_ascii_chars (absAuthorityBytes a) UPProtocol.Basics.UUri.hostOnly
        hostOnly_ascii hostOnlyChars hostOnly_eq_hostOnlyChars hostOnlyChars_ascii
      rw [← hlifted] at hbh
      cases hutf : String.fromUTF8? (toByteArray (absAuthorityBytes a)) with
      | none =>
        rw [hutf] at hbh
        have habs : absAuthority a = "/" := by unfold absAuthority; simp [hle, hutf]
        simp [hbh, habs]
      | some s =>
        rw [hutf] at hbh; dsimp only at hbh
        have habs : absAuthority a = s := by unfold absAuthority; simp [hle, hutf]
        have hbytes := toUTF8_toList_eq_bytes s (absAuthorityBytes a) hutf
        have hsz : s.utf8ByteSize = a.byte_len.val := by
          have : s.utf8ByteSize = s.toUTF8.toList.length := by rw [byteArray_toList_eq_data]; rfl
          rw [this, hbytes, absAuthorityBytes, absArrayBytes_length a.octets a.byte_len.val (by scalar_tac)]
        have hne_s : s.isEmpty = false := by
          simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
        have hlen_le : s.length ≤ 128 := by
          have h1 : s.length ≤ utf8Len s.toList := by
            have hgo : ∀ l : List Char, l.length ≤ utf8Len l := by
              intro l; induction l with
              | nil => simp
              | cons c cs ih => have := char_utf8Size_pos c; simp only [List.length_cons, utf8Len_cons]; omega
            exact hgo s.toList
          rw [utf8Len_eq_utf8ByteSize, hsz] at h1; omega
        have hvalid_utf : (toByteArray (absAuthorityBytes a)).IsValidUTF8 := by
          simp only [String.fromUTF8?] at hutf
          split at hutf
          · assumption
          · cases hutf
        rw [habs, hbh]
        refine ⟨?_, fun _ => ⟨hle, hvalid_utf⟩⟩
        simp only [hlen_le, decide_true, Bool.true_and, hne_s, Bool.false_or]
        cases hho : UPProtocol.Basics.UUri.hostOnly s
        · simp
        · have hns : s.toList.contains '/' = false := by
            have := hostOnly_no_slash s hho
            cases hc : s.toList.contains '/'
            · rfl
            · rw [hc] at this; simp at this
          rw [hns]; rfl

theorem array_byte_or_getD_spec {N : Usize} (buf : Array U8 N) (idx : Usize) (d : U8) :
    UpCoreStatusHex.uri.array_byte_or buf idx d ⦃ r => r = (buf.val[idx.val]?).getD d ⦄ := by
  unfold UpCoreStatusHex.uri.array_byte_or
  simp only [lift, Array.to_slice, core.slice.Slice.get,
    core.slice.index.Usize.get, Slice.getElem?_Usize_eq]
  cases h : buf.val[idx.val]? <;> simp [h]

private theorem AuthorityName.eq_loop_unfold
    (a b : Array U8 128#usize) (bound idx : Usize) :
    UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop a b bound idx =
      (do let r ← UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop.body a b bound idx
          match r with
          | ControlFlow.cont idx' =>
            UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop a b bound idx'
          | ControlFlow.done r => ok r) := by
  rw [UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop, loop.eq_1]
  congr 1; funext r; rcases r with idx' | r <;> rfl

/-- The comparison loop reads both arrays with a zero fallback past the capacity. -/
private theorem AuthorityName.eq_loop_spec (a b : Array U8 128#usize) (bound : Usize) :
    ∀ (t : Nat) (idx : Usize), bound.val - idx.val = t →
      UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop a b bound idx ⦃ r =>
        r = true ↔ ∀ k, idx.val ≤ k → k < bound.val →
          (a.val[k]?).getD 0#u8 = (b.val[k]?).getD 0#u8 ⦄ := by
  intro t
  induction t using Nat.strong_induction_on with
  | _ t ih =>
  intro idx ht
  have hmax : bound.val ≤ Usize.max := by scalar_tac
  have hu1 : (1#usize).val = 1 := by scalar_tac
  rw [AuthorityName.eq_loop_unfold]
  unfold UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq_loop.body
  by_cases hilt : idx.val < bound.val
  · have hilt' : idx < bound := by scalar_tac
    simp only [hilt', ↓reduceIte]
    step with array_byte_or_getD_spec a idx 0#u8 as ⟨lhs, hlhs⟩
    step with array_byte_or_getD_spec b idx 0#u8 as ⟨rhs, hrhs⟩
    subst hlhs hrhs
    by_cases heq : (a.val[idx.val]?).getD 0#u8 = (b.val[idx.val]?).getD 0#u8
    · simp only [heq, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
      set idx1 := core.num.Usize.wrapping_add idx 1#usize
      have hi1 : idx1.val = idx.val + 1 := by
        simpa [idx1, hu1] using wrapping_add_usize_val idx 1#usize (by omega)
      have hrec := ih (bound.val - idx1.val) (by omega) idx1 rfl
      exact WP.spec_mono hrec fun r hr => by
        rw [hr, hi1]
        constructor
        · intro hall k hlo hhi
          by_cases hki : k = idx.val
          · subst hki; exact heq
          · exact hall k (by omega) hhi
        · intro hall k hlo hhi; exact hall k (by omega) hhi
    · have hne : ((a.val[idx.val]?).getD 0#u8 != (b.val[idx.val]?).getD 0#u8) = true := by
        simp [heq]
      simp only [hne, ↓reduceIte, bind_ok, WP.spec_ok]
      constructor
      · intro h; cases h
      · intro hall; exact absurd (hall idx.val le_rfl hilt) heq
  · have hilt' : ¬ idx < bound := by scalar_tac
    simp only [hilt', ↓reduceIte, bind_ok, WP.spec_ok]
    constructor
    · intro _ k hlo hhi; omega
    · intro _; trivial

/-- Zero-fallback reads agree below `len` exactly when the active byte prefixes agree. -/
theorem getD_agree_iff_absArrayBytes (a b : Array U8 128#usize) (len : Nat) :
    (∀ k, 0 ≤ k → k < len → (a.val[k]?).getD 0#u8 = (b.val[k]?).getD 0#u8) ↔
      absArrayBytes a len = absArrayBytes b len := by
  have hla : a.val.length = 128 := by have := a.property; simpa using this
  have hlb : b.val.length = 128 := by have := b.property; simpa using this
  have hinj : Function.Injective (List.map toUInt8) :=
    List.map_injective_iff.mpr (fun _ _ h => toUInt8_inj h)
  unfold absArrayBytes
  rw [hinj.eq_iff]
  constructor
  · intro h
    apply List.ext_getElem?
    intro k
    simp only [List.getElem?_take]
    split
    · rename_i hk
      have hk' := h k (Nat.zero_le _) hk
      by_cases hk2 : k < 128
      · rw [List.getElem?_eq_getElem (by omega), List.getElem?_eq_getElem (by omega)] at hk' ⊢
        simpa using hk'
      · rw [List.getElem?_eq_none (by omega), List.getElem?_eq_none (by omega)]
    · rfl
  · intro h k _ hk
    have hk' := congrArg (·[k]?) h
    simp only [List.getElem?_take, hk, ↓reduceIte] at hk'
    rw [hk']

/-- Under the representation invariant, byte equality is string equality of the authorities. -/
theorem authority_bytes_beq_of_wf (a b : UpCoreStatusHex.uri.AuthorityName)
    (ha : AuthorityWf a) (hb : AuthorityWf b) :
    (a.byte_len == b.byte_len && absAuthorityBytes a == absAuthorityBytes b) =
      (absAuthority a == absAuthority b) := by
  obtain ⟨hwa1, hwa2⟩ := ha
  obtain ⟨hwb1, hwb2⟩ := hb
  obtain ⟨sa, hsa⟩ : ∃ s, String.fromUTF8? (toByteArray (absAuthorityBytes a)) = some s := by
    simp [String.fromUTF8?, hwa2]
  obtain ⟨sb, hsb⟩ : ∃ s, String.fromUTF8? (toByteArray (absAuthorityBytes b)) = some s := by
    simp [String.fromUTF8?, hwb2]
  have habsa : absAuthority a = sa := by unfold absAuthority; simp [hwa1, hsa]
  have habsb : absAuthority b = sb := by unfold absAuthority; simp [hwb1, hsb]
  rw [habsa, habsb, Bool.eq_iff_iff]
  simp only [Bool.and_eq_true, beq_iff_eq]
  constructor
  · rintro ⟨_, heq⟩; rw [heq] at hsa; rw [hsa] at hsb; exact Option.some.inj hsb
  · intro heq; subst heq
    have h1 := toUTF8_toList_eq_bytes sa (absAuthorityBytes a) hsa
    have h2 := toUTF8_toList_eq_bytes sa (absAuthorityBytes b) hsb
    have hbytes := h1.symm.trans h2
    refine ⟨?_, hbytes⟩
    have hlen_eq := congrArg List.length hbytes
    rw [absAuthorityBytes, absAuthorityBytes,
      absArrayBytes_length a.octets a.byte_len.val (by scalar_tac),
      absArrayBytes_length b.octets b.byte_len.val (by scalar_tac)] at hlen_eq
    exact UScalar.eq_of_val_eq hlen_eq

/-- `PartialEq for AuthorityName`: equal lengths and equal active bytes for every value
(reflexive even past the capacity), and string equality of the abstractions under the
representation invariant. -/
@[step]
theorem AuthorityName.eq_spec (a b : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq a b ⦃ r =>
      r = (a.byte_len == b.byte_len && absAuthorityBytes a == absAuthorityBytes b) ∧
      (AuthorityWf a → AuthorityWf b → r = (absAuthority a == absAuthority b)) ⦄ := by
  suffices h : UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq a b ⦃ r =>
      r = (a.byte_len == b.byte_len && absAuthorityBytes a == absAuthorityBytes b) ⦄ by
    exact WP.spec_mono h fun r hr =>
      ⟨hr, fun ha hb => hr.trans (authority_bytes_beq_of_wf a b ha hb)⟩
  unfold UpCoreStatusHex.uri.AuthorityName.Insts.CoreCmpPartialEqAuthorityName.eq
  by_cases hlen : a.byte_len = b.byte_len
  · have hne : (a.byte_len != b.byte_len) = false := by simp [hlen]
    simp only [hne, Bool.false_eq_true, ↓reduceIte, lift, bind_ok]
    have hca : (UScalar.cast .Usize a.byte_len).val = a.byte_len.val := by
      rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := a.byte_len.hBounds; scalar_tac)
    have hloop := AuthorityName.eq_loop_spec a.octets b.octets (UScalar.cast .Usize a.byte_len)
      _ 0#usize rfl
    exact WP.spec_mono hloop fun r hr => by
      rw [Bool.eq_iff_iff, hr, hca]
      simp only [usize_zero_val, hlen, beq_self_eq_true, Bool.true_and, beq_iff_eq]
      rw [absAuthorityBytes, absAuthorityBytes, ← hlen]
      exact getD_agree_iff_absArrayBytes a.octets b.octets a.byte_len.val
  · have hne : (a.byte_len != b.byte_len) = true := by simp [hlen]
    simp only [hne, ↓reduceIte, WP.spec_ok]
    simp [hlen]

/-- `FromStr for AuthorityName` is `from_valid_bytes` on the text's bytes. -/
@[step]
theorem AuthorityName.from_str_spec (text : Str) :
    UpCoreStatusHex.uri.AuthorityName.Insts.CoreStrTraitsFromStrUUriError.from_str text ⦃ r =>
      match String.fromUTF8? (toByteArray (absBytes text)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if Slice.length text > 128 then
          r = .Err .AuthorityTooLong
        else if s.isEmpty ∨ UPProtocol.Basics.UUri.hostOnly s = true then
          ∃ a, r = .Ok a ∧ AuthorityWf a ∧ absAuthorityBytes a = absBytes text ∧ absAuthority a = s
        else r = .Err .InvalidAuthority ⦄ := by
  unfold UpCoreStatusHex.uri.AuthorityName.Insts.CoreStrTraitsFromStrUUriError.from_str
  step with str_as_bytes_spec text as ⟨bs, hbs⟩
  subst hbs
  exact AuthorityName.from_valid_bytes_spec _

end UpCoreUri
