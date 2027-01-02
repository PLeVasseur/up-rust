#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
: "${RUST_NIGHTLY:=nightly-2026-12-01}"
: "${PUBLIC_API_VERSION:=0.53.0}"
export CARGO_NET_OFFLINE=true
export RUSTUP_AUTO_INSTALL=0

expected_pubapi="cargo-public-api ${PUBLIC_API_VERSION}"
actual_pubapi="$(cargo "+${RUST_NIGHTLY}" public-api --version 2>/dev/null || true)"
if [ "$actual_pubapi" != "$expected_pubapi" ]; then
  printf 'error: expected %s on PATH, got %s\n' \
    "$expected_pubapi" "${actual_pubapi:-<missing>}" >&2
  exit 1
fi

out="$(mktemp -d)"
trap 'rm -rf -- "$out"' EXIT
# jq filter uses literal $variables, not shell expansions.
# shellcheck disable=SC2016
jq_api='
  . as $doc |
  [
    ($doc.index | to_entries[]
      | select(.value.crate_id == 0 and .value.visibility == "public")
      | .key as $id
      | if ($doc.paths[$id] // null) != null then
          "\($doc.paths[$id].kind):\($doc.paths[$id].path | join("::"))"
        else empty end),
    ($doc.index | to_entries[]
      | select(.value.crate_id == 0 and (.value.inner | has("impl")))
      | .value.inner.impl as $imp
      | ($imp.for.resolved_path.path // ($imp.for | tostring)) as $for
      | ($imp.trait.path // "") as $tr
      | $imp.items[]
      | tostring as $mid
      | $doc.index[$mid]
      | select(. != null and .crate_id == 0 and (.visibility == "public" or $tr != ""))
      | "impl:\($for):\($tr):\(.inner | keys[0]):\(.name // "")"),
    ($doc.index | to_entries[]
      | select(.value.crate_id == 0 and .value.visibility == "public" and .value.name != null)
      | "item:\(.value.inner | keys[0]):\(.value.name)")
  ] | unique[]
'
collect_deps() {
  local manifest="$1" target_dir="$2" out_file="$3"
  shift 3
  cargo "+${RUST_NIGHTLY}" check --offline --locked --message-format=json \
    --manifest-path "$manifest" --target-dir "$target_dir" "$@" \
    | jq -r 'select(.reason == "compiler-artifact") | .target.name as $n | .filenames[] | select(endswith(".rmeta") or endswith(".rlib") or endswith(".so") or endswith(".dylib")) | "\($n)\t\(.)"' \
    >"$out_file"
}
collect_deps qm/Cargo.toml "$out/qm-target" "$out/qm.arts"
collect_deps verification/diagnostics/binding-loom/Cargo.toml "$out/loom-target" "$out/loom.arts" --tests

dep_flags() {
  awk -F'\t' '{ p=$2; sub(/\/[^\/]+$/, "", p); print "-Ldependency=" p }' "$1" | sort -u
}
art_path() {
  awk -F'\t' -v n="$2" '$1 == n && $2 ~ /\.rmeta$/ { print $2; exit }' "$1"
}
mapfile -t qm_lflags < <(dep_flags "$out/qm.arts")
mapfile -t loom_lflags < <(dep_flags "$out/loom.arts")

core_loom="$(art_path "$out/loom.arts" up_core)"
loom_meta="$(art_path "$out/loom.arts" loom)"
core_qm="$(art_path "$out/qm.arts" up_core)"
zeroize_qm="$(art_path "$out/qm.arts" zeroize)"
up_rust_qm="$(art_path "$out/qm.arts" up_rust)"

emit_api() {
  local name="$1" tag="$2"
  shift 2
  mkdir -p "$out/$name-$tag"
  rustdoc "+${RUST_NIGHTLY}" -Z unstable-options --output-format=json \
    --crate-name="$name" --crate-type=rlib --out-dir "$out/$name-$tag" "$@"
  jq -r "$jq_api" "$out/$name-$tag/$name.json" >"$out/$name-$tag.api"
}

diff_default_vs_test() {
  local name="$1"
  printf '=== %s (default vs cfg(test): names + signatures) ===\n' "$name"
  diff -u "$out/${name}-default.api" "$out/${name}-test.api"
  cargo "+${RUST_NIGHTLY}" public-api --color never --omit blanket-impls \
    diff --deny=all \
    "$out/${name}-default/${name}.json" \
    "$out/${name}-test/${name}.json"
}

emit_api up_core default --edition=2021 \
  --check-cfg="cfg(docsrs,test)" --check-cfg="cfg(charon)" \
  safety-core/crates/up-core/src/lib.rs
emit_api up_core test --edition=2021 \
  --check-cfg="cfg(docsrs,test)" --check-cfg="cfg(charon)" --cfg=test \
  safety-core/crates/up-core/src/lib.rs
diff_default_vs_test up_core

emit_api up_binding_core default --edition=2021 "${loom_lflags[@]}" \
  --extern="up_core=${core_loom}" \
  --check-cfg="cfg(docsrs,test)" --check-cfg="cfg(kani)" \
  --check-cfg="cfg(charon)" --check-cfg="cfg(loom)" \
  safety-bindings/crates/up-binding-core/src/lib.rs
emit_api up_binding_core test --edition=2021 "${loom_lflags[@]}" \
  --extern="up_core=${core_loom}" \
  --check-cfg="cfg(docsrs,test)" --check-cfg="cfg(kani)" \
  --check-cfg="cfg(charon)" --check-cfg="cfg(loom)" --cfg=test \
  safety-bindings/crates/up-binding-core/src/lib.rs
emit_api up_binding_core loom --edition=2021 "${loom_lflags[@]}" \
  --extern="up_core=${core_loom}" --extern="loom=${loom_meta}" \
  --check-cfg="cfg(docsrs,test)" --check-cfg="cfg(kani)" \
  --check-cfg="cfg(charon)" --check-cfg="cfg(loom)" --cfg=loom \
  safety-bindings/crates/up-binding-core/src/lib.rs
diff_default_vs_test up_binding_core

# `up_binding_core` default vs `cfg(loom)` is intentionally a names-only check:
# Loom atomics cannot be constructed in a `const` context, so the 12
# `maybe_const!` constructors drop `const` under `cfg(loom)` by design.
printf '=== up_binding_core (default vs cfg(loom): names-only) ===\n'
diff -u "$out/up_binding_core-default.api" "$out/up_binding_core-loom.api"

emit_api up_rust default --edition=2024 "${qm_lflags[@]}" \
  --extern="up_core=${core_qm}" --extern="zeroize=${zeroize_qm}" \
  --check-cfg="cfg(docsrs,test)" --check-cfg='cfg(feature, values("test-util"))' \
  qm/crates/up-rust/src/lib.rs
emit_api up_rust test --edition=2024 "${qm_lflags[@]}" \
  --extern="up_core=${core_qm}" --extern="zeroize=${zeroize_qm}" \
  --check-cfg="cfg(docsrs,test)" --check-cfg='cfg(feature, values("test-util"))' --cfg=test \
  qm/crates/up-rust/src/lib.rs
diff_default_vs_test up_rust

emit_api up_transport_inmemory default --edition=2024 "${qm_lflags[@]}" \
  --extern="up_core=${core_qm}" --extern="up_rust=${up_rust_qm}" \
  --check-cfg="cfg(docsrs,test)" \
  qm/crates/up-transport-inmemory/src/lib.rs
emit_api up_transport_inmemory test --edition=2024 "${qm_lflags[@]}" \
  --extern="up_core=${core_qm}" --extern="up_rust=${up_rust_qm}" \
  --check-cfg="cfg(docsrs,test)" --cfg=test \
  qm/crates/up-transport-inmemory/src/lib.rs
diff_default_vs_test up_transport_inmemory
