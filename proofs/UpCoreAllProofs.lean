-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs
import UpCoreUuid.Headline
import UpCoreUri.Headline
import UpCoreAttributes.Endpoint
import UpCoreAttributes.Scalars
import UpCoreAttributes.Text
import UpCoreAttributes.Trace
import UpCoreAttributes.Validate
import UpCoreAttributes.Owned
import UpCoreAttributes.Send
import UpCoreAttributes.Eq
import UpCoreTransport.Refine

/-! # `up-core` release root

This root aggregates the refinement headlines covering the extracted `up-core` operations,
anchored to the pinned `UPProtocol.Spec` definitions with concrete non-vacuity witnesses and
local implementation contracts for internal helpers and modeled library calls. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. Directed Rust tests additionally distinguish Rust error variants and
ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline`, `UpCoreUri.Headline` and the
`UpCoreAttributes.*` modules provide the proof roots. `UpCoreAttributes.Witness`
applies the attribute headlines to concrete arguments. `UpCoreTransport.Refine`
relates the lease and admitted reservation operations to the pinned transport model.
The transport witness module imports this root separately. -/
