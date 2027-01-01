-- SPDX-License-Identifier: Apache-2.0
import UpCoreUri.Authority
import UpCoreStatusHex.Status

/-!
# `UUriError`, `EntityId`, `UUri`, `UUriRef` and matching refinement proofs

Every public function of `src/uri/mod.rs` and `src/uri/filter.rs`, and the three
`PartialEq` implementations:
- `UUriError`: `code`, `eq`
- `EntityId`: `any`, `from_packed`, `from_parts`, `try_from_u64_parts`, `as_u32`, `type_id`,
  `instance_id`, `has_wildcard_type`, `has_wildcard_instance`, `is_valid`, `eq`
- `UUri`: `any`, `from_packed_fields`, `try_from_fields`, `authority`, `entity_id`,
  `uentity_id`, `uentity_type_id`, `uentity_instance_id`, `uentity_major_version`,
  `resource_id`, `authority_bytes`, `to_uri_ref`, `new`, `validate`, `from`, `is_valid`, `has_unnamed_authority`, `has_wildcard_authority`,
  `has_wildcard_entity_type`, `has_wildcard_entity_instance`, `has_wildcard_version`,
  `has_wildcard_resource_id`, `is_wildcard`, `is_concrete`, `is_rpc_method`,
  `is_rpc_response`, `is_event`, `is_notification_destination`, `eq`
- `UUriRef`: `try_from_parts`, `authority_bytes`, `entity_id`, `uentity_type_id`,
  `uentity_instance_id`, `uentity_major_version`, `resource_id`, `is_valid`, `validate`, `to_owned_uuri`,
  `from`
- matching: `UUri::matches` (`UUri.rawAccepts`), `UUri::checked_match` (`UUri.checkedMatch`)
-/

open Aeneas Aeneas.Std Result

namespace UpCoreUri

theorem wildcard_entity_type_id_val : UpCoreStatusHex.uri.WILDCARD_ENTITY_TYPE_ID.val = 65535 := by
  unfold UpCoreStatusHex.uri.WILDCARD_ENTITY_TYPE_ID; rfl

theorem wildcard_entity_instance_id_val : UpCoreStatusHex.uri.WILDCARD_ENTITY_INSTANCE_ID.val = 65535 := by
  unfold UpCoreStatusHex.uri.WILDCARD_ENTITY_INSTANCE_ID; rfl

theorem wildcard_version_major_val : UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR.val = 255 := by
  unfold UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR; rfl

theorem wildcard_resource_id_val : UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID.val = 65535 := by
  unfold UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID; rfl

private theorem nat_lor_shift_eq_add (k : Nat) :
    ∀ a b : Nat, b < 2 ^ k → (a * 2 ^ k) ||| b = a * 2 ^ k + b := by
  induction k with
  | zero =>
    intro a b hb
    have hb0 : b = 0 := by omega
    subst hb0; simp
  | succ k ih =>
    intro a b hb
    have hdiv : (a * 2 ^ (k + 1)) / 2 = a * 2 ^ k := by rw [Nat.pow_succ, ← Nat.mul_assoc]; omega
    have hmod : (a * 2 ^ (k + 1)) % 2 = 0 := by rw [Nat.pow_succ, ← Nat.mul_assoc]; omega
    have hb2 : b / 2 < 2 ^ k := by rw [Nat.pow_succ] at hb; omega
    have hrec := ih a (b / 2) hb2
    have h1 : ((a * 2 ^ (k + 1)) ||| b) / 2 = a * 2 ^ k + b / 2 := by
      rw [← hrec, ← hdiv]
      apply Nat.eq_of_testBit_eq
      intro j
      simp [Nat.testBit_div_two, Nat.testBit_or]
    have h2 : ((a * 2 ^ (k + 1)) ||| b) % 2 = b % 2 := by
      have ht := Nat.testBit_or (a * 2 ^ (k + 1)) b 0
      simp only [Nat.testBit_zero, hmod] at ht
      have hmod_eq : ∀ n m : Nat, (n % 2 == 1) = (m % 2 == 1) → n % 2 = m % 2 := by
        intro n m h
        by_cases h1 : n % 2 = 1 <;> by_cases h2 : m % 2 = 1 <;> simp_all
      exact hmod_eq _ _ ht
    have hsum : a * 2 ^ (k + 1) + b = 2 * (a * 2 ^ k + b / 2) + b % 2 := by
      rw [Nat.pow_succ, ← Nat.mul_assoc]; omega
    omega

theorem pack_u32_fields_val (inst typ : U32) (hi : inst.val < 65536) (ht : typ.val < 65536) :
    ((core.num.U32.wrapping_shl inst 16#u32) ||| typ).val % 65536 = typ.val ∧
    ((core.num.U32.wrapping_shl inst 16#u32) ||| typ).val / 65536 = inst.val := by
  have hshl : (core.num.U32.wrapping_shl inst 16#u32).val = inst.val * 65536 := by
    simp only [core.num.U32.wrapping_shl, UScalar.wrapping_shl, UScalar.val]
    change ((inst.val <<< 16) % 2 ^ 32) = inst.val * 65536
    rw [Nat.shiftLeft_eq]; omega
  have hor : ((core.num.U32.wrapping_shl inst 16#u32) ||| typ).val = inst.val * 65536 + typ.val := by
    have hbv : ((core.num.U32.wrapping_shl inst 16#u32) ||| typ).val =
        (core.num.U32.wrapping_shl inst 16#u32).val ||| typ.val := by
      change ((core.num.U32.wrapping_shl inst 16#u32).bv ||| typ.bv).toNat = _
      exact BitVec.toNat_or _ _
    rw [hbv, hshl]
    exact nat_lor_shift_eq_add 16 inst.val typ.val ht
  rw [hor]; omega

/-! ## 0. Derived `Clone` (a copy) -/

@[step]
theorem uuri_error_clone_spec (x : UpCoreStatusHex.uri.UUriError) :
    UpCoreStatusHex.uri.UUriError.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [UpCoreStatusHex.uri.UUriError.Insts.CoreCloneClone.clone]

@[step]
theorem authority_name_clone_spec (x : UpCoreStatusHex.uri.AuthorityName) :
    UpCoreStatusHex.uri.AuthorityName.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  unfold UpCoreStatusHex.uri.AuthorityName.Insts.CoreCloneClone.clone
  step with core.array.CloneArray.clone_spec core.clone.CloneU8 x.octets (by intro b _; rfl) as ⟨o, ho⟩
  subst ho
  simp [lift]

@[step]
theorem entity_id_clone_spec (x : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [UpCoreStatusHex.uri.EntityId.Insts.CoreCloneClone.clone]

@[step]
theorem uuri_clone_spec (x : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.Insts.CoreCloneClone.clone
  step with authority_name_clone_spec x.authority_field as ⟨a, ha⟩
  step with entity_id_clone_spec x.entity_field as ⟨e, he⟩
  subst ha he
  simp [lift]

@[step]
theorem uuri_ref_clone_spec (x : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.Insts.CoreCloneClone.clone x ⦃ r => r = x ⦄ := by
  simp [UpCoreStatusHex.uri.UUriRef.Insts.CoreCloneClone.clone]

/-! ## 1. `UUriError` -/

def uuriErrorCode : UpCoreStatusHex.uri.UUriError → Nat
  | .InvalidUtf8 => 1
  | .AuthorityTooLong => 2
  | .InvalidAuthority => 3
  | .FieldOutOfRange => 4
  | .ZeroInstanceId => 5
  | .InvalidSyntax => 6
  | .TextTooLong => 7

@[step]
theorem UUriError.code_spec (e : UpCoreStatusHex.uri.UUriError) :
    UpCoreStatusHex.uri.UUriError.impl.code e ⦃ r => r.val = uuriErrorCode e ⦄ := by
  cases e <;> simp [UpCoreStatusHex.uri.UUriError.impl.code, uuriErrorCode]

@[step]
theorem UUriError.eq_spec (a b : UpCoreStatusHex.uri.UUriError) :
    UpCoreStatusHex.uri.UUriError.Insts.CoreCmpPartialEqUUriError.eq a b ⦃ r => r = true ↔ a = b ⦄ := by
  unfold UpCoreStatusHex.uri.UUriError.Insts.CoreCmpPartialEqUUriError.eq
  step with UUriError.code_spec a as ⟨ca, hca⟩
  step with UUriError.code_spec b as ⟨cb, hcb⟩
  have hiff : ca = cb ↔ a = b := by
    constructor
    · intro h
      have hv : uuriErrorCode a = uuriErrorCode b := by rw [← hca, ← hcb, h]
      cases a <;> cases b <;> simp [uuriErrorCode] at hv ⊢
    · intro h; subst h; exact UScalar.eq_of_val_eq (hca.trans hcb.symm)
  simpa using hiff

/-! ## 2. `EntityId` -/

@[step]
theorem EntityId.any_spec :
    UpCoreStatusHex.uri.EntityId.impl.any ⦃ e =>
      absEntityTypeId e = UPProtocol.Basics.UUri.anyId ∧
      absEntityInstanceId e = UPProtocol.Basics.UUri.anyId ∧
      e.packed.val = 4294967295 ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.any absEntityTypeId absEntityInstanceId UPProtocol.Basics.UUri.anyId
  simp only [WP.spec_ok]
  have hmax32 : (4294967295#u32).val = 4294967295 := by scalar_tac
  refine ⟨Fin.ext (by change (4294967295#u32).val % 65536 = 65535; omega),
          Fin.ext (by change (4294967295#u32).val / 65536 = 65535; omega), hmax32⟩

@[step]
theorem EntityId.from_packed_spec (packed : U32) :
    UpCoreStatusHex.uri.EntityId.impl.from_packed packed ⦃ e =>
      e = { packed := packed } ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.from_packed; simp

@[step]
theorem EntityId.from_parts_spec (type_id instance_id : U16) :
    UpCoreStatusHex.uri.EntityId.impl.from_parts type_id instance_id ⦃ e =>
      (absEntityTypeId e).val = type_id.val ∧
      (absEntityInstanceId e).val = instance_id.val ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.from_parts absEntityTypeId absEntityInstanceId
  simp only [lift, bind_ok, WP.spec_ok]
  have hci : (UScalar.cast .U32 instance_id).val = instance_id.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := instance_id.hBounds; scalar_tac)
  have hct : (UScalar.cast .U32 type_id).val = type_id.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := type_id.hBounds; scalar_tac)
  have ⟨hmod, hdiv⟩ := pack_u32_fields_val (UScalar.cast .U32 instance_id) (UScalar.cast .U32 type_id)
    (by have := instance_id.hBounds; scalar_tac) (by have := type_id.hBounds; scalar_tac)
  exact ⟨by simpa [hct] using hmod, by simpa [hci] using hdiv⟩

@[step]
theorem EntityId.try_from_u64_parts_spec (type_id instance_id : U64) :
    UpCoreStatusHex.uri.EntityId.impl.try_from_u64_parts type_id instance_id ⦃ r =>
      if type_id.val < 65536 ∧ instance_id.val < 65536 then
        ∃ e, r = .Ok e ∧
          (absEntityTypeId e).val = type_id.val ∧
          (absEntityInstanceId e).val = instance_id.val
      else
        r = .Err .FieldOutOfRange ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.try_from_u64_parts
  by_cases ht : type_id.val < 65536
  · have ht' : type_id < 65536#u64 := ht
    simp only [ht', ↓reduceIte]
    by_cases hi : instance_id.val < 65536
    · have hi' : instance_id < 65536#u64 := hi
      simp only [hi', ht, hi, and_self, ↓reduceIte, lift, bind_ok,
        UpCoreStatusHex.u64_to_le_bytes_0, UpCoreStatusHex.u64_to_le_bytes_1, WP.spec_ok]
      let p : U32 := core.num.U32.from_le_bytes
        (Array.make 4#usize [UpCoreStatusHex.leOctet type_id.val 0, UpCoreStatusHex.leOctet type_id.val 1,
          UpCoreStatusHex.leOctet instance_id.val 0, UpCoreStatusHex.leOctet instance_id.val 1])
      have hpv : p.val = type_id.val + 65536 * instance_id.val := by
        simp only [p, UpCoreStatusHex.u32_from_le_bytes_val, UpCoreStatusHex.leOctet_val]
        omega
      exact ⟨{ packed := p }, rfl,
        by simp only [absEntityTypeId, hpv]; omega,
        by simp only [absEntityInstanceId, hpv]; omega⟩
    · have hi' : ¬ instance_id < 65536#u64 := hi
      simp [hi', hi]
  · have ht' : ¬ type_id < 65536#u64 := ht
    simp [ht', ht]

@[step]
theorem EntityId.as_u32_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.as_u32 e ⦃ r => r = e.packed ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.as_u32; simp

@[step]
theorem EntityId.type_id_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.type_id e ⦃ r => r.val = (absEntityTypeId e).val ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.type_id absEntityTypeId
  simp only [lift, bind_ok, WP.spec_ok]
  have hand : (e.packed &&& 65535#u32).val = e.packed.val % 65536 := by
    change (e.packed.val &&& 65535) = e.packed.val % 2 ^ 16
    rw [show (65535 : Nat) = 2 ^ 16 - 1 by decide, Nat.and_two_pow_sub_one_eq_mod]
  rw [UScalar.cast_val_eq, hand]
  change (e.packed.val % 65536) % 65536 = e.packed.val % 65536
  exact Nat.mod_mod _ _

@[step]
theorem EntityId.instance_id_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.instance_id e ⦃ r => r.val = (absEntityInstanceId e).val ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.instance_id absEntityInstanceId
  have hp : e.packed.val < 2 ^ 32 := by scalar_tac
  simp only [lift, bind_ok, UpCoreStatusHex.u32_to_le_bytes_2, UpCoreStatusHex.u32_to_le_bytes_3,
    WP.spec_ok, UpCoreStatusHex.u16_from_le_bytes_val, UpCoreStatusHex.leOctet_val]
  omega

@[step]
theorem EntityId.has_wildcard_type_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.has_wildcard_type e ⦃ r =>
      r = (absEntityTypeId e == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.has_wildcard_type
  step with EntityId.type_id_spec e as ⟨tid, htid⟩
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (tid = UpCoreStatusHex.uri.WILDCARD_ENTITY_TYPE_ID) ↔ (absEntityTypeId e).val = 65535
  constructor
  · intro h; rw [← htid, h, wildcard_entity_type_id_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [htid, h, wildcard_entity_type_id_val])

@[step]
theorem EntityId.has_wildcard_instance_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.has_wildcard_instance e ⦃ r =>
      r = (absEntityInstanceId e == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.has_wildcard_instance
  step with EntityId.instance_id_spec e as ⟨iid, hiid⟩
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (iid = UpCoreStatusHex.uri.WILDCARD_ENTITY_INSTANCE_ID) ↔ (absEntityInstanceId e).val = 65535
  constructor
  · intro h; rw [← hiid, h, wildcard_entity_instance_id_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [hiid, h, wildcard_entity_instance_id_val])

@[step]
theorem EntityId.is_valid_spec (e : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.impl.is_valid e ⦃ r =>
      r = (absEntityInstanceId e != 0) ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.impl.is_valid
  step with EntityId.instance_id_spec e as ⟨inst, hinst⟩
  rw [Bool.eq_iff_iff]; simp only [bne_iff_ne, ne_eq]
  constructor
  · intro h heq; apply h; apply UScalar.eq_of_val_eq; rw [hinst, heq]; rfl
  · intro h heq; apply h; apply Fin.ext; rw [← hinst, heq]; rfl

@[step]
theorem EntityId.eq_spec (a b : UpCoreStatusHex.uri.EntityId) :
    UpCoreStatusHex.uri.EntityId.Insts.CoreCmpPartialEqEntityId.eq a b ⦃ r =>
      r = decide (a.packed = b.packed) ∧
      r = (absEntityTypeId a == absEntityTypeId b &&
           absEntityInstanceId a == absEntityInstanceId b) ⦄ := by
  unfold UpCoreStatusHex.uri.EntityId.Insts.CoreCmpPartialEqEntityId.eq
  simp only [WP.spec_ok]
  refine ⟨trivial, ?_⟩
  rw [Bool.eq_iff_iff]
  simp only [decide_eq_true_eq, Bool.and_eq_true, beq_iff_eq, Fin.ext_iff,
    absEntityTypeId, absEntityInstanceId]
  constructor
  · intro h; rw [h]; exact ⟨rfl, rfl⟩
  · intro ⟨h1, h2⟩; exact UScalar.eq_of_val_eq (by omega)

/-! ## 3. `UUri` constructors, accessors & predicates -/

@[step]
theorem UUri.any_spec :
    UpCoreStatusHex.uri.UUri.impl.any ⦃ u =>
      absUUri u = UPProtocol.Basics.UUri.all ∧ AuthorityWf u.authority_field ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.any
  step with AuthorityName.wildcard_spec as ⟨a, hwf, _, _, habs⟩
  step with EntityId.any_spec as ⟨e, het, hei, _⟩
  refine ⟨?_, hwf⟩
  unfold absUUri UPProtocol.Basics.UUri.all
  congr 1
  · exact Fin.ext wildcard_version_major_val
  · exact Fin.ext wildcard_resource_id_val

@[step]
theorem UUri.from_packed_fields_spec (a : UpCoreStatusHex.uri.AuthorityName)
    (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    UpCoreStatusHex.uri.UUri.impl.from_packed_fields a e ver res ⦃ u =>
      u = { authority_field := a, entity_field := e, major_field := ver, resource_field := res } ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.from_packed_fields; simp

@[step]
theorem UUri.try_from_fields_spec (a : UpCoreStatusHex.uri.AuthorityName) (t i v r : U64) :
    UpCoreStatusHex.uri.UUri.impl.try_from_fields a t i v r ⦃ res =>
      if a.byte_len.val > 128 then
        res = .Err .AuthorityTooLong
      else if ¬ (toByteArray (absAuthorityBytes a)).IsValidUTF8 then
        res = .Err .InvalidUtf8
      else
        match UPProtocol.Basics.UUri.fromFields? (absAuthority a) t.val i.val v.val r.val with
        | none => res = .Err .FieldOutOfRange
        | some u' => ∃ u, res = .Ok u ∧ absUUri u = u' ∧ u.authority_field = a ∧ AuthorityWf u.authority_field ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.try_from_fields UPProtocol.Basics.UUri.fromFields?
  simp only [lift, bind_ok]
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  have hcast : (UScalar.cast .Usize a.byte_len).val = a.byte_len.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := a.byte_len.hBounds; scalar_tac)
  by_cases hgt : a.byte_len.val > 128
  · have hgt' : UScalar.cast .Usize a.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (UScalar.cast .Usize a.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    simp [hgt', hgt]
  · have hgt' : ¬ UScalar.cast .Usize a.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (UScalar.cast .Usize a.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    have hle : a.byte_len.val ≤ 128 := by omega
    simp only [hgt', hgt, ↓reduceIte]
    step with is_valid_utf8_range_spec (Array.to_slice a.octets) 0#usize (UScalar.cast .Usize a.byte_len)
      as ⟨bu, hbu⟩
    have hlen_s : (Array.to_slice a.octets).length = 128 := by
      simp [Array.to_slice, Slice.from_val, Slice.length]
    have hrange : absRange (Array.to_slice a.octets) 0 a.byte_len.val = absAuthorityBytes a := by
      simp [absRange, absBytes, Array.to_slice, Slice.from_val, absAuthorityBytes, absArrayBytes]
    rw [hcast, hlen_s, hrange] at hbu
    by_cases hutf : (toByteArray (absAuthorityBytes a)).IsValidUTF8
    · have hbut : bu = true := hbu.mpr ⟨Nat.zero_le _, hle, hutf⟩
      simp only [hbut, hutf, not_true_eq_false, ↓reduceIte]
      by_cases ht : t.val < 65536
      · have ht' : t < 65536#u64 := ht
        simp only [ht', ↓reduceIte]
        by_cases hi : i.val < 65536
        · have hi' : i < 65536#u64 := hi
          simp only [hi', ↓reduceIte]
          by_cases hv : v.val < 256
          · have hv' : v < 256#u64 := hv
            simp only [hv', ↓reduceIte]
            by_cases hr : r.val < 65536
            · have hr' : r < 65536#u64 := hr
              simp only [hr', ↓reduceIte, bind_ok,
                UpCoreStatusHex.u64_to_le_bytes_0, UpCoreStatusHex.u64_to_le_bytes_1]
              have hcond : t.val < 65536 ∧ i.val < 65536 ∧ v.val < 256 ∧ r.val < 65536 := ⟨ht, hi, hv, hr⟩
              simp only [hcond]
              set t16 := core.num.U16.from_le_bytes (Array.make 2#usize [UpCoreStatusHex.leOctet t.val 0, UpCoreStatusHex.leOctet t.val 1])
              set i16 := core.num.U16.from_le_bytes (Array.make 2#usize [UpCoreStatusHex.leOctet i.val 0, UpCoreStatusHex.leOctet i.val 1])
              set v8 := UpCoreStatusHex.leOctet v.val 0
              set r16 := core.num.U16.from_le_bytes (Array.make 2#usize [UpCoreStatusHex.leOctet r.val 0, UpCoreStatusHex.leOctet r.val 1])
              have hct : t16.val = t.val := by
                simp only [t16, UpCoreStatusHex.u16_from_le_bytes_val, UpCoreStatusHex.leOctet_val]; omega
              have hci : i16.val = i.val := by
                simp only [i16, UpCoreStatusHex.u16_from_le_bytes_val, UpCoreStatusHex.leOctet_val]; omega
              have hcv : v8.val = v.val := by
                simp only [v8, UpCoreStatusHex.leOctet_val]; omega
              have hcr : r16.val = r.val := by
                simp only [r16, UpCoreStatusHex.u16_from_le_bytes_val, UpCoreStatusHex.leOctet_val]; omega
              obtain ⟨eid, heid, he1, he2⟩ := UpCoreStatusHex.ok_of_spec (EntityId.from_parts_spec t16 i16)
              simp only [heid, bind_ok, WP.spec_ok]
              refine ⟨_, rfl, ?_, rfl, ⟨hle, hutf⟩⟩
              simp only [absUUri, UPProtocol.Basics.UUri.mk.injEq]
              exact ⟨trivial, Fin.ext (by rw [he1, hct]), Fin.ext (by rw [he2, hci]), Fin.ext hcv, Fin.ext hcr⟩
            · have hr' : ¬ r < 65536#u64 := hr
              have hnc : ¬ (t.val < 65536 ∧ i.val < 65536 ∧ v.val < 256 ∧ r.val < 65536) := by omega
              simp [hr', hnc]
          · have hv' : ¬ v < 256#u64 := hv
            have hnc : ¬ (t.val < 65536 ∧ i.val < 65536 ∧ v.val < 256 ∧ r.val < 65536) := by omega
            simp [hv', hnc]
        · have hi' : ¬ i < 65536#u64 := hi
          have hnc : ¬ (t.val < 65536 ∧ i.val < 65536 ∧ v.val < 256 ∧ r.val < 65536) := by omega
          simp [hi', hnc]
      · have ht' : ¬ t < 65536#u64 := ht
        have hnc : ¬ (t.val < 65536 ∧ i.val < 65536 ∧ v.val < 256 ∧ r.val < 65536) := by omega
        simp [ht', hnc]
    · have hbuf : bu = false := by
        cases bu
        · rfl
        · exact absurd (hbu.mp rfl).2.2 hutf
      simp [hbuf, hutf]

@[step]
theorem UUri.authority_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.authority u ⦃ a => a = u.authority_field ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.authority; simp

@[step]
theorem UUri.entity_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.entity_id u ⦃ e => e = u.entity_field ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.entity_id; simp

@[step]
theorem UUri.uentity_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.uentity_id u ⦃ r => r = u.entity_field.packed ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.uentity_id
  exact EntityId.as_u32_spec u.entity_field

@[step]
theorem UUri.uentity_type_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.uentity_type_id u ⦃ r => r.val = (absUUri u).typeId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.uentity_type_id
  exact EntityId.type_id_spec u.entity_field

@[step]
theorem UUri.uentity_instance_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.uentity_instance_id u ⦃ r => r.val = (absUUri u).instanceId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.uentity_instance_id
  exact EntityId.instance_id_spec u.entity_field

@[step]
theorem UUri.uentity_major_version_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.uentity_major_version u ⦃ r => r.val = (absUUri u).major.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.uentity_major_version; simp [absUUri]

@[step]
theorem UUri.resource_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.resource_id u ⦃ r => r.val = (absUUri u).resourceId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.resource_id; simp [absUUri]

@[step]
theorem UUri.authority_bytes_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.authority_bytes u ⦃ s =>
      absBytes s = if u.authority_field.byte_len.val ≤ 128 then absAuthorityBytes u.authority_field else [] ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.authority_bytes
  exact AuthorityName.as_bytes_spec u.authority_field

/-- `UUri::to_uri_ref` lends the same address: under the authority invariant the view has the same
abstraction and keeps the view invariant. -/
@[step]
theorem UUri.to_uri_ref_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.to_uri_ref u ⦃ v =>
      (u.authority_field.byte_len.val ≤ 128 →
        absBytes v.authority_slice = absAuthorityBytes u.authority_field ∧ absUUriRef v = absUUri u) ∧
      (AuthorityWf u.authority_field → ViewWf v) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.to_uri_ref
  step with AuthorityName.as_bytes_spec u.authority_field as ⟨s, hs⟩
  have hlen : u.authority_field.byte_len.val ≤ 128 → s.length = u.authority_field.byte_len.val := by
    intro hle
    simp only [hle, ↓reduceIte] at hs
    have := absBytes_length s
    rw [hs, absAuthorityBytes, absArrayBytes_length u.authority_field.octets u.authority_field.byte_len.val (by scalar_tac)] at this
    exact this.symm
  refine ⟨fun hle => ?_, fun hwf => ?_⟩
  · have hslen := hlen hle
    simp only [hle, ↓reduceIte] at hs
    refine ⟨hs, ?_⟩
    unfold absUUriRef absUUri absAuthoritySlice absAuthority
    simp [hslen, hle, hs]
  · have hslen := hlen hwf.1
    simp only [hwf.1, ↓reduceIte] at hs
    exact ⟨by dsimp only; rw [hslen]; exact hwf.1, by dsimp only; rw [hs]; exact hwf.2⟩

/-- `PartialEq for UUri`: field-wise equality with byte equality of the active authority for
every value, and equality of the abstractions under the authority invariant. -/
@[step]
theorem UUri.eq_spec (u v : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.Insts.CoreCmpPartialEqUUri.eq u v ⦃ r =>
      r = (u.entity_field.packed == v.entity_field.packed &&
           u.major_field == v.major_field &&
           u.resource_field == v.resource_field &&
           (u.authority_field.byte_len == v.authority_field.byte_len &&
            absAuthorityBytes u.authority_field == absAuthorityBytes v.authority_field)) ∧
      (AuthorityWf u.authority_field → AuthorityWf v.authority_field →
        r = (absUUri u == absUUri v)) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.Insts.CoreCmpPartialEqUUri.eq
  step with EntityId.eq_spec u.entity_field v.entity_field as ⟨be, hbe1, hbe2⟩
  have hpack_iff : u.entity_field.packed = v.entity_field.packed ↔
      (absUUri u).typeId = (absUUri v).typeId ∧ (absUUri u).instanceId = (absUUri v).instanceId := by
    simp only [absUUri, absEntityTypeId, absEntityInstanceId, Fin.ext_iff]
    constructor
    · intro h; rw [h]; exact ⟨rfl, rfl⟩
    · intro ⟨h1, h2⟩; exact UScalar.eq_of_val_eq (by omega)
  by_cases h1 : u.entity_field.packed = v.entity_field.packed
  · have hbet : be = true := by rw [hbe1]; simp [h1]
    simp only [hbet, ↓reduceIte]
    by_cases h2 : u.major_field = v.major_field
    · simp only [h2, ↓reduceIte]
      by_cases h3 : u.resource_field = v.resource_field
      · simp only [h3, ↓reduceIte]
        exact WP.spec_mono (AuthorityName.eq_spec u.authority_field v.authority_field)
          fun r hr => by
          obtain ⟨hr1, hr2⟩ := hr
          refine ⟨by simp [hr1, h1], ?_⟩
          intro hwu hwv
          rw [hr2 hwu hwv, Bool.eq_iff_iff]
          simp only [beq_iff_eq]
          constructor
          · intro ha
            cases hu : absUUri u; cases hv : absUUri v
            have h1' : (absUUri u).authorityName = (absUUri v).authorityName := ha
            have h2' : (absUUri u).typeId = (absUUri v).typeId := (hpack_iff.mp h1).1
            have h3' : (absUUri u).instanceId = (absUUri v).instanceId := (hpack_iff.mp h1).2
            have h4' : (absUUri u).major = (absUUri v).major := by simp [absUUri, h2]
            have h5' : (absUUri u).resourceId = (absUUri v).resourceId := by simp [absUUri, h3]
            rw [hu, hv] at h1' h2' h3' h4' h5'
            congr
          · intro heq; exact congrArg UPProtocol.Basics.UUri.authorityName heq
      · simp only [h3, ↓reduceIte, WP.spec_ok]
        refine ⟨by simp [h3], ?_⟩
        intro _ _; symm; apply beq_false_of_ne; intro heq
        have := congrArg (fun x => x.resourceId.val) heq
        exact h3 (UScalar.eq_of_val_eq this)
    · simp only [h2, ↓reduceIte, WP.spec_ok]
      refine ⟨by simp [h2], ?_⟩
      intro _ _; symm; apply beq_false_of_ne; intro heq
      have := congrArg (fun x => x.major.val) heq
      exact h2 (UScalar.eq_of_val_eq this)
  · have hbef : be = false := by rw [hbe1]; simp [h1]
    simp only [hbef, Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    refine ⟨by simp [h1], ?_⟩
    intro _ _; symm; apply beq_false_of_ne; intro heq
    have ht := congrArg UPProtocol.Basics.UUri.typeId heq
    have hi := congrArg UPProtocol.Basics.UUri.instanceId heq
    exact h1 (hpack_iff.mpr ⟨ht, hi⟩)

@[step]
theorem UUri.is_valid_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_valid u ⦃ r =>
      r = (absUUri u).wellFormed ∧ (r = true → AuthorityWf u.authority_field) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_valid
  step with AuthorityName.is_valid_spec u.authority_field as ⟨ba, hba1, hba2⟩
  unfold UPProtocol.Basics.UUri.wellFormed
  have ha_eq : (absUUri u).authorityName = absAuthority u.authority_field := rfl
  rw [ha_eq]
  by_cases hbat : ba = true
  · simp only [hbat, ↓reduceIte]
    step with EntityId.is_valid_spec u.entity_field as ⟨be, hbe⟩
    have hwf_a : AuthorityWf u.authority_field := hba2 hbat
    have h1 : (decide ((absAuthority u.authority_field).length ≤ 128) &&
        ((absAuthority u.authority_field).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority u.authority_field)) &&
        !(absAuthority u.authority_field).toList.contains '/') = true := by
      rw [← hba1, hbat]
    simp only [Bool.and_eq_true] at h1
    refine ⟨?_, fun _ => hwf_a⟩
    rw [hbe, h1.1.1, h1.1.2, h1.2]; simp [absUUri]
  · have hbaf : ba = false := by cases ba <;> simp_all
    simp only [hbaf, Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    refine ⟨?_, fun h => by cases h⟩
    have h1 : (decide ((absAuthority u.authority_field).length ≤ 128) &&
        ((absAuthority u.authority_field).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority u.authority_field)) &&
        !(absAuthority u.authority_field).toList.contains '/') = false := by
      rw [← hba1, hbaf]
    cases ha1 : decide ((absAuthority u.authority_field).length ≤ 128) <;>
    cases ha2 : ((absAuthority u.authority_field).isEmpty || UPProtocol.Basics.UUri.hostOnly (absAuthority u.authority_field)) <;>
    cases ha3 : (!(absAuthority u.authority_field).toList.contains '/') <;> simp_all

@[step]
theorem UUri.has_wildcard_authority_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_wildcard_authority u ⦃ r =>
      r = ((absUUri u).authorityName == UPProtocol.Basics.UUri.anyAuthority) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_wildcard_authority
  exact AuthorityName.is_wildcard_spec u.authority_field

/-- `has_unnamed_authority`: the local (empty) authority of `UUri.parts`. -/
@[step]
theorem UUri.has_unnamed_authority_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_unnamed_authority u ⦃ r =>
      r = (u.authority_field.byte_len.val == 0) ∧
      (AuthorityWf u.authority_field → r = (absUUri u).authorityName.isEmpty) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_unnamed_authority
  exact AuthorityName.is_empty_spec u.authority_field

@[step]
theorem UUri.has_wildcard_entity_type_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_type u ⦃ r =>
      r = ((absUUri u).typeId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_type
  exact EntityId.has_wildcard_type_spec u.entity_field

@[step]
theorem UUri.has_wildcard_entity_instance_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_instance u ⦃ r =>
      r = ((absUUri u).instanceId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_wildcard_entity_instance
  exact EntityId.has_wildcard_instance_spec u.entity_field

@[step]
theorem UUri.has_wildcard_version_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_wildcard_version u ⦃ r =>
      r = ((absUUri u).major == UPProtocol.Basics.UUri.anyVersion) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_wildcard_version
  simp only [WP.spec_ok]
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (u.major_field = UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR) ↔ u.major_field.val = 255
  constructor
  · intro h; rw [h, wildcard_version_major_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [h, wildcard_version_major_val])

@[step]
theorem UUri.has_wildcard_resource_id_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.has_wildcard_resource_id u ⦃ r =>
      r = ((absUUri u).resourceId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.has_wildcard_resource_id
  simp only [WP.spec_ok]
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (u.resource_field = UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID) ↔ u.resource_field.val = 65535
  constructor
  · intro h; rw [h, wildcard_resource_id_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [h, wildcard_resource_id_val])

@[step]
theorem UUri.is_wildcard_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_wildcard u ⦃ r => r = decide (¬ (absUUri u).concrete) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_wildcard
  step with UUri.has_wildcard_authority_spec u as ⟨b0, hb0⟩
  cases b0 with
  | true =>
    simp [UPProtocol.Basics.UUri.concrete, show (absUUri u).authorityName = UPProtocol.Basics.UUri.anyAuthority by
      exact beq_iff_eq.mp hb0.symm]
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    step with UUri.has_wildcard_entity_type_spec u as ⟨b1, hb1⟩
    cases b1 with
    | true =>
      simp [UPProtocol.Basics.UUri.concrete, show (absUUri u).typeId = UPProtocol.Basics.UUri.anyId by
        exact beq_iff_eq.mp hb1.symm]
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte]
      step with UUri.has_wildcard_entity_instance_spec u as ⟨b2, hb2⟩
      cases b2 with
      | true =>
        simp [UPProtocol.Basics.UUri.concrete, show (absUUri u).instanceId = UPProtocol.Basics.UUri.anyId by
          exact beq_iff_eq.mp hb2.symm]
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte]
        step with UUri.has_wildcard_version_spec u as ⟨b3, hb3⟩
        cases b3 with
        | true =>
          simp [UPProtocol.Basics.UUri.concrete, show (absUUri u).major = UPProtocol.Basics.UUri.anyVersion by
            exact beq_iff_eq.mp hb3.symm]
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte]
          step with UUri.has_wildcard_resource_id_spec u as ⟨b4, hb4⟩
          have hn0 : (absUUri u).authorityName ≠ UPProtocol.Basics.UUri.anyAuthority := by
            intro h; have := beq_iff_eq.mpr h; rw [this] at hb0; cases hb0
          have hn1 : (absUUri u).typeId ≠ UPProtocol.Basics.UUri.anyId := by
            intro h; have := beq_iff_eq.mpr h; rw [this] at hb1; cases hb1
          have hn2 : (absUUri u).instanceId ≠ UPProtocol.Basics.UUri.anyId := by
            intro h; have := beq_iff_eq.mpr h; rw [this] at hb2; cases hb2
          have hn3 : (absUUri u).major ≠ UPProtocol.Basics.UUri.anyVersion := by
            intro h; have := beq_iff_eq.mpr h; rw [this] at hb3; cases hb3
          rw [hb4, Bool.eq_iff_iff]
          simp [UPProtocol.Basics.UUri.concrete, hn0, hn1, hn2, hn3]

@[step]
theorem UUri.is_concrete_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_concrete u ⦃ r => r = decide (absUUri u).concrete ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_concrete
  step with UUri.is_wildcard_spec u as ⟨bw, hbw⟩
  rw [hbw]; simp

@[step]
theorem UUri.is_rpc_method_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_rpc_method u ⦃ r => r = decide (absUUri u).method ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_rpc_method UPProtocol.Basics.UUri.method absUUri
  by_cases h1 : 1 ≤ u.resource_field.val
  · have h1' : 1#u16 ≤ u.resource_field := h1
    simp only [h1', ↓reduceIte]
    by_cases h2 : u.resource_field.val ≤ 32767
    · have h2' : u.resource_field ≤ 32767#u16 := h2
      simp [h2', h1, h2]
    · have h2' : ¬ u.resource_field ≤ 32767#u16 := h2
      simp [h2', h2]
  · have h1' : ¬ 1#u16 ≤ u.resource_field := h1
    simp [h1', h1]

@[step]
theorem UUri.is_rpc_response_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_rpc_response u ⦃ r => r = decide (absUUri u).reply ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_rpc_response UPProtocol.Basics.UUri.reply absUUri
  simp only [WP.spec_ok]; rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq]
  constructor
  · intro h; rw [h]; rfl
  · intro h; exact UScalar.eq_of_val_eq h

@[step]
theorem UUri.is_event_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_event u ⦃ r => r = decide (absUUri u).topic ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_event UPProtocol.Basics.UUri.topic absUUri
  by_cases h1 : 32768 ≤ u.resource_field.val
  · have h1' : 32768#u16 ≤ u.resource_field := h1
    simp only [h1', ↓reduceIte]
    by_cases h2 : u.resource_field.val ≤ 65534
    · have h2' : u.resource_field ≤ 65534#u16 := h2
      simp [h2', h1, h2]
    · have h2' : ¬ u.resource_field ≤ 65534#u16 := h2
      simp [h2', h2]
  · have h1' : ¬ 32768#u16 ≤ u.resource_field := h1
    simp [h1', h1]

@[step]
theorem UUri.is_notification_destination_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.is_notification_destination u ⦃ r => r = decide (absUUri u).reply ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.is_notification_destination UPProtocol.Basics.UUri.reply absUUri
  simp only [WP.spec_ok]; rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq]
  constructor
  · intro h; rw [h]; rfl
  · intro h; exact UScalar.eq_of_val_eq h

/-! ## 4. `UUriRef` borrowed view -/

@[step]
theorem UUriRef.try_from_parts_spec (bs : Slice U8) (e : UpCoreStatusHex.uri.EntityId) (ver : U8) (res : U16) :
    UpCoreStatusHex.uri.UUriRef.impl.try_from_parts bs e ver res ⦃ r =>
      match String.fromUTF8? (toByteArray (absBytes bs)) with
      | none => r = .Err .InvalidUtf8
      | some s =>
        if bs.length ≤ 128 then
          ∃ ur, r = .Ok ur ∧ ur.authority_slice = bs ∧ ViewWf ur ∧
            absUUriRef ur = {
              authorityName := s
              typeId := absEntityTypeId e
              instanceId := absEntityInstanceId e
              major := ⟨ver.val, by have := ver.hBounds; simpa using this⟩
              resourceId := ⟨res.val, by have := res.hBounds; simpa using this⟩ }
        else
          r = .Err .AuthorityTooLong ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.try_from_parts
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  step with is_valid_utf8_spec bs as ⟨bu, hbu⟩
  cases hutf : String.fromUTF8? (toByteArray (absBytes bs)) with
  | none => rw [hutf] at hbu; simp [hbu]
  | some s =>
    rw [hutf] at hbu; simp only [Option.isSome_some] at hbu
    simp only [hbu, ↓reduceIte]
    by_cases hgt : bs.length > 128
    · have hgt' : Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      simp [hgt', show ¬ bs.length ≤ 128 by omega]
    · have hgt' : ¬ Slice.len bs > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
        change ¬ (Slice.len bs).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
      have hle : bs.length ≤ 128 := by omega
      simp only [hgt', hle, ↓reduceIte, WP.spec_ok]
      have hv : (toByteArray (absBytes bs)).IsValidUTF8 := by
        simp only [String.fromUTF8?] at hutf
        split at hutf
        · assumption
        · cases hutf
      refine ⟨_, rfl, rfl, ⟨hle, hv⟩, ?_⟩
      unfold absUUriRef absAuthoritySlice
      simp [hle, hutf]

@[step]
theorem UUriRef.authority_bytes_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.authority_bytes u ⦃ s => s = u.authority_slice ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.authority_bytes; simp

@[step]
theorem UUriRef.entity_id_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.entity_id u ⦃ e => e = u.entity_field ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.entity_id; simp

@[step]
theorem UUriRef.uentity_type_id_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.uentity_type_id u ⦃ r => r.val = (absUUriRef u).typeId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.uentity_type_id
  exact EntityId.type_id_spec u.entity_field

@[step]
theorem UUriRef.uentity_instance_id_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.uentity_instance_id u ⦃ r => r.val = (absUUriRef u).instanceId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.uentity_instance_id
  exact EntityId.instance_id_spec u.entity_field

@[step]
theorem UUriRef.uentity_major_version_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.uentity_major_version u ⦃ r => r.val = (absUUriRef u).major.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.uentity_major_version; simp [absUUriRef]

@[step]
theorem UUriRef.resource_id_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.resource_id u ⦃ r => r.val = (absUUriRef u).resourceId.val ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.resource_id; simp [absUUriRef]

@[step]
theorem UUriRef.is_valid_spec (u : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.is_valid u ⦃ r => r = (absUUriRef u).wellFormed ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.is_valid UPProtocol.Basics.UUri.wellFormed
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  have ha_eq : (absUUriRef u).authorityName = absAuthoritySlice u.authority_slice := rfl
  rw [ha_eq]
  by_cases hgt : u.authority_slice.length > 128
  · have hgt' : Slice.len u.authority_slice > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (Slice.len u.authority_slice).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
    have habs : absAuthoritySlice u.authority_slice = "/" := by
      unfold absAuthoritySlice; simp [show ¬ u.authority_slice.length ≤ 128 by omega]
    simp [hgt', habs]
  · have hgt' : ¬ Slice.len u.authority_slice > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (Slice.len u.authority_slice).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
    have hle : u.authority_slice.length ≤ 128 := by omega
    simp only [hgt', ↓reduceIte]
    by_cases hz : u.authority_slice.length = 0
    · have hz' : Slice.len u.authority_slice = 0#usize := UScalar.eq_of_val_eq (by rw [slice_len_val, usize_zero_val]; exact hz)
      have hb : absBytes u.authority_slice = [] := List.eq_nil_of_length_eq_zero (by simpa using hz)
      have habs : absAuthoritySlice u.authority_slice = "" := by
        unfold absAuthoritySlice; rw [hb, fromUTF8?_ascii [] (by intro b h; cases h)]
        simp only [hle, ↓reduceIte]; rfl
      simp only [hz', ↓reduceIte]
      step with EntityId.is_valid_spec u.entity_field as ⟨be, hbe⟩
      rw [hbe, habs]; simp [absUUriRef]
    · have hz' : Slice.len u.authority_slice ≠ 0#usize := fun h => hz (by
        have := congrArg UScalar.val h; rw [slice_len_val, usize_zero_val] at this; exact this)
      simp only [hz', ↓reduceIte]
      step with is_valid_host_range_spec u.authority_slice 0#usize (Slice.len u.authority_slice) as ⟨bh, hbh⟩
      have hfull : absRange u.authority_slice 0 (Slice.len u.authority_slice).val = absBytes u.authority_slice := by
        rw [slice_len_val]; exact absRange_full u.authority_slice
      rw [hfull, slice_len_val] at hbh
      simp only [Nat.zero_le, le_refl, and_self, decide_true, Bool.true_and] at hbh
      have hlifted := utf8_match_eq_ascii_chars (absBytes u.authority_slice) UPProtocol.Basics.UUri.hostOnly
        hostOnly_ascii hostOnlyChars hostOnly_eq_hostOnlyChars hostOnlyChars_ascii
      rw [← hlifted] at hbh
      cases hutf : String.fromUTF8? (toByteArray (absBytes u.authority_slice)) with
      | none =>
        rw [hutf] at hbh
        have habs : absAuthoritySlice u.authority_slice = "/" := by unfold absAuthoritySlice; simp [hle, hutf]
        simp [hbh, habs]
      | some s =>
        rw [hutf] at hbh; dsimp only at hbh
        have habs : absAuthoritySlice u.authority_slice = s := by unfold absAuthoritySlice; simp [hle, hutf]
        have hbytes := toUTF8_toList_eq_bytes s (absBytes u.authority_slice) hutf
        have hsz : s.utf8ByteSize = u.authority_slice.length := by
          have : s.utf8ByteSize = s.toUTF8.toList.length := by rw [byteArray_toList_eq_data]; rfl
          rw [this, hbytes, absBytes_length]
        have hne_s : s.isEmpty = false := by simp only [String.isEmpty, beq_eq_false_iff_ne]; omega
        have hlen_le : s.length ≤ 128 := by
          have h1 : s.length ≤ utf8Len s.toList := by
            have hgo : ∀ l : List Char, l.length ≤ utf8Len l := by
              intro l; induction l with
              | nil => simp
              | cons c cs ih => have := char_utf8Size_pos c; simp only [List.length_cons, utf8Len_cons]; omega
            exact hgo s.toList
          rw [utf8Len_eq_utf8ByteSize, hsz] at h1; omega
        rw [habs]
        cases hho : UPProtocol.Basics.UUri.hostOnly s with
        | false =>
          rw [hho] at hbh; simp [hbh, hne_s]
        | true =>
          rw [hho] at hbh
          have hns : s.toList.contains '/' = false := by
            have := hostOnly_no_slash s hho
            cases hc : s.toList.contains '/'
            · rfl
            · rw [hc] at this; simp at this
          simp only [hbh, ↓reduceIte]
          step with EntityId.is_valid_spec u.entity_field as ⟨be, hbe⟩
          simp only [hbe, hlen_le, decide_true, hne_s, hns, Bool.true_and, Bool.false_or,
            Bool.not_false, Bool.and_true, absUUriRef]

/-- `UUriRef::to_owned_uuri` copies the address. The empty fallback needs more than 128 authority
bytes, which `ViewWf` (kept by both constructors) excludes. -/
@[step]
theorem UUriRef.to_owned_uuri_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.to_owned_uuri v ⦃ u =>
      absAuthorityBytes u.authority_field =
        (if v.authority_slice.length ≤ 128 then absBytes v.authority_slice else []) ∧
      u.entity_field = v.entity_field ∧ u.major_field = v.major_field ∧
      u.resource_field = v.resource_field ∧
      (ViewWf v → AuthorityWf u.authority_field ∧ absUUri u = absUUriRef v) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.to_owned_uuri
  step with copy_authority_range_spec v.authority_slice 0#usize (Slice.len v.authority_slice) as ⟨rc, hrc⟩
  have hfull : absRange v.authority_slice 0 (Slice.len v.authority_slice).val = absBytes v.authority_slice := by
    rw [slice_len_val]; exact absRange_full v.authority_slice
  rw [hfull, slice_len_val] at hrc
  simp only [show ¬ 0 > v.authority_slice.length by omega,
    show ¬ v.authority_slice.length > v.authority_slice.length by omega, or_self, ↓reduceIte,
    Nat.sub_zero] at hrc
  by_cases hle : v.authority_slice.length ≤ 128
  · simp only [show ¬ v.authority_slice.length > 128 by omega, ↓reduceIte] at hrc
    obtain ⟨a, hra, halen, hab⟩ := hrc
    subst hra
    simp only [bind_ok]
    step with UUri.from_packed_fields_spec a v.entity_field v.major_field v.resource_field as ⟨u, hu⟩
    subst hu
    simp only [hle, ↓reduceIte]
    refine ⟨hab, trivial, trivial, trivial, fun hwf => ?_⟩
    have hwa : AuthorityWf a := ⟨by omega, by rw [hab]; exact hwf.2⟩
    refine ⟨hwa, ?_⟩
    unfold absUUri absUUriRef absAuthoritySlice absAuthority
    simp [hle, hwa.1, hab]
  · simp only [show v.authority_slice.length > 128 by omega, ↓reduceIte] at hrc
    subst hrc
    simp only
    step with AuthorityName.empty_spec as ⟨a, hwa, h0, hab, _⟩
    step with UUri.from_packed_fields_spec a v.entity_field v.major_field v.resource_field as ⟨u, hu⟩
    subst hu
    simp only [hle, ↓reduceIte]
    exact ⟨hab, trivial, trivial, trivial, fun hwf => absurd hwf.1 hle⟩

/-- `From<&UUri> for UUriRef` is `to_uri_ref`. -/
@[step]
theorem UUriRef.from_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUriRef.Insts.CoreConvertFromSharedAUUri.from u ⦃ v =>
      (u.authority_field.byte_len.val ≤ 128 →
        absBytes v.authority_slice = absAuthorityBytes u.authority_field ∧ absUUriRef v = absUUri u) ∧
      (AuthorityWf u.authority_field → ViewWf v) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.Insts.CoreConvertFromSharedAUUri.from
  exact UUri.to_uri_ref_spec u

/-- `From<UUriRef> for UUri` is `to_owned_uuri`. -/
@[step]
theorem UUri.from_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUri.Insts.CoreConvertFromUUriRef.from v ⦃ u =>
      absAuthorityBytes u.authority_field =
        (if v.authority_slice.length ≤ 128 then absBytes v.authority_slice else []) ∧
      u.entity_field = v.entity_field ∧ u.major_field = v.major_field ∧
      u.resource_field = v.resource_field ∧
      (ViewWf v → AuthorityWf u.authority_field ∧ absUUri u = absUUriRef v) ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.Insts.CoreConvertFromUUriRef.from
  exact UUriRef.to_owned_uuri_spec v

/-! ### Checked use with a reason (`validate`, `new`) -/

/-- The clauses of `UUri.wellFormed` about the authority. -/
def authorityOk (s : String) : Bool :=
  decide (s.length ≤ 128) && (s.isEmpty || UPProtocol.Basics.UUri.hostOnly s) && !s.toList.contains '/'

/-- The refusal `validate` reports: capacity, then the authority clauses, then instance zero.
`long` is the only fact the abstraction does not carry. -/
def validity (long : Bool) (u : UPProtocol.Basics.UUri) :
    core.result.Result Unit UpCoreStatusHex.uri.UUriError :=
  if long then .Err .AuthorityTooLong
  else if !authorityOk u.authorityName then .Err .InvalidAuthority
  else if u.instanceId = 0 then .Err .ZeroInstanceId
  else .Ok ()

theorem wellFormed_eq (u : UPProtocol.Basics.UUri) :
    u.wellFormed = (authorityOk u.authorityName && u.instanceId != 0) := by
  unfold UPProtocol.Basics.UUri.wellFormed authorityOk
  cases decide (u.authorityName.length ≤ 128) <;>
  cases (u.authorityName.isEmpty || UPProtocol.Basics.UUri.hostOnly u.authorityName) <;>
  cases (u.instanceId != 0) <;> cases (!u.authorityName.toList.contains '/') <;> rfl

/-- `validity` accepts exactly the well-formed addresses. -/
theorem validity_ok_iff (long : Bool) (u : UPProtocol.Basics.UUri) (h : long = true → u.wellFormed = false) :
    validity long u = .Ok () ↔ u.wellFormed = true := by
  unfold validity
  cases long with
  | true => simp [h rfl]
  | false =>
    rw [wellFormed_eq]
    cases authorityOk u.authorityName <;> by_cases hz : u.instanceId = 0 <;> simp [hz]

theorem wellFormed_of_long (u : UpCoreStatusHex.uri.UUri) (h : 128 < u.authority_field.byte_len.val) :
    (absUUri u).wellFormed = false := by
  unfold UPProtocol.Basics.UUri.wellFormed absUUri absAuthority
  simp [show ¬ u.authority_field.byte_len.val ≤ 128 by omega]

/-- `UUri::validate`: the exact refusal, `Ok` exactly for `UUri.wellFormed`, and the authority
invariant on success. -/
@[step]
theorem UUri.validate_spec (u : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.UUri.impl.validate u ⦃ r =>
      r = validity (decide (128 < u.authority_field.byte_len.val)) (absUUri u) ∧
      (r = .Ok () ↔ (absUUri u).wellFormed = true) ∧
      (r = .Ok () → AuthorityWf u.authority_field) ⦄ := by
  have hiff := validity_ok_iff (decide (128 < u.authority_field.byte_len.val)) (absUUri u)
    (fun h => wellFormed_of_long u (by simpa using h))
  suffices h : UpCoreStatusHex.uri.UUri.impl.validate u ⦃ r =>
      r = validity (decide (128 < u.authority_field.byte_len.val)) (absUUri u) ∧
      (r = .Ok () → AuthorityWf u.authority_field) ⦄ by
    exact WP.spec_mono h fun r hr => ⟨hr.1, by rw [hr.1]; exact hiff, hr.2⟩
  unfold UpCoreStatusHex.uri.UUri.impl.validate validity
  simp only [lift, bind_ok]
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  have hc : (UScalar.cast .Usize u.authority_field.byte_len).val = u.authority_field.byte_len.val := by
    rw [UScalar.cast_val_eq]; exact Nat.mod_eq_of_lt (by have := u.authority_field.byte_len.hBounds; scalar_tac)
  by_cases hgt : 128 < u.authority_field.byte_len.val
  · have hgt' : UScalar.cast .Usize u.authority_field.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (UScalar.cast .Usize u.authority_field.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    simp [hgt', hgt]
  · have hgt' : ¬ UScalar.cast .Usize u.authority_field.byte_len > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (UScalar.cast .Usize u.authority_field.byte_len).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; omega
    simp only [hgt', hgt, ↓reduceIte, decide_false, Bool.false_eq_true]
    step with AuthorityName.is_valid_spec u.authority_field as ⟨b, hb, hwf⟩
    have hb' : b = authorityOk (absUUri u).authorityName := hb
    cases b with
    | false => simp [← hb']
    | true =>
      simp only [← hb', ↓reduceIte, Bool.not_true, Bool.false_eq_true]
      step with EntityId.is_valid_spec u.entity_field as ⟨e, he⟩
      have he' : e = ((absUUri u).instanceId != 0) := he
      by_cases hz : (absUUri u).instanceId = 0
      · simp [he', hz]
      · simp [he', hz, hwf rfl]

/-- `UUriRef::validate`: the exact refusal, and `Ok` exactly for `UUri.wellFormed`. -/
@[step]
theorem UUriRef.validate_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.validate v ⦃ r =>
      r = validity (decide (128 < v.authority_slice.length)) (absUUriRef v) ∧
      (r = .Ok () ↔ (absUUriRef v).wellFormed = true) ⦄ := by
  have hlong : 128 < v.authority_slice.length → (absUUriRef v).wellFormed = false := by
    intro h
    unfold UPProtocol.Basics.UUri.wellFormed absUUriRef absAuthoritySlice
    simp [show ¬ v.authority_slice.length ≤ 128 by omega]
  have hiff := validity_ok_iff (decide (128 < v.authority_slice.length)) (absUUriRef v)
    (fun h => hlong (by simpa using h))
  suffices h : UpCoreStatusHex.uri.UUriRef.impl.validate v ⦃ r =>
      r = validity (decide (128 < v.authority_slice.length)) (absUUriRef v) ⦄ by
    exact WP.spec_mono h fun r hr => ⟨hr, by rw [hr]; exact hiff⟩
  -- `is_valid` on the same authority with instance 1 decides the authority clauses alone.
  let probe : UpCoreStatusHex.uri.UUriRef := { v with entity_field := ⟨65536#u32⟩ }
  have hprobe : (absUUriRef probe).wellFormed = authorityOk (absUUriRef v).authorityName := by
    rw [wellFormed_eq]
    have hi : (absUUriRef probe).instanceId = 1 := by
      apply Fin.ext
      show (65536#u32 : U32).val / 65536 = 1
      have : (65536#u32 : U32).val = 65536 := by scalar_tac
      rw [this]
    rw [hi]
    show (authorityOk (absUUriRef v).authorityName && _) = _
    simp
  obtain ⟨bp, hbp, hbpv⟩ := ok_of_spec (UUriRef.is_valid_spec probe)
  rw [hprobe] at hbpv
  have hone : UpCoreStatusHex.uri.EntityId.impl.is_valid ⟨65536#u32⟩ = ok true := by
    obtain ⟨e, he, hev⟩ := ok_of_spec (EntityId.is_valid_spec ⟨65536#u32⟩)
    rw [he, hev]
    congr 1
  unfold UpCoreStatusHex.uri.UUriRef.impl.is_valid at hbp
  unfold UpCoreStatusHex.uri.UUriRef.impl.validate validity
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  obtain ⟨e, he, hev⟩ := ok_of_spec (EntityId.is_valid_spec v.entity_field)
  have hev' : e = ((absUUriRef v).instanceId != 0) := hev
  by_cases hgt : 128 < v.authority_slice.length
  · have hgt' : Slice.len v.authority_slice > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change (Slice.len v.authority_slice).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
    simp [hgt', hgt]
  · have hgt' : ¬ Slice.len v.authority_slice > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN := by
      change ¬ (Slice.len v.authority_slice).val > UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val; rw [slice_len_val]; omega
    simp only [probe, hgt', ↓reduceIte] at hbp
    simp only [hgt', hgt, ↓reduceIte, decide_false, Bool.false_eq_true]
    by_cases hz : Slice.len v.authority_slice = 0#usize
    · simp only [hz, ↓reduceIte, hone, ok.injEq] at hbp
      subst hbp
      simp only [hz, bne_self_eq_false, Bool.false_eq_true, ↓reduceIte, he, bind_ok, ← hbpv, Bool.not_true]
      by_cases hi : (absUUriRef v).instanceId = 0 <;> simp [hev', hi]
    · have hz' : (Slice.len v.authority_slice != 0#usize) = true := by simpa using hz
      simp only [hz, ↓reduceIte] at hbp
      simp only [hz', ↓reduceIte]
      obtain ⟨bh, hbh, _⟩ := ok_of_spec (is_valid_host_range_spec v.authority_slice 0#usize (Slice.len v.authority_slice))
      rw [hbh] at hbp ⊢
      cases bh with
      | false =>
        simp only [bind_ok, Bool.false_eq_true, ↓reduceIte, ok.injEq] at hbp
        subst hbp
        simp [← hbpv]
      | true =>
        simp only [bind_ok, ↓reduceIte, hone, ok.injEq] at hbp
        subst hbp
        simp only [bind_ok, ↓reduceIte, he, ← hbpv, Bool.not_true, Bool.false_eq_true]
        by_cases hi : (absUUriRef v).instanceId = 0 <;> simp [hev', hi]

/-- `UUri::new`: the given fields when they form a `UUri.wellFormed` address, otherwise the
`validate` refusal. -/
@[step]
theorem UUri.new_spec (a : UpCoreStatusHex.uri.AuthorityName) (e : UpCoreStatusHex.uri.EntityId)
    (ver : U8) (res : U16) :
    UpCoreStatusHex.uri.UUri.impl.new a e ver res ⦃ r =>
      match validity (decide (128 < a.byte_len.val)) (absUUri ⟨a, e, ver, res⟩) with
      | .Ok _ => r = .Ok ⟨a, e, ver, res⟩ ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = true ∧ AuthorityWf a
      | .Err err => r = .Err err ∧ (absUUri ⟨a, e, ver, res⟩).wellFormed = false ⦄ := by
  unfold UpCoreStatusHex.uri.UUri.impl.new
  step with UUri.from_packed_fields_spec a e ver res as ⟨u, hu⟩
  step with UUri.validate_spec u as ⟨r, hr, hiff, hwf⟩
  subst hu
  dsimp only at hr hwf ⊢
  cases r with
  | Ok _ =>
    simp only [← hr, WP.spec_ok]
    exact ⟨trivial, hiff.mp rfl, hwf rfl⟩
  | Err err =>
    simp only [← hr, WP.spec_ok]
    refine ⟨trivial, ?_⟩
    rw [Bool.eq_false_iff]
    intro h
    cases hiff.mpr h

/-! ## 5. Wildcard matching (`UUriRef::matches`, `UUri::matches`, `UUri::checked_match`) -/

@[step]
theorem field_matches_u8_spec (w : Bool) (p c : U8) :
    UpCoreStatusHex.uri.filter.field_matches_u8 w p c ⦃ r =>
      r = (w || decide (p = c)) ⦄ := by
  unfold UpCoreStatusHex.uri.filter.field_matches_u8
  cases w <;> simp

@[step]
theorem field_matches_u16_spec (w : Bool) (p c : U16) :
    UpCoreStatusHex.uri.filter.field_matches_u16 w p c ⦃ r =>
      r = (w || decide (p = c)) ⦄ := by
  unfold UpCoreStatusHex.uri.filter.field_matches_u16
  cases w <;> simp

@[step]
theorem UUriRef.has_wildcard_authority_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_authority v ⦃ r =>
      r = ((absUUriRef v).authorityName == UPProtocol.Basics.UUri.anyAuthority) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_authority
  by_cases h1 : v.authority_slice.length = 1
  · have h1' : Slice.len v.authority_slice = 1#usize :=
      UScalar.eq_of_val_eq (by rw [slice_len_val]; simpa using h1)
    simp only [h1', ↓reduceIte]
    step with byte_or_spec v.authority_slice 0#usize 0#u8 as ⟨b, hb⟩
    have hlt0 : 0 < v.authority_slice.val.length := by change 0 < v.authority_slice.length; omega
    have hb_eq : b = v.authority_slice.val[0]'hlt0 := by
      simpa [Slice.length, hlt0, usize_zero_val] using hb
    have hb_list : absBytes v.authority_slice = [toUInt8 b] := by
      apply List.ext_getElem
      · rw [absBytes_length, h1]; rfl
      · intro k hk1 hk2
        have hk0 : k = 0 := by simp at hk2; exact hk2
        subst hk0
        simp only [absBytes, List.getElem_map, List.getElem_singleton, hb_eq]
    have hle : v.authority_slice.length ≤ 128 := by omega
    by_cases hstar : b = UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE
    · have h42 : toUInt8 b = 42 := by
        rw [hstar]; apply UInt8.eq_of_toBitVec_eq; apply BitVec.eq_of_toNat_eq
        change (toUInt8 UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).toNat = 42
        rw [toUInt8_toNat, wildcard_authority_byte_val]
      have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
      have habs : absAuthoritySlice v.authority_slice = "*" := by
        unfold absAuthoritySlice; rw [hb_list, h42, fromUTF8?_ascii [42] hasc]; simp [hle]; rfl
      simp [hstar, absUUriRef, habs, UPProtocol.Basics.UUri.anyAuthority]
    · simp only [hstar, decide_false]
      symm; apply beq_false_of_ne; intro heq
      have hne42 : toUInt8 b ≠ 42 := fun h => hstar (toUInt8_inj (by
        rw [h]; apply UInt8.eq_of_toBitVec_eq; apply BitVec.eq_of_toNat_eq
        change 42 = (toUInt8 UpCoreStatusHex.uri.WILDCARD_AUTHORITY_BYTE).toNat
        rw [toUInt8_toNat, wildcard_authority_byte_val]))
      unfold absUUriRef absAuthoritySlice at heq
      simp only [hle, ↓reduceIte] at heq
      cases hutf : String.fromUTF8? (toByteArray (absBytes v.authority_slice)) with
      | none => rw [hutf] at heq; exact absurd heq (by decide)
      | some s =>
        rw [hutf] at heq; dsimp only at heq
        have hbytes := toUTF8_toList_eq_bytes s (absBytes v.authority_slice) hutf
        have hstar_bytes : UPProtocol.Basics.UUri.anyAuthority.toUTF8.toList = [42] := by
          have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
          exact toUTF8_toList_eq_bytes "*" [42] (by simpa [asciiString, asciiChars] using fromUTF8?_ascii [42] hasc)
        rw [heq, hstar_bytes, hb_list] at hbytes
        exact hne42 (List.singleton_injective hbytes.symm)
  · have h1' : Slice.len v.authority_slice ≠ 1#usize := fun h => h1 (by
      have := congrArg UScalar.val h; rw [slice_len_val] at this; simpa using this)
    simp only [h1', ↓reduceIte, WP.spec_ok]
    symm; apply beq_false_of_ne; intro heq
    unfold absUUriRef absAuthoritySlice at heq
    by_cases hle : v.authority_slice.length ≤ 128
    · simp only [hle, ↓reduceIte] at heq
      cases hutf : String.fromUTF8? (toByteArray (absBytes v.authority_slice)) with
      | none => rw [hutf] at heq; exact absurd heq (by decide)
      | some s =>
        rw [hutf] at heq; dsimp only at heq
        have hbytes := toUTF8_toList_eq_bytes s (absBytes v.authority_slice) hutf
        rw [heq] at hbytes
        have hlen := congrArg List.length hbytes
        rw [absBytes_length] at hlen
        have hstar_bytes : UPProtocol.Basics.UUri.anyAuthority.toUTF8.toList = [42] := by
          have hasc : isAsciiBytes [42] := by intro x hx; simp at hx; subst hx; decide
          exact toUTF8_toList_eq_bytes "*" [42] (by simpa [asciiString, asciiChars] using fromUTF8?_ascii [42] hasc)
        rw [hstar_bytes] at hlen
        exact h1 hlen.symm
    · simp only [hle, ↓reduceIte] at heq; exact absurd heq (by decide)

@[step]
theorem UUriRef.has_wildcard_entity_type_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_type v ⦃ r =>
      r = ((absUUriRef v).typeId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_type
  exact EntityId.has_wildcard_type_spec v.entity_field

@[step]
theorem UUriRef.has_wildcard_entity_instance_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_instance v ⦃ r =>
      r = ((absUUriRef v).instanceId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_instance
  exact EntityId.has_wildcard_instance_spec v.entity_field

@[step]
theorem UUriRef.has_wildcard_version_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_version v ⦃ r =>
      r = ((absUUriRef v).major == UPProtocol.Basics.UUri.anyVersion) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_version
  simp only [WP.spec_ok]
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (v.major_field = UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR) ↔ v.major_field.val = 255
  constructor
  · intro h; rw [h, wildcard_version_major_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [h, wildcard_version_major_val])

@[step]
theorem UUriRef.has_wildcard_resource_id_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_resource_id v ⦃ r =>
      r = ((absUUriRef v).resourceId == UPProtocol.Basics.UUri.anyId) ⦄ := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_resource_id
  simp only [WP.spec_ok]
  rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, Fin.ext_iff]
  change (v.resource_field = UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID) ↔ v.resource_field.val = 65535
  constructor
  · intro h; rw [h, wildcard_resource_id_val]
  · intro h; exact UScalar.eq_of_val_eq (by rw [h, wildcard_resource_id_val])

private theorem match_ref_fields_spec (p c : UpCoreStatusHex.uri.UUriRef) :
    (do
      let b1 ← UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_type p
      let i ← UpCoreStatusHex.uri.UUriRef.impl.uentity_type_id p
      let i1 ← UpCoreStatusHex.uri.UUriRef.impl.uentity_type_id c
      let b2 ← UpCoreStatusHex.uri.filter.field_matches_u16 b1 i i1
      if b2 then
        let b3 ← UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_entity_instance p
        let i2 ← UpCoreStatusHex.uri.UUriRef.impl.uentity_instance_id p
        let i3 ← UpCoreStatusHex.uri.UUriRef.impl.uentity_instance_id c
        let b4 ← UpCoreStatusHex.uri.filter.field_matches_u16 b3 i2 i3
        if b4 then
          let b5 ← UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_version p
          let i4 ← UpCoreStatusHex.uri.UUriRef.impl.uentity_major_version p
          let i5 ← UpCoreStatusHex.uri.UUriRef.impl.uentity_major_version c
          let b6 ← UpCoreStatusHex.uri.filter.field_matches_u8 b5 i4 i5
          if b6 then
            let b7 ← UpCoreStatusHex.uri.UUriRef.impl.has_wildcard_resource_id p
            let i6 ← UpCoreStatusHex.uri.UUriRef.impl.resource_id p
            let i7 ← UpCoreStatusHex.uri.UUriRef.impl.resource_id c
            UpCoreStatusHex.uri.filter.field_matches_u16 b7 i6 i7
          else ok false
        else ok false
      else ok false) ⦃ r =>
      r = decide (((absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId) ∧
                  ((absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId) ∧
                  ((absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major) ∧
                  ((absUUriRef p).resourceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).resourceId = (absUUriRef c).resourceId)) ⦄ := by
  step with UUriRef.has_wildcard_entity_type_spec p as ⟨b1, hb1⟩
  step with UUriRef.uentity_type_id_spec p as ⟨tp, htp⟩
  step with UUriRef.uentity_type_id_spec c as ⟨tc, htc⟩
  step with field_matches_u16_spec b1 tp tc as ⟨b2, hb2⟩
  have hteq : tp = tc ↔ (absUUriRef p).typeId = (absUUriRef c).typeId := by
    constructor
    · intro h; exact Fin.ext (by rw [← htp, ← htc, h])
    · intro h; exact UScalar.eq_of_val_eq (by rw [htp, htc, h])
  have hb2' : b2 = decide ((absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId) := by
    rw [hb2, hb1, Bool.eq_iff_iff]; simp [hteq]
  cases b2 with
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
    have hnf : ¬ ((absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId) := by
      intro h; have := (decide_eq_true_eq.mpr h); rw [this] at hb2'; cases hb2'
    simp [hnf]
  | true =>
    have hok1 : (absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId :=
      decide_eq_true_eq.mp hb2'.symm
    simp only [↓reduceIte]
    step with UUriRef.has_wildcard_entity_instance_spec p as ⟨b3, hb3⟩
    step with UUriRef.uentity_instance_id_spec p as ⟨ip, hip⟩
    step with UUriRef.uentity_instance_id_spec c as ⟨ic, hic⟩
    step with field_matches_u16_spec b3 ip ic as ⟨b4, hb4⟩
    have hieq : ip = ic ↔ (absUUriRef p).instanceId = (absUUriRef c).instanceId := by
      constructor
      · intro h; exact Fin.ext (by rw [← hip, ← hic, h])
      · intro h; exact UScalar.eq_of_val_eq (by rw [hip, hic, h])
    have hb4' : b4 = decide ((absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId) := by
      rw [hb4, hb3, Bool.eq_iff_iff]; simp [hieq]
    cases b4 with
    | false =>
      simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
      have hnf : ¬ ((absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId) := by
        intro h; have := (decide_eq_true_eq.mpr h); rw [this] at hb4'; cases hb4'
      simp [hnf]
    | true =>
      have hok2 : (absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId :=
        decide_eq_true_eq.mp hb4'.symm
      simp only [↓reduceIte]
      step with UUriRef.has_wildcard_version_spec p as ⟨b5, hb5⟩
      step with UUriRef.uentity_major_version_spec p as ⟨vp, hvp⟩
      step with UUriRef.uentity_major_version_spec c as ⟨vc, hvc⟩
      step with field_matches_u8_spec b5 vp vc as ⟨b6, hb6⟩
      have hveq : vp = vc ↔ (absUUriRef p).major = (absUUriRef c).major := by
        constructor
        · intro h; exact Fin.ext (by rw [← hvp, ← hvc, h])
        · intro h; exact UScalar.eq_of_val_eq (by rw [hvp, hvc, h])
      have hb6' : b6 = decide ((absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major) := by
        rw [hb6, hb5, Bool.eq_iff_iff]; simp [hveq]
      cases b6 with
      | false =>
        simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
        have hnf : ¬ ((absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major) := by
          intro h; have := (decide_eq_true_eq.mpr h); rw [this] at hb6'; cases hb6'
        simp [hnf]
      | true =>
        have hok3 : (absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major :=
          decide_eq_true_eq.mp hb6'.symm
        simp only [↓reduceIte]
        step with UUriRef.has_wildcard_resource_id_spec p as ⟨b7, hb7⟩
        step with UUriRef.resource_id_spec p as ⟨rp, hrp⟩
        step with UUriRef.resource_id_spec c as ⟨rc, hrc⟩
        step with field_matches_u16_spec b7 rp rc as ⟨b8, hb8⟩
        have hreq : rp = rc ↔ (absUUriRef p).resourceId = (absUUriRef c).resourceId := by
          constructor
          · intro h; exact Fin.ext (by rw [← hrp, ← hrc, h])
          · intro h; exact UScalar.eq_of_val_eq (by rw [hrp, hrc, h])
        rw [hb8, hb7, Bool.eq_iff_iff]
        simp [hok1, hok2, hok3, hreq]

/-- `UUriRef::matches` is `UUri.rawAccepts` on the abstractions when both views satisfy `ViewWf`,
and exact slice-byte matching for every value. -/
@[step]
theorem UUriRef.matches_spec (p c : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.filter.UUriRef.impl.matches p c ⦃ r =>
      r = (((absUUriRef p).authorityName == UPProtocol.Basics.UUri.anyAuthority ||
             (absBytes p.authority_slice == absBytes c.authority_slice)) &&
           decide (((absUUriRef p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).typeId = (absUUriRef c).typeId) ∧
                   ((absUUriRef p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).instanceId = (absUUriRef c).instanceId) ∧
                   ((absUUriRef p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUriRef p).major = (absUUriRef c).major) ∧
                   ((absUUriRef p).resourceId = UPProtocol.Basics.UUri.anyId ∨ (absUUriRef p).resourceId = (absUUriRef c).resourceId))) ∧
      (ViewWf p → ViewWf c → r = (absUUriRef p).rawAccepts (absUUriRef c)) ⦄ := by
  have hview_eq : ViewWf p → ViewWf c →
      (absBytes p.authority_slice == absBytes c.authority_slice) =
      ((absUUriRef p).authorityName == (absUUriRef c).authorityName) := by
    intro hwp hwc
    obtain ⟨sp, hsp⟩ : ∃ s, String.fromUTF8? (toByteArray (absBytes p.authority_slice)) = some s := by
      simp [String.fromUTF8?, hwp.2]
    obtain ⟨sc, hsc⟩ : ∃ s, String.fromUTF8? (toByteArray (absBytes c.authority_slice)) = some s := by
      simp [String.fromUTF8?, hwc.2]
    have hap : (absUUriRef p).authorityName = sp := by
      unfold absUUriRef absAuthoritySlice; simp [hwp.1, hsp]
    have hac : (absUUriRef c).authorityName = sc := by
      unfold absUUriRef absAuthoritySlice; simp [hwc.1, hsc]
    have hbp := toUTF8_toList_eq_bytes sp (absBytes p.authority_slice) hsp
    have hbc := toUTF8_toList_eq_bytes sc (absBytes c.authority_slice) hsc
    rw [hap, hac, Bool.eq_iff_iff]; simp only [beq_iff_eq]
    constructor
    · intro h
      have hutf : sp.toUTF8.toList = sc.toUTF8.toList := by rw [hbp, hbc, h]
      have := congrArg (fun l => String.fromUTF8? (toByteArray l)) hutf
      rw [fromUTF8?_toUTF8_toList, fromUTF8?_toUTF8_toList] at this
      exact Option.some.inj this
    · intro h; rw [← hbp, ← hbc, h]
  unfold UpCoreStatusHex.uri.filter.UUriRef.impl.matches
  step with UUriRef.has_wildcard_authority_spec p as ⟨ba, hba⟩
  cases ba with
  | true =>
    simp only [↓reduceIte]
    have hw : (absUUriRef p).authorityName = UPProtocol.Basics.UUri.anyAuthority := beq_iff_eq.mp hba.symm
    exact WP.spec_mono (match_ref_fields_spec p c) fun r hr => by
      refine ⟨by simp [hr, hw], ?_⟩
      intro _ _; simp [hr, hw, UPProtocol.Basics.UUri.rawAccepts, UPProtocol.Basics.UUri.rawMatches]
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    have hnw : (absUUriRef p).authorityName ≠ UPProtocol.Basics.UUri.anyAuthority := by
      intro h; have := beq_iff_eq.mpr h; rw [this] at hba; cases hba
    step with UUriRef.authority_bytes_spec p as ⟨sp, hsp⟩
    step with UUriRef.authority_bytes_spec c as ⟨sc, hsc⟩
    subst hsp; subst hsc
    step with UpCoreStatusHex.bytes_eq_spec p.authority_slice c.authority_slice as ⟨auth_ok, hauth⟩
    have hbytes_beq : decide (p.authority_slice = c.authority_slice) =
        (absBytes p.authority_slice == absBytes c.authority_slice) := by
      rw [Bool.eq_iff_iff]; simp only [decide_eq_true_eq, beq_iff_eq, absBytes]
      constructor
      · intro h; rw [h]
      · intro h
        rw [Slice.eq_iff]
        apply List.ext_getElem
        · have := congrArg List.length h; simp at this; exact this
        · intro k hk1 hk2
          have := congrArg (fun l => l[k]?) h
          simp [hk1, hk2] at this
          exact toUInt8_inj this
    rw [hbytes_beq] at hauth
    cases auth_ok with
    | true =>
      have heq : (absBytes p.authority_slice == absBytes c.authority_slice) = true := hauth.symm
      simp only [↓reduceIte]
      exact WP.spec_mono (match_ref_fields_spec p c) fun r hr => by
        refine ⟨by simp [hr, heq], ?_⟩
        intro hwp hwc
        have hstr : (absUUriRef p).authorityName = (absUUriRef c).authorityName := by
          have := hview_eq hwp hwc; rw [heq] at this; exact beq_iff_eq.mp this.symm
        simp [hr, hstr, UPProtocol.Basics.UUri.rawAccepts, UPProtocol.Basics.UUri.rawMatches]
    | false =>
      have hne : (absBytes p.authority_slice == absBytes c.authority_slice) = false := hauth.symm
      simp only [Bool.false_eq_true, ↓reduceIte, WP.spec_ok]
      refine ⟨by simp [beq_false_of_ne hnw, hne], ?_⟩
      intro hwp hwc
      have hane : (absUUriRef p).authorityName ≠ (absUUriRef c).authorityName := by
        intro h
        have ht : ((absUUriRef p).authorityName == (absUUriRef c).authorityName) = true := beq_iff_eq.mpr h
        rw [← hview_eq hwp hwc, hne] at ht; cases ht
      simp [UPProtocol.Basics.UUri.rawAccepts, UPProtocol.Basics.UUri.rawMatches, hnw, hane]

/-- `UUri::matches` delegates to `UUriRef::matches`, refining `UUri.rawAccepts` on the abstractions
when both authorities satisfy `AuthorityWf`, and exact authority-byte equality whenever both
authorities are within the 128-byte bound. -/
@[step]
theorem UUri.matches_spec (p c : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.filter.UUri.impl.matches p c ⦃ r =>
      (p.authority_field.byte_len.val ≤ 128 → c.authority_field.byte_len.val ≤ 128 →
        r = (((absUUri p).authorityName == UPProtocol.Basics.UUri.anyAuthority ||
               (p.authority_field.byte_len == c.authority_field.byte_len &&
                absAuthorityBytes p.authority_field == absAuthorityBytes c.authority_field)) &&
             decide (((absUUri p).typeId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).typeId = (absUUri c).typeId) ∧
                     ((absUUri p).instanceId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).instanceId = (absUUri c).instanceId) ∧
                     ((absUUri p).major = UPProtocol.Basics.UUri.anyVersion ∨ (absUUri p).major = (absUUri c).major) ∧
                     ((absUUri p).resourceId = UPProtocol.Basics.UUri.anyId ∨ (absUUri p).resourceId = (absUUri c).resourceId)))) ∧
      (AuthorityWf p.authority_field → AuthorityWf c.authority_field →
        r = (absUUri p).rawAccepts (absUUri c)) ⦄ := by
  unfold UpCoreStatusHex.uri.filter.UUri.impl.matches
  step with UUri.to_uri_ref_spec p as ⟨vp, hvp_le, hvp_wf⟩
  step with UUri.to_uri_ref_spec c as ⟨vc, hvc_le, hvc_wf⟩
  exact WP.spec_mono (UUriRef.matches_spec vp vc) fun r ⟨hr1, hr2⟩ => by
    refine ⟨?_, ?_⟩
    · intro hpl hcl
      obtain ⟨hpb, hpu⟩ := hvp_le hpl
      obtain ⟨hcb, hcu⟩ := hvc_le hcl
      have hlen_eq : (absAuthorityBytes p.authority_field == absAuthorityBytes c.authority_field) =
          (p.authority_field.byte_len == c.authority_field.byte_len &&
           absAuthorityBytes p.authority_field == absAuthorityBytes c.authority_field) := by
        rw [Bool.eq_iff_iff]; simp only [Bool.and_eq_true, beq_iff_eq]
        constructor
        · intro h
          refine ⟨?_, h⟩
          have hl := congrArg List.length h
          rw [absAuthorityBytes, absAuthorityBytes,
            absArrayBytes_length p.authority_field.octets p.authority_field.byte_len.val (by scalar_tac),
            absArrayBytes_length c.authority_field.octets c.authority_field.byte_len.val (by scalar_tac)] at hl
          exact UScalar.eq_of_val_eq hl
        · exact And.right
      rw [hr1, hpb, hcb, hpu, hcu, ← hlen_eq]
    · intro hwp hwc
      rw [hr2 (hvp_wf hwp) (hvc_wf hwc), (hvp_le hwp.1).2, (hvc_le hwc.1).2]

/-- `UUri::checked_match` refines `UUri.checkedMatch`: `Ok b` exactly when both addresses are
well formed, with `b` the raw decision, and `Err` exactly when the spec returns `none`. -/
@[step]
theorem filter.UUri.checked_match_spec (p c : UpCoreStatusHex.uri.UUri) :
    UpCoreStatusHex.uri.filter.UUri.impl.checked_match p c ⦃ r =>
      match r with
      | .Ok b =>
        (absUUri p).wellFormed = true ∧ (absUUri c).wellFormed = true ∧
        some b = (absUUri p).checkedMatch (absUUri c)
      | .Err _ =>
        ((absUUri p).wellFormed = false ∨ (absUUri c).wellFormed = false) ∧
        (absUUri p).checkedMatch (absUUri c) = none ⦄ := by
  unfold UpCoreStatusHex.uri.filter.UUri.impl.checked_match UPProtocol.Basics.UUri.checkedMatch
  step with UUri.validate_spec p as ⟨rp, _, hpi, hpw⟩
  cases rp with
  | Err e =>
    have hrp : (absUUri p).wellFormed = false := by
      rw [Bool.eq_false_iff]; intro h; cases hpi.mpr h
    simp [hrp]
  | Ok _ =>
    have hwf_p := hpi.mp rfl
    have hwp := hpw rfl
    simp only
    step with UUri.validate_spec c as ⟨rc, _, hci, hcw⟩
    cases rc with
    | Err e =>
      have hrc : (absUUri c).wellFormed = false := by
        rw [Bool.eq_false_iff]; intro h; cases hci.mpr h
      simp [hrc]
    | Ok _ =>
      have hwf_c := hci.mp rfl
      have hwc := hcw rfl
      simp only
      step with UUri.matches_spec p c as ⟨b, hb1, hb2⟩
      rw [hb2 hwp hwc]
      simp [hwf_p, hwf_c]

/-! ## 6. Remaining `UUriError`, `UUri`, and `UUriRef` constructors, predicates, and `checked_match` -/

theorem uuri_error_refusal_and_status_spec (e : UpCoreStatusHex.uri.UUriError) :
    UpCoreStatusHex.uri.UUriError.impl.refusal_code e = ok UpCoreStatusHex.status.RefusalCode.impl.INVALID_ARGUMENT ∧
    UpCoreStatusHex.uri.UUriError.impl.to_status_code e = ok ⟨3#i32⟩ := by
  refine ⟨rfl, ?_⟩
  simp [UpCoreStatusHex.uri.UUriError.impl.to_status_code,
    UpCoreStatusHex.uri.UUriError.impl.refusal_code,
    UpCoreStatusHex.status.RefusalCode.impl.to_status_code,
    UpCoreStatusHex.status.RefusalCode.impl.INVALID_ARGUMENT,
    UpCoreStatusHex.status.UStatusCode.impl.from_code,
    UpCoreStatusHex.status.UCode.impl.to_i32]

theorem UUri.local_spec (tid iid : U16) (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.local tid iid ver res = ok r ∧
      (iid = 0#u16 → r = .Err .ZeroInstanceId) ∧
      (iid ≠ 0#u16 → ∃ u, r = .Ok u ∧ (absUUri u).wellFormed = true ∧
        (absUUri u).authorityName = "" ∧ (absUUri u).typeId.val = tid.val ∧
        (absUUri u).instanceId.val = iid.val ∧ (absUUri u).major.val = ver.val ∧
        (absUUri u).resourceId.val = res.val) := by
  unfold UpCoreStatusHex.uri.UUri.impl.local
  by_cases hz : iid = 0#u16
  · exact ⟨.Err .ZeroInstanceId, by simp [hz], fun _ => rfl, fun h => absurd hz h⟩
  · obtain ⟨a, ha, hwf, h0, hab, hstr⟩ := ok_of_spec AuthorityName.empty_spec
    obtain ⟨ei, hei, heit, heii⟩ := ok_of_spec (EntityId.from_parts_spec tid iid)
    obtain ⟨u, hu, hueq⟩ := ok_of_spec (UUri.from_packed_fields_spec a ei ver res)
    subst hueq
    have hi_ne : iid.val ≠ 0 := fun h => hz (UScalar.eq_of_val_eq h)
    refine ⟨.Ok ⟨a, ei, ver, res⟩, by simp [hz, ha, hei, hu], fun h => absurd h hz, fun _ => ?_⟩
    refine ⟨⟨a, ei, ver, res⟩, rfl, ?_, hstr, ?_, ?_, rfl, rfl⟩
    · rw [wellFormed_eq]
      have hauth : authorityOk (absUUri ⟨a, ei, ver, res⟩).authorityName = true := by
        show authorityOk (absAuthority a) = true; rw [hstr]; rfl
      have hinst : (absUUri ⟨a, ei, ver, res⟩).instanceId ≠ 0 := by
        intro h; apply hi_ne
        have := congrArg Fin.val h; simpa [absUUri, heii] using this
      simp [hauth, hinst]
    · simpa [absUUri] using heit
    · simpa [absUUri] using heii

theorem UUri.for_authority_spec (a : UpCoreStatusHex.uri.AuthorityName) :
    ∃ r, UpCoreStatusHex.uri.UUri.impl.for_authority a = ok r ∧
      (128 < a.byte_len.val → r = .Err .AuthorityTooLong) ∧
      (a.byte_len.val ≤ 128 →
        (a.byte_len = 0#u8 ∨ absAuthority a = UPProtocol.Basics.UUri.anyAuthority →
          r = .Err .InvalidAuthority) ∧
        (a.byte_len ≠ 0#u8 → absAuthority a ≠ UPProtocol.Basics.UUri.anyAuthority →
          ∃ u, r = .Ok u ∧ u.authority_field = a ∧
            u.entity_field = ⟨4294967295#u32⟩ ∧
            absEntityTypeId u.entity_field = UPProtocol.Basics.UUri.anyId ∧
            absEntityInstanceId u.entity_field = UPProtocol.Basics.UUri.anyId ∧
            u.major_field = UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR ∧
            u.resource_field = UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID)) := by
  unfold UpCoreStatusHex.uri.UUri.impl.for_authority
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  by_cases hgt : 128 < a.byte_len.val
  · have hgt_nat : ¬ a.byte_len.val ≤ UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val := by omega
    exact ⟨.Err .AuthorityTooLong, by simp [lift, hgt_nat], fun _ => rfl, fun h => by omega⟩
  · have hle : a.byte_len.val ≤ 128 := by omega
    have hle_nat : a.byte_len.val ≤ UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val := by omega
    obtain ⟨be, hbe, hbeq⟩ := ok_of_spec (AuthorityName.is_empty_spec a)
    obtain ⟨bw, hbw, hbwq⟩ := ok_of_spec (AuthorityName.is_wildcard_spec a)
    by_cases h0 : a.byte_len = 0#u8
    · have hbt : be = true := by rw [hbeq.1, h0]; rfl
      subst hbt
      exact ⟨.Err .InvalidAuthority, by simp [lift, hle_nat, hbe], fun h => by omega,
        fun _ => ⟨fun _ => rfl, fun hn => absurd h0 hn⟩⟩
    · have h0v : a.byte_len.val ≠ 0 := fun h => h0 (UScalar.eq_of_val_eq h)
      have hbf : be = false := by rw [hbeq.1]; simp [h0v]
      subst hbf
      by_cases hstar : absAuthority a = UPProtocol.Basics.UUri.anyAuthority
      · have hbwt : bw = true := by rw [hbwq, hstar]; rfl
        subst hbwt
        exact ⟨.Err .InvalidAuthority, by simp [lift, hle_nat, hbe, hbw], fun h => by omega,
          fun _ => ⟨fun _ => rfl, fun _ hn => absurd hstar hn⟩⟩
      · have hbwf : bw = false := by rw [hbwq]; exact beq_false_of_ne hstar
        subst hbwf
        obtain ⟨ei, hei, het, heinst, hpack⟩ := ok_of_spec EntityId.any_spec
        have hei_eq : ei = ⟨4294967295#u32⟩ := by
          cases ei with
          | mk p =>
            congr 1
            exact UScalar.eq_of_val_eq hpack
        obtain ⟨u, hu, rfl⟩ := ok_of_spec (UUri.from_packed_fields_spec a ei
          UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID)
        exact ⟨.Ok ⟨a, ei, UpCoreStatusHex.uri.WILDCARD_VERSION_MAJOR,
          UpCoreStatusHex.uri.WILDCARD_RESOURCE_ID⟩,
          by simp [lift, hle_nat, hbe, hbw, hei, hu], fun h => by omega,
          fun _ => ⟨fun hor => hor.elim (fun h => absurd h h0) (fun h => absurd h hstar),
            fun _ _ => ⟨_, rfl, rfl, hei_eq, het, heinst, rfl, rfl⟩⟩⟩

theorem UUriRef.local_spec (tid iid : U16) (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.local tid iid ver res = ok r ∧
      (iid = 0#u16 → r = .Err .ZeroInstanceId) ∧
      (iid ≠ 0#u16 → ∃ v, r = .Ok v ∧ v.authority_slice.val = [] ∧
        (absUUriRef v).typeId.val = tid.val ∧ (absUUriRef v).instanceId.val = iid.val ∧
        (absUUriRef v).major.val = ver.val ∧ (absUUriRef v).resourceId.val = res.val) := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.local
  by_cases hz : iid = 0#u16
  · exact ⟨.Err .ZeroInstanceId, by simp [hz], fun _ => rfl, fun h => absurd hz h⟩
  · obtain ⟨ei, hei, heit, heii⟩ := ok_of_spec (EntityId.from_parts_spec tid iid)
    refine ⟨.Ok ⟨Array.to_slice (Std.Array.empty U8), ei, ver, res⟩,
      by simp [hz, lift, hei], fun h => absurd h hz, fun _ => ?_⟩
    exact ⟨_, rfl, rfl, by simpa [absUUriRef] using heit, by simpa [absUUriRef] using heii, rfl, rfl⟩

theorem UUriRef.from_str_parts_spec (auth : Str) (ei : UpCoreStatusHex.uri.EntityId)
    (ver : U8) (res : U16) :
    ∃ r, UpCoreStatusHex.uri.UUriRef.impl.from_str_parts auth ei ver res = ok r ∧
      (128 < auth.length → r = .Err .AuthorityTooLong) ∧
      (auth.length ≤ 128 → r = .Ok ⟨auth, ei, ver, res⟩) := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.from_str_parts
  have h128 : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val = 128 := max_authority_len_val
  obtain ⟨bs, hbs, rfl⟩ := ok_of_spec (UpCoreStatusHex.str_as_bytes_spec auth)
  rw [hbs, bind_ok]
  by_cases hgt : 128 < bs.length
  · have hgt' : UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val < bs.val.length := by
      simpa [Slice.length, h128] using hgt
    exact ⟨.Err .AuthorityTooLong, by simp [hgt'], fun _ => rfl, fun h => by omega⟩
  · have hle' : bs.val.length ≤ UpCoreStatusHex.uri.MAX_AUTHORITY_LEN.val := by
      have : bs.length ≤ 128 := by omega
      simpa [Slice.length, h128] using this
    exact ⟨.Ok ⟨bs, ei, ver, res⟩, by simp [hle'], fun h => by omega, fun _ => rfl⟩

theorem UUriRef.authority_str_spec (v : UpCoreStatusHex.uri.UUriRef) :
    ∃ s, UpCoreStatusHex.uri.UUriRef.impl.authority_str v = ok s ∧
      ((toByteArray (absBytes v.authority_slice)).IsValidUTF8 → s = v.authority_slice) ∧
      (¬ (toByteArray (absBytes v.authority_slice)).IsValidUTF8 → s = toStr "") := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.authority_str
  obtain ⟨r, hr, hp⟩ := ok_of_spec (from_utf8_spec v.authority_slice)
  rw [hr, bind_ok]
  by_cases hv : (toByteArray (absBytes v.authority_slice)).IsValidUTF8
  · rw [ite_eq_left hv] at hp; subst hp
    exact ⟨v.authority_slice, rfl, fun _ => rfl, fun hn => absurd hv hn⟩
  · rw [ite_eq_right hv] at hp; subst hp
    exact ⟨toStr "", rfl, fun h => absurd h hv, fun _ => rfl⟩

theorem UUriRef.uentity_id_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.uentity_id v = ok v.entity_field.packed := rfl

theorem UUriRef.has_unnamed_authority_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.has_unnamed_authority v =
      ok (decide (v.authority_slice.length = 0)) := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.has_unnamed_authority core.slice.Slice.is_empty
  rfl

theorem UUriRef.is_wildcard_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.is_wildcard v =
      ok ((absUUriRef v).authorityName == UPProtocol.Basics.UUri.anyAuthority ||
          (absUUriRef v).typeId == UPProtocol.Basics.UUri.anyId ||
          (absUUriRef v).instanceId == UPProtocol.Basics.UUri.anyId ||
          (absUUriRef v).major == UPProtocol.Basics.UUri.anyVersion ||
          (absUUriRef v).resourceId == UPProtocol.Basics.UUri.anyId) := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.is_wildcard
  obtain ⟨b0, hb0, h0⟩ := ok_of_spec (UUriRef.has_wildcard_authority_spec v)
  obtain ⟨b1, hb1, h1⟩ := ok_of_spec (UUriRef.has_wildcard_entity_type_spec v)
  obtain ⟨b2, hb2, h2⟩ := ok_of_spec (UUriRef.has_wildcard_entity_instance_spec v)
  obtain ⟨b3, hb3, h3⟩ := ok_of_spec (UUriRef.has_wildcard_version_spec v)
  obtain ⟨b4, hb4, h4⟩ := ok_of_spec (UUriRef.has_wildcard_resource_id_spec v)
  rw [hb0, bind_ok, h0]
  cases ((absUUriRef v).authorityName == UPProtocol.Basics.UUri.anyAuthority)
  · simp only [Bool.false_eq_true, ↓reduceIte, Bool.false_or, hb1, bind_ok, h1]
    cases ((absUUriRef v).typeId == UPProtocol.Basics.UUri.anyId)
    · simp only [Bool.false_eq_true, ↓reduceIte, Bool.false_or, hb2, bind_ok, h2]
      cases ((absUUriRef v).instanceId == UPProtocol.Basics.UUri.anyId)
      · simp only [Bool.false_eq_true, ↓reduceIte, Bool.false_or, hb3, bind_ok, h3]
        cases ((absUUriRef v).major == UPProtocol.Basics.UUri.anyVersion)
        · simp only [Bool.false_eq_true, ↓reduceIte, Bool.false_or, hb4, h4]
        · simp
      · simp
    · simp
  · simp

theorem UUriRef.is_concrete_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.is_concrete v =
      ok (decide (absUUriRef v).concrete) := by
  unfold UpCoreStatusHex.uri.UUriRef.impl.is_concrete
  rw [UUriRef.is_wildcard_spec, bind_ok]
  unfold UPProtocol.Basics.UUri.concrete
  congr 1
  by_cases ha : (absUUriRef v).authorityName = UPProtocol.Basics.UUri.anyAuthority <;>
  by_cases ht : (absUUriRef v).typeId = UPProtocol.Basics.UUri.anyId <;>
  by_cases hi : (absUUriRef v).instanceId = UPProtocol.Basics.UUri.anyId <;>
  by_cases hm : (absUUriRef v).major = UPProtocol.Basics.UUri.anyVersion <;>
  by_cases hr : (absUUriRef v).resourceId = UPProtocol.Basics.UUri.anyId <;>
    simp [ha, ht, hi, hm, hr]

theorem UUriRef.resource_predicates_spec (v : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.UUriRef.impl.is_rpc_method v =
      ok (decide (1 ≤ v.resource_field.val ∧ v.resource_field.val ≤ 32767)) ∧
    UpCoreStatusHex.uri.UUriRef.impl.is_rpc_response v = ok (decide (v.resource_field.val = 0)) ∧
    UpCoreStatusHex.uri.UUriRef.impl.is_event v =
      ok (decide (32768 ≤ v.resource_field.val ∧ v.resource_field.val ≤ 65534)) ∧
    UpCoreStatusHex.uri.UUriRef.impl.is_notification_destination v =
      ok (decide (v.resource_field.val = 0)) := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · unfold UpCoreStatusHex.uri.UUriRef.impl.is_rpc_method
    by_cases h1 : 1#u16 ≤ v.resource_field <;> by_cases h2 : v.resource_field ≤ 32767#u16 <;>
      simp [h1, h2] <;> scalar_tac
  · unfold UpCoreStatusHex.uri.UUriRef.impl.is_rpc_response
    by_cases h0 : v.resource_field = 0#u16
    · simp [h0]
    · have h0' : v.resource_field.val ≠ 0 := fun h => h0 (UScalar.eq_of_val_eq h)
      simp [h0, h0']
  · unfold UpCoreStatusHex.uri.UUriRef.impl.is_event
    by_cases h1 : 32768#u16 ≤ v.resource_field <;> by_cases h2 : v.resource_field ≤ 65534#u16 <;>
      simp [h1, h2] <;> scalar_tac
  · unfold UpCoreStatusHex.uri.UUriRef.impl.is_notification_destination
    by_cases h0 : v.resource_field = 0#u16
    · simp [h0]
    · have h0' : v.resource_field.val ≠ 0 := fun h => h0 (UScalar.eq_of_val_eq h)
      simp [h0, h0']

theorem filter.UUriRef.checked_match_spec (p c : UpCoreStatusHex.uri.UUriRef) :
    UpCoreStatusHex.uri.filter.UUriRef.impl.checked_match p c ⦃ r =>
      match r with
      | .Ok b =>
        (absUUriRef p).wellFormed = true ∧ (absUUriRef c).wellFormed = true ∧
        (ViewWf p → ViewWf c → some b = (absUUriRef p).checkedMatch (absUUriRef c))
      | .Err _ =>
        ((absUUriRef p).wellFormed = false ∨ (absUUriRef c).wellFormed = false) ∧
        (absUUriRef p).checkedMatch (absUUriRef c) = none ⦄ := by
  unfold UpCoreStatusHex.uri.filter.UUriRef.impl.checked_match UPProtocol.Basics.UUri.checkedMatch
  step with UUriRef.validate_spec p as ⟨rp, _, hpi⟩
  cases rp with
  | Err e =>
    have hrp : (absUUriRef p).wellFormed = false := by
      rw [Bool.eq_false_iff]; intro h; cases hpi.mpr h
    simp [hrp]
  | Ok _ =>
    have hwf_p := hpi.mp rfl
    simp only
    step with UUriRef.validate_spec c as ⟨rc, _, hci⟩
    cases rc with
    | Err e =>
      have hrc : (absUUriRef c).wellFormed = false := by
        rw [Bool.eq_false_iff]; intro h; cases hci.mpr h
      simp [hrc]
    | Ok _ =>
      have hwf_c := hci.mp rfl
      simp only
      step with UUriRef.matches_spec p c as ⟨b, hb1, hb2⟩
      refine ⟨hwf_p, hwf_c, fun hwp hwc => ?_⟩
      rw [hb2 hwp hwc]
      simp [hwf_p, hwf_c]

end UpCoreUri
