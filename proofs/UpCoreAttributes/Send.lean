-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Validate

/-!
# Checked submission: the extracted decision computes `sendWith` and `send`

The specification's `RefusalCode` is the subtype of codes other than `ok`. The Rust
`RefusalCode` is a `UCode` behind a private field that `RefusalCode::from_code` never sets to `Ok`
(C4 `refusal_nonzero`). The theorems therefore relate a Rust refusal to a specification refusal with
the same code, and hold for every Rust refusal that has one.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- A supplied Rust refusal denotes a specification refusal and cause. -/
def CauseRel : Option attributes.send.SendRefusal → Option (RefusalCode × Nat) → Prop
  | none, none => True
  | some s, some (c, n) => absUCode s.code.refused_code = c.val ∧ s.cause.val = n
  | _, _ => False

/-- A Rust decision denotes a specification decision. The specification does not say why a message
is invalid; `decide_with_spec` states the reason separately. -/
def DecisionRel : attributes.send.SendDecision → Decision → Prop
  | .Invalid _, .invalid => True
  | .Earlier s, .earlier c n => absUCode s.code.refused_code = c.val ∧ s.cause.val = n
  | .OutOfRange, .outOfRange => True
  | .Runtime s, .runtime c n => absUCode s.code.refused_code = c.val ∧ s.cause.val = n
  | .Handed m, .handed m' => absMessage m = m'
  | _, _ => False

/-- Every well-formed Rust refusal denotes a specification refusal. -/
theorem causeRel_of_wf (s : attributes.send.SendRefusal) (h : RefusalWf s.code) :
    CauseRel (some s) (some (absRefusal s.code h, s.cause.val)) := ⟨rfl, rfl⟩

/-- A denoted decision determines the specification decision. -/
theorem decisionRel_unique {d : attributes.send.SendDecision} {a b : Decision}
    (ha : DecisionRel d a) (hb : DecisionRel d b) : a = b := by
  cases d <;> cases a <;> cases b <;> simp only [DecisionRel] at ha hb <;>
    first
      | rfl
      | exact ha.elim
      | exact hb.elim
      | (obtain ⟨h1, h2⟩ := ha
         obtain ⟨h3, h4⟩ := hb
         rw [Subtype.ext (h1.symm.trans h3), h2.symm.trans h4])
      | rw [← ha, ← hb]

/-- `SendOutcomes::accepted` supplies no refusal and stays inside the domain, so the
specification's `send` hands over exactly the messages that `canSend` accepts. -/
theorem accepted_spec :
    ∃ r, attributes.send.SendOutcomes.impl.accepted = ok r ∧ CauseRel r.earlier none ∧
      r.is_in_domain = true ∧ CauseRel r.failure none ∧
      ∀ m, send m none r.is_in_domain none = if canSend m then .handed m else .invalid := by
  refine ⟨_, rfl, trivial, rfl, trivial, ?_⟩
  intro m
  have h : canSendWith knownPrefixPolicy m = canSend m := rfl
  unfold send sendWith
  rw [h]
  cases canSend m <;> rfl

/-- `own_code`, for a decision without a supplied refusal. -/
theorem own_code_spec (d : attributes.send.SendDecision) (d' : Decision) (h : DecisionRel d d')
    (h1 : ∀ s, d ≠ .Earlier s) (h2 : ∀ s, d ≠ .Runtime s) :
    ∃ r, attributes.send.SendDecision.impl.own_code d = ok r ∧ absUCode r = d'.code := by
  cases d <;> cases d' <;> simp only [DecisionRel] at h <;>
    first
      | exact h.elim
      | exact ⟨_, rfl, rfl⟩
      | exact absurd rfl (h1 _)
      | exact absurd rfl (h2 _)

/-- `code` computes the specification's `Decision.code`. -/
theorem decision_code_spec (d : attributes.send.SendDecision) (d' : Decision)
    (h : DecisionRel d d') :
    ∃ r, attributes.send.SendDecision.impl.code d = ok r ∧ absUCode r = d'.code := by
  cases d <;> cases d' <;> simp only [DecisionRel] at h <;>
    first
      | exact h.elim
      | exact ⟨_, rfl, rfl⟩
      | exact ⟨_, rfl, h.1⟩

/-- `code` always returns: it has no panic path, for refusals of either kind. -/
theorem decision_code_total (d : attributes.send.SendDecision) :
    ∃ r, attributes.send.SendDecision.impl.code d = ok r := by
  cases d <;> exact ⟨_, rfl⟩

/-- `decide_with` computes the specification's `sendWith`. It hands over the given message
itself, and `Invalid` carries the first rule that the message breaks. -/
theorem decide_with_spec (rules : attributes.trace.TraceRules) (m : attributes.header.UMessage)
    (o : attributes.send.SendOutcomes) (earlier failure : Option (RefusalCode × Nat))
    (he : CauseRel o.earlier earlier) (hf : CauseRel o.failure failure) :
    ∃ r, attributes.send.SendDecision.impl.decide_with rules m o = ok r ∧
      DecisionRel r (sendWith (absRules rules) (absMessage m) earlier o.is_in_domain failure) ∧
      (∀ n, r = .Handed n → n = m) ∧
      (∀ e, r = .Invalid e ↔ messageVerdict rules m = .Err e) := by
  unfold attributes.send.SendDecision.impl.decide_with
  rw [message_validate_with_eq]
  have hv := messageVerdict_ok_iff rules m
  rcases o with ⟨oe, inside, of⟩
  simp only [bind_ok] at he hf ⊢
  cases hm : messageVerdict rules m with
  | Err e =>
    have hc : canSendWith (absRules rules) (absMessage m) = false := by
      rw [Bool.eq_false_iff, ne_eq, ← hv, hm]; simp
    exact ⟨_, rfl, by simp [sendWith, hc, DecisionRel], by simp, by simp⟩
  | Ok x =>
    have hc : canSendWith (absRules rules) (absMessage m) = true := by rw [← hv, hm]
    rcases oe with _ | s <;> rcases earlier with _ | ⟨c, n⟩ <;> simp only [CauseRel] at he
    · cases inside
      · exact ⟨_, rfl, by simp [sendWith, hc, DecisionRel], by simp, by simp⟩
      · rcases of with _ | t <;> rcases failure with _ | ⟨c, n⟩ <;> simp only [CauseRel] at hf
        · refine ⟨_, rfl, by simp [sendWith, hc, DecisionRel], ?_, by simp⟩
          intro n hn; cases hn; rfl
        · exact ⟨_, rfl, by simp [sendWith, hc, DecisionRel, hf], by simp, by simp⟩
    · exact ⟨_, rfl, by simp [sendWith, hc, DecisionRel, he], by simp, by simp⟩

/-- `decide` computes the specification's `send`. -/
theorem decide_spec (m : attributes.header.UMessage) (o : attributes.send.SendOutcomes)
    (earlier failure : Option (RefusalCode × Nat))
    (he : CauseRel o.earlier earlier) (hf : CauseRel o.failure failure) :
    ∃ r, attributes.send.SendDecision.impl.decide m o = ok r ∧
      DecisionRel r (send (absMessage m) earlier o.is_in_domain failure) ∧
      (∀ n, r = .Handed n → n = m) ∧
      (∀ e, r = .Invalid e ↔ messageVerdict .KnownPrefix m = .Err e) :=
  decide_with_spec .KnownPrefix m o earlier failure he hf

/-- `decide_with` always returns: it has no panic path, for refusals of either kind. -/
theorem decide_with_total (rules : attributes.trace.TraceRules) (m : attributes.header.UMessage)
    (o : attributes.send.SendOutcomes) :
    ∃ r, attributes.send.SendDecision.impl.decide_with rules m o = ok r := by
  unfold attributes.send.SendDecision.impl.decide_with
  rw [message_validate_with_eq]
  rcases o with ⟨oe, inside, of⟩
  simp only [bind_ok]
  cases messageVerdict rules m <;> cases oe <;> cases inside <;> cases of <;> exact ⟨_, rfl⟩

/-- `decide` always returns: it has no panic path, for refusals of either kind. -/
theorem decide_total (m : attributes.header.UMessage) (o : attributes.send.SendOutcomes) :
    ∃ r, attributes.send.SendDecision.impl.decide m o = ok r :=
  decide_with_total .KnownPrefix m o

/-! ## `Clone` -/

theorem send_refusal_clone_spec (s : attributes.send.SendRefusal) :
    ∃ r, attributes.send.SendRefusal.Insts.CoreCloneClone.clone s = ok r ∧ r = s := ⟨_, rfl, rfl⟩

theorem send_outcomes_clone_spec (o : attributes.send.SendOutcomes) :
    ∃ r, attributes.send.SendOutcomes.Insts.CoreCloneClone.clone o = ok r ∧ r = o := ⟨_, rfl, rfl⟩

theorem send_decision_clone_spec (d : attributes.send.SendDecision) :
    ∃ r, attributes.send.SendDecision.Insts.CoreCloneClone.clone d = ok r ∧ r = d ∧
      ∀ d' : Decision, DecisionRel d d' → DecisionRel r d' := ⟨_, rfl, rfl, fun _ h => h⟩

end UpCoreAttributes
