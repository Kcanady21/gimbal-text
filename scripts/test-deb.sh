#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Test scripts/build-deb.sh without installing the package. It needs a
# release build and never uses sudo. Everything happens inside a /tmp
# scratch folder.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
repo_root="$(cd -- "$script_dir/.." && pwd -P)"
# shellcheck source=scripts/build-deb.sh
source "$script_dir/build-deb.sh"

for binary in gimbal-text gimbal-text-save-root; do
    if [[ ! -x "$repo_root/target/release/$binary" ]]; then
        echo "test-deb.sh: target/release/$binary is missing; run 'cargo build --workspace --release' first" >&2
        exit 1
    fi
done

scratch="$(mktemp -d /tmp/gimbal-text-deb-test.XXXXXX)"
cleanup() {
    rm -rf -- "$scratch"
}
trap cleanup EXIT

fail() {
    echo "test-deb.sh: FAIL: $*" >&2
    exit 1
}

export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(date -u -d '2026-11-30 00:00:00 UTC' +%s)}"
export DEBFULLNAME="${DEBFULLNAME:-Gimbal Text Test}"
export DEBEMAIL="${DEBEMAIL:-gimbal-text-test@example.invalid}"

version="$(workspace_version)"
[[ -n "$version" ]] || fail "could not read the workspace version"
homepage="$(workspace_repository)"
[[ -n "$homepage" ]] || fail "could not read the workspace repository"

echo "==> building the $version .deb"
deb="$(deb_build "$version")"
[[ -f "$deb" ]] || fail "build-deb.sh did not produce $deb"
dbgsym="$(deb_dbgsym_path "$version")"
[[ -f "$dbgsym" ]] || fail "build-deb.sh did not produce $dbgsym"
cp -- "$deb" "$scratch/first.deb"
cp -- "$dbgsym" "$scratch/first-dbgsym.deb"

echo "==> checking the control fields"
field() {
    dpkg-deb --field "$deb" "$1"
}
[[ "$(field Package)" == "gimbal-text" ]] || fail "Package is wrong"
[[ "$(field Version)" == "$version" ]] || fail "Version is wrong"
[[ "$(field Architecture)" == "amd64" ]] || fail "Architecture is wrong"
[[ "$(field Section)" == "editors" ]] || fail "Section is wrong"
[[ "$(field Priority)" == "optional" ]] || fail "Priority is wrong"
[[ "$(field Maintainer)" == "$DEBFULLNAME <$DEBEMAIL>" ]] || fail "Maintainer is wrong"
[[ "$(field Homepage)" == "$homepage" ]] || fail "Homepage is wrong"
[[ -n "$(field Description)" ]] || fail "Description is empty"
[[ "$(field Installed-Size)" =~ ^[0-9]+$ ]] || fail "Installed-Size is not a number"
depends="$(field Depends)"
[[ -n "$depends" ]] || fail "Depends is empty"
grep -q 'libgtksourceview-5-0' <<<"$depends" || fail "Depends does not name libgtksourceview-5-0"
grep -q 'libspelling-1-2' <<<"$depends" || fail "Depends does not name libspelling-1-2"
grep -q 'libadwaita-1-0' <<<"$depends" || fail "Depends does not name libadwaita-1-0"
grep -q 'pkexec' <<<"$depends" || fail "Depends does not name pkexec"

echo "==> checking the exact contents and modes"
expected="$scratch/expected"
actual="$scratch/actual"
cat >"$expected" <<'EOF'
drwxr-xr-x root/root ./
drwxr-xr-x root/root ./usr/
drwxr-xr-x root/root ./usr/bin/
-rwxr-xr-x root/root ./usr/bin/gimbal-text
drwxr-xr-x root/root ./usr/libexec/
-rwxr-xr-x root/root ./usr/libexec/gimbal-text-save-root
drwxr-xr-x root/root ./usr/share/
drwxr-xr-x root/root ./usr/share/applications/
-rw-r--r-- root/root ./usr/share/applications/io.github.kcanady21.GimbalText.desktop
drwxr-xr-x root/root ./usr/share/doc/
drwxr-xr-x root/root ./usr/share/doc/gimbal-text/
-rw-r--r-- root/root ./usr/share/doc/gimbal-text/changelog.Debian.gz
-rw-r--r-- root/root ./usr/share/doc/gimbal-text/copyright
drwxr-xr-x root/root ./usr/share/icons/
drwxr-xr-x root/root ./usr/share/icons/hicolor/
drwxr-xr-x root/root ./usr/share/icons/hicolor/scalable/
drwxr-xr-x root/root ./usr/share/icons/hicolor/scalable/apps/
-rw-r--r-- root/root ./usr/share/icons/hicolor/scalable/apps/io.github.kcanady21.GimbalText-symbolic.svg
drwxr-xr-x root/root ./usr/share/polkit-1/
drwxr-xr-x root/root ./usr/share/polkit-1/actions/
-rw-r--r-- root/root ./usr/share/polkit-1/actions/io.github.kcanady21.GimbalText.policy
EOF
dpkg-deb --contents "$deb" | awk '{print $1, $2, $NF}' | sort >"$actual"
sort -o "$expected" "$expected"
diff -u "$expected" "$actual" || fail "the package contents, modes or owners differ"
grep -q './DEBIAN' <<<"$actual" && fail "the package contains DEBIAN metadata"

echo "==> checking the control area has no maintainer scripts"
ctrl="$(dpkg-deb --ctrl-tarfile "$deb" | tar -tf - | sort)"
[[ "$ctrl" == $'./\n./control' ]] || fail "unexpected control files: $ctrl"

echo "==> checking the helper path and policy"
mkdir -p "$scratch/extract" "$scratch/debug"
dpkg-deb --extract "$deb" "$scratch/extract"
policy="$scratch/extract/usr/share/polkit-1/actions/io.github.kcanady21.GimbalText.policy"
[[ -f "$policy" ]] || fail "the .deb does not contain the policy"
grep -q 'org.freedesktop.policykit.exec.path">/usr/libexec/gimbal-text-save-root<' "$policy" \
    || fail "the policy does not bind /usr/libexec/gimbal-text-save-root"
grep -q '<allow_active>auth_admin</allow_active>' "$policy" \
    || fail "the policy does not ask for auth_admin every time"

echo "==> checking the desktop entry"
desktop="$scratch/extract/usr/share/applications/io.github.kcanady21.GimbalText.desktop"
[[ -f "$desktop" ]] || fail "the .deb does not contain the desktop entry"
grep -qxF 'Exec=gimbal-text %U' "$desktop" || fail "the desktop Exec is wrong"
grep -qxF 'Icon=io.github.kcanady21.GimbalText-symbolic' "$desktop" \
    || fail "the desktop Icon is wrong"
for type in text/plain text/markdown text/x-nix; do
    grep -q "$type;" "$desktop" || fail "the desktop MimeType list lacks $type"
done

echo "==> checking the debuglink, build ID and dbgsym package"
dpkg-deb --extract "$dbgsym" "$scratch/debug"
for binary in gimbal-text gimbal-text-save-root; do
    if [[ "$binary" == "gimbal-text" ]]; then
        installed="$scratch/extract/usr/bin/$binary"
    else
        installed="$scratch/extract/usr/libexec/$binary"
    fi
    readelf -S "$installed" | grep -q '\.gnu_debuglink' \
        || fail "$binary has no .gnu_debuglink"
    readelf -p .gnu_debuglink "$installed" | grep -q "$binary.debug" \
        || fail "$binary's debuglink does not name $binary.debug"
    if readelf -S "$installed" | grep -q '\.debug_info'; then
        fail "$binary still carries .debug_info"
    fi
    build_id="$(readelf -n "$installed" | sed -n 's/.*Build ID: //p' | head -n 1)"
    [[ -n "$build_id" ]] || fail "$binary has no build ID"
    debug_file="$scratch/debug/usr/lib/debug/.build-id/${build_id:0:2}/${build_id:2}.debug"
    [[ -f "$debug_file" ]] \
        || fail "the dbgsym package has no $binary symbols for build ID $build_id"
done
# The stripped helper still runs. No arguments is a usage error (exit 2).
helper="$scratch/extract/usr/libexec/gimbal-text-save-root"
helper_status=0
"$helper" >/dev/null 2>&1 || helper_status=$?
[[ "$helper_status" -eq 2 ]] || fail "the stripped helper does not run (status $helper_status)"

[[ "$(dpkg-deb --field "$dbgsym" Package)" == "gimbal-text-dbgsym" ]] \
    || fail "the dbgsym package name is wrong"
[[ "$(dpkg-deb --field "$dbgsym" Version)" == "$version" ]] \
    || fail "the dbgsym version is wrong"
[[ "$(dpkg-deb --field "$dbgsym" Depends)" == "gimbal-text (= $version)" ]] \
    || fail "the dbgsym Depends is wrong"

echo "==> checking copyright and changelog"
changelog="$(dpkg-deb --fsys-tarfile "$deb" | tar -xOf - ./usr/share/doc/gimbal-text/changelog.Debian.gz | gzip -dc)"
grep -q "^gimbal-text ($version) stable; urgency=medium$" <<<"$changelog" \
    || fail "changelog.Debian does not start with the release"
copyright="$(dpkg-deb --fsys-tarfile "$deb" | tar -xOf - ./usr/share/doc/gimbal-text/copyright)"
grep -q '^Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/$' <<<"$copyright" \
    || fail "copyright is not DEP-5"
grep -q '^License: GPL-3.0-or-later$' <<<"$copyright" \
    || fail "copyright does not cover Gimbal's license"
grep -q '^ gtk4 0.11.5 - MIT$' <<<"$copyright" \
    || fail "copyright does not list the bundled crates"

echo "==> checking reproducibility"
deb_again="$(deb_build "$version")"
dbgsym_again="$(deb_dbgsym_path "$version")"
cmp -s "$scratch/first.deb" "$deb_again" || fail "two builds of $version differ"
cmp -s "$scratch/first-dbgsym.deb" "$dbgsym_again" \
    || fail "two dbgsym builds of $version differ"
first_sum="$(sha256sum "$scratch/first.deb" | awk '{print $1}')"
echo "    two builds are byte-identical: $first_sum"

echo "PASS: .deb contents, policy, helper, desktop entry and dbgsym all check out"
