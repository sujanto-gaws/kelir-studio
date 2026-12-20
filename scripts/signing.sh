#!/usr/bin/env bash
# KARF R-32 against the `minisign` tool itself, both ways:
#
#   1. what `kelir package --sign` signs, `minisign -V` verifies, with a key
#      that has a password and one that has none;
#   2. what `minisign -S` signs prehashed, `kelir verify --key` verifies; and
#      a legacy signature (PMS 1.1.0 §2.1), one of another version or one of
#      another checksum, it refuses.
#
# The keys are made here by `minisign -G` and deleted with the work folder.
# It needs minisign, git, jq, unzip, python3 and cargo.
set -euo pipefail
cd "$(dirname "$0")/.."

command -v minisign >/dev/null || { echo "minisign is not installed" >&2; exit 1; }
cargo build -q --locked -p kelir-cli
kelir="$PWD/target/debug/kelir"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() { echo "FAILED: $*" >&2; exit 1; }

# Runs a command whose exit code must be $1; its output is in $out.
expect() {
  local want=$1 code=0; shift
  out=$("$@" 2>&1) || code=$?
  [ "$code" -eq "$want" ] || fail "exit $code, expected $want, from: $*"$'\n'"$out"
}

cp -R testdata/apps/procurement "$work/app"
git -C "$work/app" init -q -b main
git -C "$work/app" add -A
git -C "$work/app" -c user.name=signing -c user.email=signing@example.com commit -qm one
cd "$work"

minisign -G -W -p plain.pub -s plain.key >/dev/null
password="a password made for this run $RANDOM"
printf '%s\n%s\n' "$password" "$password" | minisign -G -p locked.pub -s locked.key >/dev/null 2>&1
minisign -G -W -p other.pub -s other.key >/dev/null

# The manifest's checksum and signature, as the files minisign reads.
unpack() {
  rm -rf "$2"; mkdir "$2"
  unzip -q "$1" -d "$2/files"
  jq -rj .checksum "$2/files/plugin.json" > "$2/checksum"
  jq -r '.signature // empty' "$2/files/plugin.json" | base64 -d > "$2/checksum.minisig"
}

echo "=== kelir signs, minisign verifies"
for key in plain locked; do
  KELIR_SIGNING_PASSWORD=$password expect 0 "$kelir" --root app package --out "by-$key" --sign "$key.key"
  echo "$out"
  package=$(echo "by-$key"/*.kelir)
  unpack "$package" "x-$key"
  expect 0 minisign -V -p "$key.pub" -m "x-$key/checksum" -x "x-$key/checksum.minisig"
  echo "$out"
  grep -qx 'Trusted comment: pluginId=procurement version=1.0.0' <<<"$out" \
    || fail "the trusted comment is not the plugin and version"
  expect 1 minisign -V -p other.pub -m "x-$key/checksum" -x "x-$key/checksum.minisig"
  expect 0 "$kelir" verify "$package" --key "$key.pub"
done
grep -q '^untrusted comment: ' x-plain/checksum.minisig || fail "the stored signature is not a whole signature file"

KELIR_SIGNING_PASSWORD=wrong expect 2 "$kelir" --root app package --out refused --sign locked.key
grep -q 'KS-PKG-615' <<<"$out" || fail "a wrong password: $out"
expect 1 env -u KELIR_SIGNING_PASSWORD "$kelir" --root app --no-input package --out refused --sign locked.key
grep -q 'KS-USAGE-007' <<<"$out" || fail "no password and nobody to ask: $out"
[ ! -e refused ] || fail "a package was written without its signature"
for said in by-*/ x-*/checksum x-*/files; do
  ! grep -rqF "$password" "$said" || fail "the password is in $said"
done
echo "a wrong password and a missing one are refused, and nothing is written"

echo; echo "=== minisign signs, kelir verifies"
expect 0 "$kelir" --root app package --out unsigned
unpack unsigned/*.kelir u
# The package again, with `signature` set to the base64 of the file minisign wrote.
with_signature() {
  python3 -I - "$1" "$2" "$3" <<'PY'
import base64, json, sys, zipfile
source, signature, target = sys.argv[1:]
with zipfile.ZipFile(source) as z:
    files = {name: z.read(name) for name in z.namelist()}
manifest = json.loads(files["plugin.json"])
manifest["signature"] = base64.b64encode(open(signature, "rb").read()).decode()
files["plugin.json"] = json.dumps(manifest).encode()
with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as z:
    for name in sorted(files):
        z.writestr(name, files[name])
PY
}
comment="pluginId=procurement version=1.0.0"
minisign -S -s plain.key -m u/checksum -t "$comment" -x prehashed.minisig >/dev/null
minisign -S -l -s plain.key -m u/checksum -t "$comment" -x legacy.minisig >/dev/null
with_signature unsigned/*.kelir prehashed.minisig prehashed.kelir
expect 0 "$kelir" verify prehashed.kelir --key plain.pub
echo "prehashed: $(head -n 1 <<<"$out")"
grep -q 'signed by key ' <<<"$out" || fail "prehashed: $out"
expect 2 "$kelir" verify prehashed.kelir --key other.pub
grep -q 'KS-PKG-612' <<<"$out" || fail "prehashed, another key: $out"

# PMS 1.1.0 §2.1: a legacy signature is refused, though minisign takes it.
with_signature unsigned/*.kelir legacy.minisig legacy.kelir
expect 0 minisign -V -p plain.pub -m u/checksum -x legacy.minisig
expect 2 "$kelir" verify legacy.kelir --key plain.pub
grep -q 'KS-PKG-611' <<<"$out" || fail "a legacy signature: $out"
grep -q 'legacy' <<<"$out" || fail "a legacy signature is not told as one: $out"
echo "legacy: refused, as PMS rules"

minisign -S -s plain.key -m u/checksum -t "pluginId=procurement version=1.0.1" -x version.minisig >/dev/null
with_signature unsigned/*.kelir version.minisig version.kelir
expect 2 "$kelir" verify version.kelir --key plain.pub
grep -q 'KS-PKG-614' <<<"$out" || fail "a signature of another version: $out"

printf 'sha256:%064d' 0 > another
minisign -S -s plain.key -m another -t "$comment" -x another.minisig >/dev/null
with_signature unsigned/*.kelir another.minisig another.kelir
expect 2 "$kelir" verify another.kelir --key plain.pub
grep -q 'KS-PKG-613' <<<"$out" || fail "a signature of another checksum: $out"
echo "a signature of another version, or of another checksum, is refused"

echo; echo "signing: passed against $(minisign -v)"
