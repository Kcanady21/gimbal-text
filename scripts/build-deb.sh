#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the system-wide gimbal-text .deb from an existing release build.
# It never runs cargo. The helper is installed where gt-core's default
# SAVE_ROOT_PATH points, and the policy names the same path.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
repo_root="$(cd -- "$script_dir/.." && pwd -P)"
app=io.github.kcanady21.GimbalText
helper_path=/usr/libexec/gimbal-text-save-root

deb_error() {
    echo "build-deb.sh: error: $*" >&2
    exit 1
}

deb_usage() {
    cat <<'EOF'
Usage: build-deb.sh <version>

Build dist/gimbal-text_<version>_amd64.deb and its optional
dist/gimbal-text-dbgsym_<version>_amd64.deb from target/release. This script
never runs cargo; run `cargo build --workspace --release` first. It reads the
workspace repository for Homepage, DEBFULLNAME/DEBEMAIL (falling back to git
config) for Maintainer, and SOURCE_DATE_EPOCH (falling back to the release
commit's date) for reproducible timestamps.
EOF
}

workspace_version() {
    sed -n '/^\[workspace\.package\]/,/^\[/s/^version[[:space:]]*=[[:space:]]*"\(.*\)"[[:space:]]*$/\1/p' \
        "$repo_root/Cargo.toml" | head -n 1
}

workspace_repository() {
    sed -n '/^\[workspace\.package\]/,/^\[/s/^repository[[:space:]]*=[[:space:]]*"\(.*\)"[[:space:]]*$/\1/p' \
        "$repo_root/Cargo.toml" | head -n 1
}

sed_replacement() {
    local value="$1"
    value="${value//\\/\\\\}"
    value="${value//&/\\&}"
    value="${value//|/\\|}"
    printf '%s' "$value"
}

deb_maintainer() {
    local name email
    name="${DEBFULLNAME:-$(git -C "$repo_root" config user.name 2>/dev/null || true)}"
    email="${DEBEMAIL:-$(git -C "$repo_root" config user.email 2>/dev/null || true)}"
    if [[ -z "$name" || -z "$email" ]]; then
        deb_error "Maintainer is empty; set DEBFULLNAME and DEBEMAIL (or git config user.name and user.email)"
    fi
    case "$name$email" in
        *$'\n'*|*$'\r'*) deb_error "Maintainer name or email contains a newline" ;;
    esac
    printf '%s <%s>\n' "$name" "$email"
}

deb_source_date_epoch() {
    local epoch="${SOURCE_DATE_EPOCH:-}"
    if [[ -z "$epoch" ]]; then
        epoch="$(git -C "$repo_root" log -1 --format=%ct 2>/dev/null || true)"
        [[ -n "$epoch" ]] \
            || deb_error "SOURCE_DATE_EPOCH is unset and no release commit date is available"
    fi
    [[ "$epoch" =~ ^[0-9]+$ ]] || deb_error "SOURCE_DATE_EPOCH must be seconds since the epoch"
    printf '%s\n' "$epoch"
}

# Build one .deb and print its path on stdout. Everything else goes to stderr.
deb_build() {
    local version="$1"
    (
        set -euo pipefail
        umask 022

        [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+~][A-Za-z0-9.+~:-]+)?$ ]] \
            || deb_error "version must look like 0.1.0 (got: $version)"

        for tool in dpkg-deb dpkg-shlibdeps dpkg-gencontrol gzip strip objcopy readelf; do
            command -v "$tool" >/dev/null 2>&1 || deb_error "$tool is not installed"
        done
        for binary in gimbal-text gimbal-text-save-root; do
            [[ -x "$repo_root/target/release/$binary" ]] \
                || deb_error "target/release/$binary is missing; run 'cargo build --workspace --release' first (this script never runs cargo)"
        done
        for file in \
            "packaging/debian/control" \
            "packaging/debian/changelog" \
            "packaging/debian/copyright" \
            "packaging/$app.desktop" \
            "packaging/icons/$app-symbolic.svg" \
            "packaging/$app.policy"; do
            [[ -f "$repo_root/$file" ]] || deb_error "$file is missing"
        done

        local homepage maintainer epoch
        homepage="$(workspace_repository)"
        [[ -n "$homepage" ]] || deb_error "could not read the workspace repository from Cargo.toml"
        maintainer="$(deb_maintainer)"
        epoch="$(deb_source_date_epoch)"
        export SOURCE_DATE_EPOCH="$epoch"

        local stage pkg meta
        stage="$(mktemp -d "${TMPDIR:-/tmp}/gimbal-text-deb.XXXXXX")"
        trap 'rm -rf -- "$stage"' EXIT
        pkg="$stage/pkg"
        meta="$stage/meta"
        mkdir -p \
            "$pkg/usr/bin" \
            "$pkg/usr/libexec" \
            "$pkg/usr/share/applications" \
            "$pkg/usr/share/icons/hicolor/scalable/apps" \
            "$pkg/usr/share/polkit-1/actions" \
            "$pkg/usr/share/doc/gimbal-text" \
            "$pkg/DEBIAN" \
            "$meta/debian" \
            "$stage/debug"

        install -m 0755 "$repo_root/target/release/gimbal-text" "$pkg/usr/bin/gimbal-text"
        install -m 0755 "$repo_root/target/release/gimbal-text-save-root" \
            "$pkg$helper_path"

        # Keep the file/line tables in a separate debug package. The installed
        # binaries carry a build ID and a debuglink; Debian's dbgsym layout
        # finds the symbols through the build ID.
        for binary in gimbal-text gimbal-text-save-root; do
            local installed
            if [[ "$binary" == gimbal-text ]]; then
                installed="$pkg/usr/bin/$binary"
            else
                installed="$pkg$helper_path"
            fi
            objcopy --only-keep-debug "$installed" "$stage/debug/$binary.debug"
            strip --strip-unneeded "$installed"
            objcopy --add-gnu-debuglink="$stage/debug/$binary.debug" "$installed"
        done

        install -m 0644 "$repo_root/packaging/$app.desktop" \
            "$pkg/usr/share/applications/$app.desktop"
        install -m 0644 "$repo_root/packaging/icons/$app-symbolic.svg" \
            "$pkg/usr/share/icons/hicolor/scalable/apps/$app-symbolic.svg"
        install -m 0644 "$repo_root/packaging/$app.policy" \
            "$pkg/usr/share/polkit-1/actions/$app.policy"
        install -m 0644 "$repo_root/packaging/debian/copyright" \
            "$pkg/usr/share/doc/gimbal-text/copyright"

        local date changelog
        date="$(LC_ALL=C date -u -d "@$epoch" '+%a, %d %b %Y %H:%M:%S +0000')"
        changelog="$stage/changelog.Debian"
        sed \
            -e '/^#/d' \
            -e "s|@VERSION@|$(sed_replacement "$version")|g" \
            -e "s|@DATE@|$(sed_replacement "$date")|g" \
            -e "s|@MAINTAINER@|$(sed_replacement "$maintainer")|g" \
            "$repo_root/packaging/debian/changelog" >"$changelog"
        gzip -9n -c "$changelog" >"$pkg/usr/share/doc/gimbal-text/changelog.Debian.gz"
        chmod 0644 "$pkg/usr/share/doc/gimbal-text/changelog.Debian.gz"

        local control
        control="$meta/debian/control"
        sed \
            -e '/^#/d' \
            -e "s|@MAINTAINER@|$(sed_replacement "$maintainer")|g" \
            -e "s|@HOMEPAGE@|$(sed_replacement "$homepage")|g" \
            "$repo_root/packaging/debian/control" >"$control"
        cp -- "$changelog" "$meta/debian/changelog"
        : >"$meta/debian/substvars"
        (cd -- "$meta" && dpkg-shlibdeps \
            -T"$meta/debian/substvars" \
            -e"$pkg/usr/bin/gimbal-text" \
            -e"$pkg$helper_path" >&2)
        (cd -- "$meta" && dpkg-gencontrol \
            -c"$control" \
            -P"$pkg" \
            -v"$version" \
            -T"$meta/debian/substvars" \
            -O"$pkg/DEBIAN/control" >&2)

        # Fixed timestamps and sorted tar entries make the same inputs produce
        # the same bytes. dpkg-deb also uses SOURCE_DATE_EPOCH for its ar header.
        find "$pkg" -exec touch -h -d "@$epoch" -- {} +

        local deb="$repo_root/dist/gimbal-text_${version}_amd64.deb"
        mkdir -p "$repo_root/dist"
        rm -f -- "$deb"
        dpkg-deb --root-owner-group --threads-max=1 --build "$pkg" "$deb" >&2

        # The optional dbgsym package: Debian's /usr/lib/debug/.build-id
        # layout, keyed by the build ID gdb and apport already know.
        local dbgstage="$stage/dbgsym"
        mkdir -p "$dbgstage/usr/lib/debug/.build-id" "$dbgstage/DEBIAN"
        for binary in gimbal-text gimbal-text-save-root; do
            local installed build_id debug_file
            if [[ "$binary" == gimbal-text ]]; then
                installed="$pkg/usr/bin/$binary"
            else
                installed="$pkg$helper_path"
            fi
            build_id="$(readelf -n "$installed" \
                | sed -n 's/.*Build ID: //p' | head -n 1)"
            [[ -n "$build_id" ]] \
                || deb_error "$binary has no build ID for the dbgsym package"
            debug_file="$dbgstage/usr/lib/debug/.build-id/${build_id:0:2}/${build_id:2}.debug"
            mkdir -p "$(dirname -- "$debug_file")"
            install -m 0644 "$stage/debug/$binary.debug" "$debug_file"
        done
        local installed_size
        installed_size="$(du -sk "$dbgstage" | cut -f1)"
        cat >"$dbgstage/DEBIAN/control" <<EOF
Package: gimbal-text-dbgsym
Version: $version
Architecture: amd64
Maintainer: $maintainer
Installed-Size: $installed_size
Depends: gimbal-text (= $version)
Section: debug
Priority: optional
Auto-Built-Package: debug-symbols
Description: debug symbols for gimbal-text
 Debug symbols for Gimbal Text. Install this package to let gdb and apport
 show function names and line numbers in crash reports.
EOF
        find "$dbgstage" -exec touch -h -d "@$epoch" -- {} +
        local dbgsym="$repo_root/dist/gimbal-text-dbgsym_${version}_amd64.deb"
        rm -f -- "$dbgsym"
        dpkg-deb --root-owner-group --threads-max=1 --build "$dbgstage" "$dbgsym" >&2
        printf '%s\n' "$deb"
    )
}

# The dbgsym path for a version; `deb_build` writes it next to the main deb.
deb_dbgsym_path() {
    printf '%s\n' "$repo_root/dist/gimbal-text-dbgsym_${1}_amd64.deb"
}

deb_main() {
    if (( $# != 1 )); then
        deb_usage >&2
        exit 2
    fi
    case "$1" in
        -h|--help)
            deb_usage
            exit 0
            ;;
    esac
    deb_build "$1"
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    deb_main "$@"
fi
