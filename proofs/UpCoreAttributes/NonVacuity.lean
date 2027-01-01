-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Endpoint
import UpCoreAttributes.Eq
import UpCoreUri.NonVacuity
import UpCoreUri.Witness

/-!
# Concrete runs of the extracted `attributes` functions

* The premises of the headlines hold for real values: addresses in each role, and a refusal built by
  `RefusalCode::from_code`.
* The four constructors return valid headers for real addresses, and the header `request` builds
  keeps `source` and `sink` apart: the swapped pair is refused.
* A Publish from the parsed Gherkin address r040 (`//vcu.my_vin/AA/1/1/A1FB`) is valid without a
  payload, refused with `MissingEncoding` with one, and handed over by `decide`.
* Every row of the up-spec `uattributes_uuid_validation.feature` (15 wrong versions and 3 wrong
  variants) is refused by `decide` with `UCode::InvalidArgument`.
* An owned header keeps a text of exactly its capacity and refuses one byte more, for the default
  capacities, for zero and for every other choice.

Specification values are computed with `decide`.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid
open UpCoreUri (absUUri AuthorityWf)
open UpCoreUuid.Witness (idA idB)

namespace UpCoreAttributes.NonVacuity

/-! ## Real premises -/

/-- `up:/A/1/1/8001` -/
def topicUri : uri.UUri := UpCoreUri.Witness.addr
/-- `up:/A/1/1/7` -/
def methodUri : uri.UUri := { topicUri with resource_field := 7#u16 }
/-- `up:/A/1/1/0` -/
def replyUri : uri.UUri := { topicUri with resource_field := 0#u16 }

theorem topicUri_role : HoldsRole .Topic topicUri := by unfold HoldsRole; decide
theorem methodUri_role : HoldsRole .Method methodUri := by unfold HoldsRole; decide
theorem replyUri_role : HoldsRole .Reply replyUri := by unfold HoldsRole; decide

theorem internal_refusal :
    ∃ c, status.RefusalCode.impl.from_code status.UCode.Internal = ok (some c) ∧ RefusalWf c := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (refusal_from_code_spec status.UCode.Internal)
  cases r with
  | none => simp [refusal?, absUCode] at hp
  | some c => exact ⟨c, hr, refusal_nonzero _ c hr⟩

theorem idA_isV7 : (absUuid idA).isV7 = true := by decide
theorem idB_isV7 : (absUuid idB).isV7 = true := by decide

/-! ## Constructors -/

theorem publish_accepts :
    attributes.endpoint.UAttributesRef.impl.publish idA ⟨topicUri⟩ =
      ok (.Ok (publishRef idA topicUri)) := by
  obtain ⟨r, hr, hp, _⟩ := publish_spec idA ⟨topicUri⟩ topicUri_role
  rw [hr, hp, idA_isV7]; rfl

theorem notification_accepts :
    attributes.endpoint.UAttributesRef.impl.notification idA ⟨topicUri⟩ ⟨replyUri⟩ =
      ok (.Ok (notificationRef idA topicUri replyUri)) := by
  obtain ⟨r, hr, hp, _⟩ := notification_spec idA ⟨topicUri⟩ ⟨replyUri⟩ topicUri_role replyUri_role
  rw [hr, hp, idA_isV7]; rfl

theorem request_accepts :
    attributes.endpoint.UAttributesRef.impl.request idA ⟨replyUri⟩ ⟨methodUri⟩ 1000#u32 =
      ok (.Ok (requestRef idA replyUri methodUri 1000#u32)) := by
  obtain ⟨r, hr, hp, _⟩ :=
    request_spec idA ⟨replyUri⟩ ⟨methodUri⟩ 1000#u32 replyUri_role methodUri_role
  rw [hr, hp, idA_isV7]; rfl

theorem request_refuses_zero_ttl :
    attributes.endpoint.UAttributesRef.impl.request idA ⟨replyUri⟩ ⟨methodUri⟩ 0#u32 =
      ok (.Err .MissingTtl) := by
  obtain ⟨r, hr, hp, _⟩ :=
    request_spec idA ⟨replyUri⟩ ⟨methodUri⟩ 0#u32 replyUri_role methodUri_role
  rw [hr, hp]; rfl

/-- The swapped pair is not valid, so the order of the two addresses matters. The address types
keep Rust callers from writing it. -/
theorem swapped_request_invalid :
    valid (absView (requestRef idA replyUri methodUri 1000#u32)) false = true ∧
      valid (absView (requestRef idA methodUri replyUri 1000#u32)) false = false := by
  decide

/-- The response to a built request with a distinct UUIDv7 is valid and goes back to the caller. -/
theorem response_accepts :
    ∃ v, attributes.endpoint.UAttributesRef.impl.response idB
        (requestRef idA replyUri methodUri 1000#u32) = ok (.Ok v) ∧
      valid (absView v) false = true ∧ (absView v).sink = some (absUUri replyUri) ∧
      (absView v).id ≠ (absView (requestRef idA replyUri methodUri 1000#u32)).id := by
  have hv : verdict .KnownPrefix (requestRef idA replyUri methodUri 1000#u32) false = .Ok () :=
    (verdict_ok_iff _ _ _).mpr swapped_request_invalid.1
  obtain ⟨r, hr, hp, hok⟩ := response_spec idB (requestRef idA replyUri methodUri 1000#u32)
  change r = (match verdict .KnownPrefix (requestRef idA replyUri methodUri 1000#u32) false with
    | .Ok _ => if (absUuid idB).isV7 = true ∧ some (absUuid idB) ≠ some (absUuid idA) then
        .Ok (responseRef idB (requestRef idA replyUri methodUri 1000#u32)) else .Err .InvalidId
    | .Err e => .Err e) at hp
  simp only [hv, idB_isV7] at hp
  have hp' : r = .Ok (responseRef idB (requestRef idA replyUri methodUri 1000#u32)) := hp
  subst hp'
  obtain ⟨_, h2, _, _, _, h6, _, _, h9, _⟩ := hok _ rfl
  exact ⟨_, hr, h2, h9, h6⟩

/-- `Rpc.providerReply`: reusing the request's own identifier is refused with `InvalidId`. -/
theorem response_refuses_same_id :
    attributes.endpoint.UAttributesRef.impl.response idA
      (requestRef idA replyUri methodUri 1000#u32) = ok (.Err .InvalidId) := by
  have hv : verdict .KnownPrefix (requestRef idA replyUri methodUri 1000#u32) false = .Ok () :=
    (verdict_ok_iff _ _ _).mpr swapped_request_invalid.1
  obtain ⟨r, hr, hp, _⟩ := response_spec idA (requestRef idA replyUri methodUri 1000#u32)
  change r = (match verdict .KnownPrefix (requestRef idA replyUri methodUri 1000#u32) false with
    | .Ok _ => if (absUuid idA).isV7 = true ∧ some (absUuid idA) ≠ some (absUuid idA) then
        .Ok (responseRef idA (requestRef idA replyUri methodUri 1000#u32)) else .Err .InvalidId
    | .Err e => .Err e) at hp
  rw [hv] at hp
  simp only [ne_eq, not_true_eq_false, and_false, ↓reduceIte] at hp
  rw [hr, hp]

/-! ## The Gherkin rows of `uattributes_uuid_validation.feature` -/

/-- `00000000-0001-V000-W000-0000000000ab`. -/
def row (v w : U8) : uuid.UUID := ⟨Array.make 16#usize [0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 1#u8, v, 0#u8,
  w, 0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 0#u8, 0xab#u8]⟩

/-- The 15 wrong versions (variant `0b10`) and the 3 wrong variants (version 7) of the feature. -/
def gherkinRows : List uuid.UUID :=
  [row 0x00#u8 0x80#u8, row 0x10#u8 0x80#u8, row 0x20#u8 0x80#u8, row 0x30#u8 0x80#u8,
   row 0x40#u8 0x80#u8, row 0x50#u8 0x80#u8, row 0x60#u8 0x80#u8, row 0x80#u8 0x80#u8,
   row 0x90#u8 0x80#u8, row 0xa0#u8 0x80#u8, row 0xb0#u8 0x80#u8, row 0xc0#u8 0x80#u8,
   row 0xd0#u8 0x80#u8, row 0xe0#u8 0x80#u8, row 0xf0#u8 0x80#u8,
   row 0x70#u8 0x00#u8, row 0x70#u8 0x40#u8, row 0x70#u8 0xc0#u8]

theorem gherkinRows_not_v7 : ∀ u ∈ gherkinRows, (absUuid u).isV7 = false := by decide

/-- The accepted control row `00000000-0001-7000-8000-0000000000ab`. -/
theorem gherkin_control_v7 : (absUuid (row 0x70#u8 0x80#u8)).isV7 = true := by decide

/-- Any message whose identifier is not a UUIDv7 is refused by `UMessage::validate`. -/
theorem message_validate_refuses_non_v7 (a : attributes.header.UAttributesRef) (u : uuid.UUID)
    (payload : Option (Slice U8)) (hid : a.id = some u) (hv : (absUuid u).isV7 = false) :
    ∃ e, attributes.validate.UMessage.impl.validate ⟨some a, payload⟩ = ok (.Err e) := by
  obtain ⟨r, hr, _, hi⟩ := message_validate_spec ⟨some a, payload⟩
  have hbad : canSend (absMessage ⟨some a, payload⟩) = false := by
    simp [canSend, valid, absMessage, absView, hid, hv]
  cases r with
  | Ok x =>
    cases x
    have htrue := hi.mp rfl
    rw [hbad] at htrue; cases htrue
  | Err e => exact ⟨e, hr⟩

/-- A Publish that is wrong only in its identifier is refused with `InvalidId`. -/
theorem gherkin_rows_refused : ∀ u ∈ gherkinRows,
    attributes.endpoint.UAttributesRef.impl.publish u ⟨topicUri⟩ = ok (.Err .InvalidId) ∧
    ∃ e, attributes.validate.UMessage.impl.validate ⟨some (publishRef u topicUri), none⟩ =
      ok (.Err e) := by
  intro u hu
  have hv := gherkinRows_not_v7 u hu
  constructor
  · obtain ⟨r, hr, hp, _⟩ := publish_spec u ⟨topicUri⟩ topicUri_role
    rw [hr, hp, hv]; rfl
  · exact message_validate_refuses_non_v7 (publishRef u topicUri) u none rfl hv

example : gherkinRows.length = 18 := rfl

/-! ## A parsed address -/

theorem publish_r040 :
    ∃ u, uri.parse.UUri.impl.parse UpCoreUri.NonVacuity.r040 = ok (.Ok u) ∧
      AddrWf (publishRef idA u) ∧
      attributes.validate.UAttributesRef.impl.validate (publishRef idA u) false = ok (.Ok ()) ∧
      attributes.validate.UAttributesRef.impl.validate (publishRef idA u) true =
        ok (.Err .MissingEncoding) ∧
      attributes.validate.UMessage.impl.validate ⟨some (publishRef idA u), none⟩ =
        ok (.Ok ()) := by
  obtain ⟨u, hp, habs, hwf⟩ := UpCoreUri.NonVacuity.r040_accepted
  have hrole : HoldsRole .Topic u := by
    unfold HoldsRole; rw [habs]
    simp only [endpointOf, endpoint, UPProtocol.Basics.UUri.topic, UPProtocol.Basics.UUri.wellFormed,
      UpCoreUri.hostOnly_eq_hostOnlyChars]
    decide
  obtain ⟨r, hr, hr', _⟩ := publish_spec idA ⟨u⟩ hrole
  have hv : verdict .KnownPrefix (publishRef idA u) false = .Ok () := by
    have h : valid (absView (publishRef idA u)) false = true := by
      obtain ⟨r2, _, h2, h3⟩ := publish_spec idA ⟨u⟩ hrole
      exact (h3 _ (by rw [h2, idA_isV7]; rfl)).1
    exact (verdict_ok_iff _ _ _).mpr h
  have hv2 : verdict .KnownPrefix (publishRef idA u) true = .Err .MissingEncoding := by
    simp only [verdict, next_ok] at hv
    obtain ⟨h1, h2, h3, h4, _⟩ := hv
    simp only [verdict, h1, h2, h3, h4, next]
    rfl
  refine ⟨u, hp, ⟨by simpa [publishRef, emptyRef] using hwf, by simp [publishRef, emptyRef]⟩,
    by rw [validate_eq, hv], by rw [validate_eq, hv2], ?_⟩
  unfold attributes.validate.UMessage.impl.validate
  rw [message_validate_with_eq]
  exact congrArg ok hv

/-! ## Standalone trace diagnostics -/

/-- Compute the positional checks on concrete examples by a finite list traversal. -/
private theorem seg_all (p : Char → Bool) (l : List Char) (s e : Nat) :
    seg p l s e =
      (decide (((l.drop s).take (e - s)).length = e - s) && ((l.drop s).take (e - s)).all p) := by
  by_cases h : s ≤ e
  · have hs := seg_iff p l s (e - s)
    rw [Nat.add_sub_of_le h] at hs
    rw [Bool.eq_iff_iff, hs]
    simp
  · simp [seg_of_le (Nat.le_of_not_le h), Nat.sub_eq_zero_of_le (Nat.le_of_not_le h)]

private theorem trace_cause_1 :
    traceVerdict false "ff-00000000000000000000000000000001-2000000000000000-cf-?".toList =
      .Err .ForbiddenVersion := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

private theorem trace_cause_2 :
    traceVerdict false "ae-00000000000000000000000000000001-0000000000000000-cf-!".toList =
      .Err .ZeroParentId := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

private theorem trace_cause_3 :
    traceVerdict true "b7-00000000000000000000000000000000-6000000000000000-7f-!".toList =
      .Err .ZeroTraceId := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

private theorem trace_cause_4 :
    traceVerdict true "b7-00000000000000000000000000000002-6000000000000000-7f-".toList =
      .Err .EmptyExtension := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

private theorem trace_cause_5 :
    traceVerdict false "b7-00000000000000000000000000000002-6000000000000000-7f-".toList =
      .Ok () := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

private theorem trace_cause_6 :
    traceVerdict true "b7-00000000000000000000000000000002-6000000000000000-7f--".toList =
      .Ok () := by
  simp only [traceVerdict, hexFields, seg_all]; rfl

/-- The strict policy changes exactly the bare-extension verdict on these inputs.
Version and ID failures retain different causes even with a valid suffix. -/
theorem distinct_trace_causes :
    traceVerdict false "ff-00000000000000000000000000000001-2000000000000000-cf-?".toList =
      .Err .ForbiddenVersion ∧
    traceVerdict false "ae-00000000000000000000000000000001-0000000000000000-cf-!".toList =
      .Err .ZeroParentId ∧
    traceVerdict true "b7-00000000000000000000000000000000-6000000000000000-7f-!".toList =
      .Err .ZeroTraceId ∧
    traceVerdict true "b7-00000000000000000000000000000002-6000000000000000-7f-".toList =
      .Err .EmptyExtension ∧
    traceVerdict false "b7-00000000000000000000000000000002-6000000000000000-7f-".toList =
      .Ok () ∧
    traceVerdict true "b7-00000000000000000000000000000002-6000000000000000-7f--".toList =
      .Ok () :=
  ⟨trace_cause_1, trace_cause_2, trace_cause_3, trace_cause_4, trace_cause_5, trace_cause_6⟩

/-- With a valid publish envelope, both extracted checks expose exactly the trace verdict. -/
def TraceRun (rules : attributes.trace.TraceRules) (t : Option (Slice U8)) (v : Verdict) : Prop :=
  let a := { publishRef idA topicUri with traceparent := t }
  traceCheck rules t = v ∧
    attributes.validate.UAttributesRef.impl.check_traceparent a rules = ok v ∧
    attributes.validate.UAttributesRef.impl.validate_with a rules false = ok v

theorem trace_run (rules : attributes.trace.TraceRules) (t : Option (Slice U8)) (v : Verdict)
    (h : traceCheck rules t = v) : TraceRun rules t v := by
  refine ⟨h, ?_, ?_⟩
  · rw [check_traceparent_exact, h]
  · rw [validate_with_eq]
    change ok (next (traceCheck rules t) (.Ok ())) = ok v
    rw [h]
    cases v <;> rfl

def ascii (s : String) (h : s.toList.length ≤ Usize.max) : Slice U8 :=
  Slice.from (s.toList.map fun c => UScalar.mk (BitVec.ofNat 8 c.toNat)) (by simpa using h)

theorem ascii_length (s : String) (h : s.toList.length ≤ Usize.max) :
    (ascii s h).length = s.toList.length := by
  simp [ascii, Slice.length, Slice.from_val]

def forbiddenVersionText : Slice U8 :=
  ascii "ff-00000000000000000000000000000001-2000000000000000-cf-?" (by
    change 57 ≤ Usize.max
    scalar_tac)

theorem forbiddenVersion_run :
    TraceRun .KnownPrefix (some forbiddenVersionText) (.Err (.InvalidTraceparent .ForbiddenVersion)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText forbiddenVersionText) =
      .Err .ForbiddenVersion := distinct_trace_causes.1
  rw [traceCheck, ite_eq_right (by simp [forbiddenVersionText, ascii_length]), hv]

def zeroParentIdText : Slice U8 :=
  ascii "ae-00000000000000000000000000000001-0000000000000000-cf-!" (by
    change 57 ≤ Usize.max
    scalar_tac)

theorem zeroParentId_run :
    TraceRun .KnownPrefix (some zeroParentIdText) (.Err (.InvalidTraceparent .ZeroParentId)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText zeroParentIdText) =
      .Err .ZeroParentId := distinct_trace_causes.2.1
  rw [traceCheck, ite_eq_right (by simp [zeroParentIdText, ascii_length]), hv]

def zeroTraceIdText : Slice U8 :=
  ascii "b7-00000000000000000000000000000000-6000000000000000-7f-!" (by
    change 57 ≤ Usize.max
    scalar_tac)

theorem zeroTraceId_run :
    TraceRun .NonEmptyExtension (some zeroTraceIdText) (.Err (.InvalidTraceparent .ZeroTraceId)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .NonEmptyExtension) (absText zeroTraceIdText) =
      .Err .ZeroTraceId := distinct_trace_causes.2.2.1
  rw [traceCheck, ite_eq_right (by simp [zeroTraceIdText, ascii_length]), hv]

def emptyExtensionText : Slice U8 :=
  ascii "b7-00000000000000000000000000000002-6000000000000000-7f-" (by
    change 56 ≤ Usize.max
    scalar_tac)

theorem emptyExtension_run :
    TraceRun .NonEmptyExtension (some emptyExtensionText) (.Err (.InvalidTraceparent .EmptyExtension)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .NonEmptyExtension) (absText emptyExtensionText) =
      .Err .EmptyExtension := distinct_trace_causes.2.2.2.1
  rw [traceCheck, ite_eq_right (by simp [emptyExtensionText, ascii_length]), hv]

def badLengthText : Slice U8 :=
  ascii "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0" (by
    change 54 ≤ Usize.max
    scalar_tac)

theorem badLength_run :
    TraceRun .KnownPrefix (some badLengthText) (.Err (.InvalidTraceparent .BadLength)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText badLengthText) =
      .Err .BadLength := by
    change traceVerdict false "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-0".toList = _
    simp only [traceVerdict, hexFields, seg_all]
    rfl
  rw [traceCheck, ite_eq_right (by simp [badLengthText, ascii_length]), hv]

def malformedSyntaxText : Slice U8 :=
  ascii "01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01- " (by
    change 57 ≤ Usize.max
    scalar_tac)

theorem malformedSyntax_run :
    TraceRun .KnownPrefix (some malformedSyntaxText) (.Err (.InvalidTraceparent .MalformedSyntax)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText malformedSyntaxText) =
      .Err .MalformedSyntax := by
    change traceVerdict false "01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01- ".toList = _
    simp only [traceVerdict, hexFields, seg_all]
    rfl
  rw [traceCheck, ite_eq_right (by simp [malformedSyntaxText, ascii_length]), hv]

def badSeparatorText : Slice U8 :=
  ascii "00_4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01" (by
    change 55 ≤ Usize.max
    scalar_tac)

theorem badSeparator_run :
    TraceRun .KnownPrefix (some badSeparatorText) (.Err (.InvalidTraceparent .BadSeparator)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText badSeparatorText) =
      .Err .BadSeparator := by
    change traceVerdict false "00_4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".toList = _
    simp only [traceVerdict, hexFields, seg_all]
    rfl
  rw [traceCheck, ite_eq_right (by simp [badSeparatorText, ascii_length]), hv]

def nonHexText : Slice U8 :=
  ascii "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01" (by
    change 55 ≤ Usize.max
    scalar_tac)

theorem nonHex_run :
    TraceRun .KnownPrefix (some nonHexText) (.Err (.InvalidTraceparent .NonHex)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText nonHexText) =
      .Err .NonHex := by
    change traceVerdict false "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01".toList = _
    simp only [traceVerdict, hexFields, seg_all]
    rfl
  rw [traceCheck, ite_eq_right (by simp [nonHexText, ascii_length]), hv]

def invalidExtensionText : Slice U8 :=
  ascii "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-x" (by
    change 57 ≤ Usize.max
    scalar_tac)

theorem invalidExtension_run :
    TraceRun .KnownPrefix (some invalidExtensionText) (.Err (.InvalidTraceparent .InvalidExtension)) := by
  apply trace_run
  have hv : traceVerdict (strictOf .KnownPrefix) (absText invalidExtensionText) =
      .Err .InvalidExtension := by
    change traceVerdict false "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-x".toList = _
    simp only [traceVerdict, hexFields, seg_all]
    rfl
  rw [traceCheck, ite_eq_right (by simp [invalidExtensionText, ascii_length]), hv]

theorem absent_empty_run :
    TraceRun .KnownPrefix none (.Ok ()) ∧
    TraceRun .NonEmptyExtension (some (Slice.from [] (by simp))) (.Ok ()) :=
  ⟨trace_run _ _ _ rfl, trace_run _ _ _ rfl⟩

/-! ## Capacities -/

/-- `n` bytes of text. -/
def textOf (n : Nat) (h : n ≤ Usize.max) : Slice U8 :=
  Slice.from (List.replicate n (106#u8)) (by simpa using h)

theorem textOf_length (n : Nat) (h : n ≤ Usize.max) : (textOf n h).length = n := by
  simp [textOf, Slice.length, Slice.from_val]

/-- A header with a token and a traceparent. -/
def withText (t p : Slice U8) : attributes.header.UAttributesRef :=
  { emptyRef with token := some t, traceparent := some p }

/-- Every pair of capacities below `u32::MAX`, zero included, keeps text of exactly that length
and refuses one byte more in either field. -/
theorem every_capacity_is_exact (N M : Usize) (hN : N.val < 4294967295) (hM : M.val < 4294967295) :
    have hmax : 4294967295 ≤ Usize.max := by
      have := usize_size_ge; have := usize_max_eq; omega
    (∃ a, attributes.owned.UAttributes.impl.from_ref N M
        (withText (textOf N.val (by omega)) (textOf M.val (by omega))) = ok (.Ok a) ∧
      attributes.owned.UAttributes.impl.as_attributes_ref a =
        ok (withText (textOf N.val (by omega)) (textOf M.val (by omega)))) ∧
    attributes.owned.UAttributes.impl.from_ref N M
        (withText (textOf (N.val + 1) (by omega)) (textOf M.val (by omega))) =
      ok (.Err .TokenTooLong) ∧
    attributes.owned.UAttributes.impl.from_ref N M
        (withText (textOf N.val (by omega)) (textOf (M.val + 1) (by omega))) =
      ok (.Err .TraceParentTooLong) := by
  have hmax : 4294967295 ≤ Usize.max := by
    have := usize_size_ge; have := usize_max_eq; omega
  refine ⟨?_, ?_, ?_⟩
  · obtain ⟨r, hr, hfit, _⟩ := from_ref_spec N M
      (withText (textOf N.val (by omega)) (textOf M.val (by omega)))
    obtain ⟨a, ha, hv, _⟩ := hfit
      (by simp [TokenFits, TextFits, withText, textOf_length]; omega)
      (by simp [TraceFits, TextFits, withText, textOf_length]; omega)
    exact ⟨a, by rw [hr, ha], by rw [as_attributes_ref_eq, hv]⟩
  · obtain ⟨r, hr, _, hover, _⟩ := from_ref_spec N M
      (withText (textOf (N.val + 1) (by omega)) (textOf M.val (by omega)))
    rw [hr, hover (by simp [TokenFits, TextFits, withText, textOf_length])]
  · obtain ⟨r, hr, _, _, hover⟩ := from_ref_spec N M
      (withText (textOf N.val (by omega)) (textOf (M.val + 1) (by omega)))
    rw [hr, hover (by simp [TokenFits, TextFits, withText, textOf_length]; omega)
      (by simp [TraceFits, TextFits, withText, textOf_length])]

/-! ## Equality -/

/-- Equality of headers is reflexive when the addresses satisfy C6's invariant. -/
theorem ref_eq_refl (a : attributes.header.UAttributesRef) (h : AddrWf a) :
    attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq a a = ok true := by
  obtain ⟨r, hr, _, hi⟩ := attributes_ref_eq_spec a a
  rw [hr, (hi h h).mpr rfl]

example : ∃ u, uri.parse.UUri.impl.parse UpCoreUri.NonVacuity.r040 = ok (.Ok u) ∧
    attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq (publishRef idA u)
      (publishRef idA u) = ok true ∧
    attributes.header.UAttributesRef.Insts.CoreCmpPartialEqUAttributesRef.eq (publishRef idA u)
      emptyRef = ok false := by
  obtain ⟨u, hp, hwf, _⟩ := publish_r040
  refine ⟨u, hp, ref_eq_refl _ hwf, ?_⟩
  obtain ⟨r, hr, hi, _⟩ := attributes_ref_eq_spec (publishRef idA u) emptyRef
  rw [hr]
  cases r
  · rfl
  · have := (hi.mp rfl).1
    simp [publishRef, emptyRef] at this

end UpCoreAttributes.NonVacuity
