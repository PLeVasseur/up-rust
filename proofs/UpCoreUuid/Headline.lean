-- SPDX-License-Identifier: Apache-2.0
import UpCoreUuid.Anchors

/-! The registered UUID headlines cover the extracted operations listed in the coverage inventory.
Each statement specifies its own success and refusal conditions. Rust tests also exercise the
formatting and error traits outside the extracted model.

Every statement is anchored to a definition from the pinned `UPProtocol.Spec.Basics.UUID` module
(`UUID.parse?`, `UUID.text`, `UUID.key`, `UUID.msb`, `UUID.lsb`, `UUID.timestamp`,
`UUID.version`, `UUID.variant`, `UUID.isV7`, `UUID.expired`, `V7`, `V7.unixMs`, `V7.randA`,
`V7.randB`, `V7.pack`, `V7.next?`, `History`, `issue?`); the A01 gate of `check-proofs` checks
the anchor, and `UpCoreUuid.Witness` applies every theorem to concrete arguments. The bridge
lemmas are in `UpCoreUuid.Anchors`. No UUID module imports `Basics/Proto.lean`. -/

open Aeneas Aeneas.Std Result
open UPProtocol.Basics

namespace UpCoreUuid.Headline
open UpCoreStatusHex UpCoreUuid

/-- `uuid::UNIX_MS_LIMIT` -/
theorem unix_ms_limit_refines :
    ∃ m, uuid.UNIX_MS_LIMIT = ok m ∧ (m.val = 2 ^ 48 ∧ ∀ x : V7, x.unixMs.val < m.val) := by
  obtain ⟨m, h, hm⟩ := ok_of_spec unix_ms_limit_spec
  exact ⟨m, h, hm, fun x => by rw [hm]; exact x.unixMs.isLt⟩

/-- `uuid::ENTROPY_LIMIT` -/
theorem entropy_limit_refines :
    ∃ m, uuid.ENTROPY_LIMIT = ok m ∧ (m.val = 2 ^ 62 ∧ ∀ x : V7, x.randB.val < m.val) := by
  obtain ⟨m, h, hm⟩ := ok_of_spec entropy_limit_spec
  exact ⟨m, h, hm, fun x => by rw [hm]; exact x.randB.isLt⟩

/-- `uuid::UuidError::clone` -/
theorem uuid_error_clone_refines (x : uuid.UuidError) :
    ∃ r, uuid.UuidError.Insts.CoreCloneClone.clone x = ok r ∧ (r = x ∧
      ∀ l, textError l = some x → textError l = some r ∧ UUID.parse? (String.ofList l) = none) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (uuid_error_clone_spec x)
  subst hp
  exact ⟨r, h, rfl, fun l hl => ⟨hl, textError_parse? hl⟩⟩

/-- `uuid::UuidError::eq` -/
theorem uuid_error_eq_refines (a b : uuid.UuidError) :
    ∃ r, uuid.UuidError.Insts.CoreCmpPartialEqUuidError.eq a b = ok r ∧ ((r = true ↔ a = b) ∧
      ∀ l, r = true → textError l = some a →
        textError l = some b ∧ UUID.parse? (String.ofList l) = none) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (uuid_error_eq_spec a b)
  refine ⟨r, h, hp, fun l hr hl => ?_⟩
  have hab := hp.mp hr
  subst hab
  exact ⟨hl, textError_parse? hl⟩

/-- `uuid::hyphen_at` -/
theorem hyphen_at_refines (text : Slice U8) (i : Usize) :
    ∃ b, uuid.hyphen_at text i = ok b ∧ (b = decide ((absChars text.val)[i.val]? = some '-') ∧
      (i.val ∈ [8, 13, 18, 23] → b = false → UUID.parse? (String.ofList (absChars text.val)) = none)) := by
  obtain ⟨b, h, hp⟩ := ok_of_spec (hyphen_at_spec text i)
  refine ⟨b, h, hp, fun hi hf => missing_hyphen_parse? _ _ hi ?_⟩
  subst hp
  simpa using hf

/-- `uuid::UUID::clone` -/
theorem uuid_clone_refines (x : uuid.UUID) :
    ∃ r, uuid.UUID.Insts.CoreCloneClone.clone x = ok r ∧ (r = x ∧ (absUuid r).key = (absUuid x).key) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (uuid_clone_spec x)
  subst hp
  exact ⟨r, h, rfl, rfl⟩

/-- `uuid::UUID::from_be_bytes` -/
theorem from_be_bytes_refines (b : Array U8 16#usize) :
    ∃ r, uuid.UUID.impl.from_be_bytes b = ok r ∧ (r.bytes = b ∧ (leBytes 16 (absUuid r).key).reverse = absArr b) :=
  ok_of_spec (from_be_bytes_spec b)

/-- `uuid::UUID::to_be_bytes` -/
theorem to_be_bytes_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.to_be_bytes u = ok r ∧ (r = u.bytes ∧ absArr r = (leBytes 16 (absUuid u).key).reverse) :=
  ok_of_spec (to_be_bytes_spec u)

/-- `uuid::UUID::from_words` -/
theorem from_words_refines (m l : U64) :
    ∃ r, uuid.UUID.impl.from_words m l = ok r ∧ (absUuid r = absWords m l ∧
      (absUuid r).msb.val = m.val ∧ (absUuid r).lsb.val = l.val) := by
  obtain ⟨r, h, hp⟩ := ok_of_spec (from_words_spec m l)
  exact ⟨r, h, hp, by rw [hp]; rfl, by rw [hp]; rfl⟩

/-- `uuid::UUID::msb` -/
theorem msb_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.msb u = ok r ∧ (r.val = (absUuid u).msb.val) :=
  ok_of_spec (msb_spec u)

/-- `uuid::UUID::lsb` -/
theorem lsb_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.lsb u = ok r ∧ (r.val = (absUuid u).lsb.val) :=
  ok_of_spec (lsb_spec u)

/-- `uuid::UUID::as_u128` -/
theorem as_u128_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.as_u128 u = ok r ∧ (r.val = (absUuid u).key) :=
  ok_of_spec (as_u128_spec u)

/-- `uuid::UUID::timestamp_ms` -/
theorem timestamp_ms_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.timestamp_ms u = ok r ∧ (r.val = (absUuid u).timestamp) :=
  ok_of_spec (timestamp_ms_spec u)

/-- `uuid::UUID::version` -/
theorem version_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.version u = ok r ∧ (r.val = (absUuid u).version) :=
  ok_of_spec (version_spec u)

/-- `uuid::UUID::variant` -/
theorem variant_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.variant u = ok r ∧ (r.val = (absUuid u).variant) :=
  ok_of_spec (variant_spec u)

/-- `uuid::UUID::is_uprotocol` -/
theorem is_uprotocol_refines (u : uuid.UUID) :
    ∃ b, uuid.UUID.impl.is_uprotocol u = ok b ∧ (b = (absUuid u).isV7) :=
  ok_of_spec (is_uprotocol_spec u)

/-- `uuid::UUID::is_expired` -/
theorem is_expired_refines (u : uuid.UUID) (ttl : Option U32) (now : U64) :
    ∃ b, uuid.UUID.impl.is_expired u ttl now = ok b ∧ (b = (absUuid u).expired (ttl.map absTtl) now.val) :=
  ok_of_spec (is_expired_spec u ttl now)

/-- `uuid::UUID::parse_hyphenated` -/
theorem parse_hyphenated_refines (text : Slice U8) :
    ∃ r, uuid.UUID.impl.parse_hyphenated text = ok r ∧ (okUuid r = UUID.parse? (String.ofList (absChars text.val)) ∧
      errValue r = textError (absChars text.val)) :=
  ok_of_spec (parse_hyphenated_spec text)

/-- `uuid::UUID::parse_uprotocol` -/
theorem parse_uprotocol_refines (text : Slice U8) :
    ∃ r, uuid.UUID.impl.parse_uprotocol text = ok r ∧ (okUuid r = (UUID.parse? (String.ofList (absChars text.val))).filter UUID.isV7 ∧
      errValue r = uprotocolError (absChars text.val)) :=
  ok_of_spec (parse_uprotocol_spec text)

/-- `uuid::UUID::to_hyphenated` -/
theorem to_hyphenated_refines (u : uuid.UUID) :
    ∃ r, uuid.UUID.impl.to_hyphenated u = ok r ∧ (String.ofList (absChars r.val) = (absUuid u).text) :=
  ok_of_spec (to_hyphenated_spec u)

/-- `uuid::UUID::eq` -/
theorem uuid_eq_refines (a b : uuid.UUID) :
    ∃ r, uuid.UUID.Insts.CoreCmpPartialEqUUID.eq a b = ok r ∧ ((r = true ↔ a = b) ∧
      (r = true ↔ absUuid a = absUuid b) ∧ (r = true ↔ (absUuid a).key = (absUuid b).key)) := by
  obtain ⟨r, h, h1, h2⟩ := ok_of_spec (uuid_eq_spec a b)
  exact ⟨r, h, h1, h2, h2.trans ⟨fun e => by rw [e], fun e => key_injective e⟩⟩

/-- `uuid::UUID::cmp` -/
theorem uuid_cmp_refines (a b : uuid.UUID) :
    ∃ r, uuid.UUID.Insts.CoreCmpOrd.cmp a b = ok r ∧ (r = compare (absUuid a).key (absUuid b).key) :=
  ok_of_spec (uuid_cmp_spec a b)

/-- `uuid::UUID::partial_cmp` -/
theorem uuid_partial_cmp_refines (a b : uuid.UUID) :
    ∃ r, uuid.UUID.Insts.CoreCmpPartialOrdUUID.partial_cmp a b = ok r ∧
      (r = some (compare (absUuid a).key (absUuid b).key)) :=
  ok_of_spec (uuid_partial_cmp_spec a b)

/-- `uuid::UUID::from_str` -/
theorem from_str_refines (s : Str) :
    ∃ r, uuid.UUID.Insts.CoreStrTraitsFromStrUuidError.from_str s = ok r ∧ (okUuid r = UUID.parse? (String.ofList (absChars s.val)) ∧
      errValue r = textError (absChars s.val)) :=
  ok_of_spec (from_str_spec s)

/-- `uuid::issuer::UuidV7State::eq` -/
theorem v7_state_eq_refines (a b : uuid.issuer.UuidV7State) :
    ∃ r, uuid.issuer.UuidV7State.Insts.CoreCmpPartialEqUuidV7State.eq a b = ok r ∧ ((r = true ↔ a = b) ∧
      (V7wf a → V7wf b → (r = true ↔ absV7 a = absV7 b))) :=
  ok_of_spec (v7_state_eq_spec a b)

/-- `uuid::issuer::UuidV7State::new` -/
theorem v7_new_full_refines (a : U64) (b : U16) (c : U64) :
    ∃ r, uuid.issuer.UuidV7State.impl.new a b c = ok r ∧ ((okV7 r =
      (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then
        some ⟨Fin.ofNat _ a.val, Fin.ofNat _ b.val, Fin.ofNat _ c.val⟩ else none) ∧ okWf r) ∧
      errValue r = (if a.val < 2 ^ 48 ∧ b.val < 4096 ∧ c.val < 2 ^ 62 then none else some .OutOfRange)) :=
  ok_of_spec (v7_new_full_spec a b c)

/-- `uuid::issuer::UuidV7State::unix_ms` -/
theorem unix_ms_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    ∃ r, uuid.issuer.UuidV7State.impl.unix_ms x = ok r ∧ (r.val = (absV7 x).unixMs.val) :=
  ok_of_spec (unix_ms_spec x h)

/-- `uuid::issuer::UuidV7State::counter` -/
theorem counter_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    ∃ r, uuid.issuer.UuidV7State.impl.counter x = ok r ∧ (r.val = (absV7 x).randA.val) :=
  ok_of_spec (counter_spec x h)

/-- `uuid::issuer::UuidV7State::entropy` -/
theorem entropy_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    ∃ r, uuid.issuer.UuidV7State.impl.entropy x = ok r ∧ (r.val = (absV7 x).randB.val) :=
  ok_of_spec (entropy_spec x h)

/-- `uuid::issuer::UuidV7State::to_uuid` -/
theorem to_uuid_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) :
    ∃ r, uuid.issuer.UuidV7State.impl.to_uuid x = ok r ∧ (absUuid r = V7.pack (absV7 x)) :=
  ok_of_spec (to_uuid_spec x h)

/-- `uuid::issuer::UuidV7State::next` -/
theorem v7_next_full_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) (now entropy : U64) :
    ∃ r, uuid.issuer.UuidV7State.impl.next x now entropy = ok r ∧ ((okV7 r =
      (if now.val < 2 ^ 48 ∧ entropy.val < 2 ^ 62 then
        (absV7 x).next? (Fin.ofNat _ now.val) (Fin.ofNat _ entropy.val) else none) ∧ okWf r) ∧
      errValue r = nextError (absV7 x) now.val entropy.val) :=
  ok_of_spec (v7_next_full_spec x h now entropy)

/-- `uuid::issuer::UuidIssuer::empty` -/
theorem empty_refines :
    ∃ s, uuid.issuer.UuidIssuer.impl.empty = ok s ∧ (Represents s ([] : List V7)) :=
  ok_of_spec empty_spec

/-- `uuid::issuer::UuidIssuer::resume` -/
theorem resume_refines (x : uuid.issuer.UuidV7State) (h : V7wf x) (rev : U64) :
    ∃ r, uuid.issuer.UuidIssuer.impl.resume x rev = ok r ∧ (match r with
      | .Ok s => 0 < rev.val ∧ ∀ log : History, log.head? = some (absV7 x) →
          log.length = rev.val → Represents s log
      | .Err e => rev.val = 0 ∧ e = .StaleRevision) :=
  ok_of_spec (resume_spec x h rev)

/-- `uuid::issuer::UuidIssuer::newest` -/
theorem newest_refines (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log) :
    ∃ r, uuid.issuer.UuidIssuer.impl.newest s = ok r ∧ (r = s.last_issued ∧ r.map absV7 = log.head?) :=
  ok_of_spec (newest_spec s log hs)

/-- `uuid::issuer::UuidIssuer::revision` -/
theorem revision_refines (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log) :
    ∃ r, uuid.issuer.UuidIssuer.impl.revision s = ok r ∧ (r.val = log.length) :=
  ok_of_spec (revision_spec s log hs)

/-- `uuid::issuer::UuidIssuer::issue` -/
theorem issue_full_refines (s : uuid.issuer.UuidIssuer) (log : History) (hs : Represents s log)
    (rev now entropy : U64) :
    ∃ p, uuid.issuer.UuidIssuer.impl.issue s rev now entropy = ok p ∧ ((match p.1 with
      | .Ok u => ∃ x, issue? log rev.val now.val entropy.val = some x ∧
          absUuid u = V7.pack x ∧ Represents p.2 (commit log rev.val now.val entropy.val)
      | .Err _ => p.2 = s ∧
          (issue? log rev.val now.val entropy.val = none ∨ s.issued_count.val = 2 ^ 64 - 1)) ∧
      errValue p.1 = issueError log rev.val now.val entropy.val) :=
  ok_of_spec (issue_full_spec s log hs rev now entropy)

end UpCoreUuid.Headline
