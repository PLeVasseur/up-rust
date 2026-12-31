-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Owned
import UpCoreAttributes.Eq

/-!
# Address roles and the header constructors

An address type is built only for an address that holds its role, and the four constructors
return only headers that the specification's `valid` accepts. Their refusals are exact.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid
open UpCoreUri (absUUri)

namespace UpCoreAttributes
set_option linter.unnecessarySeqFocus false
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

/-! ## Address roles -/

/-- `TopicAddress::new` accepts exactly the well-formed, concrete `topic` addresses, and keeps the
address. -/
theorem topic_new_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.TopicAddress.impl.new u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ endpoint (some (absUUri u)) UUri.topic = true) ∧
      (∀ a, r = .Ok a → a.address = u) ∧
      (∀ e, r = .Err e → endpointVerdict .Topic u = .Err e) := by
  unfold attributes.endpoint.TopicAddress.impl.new
  rw [check_endpoint_eq]
  have h := endpointVerdict_ok u .Topic
  simp only [bind_ok]
  cases hv : endpointVerdict .Topic u with
  | Ok x =>
    rw [hv] at h
    refine ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h.mp rfl, fun _ => rfl⟩, ?_, by simp⟩
    intro a ha; cases ha; rfl
  | Err e =>
    rw [hv] at h
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => absurd (h.mpr hh) (by simp)⟩, by simp, ?_⟩
    intro e' he; cases he; rfl

theorem topic_uri_spec (a : attributes.endpoint.TopicAddress) :
    ∃ r, attributes.endpoint.TopicAddress.impl.uri a = ok r ∧ r = a.address ∧ absUUri r = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

theorem topic_clone_spec (a : attributes.endpoint.TopicAddress) :
    ∃ r, attributes.endpoint.TopicAddress.Insts.CoreCloneClone.clone a = ok r ∧ r = a ∧
      absUUri r.address = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

/-- `MethodAddress::new` accepts exactly the well-formed, concrete `method` addresses, and keeps the
address. -/
theorem method_new_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.MethodAddress.impl.new u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ endpoint (some (absUUri u)) UUri.method = true) ∧
      (∀ a, r = .Ok a → a.address = u) ∧
      (∀ e, r = .Err e → endpointVerdict .Method u = .Err e) := by
  unfold attributes.endpoint.MethodAddress.impl.new
  rw [check_endpoint_eq]
  have h := endpointVerdict_ok u .Method
  simp only [bind_ok]
  cases hv : endpointVerdict .Method u with
  | Ok x =>
    rw [hv] at h
    refine ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h.mp rfl, fun _ => rfl⟩, ?_, by simp⟩
    intro a ha; cases ha; rfl
  | Err e =>
    rw [hv] at h
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => absurd (h.mpr hh) (by simp)⟩, by simp, ?_⟩
    intro e' he; cases he; rfl

theorem method_uri_spec (a : attributes.endpoint.MethodAddress) :
    ∃ r, attributes.endpoint.MethodAddress.impl.uri a = ok r ∧ r = a.address ∧ absUUri r = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

theorem method_clone_spec (a : attributes.endpoint.MethodAddress) :
    ∃ r, attributes.endpoint.MethodAddress.Insts.CoreCloneClone.clone a = ok r ∧ r = a ∧
      absUUri r.address = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

/-- `ReplyAddress::new` accepts exactly the well-formed, concrete `reply` addresses, and keeps the
address. -/
theorem reply_new_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.ReplyAddress.impl.new u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ endpoint (some (absUUri u)) UUri.reply = true) ∧
      (∀ a, r = .Ok a → a.address = u) ∧
      (∀ e, r = .Err e → endpointVerdict .Reply u = .Err e) := by
  unfold attributes.endpoint.ReplyAddress.impl.new
  rw [check_endpoint_eq]
  have h := endpointVerdict_ok u .Reply
  simp only [bind_ok]
  cases hv : endpointVerdict .Reply u with
  | Ok x =>
    rw [hv] at h
    refine ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h.mp rfl, fun _ => rfl⟩, ?_, by simp⟩
    intro a ha; cases ha; rfl
  | Err e =>
    rw [hv] at h
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => absurd (h.mpr hh) (by simp)⟩, by simp, ?_⟩
    intro e' he; cases he; rfl

theorem reply_uri_spec (a : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.ReplyAddress.impl.uri a = ok r ∧ r = a.address ∧ absUUri r = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

theorem reply_clone_spec (a : attributes.endpoint.ReplyAddress) :
    ∃ r, attributes.endpoint.ReplyAddress.Insts.CoreCloneClone.clone a = ok r ∧ r = a ∧
      absUUri r.address = absUUri a.address := ⟨_, rfl, rfl, rfl⟩

/-- What `new` guarantees about an address: it holds its role. -/
def HoldsRole (role : attributes.endpoint.EndpointRole) (u : uri.UUri) : Prop :=
  endpointOf role (some (absUUri u)) = true

/-! ## Constructors -/

/-- The header with every field unset or zero. -/
def emptyRef : attributes.header.UAttributesRef where
  kind := none
  id := none
  source := none
  sink := none
  priority := 0#i32
  ttl := 0#u32
  permission_level := none
  token := none
  request_id := none
  commstatus := none
  traceparent := none
  encoding := none

/-- The header that `publish` builds. -/
def publishRef (i : uuid.UUID) (source : uri.UUri) : attributes.header.UAttributesRef :=
  { emptyRef with kind := some .Publish, id := some i, source := some source }

/-- The header that `notification` builds. -/
def notificationRef (i : uuid.UUID) (source sink : uri.UUri) : attributes.header.UAttributesRef :=
  { emptyRef with
    kind := some .Notification, id := some i, source := some source, sink := some sink }

/-- The header that `request` builds, with the priority of CS4. -/
def requestRef (i : uuid.UUID) (source sink : uri.UUri) (ttl : U32) :
    attributes.header.UAttributesRef :=
  { emptyRef with
    kind := some .Request, id := some i, source := some source, sink := some sink,
    priority := 5#i32, ttl := ttl }

/-- The header that `response` builds from a request. -/
def responseRef (i : uuid.UUID) (q : attributes.header.UAttributesRef) :
    attributes.header.UAttributesRef :=
  { emptyRef with
    kind := some .Response, id := some i, source := q.sink, sink := q.source,
    priority := q.priority, ttl := q.ttl, request_id := q.id }

theorem addressCheck_holds {role : attributes.endpoint.EndpointRole} {u : uri.UUri}
    (h : HoldsRole role u) (missing : Reason)
    (refused : attributes.endpoint.EndpointError → Reason) :
    addressCheck missing refused role (some u) = .Ok () :=
  (addressCheck_ok missing refused role (some u)).mpr h

theorem five_eq : absI32 5#i32 = originatePriority none := by decide

private theorem same_uuid_abs_spec (i : uuid.UUID) (o : Option uuid.UUID) :
    ∃ b, attributes.header.same_uuid (some i) o = ok b ∧
      (b = true ↔ some (absUuid i) = o.map absUuid) := by
  obtain ⟨b, hb, hi⟩ := same_uuid_spec (some i) o
  refine ⟨b, hb, ?_⟩
  cases o with
  | none => simpa using hi
  | some q =>
    obtain ⟨b', _, h1, h2⟩ := ok_of_spec (uuid_eq_spec i q)
    constructor
    · intro h
      have heq : i = q := Option.some.inj (hi.mp h)
      exact congrArg (fun u => some (absUuid u)) heq
    · intro h
      have habs : absUuid i = absUuid q := Option.some.inj h
      exact hi.mpr (congrArg some (h1.mp (h2.mpr habs)))

/-- `publish` from a topic returns the Publish header, which is valid, or `InvalidId`. -/
theorem publish_spec (i : uuid.UUID) (source : attributes.endpoint.TopicAddress)
    (hs : HoldsRole .Topic source.address) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.publish i source = ok r ∧
      r = (if (absUuid i).isV7 then .Ok (publishRef i source.address) else .Err .InvalidId) ∧
      ∀ v, r = .Ok v → valid (absView v) false = true ∧ (absView v).kind = .publish ∧
        (absView v).id = some (absUuid i) ∧
        (absView v).source = some (absUUri source.address) := by
  have e : attributes.endpoint.UAttributesRef.impl.publish i source =
      ok (if (absUuid i).isV7 then .Ok (publishRef i source.address) else .Err .InvalidId) := by
    unfold attributes.endpoint.UAttributesRef.impl.publish
    rw [uuid_is_uprotocol_eq, bind_ok]
    cases (absUuid i).isV7
    · rfl
    · simp only [↓reduceIte, empty_eq, bind_ok]; rfl
  have hv : verdict .KnownPrefix (publishRef i source.address) false =
      if (absUuid i).isV7 then .Ok () else .Err .InvalidId := by
    have h0 : priorityInDomain (absI32 0#i32) = true := by decide
    simp only [verdict, shapeCheck, publishRef, emptyRef, absView, sourceRole, sinkCheck,
      addressCheck_holds hs, publishSinkCheck, fieldsCheck, noReplyCheck, noAuthCheck, h0, require,
      next, idCheck, encodingCheck, Option.map_none, Option.map_some, Option.isNone_none,
      ↓reduceIte]
    split_ifs <;> rfl
  refine ⟨_, e, rfl, ?_⟩
  intro v h
  cases h7 : (absUuid i).isV7 with
  | false => simp [h7] at h
  | true =>
    simp only [h7, ↓reduceIte, core.result.Result.Ok.injEq] at h
    subst h
    simp only [h7, ↓reduceIte] at hv
    exact ⟨(verdict_ok_iff .KnownPrefix _ false).mp hv, rfl, rfl, rfl⟩

/-- `notification` from a topic to a reply endpoint returns the Notification header, which is
valid, or `InvalidId`. -/
theorem notification_spec (i : uuid.UUID) (source : attributes.endpoint.TopicAddress)
    (sink : attributes.endpoint.ReplyAddress) (hs : HoldsRole .Topic source.address)
    (hk : HoldsRole .Reply sink.address) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.notification i source sink = ok r ∧
      r = (if (absUuid i).isV7 then .Ok (notificationRef i source.address sink.address)
        else .Err .InvalidId) ∧
      ∀ v, r = .Ok v → valid (absView v) false = true ∧ (absView v).kind = .notification ∧
        (absView v).id = some (absUuid i) ∧
        (absView v).source = some (absUUri source.address) ∧
        (absView v).sink = some (absUUri sink.address) := by
  have e : attributes.endpoint.UAttributesRef.impl.notification i source sink =
      ok (if (absUuid i).isV7 then .Ok (notificationRef i source.address sink.address)
        else .Err .InvalidId) := by
    unfold attributes.endpoint.UAttributesRef.impl.notification
    rw [uuid_is_uprotocol_eq, bind_ok]
    cases (absUuid i).isV7
    · rfl
    · simp only [↓reduceIte, empty_eq, bind_ok]; rfl
  have hv : verdict .KnownPrefix (notificationRef i source.address sink.address) false =
      if (absUuid i).isV7 then .Ok () else .Err .InvalidId := by
    have h0 : priorityInDomain (absI32 0#i32) = true := by decide
    simp only [verdict, shapeCheck, notificationRef, emptyRef, absView, sourceRole, sinkCheck,
      addressCheck_holds hs, addressCheck_holds hk, fieldsCheck, noReplyCheck, noAuthCheck, h0,
      require, next, idCheck, encodingCheck, Option.map_none, Option.map_some,
      Option.isNone_none, ↓reduceIte]
    split_ifs <;> rfl
  refine ⟨_, e, rfl, ?_⟩
  intro v h
  cases h7 : (absUuid i).isV7 with
  | false => simp [h7] at h
  | true =>
    simp only [h7, ↓reduceIte, core.result.Result.Ok.injEq] at h
    subst h
    simp only [h7, ↓reduceIte] at hv
    exact ⟨(verdict_ok_iff .KnownPrefix _ false).mp hv, rfl, rfl, rfl, rfl⟩

/-- `request` from a reply endpoint to a method returns the Request header, which is valid and
has the priority `originatePriority none`. It refuses a zero time to live, then an identifier that
is not a uProtocol UUID. `source` and `sink` land in the fields of those names. -/
theorem request_spec (i : uuid.UUID) (source : attributes.endpoint.ReplyAddress)
    (sink : attributes.endpoint.MethodAddress) (ttl : U32)
    (hs : HoldsRole .Reply source.address) (hk : HoldsRole .Method sink.address) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.request i source sink ttl = ok r ∧
      r = (if ttl.val = 0 then .Err .MissingTtl
        else if (absUuid i).isV7 then .Ok (requestRef i source.address sink.address ttl)
        else .Err .InvalidId) ∧
      ∀ v, r = .Ok v → valid (absView v) false = true ∧ (absView v).kind = .request ∧
        (absView v).id = some (absUuid i) ∧
        (absView v).source = some (absUUri source.address) ∧
        (absView v).sink = some (absUUri sink.address) ∧
        (absView v).priority = originatePriority none ∧ (absView v).ttl = absU32 ttl := by
  have e : attributes.endpoint.UAttributesRef.impl.request i source sink ttl =
      ok (if ttl.val = 0 then .Err .MissingTtl
        else if (absUuid i).isV7 then .Ok (requestRef i source.address sink.address ttl)
        else .Err .InvalidId) := by
    unfold attributes.endpoint.UAttributesRef.impl.request
    simp only [UScalar.eq_equiv, show (0#u32).val = 0 from rfl]
    by_cases hz : ttl.val = 0
    · simp [hz]
    · simp only [hz, ↓reduceIte, uuid_is_uprotocol_eq, bind_ok]
      cases (absUuid i).isV7
      · rfl
      · have h1 : attributes.kind.UPriority.impl.originate none = ok .CS4 := rfl
        have h2 : attributes.kind.UPriority.impl.to_i32 .CS4 = ok 5#i32 := by
          unfold attributes.kind.UPriority.impl.to_i32
          rw [rank_eq]
          simp only [bind_ok]
          rfl
        simp only [↓reduceIte, h1, h2, empty_eq, bind_ok]
        rfl
  have hv : verdict .KnownPrefix (requestRef i source.address sink.address ttl) false =
      if ttl.val = 0 then .Err .MissingTtl
      else if (absUuid i).isV7 then .Ok () else .Err .InvalidId := by
    have h0 : priorityInDomain (absI32 5#i32) = true := by decide
    have h1 : rpcPriority (absI32 5#i32) = true := by decide
    have h2 : (absU32 ttl).val = ttl.val := rfl
    simp only [verdict, shapeCheck, requestRef, emptyRef, absView, sourceRole, sinkCheck,
      addressCheck_holds hs, addressCheck_holds hk, fieldsCheck, noReplyCheck, h0, h1, h2,
      require, next, idCheck, encodingCheck, Option.map_none, Option.map_some,
      Option.isNone_none, ↓reduceIte]
    by_cases hz : ttl.val = 0
    · simp [hz]
    · have : ttl.val > 0 := by omega
      simp only [hz, this, decide_true, ↓reduceIte]
      split_ifs <;> rfl
  refine ⟨_, e, rfl, ?_⟩
  intro v h
  by_cases hz : ttl.val = 0
  · simp [hz] at h
  · cases h7 : (absUuid i).isV7 with
    | false => simp [hz, h7] at h
    | true =>
      simp only [hz, h7, ↓reduceIte, core.result.Result.Ok.injEq] at h
      subst h
      simp only [hz, h7, ↓reduceIte] at hv
      exact ⟨(verdict_ok_iff .KnownPrefix _ false).mp hv, rfl, rfl, rfl, rfl, five_eq, rfl⟩

theorem response_eq (i : uuid.UUID) (q : attributes.header.UAttributesRef) :
    attributes.endpoint.UAttributesRef.impl.response i q = ok (
      match q.kind with
      | some .Request =>
        match verdict .KnownPrefix q q.encoding.isSome with
        | .Ok _ =>
          if (absUuid i).isV7 ∧ some (absUuid i) ≠ q.id.map absUuid then
            .Ok (responseRef i q)
          else .Err .InvalidId
        | .Err e => .Err e
      | _ => .Err .NotRequest) := by
  unfold attributes.endpoint.UAttributesRef.impl.response
  rcases hk : q.kind with _ | k
  · rfl
  · cases k <;> try rfl
    simp only [core.option.Option.is_some, validate_eq, bind_ok]
    cases verdict .KnownPrefix q q.encoding.isSome with
    | Err e => rfl
    | Ok x =>
      simp only [uuid_is_uprotocol_eq, bind_ok]
      cases h7 : (absUuid i).isV7 with
      | false => simp
      | true =>
        obtain ⟨b, hb, hi⟩ := same_uuid_abs_spec i q.id
        simp only [↓reduceIte, hb, bind_ok, true_and]
        cases b with
        | true =>
          have hsame : some (absUuid i) = q.id.map absUuid := hi.mp rfl
          simp [hsame]
        | false =>
          have hne : some (absUuid i) ≠ q.id.map absUuid := fun h => by
            have := hi.mpr h; cases this
          simp [hne, empty_eq, bind_ok]
          rfl

/-- For a valid request, only the new identifier can make the response invalid. -/
theorem response_verdict (i : uuid.UUID) (q : attributes.header.UAttributesRef)
    (hk : q.kind = some .Request)
    (hq : verdict .KnownPrefix q q.encoding.isSome = .Ok ()) :
    verdict .KnownPrefix (responseRef i q) false =
      if (absUuid i).isV7 then .Ok () else .Err .InvalidId := by
  simp only [verdict, next_ok, shapeCheck, hk, sinkCheck, sourceRole, addressCheck_ok] at hq
  obtain ⟨hp, ⟨hs, ht, _⟩, hid, _⟩ := hq
  have hs' : addressCheck .MissingSink .InvalidSink .Reply q.source = .Ok () :=
    (addressCheck_ok _ _ _ _).mpr hs
  have ht' : addressCheck .MissingSource .InvalidSource .Method q.sink = .Ok () :=
    (addressCheck_ok _ _ _ _).mpr ht
  have hid' : idCheck .MissingRequestId .InvalidRequestId (q.id.map absUuid) = .Ok () :=
    (idCheck_ok _ _ _).mpr ((idCheck_ok _ _ _).mp hid)
  have hp' : require (priorityInDomain (absI32 q.priority)) attributes.validate.UAttributesValidationError.PriorityOutOfRange =
      .Ok () := hp
  simp only [verdict, shapeCheck, responseRef, emptyRef, absView, sourceRole, sinkCheck,
    fieldsCheck, noAuthCheck, hp', hs', ht', hid', next, encodingCheck,
    Option.map_none, Option.map_some, Option.isNone_none]
  simp only [require, ↓reduceIte, idCheck]
  split_ifs <;> rfl

/-- `response` answers a valid Request and refuses everything else: `NotRequest` for another
type, the first rule that the request breaks, or `InvalidId` when `i` is not a uProtocol UUID or
matches `q.id`. The response is valid, has `(absView v).id ≠ (absView q).id`, and copies the
correlation identifier, the reversed addresses, the priority and the time to live from the request:
the provider duties that the specification calls `Rpc.providerReply`. -/
theorem response_spec (i : uuid.UUID) (q : attributes.header.UAttributesRef) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.response i q = ok r ∧
      r = (match q.kind with
        | some .Request =>
          match verdict .KnownPrefix q q.encoding.isSome with
          | .Ok _ =>
            if (absUuid i).isV7 ∧ some (absUuid i) ≠ q.id.map absUuid then
              .Ok (responseRef i q)
            else .Err .InvalidId
          | .Err e => .Err e
        | _ => .Err .NotRequest) ∧
      ∀ v, r = .Ok v →
        valid (absView q) (absView q).encoding.isSome = true ∧ valid (absView v) false = true ∧
        (absView q).kind = .request ∧ (absView v).kind = .response ∧
        (absView v).id = some (absUuid i) ∧ (absView v).id ≠ (absView q).id ∧
        (absView v).requestId = (absView q).id ∧
        (absView v).source = (absView q).sink ∧ (absView v).sink = (absView q).source ∧
        (absView v).priority = (absView q).priority ∧ (absView v).ttl = (absView q).ttl := by
  refine ⟨_, response_eq i q, rfl, ?_⟩
  intro v h
  rcases hk : q.kind with _ | k
  · rw [hk] at h; cases h
  · rw [hk] at h
    cases k <;> try cases h
    cases hv : verdict .KnownPrefix q q.encoding.isSome with
    | Err e => rw [hv] at h; cases h
    | Ok x =>
      rw [hv] at h
      by_cases hc : (absUuid i).isV7 = true ∧ some (absUuid i) ≠ q.id.map absUuid
      · simp [hc.1, hc.2] at h
        subst h
        have hrv := response_verdict i q hk hv
        simp only [hc.1, ↓reduceIte] at hrv
        have he : (absView q).encoding.isSome = q.encoding.isSome := by simp [absView]
        refine ⟨?_, (verdict_ok_iff .KnownPrefix _ false).mp hrv,
          by simp [absView, hk, absKind], rfl, rfl, hc.2, rfl, rfl, rfl, rfl, rfl⟩
        rw [he]
        exact (verdict_ok_iff .KnownPrefix q q.encoding.isSome).mp hv
      · simp only [hc, ↓reduceIte] at h; cases h

end UpCoreAttributes
