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

The coverage inventory identifies the extracted operations and their headline postconditions.
Registered A01 entries name their pinned spec definitions and concrete witnesses. Other rows
describe implementation helpers, modeled library calls or tested boundaries. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. The oracle and directed tests additionally distinguish Rust error variants
and ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline`, `UpCoreUri.Headline` and the
`UpCoreAttributes.*` modules provide the registered proof roots. `UpCoreAttributes.Witness`
applies the attribute headlines to concrete arguments. `UpCoreTransport.Refine`
relates the lease and admitted reservation operations to the pinned transport model.
The transport witness module imports this root separately. -/
