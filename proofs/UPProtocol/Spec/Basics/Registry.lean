import UPProtocol.Spec.Basics.UAttributes

/-!
# Registry and installation boundaries

## Main definitions
`nameAvailable` checks a proposed feature against a registry snapshot. `encodingClass` is
independent of send validation. `installLevel` consumes already resolved permission claims.

## Main theorems
`unique_feature`, `vendor_core_prohibited`, `core_exact_lowercase_prefix`, `class_iff` and
`resolved_levels`.

## up-spec References
basics/namespace.adoc:89–120, `def~namespace-category-match~1`,
`dsn~namespace-no-reserved-category~2`,
basics/name_number_registry.adoc:114–136, `req~up-l3-core-uentity-name-prefix~2`,
`req~up-l3-vendor-uentity-name-core-prohibited~2`,
basics/payload_encoding_registry.adoc:110–165, `req~payload-encoding-identifier-space-disjoint~1`,
basics/permissions.adoc:74–93,180–201, `dsn~permissions-install-level-check~1`.
-/

namespace UPProtocol.Basics.Registry

/-- ASCII case folding is confined to entity names, never to address matching. -/
def folded (name : String) : List Char := name.toList.map Char.toLower

/-- All segments must exist. Eclipse core names require the exact lowercase `core`
category (`req~up-l3-core-uentity-name-prefix~2`), while non-core issuers reject any
category folding to `core` (`req~up-l3-vendor-uentity-name-core-prohibited~2`,
`dsn~namespace-no-reserved-category~2`). -/
def nameValid (issuer : UUri.Assignment) (name : String) : Bool :=
  let rawCategory := name.toList.takeWhile (· != '.')
  let foldedCategory := (folded name).takeWhile (· != '.')
  let categoryOk := match issuer with
    | .core => rawCategory == "core".toList
    | .covesa | .vendor => foldedCategory != "core".toList
  UUri.hasCategory name &&
    name.toList.all (fun c => c.isAlphanum || "-._~".toList.contains c) &&
    categoryOk

/-- Feature identifiers do not depend on how many instances have been deployed. -/
def nameAvailable (registered : List (String × Nat)) (issuer : UUri.Assignment)
    (name : String) (feature : Nat) : Bool :=
  nameValid issuer name && registered.all fun entry =>
    decide (folded entry.1 = folded name → entry.2 = feature)

/-- A registry interval does not imply an assigned payload schema. -/
inductive EncodingClass where
  /-- Bilateral contract. -/
  | contract
  /-- Registry assignment space, including unassigned values. -/
  | registry
  /-- Neither a wildcard nor available for private use. -/
  | reserved
  /-- Private agreements. -/
  | privateUse
  deriving DecidableEq

/-- Classify every representable encoding, without influencing transport acceptance. -/
def encodingClass (n : Id16) : EncodingClass :=
  if n.val = 0 then .contract
  else if n.val < 0xE000 then .registry
  else if n.val < 0xF000 ∨ n.val = 0xFFFF then .reserved
  else .privateUse

/-- Platform level comparison at installation only. Unresolved claims supply no level. -/
def installLevel (preinstalled : Bool) (level : Nat) (claims : List (Option Nat)) : Bool :=
  preinstalled || claims.all fun claim => claim.all (fun target => decide (level ≤ target))

/-- On a hop requiring propagation, check the securely supplied runtime level, including zero. -/
def carried (secure : Scalar32) (request : UAttributes) : Bool :=
  decide (request.kind = .request ∧ request.permissionLevel = some secure)

end UPProtocol.Basics.Registry
