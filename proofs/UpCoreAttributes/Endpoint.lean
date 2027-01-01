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

theorem request_typed_spec (i : uuid.UUID) (source : attributes.endpoint.ReplyAddress)
    (sink : attributes.endpoint.MethodAddress) (ttl : time.TtlMs)
    (hs : HoldsRole .Reply source.address) (hk : HoldsRole .Method sink.address) :
    ∃ r, attributes.endpoint.UAttributesRef.impl.request_typed i source sink ttl = ok r ∧
      r = (if ttl.val = 0 then .Err .MissingTtl
        else if (absUuid i).isV7 then .Ok (requestRef i source.address sink.address ttl)
        else .Err .InvalidId) ∧
      ∀ v, r = .Ok v → valid (absView v) false = true ∧ (absView v).kind = .request ∧
        (absView v).id = some (absUuid i) ∧
        (absView v).source = some (absUUri source.address) ∧
        (absView v).sink = some (absUUri sink.address) ∧
        (absView v).priority = originatePriority none ∧ (absView v).ttl = absU32 ttl := by
  simpa [attributes.endpoint.UAttributesRef.impl.request_typed, time.TtlMs.impl.as_millis] using
    request_spec i source sink ttl hs hk

theorem umessage_publish_spec (i : uuid.UUID) (source : attributes.endpoint.TopicAddress)
    (hs : HoldsRole .Topic source.address) :
    ∃ r, attributes.header.UMessage.impl.publish i source = ok r ∧
      r = (if (absUuid i).isV7 then .Ok ⟨some (publishRef i source.address), none⟩
        else .Err .InvalidId) ∧
      ∀ m, r = .Ok m → canSend (absMessage m) = true := by
  obtain ⟨r0, hr0, heq, hok⟩ := publish_spec i source hs
  unfold attributes.header.UMessage.impl.publish
  rw [hr0, bind_ok]
  cases h7 : (absUuid i).isV7 with
  | false =>
    have hr0' : r0 = .Err .InvalidId := by simpa [h7] using heq
    subst hr0'; exact ⟨_, rfl, by simp, by simp⟩
  | true =>
    have hr0' : r0 = .Ok (publishRef i source.address) := by simpa [h7] using heq
    have hv := (hok (publishRef i source.address) hr0').1
    subst hr0'
    refine ⟨.Ok ⟨some (publishRef i source.address), none⟩,
      by simp [attributes.header.UMessage.impl.new], by simp, ?_⟩
    intro m hm; cases hm
    simp [canSend, absMessage, hv]

theorem umessage_notification_spec (i : uuid.UUID) (source : attributes.endpoint.TopicAddress)
    (sink : attributes.endpoint.ReplyAddress) (hs : HoldsRole .Topic source.address)
    (hk : HoldsRole .Reply sink.address) :
    ∃ r, attributes.header.UMessage.impl.notification i source sink = ok r ∧
      r = (if (absUuid i).isV7 then .Ok ⟨some (notificationRef i source.address sink.address), none⟩
        else .Err .InvalidId) ∧
      ∀ m, r = .Ok m → canSend (absMessage m) = true := by
  obtain ⟨r0, hr0, heq, hok⟩ := notification_spec i source sink hs hk
  unfold attributes.header.UMessage.impl.notification
  rw [hr0, bind_ok]
  cases h7 : (absUuid i).isV7 with
  | false =>
    have hr0' : r0 = .Err .InvalidId := by simpa [h7] using heq
    subst hr0'; exact ⟨_, rfl, by simp, by simp⟩
  | true =>
    have hr0' : r0 = .Ok (notificationRef i source.address sink.address) := by simpa [h7] using heq
    have hv := (hok (notificationRef i source.address sink.address) hr0').1
    subst hr0'
    refine ⟨.Ok ⟨some (notificationRef i source.address sink.address), none⟩,
      by simp [attributes.header.UMessage.impl.new], by simp, ?_⟩
    intro m hm; cases hm
    simp [canSend, absMessage, hv]

theorem umessage_request_spec (i : uuid.UUID) (source : attributes.endpoint.ReplyAddress)
    (sink : attributes.endpoint.MethodAddress) (ttl : time.TtlMs)
    (hs : HoldsRole .Reply source.address) (hk : HoldsRole .Method sink.address) :
    ∃ r, attributes.header.UMessage.impl.request i source sink ttl = ok r ∧
      r = (if ttl.val = 0 then .Err .MissingTtl
        else if (absUuid i).isV7 then .Ok ⟨some (requestRef i source.address sink.address ttl), none⟩
        else .Err .InvalidId) ∧
      ∀ m, r = .Ok m → canSend (absMessage m) = true := by
  obtain ⟨r0, hr0, heq, hok⟩ := request_typed_spec i source sink ttl hs hk
  unfold attributes.header.UMessage.impl.request
  rw [hr0, bind_ok]
  by_cases hz : ttl.val = 0
  · have hr0' : r0 = .Err .MissingTtl := by simpa [hz] using heq
    subst hr0'; exact ⟨_, rfl, by simp [hz], by simp⟩
  · cases h7 : (absUuid i).isV7 with
    | false =>
      have hr0' : r0 = .Err .InvalidId := by simpa [hz, h7] using heq
      subst hr0'; exact ⟨_, rfl, by simp [hz], by simp⟩
    | true =>
      have hr0' : r0 = .Ok (requestRef i source.address sink.address ttl) := by
        simpa [hz, h7] using heq
      have hv := (hok (requestRef i source.address sink.address ttl) hr0').1
      subst hr0'
      refine ⟨.Ok ⟨some (requestRef i source.address sink.address ttl), none⟩,
        by simp [attributes.header.UMessage.impl.new], by simp [hz], ?_⟩
      intro m hm; cases hm
      simp [canSend, absMessage, hv]

theorem umessage_response_spec (i : uuid.UUID) (q : attributes.header.UAttributesRef) :
    ∃ r, attributes.header.UMessage.impl.response i q = ok r ∧
      (∀ m, r = .Ok m → m = ⟨some (responseRef i q), none⟩ ∧ canSend (absMessage m) = true) ∧
      (∀ e, r = .Err e → attributes.endpoint.UAttributesRef.impl.response i q = ok (.Err e)) := by
  obtain ⟨r0, hr0, heq, hok⟩ := response_spec i q
  unfold attributes.header.UMessage.impl.response
  cases r0 with
  | Err e =>
    exact ⟨.Err e, by simp [hr0], by simp, fun e' h => by cases h; exact hr0⟩
  | Ok v =>
    have hv := hok v rfl
    have hvr : v = responseRef i q := by
      rcases hk : q.kind with _ | k <;> rw [hk] at heq
      · cases heq
      · cases k <;> try cases heq
        cases hva : verdict .KnownPrefix q q.encoding.isSome with
        | Err _ => rw [hva] at heq; cases heq
        | Ok _ =>
          rw [hva] at heq
          by_cases hc : (absUuid i).isV7 = true ∧ some (absUuid i) ≠ q.id.map absUuid
          · rw [ite_eq_left hc] at heq
            exact core.result.Result.Ok.inj heq
          · rw [ite_eq_right hc] at heq
            cases heq
    subst hvr
    refine ⟨.Ok ⟨some (responseRef i q), none⟩,
      by simp [hr0, attributes.header.UMessage.impl.new], ?_, by simp⟩
    intro m hm; cases hm
    exact ⟨rfl, by simp [canSend, absMessage, hv.2.1]⟩

theorem umessage_response_to_spec (m : attributes.header.UMessage) (i : uuid.UUID) :
    ∃ r, attributes.header.UMessage.impl.response_to m i = ok r ∧
      (m.attributes = none → r = .Err .MissingAttributes) ∧
      (∀ q, m.attributes = some q →
        attributes.header.UMessage.impl.response i q = ok r) := by
  unfold attributes.header.UMessage.impl.response_to
  cases hm : m.attributes with
  | none =>
    exact ⟨.Err .MissingAttributes, rfl, fun _ => rfl, fun _ h => by cases h⟩
  | some q =>
    obtain ⟨r, hr, -, -⟩ := umessage_response_spec i q
    refine ⟨r, hr, (fun h => by cases h), ?_⟩
    intro q' hq; cases hq; exact hr

theorem endpoint_error_refusal_code_spec (e : attributes.endpoint.EndpointError) :
    attributes.endpoint.EndpointError.impl.refusal_code e =
      ok status.RefusalCode.impl.INVALID_ARGUMENT := rfl

theorem endpoint_error_to_status_code_spec (e : attributes.endpoint.EndpointError) :
    attributes.endpoint.EndpointError.impl.to_status_code e = ok ⟨3#i32⟩ := by
  simp [attributes.endpoint.EndpointError.impl.to_status_code,
    attributes.endpoint.EndpointError.impl.refusal_code,
    status.RefusalCode.impl.to_status_code, status.RefusalCode.impl.INVALID_ARGUMENT,
    status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

/-- Exact verdict of `check_local_endpoint`. -/
def localEndpointVerdict (role : attributes.endpoint.EndpointRole) (u : uri.UUri) :
    core.result.Result Unit attributes.endpoint.EndpointError :=
  if u.authority_field.byte_len.val = 0 then
    if (absUUri u).instanceId ≠ 0 then
      if (absUUri u).concrete then
        if roleHolds role (absUUri u) then .Ok () else .Err (roleRefusal role)
      else .Err .Wildcard
    else .Err (.Malformed .ZeroInstanceId)
  else .Err (.Malformed .InvalidAuthority)

theorem check_local_endpoint_spec (u : uri.UUri) (role : attributes.endpoint.EndpointRole) :
    ∃ r, attributes.endpoint.check_local_endpoint u role = ok r ∧
      r = localEndpointVerdict role u ∧
      (r = .Ok () ↔ u.authority_field.byte_len.val = 0 ∧
        (absUUri u).instanceId ≠ 0 ∧ (absUUri u).concrete ∧ roleHolds role (absUUri u) = true) := by
  unfold attributes.endpoint.check_local_endpoint localEndpointVerdict
  obtain ⟨b0, hb0, hb0_eq, -⟩ := ok_of_spec (UpCoreUri.UUri.has_unnamed_authority_spec u)
  rw [hb0, bind_ok]
  by_cases hlen : u.authority_field.byte_len.val = 0
  · have hb0t : b0 = true := by rw [hb0_eq]; simp [hlen]
    rw [hb0t, ite_eq_left rfl]
    obtain ⟨ei, hei, hei_eq⟩ := ok_of_spec (UpCoreUri.UUri.entity_id_spec u)
    rw [hei, bind_ok, hei_eq]
    obtain ⟨b1, hb1, hb1_eq⟩ := ok_of_spec (UpCoreUri.EntityId.is_valid_spec u.entity_field)
    rw [hb1, bind_ok]
    have hinst_eq : UpCoreUri.absEntityInstanceId u.entity_field = (absUUri u).instanceId := rfl
    rw [hinst_eq] at hb1_eq
    by_cases hinst : (absUUri u).instanceId ≠ 0
    · have hb1t : b1 = true := by rw [hb1_eq]; simp [hinst]
      rw [hb1t, ite_eq_left rfl, uuri_is_concrete_eq, bind_ok]
      by_cases hconc : (absUUri u).concrete
      · rw [decide_eq_true hconc, ite_eq_left rfl, check_role_eq]
        by_cases hrole : roleHolds role (absUUri u) = true
        · exact ⟨.Ok (), by simp [hrole], by simp [hlen, hinst, hconc, hrole],
            ⟨fun _ => ⟨hlen, hinst, hconc, hrole⟩, fun _ => rfl⟩⟩
        · exact ⟨.Err (roleRefusal role), by simp [hrole], by simp [hlen, hinst, hconc, hrole],
            by simp [hrole]⟩
      · exact ⟨.Err .Wildcard, by simp [hconc], by simp [hlen, hinst, hconc], by simp [hconc]⟩
    · have hb1f : b1 = false := by
        rw [hb1_eq]; simp [Classical.not_not.mp hinst]
      exact ⟨.Err (.Malformed .ZeroInstanceId), by simp [hb1f], by simp [hlen, hinst],
        by simp [hinst]⟩
  · have hb0f : b0 = false := by rw [hb0_eq]; simp [hlen]
    exact ⟨.Err (.Malformed .InvalidAuthority), by simp [hb0f], by simp [hlen], by simp [hlen]⟩

theorem topic_local_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.TopicAddress.impl.local u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ u.authority_field.byte_len.val = 0 ∧
        (absUUri u).instanceId ≠ 0 ∧ (absUUri u).concrete ∧ (absUUri u).topic) ∧
      (∀ e, r = .Err e → localEndpointVerdict .Topic u = .Err e) := by
  unfold attributes.endpoint.TopicAddress.impl.local
  obtain ⟨r0, hr0, heq, hok⟩ := check_local_endpoint_spec u .Topic
  rw [hr0, bind_ok]
  cases r0 with
  | Ok _ =>
    have h := hok.mp rfl
    simp only [roleHolds, decide_eq_true_eq] at h
    exact ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h, fun _ => rfl⟩, fun _ he => by cases he⟩
  | Err e =>
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => ?_⟩, fun e' he => by cases he; exact heq.symm⟩
    have := hok.mpr ⟨hh.1, hh.2.1, hh.2.2.1, by simp [roleHolds, hh.2.2.2]⟩
    cases this

theorem method_local_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.MethodAddress.impl.local u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ u.authority_field.byte_len.val = 0 ∧
        (absUUri u).instanceId ≠ 0 ∧ (absUUri u).concrete ∧ (absUUri u).method) ∧
      (∀ e, r = .Err e → localEndpointVerdict .Method u = .Err e) := by
  unfold attributes.endpoint.MethodAddress.impl.local
  obtain ⟨r0, hr0, heq, hok⟩ := check_local_endpoint_spec u .Method
  rw [hr0, bind_ok]
  cases r0 with
  | Ok _ =>
    have h := hok.mp rfl
    simp only [roleHolds, decide_eq_true_eq] at h
    exact ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h, fun _ => rfl⟩, fun _ he => by cases he⟩
  | Err e =>
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => ?_⟩, fun e' he => by cases he; exact heq.symm⟩
    have := hok.mpr ⟨hh.1, hh.2.1, hh.2.2.1, by simp [roleHolds, hh.2.2.2]⟩
    cases this

theorem reply_local_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.ReplyAddress.impl.local u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ u.authority_field.byte_len.val = 0 ∧
        (absUUri u).instanceId ≠ 0 ∧ (absUUri u).concrete ∧ (absUUri u).reply) ∧
      (∀ e, r = .Err e → localEndpointVerdict .Reply u = .Err e) := by
  unfold attributes.endpoint.ReplyAddress.impl.local
  obtain ⟨r0, hr0, heq, hok⟩ := check_local_endpoint_spec u .Reply
  rw [hr0, bind_ok]
  cases r0 with
  | Ok _ =>
    have h := hok.mp rfl
    simp only [roleHolds, decide_eq_true_eq] at h
    exact ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => h, fun _ => rfl⟩, fun _ he => by cases he⟩
  | Err e =>
    refine ⟨.Err e, rfl, ⟨by simp, fun hh => ?_⟩, fun e' he => by cases he; exact heq.symm⟩
    have := hok.mpr ⟨hh.1, hh.2.1, hh.2.2.1, by simpa [roleHolds] using hh.2.2.2⟩
    cases this

theorem authority_sink_new_spec (u : uri.UUri) :
    ∃ r, attributes.endpoint.AuthoritySink.impl.new u = ok r ∧
      (r = .Ok ⟨u⟩ ↔ publishSink (some (absUUri u)) = true) ∧
      (∀ e, r = .Err e → publishSinkCheck (some u) = .Err e) := by
  unfold attributes.endpoint.AuthoritySink.impl.new
  obtain ⟨r0, hr0, heq, hok⟩ := check_publish_sink_spec u
  rw [hr0, bind_ok]
  cases r0 with
  | Ok _ =>
    exact ⟨.Ok ⟨u⟩, rfl, ⟨fun _ => hok.mp rfl, fun _ => rfl⟩, fun _ he => by cases he⟩
  | Err e =>
    exact ⟨.Err e, rfl, ⟨by simp, fun hh => by cases (hok.mpr hh)⟩,
      fun e' he => by cases he; exact heq.symm⟩

theorem authority_sink_uri_spec (s : attributes.endpoint.AuthoritySink) :
    attributes.endpoint.AuthoritySink.impl.uri s = ok s.address := rfl

theorem rpc_priority_to_priority_spec (p : attributes.endpoint.RpcPriority) :
    attributes.endpoint.RpcPriority.impl.to_priority p = ok (match p with
      | .CS4 => .CS4 | .CS5 => .CS5 | .CS6 => .CS6) := by
  cases p <;> rfl

theorem rpc_priority_to_i32_spec (p : attributes.endpoint.RpcPriority) :
    ∃ r, attributes.endpoint.RpcPriority.impl.to_i32 p = ok r ∧
      rpcPriority (absI32 r) = true ∧
      absI32 r = Int32.ofNat (absPriority (some (match p with
        | .CS4 => .CS4 | .CS5 => .CS5 | .CS6 => .CS6))).rank := by
  cases p <;>
    simp only [attributes.endpoint.RpcPriority.impl.to_i32,
      attributes.endpoint.RpcPriority.impl.to_priority,
      attributes.kind.UPriority.impl.to_i32, attributes.kind.UPriority.impl.rank, bind_ok] <;>
    exact ⟨_, rfl, by decide, by decide⟩

theorem rpc_priority_from_priority_spec (p : attributes.kind.UPriority) :
    ∃ r, attributes.endpoint.RpcPriority.impl.from_priority p = ok r ∧
      (r.isSome = (absPriority (some p)).isRpcEligible) ∧
      (∀ rp, r = some rp → attributes.endpoint.RpcPriority.impl.to_priority rp = ok p) := by
  cases p <;> exact ⟨_, rfl, by decide, by simp [attributes.endpoint.RpcPriority.impl.to_priority]⟩

theorem response_to_spec (q : attributes.header.UAttributesRef) (i : uuid.UUID) :
    attributes.endpoint.UAttributesRef.impl.response_to q i =
      attributes.endpoint.UAttributesRef.impl.response i q := rfl

end UpCoreAttributes
