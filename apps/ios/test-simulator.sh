#!/usr/bin/env bash
set -euo pipefail

project=$1
cli=$2
fixture_dir=$(mktemp -d "${TMPDIR:-/tmp}/unisync-ios-qa.XXXXXX")
data_dir="$fixture_dir/peer"
derived_data="$fixture_dir/build"
results="${UNISYNC_QA_RESULT_PATH:-$fixture_dir/ios-test-results.xcresult}"
file_name="UniSync-iOS-file-fixture-${fixture_dir##*.}.md"
original="$fixture_dir/$file_name"
printf '# UniSync simulator QA\nThe synced Markdown file must keep these exact bytes.\n' > "$original"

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
    -derivedDataPath "$derived_data" build-for-testing > "$build_log" 2>&1; then
    printf 'xcodebuild build-for-testing failed:\n' >&2
    tail -n 120 "$build_log" >&2
    exit 1
fi

"$cli" --data-dir "$data_dir" daemon --name "UniSync iOS Test Peer" --port 0 \
    --no-mdns --no-iroh > "$fixture_dir/daemon.log" 2>&1 &
peer_pid=$!
sender_pid=
stop_fixture() {
    if [[ -n "$sender_pid" ]]; then
        kill "$sender_pid" 2>/dev/null || true
    fi
    if [[ -n "$peer_pid" ]]; then
        kill "$peer_pid" 2>/dev/null || true
    fi
    if [[ -n "$simulator_id" ]]; then
        # Never leave a test UniSync app running in the simulator foreground after QA completes.
        xcrun simctl terminate "$simulator_id" org.unisync.ios 2>/dev/null || true
        if [[ "$simulator_was_booted" -eq 0 && "${UNISYNC_QA_KEEP_SIMULATOR_BOOTED:-0}" != "1" ]]; then
            xcrun simctl shutdown "$simulator_id" 2>/dev/null || true
        fi
    fi
}
trap stop_fixture EXIT

for ((attempt = 0; attempt < 30; attempt++)); do
    if "$cli" --data-dir "$data_dir" status > /dev/null 2>&1; then
        break
    fi
    sleep 1
done
# A first simulator boot and the other UI tests can take several minutes.
"$cli" --data-dir "$data_dir" pair show-pin --ttl 900 > "$fixture_dir/offer.json"

runs=("$derived_data"/Build/Products/*.xctestrun)
test "${#runs[@]}" -eq 1
test_run="${runs[0]}"
python3 - "$test_run" "$fixture_dir/offer.json" "$file_name" <<'PY'
import json
import os
import plistlib
import sys
from pathlib import Path

run_path, offer_path, file_name = sys.argv[1:]
run = Path(run_path)
settings = plistlib.loads(run.read_bytes())
offer = json.loads(Path(offer_path).read_text())
environment = settings["UniSyncUITests"].setdefault("EnvironmentVariables", {})
environment.update(
    UNISYNC_QA_PEER_ADDR="127.0.0.1:" + offer["quic_addr"].rsplit(":", 1)[1],
    UNISYNC_QA_PEER_PIN=offer["pin6"],
    UNISYNC_QA_FILE_NAME=file_name,
)
if os.environ.get("UNISYNC_QA_ALLOW_LAN") == "1":
    environment["UNISYNC_QA_ALLOW_LAN"] = "1"
run.write_bytes(plistlib.dumps(settings))
PY

(
    for ((attempt = 0; attempt < 450; attempt++)); do
        if "$cli" --data-dir "$data_dir" status 2>/dev/null | jq -e '.connected_peers | length > 0' > /dev/null; then
            "$cli" --data-dir "$data_dir" copy --file "$original"
            exit 0
        fi
        sleep 2
    done
    printf 'The iOS simulator never connected to the test peer.\n' >&2
    exit 1
) &
sender_pid=$!

test_log="$fixture_dir/xcodebuild-test.log"
set +e
xcodebuild test-without-building -xctestrun "$test_run" -destination "$simulator" \
    -parallel-testing-enabled NO -resultBundlePath "$results" > "$test_log" 2>&1
test_status=$?
set -e
if [[ "$test_status" -ne 0 ]]; then
    printf 'xcodebuild UI tests failed (exit %d).\n' "$test_status" >&2
    if [[ -d "$results" ]]; then
        printf '%s\n' '--- xcresulttool test summary ---' >&2
        xcrun xcresulttool get test-results summary --path "$results" >&2 || true
        printf '%s\n' '--- xcresulttool test failures ---' >&2
        xcrun xcresulttool get test-results tests --path "$results" >&2 || true
    fi
    printf '%s\n' '--- xcodebuild tail ---' >&2
    tail -n 120 "$test_log" >&2
    exit "$test_status"
fi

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
wait "$sender_pid"
sender_pid=
printf 'The simulator downloaded the exact bytes of %s.\n' "$file_name"
