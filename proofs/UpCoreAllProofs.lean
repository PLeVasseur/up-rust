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
import UpCoreAttributes.Eq
import UpCoreTransport.Refine
import UpCoreTransport.Wire
import UpCoreTransport.Witness
import UpCorePlatform.Headline
import UpCorePlatform.NonVacuity
import UpCoreProfiles
import UpCoreBootDeadline
import UpCoreTime
import UpCoreUuid.SafetyIssuer

/-! # `up-core` release root

This root aggregates the refinement headlines covering the extracted `up-core` operations,
anchored to the pinned `UPProtocol.Spec` definitions with concrete non-vacuity witnesses and
local implementation contracts for internal helpers and modeled library calls. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. Directed Rust tests additionally distinguish Rust error variants and
ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline`, `UpCoreUri.Headline` and the
`UpCoreAttributes.*` modules provide the proof roots. `UpCoreTransport.Wire` covers
`encode_framed`, `decode_framed`, and `NoEnvelope`, `UpCoreTransport.Refine` relates the lease
table and clean `Loopback` `Tx`/`Rx` operations to the pinned transport model,
`UpCorePlatform.Headline` covers geometry, native descriptors, capacity and byte order,
and `UpCoreTransport.Witness`, `UpCorePlatform.NonVacuity`, `UpCoreProfiles.Witness`,
`UpCoreBootDeadline.Witness`, `UpCoreTime.Witness`, and `UpCoreUuid.SafetyIssuer.Witness`
aggregate concrete non-vacuity witnesses across every slice into this root. -/