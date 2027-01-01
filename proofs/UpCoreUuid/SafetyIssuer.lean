-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Issuer
import UpCoreTime
import UpCoreAttributes.Text
import UPProtocol.Spec.Safety.UUID

/-!
# `SafetyIdIssuer` refines `UPProtocol.Spec.Safety.UUID` and typed `UuidIssuer` helpers

Proves bit-for-bit refinement of `up_core::uuid::SafetySeed74` and
`up_core::uuid::SafetyIdIssuer` against `UPProtocol.Safety.{seedIssuer, carriedTime,
nonTimestamp, packId, countRefusal, generateId}`, plus typed `UuidIssuer::{last_issued_at,
issue_next, issue_from_bytes}` against `UpCoreUuid.issue_full_spec`.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid UpCoreTime

namespace UpCoreUuid.SafetyIssuer

/-- Well-formedness invariant on a 74-bit safety seed: `high_bits < 2^10`. -/
def SeedWf (s : uuid.safety.SafetySeed74) : Prop :=
  s.high_bits.val < 2 ^ 10

/-- Abstraction of a well-formed Rust `SafetySeed74` to `Fin (2 ^ 74)`. -/
def absSeed (s : uuid.safety.SafetySeed74) (h : SeedWf s) : Fin (2 ^ 74) :=
  ⟨s.high_bits.val * 2 ^ 64 + s.low_bits.val, by
    have hlo : s.low_bits.val < 2 ^ 64 := by scalar_tac
    unfold SeedWf at h
    omega⟩

/-- Well-formedness invariant on `SafetyIdIssuer`: seed fits 74 bits and `last_good_time < 2^48`. -/
def SafetyIssuerWf (g : uuid.safety.SafetyIdIssuer) : Prop :=
  g.seed_hi.val < 2 ^ 10 ∧ g.last_good_time.val < 2 ^ 48

/-- Abstraction of a well-formed Rust `SafetyIdIssuer` to `UPProtocol.Safety.SafetyIdIssuer`. -/
def absSafetyIssuer (g : uuid.safety.SafetyIdIssuer) (h : SafetyIssuerWf g) :
    UPProtocol.Safety.SafetyIdIssuer where
  route := g.route.val
  initSeed := ⟨g.seed_hi.val * 2 ^ 64 + g.seed_lo.val, by
    have hlo : g.seed_lo.val < 2 ^ 64 := by scalar_tac
    have hhi := h.1
    omega⟩
  lastGoodTime := ⟨g.last_good_time.val, h.2⟩
  seq64 := ⟨g.seq64.val, by scalar_tac⟩
  exhausted := g.exhausted
  refusals := ⟨g.refusals.val, by scalar_tac⟩

theorem rand_b_mask_spec : uuid.safety.RAND_B_MASK ⦃ m => m.val = 2 ^ 62 - 1 ⦄ := by
  unfold uuid.safety.RAND_B_MASK
  step*

theorem safety_seed_try_from_parts_spec (hi : U16) (lo : U64) :
    ∃ r, uuid.safety.SafetySeed74.impl.try_from_parts hi lo = ok r ∧
      (hi.val < 2 ^ 10 → ∃ s, r = some s ∧ SeedWf s ∧ s.high_bits = hi ∧ s.low_bits = lo) ∧
      (¬ hi.val < 2 ^ 10 → r = none) := by
  unfold uuid.safety.SafetySeed74.impl.try_from_parts uuid.safety.SEED_HIGH_MAX
  by_cases hle : hi ≤ 1023#u16
  · have hlt : hi.val < 2 ^ 10 := by
      have := (UScalar.le_equiv hi 1023#u16).mp hle
      have : (1023#u16).val = 1023 := rfl
      omega
    refine ⟨some ⟨hi, lo⟩, by simp [hle], fun _ => ⟨⟨hi, lo⟩, rfl, hlt, rfl, rfl⟩,
      fun h => absurd hlt h⟩
  · have hge : ¬ hi.val < 2 ^ 10 := by
      intro hlt; exact hle ((UScalar.le_equiv hi 1023#u16).mpr (by
        have : (1023#u16).val = 1023 := rfl; omega))
    refine ⟨none, by simp [hle], fun h => absurd h hge, fun _ => rfl⟩

private theorem list10 {α : Type} : ∀ (l : List α), l.length = 10 →
    ∃ a0 a1 a2 a3 a4 a5 a6 a7 a8 a9, l = [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9]
  | [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9], _ =>
      ⟨a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, rfl⟩

theorem safety_seed_from_be_bytes_spec (bytes : Array U8 10#usize) :
    uuid.safety.SafetySeed74.impl.from_be_bytes bytes ⦃ s =>
      SeedWf s ∧
      s.high_bits.val = (bytes.val[0]'(by simp)).val % 4 * 256 + (bytes.val[1]'(by simp)).val ∧
      s.low_bits.val = beVal ((absArr bytes).drop 2) ∧
      ∀ hwf : SeedWf s, (absSeed s hwf).val = beVal (absArr bytes) % 2 ^ 74 ⦄ := by
  obtain ⟨c0, c1, c2, c3, c4, c5, c6, c7, c8, c9, hbytes⟩ := list10 bytes.val (by simp)
  unfold uuid.safety.SafetySeed74.impl.from_be_bytes
  step*
  simp only [hbytes, List.getElem_cons_zero, List.getElem_cons_succ] at b0_post b1_post b2_post b3_post b4_post b5_post b6_post b7_post b8_post b9_post
  subst b0_post b1_post b2_post b3_post b4_post b5_post b6_post b7_post b8_post b9_post
  have hb0_mod : (b0 &&& 3#u8).val = b0.val % 4 := by
    rw [UScalar.val_and, show (3#u8).val = 2 ^ 2 - 1 by rfl, Nat.and_two_pow_sub_one_eq_mod]
  have hi_lt : (b0 &&& 3#u8).val < 4 := by rw [hb0_mod]; exact Nat.mod_lt _ (by positivity)
  have hb0_lt : b0.val < 256 := by scalar_tac
  have hb1_lt : b1.val < 256 := by scalar_tac
  have hi2_val : i2.val = b0.val % 4 * 256 := by
    rw [i2_post, i1_post, U8.cast_U16_val_eq, i_post, Nat.shiftLeft_eq, u16_size, hb0_mod]
    rw [Nat.mod_eq_of_lt (by omega)]
  have hhi_val : high_bits.val = b0.val % 4 * 256 + b1.val := by
    simp only [high_bits_post, UScalar.val_or, hi2_val, i3_post, U8.cast_U16_val_eq]
    rw [show b0.val % 4 * 256 = 2 ^ 8 * (b0.val % 4) by omega,
      ← Nat.two_pow_add_eq_or_of_lt hb1_lt]
  have hwf : SeedWf { high_bits, low_bits } := by unfold SeedWf; dsimp only; omega
  have hlo_val : low_bits.val = beVal ((absArr bytes).drop 2) := by
    have hlo_eq : low_bits.val =
        (core.num.U64.from_be_bytes (Array.make 8#usize [b2, b3, b4, b5, b6, b7, b8, b9] (by scalar_tac))).val :=
      congrArg BitVec.toNat low_bits_post
    rw [hlo_eq, from_be_bytes64_val]
    simp [beVal, absArr, hbytes, Array.make_val]
  have hlo_lt : beVal ((absArr bytes).drop 2) < 2 ^ 64 :=
    beVal_lt8 _ (by simp [absArr, hbytes])
  have hbe_split : beVal (absArr bytes) =
      (b0.val * 256 + b1.val) * 2 ^ 64 + beVal ((absArr bytes).drop 2) := by
    have h10 : absArr bytes =
        [UInt8.ofNat b0.val, UInt8.ofNat b1.val] ++ (absArr bytes).drop 2 := by
      simp [absArr, hbytes]
    conv_lhs => rw [h10]
    rw [beVal_append]
    have hlen8 : ((absArr bytes).drop 2).length = 8 := by simp [absArr, hbytes]
    rw [hlen8, show (256 : Nat) ^ 8 = 2 ^ 64 by norm_num]
    have hpair : beVal [UInt8.ofNat b0.val, UInt8.ofNat b1.val] = b0.val * 256 + b1.val := by
      simp only [beVal, List.reverse_cons, List.reverse_nil, List.nil_append, List.cons_append,
        leVal, UInt8.toNat_ofNat', Nat.mod_eq_of_lt hb0_lt, Nat.mod_eq_of_lt hb1_lt]
      omega
    rw [hpair]
  refine ⟨hwf, ?_, hlo_val, ?_⟩
  · simpa [hbytes] using hhi_val
  · intro hwf'
    simp only [absSeed, hhi_val, hlo_val, hbe_split]
    have hdiv : b0.val = 4 * (b0.val / 4) + b0.val % 4 := (Nat.div_add_mod b0.val 4).symm
    have h274 : (2 : Nat) ^ 74 = 4 * 256 * 2 ^ 64 := by norm_num
    have h74 : (b0.val * 256 + b1.val) * 2 ^ 64 + beVal ((absArr bytes).drop 2) =
        2 ^ 74 * (b0.val / 4) +
          ((b0.val % 4 * 256 + b1.val) * 2 ^ 64 + beVal ((absArr bytes).drop 2)) := by
      omega
    have hlt74 : (b0.val % 4 * 256 + b1.val) * 2 ^ 64 + beVal ((absArr bytes).drop 2) < 2 ^ 74 := by
      omega
    rw [h74, Nat.mul_add_mod, Nat.mod_eq_of_lt hlt74]

private theorem to_be_bytes16_val (v : U16) :
    (core.num.U16.to_be_bytes v).val.map (fun x => UInt8.ofNat x.val) = (leBytes 2 v.val).reverse := by
  simp only [core.num.U16.to_be_bytes, Array.from_val, List.map_map, BitVec.toBEBytes,
    List.map_reverse]
  congr 1
  exact toLEBytes_leBytes 2 16 v.bv rfl

private theorem list2_eq {α : Type} : ∀ (l : List α), l.length = 2 →
    ∃ a b, l = [a, b]
  | [a, b], _ => ⟨a, b, rfl⟩

private theorem u16_to_be_bytes_inj {a b : U16}
    (h : (core.num.U16.to_be_bytes a).val = (core.num.U16.to_be_bytes b).val) : a = b := by
  have hm := congrArg (fun l => leVal (l.map (fun x : U8 => UInt8.ofNat x.val)).reverse) h
  rw [to_be_bytes16_val, to_be_bytes16_val, List.reverse_reverse, List.reverse_reverse,
    leVal_leBytes, leVal_leBytes] at hm
  have ha : a.val < 256 ^ 2 := by have := a.hBounds; simp only [UScalarTy.U16_numBits_eq] at this; omega
  have hb : b.val < 256 ^ 2 := by have := b.hBounds; simp only [UScalarTy.U16_numBits_eq] at this; omega
  rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb] at hm
  exact UScalar.eq_of_val_eq hm

private theorem u64_to_be_bytes_inj {a b : U64}
    (h : (core.num.U64.to_be_bytes a).val = (core.num.U64.to_be_bytes b).val) : a = b := by
  have hm := congrArg (fun l => leVal (l.map (fun x : U8 => UInt8.ofNat x.val)).reverse) h
  rw [to_be_bytes64_val, to_be_bytes64_val, List.reverse_reverse, List.reverse_reverse,
    leVal_leBytes, leVal_leBytes] at hm
  have ha : a.val < 256 ^ 8 := by have := a.hBounds; simp only [UScalarTy.U64_numBits_eq] at this; omega
  have hb : b.val < 256 ^ 8 := by have := b.hBounds; simp only [UScalarTy.U64_numBits_eq] at this; omega
  rw [Nat.mod_eq_of_lt ha, Nat.mod_eq_of_lt hb] at hm
  exact UScalar.eq_of_val_eq hm

/-- `SafetySeed74::to_be_bytes` succeeds unconditionally and yields the concatenation of
`high_bits.to_be_bytes()` and `low_bits.to_be_bytes()`. -/
theorem safety_seed_to_be_bytes_spec (s : uuid.safety.SafetySeed74) :
    ∃ r, uuid.safety.SafetySeed74.impl.to_be_bytes s = ok r ∧
      r.val = (core.num.U16.to_be_bytes s.high_bits).val ++ (core.num.U64.to_be_bytes s.low_bits).val := by
  unfold uuid.safety.SafetySeed74.impl.to_be_bytes
  obtain ⟨h0, h1, hhi⟩ := list2_eq (core.num.U16.to_be_bytes s.high_bits).val (by simp)
  obtain ⟨l0, l1, l2, l3, l4, l5, l6, l7, hlo⟩ :=
    list8 (core.num.U64.to_be_bytes s.low_bits).val (by simp)
  refine ⟨Array.make 10#usize [h0, h1, l0, l1, l2, l3, l4, l5, l6, l7], ?_, ?_⟩
  · simp [lift, Array.index_usize, hhi, hlo]
  · simp [Array.make, hhi, hlo]

/-- `SafetySeed74::ct_eq` compares both seeds in branchless scalar form and agrees with structural
equality. -/
theorem safety_seed_ct_eq_spec (a b : uuid.safety.SafetySeed74) :
    ∃ r, uuid.safety.SafetySeed74.impl.ct_eq a b = ok r ∧ (r = true ↔ a = b) := by
  unfold uuid.safety.SafetySeed74.impl.ct_eq
  simp only [lift, bind_ok]
  refine ⟨_, rfl, ?_⟩
  rw [decide_eq_true_iff]
  constructor
  · intro h
    have ⟨h1, h2⟩ := BitVec.or_eq_zero_iff.mp (congrArg UScalar.bv h)
    have hhi_bv : (a.high_bits ^^^ b.high_bits).bv = 0#16 := by
      apply BitVec.eq_of_toNat_eq
      have hv : (BitVec.setWidth 64 (a.high_bits ^^^ b.high_bits).bv).toNat = 0 :=
        congrArg BitVec.toNat h1
      rw [BitVec.toNat_setWidth] at hv
      have hlt : (a.high_bits ^^^ b.high_bits).bv.toNat < 2 ^ 64 :=
        Nat.lt_trans (a.high_bits ^^^ b.high_bits).bv.isLt (by decide)
      rw [Nat.mod_eq_of_lt hlt] at hv
      simpa using hv
    have hhi : a.high_bits = b.high_bits := by
      have := BitVec.xor_eq_zero_iff.mp hhi_bv
      cases a; cases b; simp only at this ⊢
      cases ‹U16›; cases ‹U16›; cases this; rfl
    have hlo : a.low_bits = b.low_bits := by
      have := BitVec.xor_eq_zero_iff.mp h2
      cases a; cases b; simp only at this ⊢
      cases ‹U64›; cases ‹U64›; cases this; rfl
    cases a; cases b; simp only at hhi hlo; subst hhi hlo; rfl
  · rintro rfl
    apply UScalar.eq_of_val_eq
    have h1 : (a.high_bits ^^^ a.high_bits) = 0#u16 := by
      cases a.high_bits with | mk bv => exact congrArg UScalar.mk BitVec.xor_self
    have h2 : (a.low_bits ^^^ a.low_bits) = 0#u64 := by
      cases a.low_bits with | mk bv => exact congrArg UScalar.mk BitVec.xor_self
    rw [h1, h2]
    rfl

/-- `SafetySeed74::clear` zeroes both halves of the seed in place. -/
theorem safety_seed_clear_spec (s : uuid.safety.SafetySeed74) :
    ∃ s', uuid.safety.SafetySeed74.impl.clear s = ok s' ∧
      s' = ⟨0#u16, 0#u64⟩ ∧ ∃ hwf : SeedWf s', (absSeed s' hwf).val = 0 := by
  have hwf : SeedWf ⟨0#u16, 0#u64⟩ := by unfold SeedWf; simp
  refine ⟨⟨0#u16, 0#u64⟩, ?_, rfl, hwf, by simp [absSeed]⟩
  simp [uuid.safety.SafetySeed74.impl.clear]

/-- Clearing scrubs the route and all issuance data, and latches exhaustion. -/
theorem safety_issuer_clear_spec (g : uuid.safety.SafetyIdIssuer) :
    ∃ g', uuid.safety.SafetyIdIssuer.impl.clear g = ok g' ∧
      g' = { seed_lo := 0#u64, last_good_time := time.EpochMs.impl.ZERO, seq64 := 0#u64,
             refusals := 0#u64, route := 0#u32, seed_hi := 0#u16, exhausted := true } ∧
      ∃ hwf : SafetyIssuerWf g',
        absSafetyIssuer g' hwf =
          { route := 0, initSeed := 0, lastGoodTime := 0, seq64 := 0, exhausted := true,
            refusals := 0 } := by
  let z : uuid.safety.SafetyIdIssuer :=
    { seed_lo := 0#u64, last_good_time := time.EpochMs.impl.ZERO, seq64 := 0#u64,
      refusals := 0#u64, route := 0#u32, seed_hi := 0#u16, exhausted := true }
  have hwf : SafetyIssuerWf z := by
    unfold SafetyIssuerWf; simp [z, time.EpochMs.impl.ZERO]
  refine ⟨z, ?_, rfl, hwf, ?_⟩
  · simp [z, uuid.safety.SafetyIdIssuer.impl.clear]
  · simp [z, absSafetyIssuer, time.EpochMs.impl.ZERO]

/-- Clearing is idempotent. Any clock reading is refused and leaves exhaustion latched. -/
theorem safety_issuer_clear_terminal (g : uuid.safety.SafetyIdIssuer) (wall : Option time.EpochMs) :
    ∃ cleared, uuid.safety.SafetyIdIssuer.impl.clear g = ok cleared ∧
      cleared.exhausted = true ∧ uuid.safety.SafetyIdIssuer.impl.clear cleared = ok cleared ∧
      ∃ refused, uuid.safety.SafetyIdIssuer.impl.next_id cleared wall =
        ok (.Err .PeriodExhausted, refused) ∧ refused.exhausted = true ∧
        uuid.safety.SafetyIdIssuer.impl.clear refused = ok cleared := by
  obtain ⟨cleared, hc, hz, _⟩ := safety_issuer_clear_spec g
  refine ⟨cleared, hc, ?_, ?_,
    { cleared with refusals := core.num.U64.saturating_add cleared.refusals 1#u64 }, ?_, ?_, ?_⟩
  all_goals simp [hz, uuid.safety.SafetyIdIssuer.impl.clear, uuid.safety.SafetyIdIssuer.impl.next_id,
    lift]

/-- `SafetyIdIssuer::seed` refines `UPProtocol.Safety.seedIssuer`. -/
theorem safety_issuer_seed_refines (route : U32) (seed : uuid.safety.SafetySeed74)
    (hseed : SeedWf seed) (setup_time : time.EpochMs) :
    ∃ r, uuid.safety.SafetyIdIssuer.impl.seed route seed setup_time = ok r ∧
      (∀ (hlt : setup_time.val < 2 ^ 48),
        ∃ g, r = .Ok g ∧ ∃ (hwf : SafetyIssuerWf g),
          absSafetyIssuer g hwf =
            UPProtocol.Safety.seedIssuer route.val (absSeed seed hseed) ⟨setup_time.val, hlt⟩) ∧
      (¬ setup_time.val < 2 ^ 48 → r = .Err .OutOfRange) := by
  unfold uuid.safety.SafetyIdIssuer.impl.seed time.EpochMs.impl.as_millis
  obtain ⟨lim, hlim, hlimv⟩ := ok_of_spec unix_ms_limit_spec
  obtain ⟨_, hclear, _⟩ := safety_seed_clear_spec seed
  rw [bind_ok, hlim, bind_ok]
  by_cases hge : setup_time ≥ lim
  · have hnot : ¬ setup_time.val < 2 ^ 48 := by
      have := (UScalar.le_equiv lim setup_time).mp hge; omega
    exact ⟨.Err .OutOfRange, by simp [hge, hclear], fun h => absurd h hnot, fun _ => rfl⟩
  · have hlt : setup_time.val < 2 ^ 48 := by
      by_contra hn; exact hge ((UScalar.le_equiv lim setup_time).mpr (by omega))
    let g : uuid.safety.SafetyIdIssuer :=
      { seed_lo := seed.low_bits, last_good_time := setup_time, seq64 := 0#u64,
        refusals := 0#u64, route := route, seed_hi := seed.high_bits, exhausted := false }
    have hwf : SafetyIssuerWf g := ⟨hseed, hlt⟩
    refine ⟨.Ok g, by simp [hge, hclear, g], ?_, fun hn => absurd hlt hn⟩
    intro hlt'
    refine ⟨g, rfl, hwf, ?_⟩
    simp [absSafetyIssuer, absSeed, UPProtocol.Safety.seedIssuer, g]

/-- `SafetyIdIssuer::carried_time` refines `UPProtocol.Safety.SafetyIdIssuer.carriedTime`. -/
theorem safety_issuer_carried_time_spec (g : uuid.safety.SafetyIdIssuer)
    (hwf : SafetyIssuerWf g) (wall : Option time.EpochMs) :
    uuid.safety.SafetyIdIssuer.impl.carried_time g wall ⦃ t =>
      t.val = ((absSafetyIssuer g hwf).carriedTime (wall.map UScalar.val)).val ∧
      t.val < 2 ^ 48 ⦄ := by
  unfold uuid.safety.SafetyIdIssuer.impl.carried_time
  cases wall with
  | none =>
    simp only [WP.spec_ok, Option.map_none, UPProtocol.Safety.SafetyIdIssuer.carriedTime,
      absSafetyIssuer]
    exact ⟨trivial, hwf.2⟩
  | some ms =>
    obtain ⟨lim, hlim, hlimv⟩ := ok_of_spec unix_ms_limit_spec
    simp only [time.EpochMs.impl.as_millis, bind_ok, hlim]
    by_cases hlt : ms < lim
    · have hltv : ms.val < 2 ^ 48 := by have := (UScalar.lt_equiv ms lim).mp hlt; omega
      simp only [hlt, ↓reduceIte, WP.spec_ok, Option.map_some,
        UPProtocol.Safety.SafetyIdIssuer.carriedTime, hltv, ↓reduceDIte]
      exact ⟨trivial, trivial⟩
    · have hgev : ¬ ms.val < 2 ^ 48 := by
        intro h; exact hlt ((UScalar.lt_equiv ms lim).mpr (by omega))
      simp only [hlt, ↓reduceIte, WP.spec_ok, Option.map_some,
        UPProtocol.Safety.SafetyIdIssuer.carriedTime, hgev, ↓reduceDIte, absSafetyIssuer]
      exact ⟨trivial, hwf.2⟩

/-- `SafetyIdIssuer::next_id` refines `UPProtocol.Safety.generateId` bit-for-bit across
normal issuance, unreadable/out-of-range clock fallback, backward good readings, period
exhaustion latching at `2^64 - 1`, and saturating refusal counting. -/
theorem safety_issuer_next_id_refines (g : uuid.safety.SafetyIdIssuer)
    (hwf : SafetyIssuerWf g) (wall : Option time.EpochMs) :
    uuid.safety.SafetyIdIssuer.impl.next_id g wall ⦃ p =>
      ∃ (hwf' : SafetyIssuerWf p.2),
        let specStep := UPProtocol.Safety.generateId (absSafetyIssuer g hwf) (wall.map UScalar.val)
        absSafetyIssuer p.2 hwf' = specStep.1 ∧
        match p.1 with
        | .Ok id =>
          ∃ inp, specStep.2 = .issued (absUuid id) inp ∧ (absUuid id).isV7 = true
        | .Err .PeriodExhausted =>
          specStep.2 = .refused .periodExhausted ⦄ := by
  unfold uuid.safety.SafetyIdIssuer.impl.next_id
  cases hexh : g.exhausted with
  | true =>
    simp only [↓reduceIte, lift, bind_ok, WP.spec_ok]
    refine ⟨hwf, ?_, ?_⟩
    · unfold UPProtocol.Safety.generateId UPProtocol.Safety.SafetyIdIssuer.countRefusal
      simp only [absSafetyIssuer, hexh, ↓reduceIte]
      have hsat := val_sat_add g.refusals 1#u64
      have hmax : U64.max = 2 ^ 64 - 1 := by rw [U64.max_eq]; norm_num
      have h1 : (1#u64).val = 1 := rfl
      have hr_lt : g.refusals.val < 2 ^ 64 := by scalar_tac
      by_cases hlt : g.refusals.val + 1 < 2 ^ 64
      · simp only [hlt, ↓reduceDIte]
        congr 1
        apply Fin.ext
        simp only [hsat, hmax, h1]; omega
      · simp only [hlt, ↓reduceDIte]
        congr 1
        apply Fin.ext
        simp only [hsat, hmax, h1]; omega
    · simp [UPProtocol.Safety.generateId, absSafetyIssuer, hexh]
  | false =>
    simp only [Bool.false_eq_true, ↓reduceIte]
    step with safety_issuer_carried_time_spec g hwf wall as ⟨carried, hct_eq, hct_lt⟩
    simp only [lift, bind_ok]
    step as ⟨i1, hi1, _⟩
    step as ⟨i2, hi2, _⟩
    step with rand_b_mask_spec as ⟨i3, hi3⟩
    simp only [bind_ok, time.EpochMs.impl.as_millis]
    step as ⟨i5, hi5, _⟩
    step as ⟨i7, hi7, _⟩
    step with from_words_spec as ⟨id, hid⟩
    have hhi := hwf.1
    have hlo_lt : g.seed_lo.val < 2 ^ 64 := by scalar_tac
    have hseq_lt : g.seq64.val < 2 ^ 64 := by scalar_tac
    set mixed : U64 := g.seq64 ^^^ g.seed_lo
    have hmix_val : mixed.val = g.seq64.val ^^^ g.seed_lo.val := UScalar.val_xor g.seq64 g.seed_lo
    have hmix_lt : mixed.val < 2 ^ 64 := by scalar_tac
    have hi1_val : i1.val = g.seed_hi.val * 4 := by
      rw [hi1, Nat.shiftLeft_eq, U16.cast_U64_val_eq, u64_size]
      rw [Nat.mod_eq_of_lt (by omega)]
    have hi2_val : i2.val = mixed.val / 2 ^ 62 := by
      rw [hi2, Nat.shiftRight_eq_div_pow]
    have hi2_lt : i2.val < 4 := by rw [hi2_val]; omega
    have hra_val : (i1 ||| i2).val = g.seed_hi.val * 4 + mixed.val / 2 ^ 62 := by
      rw [UScalar.val_or, hi1_val, hi2_val, show g.seed_hi.val * 4 = 2 ^ 2 * g.seed_hi.val by ring,
        ← Nat.two_pow_add_eq_or_of_lt (by omega)]
    have hra_lt : (i1 ||| i2).val < 4096 := by rw [hra_val]; omega
    have hrb_val : (mixed &&& i3).val = mixed.val % 2 ^ 62 := by
      rw [UScalar.val_and, hi3, Nat.and_two_pow_sub_one_eq_mod]
    have hrb_lt : (mixed &&& i3).val < 2 ^ 62 := by rw [hrb_val]; exact Nat.mod_lt _ (by positivity)
    have hi5_val : i5.val = carried.val * 2 ^ 16 := by
      rw [hi5, Nat.shiftLeft_eq, u64_size, Nat.mod_eq_of_lt (by omega)]
    have hi7_val : i7.val = 2 ^ 63 := by
      rw [hi7, Nat.shiftLeft_eq, u64_size]; norm_num
    have hid_spec : absUuid id = UPProtocol.Safety.packId
        ((absSafetyIssuer g hwf).carriedTime (wall.map UScalar.val))
        (UPProtocol.Safety.nonTimestamp (absSafetyIssuer g hwf).initSeed
          (absSafetyIssuer g hwf).seq64) := by
      rw [hid]
      unfold UPProtocol.Safety.packId UPProtocol.Safety.nonTimestamp V7.pack absWords
      simp only [UUID.mk.injEq]
      have hdiv64 : (g.seed_hi.val * 2 ^ 64 + g.seed_lo.val) / 2 ^ 64 = g.seed_hi.val := by omega
      have hmod64 : (g.seed_hi.val * 2 ^ 64 + g.seed_lo.val) % 2 ^ 64 = g.seed_lo.val := by omega
      have hnt : g.seed_hi.val * 2 ^ 64 + (g.seq64.val ^^^ g.seed_lo.val) =
          g.seed_hi.val * 2 ^ 64 + mixed.val := by rw [hmix_val]
      have hra_spec : (g.seed_hi.val * 2 ^ 64 + mixed.val) / 2 ^ 62 = (i1 ||| i2).val := by
        rw [hra_val]; omega
      have hrb_spec : (g.seed_hi.val * 2 ^ 64 + mixed.val) % 2 ^ 62 = (mixed &&& i3).val := by
        rw [hrb_val, show g.seed_hi.val * 2 ^ 64 + mixed.val = 2 ^ 62 * (g.seed_hi.val * 4) + mixed.val by omega,
          Nat.mul_add_mod]
      have hra_lt' : (i1.val ||| i2.val) < 4096 := by rw [← UScalar.val_or]; exact hra_lt
      have hrb_lt' : (mixed.val &&& i3.val) < 2 ^ 62 := by rw [← UScalar.val_and]; exact hrb_lt
      constructor
      · apply Fin.ext
        rw [Fin.val_ofNat, ← hct_eq]
        simp only [Fin.val_ofNat, absSafetyIssuer, UScalar.val_or, hi5_val,
          show (28672#u64).val = 28672 from rfl, hdiv64, hmod64, hnt, hra_spec]
        rw [Nat.mod_eq_of_lt hra_lt']
        have e1 : carried.val * 2 ^ 16 ||| 28672 = 2 ^ 16 * carried.val + 28672 := by
          rw [Nat.mul_comm, ← Nat.two_pow_add_eq_or_of_lt (by norm_num)]
        rw [e1]
        have e2 : (2 ^ 16 * carried.val + 28672) ||| (i1.val ||| i2.val) =
            2 ^ 12 * (16 * carried.val + 7) + (i1.val ||| i2.val) := by
          rw [show 2 ^ 16 * carried.val + 28672 = 2 ^ 12 * (16 * carried.val + 7) by ring,
            ← Nat.two_pow_add_eq_or_of_lt hra_lt']
        rw [e2, Nat.mod_eq_of_lt (by omega)]
        omega
      · apply Fin.ext
        simp only [Fin.val_ofNat, absSafetyIssuer, UScalar.val_or, hi7_val, hdiv64, hmod64, hnt,
          hrb_spec, UScalar.val_and]
        rw [Nat.mod_eq_of_lt hrb_lt']
        have e3 : 2 ^ 63 ||| (mixed.val &&& i3.val) = 2 ^ 63 + (mixed.val &&& i3.val) := by
          have := Nat.two_pow_add_eq_or_of_lt (a := 1) (show (mixed.val &&& i3.val) < 2 ^ 63 by omega)
          simpa using this.symm
        rw [e3, Nat.mod_eq_of_lt (by omega)]
        omega
    have hid_v7 : (absUuid id).isV7 = true := by
      rw [hid_spec]
      unfold UPProtocol.Safety.packId
      have hv7 : ∀ x : V7, x.pack.isV7 = true := fun x => by
        have h1 := x.unixMs.isLt
        have h2 := x.randA.isLt
        have h3 := x.randB.isLt
        simp only [UUID.isV7, UUID.version, UUID.variant, V7.pack, Fin.val_ofNat,
          Bool.and_eq_true, beq_iff_eq]
        omega
      exact hv7 _
    have hadd := U64.checked_add_bv_spec g.seq64 1#u64
    have hmax : U64.max = 2 ^ 64 - 1 := by rw [U64.max_eq]; norm_num
    have h1 : (1#u64).val = 1 := rfl
    cases ho : U64.checked_add g.seq64 1#u64 with
    | none =>
      rw [ho] at hadd
      have hge : ¬ g.seq64.val + 1 < 2 ^ 64 := by omega
      simp only [WP.spec_ok]
      refine ⟨⟨hhi, hct_lt⟩, ?_, ?_⟩
      · unfold UPProtocol.Safety.generateId
        simp only [absSafetyIssuer, hexh, Bool.false_eq_true, ↓reduceIte, hge, ↓reduceDIte]
        congr 1
        apply Fin.ext
        exact hct_eq
      · unfold UPProtocol.Safety.generateId
        simp only [absSafetyIssuer, hexh, Bool.false_eq_true, ↓reduceIte, hge, ↓reduceDIte]
        exact ⟨_, congrArg (fun u => UPProtocol.Safety.IdOutcome.issued u _) hid_spec.symm, hid_v7⟩
    | some next_seq =>
      rw [ho] at hadd
      obtain ⟨_, hns_val, _⟩ := hadd
      have hlt : g.seq64.val + 1 < 2 ^ 64 := by omega
      simp only [WP.spec_ok]
      refine ⟨⟨hhi, hct_lt⟩, ?_, ?_⟩
      · unfold UPProtocol.Safety.generateId
        simp only [absSafetyIssuer, hexh, Bool.false_eq_true, ↓reduceIte, hlt, ↓reduceDIte]
        congr 1
        · apply Fin.ext; exact hct_eq
        · apply Fin.ext; exact hns_val
      · unfold UPProtocol.Safety.generateId
        simp only [absSafetyIssuer, hexh, Bool.false_eq_true, ↓reduceIte, hlt, ↓reduceDIte]
        exact ⟨_, congrArg (fun u => UPProtocol.Safety.IdOutcome.issued u _) hid_spec.symm, hid_v7⟩

/-- `UuidIssuer::issue_next` delegates to `UuidIssuer::issue` at the issuer's current revision,
matching `UPProtocol.Basics.issue?` and `commit`. -/
theorem uuid_issuer_issue_next_refines (s : uuid.issuer.UuidIssuer) (log : History)
    (hs : Represents s log) (now : time.EpochMs) (entropy : time.Entropy62) :
    uuid.issuer.UuidIssuer.impl.issue_next s now entropy ⦃ p =>
      (match p.1 with
      | .Ok u => ∃ x, issue? log s.issued_count.val now.val entropy.val = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log s.issued_count.val now.val entropy.val)
      | .Err _ => p.2 = s ∧
          (issue? log s.issued_count.val now.val entropy.val = none ∨ s.issued_count.val = 2 ^ 64 - 1)) ∧
      errValue p.1 = issueError log s.issued_count.val now.val entropy.val ⦄ := by
  unfold uuid.issuer.UuidIssuer.impl.issue_next time.EpochMs.impl.as_millis time.Entropy62.impl.as_u64
  simp only [bind_ok]
  exact issue_full_spec s log hs s.issued_count now entropy

/-- `UuidIssuer::issue_from_bytes` masks 8 raw bytes to the exact 62-bit big-endian entropy value
and delegates to `issue_next`, preserving both the issued UUID/state and exact refusal reason. -/
theorem uuid_issuer_issue_from_bytes_refines (s : uuid.issuer.UuidIssuer) (log : History)
    (hs : Represents s log) (now : time.EpochMs) (entropy_bytes : Array U8 8#usize) :
    uuid.issuer.UuidIssuer.impl.issue_from_bytes s now entropy_bytes ⦃ p =>
      let e := beVal (absArr entropy_bytes) % 2 ^ 62
      (match p.1 with
      | .Ok u => ∃ x, issue? log s.issued_count.val now.val e = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log s.issued_count.val now.val e)
      | .Err _ => p.2 = s ∧
          (issue? log s.issued_count.val now.val e = none ∨ s.issued_count.val = 2 ^ 64 - 1)) ∧
      errValue p.1 = issueError log s.issued_count.val now.val e ⦄ := by
  unfold uuid.issuer.UuidIssuer.impl.issue_from_bytes
  step with entropy62_from_be_bytes_spec entropy_bytes as ⟨e, he_eq, _⟩
  step with uuid_issuer_issue_next_refines s log hs now e as ⟨p, hp, herr⟩
  simpa only [he_eq] using And.intro hp herr

/-! ## Accessors and refusal conversions for `SafetySeed74`, `SafetyIdRefusal`, and `SafetyIdIssuer` -/

theorem safety_seed_accessors_spec (s : uuid.safety.SafetySeed74) :
    uuid.safety.SafetySeed74.impl.high_bits s = ok s.high_bits ∧
    uuid.safety.SafetySeed74.impl.low_bits s = ok s.low_bits :=
  ⟨rfl, rfl⟩

theorem safety_refusal_codes_spec (r : uuid.safety.SafetyIdRefusal) :
    uuid.safety.SafetyIdRefusal.impl.refusal_code r = ok status.RefusalCode.impl.RESOURCE_EXHAUSTED ∧
    uuid.safety.SafetyIdRefusal.impl.to_status_code r = ok ⟨8#i32⟩ := by
  refine ⟨rfl, ?_⟩
  simp [uuid.safety.SafetyIdRefusal.impl.to_status_code,
    uuid.safety.SafetyIdRefusal.impl.refusal_code, status.RefusalCode.impl.to_status_code,
    status.RefusalCode.impl.RESOURCE_EXHAUSTED, status.UStatusCode.impl.from_code,
    status.UCode.impl.to_i32]

theorem safety_issuer_accessors_spec (g : uuid.safety.SafetyIdIssuer) :
    uuid.safety.SafetyIdIssuer.impl.route g = ok g.route ∧
    uuid.safety.SafetyIdIssuer.impl.last_good_time g = ok g.last_good_time ∧
    uuid.safety.SafetyIdIssuer.impl.sequence g = ok g.seq64 ∧
    uuid.safety.SafetyIdIssuer.impl.is_exhausted g = ok g.exhausted ∧
    uuid.safety.SafetyIdIssuer.impl.refusals g = ok g.refusals :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem safety_refusal_clone_spec (r : uuid.safety.SafetyIdRefusal) :
    uuid.safety.SafetyIdRefusal.Insts.CoreCloneClone.clone r = ok r := rfl

/-! ## Concrete non-vacuity witnesses for `SafetySeed74`, `SafetyIdIssuer`, and `UuidIssuer` -/

namespace Witness

def sampleSeed : uuid.safety.SafetySeed74 := ⟨0x02AB#u16, 0x0123456789ABCDEF#u64⟩
theorem sampleSeed_wf : SeedWf sampleSeed := by unfold SeedWf sampleSeed; decide

def sampleSeedBytes : Array U8 10#usize :=
  Array.make 10#usize [0xFE#u8, 0xAB#u8, 0x01#u8, 0x23#u8, 0x45#u8, 0x67#u8, 0x89#u8, 0xAB#u8, 0xCD#u8, 0xEF#u8]

def sampleEntropyBytes : Array U8 8#usize :=
  Array.make 8#usize [0xC1#u8, 0x02#u8, 0x03#u8, 0x04#u8, 0x05#u8, 0x06#u8, 0x07#u8, 0x08#u8]

def sampleSafetyIssuer : uuid.safety.SafetyIdIssuer :=
  { seed_lo := sampleSeed.low_bits, last_good_time := 1000#u64, seq64 := 0#u64,
    refusals := 0#u64, route := 7#u32, seed_hi := sampleSeed.high_bits, exhausted := false }

theorem sampleSafetyIssuer_wf : SafetyIssuerWf sampleSafetyIssuer := by
  unfold SafetyIssuerWf sampleSafetyIssuer sampleSeed
  decide

def exhaustedSafetyIssuer : uuid.safety.SafetyIdIssuer :=
  { sampleSafetyIssuer with exhausted := true }

theorem exhaustedSafetyIssuer_wf : SafetyIssuerWf exhaustedSafetyIssuer := sampleSafetyIssuer_wf

def emptyUuidIssuer : uuid.issuer.UuidIssuer := ⟨none, 0#u64⟩
theorem emptyUuidIssuer_rep : Represents emptyUuidIssuer [] := by simp [Represents, emptyUuidIssuer]

theorem rand_b_mask_spec_w : type_of% rand_b_mask_spec := rand_b_mask_spec

theorem safety_seed_try_from_parts_spec_w :
    type_of% (safety_seed_try_from_parts_spec 0x02AB#u16 0x0123456789ABCDEF#u64) :=
  safety_seed_try_from_parts_spec 0x02AB#u16 0x0123456789ABCDEF#u64

theorem safety_seed_from_be_bytes_spec_w :
    type_of% (safety_seed_from_be_bytes_spec sampleSeedBytes) :=
  safety_seed_from_be_bytes_spec sampleSeedBytes

theorem safety_seed_to_be_bytes_spec_w :
    type_of% (safety_seed_to_be_bytes_spec sampleSeed) :=
  safety_seed_to_be_bytes_spec sampleSeed

theorem safety_seed_ct_eq_spec_w :
    type_of% (safety_seed_ct_eq_spec sampleSeed sampleSeed) :=
  safety_seed_ct_eq_spec sampleSeed sampleSeed

theorem safety_seed_clear_spec_w :
    type_of% (safety_seed_clear_spec sampleSeed) :=
  safety_seed_clear_spec sampleSeed

theorem safety_issuer_clear_spec_w :
    type_of% (safety_issuer_clear_spec sampleSafetyIssuer) :=
  safety_issuer_clear_spec sampleSafetyIssuer

theorem safety_issuer_clear_terminal_w :
    type_of% (safety_issuer_clear_terminal sampleSafetyIssuer (some 1500#u64)) :=
  safety_issuer_clear_terminal sampleSafetyIssuer (some 1500#u64)

theorem safety_issuer_seed_refines_w :
    type_of% (safety_issuer_seed_refines 7#u32 sampleSeed sampleSeed_wf 1000#u64) :=
  safety_issuer_seed_refines 7#u32 sampleSeed sampleSeed_wf 1000#u64

theorem safety_issuer_carried_time_spec_w :
    type_of% (safety_issuer_carried_time_spec sampleSafetyIssuer sampleSafetyIssuer_wf (some 1500#u64)) :=
  safety_issuer_carried_time_spec sampleSafetyIssuer sampleSafetyIssuer_wf (some 1500#u64)

theorem safety_issuer_next_id_refines_live_w :
    type_of% (safety_issuer_next_id_refines sampleSafetyIssuer sampleSafetyIssuer_wf (some 1500#u64)) :=
  safety_issuer_next_id_refines sampleSafetyIssuer sampleSafetyIssuer_wf (some 1500#u64)

theorem safety_issuer_next_id_refines_exhausted_w :
    type_of% (safety_issuer_next_id_refines exhaustedSafetyIssuer exhaustedSafetyIssuer_wf none) :=
  safety_issuer_next_id_refines exhaustedSafetyIssuer exhaustedSafetyIssuer_wf none

theorem uuid_issuer_issue_next_refines_w :
    type_of% (uuid_issuer_issue_next_refines emptyUuidIssuer [] emptyUuidIssuer_rep 1000#u64 42#u64) :=
  uuid_issuer_issue_next_refines emptyUuidIssuer [] emptyUuidIssuer_rep 1000#u64 42#u64

theorem uuid_issuer_issue_from_bytes_refines_w :
    type_of% (uuid_issuer_issue_from_bytes_refines emptyUuidIssuer [] emptyUuidIssuer_rep 1000#u64 sampleEntropyBytes) :=
  uuid_issuer_issue_from_bytes_refines emptyUuidIssuer [] emptyUuidIssuer_rep 1000#u64 sampleEntropyBytes

theorem safety_seed_accessors_spec_w : type_of% (safety_seed_accessors_spec sampleSeed) :=
  safety_seed_accessors_spec sampleSeed

theorem safety_refusal_codes_spec_w :
    type_of% (safety_refusal_codes_spec .PeriodExhausted) :=
  safety_refusal_codes_spec .PeriodExhausted

theorem safety_issuer_accessors_spec_w :
    type_of% (safety_issuer_accessors_spec sampleSafetyIssuer) :=
  safety_issuer_accessors_spec sampleSafetyIssuer

theorem safety_refusal_clone_spec_w :
    type_of% (safety_refusal_clone_spec .PeriodExhausted) :=
  safety_refusal_clone_spec .PeriodExhausted

end Witness

end UpCoreUuid.SafetyIssuer
