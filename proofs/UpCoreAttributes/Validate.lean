-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Address

/-!
# Send validation: the exact verdict, and that it accepts exactly the valid headers

`verdict` is the reason the validator gives, written as a cascade over the specification's
fields and predicates. `validate_with` computes it for every Rust header
(`validate_with_spec`), and it is `Ok` exactly when the specification's `validWith` holds
(`verdict_ok_iff`). So the validator accepts exactly the valid headers, every refusal names a rule
that the header breaks, and the first broken rule in the documented order is the one reported.

The proofs use the `uri` and `uuid` modules only through `UpCoreAttributes.Address` and C6's
`UUri.validate_spec`.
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

/-- A borrowed Rust header as the specification's `UAttributes`. -/
def absView (v : attributes.header.UAttributesRef) : UAttributes where
  kind := absKind v.kind
  id := v.id.map absUuid
  source := v.source.map absUUri
  sink := v.sink.map absUUri
  priority := absI32 v.priority
  ttl := absU32 v.ttl
  permissionLevel := v.permission_level.map absU32
  token := v.token.map absString
  requestId := v.request_id.map absUuid
  commstatus := v.commstatus.map fun c => absI32 c.raw
  traceparent := v.traceparent.map absString
  encoding := v.encoding.map absU16

/-- A Rust message as the specification's `UMessage`. -/
def absMessage (m : attributes.header.UMessage) : UMessage :=
  ⟨m.attributes.map absView, m.payload.map absPayload⟩

/-- Why a header or message was refused. -/
abbrev Reason := attributes.validate.UAttributesValidationError

/-- The result of a check. -/
abbrev Verdict := core.result.Result Unit Reason

/-- The first refusal of two checks in order. -/
def next (a b : Verdict) : Verdict :=
  match a with
  | .Ok _ => b
  | .Err e => .Err e

theorem next_ok (a b : Verdict) : next a b = .Ok () ↔ a = .Ok () ∧ b = .Ok () := by
  cases a <;> simp [next]

/-- `Ok` if `holds`, otherwise `reason`. -/
def require (holds : Bool) (reason : Reason) : Verdict := if holds then .Ok () else .Err reason

theorem require_ok (b : Bool) (e : Reason) : require b e = .Ok () ↔ b = true := by
  cases b <;> simp [require]

theorem require_ok_false (b : Bool) (e : Reason) : require (!b) e = .Ok () ↔ b = false := by
  cases b <;> simp [require]

/-! ## Endpoints -/

/-- The role predicate selected by a Rust `EndpointRole`, as a Boolean. -/
def roleHolds (role : attributes.endpoint.EndpointRole) (u : UUri) : Bool :=
  match role with
  | .Topic => decide u.topic
  | .Method => decide u.method
  | .Reply => decide u.reply

/-- The refusal for a resource outside the role. -/
def roleRefusal : attributes.endpoint.EndpointRole → attributes.endpoint.EndpointError
  | .Topic => .NotTopic
  | .Method => .NotMethod
  | .Reply => .NotReply

/-- `endpoint` for the role predicate that a Rust `EndpointRole` selects. -/
def endpointOf (role : attributes.endpoint.EndpointRole) (o : Option UUri) : Bool :=
  match role with
  | .Topic => endpoint o UUri.topic
  | .Method => endpoint o UUri.method
  | .Reply => endpoint o UUri.reply

theorem endpointOf_some (role : attributes.endpoint.EndpointRole) (u : UUri) :
    endpointOf role (some u) = (u.wellFormed && (decide u.concrete && roleHolds role u)) := by
  cases role <;> simp only [endpointOf, endpoint, Option.any_some, roleHolds, Bool.decide_and]

theorem endpointOf_none (role : attributes.endpoint.EndpointRole) : endpointOf role none = false := by
  cases role <;> rfl

/-- The exact result C6 proves for `UUri::validate`. -/
def addressVerdict (u : uri.UUri) : core.result.Result Unit uri.UUriError :=
  UpCoreUri.validity (decide (128 < u.authority_field.byte_len.val)) (absUUri u)

theorem uuri_validate_eq (u : uri.UUri) :
    uri.UUri.impl.validate u = ok (addressVerdict u) ∧
      (addressVerdict u = .Ok () ↔ (absUUri u).wellFormed = true) := by
  obtain ⟨r, hr, hp, hi, _⟩ := ok_of_spec (UpCoreUri.UUri.validate_spec u)
  have hp' : r = addressVerdict u := hp
  exact ⟨by rw [hr, hp'], by rw [← hp']; exact hi⟩

/-- Why an address cannot take a role: malformed, then a wildcard, then the resource. -/
def endpointVerdict (role : attributes.endpoint.EndpointRole) (u : uri.UUri) :
    core.result.Result Unit attributes.endpoint.EndpointError :=
  match addressVerdict u with
  | .Err e => .Err (.Malformed e)
  | .Ok _ =>
    if decide (absUUri u).concrete then
      if roleHolds role (absUUri u) then .Ok () else .Err (roleRefusal role)
    else .Err .Wildcard

theorem check_role_eq (u : uri.UUri) (role : attributes.endpoint.EndpointRole) :
    attributes.endpoint.check_role u role =
      ok (if roleHolds role (absUUri u) then .Ok () else .Err (roleRefusal role)) := by
  cases role <;>
    simp only [attributes.endpoint.check_role, roleHolds, roleRefusal, uuri_is_rpc_response_eq,
      uuri_is_rpc_method_eq, uuri_is_event_eq, bind_ok] <;> split_ifs <;> simp_all

/-- `check_endpoint` gives the exact verdict, `Ok` exactly for the specification's `endpoint`. -/
theorem check_endpoint_spec (u : uri.UUri) (role : attributes.endpoint.EndpointRole) :
    ∃ r, attributes.endpoint.check_endpoint u role = ok r ∧ r = endpointVerdict role u ∧
      (r = .Ok () ↔ endpointOf role (some (absUUri u)) = true) := by
  obtain ⟨h1, h2⟩ := uuri_validate_eq u
  refine ⟨endpointVerdict role u, ?_, rfl, ?_⟩
  · unfold attributes.endpoint.check_endpoint endpointVerdict
    rw [h1]
    simp only [bind_ok]
    cases addressVerdict u with
    | Err e => rfl
    | Ok x =>
      simp only [uuri_is_concrete_eq, check_role_eq, bind_ok]
      split_ifs <;> simp_all
  · rw [endpointOf_some]
    unfold endpointVerdict
    cases hv : addressVerdict u with
    | Err e =>
      have : ¬ (absUUri u).wellFormed = true := by rw [← h2, hv]; simp
      simp [this]
    | Ok x =>
      have : (absUUri u).wellFormed = true := by rw [← h2, hv]
      simp only [this, Bool.true_and]
      cases decide (absUUri u).concrete <;> cases roleHolds role (absUUri u) <;> simp

theorem check_endpoint_eq (u : uri.UUri) (role : attributes.endpoint.EndpointRole) :
    attributes.endpoint.check_endpoint u role = ok (endpointVerdict role u) := by
  obtain ⟨r, hr, hp, _⟩ := check_endpoint_spec u role
  rw [hr, hp]

theorem endpointVerdict_ok (u : uri.UUri) (role : attributes.endpoint.EndpointRole) :
    endpointVerdict role u = .Ok () ↔ endpointOf role (some (absUUri u)) = true := by
  obtain ⟨r, _, hp, hi⟩ := check_endpoint_spec u role
  rw [← hp, hi]

/-! ## The verdict -/

/-- A required source or sink in a role. -/
def addressCheck (missing : Reason) (refused : attributes.endpoint.EndpointError → Reason)
    (role : attributes.endpoint.EndpointRole) : Option uri.UUri → Verdict
  | none => .Err missing
  | some u =>
    match endpointVerdict role u with
    | .Ok _ => .Ok ()
    | .Err e => .Err (refused e)

theorem addressCheck_ok (missing : Reason)
    (refused : attributes.endpoint.EndpointError → Reason)
    (role : attributes.endpoint.EndpointRole) (o : Option uri.UUri) :
    addressCheck missing refused role o = .Ok () ↔ endpointOf role (o.map absUUri) = true := by
  cases o with
  | none => simp [addressCheck, endpointOf_none]
  | some u =>
    rw [Option.map_some, ← endpointVerdict_ok]
    simp only [addressCheck]
    cases endpointVerdict role u <;> simp

/-- The optional sink of a Publish. -/
def publishSinkCheck : Option uri.UUri → Verdict
  | none => .Ok ()
  | some u =>
    match addressVerdict u with
    | .Err e => .Err (.InvalidSink (.Malformed e))
    | .Ok _ => require (publishSink (some (absUUri u))) .SinkNotAuthorityOnly

theorem publishSinkCheck_ok (o : Option uri.UUri) :
    publishSinkCheck o = .Ok () ↔ publishSink (o.map absUUri) = true := by
  cases o with
  | none => simp [publishSinkCheck, publishSink]
  | some u =>
    obtain ⟨_, h2⟩ := uuri_validate_eq u
    simp only [publishSinkCheck, Option.map_some]
    cases hv : addressVerdict u with
    | Err e =>
      have : ¬ (absUUri u).wellFormed = true := by rw [← h2, hv]; simp
      simp [publishSink, this]
    | Ok x => exact require_ok _ _

/-- The role of the source for a message type. -/
def sourceRole : attributes.kind.UMessageType → attributes.endpoint.EndpointRole
  | .Request => .Reply
  | .Response => .Method
  | _ => .Topic

/-- The check of the sink for a message type. -/
def sinkCheck (k : attributes.kind.UMessageType) (o : Option uri.UUri) : Verdict :=
  match k with
  | .Publish => publishSinkCheck o
  | .Request => addressCheck .MissingSink .InvalidSink .Method o
  | _ => addressCheck .MissingSink .InvalidSink .Reply o

/-- No correlation identifier and no communication status. -/
def noReplyCheck (a : UAttributes) : Verdict :=
  next (require a.requestId.isNone .UnexpectedRequestId)
    (require a.commstatus.isNone .UnexpectedCommstatus)

/-- No permission level and no token. -/
def noAuthCheck (a : UAttributes) : Verdict :=
  next (require a.permissionLevel.isNone .UnexpectedPermissionLevel)
    (require a.token.isNone .UnexpectedToken)

/-- A present uProtocol UUID. -/
def idCheck (missing invalid : Reason) : Option UUID → Verdict
  | none => .Err missing
  | some i => require i.isV7 invalid

theorem idCheck_ok (missing invalid : Reason) (o : Option UUID) :
    idCheck missing invalid o = .Ok () ↔ o.any UUID.isV7 = true := by
  cases o with
  | none => simp [idCheck]
  | some i => exact require_ok _ _

/-- The fields that a message type requires or excludes. -/
def fieldsCheck (k : attributes.kind.UMessageType) (a : UAttributes) : Verdict :=
  match k with
  | .Request =>
    next (noReplyCheck a) (next (require (rpcPriority a.priority) .PriorityBelowRpc)
      (require (decide (a.ttl.val > 0)) .MissingTtl))
  | .Response => next (noAuthCheck a) (idCheck .MissingRequestId .InvalidRequestId a.requestId)
  | _ => next (noReplyCheck a) (noAuthCheck a)

/-- The verdict on `shape`. -/
def shapeCheck (v : attributes.header.UAttributesRef) : Verdict :=
  match v.kind with
  | none => .Err .MissingMessageType
  | some k =>
    next (addressCheck .MissingSource .InvalidSource (sourceRole k) v.source)
      (next (sinkCheck k v.sink) (fieldsCheck k (absView v)))

/-- An encoding exactly when there is a payload. -/
def encodingCheck (a : UAttributes) (hasPayload : Bool) : Verdict :=
  match a.encoding, hasPayload with
  | none, true => .Err .MissingEncoding
  | some _, false => .Err .UnexpectedEncoding
  | _, _ => .Ok ()

/-- Preserve the first trace failure even when a later field is invalid. -/
def traceCheck (rules : attributes.trace.TraceRules) : Option (Slice U8) → Verdict
  | none => .Ok ()
  | some t =>
    if t.length = 0 then .Ok ()
    else match traceVerdict (strictOf rules) (absText t) with
      | .Ok _ => .Ok ()
      | .Err e => .Err (.InvalidTraceparent e)

theorem traceCheck_ok (rules : attributes.trace.TraceRules) (v : attributes.header.UAttributesRef) :
    traceCheck rules v.traceparent = .Ok () ↔
      (absView v).traceparent.all (traceValueOptional (absRules rules)) = true := by
  have ht : (absView v).traceparent = v.traceparent.map absString := rfl
  rw [ht]
  cases v.traceparent with
  | none => simp [traceCheck]
  | some t =>
    have h := accepts_optional_eq rules t
    simp only [attributes.trace.TraceRules.impl.accepts_optional, core.slice.Slice.is_empty,
      bind_ok, accepts_eq] at h
    obtain ⟨r, hr, he, hs⟩ := rules_validate_spec rules t
    simp only [Option.map_some, Option.all_some, traceCheck, ← he]
    by_cases hz : t.length = 0
    · simpa [hz] using h
    · simp [hz] at h
      rw [← h, ← hs]
      cases r <;> simp [hz]

/-- The first rule that a header breaks, in the documented order. -/
def verdict (rules : attributes.trace.TraceRules) (v : attributes.header.UAttributesRef)
    (hasPayload : Bool) : Verdict :=
  next (require (priorityInDomain (absView v).priority) .PriorityOutOfRange)
    (next (shapeCheck v)
      (next (idCheck .MissingId .InvalidId (absView v).id)
        (next (traceCheck rules v.traceparent)
          (encodingCheck (absView v) hasPayload))))

theorem noReplyCheck_ok (a : UAttributes) :
    noReplyCheck a = .Ok () ↔ (a.requestId.isNone && a.commstatus.isNone) = true := by
  simp only [noReplyCheck, next_ok, require_ok, Bool.and_eq_true]

theorem noAuthCheck_ok (a : UAttributes) :
    noAuthCheck a = .Ok () ↔ (a.permissionLevel.isNone && a.token.isNone) = true := by
  simp only [noAuthCheck, next_ok, require_ok, Bool.and_eq_true]

/-- `shapeCheck` accepts exactly the specification's `shape`. -/
theorem shapeCheck_ok (v : attributes.header.UAttributesRef) :
    shapeCheck v = .Ok () ↔ shape (absView v) = true := by
  have hk : (absView v).kind = absKind v.kind := rfl
  have hs : (absView v).source = v.source.map absUUri := rfl
  have ht : (absView v).sink = v.sink.map absUUri := rfl
  unfold shapeCheck shape
  rcases h : v.kind with _ | k
  · simp [hk, h, absKind]
  · cases k <;>
      simp only [hk, h, absKind, next_ok, addressCheck_ok, sinkCheck, publishSinkCheck_ok,
        fieldsCheck, noReplyCheck_ok, noAuthCheck_ok, idCheck_ok, require_ok, sourceRole,
        endpointOf, hs, ht, Bool.and_eq_true, decide_eq_true_eq] <;> tauto

theorem encodingCheck_ok (a : UAttributes) (p : Bool) :
    encodingCheck a p = .Ok () ↔ (a.encoding.isSome == p) = true := by
  unfold encodingCheck
  cases a.encoding <;> cases p <;> simp

/-- The verdict is `Ok` exactly for the specification's `validWith`. -/
theorem verdict_ok_iff (rules : attributes.trace.TraceRules)
    (v : attributes.header.UAttributesRef) (hasPayload : Bool) :
    verdict rules v hasPayload = .Ok () ↔
      validWith (absRules rules) (absView v) hasPayload = true := by
  simp only [verdict, next_ok, require_ok, shapeCheck_ok, idCheck_ok, encodingCheck_ok, traceCheck_ok, validWith,
    Bool.and_eq_true]
  tauto

/-! ## The extracted checks -/

theorem check_priority_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_priority v =
      ok (require (priorityInDomain (absView v).priority) .PriorityOutOfRange) := by
  unfold attributes.validate.UAttributesRef.impl.check_priority
  simp only [is_known_priority_eq, bind_ok, require, absView]
  split_ifs <;> simp_all

theorem check_source_eq (v : attributes.header.UAttributesRef)
    (role : attributes.endpoint.EndpointRole) :
    attributes.validate.UAttributesRef.impl.check_source v role =
      ok (addressCheck .MissingSource .InvalidSource role v.source) := by
  unfold attributes.validate.UAttributesRef.impl.check_source addressCheck
  cases v.source with
  | none => rfl
  | some u =>
    simp only [check_endpoint_eq, bind_ok]
    cases endpointVerdict role u <;> rfl

theorem check_sink_eq (v : attributes.header.UAttributesRef)
    (role : attributes.endpoint.EndpointRole) :
    attributes.validate.UAttributesRef.impl.check_sink v role =
      ok (addressCheck .MissingSink .InvalidSink role v.sink) := by
  unfold attributes.validate.UAttributesRef.impl.check_sink addressCheck
  cases v.sink with
  | none => rfl
  | some u =>
    simp only [check_endpoint_eq, bind_ok]
    cases endpointVerdict role u <;> rfl

/-- `check_publish_sink` accepts exactly the specification's `publishSink`. -/
theorem check_publish_sink_spec (u : uri.UUri) :
    ∃ r, attributes.validate.check_publish_sink u = ok r ∧ r = publishSinkCheck (some u) ∧
      (r = .Ok () ↔ publishSink (some (absUUri u)) = true) := by
  refine ⟨publishSinkCheck (some u), ?_, rfl, publishSinkCheck_ok (some u)⟩
  obtain ⟨h1, h2⟩ := uuri_validate_eq u
  unfold attributes.validate.check_publish_sink publishSinkCheck
  rw [h1]
  simp only [bind_ok]
  cases hv : addressVerdict u with
  | Err e => rfl
  | Ok x =>
    have h0 : (absUUri u).wellFormed = true := by rw [← h2, hv]
    simp only [uuri_has_unnamed_authority_eq u h0, uuri_has_wildcard_authority_eq,
      uuri_has_wildcard_entity_type_eq, uuri_has_wildcard_entity_instance_eq,
      uuri_has_wildcard_version_eq, uuri_has_wildcard_resource_id_eq, bind_ok, publishSink,
      Option.all_some, h0, Bool.true_and, ne_eq, require]
    by_cases h1 : (absUUri u).authorityName = "" <;>
      by_cases h2 : (absUUri u).authorityName = "*" <;>
      by_cases h3 : (absUUri u).typeId = 65535 <;>
      by_cases h4 : (absUUri u).instanceId = 65535 <;>
      by_cases h5 : (absUUri u).major = 255 <;>
      by_cases h6 : (absUUri u).resourceId = 65535 <;>
      simp [h1, h2, h3, h4, h5, h6]

theorem check_authority_sink_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_authority_sink v =
      ok (publishSinkCheck v.sink) := by
  unfold attributes.validate.UAttributesRef.impl.check_authority_sink
  cases v.sink with
  | none => rfl
  | some u =>
    obtain ⟨r, hr, hp, _⟩ := check_publish_sink_spec u
    exact hr.trans (by rw [hp])

theorem check_no_reply_fields_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_no_reply_fields v =
      ok (noReplyCheck (absView v)) := by
  unfold attributes.validate.UAttributesRef.impl.check_no_reply_fields noReplyCheck
  simp only [core.option.Option.is_some, absView, Option.isNone_map]
  cases v.request_id <;> cases v.commstatus <;> simp [require, next]

theorem check_no_credentials_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_no_credentials v =
      ok (noAuthCheck (absView v)) := by
  unfold attributes.validate.UAttributesRef.impl.check_no_credentials noAuthCheck
  simp only [core.option.Option.is_some, absView, Option.isNone_map]
  cases v.permission_level <;> cases v.token <;> simp [require, next]

theorem check_event_fields_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_event_fields v =
      ok (next (noReplyCheck (absView v)) (noAuthCheck (absView v))) := by
  unfold attributes.validate.UAttributesRef.impl.check_event_fields
  simp only [check_no_reply_fields_eq, check_no_credentials_eq, bind_ok]
  cases noReplyCheck (absView v) <;> rfl

theorem check_request_fields_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_request_fields v =
      ok (fieldsCheck .Request (absView v)) := by
  unfold attributes.validate.UAttributesRef.impl.check_request_fields fieldsCheck
  have hp : (absView v).priority = absI32 v.priority := rfl
  have ht : (absView v).ttl.val = v.ttl.val := rfl
  simp only [check_no_reply_fields_eq, is_rpc_priority_eq, bind_ok, hp, ht]
  cases noReplyCheck (absView v) with
  | Err e => rfl
  | Ok x =>
    simp only [next, require]
    by_cases h0 : v.ttl = 0#u32
    · have : ¬ v.ttl.val > 0 := by scalar_tac
      cases rpcPriority (absI32 v.priority) <;> simp [h0]
    · have : v.ttl.val > 0 := by scalar_tac
      cases rpcPriority (absI32 v.priority) <;> simp [h0, this]

theorem check_response_fields_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_response_fields v =
      ok (fieldsCheck .Response (absView v)) := by
  unfold attributes.validate.UAttributesRef.impl.check_response_fields fieldsCheck
  have hi : (absView v).requestId = v.request_id.map absUuid := rfl
  simp only [check_no_credentials_eq, bind_ok, hi]
  cases noAuthCheck (absView v) with
  | Err e => rfl
  | Ok x =>
    simp only [next]
    cases v.request_id with
    | none => rfl
    | some i =>
      simp only [uuid_is_uprotocol_eq, bind_ok, Option.map_some, idCheck, require]
      split_ifs <;> simp_all

theorem source_role_eq (k : attributes.kind.UMessageType) :
    attributes.validate.source_role k = ok (sourceRole k) := by cases k <;> rfl

theorem check_kind_sink_eq (v : attributes.header.UAttributesRef)
    (k : attributes.kind.UMessageType) :
    attributes.validate.UAttributesRef.impl.check_kind_sink v k = ok (sinkCheck k v.sink) := by
  unfold attributes.validate.UAttributesRef.impl.check_kind_sink
  cases k <;> simp only [check_authority_sink_eq, check_sink_eq, sinkCheck]

/-- `check_shape` accepts exactly the specification's `shape`. -/
theorem check_shape_spec (v : attributes.header.UAttributesRef) :
    ∃ r, attributes.validate.UAttributesRef.impl.check_shape v = ok r ∧ r = shapeCheck v ∧
      (r = .Ok () ↔ shape (absView v) = true) := by
  refine ⟨shapeCheck v, ?_, rfl, shapeCheck_ok v⟩
  unfold attributes.validate.UAttributesRef.impl.check_shape shapeCheck
  cases v.kind with
  | none => rfl
  | some k =>
    simp only [source_role_eq, check_source_eq, check_kind_sink_eq, bind_ok]
    cases addressCheck .MissingSource .InvalidSource (sourceRole k) v.source with
    | Err e => rfl
    | Ok x =>
      simp only [next]
      cases sinkCheck k v.sink with
      | Err e => rfl
      | Ok y =>
        cases k <;> simp only [check_event_fields_eq, check_request_fields_eq,
          check_response_fields_eq, fieldsCheck]

theorem check_shape_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_shape v = ok (shapeCheck v) := by
  obtain ⟨r, hr, hp, _⟩ := check_shape_spec v
  rw [hr, hp]

theorem check_id_eq (v : attributes.header.UAttributesRef) :
    attributes.validate.UAttributesRef.impl.check_id v =
      ok (idCheck .MissingId .InvalidId (absView v).id) := by
  unfold attributes.validate.UAttributesRef.impl.check_id
  have hi : (absView v).id = v.id.map absUuid := rfl
  rw [hi]
  cases v.id with
  | none => rfl
  | some i =>
    simp only [uuid_is_uprotocol_eq, bind_ok, Option.map_some, idCheck, require]
    split_ifs <;> simp_all

theorem check_traceparent_exact (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) :
    attributes.validate.UAttributesRef.impl.check_traceparent v rules =
      ok (traceCheck rules v.traceparent) := by
  unfold attributes.validate.UAttributesRef.impl.check_traceparent
  cases v.traceparent with
  | none => rfl
  | some t =>
    simp only [core.slice.Slice.is_empty, rules_validate_eq, bind_ok, traceCheck]
    by_cases h : t.length = 0 <;> simp [h]
    cases traceVerdict (strictOf rules) (absText t) <;> rfl

/-- The typed refusal and the spec's optional trace predicate agree on acceptance. -/
theorem check_traceparent_eq (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) :
    attributes.validate.UAttributesRef.impl.check_traceparent v rules =
      ok (traceCheck rules v.traceparent) ∧
    (traceCheck rules v.traceparent = .Ok () ↔
      (absView v).traceparent.all (traceValueOptional (absRules rules)) = true) :=
  ⟨check_traceparent_exact v rules, traceCheck_ok rules v⟩

theorem check_encoding_eq (v : attributes.header.UAttributesRef) (p : Bool) :
    attributes.validate.UAttributesRef.impl.check_encoding v p =
      ok (encodingCheck (absView v) p) := by
  unfold attributes.validate.UAttributesRef.impl.check_encoding encodingCheck
  have he : (absView v).encoding = v.encoding.map absU16 := rfl
  rw [he]
  cases v.encoding <;> cases p <;> rfl

theorem validate_with_eq (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool) :
    attributes.validate.UAttributesRef.impl.validate_with v rules hasPayload =
      ok (verdict rules v hasPayload) := by
  unfold attributes.validate.UAttributesRef.impl.validate_with verdict
  simp only [check_priority_eq, check_shape_eq, check_id_eq, check_traceparent_exact,
    check_encoding_eq, bind_ok]
  cases require (priorityInDomain (absView v).priority) .PriorityOutOfRange with
  | Err e => rfl
  | Ok x =>
    simp only [next]
    cases shapeCheck v with
    | Err e => rfl
    | Ok x =>
      simp only
      cases idCheck .MissingId .InvalidId (absView v).id with
      | Err e => rfl
      | Ok x =>
        simp only
        cases traceCheck rules v.traceparent <;> rfl

/-- `validate_with` reports the first broken rule, and accepts exactly the specification's
`validWith`. -/
theorem validate_with_spec (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool) :
    ∃ r, attributes.validate.UAttributesRef.impl.validate_with v rules hasPayload = ok r ∧
      r = verdict rules v hasPayload ∧
      (r = .Ok () ↔ validWith (absRules rules) (absView v) hasPayload = true) :=
  ⟨_, validate_with_eq v rules hasPayload, rfl, verdict_ok_iff rules v hasPayload⟩

/-- `validate` reports the first broken rule, and accepts exactly the specification's `valid`. -/
theorem validate_spec (v : attributes.header.UAttributesRef) (hasPayload : Bool) :
    ∃ r, attributes.validate.UAttributesRef.impl.validate v hasPayload = ok r ∧
      r = verdict .KnownPrefix v hasPayload ∧
      (r = .Ok () ↔ valid (absView v) hasPayload = true) :=
  validate_with_spec v .KnownPrefix hasPayload

theorem validate_eq (v : attributes.header.UAttributesRef) (hasPayload : Bool) :
    attributes.validate.UAttributesRef.impl.validate v hasPayload =
      ok (verdict .KnownPrefix v hasPayload) := validate_with_eq v .KnownPrefix hasPayload

/-- A verdict as a Boolean. -/
theorem verdict_bool (r : Verdict) (b : Bool) : (r = .Ok () ↔ b = true) →
    (match r with
      | .Ok _ => (ok true : Result Bool)
      | .Err _ => ok false) = ok b := by
  intro h
  cases r with
  | Ok x => simp [h.mp rfl]
  | Err e =>
    have : b = false := by
      cases b
      · rfl
      · exact absurd (h.mpr rfl) (by simp)
    simp [this]

/-- `is_valid_with` computes the specification's `validWith`. -/
theorem is_valid_with_eq (v : attributes.header.UAttributesRef)
    (rules : attributes.trace.TraceRules) (hasPayload : Bool) :
    attributes.validate.UAttributesRef.impl.is_valid_with v rules hasPayload =
      ok (validWith (absRules rules) (absView v) hasPayload) := by
  unfold attributes.validate.UAttributesRef.impl.is_valid_with
  rw [validate_with_eq]
  simp only [bind_ok]
  exact verdict_bool _ _ (verdict_ok_iff rules v hasPayload)

/-- `is_valid` computes the specification's `valid`. -/
theorem is_valid_eq (v : attributes.header.UAttributesRef) (hasPayload : Bool) :
    attributes.validate.UAttributesRef.impl.is_valid v hasPayload =
      ok (valid (absView v) hasPayload) := is_valid_with_eq v .KnownPrefix hasPayload

/-! ## Messages -/

/-- The first rule that a message breaks. -/
def messageVerdict (rules : attributes.trace.TraceRules) (m : attributes.header.UMessage) :
    Verdict :=
  match m.attributes with
  | none => .Err .MissingAttributes
  | some v => verdict rules v m.payload.isSome

theorem messageVerdict_ok_iff (rules : attributes.trace.TraceRules)
    (m : attributes.header.UMessage) :
    messageVerdict rules m = .Ok () ↔ canSendWith (absRules rules) (absMessage m) = true := by
  unfold messageVerdict canSendWith absMessage
  cases m.attributes with
  | none => simp
  | some v => simp [verdict_ok_iff]

theorem message_validate_with_eq (m : attributes.header.UMessage)
    (rules : attributes.trace.TraceRules) :
    attributes.validate.UMessage.impl.validate_with m rules = ok (messageVerdict rules m) := by
  unfold attributes.validate.UMessage.impl.validate_with messageVerdict
  cases m.attributes with
  | none => rfl
  | some v => simp [validate_with_eq, core.option.Option.is_some]

/-- `UMessage::validate_with` reports the first broken rule, and accepts exactly the
specification's `canSendWith`. -/
theorem message_validate_with_spec (m : attributes.header.UMessage)
    (rules : attributes.trace.TraceRules) :
    ∃ r, attributes.validate.UMessage.impl.validate_with m rules = ok r ∧
      r = messageVerdict rules m ∧
      (r = .Ok () ↔ canSendWith (absRules rules) (absMessage m) = true) :=
  ⟨_, message_validate_with_eq m rules, rfl, messageVerdict_ok_iff rules m⟩

/-- `UMessage::validate` accepts exactly the specification's `canSend`. -/
theorem message_validate_spec (m : attributes.header.UMessage) :
    ∃ r, attributes.validate.UMessage.impl.validate m = ok r ∧
      r = messageVerdict .KnownPrefix m ∧ (r = .Ok () ↔ canSend (absMessage m) = true) :=
  message_validate_with_spec m .KnownPrefix

/-- `can_send_with` computes the specification's `canSendWith`. -/
theorem can_send_with_eq (m : attributes.header.UMessage) (rules : attributes.trace.TraceRules) :
    attributes.validate.UMessage.impl.can_send_with m rules =
      ok (canSendWith (absRules rules) (absMessage m)) := by
  unfold attributes.validate.UMessage.impl.can_send_with
  rw [message_validate_with_eq]
  simp only [bind_ok]
  exact verdict_bool _ _ (messageVerdict_ok_iff rules m)

/-- `can_send` computes the specification's `canSend`. -/
theorem can_send_eq (m : attributes.header.UMessage) :
    attributes.validate.UMessage.impl.can_send m = ok (canSend (absMessage m)) :=
  can_send_with_eq m .KnownPrefix

theorem uattributes_validation_error_refusal_code_spec
    (e : attributes.validate.UAttributesValidationError) :
    attributes.validate.UAttributesValidationError.impl.refusal_code e =
      ok status.RefusalCode.impl.INVALID_ARGUMENT := rfl

theorem uattributes_validation_error_to_status_code_spec
    (e : attributes.validate.UAttributesValidationError) :
    attributes.validate.UAttributesValidationError.impl.to_status_code e = ok ⟨3#i32⟩ := by
  simp [attributes.validate.UAttributesValidationError.impl.to_status_code,
    attributes.validate.UAttributesValidationError.impl.refusal_code,
    status.RefusalCode.impl.to_status_code, status.RefusalCode.impl.INVALID_ARGUMENT,
    status.UStatusCode.impl.from_code, status.UCode.impl.to_i32]

end UpCoreAttributes
