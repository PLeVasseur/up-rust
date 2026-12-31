-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Owned

/-!
# Equality: every `PartialEq` that the crate itself uses

Each `eq` returns for every input and decides a stated relation:

* `UMessageType`, `UPriority` and `EncodingId` decide Lean equality, and equality of their
  specification denotations;
* a borrowed header decides `RefSame`: Lean equality of every field except the two addresses,
  which use the address equality C6 proves for `UUri::eq` (`uuriEqB`: equal entity, major,
  resource and active authority bytes). Under C6's authority invariant this is equality of the
  specification headers (`ref_eq_abs`);
* an owned header compares as the header it lends, and messages compare headers and payload bytes.

The derived equalities of the error, rule, class, address and decision types exist only outside
`--cfg charon`; `tests/api_contract.rs` and `tests/attributes.rs` cover them.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid
open UpCoreUri (absUUri AuthorityWf)

namespace UpCoreAttributes
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-- Two optional values are both absent, or both present and related by `R`. -/
def OptRel {α : Type} (R : α → α → Prop) : Option α → Option α → Prop
  | some a, some b => R a b
  | none, none => True
  | _, _ => False

theorem optRel_eq {α : Type} (l r : Option α) : OptRel (· = ·) l r ↔ l = r := by
  cases l <;> cases r <;> simp [OptRel]

/-! ## Enumerations and scalars -/

theorem message_type_eq_spec (a b : attributes.kind.UMessageType) :
    ∃ r, attributes.kind.UMessageType.Insts.CoreCmpPartialEqUMessageType.eq a b = ok r ∧
      (r = true ↔ a = b) ∧ (r = true ↔ absKind (some a) = absKind (some b)) := by
  cases a <;> cases b <;>
    simp [attributes.kind.UMessageType.Insts.CoreCmpPartialEqUMessageType.eq,
      attributes.kind.UMessageType.impl.to_i32, absKind]

theorem priority_eq_spec (a b : attributes.kind.UPriority) :
    ∃ r, attributes.kind.UPriority.Insts.CoreCmpPartialEqUPriority.eq a b = ok r ∧
      (r = true ↔ a = b) ∧ (r = true ↔ absPriority (some a) = absPriority (some b)) := by
  cases a <;> cases b <;>
    simp [attributes.kind.UPriority.Insts.CoreCmpPartialEqUPriority.eq, rank_eq, rankOf,
      absPriority]

theorem encoding_id_eq_spec (a b : attributes.encoding.EncodingId) :
    ∃ r, attributes.encoding.EncodingId.Insts.CoreCmpPartialEqEncodingId.eq a b = ok r ∧
      (r = true ↔ a = b) ∧ (r = true ↔ absU16 a = absU16 b) :=
  ⟨_, rfl, by simp, by simp [absU16_inj]⟩

/-! ## The real `UUID` and `UUri` equalities, from C5 and C6 -/

theorem uuid_eq_iff (a b : uuid.UUID) :
    ∃ r, uuid.UUID.Insts.CoreCmpPartialEqUUID.eq a b = ok r ∧ (r = true ↔ a = b) := by
  obtain ⟨r, hr, hp, _⟩ := ok_of_spec (uuid_eq_spec a b)
  exact ⟨r, hr, hp⟩

theorem absUuid_inj {a b : uuid.UUID} : absUuid a = absUuid b ↔ a = b := by
  obtain ⟨r, _, h1, h2⟩ := ok_of_spec (uuid_eq_spec a b)
  rw [← h1, h2]

/-- The address equality C6 proves for `UUri::eq`. -/
def uuriEqB (u v : uri.UUri) : Bool :=
  u.entity_field.packed == v.entity_field.packed &&
    u.major_field == v.major_field &&
    u.resource_field == v.resource_field &&
    (u.authority_field.byte_len == v.authority_field.byte_len &&
      UpCoreUri.absAuthorityBytes u.authority_field ==
        UpCoreUri.absAuthorityBytes v.authority_field)

/-- Two Rust addresses are equal for `UUri::eq`. -/
def UUriSame (u v : uri.UUri) : Prop := uuriEqB u v = true

theorem uuri_eq_eq (u v : uri.UUri) :
    uri.UUri.Insts.CoreCmpPartialEqUUri.eq u v = ok (uuriEqB u v) := by
  obtain ⟨r, hr, hp, _⟩ := ok_of_spec (UpCoreUri.UUri.eq_spec u v)
  rw [hr, hp]; rfl

theorem uuriSame_abs (u v : uri.UUri) (hu : AuthorityWf u.authority_field)
    (hv : AuthorityWf v.authority_field) : UUriSame u v ↔ absUUri u = absUUri v := by
  obtain ⟨r, hr, hp, hw⟩ := ok_of_spec (UpCoreUri.UUri.eq_spec u v)
  have h1 : r = uuriEqB u v := hp
  have h2 := hw hu hv
  unfold UUriSame
  rw [← h1, h2, beq_iff_eq]

/-! ## The private option comparisons -/

theorem same_kind_spec (l r : Option attributes.kind.UMessageType) :
    ∃ b, attributes.header.same_kind l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_kind
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · obtain ⟨b, hb, hi, _⟩ := message_type_eq_spec x y
    exact ⟨b, hb, by simp [hi]⟩

theorem same_uuid_spec (l r : Option uuid.UUID) :
    ∃ b, attributes.header.same_uuid l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_uuid
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · obtain ⟨b, hb, hi⟩ := uuid_eq_iff x y
    exact ⟨b, hb, by simp [hi]⟩

theorem same_uuri_spec (l r : Option uri.UUri) :
    ∃ b, attributes.header.same_uuri l r = ok b ∧ (b = true ↔ OptRel UUriSame l r) := by
  unfold attributes.header.same_uuri
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · exact ⟨_, uuri_eq_eq x y, by simp [OptRel, UUriSame]⟩

theorem same_u32_spec (l r : Option U32) :
    ∃ b, attributes.header.same_u32 l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_u32
  rcases l with _ | x <;> rcases r with _ | y <;> exact ⟨_, rfl, by simp⟩

theorem status_code_eq_iff (a b : status.UStatusCode) :
    ∃ r, status.UStatusCode.Insts.CoreCmpPartialEqUStatusCode.eq a b = ok r ∧
      (r = true ↔ a = b) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (status_code_eq_spec a b)
  refine ⟨r, hr, ?_⟩
  rw [hp, decide_eq_true_iff, absI32_inj]
  cases a; cases b; simp

theorem same_status_spec (l r : Option status.UStatusCode) :
    ∃ b, attributes.header.same_status l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_status
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · obtain ⟨b, hb, hi⟩ := status_code_eq_iff x y
    exact ⟨b, hb, by simp [hi]⟩

theorem same_text_spec (l r : Option (Slice U8)) :
    ∃ b, attributes.header.same_text l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_text
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · obtain ⟨r, hr, hp⟩ := ok_of_spec (bytes_eq_spec x y)
    exact ⟨r, hr, by simp [hp]⟩

theorem same_encoding_spec (l r : Option attributes.encoding.EncodingId) :
    ∃ b, attributes.header.same_encoding l r = ok b ∧ (b = true ↔ l = r) := by
  unfold attributes.header.same_encoding
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · exact ⟨_, rfl, by simp⟩
  · obtain ⟨b, hb, hi, _⟩ := encoding_id_eq_spec x y
    exact ⟨b, hb, by simp [hi]⟩

/-! ## Headers -/

/-- One step of a short-circuit `&&` chain. -/
theorem chain_step {b : Bool} {P Q : Prop} (hb : b = true ↔ P) {x : Result Bool}
    (hx : ∃ r, x = ok r ∧ (r = true ↔ Q)) :
    ∃ r, (if b = true then x else ok false) = ok r ∧ (r = true ↔ P ∧ Q) := by
  obtain ⟨r, hr, hq⟩ := hx
  cases b
  · exact ⟨false, by simp, by simp [← hb]⟩
  · exact ⟨r, by simp [hr], by simp [← hb, hq]⟩

/-- One step of a short-circuit `&&` chain on a decided proposition. -/
theorem chain_step_prop {p : Prop} [Decidable p] {Q : Prop} {x : Result Bool}
    (hx : ∃ r, x = ok r ∧ (r = true ↔ Q)) :
    ∃ r, (if p then x else ok false) = ok r ∧ (r = true ↔ p ∧ Q) := by
  obtain ⟨r, hr, hq⟩ := hx
  by_cases hp : p
  · exact ⟨r, by simp [hp, hr], by simp [hp, hq]⟩
  · exact ⟨false, by simp [hp], by simp [hp]⟩

/-- Field-wise equality of two borrowed headers, with `UUri::eq` on the addresses. -/
def RefSame (a b : attributes.header.UAttributesRef) : Prop :=
  a.kind = b.kind ∧ a.id = b.id ∧ OptRel UUriSame a.source b.source ∧
    OptRel UUriSame a.sink b.sink ∧ a.priority = b.priority ∧ a.ttl = b.ttl ∧
    a.permission_level = b.permission_level ∧ a.token = b.token ∧ a.request_id = b.request_id ∧
    a.commstatus = b.commstatus ∧ a.traceparent = b.traceparent ∧ a.encoding = b.encoding

theorem ref_eq_same (a b : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq a b = ok r ∧
      (r = true ↔ RefSame a b) := by
  unfold attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq
  obtain ⟨b1, h1, i1⟩ := same_kind_spec a.kind b.kind
  obtain ⟨b2, h2, i2⟩ := same_uuid_spec a.id b.id
  obtain ⟨b3, h3, i3⟩ := same_uuri_spec a.source b.source
  obtain ⟨b4, h4, i4⟩ := same_uuri_spec a.sink b.sink
  obtain ⟨b5, h5, i5⟩ := same_u32_spec a.permission_level b.permission_level
  obtain ⟨b6, h6, i6⟩ := same_text_spec a.token b.token
  obtain ⟨b7, h7, i7⟩ := same_uuid_spec a.request_id b.request_id
  obtain ⟨b8, h8, i8⟩ := same_status_spec a.commstatus b.commstatus
  obtain ⟨b9, h9, i9⟩ := same_text_spec a.traceparent b.traceparent
  obtain ⟨b10, h10, i10⟩ := same_encoding_spec a.encoding b.encoding
  simp only [h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, bind_ok]
  exact chain_step i1 (chain_step i2 (chain_step i3 (chain_step i4 (chain_step_prop
    (chain_step_prop (chain_step i5 (chain_step i6 (chain_step i7 (chain_step i8
      (chain_step i9 ⟨b10, rfl, i10⟩))))))))))

/-- Every address of a header satisfies C6's authority invariant. -/
def AddrWf (a : attributes.header.UAttributesRef) : Prop :=
  (∀ u ∈ a.source, AuthorityWf u.authority_field) ∧ (∀ u ∈ a.sink, AuthorityWf u.authority_field)

theorem optRel_uuri_abs (l r : Option uri.UUri) (hl : ∀ u ∈ l, AuthorityWf u.authority_field)
    (hr : ∀ u ∈ r, AuthorityWf u.authority_field) :
    OptRel UUriSame l r ↔ l.map absUUri = r.map absUUri := by
  rcases l with _ | x <;> rcases r with _ | y
  · simp [OptRel]
  · simp [OptRel]
  · simp [OptRel]
  · simp only [OptRel, Option.map_some, Option.some.injEq]
    exact uuriSame_abs x y (hl x rfl) (hr y rfl)

theorem map_inj_iff {α β : Type} {f : α → β} (hf : Function.Injective f) (l r : Option α) :
    l.map f = r.map f ↔ l = r :=
  ⟨fun h => Option.map_injective hf h, fun h => by rw [h]⟩

theorem absKind_inj {a b : Option attributes.kind.UMessageType} : absKind a = absKind b ↔ a = b := by
  constructor
  · intro h
    rcases a with _ | x <;> rcases b with _ | y <;> (try cases x) <;> (try cases y) <;>
      first | rfl | cases h
  · intro h; rw [h]

/-- Under C6's authority invariant, `RefSame` is equality of the specification headers. -/
theorem ref_eq_abs (a b : attributes.header.UAttributesRef) (ha : AddrWf a) (hb : AddrWf b) :
    RefSame a b ↔ absView a = absView b := by
  have hs := optRel_uuri_abs a.source b.source ha.1 hb.1
  have hk := optRel_uuri_abs a.sink b.sink ha.2 hb.2
  have hU : Function.Injective absUuid := fun x y h => absUuid_inj.mp h
  have h32 : Function.Injective absU32 := fun x y h => absU32_inj.mp h
  have hi32 : Function.Injective fun c : status.UStatusCode => absI32 c.raw := fun x y h => by
    have := absI32_inj.mp h
    cases x; cases y; simp_all
  have h16 : Function.Injective absU16 := fun x y h => absU16_inj.mp h
  have hS : Function.Injective absString := fun x y h => absString_inj.mp h
  unfold RefSame absView
  simp only [Header.mk.injEq]
  rw [hs, hk, absKind_inj, map_inj_iff hU, map_inj_iff hU, absI32_inj, absU32_inj,
    map_inj_iff h32, map_inj_iff hS, map_inj_iff hi32, map_inj_iff hS, map_inj_iff h16]

/-- `==` on borrowed headers decides `RefSame`, and for addresses that a constructor built, equality
of the specification headers. -/
theorem attributes_ref_eq_spec (a b : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq a b = ok r ∧
      (r = true ↔ RefSame a b) ∧ (AddrWf a → AddrWf b → (r = true ↔ absView a = absView b)) := by
  obtain ⟨r, hr, hi⟩ := ref_eq_same a b
  exact ⟨r, hr, hi, fun h1 h2 => by rw [hi, ref_eq_abs _ _ h1 h2]⟩

/-- An owned header compares as the header it lends. -/
theorem attributes_eq_spec {N M : Usize} (a b : attributes.owned.UAttributes N M) :
    ∃ r, attributes.owned.UAttributes.Insts.CoreCmpPartialEqUAttributes.eq a b = ok r ∧
      (r = true ↔ RefSame (ownedView a) (ownedView b)) ∧
      (AddrWf (ownedView a) → AddrWf (ownedView b) →
        (r = true ↔ absView (ownedView a) = absView (ownedView b))) := by
  unfold attributes.owned.UAttributes.Insts.CoreCmpPartialEqUAttributes.eq
  simp only [source_eq, sink_eq, token_eq, traceparent_eq, bind_ok]
  obtain ⟨r, hr, hi⟩ := ref_eq_same (ownedView a) (ownedView b)
  refine ⟨r, ?_, hi, fun h1 h2 => by rw [hi, ref_eq_abs _ _ h1 h2]⟩
  rw [← hr]
  rfl

/-! ## Messages -/

theorem same_header_spec (l r : Option attributes.header.UAttributesRef) :
    ∃ b, attributes.header.same_header l r = ok b ∧ (b = true ↔ OptRel RefSame l r) := by
  unfold attributes.header.same_header
  rcases l with _ | x <;> rcases r with _ | y
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · exact ⟨_, rfl, by simp [OptRel]⟩
  · obtain ⟨b, hb, hi⟩ := ref_eq_same x y
    exact ⟨b, hb, by simp [OptRel, hi]⟩

/-- Equal headers (`RefSame`) and equal payload bytes. -/
def MsgSame (m n : attributes.header.UMessage) : Prop :=
  OptRel RefSame m.attributes n.attributes ∧ m.payload = n.payload

/-- Every address of a message satisfies C6's authority invariant. -/
def MsgAddrWf (m : attributes.header.UMessage) : Prop := ∀ v ∈ m.attributes, AddrWf v

theorem absPayload_inj {a b : Slice U8} : absPayload a = absPayload b ↔ a = b := by
  constructor
  · intro h
    refine Slice.ext _ _ (List.map_injective_iff.mpr ?_ h)
    intro x y hxy
    have := congrArg UInt8.toNat hxy
    have hx := u8_lt x
    have hy := u8_lt y
    simp only [UInt8.toNat_ofNat'] at this
    scalar_tac
  · intro h; rw [h]

/-- `==` on messages compares headers and payload bytes, and for addresses that a constructor
built, the specification messages. -/
theorem message_eq_spec (m n : attributes.header.UMessage) :
    ∃ r, attributes.header.UMessage.Insts.CoreCmpPartialEqUMessage.eq m n = ok r ∧
      (r = true ↔ MsgSame m n) ∧
      (MsgAddrWf m → MsgAddrWf n → (r = true ↔ absMessage m = absMessage n)) := by
  unfold attributes.header.UMessage.Insts.CoreCmpPartialEqUMessage.eq
  obtain ⟨b1, h1, i1⟩ := same_header_spec m.attributes n.attributes
  obtain ⟨b2, h2, i2⟩ := same_text_spec m.payload n.payload
  simp only [h1, bind_ok]
  obtain ⟨r, hr, hi⟩ := chain_step i1 ⟨b2, h2, i2⟩
  refine ⟨r, hr, hi, ?_⟩
  intro hm hn
  rw [hi]
  have hp : Function.Injective absPayload := fun x y h => absPayload_inj.mp h
  unfold absMessage
  simp only [UMessage.mk.injEq]
  rw [map_inj_iff hp]
  refine and_congr ?_ Iff.rfl
  unfold MsgAddrWf at hm hn
  rcases m with ⟨_ | x, _⟩ <;> rcases n with ⟨_ | y, _⟩ <;> simp only [OptRel, Option.map_none,
    Option.map_some, reduceCtorEq, Option.some.injEq]
  exact ref_eq_abs x y (hm x rfl) (hn y rfl)

end UpCoreAttributes
