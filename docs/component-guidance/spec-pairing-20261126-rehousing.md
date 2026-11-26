# Specification pairing — November 26, 2026 (rehousing update)

`up-spec/` now holds an exact copy of up-spec commit
`497700ee00c4d9bb6b2974e96723eac85687ff51`, tree
`4a9b5ef7481d2b8935be52439455e4cdbd25adcf`, from `PLeVasseur/up-spec`, branch
`facet/v6-closeout-resources`. Its parent is commit
`73b08860e9e7454d8d69661f38e9cd9d5143c7d5`, tree
`94aed879d278429f9d48359181887d470f885c9a`, the copy that SDK commit
`3d0c2c83e48dbb37f929de263bf4bccd4843c5bf` mirrored. That earlier pairing is
described in [its record](spec-pairing-20261126.md), which stays as the record
of that intermediate pairing and of the delta from the older
`fc32a01fe7ec772940c143bce4f0973896a9decb` copy. This update is applied on SDK
commit `3d0c2c83e48dbb37f929de263bf4bccd4843c5bf`, which sits on the
unaccepted Source7 preservation checkpoint.
[`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json) records the new commit and
tree.

The update moves three files into `up-l1/bindings/` and adjusts the pages that
link to them. The copy remains the working baseline of the current-spec
alignment programme. It is source availability only. It establishes no review,
implementation conformance, trace result or safety qualification.

## Copy method

The previous `up-spec/` was removed with `git rm -r` and recreated, file by
file, from the programme's frozen export of the commit. That export is bound by
its manifest, SHA-256
`5e909a61fc072b77c5bb662457466ca5d1fcd1a35cb3f2856ced9b07f877b278`, which lists
937 regular files, all mode `100644`. Each file's size, SHA-256 and Git blob ID
were checked against the manifest before it was written, its SHA-256 again after
writing, and every staged blob ID against the manifest. For the staged index,
`git write-tree --prefix=up-spec/` printed
`4a9b5ef7481d2b8935be52439455e4cdbd25adcf`, the commit's tree, so the copy is
exact. Nothing inside `up-spec/` was edited by hand.

## What changed in the specification

Paths in this record are relative to `up-spec/`. Exactly eleven paths changed
(compared without rename detection):

| Change | Paths |
|---|---|
| Deleted | `up-l1/someip.adoc`, `up-l1/cloudevents.adoc`, `up-l1/cloudevents.drawio.svg` |
| Added | `up-l1/bindings/someip.adoc`, `up-l1/bindings/cloudevents.adoc`, `up-l1/bindings/cloudevents.drawio.svg` |
| Modified | `README.adoc`, `languages.adoc`, `up-l1/README.adoc`, `up-l1/bindings/README.adoc`, `up-l1/utransport.adoc` |

The three added files are the three deleted ones, moved into `up-l1/bindings/`.
The SVG is byte-identical, with the same blob ID. In the two moved pages, only
relative link targets were rewritten for the deeper directory (38 in
`someip.adoc`, 18 in `cloudevents.adoc`). Each rewritten target still names the
same file and fragment. `someip.adoc` also gained one line, an anchor (see
below). The five modified pages now link to the new paths instead of the old
ones (10 links). Their six links to the SOME/IP service translation now use the
new anchor, and some sentences around those links were reworded.

The subtrees `conformance/` (`71da37e86698a0fb3ff2efe2c5ca6876ad1de5ef`),
`safety/` (`ae19cd358dd17d0b6f76bca974b3dafae875c6dc`) and `up-core-api/`
(`cb920ad6cc12550b381caec0f0f7f124b481ce94`) are identical to the previous copy.
No build input changed: `build.rs` and the package `include` entry read only
`up-core-api/`, and the `.feature` files read by the TCK tests are under
`basics/`, where no path changed.

## Relocated items

An item census of both trees, outside `conformance/`, finds the same 528 item
definitions, 512 distinct IDs and 41 coverage tags. No item was added, removed
or given a new revision, and no item's `oft-needs`, `oft-tags`, `oft-covers` or
title changed. Exactly these 18 items moved between files, each with the same
ID and revision:

| Item | Old location | New location |
|---|---|---|
| `req~up-transport-someip-service-translation~1` | `up-l1/someip.adoc:50` | `up-l1/bindings/someip.adoc:51` |
| `dsn~up-transport-someip-profile~1` | `up-l1/someip.adoc:355` | `up-l1/bindings/someip.adoc:356` |
| `dsn~up-transport-someip-uri-mapping~1` | `up-l1/someip.adoc:436` | `up-l1/bindings/someip.adoc:437` |
| `dsn~up-transport-someip-identifiers~1` | `up-l1/someip.adoc:482` | `up-l1/bindings/someip.adoc:483` |
| `dsn~up-transport-someip-client-identity~1` | `up-l1/someip.adoc:521` | `up-l1/bindings/someip.adoc:522` |
| `dsn~up-transport-someip-attributes-mapping~1` | `up-l1/someip.adoc:545` | `up-l1/bindings/someip.adoc:546` |
| `dsn~up-transport-someip-request-correlation~1` | `up-l1/someip.adoc:643` | `up-l1/bindings/someip.adoc:644` |
| `dsn~up-transport-someip-message-type-mapping~1` | `up-l1/someip.adoc:761` | `up-l1/bindings/someip.adoc:762` |
| `dsn~up-transport-someip-sink-source-mapping~1` | `up-l1/someip.adoc:887` | `up-l1/bindings/someip.adoc:888` |
| `dsn~up-transport-someip-commstatus-mapping~1` | `up-l1/someip.adoc:949` | `up-l1/bindings/someip.adoc:950` |
| `dsn~up-transport-someip-inbound-admission~1` | `up-l1/someip.adoc:1012` | `up-l1/bindings/someip.adoc:1013` |
| `dsn~up-transport-someip-entry-lifecycles~1` | `up-l1/someip.adoc:1162` | `up-l1/bindings/someip.adoc:1163` |
| `dsn~up-transport-someip-results~1` | `up-l1/someip.adoc:1492` | `up-l1/bindings/someip.adoc:1493` |
| `dsn~up-transport-someip-notification-delivery~1` | `up-l1/someip.adoc:1551` | `up-l1/bindings/someip.adoc:1552` |
| `dsn~up-transport-someip-counted-events~1` | `up-l1/someip.adoc:1590` | `up-l1/bindings/someip.adoc:1591` |
| `dsn~up-transport-someip-subscription-mapping~1` | `up-l1/someip.adoc:1659` | `up-l1/bindings/someip.adoc:1660` |
| `dsn~cloudevents-umessage-mapping~4` | `up-l1/cloudevents.adoc:53` | `up-l1/bindings/cloudevents.adoc:53` |
| `dsn~ce-payload-opaque-carriage~2` | `up-l1/cloudevents.adoc:201` | `up-l1/bindings/cloudevents.adoc:201` |

The SOME/IP items are one line lower because of the added anchor line. The
statement text of eight SOME/IP items differs from the previous copy only in
relative link targets: `req~up-transport-someip-service-translation~1`,
`dsn~up-transport-someip-identifiers~1`,
`dsn~up-transport-someip-attributes-mapping~1`,
`dsn~up-transport-someip-request-correlation~1`,
`dsn~up-transport-someip-message-type-mapping~1`,
`dsn~up-transport-someip-entry-lifecycles~1`,
`dsn~up-transport-someip-results~1` and
`dsn~up-transport-someip-subscription-mapping~1`. The other ten moved items are
textually identical. No item that stayed in its file changed.

## SOME/IP anchors

`up-l1/bindings/someip.adoc` keeps the heading anchor
`someip-service-translation` (line 47, on the heading "The SOME/IP service
translation"). It adds the anchor `req-up-transport-someip-service-translation`
(line 50) on the block of `req~up-transport-someip-service-translation~1`. The
previous copy had only the first.

## Changes outside `up-spec/`

- [`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json): `up_spec_commit` and
  `up_spec_tree` name the new copy. `up_spec_safety_tree` was recomputed and is
  unchanged. Every other field is unchanged.
- This record is new.
- The opening banners of [the trace note](implementation-traceability.md) and
  [the safety manual](../../safety-manual/README.md) now name the new copy and
  point to this record. Everything below each banner is unchanged and remains
  historical.
- [`.env.oft-current`](../../.env.oft-current) is unchanged. Its directory
  token `up-spec/up-l1` covers the new paths. It was re-checked on the new tree.
  Every token resolves to an existing path, all 58 files with an item
  definition or coverage tag outside `conformance/` are covered, and nothing
  under `conformance/` is matched.

## Known locator drift

Recorded, not corrected. Proposed owner: SDK coordinator, Stage 1
configuration or documentation slice.

| Where | What |
|---|---|
| [`.env.oft-latest`](../../.env.oft-latest), line 16 | Its token `up-spec/up-l1/cloudevents.adoc` now names no path, in addition to its earlier dead tokens `up-spec/safety/seooc-up-rust`, `*.adoc` and `*.feature`. It now leaves 40 of the 58 item- or tag-bearing spec files out. It left out 39 before; the added one is `up-l1/bindings/cloudevents.adoc`. |
| [`payload-encoding.md`](payload-encoding.md), lines 199 and 201 | Names `up-spec/up-l1/cloudevents.adoc` and `up-spec/up-l1/someip.adoc`, and the older item revision `dsn~ce-payload-opaque-carriage~1`; the mirrored spec defines revision 2. The note needs reconciliation as a whole. |

The links to `eclipse-uprotocol/up-spec` at tag `v1.6.0-alpha.7` in
`src/lib.rs` and `src/guide/utransport.md` point to a fixed upstream tag, not
to this copy, and are unaffected. Under `conformance/`, nine historical files
(14 lines) still name the old locations or the heading anchor. They are
unchanged and remain historical.

## Limits

- No build, test, trace, link check, rendering or workflow was run. Nothing is
  claimed about conformance, coverage or qualification. No review is claimed,
  and no applicability decision was made.
- Implementation trace tags and the safety manual were not reconciled with this
  specification. Reconciliation is Stage 1 work.
- `tools/ci/check_safety_manual.py` still fails with the same `OWNERSHIP_SPEC`
  result as before this update. Nothing was fixed.
- Whether the anchors resolve in rendered output was not checked.
- The commit, its parent and tree come from the export manifest. The tree was
  verified by Git tree equality. The repository and branch names were not
  checked against GitHub.
- [The previous record](spec-pairing-20261126.md), the earlier pairing records,
  `.env.oft-latest`, code, code trace tags, workflows and tag filters are
  unchanged.
