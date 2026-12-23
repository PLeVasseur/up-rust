-- SPDX-License-Identifier: Apache-2.0
import UpCoreAttributes.Text

/-!
# The seam to the real `uuid` and `uri` modules

Send validation calls nine `UUri` predicates and one `UUID` predicate. Each equation below is
derived from the C6 (`UpCoreUri.UUri.*_spec`) or C5 (`UpCoreUuid.is_uprotocol_spec`) refinement of
the real function, over the C6 address abstraction `UpCoreUri.absUUri` and the C5 identifier
abstraction `UpCoreUuid.absUuid`. There is no local address or identifier model and no authority
class: the validation theorems quantify over every Rust `UUri`, including every authority
buffer.

`has_unnamed_authority` reads the stored length. Its equation with the specification's
`authorityName = ""` holds under C6's authority invariant, which `validate` establishes; the
Publish-sink check calls `validate` first.
-/

open Aeneas Aeneas.Std Result
open UPProtocol UPProtocol.Basics
open UpCoreStatusHex UpCoreUuid
open UpCoreUri (absUUri AuthorityWf)

namespace UpCoreAttributes
set_option linter.unusedTactic false
set_option linter.unnecessarySimpa false
set_option linter.style.multiGoal false

theorem uuri_is_valid_eq (u : uri.UUri) :
    uri.UUri.impl.is_valid u = ok (absUUri u).wellFormed := by
  obtain ⟨r, h, hp, _⟩ := ok_of_spec (UpCoreUri.UUri.is_valid_spec u)
  rw [h, hp]

theorem uuri_is_valid_wf (u : uri.UUri) (h : (absUUri u).wellFormed = true) :
    AuthorityWf u.authority_field := by
  obtain ⟨r, hr, hp, hw⟩ := ok_of_spec (UpCoreUri.UUri.is_valid_spec u)
  exact hw (by rw [hp, h])

theorem uuri_has_unnamed_authority_eq (u : uri.UUri) (h : (absUUri u).wellFormed = true) :
    uri.UUri.impl.has_unnamed_authority u = ok (decide ((absUUri u).authorityName = "")) := by
  obtain ⟨r, hr, _, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_unnamed_authority_spec u)
  rw [hr, hp (uuri_is_valid_wf u h)]
  congr 1
  rw [Bool.eq_iff_iff, String.isEmpty_iff, decide_eq_true_iff]

theorem uuri_has_wildcard_authority_eq (u : uri.UUri) :
    uri.UUri.impl.has_wildcard_authority u = ok (decide ((absUUri u).authorityName = "*")) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_wildcard_authority_spec u)
  rw [hr, hp]; simp only [UUri.anyAuthority, Bool.beq_eq_decide_eq]

theorem uuri_has_wildcard_entity_type_eq (u : uri.UUri) :
    uri.UUri.impl.has_wildcard_entity_type u = ok (decide ((absUUri u).typeId = 65535)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_wildcard_entity_type_spec u)
  rw [hr, hp]; simp only [UUri.anyId, Bool.beq_eq_decide_eq]

theorem uuri_has_wildcard_entity_instance_eq (u : uri.UUri) :
    uri.UUri.impl.has_wildcard_entity_instance u = ok (decide ((absUUri u).instanceId = 65535)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_wildcard_entity_instance_spec u)
  rw [hr, hp]; simp only [UUri.anyId, Bool.beq_eq_decide_eq]

theorem uuri_has_wildcard_version_eq (u : uri.UUri) :
    uri.UUri.impl.has_wildcard_version u = ok (decide ((absUUri u).major = 255)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_wildcard_version_spec u)
  rw [hr, hp]; simp only [UUri.anyVersion, Bool.beq_eq_decide_eq]

theorem uuri_has_wildcard_resource_id_eq (u : uri.UUri) :
    uri.UUri.impl.has_wildcard_resource_id u = ok (decide ((absUUri u).resourceId = 65535)) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.has_wildcard_resource_id_spec u)
  rw [hr, hp]; simp only [UUri.anyId, Bool.beq_eq_decide_eq]

theorem uuri_is_concrete_eq (u : uri.UUri) :
    uri.UUri.impl.is_concrete u = ok (decide (absUUri u).concrete) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.is_concrete_spec u)
  rw [hr, hp]

theorem uuri_is_rpc_response_eq (u : uri.UUri) :
    uri.UUri.impl.is_rpc_response u = ok (decide (absUUri u).reply) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.is_rpc_response_spec u)
  rw [hr, hp]

theorem uuri_is_rpc_method_eq (u : uri.UUri) :
    uri.UUri.impl.is_rpc_method u = ok (decide (absUUri u).method) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.is_rpc_method_spec u)
  rw [hr, hp]

theorem uuri_is_event_eq (u : uri.UUri) :
    uri.UUri.impl.is_event u = ok (decide (absUUri u).topic) := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (UpCoreUri.UUri.is_event_spec u)
  rw [hr, hp]

theorem uuid_is_uprotocol_eq (u : uuid.UUID) :
    uuid.UUID.impl.is_uprotocol u = ok (absUuid u).isV7 := by
  obtain ⟨r, hr, hp⟩ := ok_of_spec (is_uprotocol_spec u)
  rw [hr, hp]

end UpCoreAttributes
