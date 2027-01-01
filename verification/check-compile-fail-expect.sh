#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Verify unnumbered `compile_fail` doctests via stock `cargo --message-format=json` + `rustc --error-format=json` + `jq`.
set -euo pipefail

repo="${1:-.}"
cargo_bin="${2:-cargo}"
rustc_bin="${3:-rustc}"
tmp_dir="$(mktemp -d)"
trap 'rm -rf -- "$tmp_dir"' EXIT

"$cargo_bin" build --locked --offline --lib -p up-rust --manifest-path "$repo/qm/Cargo.toml" --message-format=json >"$tmp_dir/build_qm.json"
"$cargo_bin" build --locked --offline --lib -p up-binding-core --manifest-path "$repo/safety-bindings/Cargo.toml" --message-format=json >"$tmp_dir/build_sb.json"
rlib="$(jq -r 'select(.reason=="compiler-artifact" and .target.name=="up_rust") | .filenames[] | select(endswith(".rlib"))' "$tmp_dir/build_qm.json" | tail -n1)"
sb_rlib="$(jq -r 'select(.reason=="compiler-artifact" and .target.name=="up_binding_core") | .filenames[] | select(endswith(".rlib"))' "$tmp_dir/build_sb.json" | tail -n1)"
core_rlib="$(jq -r 'select(.reason=="compiler-artifact" and .target.name=="up_core") | .filenames[] | select(endswith(".rlib"))' "$tmp_dir/build_sb.json" | tail -n1)"
[[ -n "$rlib" && -f "$rlib" && -n "$sb_rlib" && -f "$sb_rlib" && -n "$core_rlib" && -f "$core_rlib" ]] || { printf 'missing .rlib from cargo json\n' >&2 && exit 2; }
mapfile -t dep_flags < <(jq -r 'select(.reason=="compiler-artifact") | .filenames[] | select(endswith(".rlib") or endswith(".so"))' "$tmp_dir/build_qm.json" "$tmp_dir/build_sb.json" | xargs -r -n1 dirname | sort -u | awk '{print "-L"; print "dependency=" $0}')

# Match the complete source of each unannotated transport example. Any change
# requires an explicit expectation, just like a new unnumbered example.
transport_expectation() {
  local file=${1%:*} source
  [[ "$2" != - && "$file" == "$repo"/qm/crates/up-rust/src/transport/* ]] || return 1
  source=$(<"$2")
  case "${file#"$repo"/qm/crates/up-rust/src/transport/}:$source" in
    'classic.rs:let fake = up_rust::ListenerId(42);')
      code='E0603'
      expect=$'tuple struct constructor `ListenerId` is private'
      ;;
    'error.rs:fn discard(rope: up_rust::OwnedPayload) -> Result<Vec<u8>, up_rust::UStatus> {
    Ok(rope.try_into_bytes()?) // recover the retained owner explicitly
}')
      code='E0277'
      expect=$'`?` couldn\'t convert the error to `up_rust::UStatus`'
      ;;
    'error.rs:let _=up_rust::CommitError { status: up_rust::UStatus::ok(), exposure:up_rust::Exposure::NotExposed };')
      code='E0451'
      expect=$'fields `status` and `exposure` of struct `CommitError` are private'
      ;;
    'owned.rs:struct Rebindable;
impl AsRef<[u8]> for Rebindable { fn as_ref(&self) -> &[u8] { b"x" } }
let _ = up_rust::ByteChunk::from_owner(Rebindable);')
      code='E0277'
      expect=$'the trait bound `ByteChunk: From<Rebindable>` is not satisfied'
      ;;
    'spi.rs:let _=up_rust::transport::spi::CounterU64::metric(0).issue_nonzero();')
      code='E0599'
      expect=$'no method named `issue_nonzero` found for struct `CounterU64<Metric>` in the current scope'
      ;;
    'spi.rs:up_rust::transport::spi::CounterU64::new(1).saturating_add(1);')
      code='E0599'
      expect=$'no method named `saturating_add` found for struct `CounterU64` in the current scope'
      ;;
    'spi/listener.rs:fn duplicate(g:up_rust::ListenerGuard){let _=g.clone();}')
      code='E0599'
      expect=$'no method named `clone` found for struct `ListenerGuard` in the current scope'
      ;;
    'zero_copy.rs:fn escape<'\''a>(loan: &'\''a up_rust::ReadLoan<'\''a>) -> Option<&'\''a [u8]> {
    loan.with_payload(|payload| payload).ok().flatten() // error: borrowed data escapes
}')
      code=''
      expect=$'lifetime may not live long enough'
      ;;
    *) return 1 ;;
  esac
  [[ -z "${seen_expectations[$expect]+present}" ]] || return 1
  seen_expectations["$expect"]=1
  if [[ "$source" != "fn "* ]]; then
    printf 'fn main() {\n%s\n}\n' "$source" >"$2"
  fi
}

declare -A seen_expectations=()
bare=0 checked=0 file_idx=0
find "$repo" -type d \( -name target -o -name .git -o -name proofs \) -prune -o \
  -type f -name '*.rs' -print0 | sort -z >"$tmp_dir/sources"
while IFS= read -r -d '' file; do
  file_idx=$((file_idx + 1))
  awk -v f="$file" -v out="$tmp_dir" -v fi="$file_idx" '
    {
      line = $0
      if (!block && sub(/^[[:space:]]*\/\*[*!] ?/, "", line)) block = 1
      if (block) {
        if (sub(/\*\/.*/, "", line)) block = 0
        sub(/^[[:space:]]*\* ?/, "", line)
      } else if (!sub(/^[[:space:]]*\/\/[\/!] ?/, "", line) &&
                 line !~ /#!?[[:space:]]*\[[[:space:]]*doc[[:space:]]*=/) next
      info = line
      while (sub(/^[[:space:]]*(>|([-+*]|[0-9]+[.)])[[:space:]]+)/, "", info)) {}
      sub(/^[[:space:]]*/, "", info)
    }
    !in_cf {
      if (!match(info, /^(```+|~~~+)/) ||
          substr(info, RLENGTH + 1) !~ /(^|[,[:space:]])compile_fail([,[:space:]]|$)/) {
        if (match(info, /(```+|~~~+)[^"`]*compile_fail([^[:alnum:]_]|$)/)) {
          tags = substr(info, RSTART)
          sub(/[\\"].*/, "", tags)
          if (tags !~ /E[0-9][0-9][0-9][0-9]/) printf "BARE\t%s:%d\t-\t-\n", f, NR
        }
        next
      }
      fence = substr(info, 1, RLENGTH)
      info = substr(info, RLENGTH + 1)
      if (info ~ /(^|[,[:space:]])E[0-9][0-9][0-9][0-9]([,[:space:]]|$)/) next
      in_cf = 1
      exp_s = ""
      body = ""
      start = NR
      next
    }
    info ~ ("^" fence "+[[:space:]]*$") {
      fn = sprintf("%s/case_%d_%d.rs", out, fi, ++n)
      printf "%s", body > fn
      close(fn)
      if (exp_s == "") { printf "BARE\t%s:%d\t-\t%s\n", f, start, fn }
      else { printf "CHECK\t%s:%d\t%s\t%s\n", f, start, exp_s, fn }
      in_cf = 0
      next
    }
    {
      sub(/^([[:space:]]*> ?)+/, "", line)
      if (sub(/^\/\/[[:space:]]*compile_fail_expect:[[:space:]]*/, "", line)) {
        exp_s = line
      } else {
        sub(/^# /, "", line)
        body = body line "\n"
      }
    }
    END {
      if (in_cf) {
        printf "FAIL_UNCLOSED_COMPILE_FAIL %s:%d\n", f, start > "/dev/stderr"
        exit 1
      }
    }
  ' "$file"
done <"$tmp_dir/sources" >"$tmp_dir/cases.tsv"

while IFS=$'\t' read -r kind loc expect snippet; do
  code=""
  if [[ "$kind" == BARE ]] && ! transport_expectation "$loc" "$snippet"; then
    printf 'FAIL_BARE_COMPILE_FAIL %s\n' "$loc" >&2
    bare=$((bare + 1))
    continue
  fi
  out_json="$tmp_dir/diag.json"
  ctype="lib"
  out_art="$tmp_dir/out.rlib"
  if grep -q 'fn main(' "$snippet"; then
    ctype="bin"
    out_art="$tmp_dir/out.bin"
  fi
  edition=2021
  if [[ "$loc" == "$repo"/qm/* ]]; then
    edition=2024
  fi
  if "$rustc_bin" --edition "$edition" --crate-type "$ctype" --error-format=json \
    "${dep_flags[@]}" --extern "up_rust=$rlib" --extern "up_binding_core=$sb_rlib" --extern "up_core=$core_rlib" \
    "$snippet" -o "$out_art" 2>"$out_json"; then
    printf 'FAIL_UNEXPECTED_PASS %s\n' "$loc" >&2
    exit 1
  fi
  bad_codes="$(jq -r 'select(.level=="error") | .code.code // empty' "$out_json" | grep -E '^(E0412|E0425|E0432|E0433|E0463)$' || true)"
  if [[ -n "$bad_codes" ]]; then
    printf 'FAIL_FALSE_GREEN_NAME_RESOLUTION %s codes=%s\n' "$loc" "$bad_codes" >&2
    exit 1
  fi
  if [[ "$kind" == BARE ]]; then
    if ! jq -se --arg exp "$expect" --arg code "$code" '
      any(.[]; .level == "error" and (.code.code // "") == $code and .message == $exp)
    ' "$out_json" >/dev/null; then
      printf 'FAIL_EXPECT_MISMATCH %s code=%s expect=%s\n' "$loc" "$code" "$expect" >&2
      exit 1
    fi
  elif ! jq -se --arg exp "$expect" 'any(.[]; .level == "error" and (((.message // "") + " " + ((.children // []) | map(.message // "") | join(" "))) | contains($exp)))' "$out_json" >/dev/null; then
    printf 'FAIL_EXPECT_MISMATCH %s expect=%s\n' "$loc" "$expect" >&2
    exit 1
  fi
  printf 'PASS_COMPILE_FAIL_ORACLE %s expect="%s"\n' "$loc" "$expect"
  if [[ "$kind" == BARE ]]; then
    checked=$((checked + 1))
  fi
done <"$tmp_dir/cases.tsv"

if ((bare != 0 || checked != 8)); then
  printf 'SUMMARY_FAIL bare=%d checked=%d\n' "$bare" "$checked" >&2
  exit 1
fi
printf 'COMPILE_FAIL_ORACLE_PASS bare=%d checked=%d\n' "$bare" "$checked"
