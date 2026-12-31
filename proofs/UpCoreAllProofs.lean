-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs
import UpCoreUuid.Headline
import UpCoreUri.Headline
import UpCoreAttributes.Endpoint
import UpCoreAttributes.Scalars
import UpCoreAttributes.Text
import UpCoreAttributes.Trace
import UpCoreAttributes.Validate
import UpCoreAttributes.Header
import UpCoreAttributes.Owned
import UpCoreAttributes.Send
import UpCoreAttributes.Eq
import UpCoreTransport.Refine
import UpCoreTransport.Loan
import UpCoreTransport.Wire
import UpCoreTransport.Combinators
import UpCoreTransport.Messaging
import UpCoreTransport.SplitTxRx
import UpCoreTransport.Witness
import UpCorePlatform.Headline
import UpCorePlatform.NonVacuity
import UpCoreProfiles
import UpCoreBootDeadline
import UpCoreTime
import UpCoreUuid.SafetyIssuer
import UpCoreUuid.ValuePack
import UpCoreUri.ValuePack
import UpCoreAttributes.ValuePack
import UpCoreStatusHex.ValuePack
import UpCoreDiag

/-! # `up-core` release root

This root aggregates the refinement headlines covering the extracted `up-core` operations,
anchored to the pinned `UPProtocol.Spec` definitions with concrete non-vacuity witnesses and
local implementation contracts for internal helpers and modeled library calls. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. Directed Rust tests additionally distinguish Rust error variants and
ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline`, `UpCoreUri.Headline` and the
`UpCoreAttributes.*` modules provide the proof roots. `UpCoreTransport.Refine`
relates the lease and admitted reservation operations to the pinned transport model,
`UpCoreTransport.Loan` covers scoped zero-copy helpers and disjoint transforms,
`UpCorePlatform.Headline` covers geometry, native descriptors, capacity and byte order,
and `UpCoreTransport.Witness` / `UpCorePlatform.NonVacuity` aggregate the concrete
non-vacuity witnesses across all slices into this root. -/
