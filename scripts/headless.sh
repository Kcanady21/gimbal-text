#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# headless.sh COMMAND [ARGS...]
#
# Run COMMAND with a private display, so the UI tests' windows never open on
# the desktop or take its keyboard focus. Kyle asked for this on 2026-12-02:
# every test window pulled his focus while he worked.
#
# The display is, in order:
#   1. a private headless Mango: ~/mango/build-local/mango, the local build
#      that honours MANGO_NO_SESSION, so its exit can't end the desktop
#      session. Override the binary with GIMBAL_TEXT_TEST_MANGO. Never
#      /usr/bin/mango;
#   2. a private gtk4-broadwayd on 127.0.0.1, if that Mango isn't there;
#   3. the desktop itself, with a warning, if neither is available, or
#      always with GIMBAL_TEXT_TEST_DISPLAY=session.
#
# Whatever it starts, it stops on exit, by PID.
set -euo pipefail

mode="${GIMBAL_TEXT_TEST_DISPLAY:-auto}"
if [[ $# -eq 0 ]]; then
    echo "usage: headless.sh COMMAND [ARGS...]" >&2
    exit 2
fi
if [[ $mode == session ]]; then
    exec "$@"
fi

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "${script_dir}/.." && pwd)"
runtime="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
scratch="$(mktemp -d /tmp/gimbal-text-display-XXXXXX)"
server_pid=""
kind=""
socket=""

cleanup() {
    if [[ -n $server_pid ]] && kill -0 "$server_pid" 2>/dev/null; then
        if [[ $kind == mango ]] && command -v mmsg >/dev/null; then
            MANGO_INSTANCE_SIGNATURE="${runtime}/mango-${server_pid}.sock" \
                WAYLAND_DISPLAY="$socket" timeout 3 mmsg dispatch quit >/dev/null 2>&1 || true
            for _ in 1 2 3 4 5 6 7 8 9 10; do
                kill -0 "$server_pid" 2>/dev/null || break
                sleep 0.2
            done
        fi
        if kill -0 "$server_pid" 2>/dev/null; then
            kill -TERM "$server_pid" 2>/dev/null || true
        fi
        wait "$server_pid" 2>/dev/null || true
    fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT

# The Wayland socket a process listens on, from `ss`. Read the whole list and
# pick the first match, so `ss` never dies of SIGPIPE under pipefail.
wayland_socket_of() {
    local listing
    listing="$(ss -xlp 2>/dev/null || true)"
    awk -v owner="pid=$1," 'index($0, owner) && $5 ~ /\/wayland-[0-9]+$/ && found == "" {found = $5} END {print found}' <<<"$listing"
}

start_mango() {
    local mango="${GIMBAL_TEXT_TEST_MANGO:-$HOME/mango/build-local/mango}"
    [[ -x $mango ]] || return 1
    [[ "$(readlink -f -- "$mango")" != "/usr/bin/mango" ]] || return 1
    # Gimbal OS's Mango config (the test fixture) without its autostart line.
    grep -vE '^[[:space:]]*(exec|exec_once|exec-once)=' \
        "${repo_root}/crates/gt-core/tests/fixtures/mango/config.conf" >"${scratch}/mango.conf"
    env -u WAYLAND_DISPLAY -u DISPLAY -u MANGO_INSTANCE_SIGNATURE \
        WLR_BACKENDS=headless MANGO_NO_SESSION=1 \
        "$mango" -c "${scratch}/mango.conf" >"${scratch}/mango.log" 2>&1 </dev/null &
    server_pid=$!
    kind=mango
    for _ in $(seq 1 50); do
        kill -0 "$server_pid" 2>/dev/null || return 1
        socket="$(wayland_socket_of "$server_pid")"
        [[ -n $socket && -S $socket ]] && return 0
        sleep 0.1
    done
    return 1
}

start_broadway() {
    command -v gtk4-broadwayd >/dev/null || return 1
    local display
    for display in $(seq 40 60); do
        [[ -e "${runtime}/broadway${display}.socket" ]] && continue
        gtk4-broadwayd --address 127.0.0.1 --port $((9000 + display)) ":${display}" \
            >"${scratch}/broadway.log" 2>&1 </dev/null &
        server_pid=$!
        kind=broadway
        for _ in $(seq 1 30); do
            kill -0 "$server_pid" 2>/dev/null || break
            if [[ -e "${runtime}/broadway${display}.socket" ]]; then
                socket=":${display}"
                return 0
            fi
            sleep 0.1
        done
        server_pid=""
    done
    return 1
}

if start_mango; then
    echo "headless.sh: private headless Mango (pid ${server_pid}, ${socket})" >&2
    status=0
    env -u DISPLAY -u MANGO_INSTANCE_SIGNATURE WAYLAND_DISPLAY="$socket" GDK_BACKEND=wayland \
        "$@" || status=$?
    exit "$status"
fi
if [[ $kind == mango ]]; then
    cleanup
    trap cleanup EXIT
    server_pid=""
    kind=""
    scratch="$(mktemp -d /tmp/gimbal-text-display-XXXXXX)"
fi
if start_broadway; then
    echo "headless.sh: private Broadway (pid ${server_pid}, ${socket})" >&2
    status=0
    env -u WAYLAND_DISPLAY -u DISPLAY -u MANGO_INSTANCE_SIGNATURE \
        GDK_BACKEND=broadway BROADWAY_DISPLAY="$socket" "$@" || status=$?
    exit "$status"
fi
echo "headless.sh: no private display (no ~/mango/build-local/mango or gtk4-broadwayd);" \
    "test windows will open on the desktop" >&2
status=0
"$@" || status=$?
exit "$status"
