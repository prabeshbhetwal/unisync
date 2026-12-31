#!/usr/bin/env bash
set -euo pipefail

project=$1
cli=$2
shift 2
fixture_dir=$(mktemp -d "${TMPDIR:-/tmp}/unisync-ios-qa.XXXXXX")
derived_data="${UNISYNC_QA_DERIVED_DATA:-$fixture_dir/build}"
results="${UNISYNC_QA_RESULT_PATH:-$fixture_dir/ios-test-results.xcresult}"

simulator_id="${UNISYNC_QA_SIMULATOR_ID:-}"
if [[ -z "$simulator_id" ]]; then
    destinations=$(xcodebuild -project "$project" -scheme UniSync -showdestinations)
    simulator_id=$(printf '%s\n' "$destinations" | awk '
        /Incompatible destinations/ { unavailable = 1 }
        /platform:iOS Simulator, arch:arm64, id:.*OS:.*name:iPhone/ && !selected && !unavailable {
            sub(/^.*id:[[:space:]]*/, "")
            sub(/,.*/, "")
            print
            selected = 1
        }
    ')
fi
if [[ -z "$simulator_id" ]]; then
    printf 'An arm64 iPhone simulator is required.\n%s\n' "$destinations" >&2
    exit 1
fi
simulator="platform=iOS Simulator,id=$simulator_id"
simulator_name=$(xcrun simctl list devices --json | jq -er --arg id "$simulator_id" '
    first(.devices[][] | select(.udid == $id) | .name)')
simulator_was_booted=0
if xcrun simctl list devices booted --json 2>/dev/null | python3 -c '
import json
import sys

udid = sys.argv[1]
groups = json.load(sys.stdin).get("devices", {}).values()
booted = any(d.get("udid") == udid and d.get("state") == "Booted" for group in groups for d in group)
raise SystemExit(0 if booted else 1)
' "$simulator_id"; then
    simulator_was_booted=1
fi
build_log="$fixture_dir/xcodebuild-build.log"
if ! xcodebuild -project "$project" -scheme UniSync -destination "$simulator" \
    -derivedDataPath "$derived_data" -jobs 3 build-for-testing > "$build_log" 2>&1; then
    printf 'xcodebuild build-for-testing failed:\n' >&2
    tail -n 120 "$build_log" >&2
    exit 1
fi

runs=("$derived_data"/Build/Products/*.xctestrun)
if [[ "${#runs[@]}" -ne 1 || ! -f "${runs[0]}" ]]; then
    printf 'Expected one generated xctestrun in %s/Build/Products.\n' "$derived_data" >&2
    exit 1
fi
test_run="${runs[0]}"
fixture_run=
peer_test=UniSyncUITests/ClipboardAndCircleTests/testPeerFileDownloadsAndSyncCatchesUpAfterBackgrounding
has_only_filter=0
peer_selected=0
peer_skipped=0
others_selected=0
caller_iterates=0
# The caller's other xcodebuild arguments also belong to the separate peer run.
peer_arguments=()
for argument in "$@"; do
    case "$argument" in
        -only-testing:* | -skip-testing:*) ;;
        *) peer_arguments+=("$argument") ;;
    esac
    case "$argument" in
        -test-iterations) caller_iterates=1 ;;
        -only-testing:*)
            has_only_filter=1
            selector=${argument#-only-testing:}
            if [[ "$peer_test" == "$selector" || "$peer_test" == "$selector/"* ]]; then peer_selected=1; fi
            if [[ "$peer_test" != "$selector" ]]; then others_selected=1; fi ;;
        -skip-testing:*)
            selector=${argument#-skip-testing:}
            if [[ "$peer_test" == "$selector" || "$peer_test" == "$selector/"* ]]; then peer_skipped=1; fi ;;
    esac
done
if [[ "$has_only_filter" -eq 0 ]]; then others_selected=1; fi
if [[ "$has_only_filter" -eq 0 && "$peer_skipped" -eq 0 ]]; then peer_selected=1; fi
if [[ "$peer_skipped" -eq 1 ]]; then peer_selected=0; fi

peer_pid=
sender_pid=
stop_peer() {
    if [[ -n "$sender_pid" ]]; then
        kill "$sender_pid" 2>/dev/null || true
        wait "$sender_pid" 2>/dev/null || true
        sender_pid=
    fi
    if [[ -n "$peer_pid" ]]; then
        kill "$peer_pid" 2>/dev/null || true
        wait "$peer_pid" 2>/dev/null || true
        peer_pid=
    fi
    if [[ -n "$fixture_run" ]]; then rm -f "$fixture_run"; fi
    rm -f "$fixture_dir/offer.json"
}
stop_fixture() {
    stop_peer
    if [[ "$simulator_was_booted" -eq 0 && "${UNISYNC_QA_KEEP_SIMULATOR_BOOTED:-0}" != "1" ]]; then
        xcrun simctl shutdown "$simulator_id" 2>/dev/null || true
    fi
}
trap stop_fixture EXIT

# The peer answers one PIN once, so every try gets its own peer, PIN and file names.
start_peer() {
    local tag="${fixture_dir##*.}-$1"
    attempt_dir="$fixture_dir/peer-$1"
    data_dir="$attempt_dir/data"
    mkdir -p "$attempt_dir"
    file_name="UniSync-iOS-file-fixture-$tag.md"
    original="$attempt_dir/$file_name"
    printf '# UniSync simulator QA\nThe synced Markdown file must keep these exact bytes.\n' > "$original"
    background_clip="UniSyncBackground-$tag"
    background_published="$attempt_dir/background-published"
    outbound_clip="UniSyncOutbound-$tag"
    direct_name="UniSyncDirect-$tag.bin"
    direct_file="$attempt_dir/$direct_name"
    printf 'UniSync direct transfer fixture\000\377\n' > "$direct_file"

    "$cli" --data-dir "$data_dir" daemon --name "UniSync iOS Test Peer" --port 0 \
        --no-mdns --no-iroh > "$attempt_dir/daemon.log" 2>&1 &
    peer_pid=$!

    for ((attempt = 0; attempt < 30; attempt++)); do
        if "$cli" --data-dir "$data_dir" status > /dev/null 2>&1; then
            break
        fi
        sleep 1
    done
    # A first simulator boot can take several minutes.
    "$cli" --data-dir "$data_dir" pair show-pin --ttl 900 > "$fixture_dir/offer.json"

    # Keep Xcode's generated run pristine. The sibling path preserves __TESTROOT__.
    fixture_run="${test_run%/*}/.${fixture_dir##*/}.xctestrun"
    cp "$test_run" "$fixture_run"
    python3 - "$fixture_run" "$fixture_dir/offer.json" "$file_name" "$outbound_clip" \
        "$background_clip" "$background_published" "$direct_name" <<'PY'
import json
import os
import plistlib
import sys
from pathlib import Path

run_path, offer_path, file_name, outbound_clip, background_clip, background_published, direct_name = sys.argv[1:]
run = Path(run_path)
settings = plistlib.loads(run.read_bytes())
offer = json.loads(Path(offer_path).read_text())
environment = settings["UniSyncUITests"].setdefault("EnvironmentVariables", {})
environment.update(
    UNISYNC_QA_PEER_ADDR="127.0.0.1:" + offer["quic_addr"].rsplit(":", 1)[1],
    UNISYNC_QA_PEER_PIN=offer["pin6"],
    UNISYNC_QA_FILE_NAME=file_name,
    UNISYNC_QA_OUTBOUND_CLIP=outbound_clip,
    UNISYNC_QA_BACKGROUND_CLIP=background_clip,
    UNISYNC_QA_BACKGROUND_PUBLISHED=background_published,
    UNISYNC_QA_DIRECT_FILE_NAME=direct_name,
)
if os.environ.get("UNISYNC_QA_ALLOW_LAN") == "1":
    environment["UNISYNC_QA_ALLOW_LAN"] = "1"
run.write_bytes(plistlib.dumps(settings))
PY

    (
        peer_id=
        approved=0
        refused=
        # Bound by the clock, so a slow machine fails clearly instead of using up the job.
        deadline=$((SECONDS + 900))
        while ((SECONDS < deadline)); do
            if peer_id=$("$cli" --data-dir "$data_dir" status 2>/dev/null | jq -er '.connected_peers[0].device_id'); then
                "$cli" --data-dir "$data_dir" copy --file "$original"
                break
            fi
            # The peer's owner has to let the joining device in. Approve only this simulator, joining with the PIN.
            # iOS can report the simulator's full name or only "iPhone" or "iPad".
            if [[ "$approved" -eq 0 ]] &&
                request=$("$cli" --data-dir "$data_dir" pair request 2>/dev/null | jq -ce '.request | select(. != null)'); then
                if request_id=$(printf '%s' "$request" | jq -er --arg name "$simulator_name" 'select(
                    .incoming and (.approved | not) and .route == "pin" and .platform == "iOS"
                    and (.device_name == $name or .device_name == ($name | split(" ")[0]))
                ) | .request_id'); then
                    if "$cli" --data-dir "$data_dir" pair approve "$request_id" > /dev/null; then approved=1; fi
                elif [[ "$request" != "$refused" ]]; then
                    refused=$request
                    printf 'A pairing request was not approved, because it is not from %s: %s\n' "$simulator_name" \
                        "$(printf '%s' "$request" | jq -c '{device_name, platform, route, incoming, approved}')" >&2
                fi
            fi
            sleep 0.5
        done
        test -n "$peer_id" || { printf 'The iOS simulator never connected to the test peer.\n' >&2; exit 1; }

        group=$(xcrun simctl get_app_container "$simulator_id" org.unisync.ios group.org.unisync.shared)
        printf '%s\n' "$group" > "$attempt_dir/group-path"
        profile="$group/Library/Application Support/UniSync"
        # The outbound clip proves the peer received bytes from iOS. A free profile lock proves
        # the host has really stopped its engine before the peer sends the catch-up fixture.
        for ((attempt = 0; attempt < 600; attempt++)); do
            if "$cli" --data-dir "$data_dir" history --json 2>/dev/null | jq -e --arg marker "$outbound_clip" 'any(.. | strings; . == $marker)' > /dev/null; then
                break
            fi
            sleep 0.25
        done
        [[ "$attempt" -lt 600 ]] || { printf 'iOS did not replicate its outbound clipboard fixture.\n' >&2; exit 1; }
        python3 - "$profile/instance.lock" <<'PY'
import fcntl
import sys
import time

with open(sys.argv[1], 'rb') as lock:
    deadline = time.monotonic() + 35
    while time.monotonic() < deadline:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            break
        except BlockingIOError:
            time.sleep(0.1)
    else:
        raise SystemExit('iOS did not release the shared profile in the background.')
PY
        "$cli" --data-dir "$data_dir" copy "$background_clip"
        : > "$background_published"
        printf 'The peer published the catch-up clip after iOS released the profile lock.\n'

        for ((attempt = 0; attempt < 120; attempt++)); do
            if [[ -f "$profile/instance.owner" ]] && "$cli" --data-dir "$data_dir" status 2>/dev/null | jq -e --arg id "$peer_id" 'any(.connected_peers[]; .device_id == $id)' >/dev/null; then
                if "$cli" --data-dir "$data_dir" send "$peer_id" "$direct_file"; then exit 0; fi
            fi
            sleep 0.25
        done
        printf 'Could not offer a direct file after iOS resumed.\n' >&2
        exit 1
    ) &
    sender_pid=$!
}

# A test that passes only on a later try still shows a problem, so name it in the run summary.
report_retries() {
    { grep -Eo "[Tt]est [Cc]ase '[^']+' failed" "$1" || true; } | sort | uniq -c | while read -r count line; do
        name=${line#*\'}
        printf '::warning title=iOS test needed a retry::%s failed %s time(s).\n' "${name%\'*}" "$count"
    done
}

# Usage: run_tests <xctestrun> <result bundle> <xcodebuild arguments...>
run_tests() {
    local run=$1 bundle=$2 status=0 log
    log="$fixture_dir/$(basename "$bundle" .xcresult).log"
    shift 2
    xcodebuild test-without-building -xctestrun "$run" -destination "$simulator" \
        -parallel-testing-enabled NO -resultBundlePath "$bundle" "$@" > "$log" 2>&1 || status=$?
    report_retries "$log"
    if [[ "$status" -ne 0 ]]; then
        printf 'xcodebuild UI tests failed (exit %d).\n' "$status" >&2
        if [[ -d "$bundle" ]]; then
            printf '%s\n' '--- xcresulttool test summary ---' >&2
            xcrun xcresulttool get test-results summary --path "$bundle" >&2 || true
            printf '%s\n' '--- xcresulttool test failures ---' >&2
            xcrun xcresulttool get test-results tests --path "$bundle" >&2 || true
        fi
        printf '%s\n' '--- xcodebuild tail ---' >&2
        tail -n 120 "$log" >&2
    fi
    return "$status"
}

if [[ "$others_selected" -eq 1 ]]; then
    # Hosted runners are slow and shared. A failed test runs again up to twice; every assertion stays.
    if [[ "$peer_skipped" -eq 0 ]]; then set -- "$@" "-skip-testing:$peer_test"; fi
    if [[ "$caller_iterates" -eq 0 ]]; then set -- "$@" -retry-tests-on-failure -test-iterations 3; fi
    run_tests "$test_run" "$results" "$@"
fi
if [[ "$peer_selected" -eq 0 ]]; then exit 0; fi

peer_status=1
for peer_attempt in 1 2 3; do
    peer_results="$results"
    if [[ "$others_selected" -eq 1 || "$peer_attempt" -gt 1 ]]; then
        # Keep the suffix that the release workflow uploads.
        peer_results="${results%-results.xcresult}-peer-$peer_attempt-results.xcresult"
    fi
    if [[ "$peer_attempt" -gt 1 ]]; then
        stop_peer
        # The failed try may have joined the previous peer. Start the app from nothing.
        xcrun simctl bootstatus "$simulator_id" -b > /dev/null
        xcrun simctl uninstall "$simulator_id" org.unisync.ios
    fi
    start_peer "$peer_attempt"
    peer_status=0
    run_tests "$fixture_run" "$peer_results" "-only-testing:$peer_test" \
        ${peer_arguments[@]+"${peer_arguments[@]}"} || peer_status=$?
    if [[ "$peer_status" -eq 0 ]]; then break; fi
done
if [[ "$peer_status" -ne 0 ]]; then exit "$peer_status"; fi

if ! container=$(xcrun simctl get_app_container "$simulator_id" org.unisync.ios data 2>/dev/null); then
    # Xcode can shut down a simulator it booted before the test command returns.
    container=$(xcrun simctl list devices --json | python3 -c '
import json
import plistlib
import sys
from pathlib import Path

for devices in json.load(sys.stdin)["devices"].values():
    for device in devices:
        if device["udid"] != sys.argv[1]:
            continue
        applications = Path(device["dataPath"]) / "Containers/Data/Application"
        for metadata in applications.glob("*/.com.apple.mobile_container_manager.metadata.plist"):
            with metadata.open("rb") as stream:
                if plistlib.load(stream).get("MCMMetadataIdentifier") == "org.unisync.ios":
                    print(metadata.parent)
                    raise SystemExit(0)
raise SystemExit("UniSync simulator data container was not found.")
' "$simulator_id")
fi
cache="$container/Library/Caches/UniSync/clipboard-materialized"
downloaded=$(find "$cache" -type f -name "$file_name" -print -quit)
test -n "$downloaded"
cmp "$original" "$downloaded"
deadline=$((SECONDS + 900))
while kill -0 "$sender_pid" 2>/dev/null; do
    if ((SECONDS >= deadline)); then
        printf 'The peer did not finish sending within 15 minutes.\n' >&2
        exit 1
    fi
    sleep 1
done
wait "$sender_pid"
sender_pid=
printf 'The simulator downloaded the exact bytes of %s.\n' "$file_name"
group=$(cat "$attempt_dir/group-path")
received=$(find "$group/Library/Application Support/UniSync/received-files" -type f -name "$direct_name" -print -quit)
test -n "$received"
cmp "$direct_file" "$received"
printf 'The simulator received the exact bytes of %s by direct transfer.\n' "$direct_name"
