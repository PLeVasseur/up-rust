# Specification pairing — November 26, 2026 (SDK-SPEC-003 update)

`up-spec/` now holds an exact copy of up-spec commit
`2a3b177fae9b2ff7a289948cb1b170226b3feac5`, tree
`db28247a03baa3f14128691fcc406b698cd9fd53`, from `PLeVasseur/up-spec`, branch
`facet/v6-closeout-resources`. It replaces the copy of commit
`3ba9fdf7ccf58bf2ebebcb96401c8305cd84f147`, tree
`9eb3da10d7031ad04cd1443545b81c0fb02dca95`, that SDK commit
`971b59f534aa00ee6e6e97b1c48a069660ff997e` mirrored. That pairing is described
in [its record](spec-pairing-20261126-sdk-spec-001.md), which stays as the record
of that pairing. The programme's records name the published commit
`cb0be503c98c456da860466795793b3965b9b10b` as the sole parent of `2a3b177f`, and
`3ba9fdf7` as its sole parent; that intermediate commit was not mirrored. This
update is applied on SDK commit `015935e7e4ef42a0f9353e2644ccc8fe42713211`, which
descends from `971b59f5` through three commits that leave `up-spec/` unchanged.
[`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json) records the new commit and
tree.

The update is the bounded correction SDK-SPEC-003 to one page. The copy
remains the working baseline of the current-spec alignment programme. It is
source availability only. It establishes no review, implementation
conformance, trace result or safety qualification.

## Copy method

The previous `up-spec/` was removed with `git rm -r` and recreated, file by
file, from the programme's frozen export of the commit. That export is bound by
its manifest, SHA-256
`bda9df0652b98577116dd97dee7fff5e4006ad84d32e62a05a31e7e0c2973e6b`, which lists
937 regular files, all mode `100644`. Each file's size, SHA-256 and Git blob ID
were checked against the manifest before it was written and again after
writing, and every staged blob ID against the manifest. For the staged index,
`git write-tree --prefix=up-spec/` printed
`db28247a03baa3f14128691fcc406b698cd9fd53`, the commit's tree, so the copy is
exact. Nothing inside `up-spec/` was edited by hand.

## What changed in the specification

Paths in this record are relative to `up-spec/`. Exactly one path changed
(compared without rename detection): `basics/platform.adoc`, modified, now 372
lines (before: 368). No path was added, deleted or moved.

An item census of both trees, outside `conformance/`, finds the same 528 item
definitions and 41 coverage tags. No item was added, removed or moved, and no
item's `oft-needs`, `oft-tags`, `oft-covers` or title changed. One item has a
new revision, and no item's text changed at an unchanged identifier. The
location is the item's declaration line:

| Item | Revision | Location at the new pin | Previous location |
|---|---|---|---|
| `req~ssr-atomic-width` | 6 → 7 | `basics/platform.adoc:197` | `basics/platform.adoc:197` |

Its `ID::` line is now line 253 (before: 249). Under "Core code", a new
sentence at line 230 defines the term: "A pointer-sized atomic integer is an
atomic integer whose width follows the target's pointer width on every target;
a fixed-width atomic integer is not a pointer-sized atomic integer, even on a
target whose pointer width equals its width." The rule on what core keeps in
those atomics (line 233) now names "core's pointer-sized atomic integers"
instead of "core's pointer-sized atomics", and so does the matching review
entry (line 267). The rewritten "Scoped replacement" clause (lines 245–249)
says that revision 7 "replaces one rule of revision 6 of this item", that "the
rule reaches core's pointer-sized atomic integers, as "Core code" defines them,
and not an atomic pointer", and that "Every other rule of revision 6 of this
item is unchanged in this revision for each actor to which both revisions give
a duty".

Besides the two identifier lines, the added or changed lines are 230, 233,
245–249 and 267; they replace lines 232, 244–245 and 263 of the previous page,
and line 230 is new. The item's ASIL, "Allocated to" and "Verification" lines
are unchanged. Outside `conformance/`, the specification names the item with a
revision only on lines 197 and 253, both at revision 7.

The other five items in `basics/platform.adoc` are unchanged in text. Four
keep their lines: `req~ssr-platform-contract~6` (19),
`req~ssr-platform-init-only~1` (95), `req~ssr-platform-entropy~5` (117) and
`req~ssr-platform-classified~1` (176). `req~ssr-atomic-windows~4` is now at
line 285 (before: 281): every line after line 263 of the previous page is four
lines further down. No item in any other file changed or moved.

Every other file is identical to the previous copy, and so is every other
subtree: `conformance/` (`71da37e86698a0fb3ff2efe2c5ca6876ad1de5ef`), `safety/`
(`ae19cd358dd17d0b6f76bca974b3dafae875c6dc`), `up-core-api/`
(`cb920ad6cc12550b381caec0f0f7f124b481ce94`), `up-l1/`
(`4c026434e3c81bc52bcedf922a9791ccabc4fc7d`), `up-l2/`
(`0145ffe5e6aafdce0e3e5eee585a646d67f2b926`), `up-l3/`
(`aed321cad1db4d71074cf1953039478d6c97af04`), `languages/`
(`ecfc1599615cdbedbfc09d0b9a27f946ea4f65f8`) and `.github/`
(`dfbc1ab26217f344f381d86506fb089b7016eeb7`). In `basics/`, only the one page
differs, and the 14 files directly under `up-spec/` are unchanged. No build or
test input changed: `build.rs` and the package `include` entry read only
`up-core-api/`, and the `.feature` files under `basics/` that the TCK tests read
are unchanged.

## Changes outside `up-spec/`

- [`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json): `up_spec_commit` and
  `up_spec_tree` name the new copy. `up_spec_safety_tree` was recomputed and is
  unchanged. Every other field is unchanged.
- This record is new. [The previous record](spec-pairing-20261126-sdk-spec-001.md)
  and the earlier pairing records are unchanged.
- The opening banner of [the trace note](implementation-traceability.md) now
  names the new copy and points to this record. The opening banner of
  [the safety manual](../../safety-manual/README.md) now names the new copy, and
  its link now points to this record; before this update it still pointed to
  [the rehousing record](spec-pairing-20261126-rehousing.md). Everything below
  each banner is unchanged and remains historical.
- [`.env.oft-current`](../../.env.oft-current) is unchanged. It was re-checked
  on the new tree. Every token resolves to an existing path, all 58 files with
  an item definition or coverage tag outside `conformance/` are covered (the
  changed page by `up-spec/basics`), and nothing under `conformance/` is
  matched.

## Trace tags and prose left at earlier revisions

Eight implementation trace tags outside `up-spec/` name the item at revision 1,
which was not the mirrored revision before this update either: two `impl` and
six `utest` tags name `req~ssr-atomic-width~1`. None names revision 6 or 7. All
eight are under `core/`, which the live trace intake reads. They were left as
they are:

| Place | Kind | Names |
|---|---|---|
| `core/src/transport/deadline_monitor.rs:24` | impl | `req~ssr-atomic-width~1` |
| `core/src/transport/deadline_monitor/count_schedule.rs:11` | impl | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/host.rs:81` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:26` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:91` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:179` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests.rs:226` | utest | `req~ssr-atomic-width~1` |
| `core/src/transport/metadata/deadline/tests/route_controls.rs:91` | utest | `req~ssr-atomic-width~1` |

Outside the pairing records, nine prose mentions of the item at an earlier
revision were also left as they are: one in the historical body of
[the trace note](implementation-traceability.md) (line 447, revision 2) and
eight in `tools/ci/`, at revision 1 (`atomic-facade-abi.md` lines 34 and 42,
`check_core_gates.py` line 30, and `test_atomic_import_gate.py` lines 13, 40,
57, 66 and 86). [The previous record](spec-pairing-20261126-sdk-spec-001.md)
names the item eleven times, ten times at revision 1 and once at revision 6; it
stays as the record of its pairing. Apart from this record, nothing outside
`up-spec/` names revision 7. Proposed owner: SDK coordinator, Stage 1 platform
work package, clause by clause with its evidence.

## Limits

- Apart from the document check below, no build, test, trace, link check,
  rendering or workflow was run. Nothing is claimed about conformance, coverage
  or qualification. No review is claimed, and no applicability decision was
  made.
- Implementation trace tags and the safety manual were not reconciled with this
  specification. Reconciliation is Stage 1 work.
- `tools/ci/check_safety_manual.py` still fails with the same `OWNERSHIP_SPEC`
  result as before this update; `up-spec/safety/` is unchanged. Nothing was
  fixed.
- The commit and tree come from the export manifest. The tree was verified by
  Git tree equality. The parent links and the repository and branch names were
  not checked against GitHub.
- `.env.oft-latest`, code, code trace tags, workflows and tag filters are
  unchanged.
