# Specification pairing — November 26, 2026 (SDK-SPEC-001 update)

`up-spec/` now holds an exact copy of up-spec commit
`3ba9fdf7ccf58bf2ebebcb96401c8305cd84f147`, tree
`9eb3da10d7031ad04cd1443545b81c0fb02dca95`, from `PLeVasseur/up-spec`, branch
`facet/v6-closeout-resources`. It replaces the copy of commit
`497700ee00c4d9bb6b2974e96723eac85687ff51`, tree
`4a9b5ef7481d2b8935be52439455e4cdbd25adcf`, that SDK commit
`b5bf3c08dcacfaa0702f115a567a002c7c32c2eb` mirrored. That pairing is described
in [its record](spec-pairing-20261126-rehousing.md), which stays as the record
of that pairing. The programme's records name `497700ee` as the sole parent of
`3ba9fdf7`. This update is applied on SDK commit
`b5bf3c08dcacfaa0702f115a567a002c7c32c2eb`, which sits on Stage 0B commit
`3d0c2c83e48dbb37f929de263bf4bccd4843c5bf` and, below it, on the unaccepted
Source7 preservation checkpoint `587612d0ca6e171d2ba704b42a309565cb074495`.
[`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json) records the new commit and
tree.

The update is the bounded correction SDK-SPEC-001 to two pages. The copy
remains the working baseline of the current-spec alignment programme. It is
source availability only. It establishes no review, implementation
conformance, trace result or safety qualification.

## Copy method

The previous `up-spec/` was removed with `git rm -r` and recreated, file by
file, from the programme's frozen export of the commit. That export is bound by
its manifest, SHA-256
`bf02059125fe7bb967f3db469c16340c840596d8eccf097f921585592259afeb`, which lists
937 regular files, all mode `100644`. Each file's size, SHA-256 and Git blob ID
were checked against the manifest before it was written and again after
writing, and every staged blob ID against the manifest. For the staged index,
`git write-tree --prefix=up-spec/` printed
`9eb3da10d7031ad04cd1443545b81c0fb02dca95`, the commit's tree, so the copy is
exact. Nothing inside `up-spec/` was edited by hand.

## What changed in the specification

Paths in this record are relative to `up-spec/`. Exactly two paths changed
(compared without rename detection), both modified: `basics/platform.adoc` and
`basics/configurations.adoc`. No path was added, deleted or moved.

An item census of both trees, outside `conformance/`, finds the same 528 item
definitions and 41 coverage tags. No item was added, removed or moved, and no
item's `oft-needs`, `oft-tags`, `oft-covers` or title changed. Four items have a
new revision, and one item's text changed at the same revision. Locations are
the item's declaration line:

| Item | Revision | Location at the new pin | Previous location |
|---|---|---|---|
| `req~ssr-platform-contract` | 5 → 6 | `basics/platform.adoc:19` | `basics/platform.adoc:19` |
| `req~ssr-platform-entropy` | 4 → 5 | `basics/platform.adoc:117` | `basics/platform.adoc:113` |
| `req~ssr-atomic-width` | 5 → 6 | `basics/platform.adoc:197` | `basics/platform.adoc:186` |
| `req~ssr-atomic-windows` | 3 → 4 | `basics/platform.adoc:281` | `basics/platform.adoc:263` |
| `req~sdk-owned-frame-extension-public` | 1, unchanged | `basics/configurations.adoc:26` | `basics/configurations.adoc:26` |

The four items now also bind a platform backend that is neither shipped with
the element nor supplied by an integrator; for example, `basics/platform.adoc`
line 59 reads: "Each platform backend that is not shipped with the element and
that no integrator supplies (including one that an explicit extension composer
provides with its explicit extension package) *MUST* keep the rules that this
item gives a platform backend of the element, and the element keeps its own
rules of this item with it." Each of the four says, in its "Scoped replacement"
clause, that the new revision replaces the previous one, "retiring,
reallocating or narrowing no duty" of it, and its "Allocated to" line now names
that kind of backend.

The added or changed statement lines are 58–59 and 62–63
(`req~ssr-platform-contract~6`), 138–143 (`req~ssr-platform-entropy~5`),
240–245 (`req~ssr-atomic-width~6`) and 319 and 325–327
(`req~ssr-atomic-windows~4`). The "Allocated to" lines are 69, 149, 251 and
333. The one for `req~ssr-platform-contract~6` also gains a first entry: "each
platform backend, for not letting its wait lose a wake that happens after the
caller observed the expected value and for having its prefault service make the
memory that the service is given resident before it returns".

In `req~sdk-owned-frame-extension-public~1`, the sentence at
`basics/configurations.adoc:56` that points to the platform contract now also
lists "one that is not shipped with the element and that no integrator
supplies", and says that the contract "states the duties of each" (before: "of
both").

Two other items in `basics/platform.adoc`, unchanged in text, are now lower:
`req~ssr-platform-init-only~1` (line 95, was 91) and
`req~ssr-platform-classified~1` (line 176, was 165). The other four items in
`basics/configurations.adoc` keep their lines. No item in any other file
changed or moved.

Every other subtree is identical to the previous copy: `conformance/`
(`71da37e86698a0fb3ff2efe2c5ca6876ad1de5ef`), `safety/`
(`ae19cd358dd17d0b6f76bca974b3dafae875c6dc`), `up-core-api/`
(`cb920ad6cc12550b381caec0f0f7f124b481ce94`), `up-l1/`
(`4c026434e3c81bc52bcedf922a9791ccabc4fc7d`), `up-l2/`
(`0145ffe5e6aafdce0e3e5eee585a646d67f2b926`), `up-l3/`
(`aed321cad1db4d71074cf1953039478d6c97af04`), `languages/`
(`ecfc1599615cdbedbfc09d0b9a27f946ea4f65f8`) and `.github/`
(`dfbc1ab26217f344f381d86506fb089b7016eeb7`). In `basics/`, only the two pages
differ. No build input changed: `build.rs` and the package `include` entry read
only `up-core-api/`, and the five `.feature` files under `basics/` that the TCK
tests read are unchanged.

## Changes outside `up-spec/`

- [`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json): `up_spec_commit` and
  `up_spec_tree` name the new copy. `up_spec_safety_tree` was recomputed and is
  unchanged. Every other field is unchanged.
- This record is new. [The previous record](spec-pairing-20261126-rehousing.md)
  and the earlier pairing records are unchanged.
- The opening banner of [the trace note](implementation-traceability.md) now
  names the new copy and points to this record. The opening banner of
  [the safety manual](../../safety-manual/README.md) now names the new copy; its
  link still points to the previous record. Everything below each banner is
  unchanged and remains historical.
- [`.env.oft-current`](../../.env.oft-current) is unchanged. It was re-checked
  on the new tree. Every token resolves to an existing path, all 58 files with
  an item definition or coverage tag outside `conformance/` are covered (the two
  changed pages by `up-spec/basics`), and nothing under `conformance/` is
  matched.

## Trace tags left at earlier revisions

Sixteen implementation trace tags outside `up-spec/` name two of the four
revised items at revision 1, which was not the mirrored revision before this
update either: 8 name `req~ssr-atomic-width~1` and 8 name
`req~ssr-atomic-windows~1`. None names `req~ssr-platform-contract` or
`req~ssr-platform-entropy`, and none names the revision mirrored before this
update or the new one. All 16 are under `core/`, which the live trace intake
reads. They were left as they are:

| Place | Kind | Names |
|---|---|---|
| `core/src/transport/deadline_monitor.rs:24` | impl | `req~ssr-atomic-width~1` |
| `core/src/transport/deadline_monitor/count_schedule.rs:11` | impl | `req~ssr-atomic-width~1` |
| `core/src/transport/deadline_monitor/count_schedule.rs:116` | impl | `req~ssr-atomic-windows~1` |
| `core/src/transport/deadline_monitor/count_schedule_tests.rs:58` | utest | `req~ssr-atomic-windows~1` |
| `core/src/transport/deadline_monitor/count_schedule_tests.rs:87` | utest | `req~ssr-atomic-windows~1` |
| `core/src/transport/deadline_monitor/count_schedule_tests.rs:98` | utest | `req~ssr-atomic-windows~1` |
| `core/src/transport/deadline_service.rs:2` | impl | `req~ssr-atomic-windows~1` |
| `core/src/transport/deadline_timing_tests.rs:66` | test | `req~ssr-atomic-windows~1` |
| `core/src/transport/metadata/deadline/host.rs:73` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/host_backend/mod.rs:384` | utest | `req~ssr-atomic-windows~1` |
| `core/src/transport/metadata/deadline/tests.rs:26` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:73` | utest | `req~ssr-atomic-windows~1` |
| `core/src/transport/metadata/deadline/tests.rs:88` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:169` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:214` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests/route_controls.rs:78` | utest | `req~ssr-atomic-width~1` |

Outside this record, nineteen prose mentions of the four items at earlier
revisions were also left as they are: 11 in the historical body of
[the trace note](implementation-traceability.md), at revision 2, and 8 in
`tools/ci/`, naming `req~ssr-atomic-width~1`. Apart from this record, nothing
outside `up-spec/` names `req~sdk-owned-frame-extension-public`. Proposed owner:
SDK coordinator, Stage 1 platform work package, clause by clause with its
evidence.

## Limits

- No build, test, trace, link check, rendering or workflow was run. Nothing is
  claimed about conformance, coverage or qualification. No review is claimed,
  and no applicability decision was made.
- Implementation trace tags and the safety manual were not reconciled with this
  specification. Reconciliation is Stage 1 work.
- `tools/ci/check_safety_manual.py` still fails with the same `OWNERSHIP_SPEC`
  result as before this update; `up-spec/safety/` is unchanged. Nothing was
  fixed.
- The commit and tree come from the export manifest. The tree was verified by
  Git tree equality. The parent link and the repository and branch names were
  not checked against GitHub.
- `.env.oft-latest`, code, code trace tags, workflows and tag filters are
  unchanged.
