# Specification pairing — November 26, 2026

`up-spec/` now holds an exact copy of up-spec commit
`73b08860e9e7454d8d69661f38e9cd9d5143c7d5`, tree
`94aed879d278429f9d48359181887d470f885c9a`, from `PLeVasseur/up-spec`, branch
`facet/v6-closeout-resources`. It replaces the copy of commit
`fc32a01fe7ec772940c143bce4f0973896a9decb`, tree
`f37601079155bef80609bdb3b1bb673e25362ba1`, from the same repository, branch
`codex/20261112-api-redesign-backup`. The change is applied on SDK commit
`587612d0ca6e171d2ba704b42a309565cb074495`, the unaccepted Source7 preservation
checkpoint. [`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json) records the new
identity and the safety subtree `ae19cd358dd17d0b6f76bca974b3dafae875c6dc`.

The copy is the working baseline of the current-spec alignment programme. It is
source availability only. It establishes no whole-source closure, review,
implementation conformance, trace result or safety qualification.

## Copy method

The previous `up-spec/` was removed with `git rm -r` and recreated, file by
file, from the programme's frozen export of the commit. That export is bound by
its manifest, SHA-256
`a0ee946cf75033b34f465bdac59b263372a2c552d9ccf51888e04d144a4cbb64`, which lists
937 regular files, all mode `100644`. Each file's size, SHA-256 and Git blob ID
were checked against the manifest before it was written, its SHA-256 again after
writing, and every staged blob ID against the manifest. For the staged index,
`git write-tree --prefix=up-spec/` printed
`94aed879d278429f9d48359181887d470f885c9a`, the commit's tree, so the copy is
exact. Nothing inside `up-spec/` was edited by hand. The directory holds
ordinary files, not a submodule.

## What changed in the specification

| Measure | Count |
|---|---|
| Paths added / removed / changed / identical | 799 / 7 / 56 / 82 |
| … of which under `conformance/` | 786 / 0 / 9 / 25 |
| Item definitions outside `conformance/`, old → new | 504 → 528 |
| Distinct item IDs, old → new | 479 → 512 |
| Files with item definitions, old → new (plus 7 files with only coverage tags in each) | 48 → 51 |
| IDs added in a new family / removed with their family | 25 / 1 |
| Families whose revision changed | 87 |
| IDs that moved between files at the same revision | 80 |
| IDs whose `oft-needs`, `oft-tags`, `oft-covers` or title changed | 13 |
| IDs whose statement text changed at the same revision | 125 |
| IDs defined more than once in the new tree | 16 |

The seven removed paths are the `up-l1/` documents `bindings.adoc`,
`iceoryx2.adoc`, `iceoryx2-frame.adoc`, `lola.adoc`, `lola-envelope.adoc`,
`mqtt_5.adoc` and `zenoh.adoc`; `up-l1/bindings/` is new. Of the 16 IDs defined
twice, 14 appear in both `up-l3/usubscription/v3` and `v4`, and 2 in both
`up-l3/udiscovery/v3/client.adoc` and `service.adoc`.

## Build inputs

`build.rs` compiles ten `.proto` files from `up-spec/up-core-api/`. Only
`uprotocol/v1/uattributes.proto` changed, and only in a comment: the `reqid`
comment now says the field is mandatory for RPC Response messages. The package
`include` entry `/up-spec/up-core-api/uprotocol/*` covers 16 files. Four of them
changed: that proto; `core/usubscription/v4/usubscription.proto` (trace-tag
comments only, not compiled); `core/usubscription/v4/usubscription-asyncapi.yaml`
(schema and channel references, quoting, summaries and trace-tag comments, not
compiled); and `core/README.adoc` (one sentence). The `.feature` files read by
`tests/tck_uuid.rs` and `tests/tck_uuri.rs` are unchanged. No build was run.

## Changes outside `up-spec/`

- [`.env.oft-current`](../../.env.oft-current) holds the live trace intake.
  `UP_SPEC_FILE_PATTERNS` now names the top-level documents and the directories
  `basics`, `languages`, `safety`, `up-core-api`, `up-l1`, `up-l2` and `up-l3`.
  Together they hold every item definition and coverage tag of the copied tree
  outside `conformance/`. Three tokens that named no existing path were
  removed, as were three explicit file names, which a later move inside a
  directory would break. `COMPONENT_FILE_PATTERNS` drops two root globs that
  matched nothing. It adds every other directory that holds a `Cargo.toml`, and
  the root package's `benches`. `docs` stays out deliberately. `OFT_TAGS` and
  `OFT_REPORT_TAGS` are unchanged; a comment now marks them as inherited and
  provisional, not authoritative for applicability.
- [`CORE-SOURCE-PIN.json`](../../CORE-SOURCE-PIN.json) records the new commit,
  tree, branch and safety subtree, and a rewritten packaging statement.
- This record is new.
- The opening banners of [the trace note](implementation-traceability.md) and
  [the safety manual](../../safety-manual/README.md) now name the new copy and
  point to this record. Everything below each banner is unchanged and remains
  historical.

## Configuration surfaces

Proposed owner for every row except the two safety-manual rows: SDK
coordinator, Stage 1 configuration slice. For those two rows: SDK coordinator,
Stage 1 safety-manual reconciliation.

| Surface | What it reads | State after this commit |
|---|---|---|
| `.env.oft-current` | Spec and component intake, tag filters | Corrected in Stage 0 (intake). Tag filters unchanged and provisional. |
| `.env.oft-latest` | Same variables, for the latest-spec job | Drift recorded, not corrected. Its tokens `up-spec/safety/seooc-up-rust`, `*.adoc` and `*.feature` match nothing. Its explicit `up-spec/up-l1/cloudevents.adoc` breaks when that file moves. It leaves 39 of the 58 item- or tag-bearing spec files out. |
| `nightly.yaml` | `.env.oft-current`, through the pinned ci-cd tracing workflow | No drift found. |
| `safety-coverage-report.yaml` | `.env.oft-current` with `OFT_REPORT_TAGS` | No drift found. |
| `latest-up-spec-compatibility.yaml` | `cd up-spec`, `git checkout main`, `git pull`; `.env.oft-latest` | Drift recorded, not corrected. The Git step acts on the SDK repository, not on up-spec. The job must not be run for this branch, and its results are not evidence until it is redesigned. |
| `safety-manual.yaml` | `up-spec/safety/**/*.adoc` through the checker | Drift recorded, not corrected. |
| `tools/ci/check_safety_manual.py` | Spec safety tree and ownership registry v2 | Drift recorded, not corrected. It fails before and after this change with the same `OWNERSHIP_SPEC` result. |
| `release.yaml` | `.env.oft-current`; tars `$UP_SPEC_FILE_PATTERNS` | Corrected in Stage 0 through `.env.oft-current`. At the base, three tokens named no path. The tarball input is now 106 files, none under `conformance/`. |
| `check.yaml` | Builds, link check, `feature_gate.py` | Drift recorded, not corrected: the feature check. |
| `tools/ci/feature_gate.py` | `up-spec` as a gitlink | Drift recorded, not corrected. The problem already existed at the base. |

## Limits

- No build, test, trace, link check or workflow was run. Nothing is claimed
  about conformance, coverage or qualification, and no applicability decision
  was made.
- Implementation trace tags and the safety manual were not reconciled with this
  specification. Row-by-row reconciliation is Stage 1 work.
- The historical conformance records under `up-spec/conformance/` are part of
  the copied tree and remain historical. The trace intake leaves them out.
- The intake is deliberately inclusive. It contains 16 IDs that are defined
  twice. No trace was run, so coverage is unknown.
- The commit and tree were verified through the export manifest and Git tree
  equality. The repository and branch names were not checked against GitHub.
- The earlier pairing records and `.gitmodules` are unchanged.
