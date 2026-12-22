-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Layout
import UPProtocol.Spec.Basics.UUID

/-!
# `UuidV7State` refines the spec's `V7`, and `UuidIssuer` refines one issuer's retained `History`

`UuidV7State` keeps its three fields private; `V7wf` is the field-width invariant that every
constructor establishes (`new_spec`, `next_spec`) and every reader assumes.

`UuidIssuer` keeps only what `issue?` reads from a history: its newest entry and its length.
`Represents s log` relates the two. `issue_spec` shows that one Rust `issue` call is the spec's
`issue?` followed by `commit`: on success it returns the packed new entry and the updated issuer
represents `x :: log`; on failure the issuer is unchanged. The only extra refusal is the
unreachable revision `2^64 - 1`, where the Rust revision counter cannot advance.
-/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid
open UpCoreStatusHex
set_option linter.unusedSimpArgs false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- The field widths every Rust `UuidV7State` satisfies (its fields are private and every
constructor checks them). -/
def V7wf (x : uuid.issuer.UuidV7State) : Prop :=
  x.unix_time_ms.val < 2 ^ 48 ∧ x.sequence.val < 4096 ∧ x.random_bits.val < 2 ^ 62

/-- Rust `UuidV7State` as the spec's `V7`. -/
def absV7 (x : uuid.issuer.UuidV7State) : V7 :=
  ⟨Fin.ofNat _ x.unix_time_ms.val, Fin.ofNat _ x.sequence.val, Fin.ofNat _ x.random_bits.val⟩

/-- A Rust `Result<UuidV7State, UuidError>` as the spec's `Option V7`. -/
def okV7 : core.result.Result uuid.issuer.UuidV7State uuid.UuidError → Option V7
  | .Ok x => some (absV7 x)
  | .Err _ => none

/-- Every `Ok` value of a Rust `Result<UuidV7State, _>` satisfies the field widths. -/
def okWf (r : core.result.Result uuid.issuer.UuidV7State uuid.UuidError) : Prop :=
  ∀ x, okValue r = some x → V7wf x

@[simp] theorem okWf_ok (x : uuid.issuer.UuidV7State) :
    okWf (.Ok x : core.result.Result uuid.issuer.UuidV7State uuid.UuidError) ↔ V7wf x := by
  simp [okWf]

@[simp] theorem okWf_err (e : uuid.UuidError) :
    okWf (.Err e : core.result.Result uuid.issuer.UuidV7State uuid.UuidError) := by
  simp [okWf]

theorem unix_ms_limit_spec : uuid.UNIX_MS_LIMIT ⦃ m => m.val = 2 ^ 48 ⦄ := by
  unfold uuid.UNIX_MS_LIMIT; step*

theorem entropy_limit_spec : uuid.ENTROPY_LIMIT ⦃ m => m.val = 2 ^ 62 ⦄ := by
  unfold uuid.ENTROPY_LIMIT; step*

theorem counter_max_val : uuid.COUNTER_MAX.val = 4095 := by
  unfold uuid.COUNTER_MAX; rfl

theorem new_spec (a : U64) (b : U16) (c : U64) :
    uuid.issuer.UuidV7State.impl.new a b c ⦃ r => okV7 r =
      (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then
        some ⟨Fin.ofNat _ a.val, Fin.ofNat _ b.val, Fin.ofNat _ c.val⟩ else none) ∧ okWf r ⦄ := by
  unfold uuid.issuer.UuidV7State.impl.new
  have hcm := counter_max_val
  step with unix_ms_limit_spec as ⟨m1, hm1⟩
  split
  · split
    · step with entropy_limit_spec as ⟨m3, hm3⟩
      split
      · have h : a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 := ⟨by scalar_tac, by scalar_tac,
          by scalar_tac⟩
        simp only [WP.spec_ok, okV7, okWf_ok, okWf_err, h, and_self, ↓reduceIte, absV7, V7wf]
      · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
          intro h; have : c < m3 := by scalar_tac
          contradiction
        simp only [h, ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]
    · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
        intro h; rename_i hb; apply hb; scalar_tac
      simp only [h, ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]
  · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
      intro h; have : a < m1 := by scalar_tac
      contradiction
    simp only [h, ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]

theorem unix_ms_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    uuid.issuer.UuidV7State.impl.unix_ms x ⦃ r => r.val = (absV7 x).unixMs.val ⦄ := by
  simp only [uuid.issuer.UuidV7State.impl.unix_ms, WP.spec_ok, absV7, Fin.val_ofNat]
  exact (Nat.mod_eq_of_lt h.1).symm

theorem counter_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    uuid.issuer.UuidV7State.impl.counter x ⦃ r => r.val = (absV7 x).randA.val ⦄ := by
  simp only [uuid.issuer.UuidV7State.impl.counter, WP.spec_ok, absV7, Fin.val_ofNat]
  exact (Nat.mod_eq_of_lt h.2.1).symm

theorem entropy_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    uuid.issuer.UuidV7State.impl.entropy x ⦃ r => r.val = (absV7 x).randB.val ⦄ := by
  simp only [uuid.issuer.UuidV7State.impl.entropy, WP.spec_ok, absV7, Fin.val_ofNat]
  exact (Nat.mod_eq_of_lt h.2.2).symm

theorem to_uuid_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    uuid.issuer.UuidV7State.impl.to_uuid x ⦃ r => absUuid r = V7.pack (absV7 x) ⦄ := by
  obtain ⟨h1, h2, h3⟩ := h
  unfold uuid.issuer.UuidV7State.impl.to_uuid
  step as ⟨a, ha, _⟩
  simp only [lift, bind_ok]
  step as ⟨c, hc, _⟩
  try simp only [lift, bind_ok]
  step with from_words_spec as ⟨r, hr⟩
  simp only [hr, absWords, absV7, V7.pack, UUID.mk.injEq]
  have ha' : a.val = x.unix_time_ms.val * 2 ^ 16 := by
    rw [ha, Nat.shiftLeft_eq, u64_size]; apply Nat.mod_eq_of_lt; simp; omega
  have hc' : c.val = 2 ^ 63 := by rw [hc, Nat.shiftLeft_eq, u64_size]; norm_num
  constructor
  · apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.val_or, ha', U16.cast_U64_val_eq,
      show (28672#u64).val = 28672 from rfl]
    rw [Nat.mod_eq_of_lt (show x.sequence.val < 4096 from h2)]
    have e1 : x.unix_time_ms.val * 2 ^ 16 ||| 28672 = 2 ^ 16 * x.unix_time_ms.val + 28672 := by
      rw [Nat.mul_comm, Nat.two_pow_add_eq_or_of_lt (by norm_num)]
    rw [e1]
    have e2 : (2 ^ 16 * x.unix_time_ms.val + 28672) ||| x.sequence.val =
        2 ^ 12 * (16 * x.unix_time_ms.val + 7) + x.sequence.val := by
      rw [show 2 ^ 16 * x.unix_time_ms.val + 28672 = 2 ^ 12 * (16 * x.unix_time_ms.val + 7) by ring,
        Nat.two_pow_add_eq_or_of_lt (by omega)]
    rw [e2]
    have : x.unix_time_ms.val % 2 ^ 48 = x.unix_time_ms.val := Nat.mod_eq_of_lt h1
    rw [this, Nat.mod_eq_of_lt (by omega)]
    ring
  · apply Fin.ext
    simp only [Fin.val_ofNat, UScalar.val_or, hc']
    rw [Nat.mod_eq_of_lt (by omega)]
    have : 2 ^ 63 ||| x.random_bits.val = 2 ^ 63 * 1 + x.random_bits.val := by
      rw [Nat.two_pow_add_eq_or_of_lt (by omega)]; simp
    rw [this, Nat.mod_eq_of_lt (by omega)]
    norm_num

theorem next_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) (now entropy : U64) :
    uuid.issuer.UuidV7State.impl.next x now entropy ⦃ r => okV7 r =
      (if now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62 then
        (absV7 x).next? (Fin.ofNat _ now.val) (Fin.ofNat _ entropy.val) else none) ∧ okWf r ⦄ := by
  obtain ⟨h1, h2, h3⟩ := h
  have hcm := counter_max_val
  unfold uuid.issuer.UuidV7State.impl.next
  step with unix_ms_limit_spec as ⟨m1, hm1⟩
  split
  · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
      intro ⟨hn, _⟩; have : now < m1 := by scalar_tac
      scalar_tac
    simp only [hc, ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]
  · step with entropy_limit_spec as ⟨m2, hm2⟩
    split
    · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
        intro ⟨_, he⟩; have : entropy < m2 := by scalar_tac
        scalar_tac
      simp only [hc, ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]
    · have hn : now.val < 2 ^ 48 := by scalar_tac
      have he : entropy.val < 2 ^ 62 := by scalar_tac
      have hnow : (Fin.ofNat (2 ^ 48) now.val).val = now.val := by
        rw [Fin.val_ofNat]; exact Nat.mod_eq_of_lt hn
      have hxm : (absV7 x).unixMs.val = x.unix_time_ms.val := by
        simp only [absV7]; rw [Fin.val_ofNat]; exact Nat.mod_eq_of_lt h1
      have hxa : (absV7 x).randA.val = x.sequence.val := by
        simp only [absV7]; rw [Fin.val_ofNat]; exact Nat.mod_eq_of_lt h2
      simp only [hn, he, and_self, ↓reduceIte, V7.next?]
      split
      · rename_i hlt
        have hlt' : (absV7 x).unixMs < Fin.ofNat (2 ^ 48) now.val := by
          rw [Fin.lt_def, hxm, hnow]; scalar_tac
        simp only [hlt', ↓reduceIte, WP.spec_ok, okV7, okWf_ok, okWf_err, V7wf]
        refine ⟨?_, hn, by simp, he⟩
        simp only [absV7, V7.mk.injEq, true_and, and_true]
        rfl
      · rename_i hlt
        have hlt' : ¬ (absV7 x).unixMs < Fin.ofNat (2 ^ 48) now.val := by
          rw [Fin.lt_def, hxm, hnow]; scalar_tac
        simp only [hlt', ↓reduceIte]
        split
        · rename_i hne
          have hcond : ¬ (Fin.ofNat (2 ^ 48) now.val = (absV7 x).unixMs ∧
              (absV7 x).randA.val + 1 < 4096) := by
            intro ⟨h, _⟩; simp only [bne_iff_ne, ne_eq] at hne; apply hne
            have := congrArg Fin.val h; rw [hxm, hnow] at this; scalar_tac
          simp only [hcond, ↓reduceDIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]
        · rename_i heq
          have heq' : now.val = x.unix_time_ms.val := by
            simp only [bne_iff_ne, ne_eq, not_not] at heq; rw [heq]
          split
          · rename_i hra
            have hcond : Fin.ofNat (2 ^ 48) now.val = (absV7 x).unixMs ∧
                (absV7 x).randA.val + 1 < 4096 := by
              refine ⟨Fin.ext (by rw [hxm, hnow]; exact heq'), by rw [hxa]; scalar_tac⟩
            simp only [hcond, and_self, ↓reduceDIte, lift, bind_ok, WP.spec_ok, okV7, okWf_ok, okWf_err, V7wf]
            have hw : (core.num.U16.wrapping_add x.sequence 1#u16).val = x.sequence.val + 1 := by
              rw [core.num.U16.wrapping_add_val_eq, UScalar.size_UScalarTyU16, u16_size]
              apply Nat.mod_eq_of_lt; simp; scalar_tac
            refine ⟨?_, hn, by rw [hw]; scalar_tac, he⟩
            simp only [Option.some.injEq, absV7, V7.mk.injEq, and_true]
            refine ⟨Fin.ext ?_, Fin.ext ?_⟩
            · simp only [Fin.val_ofNat]; rw [heq']
            · simp only [Fin.val_ofNat, hw]
              rw [Nat.mod_eq_of_lt (show x.sequence.val + 1 < 4096 by scalar_tac),
                Nat.mod_eq_of_lt (show x.sequence.val < 4096 by scalar_tac)]
          · rename_i hra
            have hcond : ¬ (Fin.ofNat (2 ^ 48) now.val = (absV7 x).unixMs ∧
                (absV7 x).randA.val + 1 < 4096) := by
              intro ⟨_, h⟩; rw [hxa] at h; scalar_tac
            simp only [hcond, ↓reduceDIte, WP.spec_ok, okV7, okWf_ok, okWf_err, and_true]

/-! ## The issuer -/

/-- The Rust issuer `s` represents the retained history `log`: same length, same newest entry,
and the newest entry satisfies the field widths. -/
def Represents (s : uuid.issuer.UuidIssuer) (log : History) : Prop :=
  s.issued_count.val = log.length ∧ s.last_issued.map absV7 = log.head? ∧ ∀ x ∈ s.last_issued, V7wf x

theorem empty_spec : uuid.issuer.UuidIssuer.impl.empty ⦃ s => Represents s [] ⦄ := by
  simp [uuid.issuer.UuidIssuer.impl.empty, Represents]

/-- `resume` refuses exactly a zero revision, with `StaleRevision`, and otherwise represents every
history of that length whose newest entry is the given state. -/
theorem resume_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) (rev : U64) :
    uuid.issuer.UuidIssuer.impl.resume x rev ⦃ r => match r with
      | .Ok s => 0 < rev.val ∧ ∀ log : History, log.head? = some (absV7 x) →
          log.length = rev.val → Represents s log
      | .Err e => rev.val = 0 ∧ e = .StaleRevision ⦄ := by
  unfold uuid.issuer.UuidIssuer.impl.resume
  split
  · rename_i h0
    simp only [WP.spec_ok]
    exact ⟨by scalar_tac, trivial⟩
  · rename_i h0
    simp only [WP.spec_ok]
    refine ⟨by scalar_tac, fun log hh hl => ⟨hl.symm, by simpa using hh.symm, ?_⟩⟩
    intro y hy; simp at hy; subst hy; exact h

/-- A history of any positive length with a given newest entry exists, so `resume` never asserts
anything vacuous. -/
theorem resume_history_exists (x : V7) (n : Nat) (hn : 0 < n) :
    ∃ log : History, log.head? = some x ∧ log.length = n :=
  ⟨List.replicate n x, by obtain ⟨k, rfl⟩ : ∃ k, n = k + 1 := ⟨n - 1, by omega⟩; simp [List.replicate_succ], by simp⟩

/-- `newest` lends the retained state: the result is the issuer's own newest entry (Aeneas models
the shared borrow `Option<&UuidV7State>` by its value). -/
theorem newest_spec (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log) :
    uuid.issuer.UuidIssuer.impl.newest s ⦃ r => r = s.last_issued ∧ r.map absV7 = log.head? ⦄ := by
  unfold uuid.issuer.UuidIssuer.impl.newest
  split <;> simp only [WP.spec_ok, true_and] <;> rename_i heq <;> first | exact hs.2.1 | skip
  rw [← heq]; exact ⟨rfl, hs.2.1⟩

theorem revision_spec (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log) :
    uuid.issuer.UuidIssuer.impl.revision s ⦃ r => r.val = log.length ⦄ := by
  simp only [uuid.issuer.UuidIssuer.impl.revision, WP.spec_ok]
  exact hs.1

/-- One Rust `issue` call is `issue?` followed by `commit`. -/
theorem issue_spec (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (rev now entropy : U64) :
    uuid.issuer.UuidIssuer.impl.issue s rev now entropy ⦃ p => match p.1 with
      | .Ok u => ∃ x, issue? log rev.val now.val entropy.val = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log rev.val now.val entropy.val)
      | .Err _ => p.2 = s ∧
          (issue? log rev.val now.val entropy.val = none ∨ s.issued_count.val = 2 ^ 64 - 1) ⦄ := by
  obtain ⟨hlen, hnew, hwf⟩ := hs
  unfold uuid.issuer.UuidIssuer.impl.issue
  split
  · rename_i hne
    have hc : ¬ (rev.val = log.length ∧ now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
      intro ⟨h, _⟩
      simp only [bne_iff_ne, ne_eq] at hne
      apply hne; apply UScalar.eq_of_val_eq; rw [h, hlen]
    simp only [WP.spec_ok, true_and]; left; unfold issue?; rw [dite_eq_right_iff.mpr (fun h => absurd h hc)]
  · rename_i hne
    have hrev : rev.val = log.length := by
      simp only [bne_iff_ne, ne_eq, not_not] at hne; rw [hne, hlen]
    have hadd := U64.checked_add_bv_spec s.issued_count 1#u64
    simp only [lift, bind_ok]
    split
    · rename_i hnone
      rw [hnone] at hadd
      simp only at hadd
      have : s.issued_count.val = 2 ^ 64 - 1 := by
        have h1 : U64.max < s.issued_count.val + (1#u64).val := hadd
        scalar_tac
      simp only [WP.spec_ok, true_and]; right; exact this
    · rename_i adv hsome
      rw [hsome] at hadd
      obtain ⟨_, hadv, _⟩ := hadd
      step with unix_ms_limit_spec as ⟨m1, hm1⟩
      split
      · have hc : ¬ (rev.val = log.length ∧ now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
          intro ⟨_, hn, _⟩; have : now < m1 := by scalar_tac
          scalar_tac
        simp only [WP.spec_ok, true_and]; left; unfold issue?; rw [dite_eq_right_iff.mpr (fun h => absurd h hc)]
      · step with entropy_limit_spec as ⟨m2, hm2⟩
        split
        · have hc : ¬ (rev.val = log.length ∧ now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
            intro ⟨_, _, he⟩; have : entropy < m2 := by scalar_tac
            scalar_tac
          simp only [WP.spec_ok, true_and]; left; unfold issue?; rw [dite_eq_right_iff.mpr (fun h => absurd h hc)]
        · have hn : now.val < 2 ^ 48 := by scalar_tac
          have he : entropy.val < 2 ^ 62 := by scalar_tac
          have hc : rev.val = log.length ∧ now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62 := ⟨hrev, hn, he⟩
          have hfn : (⟨now.val, hn⟩ : Fin (2 ^ 48)) = Fin.ofNat _ now.val := by
            apply Fin.ext; rw [Fin.val_ofNat]; exact (Nat.mod_eq_of_lt hn).symm
          have hfe : (⟨entropy.val, he⟩ : Fin (2 ^ 62)) = Fin.ofNat _ entropy.val := by
            apply Fin.ext; rw [Fin.val_ofNat]; exact (Nat.mod_eq_of_lt he).symm
          split
          · rename_i hnone
            have hl : log = [] := by
              cases log with
              | nil => rfl
              | cons _ _ => rw [hnone] at hnew; simp at hnew
            subst hl
            have hwf0 : V7wf { unix_time_ms := now, sequence := 0#u16, random_bits := entropy } :=
              ⟨hn, by simp, he⟩
            step with to_uuid_spec _ hwf0 as ⟨u, hu⟩
            try simp only [WP.spec_ok]
            have hx : issue? [] rev.val now.val entropy.val =
                some ⟨Fin.ofNat _ now.val, 0, Fin.ofNat _ entropy.val⟩ := by
              simp only [issue?, hc, and_self, ↓reduceDIte, hfn, hfe]
            refine ⟨_, hx, ?_, ?_⟩
            · rw [hu]; simp only [absV7]; rfl
            · simp only [commit, hx, Represents, hadv, hlen, List.length_nil, List.length_cons]
              refine ⟨by simp, by simp [absV7], ?_⟩
              intro y hy; simp at hy; subst hy; exact hwf0
          · rename_i prev hsome'
            cases log with
            | nil => rw [hsome'] at hnew; simp at hnew
            | cons p ps =>
              rw [hsome'] at hnew hwf
              simp only [Option.map_some, List.head?_cons, Option.some.injEq] at hnew
              subst hnew
              have hw := hwf prev rfl
              step with next_spec prev hw now entropy as ⟨r, hr, hrw⟩
              simp only [hn, he, and_self, ↓reduceIte] at hr
              have hx : issue? (absV7 prev :: ps) rev.val now.val entropy.val =
                  (absV7 prev).next? (Fin.ofNat _ now.val) (Fin.ofNat _ entropy.val) := by
                simp only [issue?, hc, and_self, ↓reduceDIte, hfn, hfe]
              cases r with
              | Err e =>
                simp only [WP.spec_ok, true_and]
                left; rw [hx, ← hr]; rfl
              | Ok st =>
                simp only [okWf_ok] at hrw
                step with to_uuid_spec _ hrw as ⟨u, hu⟩
                try simp only [WP.spec_ok]
                refine ⟨absV7 st, by rw [hx, ← hr]; rfl, hu, ?_⟩
                have hx' : issue? (absV7 prev :: ps) rev.val now.val entropy.val = some (absV7 st) := by
                  rw [hx, ← hr]; rfl
                simp only [commit, hx', Represents, hadv, hlen, List.length_cons]
                refine ⟨by simp, by simp, ?_⟩
                intro y hy; simp at hy; subst hy; exact hrw

/-- Two triples on one program combine. -/
theorem spec_and {α} {m : Result α} {p q : α → Prop} (hp : m ⦃ r => p r ⦄) (hq : m ⦃ r => q r ⦄) :
    m ⦃ r => p r ∧ q r ⦄ := by
  obtain ⟨r, hr, h1⟩ := ok_of_spec hp
  rw [hr] at hq ⊢
  simp only [WP.spec_ok] at hq ⊢
  exact ⟨h1, hq⟩

theorem new_error_spec (a : U64) (b : U16) (c : U64) :
    uuid.issuer.UuidV7State.impl.new a b c ⦃ r => errValue r =
      (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then none else some .OutOfRange) ⦄ := by
  unfold uuid.issuer.UuidV7State.impl.new
  have hcm := counter_max_val
  step with unix_ms_limit_spec as ⟨m1, hm1⟩
  split
  · split
    · step with entropy_limit_spec as ⟨m3, hm3⟩
      split
      · have h : a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 := ⟨by scalar_tac, by scalar_tac,
          by scalar_tac⟩
        simp only [h, ↓reduceIte, WP.spec_ok, errValue_ok, and_self, not_false_eq_true, not_true_eq_false]
      · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
          intro h; have : c < m3 := by scalar_tac
          contradiction
        simp only [h, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]
    · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
        intro h; rename_i hb; apply hb; scalar_tac
      simp only [h, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]
  · have h : ¬ (a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62) := by
      intro h; have : a < m1 := by scalar_tac
      contradiction
    simp only [h, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]

/-- The exact refusal of one issuer step: an out-of-range sample, then a clock rollback, then an
exhausted counter. -/
def nextError (x : V7) (now entropy : Nat) : Option uuid.UuidError :=
  if ¬ (now < 2 ^ 48 ∧ entropy < 2 ^ 62) then some .OutOfRange
  else if x.unixMs.val < now then none
  else if now ≠ x.unixMs.val then some .ClockRollback
  else if x.randA.val + 1 < 4096 then none else some .CounterExhausted

theorem next_error_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) (now entropy : U64) :
    uuid.issuer.UuidV7State.impl.next x now entropy ⦃ r =>
      errValue r = nextError (absV7 x) now.val entropy.val ⦄ := by
  obtain ⟨h1, h2, h3⟩ := h
  have hcm := counter_max_val
  have hxm : (absV7 x).unixMs.val = x.unix_time_ms.val := by
    simp only [absV7]; rw [Fin.val_ofNat]; exact Nat.mod_eq_of_lt h1
  have hxa : (absV7 x).randA.val = x.sequence.val := by
    simp only [absV7]; rw [Fin.val_ofNat]; exact Nat.mod_eq_of_lt h2
  unfold uuid.issuer.UuidV7State.impl.next nextError
  rw [hxm, hxa]
  step with unix_ms_limit_spec as ⟨m1, hm1⟩
  split
  · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
      intro ⟨hn, _⟩; have : now < m1 := by scalar_tac
      scalar_tac
    simp only [hc, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]
  · step with entropy_limit_spec as ⟨m2, hm2⟩
    split
    · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
        intro ⟨_, he⟩; have : entropy < m2 := by scalar_tac
        scalar_tac
      simp only [hc, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]
    · have hn : now.val < 2 ^ 48 := by scalar_tac
      have he : entropy.val < 2 ^ 62 := by scalar_tac
      simp only [hn, he, and_self, not_true_eq_false, ↓reduceIte]
      split
      · rename_i hlt
        have : x.unix_time_ms.val < now.val := by scalar_tac
        simp only [this, ↓reduceIte, WP.spec_ok, errValue_ok, and_self, not_false_eq_true, not_true_eq_false]
      · rename_i hlt
        have : ¬ x.unix_time_ms.val < now.val := by scalar_tac
        simp only [this, ↓reduceIte]
        split
        · rename_i hne
          have : now.val ≠ x.unix_time_ms.val := by
            simp only [bne_iff_ne, ne_eq] at hne; intro e; exact hne (UScalar.eq_of_val_eq e)
          simp only [this, ne_eq, not_false_eq_true, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]
        · rename_i heq
          have : now.val = x.unix_time_ms.val := by
            simp only [bne_iff_ne, ne_eq, not_not] at heq; rw [heq]
          simp only [this, ne_eq, not_true_eq_false, ↓reduceIte]
          split
          · have : x.sequence.val + 1 < 4096 := by scalar_tac
            simp only [this, ↓reduceIte, lift, bind_ok, WP.spec_ok, errValue_ok, and_self, not_false_eq_true, not_true_eq_false]
          · have : ¬ x.sequence.val + 1 < 4096 := by scalar_tac
            simp only [this, ↓reduceIte, WP.spec_ok, errValue_err, and_self, not_false_eq_true, not_true_eq_false]


/-- The exact refusal of `issue`: a stale revision, an exhausted revision counter, an
out-of-range sample, then the refusal of the issuer step from the newest entry. -/
def issueError (log : History) (rev now entropy : Nat) : Option uuid.UuidError :=
  if rev ≠ log.length then some .StaleRevision
  else if rev = 2 ^ 64 - 1 then some .OutOfRange
  else if ¬ (now < 2 ^ 48 ∧ entropy < 2 ^ 62) then some .OutOfRange
  else match log.head? with
    | none => none
    | some p => nextError p now entropy

theorem issue_error_spec (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (rev now entropy : U64) :
    uuid.issuer.UuidIssuer.impl.issue s rev now entropy ⦃ p =>
      errValue p.1 = issueError log rev.val now.val entropy.val ⦄ := by
  obtain ⟨hlen, hnew, hwf⟩ := hs
  unfold uuid.issuer.UuidIssuer.impl.issue issueError
  split
  · rename_i hne
    have : rev.val ≠ log.length := by
      simp only [bne_iff_ne, ne_eq] at hne; intro h; apply hne
      apply UScalar.eq_of_val_eq; rw [h, hlen]
    simp only [this, ne_eq, not_false_eq_true, ↓reduceIte, WP.spec_ok, errValue_err]
  · rename_i hne
    have hrev : rev.val = log.length := by
      simp only [bne_iff_ne, ne_eq, not_not] at hne; rw [hne, hlen]
    simp only [hrev, ne_eq, not_true_eq_false, ↓reduceIte]
    have hadd := U64.checked_add_bv_spec s.issued_count 1#u64
    simp only [lift, bind_ok]
    split
    · rename_i hnone
      rw [hnone] at hadd
      simp only at hadd
      have : log.length = 2 ^ 64 - 1 := by
        have h1 : U64.max < s.issued_count.val + (1#u64).val := hadd
        rw [← hlen]; scalar_tac
      simp only [this, ↓reduceIte, WP.spec_ok, errValue_err]
    · rename_i adv hsome
      rw [hsome] at hadd
      have hnmax : ¬ log.length = 2 ^ 64 - 1 := by
        obtain ⟨_, hadv, _⟩ := hadd
        rw [← hlen]; scalar_tac
      simp only [hnmax, ↓reduceIte]
      step with unix_ms_limit_spec as ⟨m1, hm1⟩
      split
      · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
          intro ⟨hn, _⟩; have : now < m1 := by scalar_tac
          scalar_tac
        simp only [hc, not_false_eq_true, ↓reduceIte, WP.spec_ok, errValue_err]
      · step with entropy_limit_spec as ⟨m2, hm2⟩
        split
        · have hc : ¬ (now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62) := by
            intro ⟨_, he⟩; have : entropy < m2 := by scalar_tac
            scalar_tac
          simp only [hc, not_false_eq_true, ↓reduceIte, WP.spec_ok, errValue_err]
        · have hn : now.val < 2 ^ 48 := by scalar_tac
          have he : entropy.val < 2 ^ 62 := by scalar_tac
          simp only [hn, he, and_self, not_true_eq_false, ↓reduceIte]
          split
          · rename_i hnone
            have hl : log = [] := by
              cases log with
              | nil => rfl
              | cons _ _ => rw [hnone] at hnew; simp at hnew
            subst hl
            have hwf0 : V7wf { unix_time_ms := now, sequence := 0#u16, random_bits := entropy } :=
              ⟨hn, by simp, he⟩
            step with to_uuid_spec _ hwf0 as ⟨u, hu⟩
            simp
          · rename_i prev hsome'
            cases log with
            | nil => rw [hsome'] at hnew; simp at hnew
            | cons p ps =>
              rw [hsome'] at hnew hwf
              simp only [Option.map_some, List.head?_cons, Option.some.injEq] at hnew
              subst hnew
              have hw := hwf prev rfl
              step with spec_and (next_spec prev hw now entropy) (next_error_spec prev hw now entropy) as ⟨r, hr1, hrw, hr⟩
              simp only [List.head?_cons]
              cases r with
              | Err e => simpa using hr
              | Ok st =>
                simp only [okWf_ok] at hrw
                step with to_uuid_spec _ hrw as ⟨u, hu⟩
                simpa using hr

theorem v7_state_eq_spec (a b : uuid.issuer.UuidV7State) :
    uuid.issuer.UuidV7State.Insts.CoreCmpPartialEqUuidV7State.eq a b ⦃ r =>
      (r = true ↔ a = b) ∧ (V7wf a → V7wf b → (r = true ↔ absV7 a = absV7 b)) ⦄ := by
  obtain ⟨a1, a2, a3⟩ := a
  obtain ⟨b1, b2, b3⟩ := b
  unfold uuid.issuer.UuidV7State.Insts.CoreCmpPartialEqUuidV7State.eq
  have key : ∀ (wa : V7wf ⟨a1, a2, a3⟩) (wb : V7wf ⟨b1, b2, b3⟩),
      absV7 ⟨a1, a2, a3⟩ = absV7 ⟨b1, b2, b3⟩ ↔ (a1 = b1 ∧ a2 = b2 ∧ a3 = b3) := by
    intro wa wb
    obtain ⟨wa1, wa2, wa3⟩ := wa
    obtain ⟨wb1, wb2, wb3⟩ := wb
    simp only [absV7, V7.mk.injEq, Fin.ext_iff, Fin.val_ofNat] at *
    rw [Nat.mod_eq_of_lt wa1, Nat.mod_eq_of_lt wb1, Nat.mod_eq_of_lt wa2, Nat.mod_eq_of_lt wb2,
      Nat.mod_eq_of_lt wa3, Nat.mod_eq_of_lt wb3]
    constructor
    · rintro ⟨h1, h2, h3⟩
      exact ⟨UScalar.eq_of_val_eq h1, UScalar.eq_of_val_eq h2, UScalar.eq_of_val_eq h3⟩
    · rintro ⟨rfl, rfl, rfl⟩; exact ⟨rfl, rfl, rfl⟩
  split
  · rename_i h1
    split
    · rename_i h2
      subst h1 h2
      simp only [WP.spec_ok]
      exact ⟨by simp, fun wa wb => by rw [key wa wb]; simp⟩
    · rename_i h2
      simp only [WP.spec_ok, Bool.false_eq_true, false_iff, uuid.issuer.UuidV7State.mk.injEq, h2,
        false_and, and_false, not_false_eq_true, true_and]
      intro wa wb; rw [key wa wb]; simp [h2]
  · rename_i h1
    simp only [WP.spec_ok, Bool.false_eq_true, false_iff, uuid.issuer.UuidV7State.mk.injEq, h1,
      false_and, not_false_eq_true, true_and]
    intro wa wb; rw [key wa wb]; simp [h1]

/-! ## Headline statements: success value, field widths and the exact refusal together -/

theorem v7_new_full_spec (a : U64) (b : U16) (c : U64) :
    uuid.issuer.UuidV7State.impl.new a b c ⦃ r => (okV7 r =
      (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then
        some ⟨Fin.ofNat _ a.val, Fin.ofNat _ b.val, Fin.ofNat _ c.val⟩ else none) ∧ okWf r) ∧
      errValue r = (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then none else some .OutOfRange) ⦄ :=
  spec_and (new_spec a b c) (new_error_spec a b c)

theorem v7_next_full_spec (x : uuid.issuer.UuidV7State) (h : V7wf x) (now entropy : U64) :
    uuid.issuer.UuidV7State.impl.next x now entropy ⦃ r => (okV7 r =
      (if now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62 then
        (absV7 x).next? (Fin.ofNat _ now.val) (Fin.ofNat _ entropy.val) else none) ∧ okWf r) ∧
      errValue r = nextError (absV7 x) now.val entropy.val ⦄ :=
  spec_and (next_spec x h now entropy) (next_error_spec x h now entropy)

theorem issue_full_spec (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (rev now entropy : U64) :
    uuid.issuer.UuidIssuer.impl.issue s rev now entropy ⦃ p => (match p.1 with
      | .Ok u => ∃ x, issue? log rev.val now.val entropy.val = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log rev.val now.val entropy.val)
      | .Err _ => p.2 = s ∧
          (issue? log rev.val now.val entropy.val = none ∨ s.issued_count.val = 2 ^ 64 - 1)) ∧
      errValue p.1 = issueError log rev.val now.val entropy.val ⦄ :=
  spec_and (issue_spec s log hs rev now entropy) (issue_error_spec s log hs rev now entropy)

end UpCoreUuid
