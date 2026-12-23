-- SPDX-License-Identifier: Apache-2.0
import UpCoreStatusHexAllProofs
import UpCoreUuid.Headline
import UpCoreUri.Headline

/-! # `up-core` release root

The coverage inventory identifies the extracted operations and their headline postconditions.
Registered A01 entries name their pinned spec definitions and concrete witnesses. Other rows
describe implementation helpers, modeled library calls or tested boundaries. The URI parse,
checked-match and canonical-render relations establish success, value and refusal at the spec's
Option granularity. The oracle and directed tests additionally distinguish Rust error variants
and ordering.

`UpCoreStatusHexAllProofs`, `UpCoreUuid.Headline` and `UpCoreUri.Headline` provide the registered
proof roots. `UpCoreUri.Witness` applies the URI headlines to concrete arguments. -/
