-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs
import UpCoreUuid.Headline

/-! # `up-core` release root

Every public function of `up-core` (and the private helpers listed in `coverage.json`) has a
headline theorem: it returns successfully in Aeneas and satisfies its full postcondition,
anchored to a definition from the pinned `UPProtocol.Spec.Basics.*` modules.

* `UpCoreStatusHexAllProofs`: `status` and `hex` (headlines in `UpCoreStatusHex.Headline`).
* `UpCoreUuid.Headline`: `uuid` and `uuid::issuer` (headlines in `UpCoreUuid.Headline`).

`UpCoreUuid.Witness` (which imports `UpCoreStatusHex.Witness`) applies every headline to concrete
arguments. -/
