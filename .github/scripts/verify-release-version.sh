#!/usr/bin/env bash
# Checks that a release tag matches every version field the release ships,
# that the tagged commit is on main, and that the mobile build numbers went up
# compared with the previous release tag.
#
# Usage: verify-release-version.sh vMAJOR.MINOR.PATCH
# Environment: MAIN_REF (default origin/main) names the branch the tag must be on.
set -euo pipefail

tag="${1:?usage: verify-release-version.sh vMAJOR.MINOR.PATCH}"
if [[ ! "$tag" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
  echo "::error::Tag '$tag' must look like vMAJOR.MINOR.PATCH" >&2
  exit 1
fi
version="${BASH_REMATCH[1]}"
main_ref="${MAIN_REF:-origin/main}"
failures=0

fail() {
  echo "::error::$*" >&2
  failures=$((failures + 1))
}

# check LABEL FILE ACTUAL: compares one version field with the tag's version.
check() {
  if [ "$3" = "$version" ]; then
    echo "ok   $1 = $3"
  else
    fail "$1 has version '$3' but tag $tag expects $version"
  fi
}

# First top-level "version": "..." in a JSON file (no jq needed locally).
json_version() {
  awk -F'"' '/^  "version"[[:space:]]*:/ { print $4; exit }' "$1"
}

# First `version = "..."` inside a TOML table, e.g. workspace.package or package.
toml_version() {
  awk -v want="$2" '
    /^\[/ { section = $0; gsub(/[][ ]/, "", section); next }
    section == want && /^version[[:space:]]*=/ { match($0, /"[^"]*"/); print substr($0, RSTART + 1, RLENGTH - 2); exit }
  ' "$1"
}

check "Cargo.toml [workspace.package]" Cargo.toml "$(toml_version Cargo.toml workspace.package)"
check "apps/desktop/src-tauri/Cargo.toml" apps/desktop/src-tauri/Cargo.toml "$(toml_version apps/desktop/src-tauri/Cargo.toml package)"
check "apps/desktop/package.json" apps/desktop/package.json "$(json_version apps/desktop/package.json)"
check "apps/desktop/src-tauri/tauri.conf.json" apps/desktop/src-tauri/tauri.conf.json "$(json_version apps/desktop/src-tauri/tauri.conf.json)"
check "apps/web/package.json" apps/web/package.json "$(json_version apps/web/package.json)"
check "apps/extension/manifest.json" apps/extension/manifest.json "$(json_version apps/extension/manifest.json)"
check "apps/android/app/build.gradle.kts versionName" apps/android/app/build.gradle.kts \
  "$(awk -F'"' '/versionName = /{print $2; exit}' apps/android/app/build.gradle.kts)"

# Every unisync-* package in Cargo.lock must carry the release version.
lock_mismatch=$(awk -F'"' -v want="$version" '
  /^name = /    { name = $2 }
  /^version = / { if (name ~ /^unisync-/) { count++; if ($2 != want) print name " " $2 } }
  END { if (count == 0) print "no unisync packages found" }
' Cargo.lock)
if [ -n "$lock_mismatch" ]; then
  fail "Cargo.lock has unisync packages that do not match $version: $lock_mismatch"
else
  echo "ok   Cargo.lock unisync-* packages = $version"
fi

# Every MARKETING_VERSION in the Xcode project (app and share extension) must match.
ios_marketing=$(grep -o 'MARKETING_VERSION = [^;]*;' apps/ios/UniSync.xcodeproj/project.pbxproj | sed 's/MARKETING_VERSION = //; s/;//' | sort -u)
if [ "$ios_marketing" = "$version" ]; then
  echo "ok   iOS MARKETING_VERSION = $version"
else
  fail "iOS MARKETING_VERSION values are '$(echo $ios_marketing)' but tag $tag expects $version"
fi

if ! grep -q "^## \[$version\]" CHANGELOG.md; then
  fail "CHANGELOG.md has no entry for $version"
else
  echo "ok   CHANGELOG.md has an entry for $version"
fi

# The tagged commit must be reachable from the main branch.
if git rev-parse --verify --quiet "$main_ref" >/dev/null; then
  if git merge-base --is-ancestor HEAD "$main_ref"; then
    echo "ok   HEAD is on $main_ref"
  else
    fail "Tag $tag points at a commit that is not on $main_ref"
  fi
else
  fail "Cannot find $main_ref; fetch the main branch before running this check"
fi

# Effective iOS build number per shipping target ("bundle-id number" lines) read from
# a project.pbxproj on stdin. A target without its own CURRENT_PROJECT_VERSION
# inherits the project-level value.
ios_build_numbers() {
  awk '
    /isa = XCBuildConfiguration;/ { inblock = 1; bid = ""; ver = ""; next }
    inblock && /^[[:space:]]*PRODUCT_BUNDLE_IDENTIFIER = / { bid = $3; sub(/;$/, "", bid) }
    inblock && /^[[:space:]]*CURRENT_PROJECT_VERSION = / { ver = $3; sub(/;$/, "", ver) }
    inblock && /^[[:space:]][[:space:]]};/ {
      inblock = 0
      if (bid == "") { if (ver != "") project = ver }
      else if (ver != "") { target[bid] = ver }
      else if (!(bid in target)) { target[bid] = "" }
    }
    END { for (b in target) { v = target[b]; if (v == "") v = project; print b, v } }
  '
}

# The previous release is the highest stable vX.Y.Z tag on this commit's history
# that is strictly lower than this version. Pre-release tags and the tag itself do not count.
previous=$(
  git tag --merged HEAD --list 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | grep -vxF "$tag" |
  while read -r candidate; do
    older=$(printf '%s\n%s\n' "${candidate#v}" "$version" | sort -V | head -n 1)
    if [ "$older" = "${candidate#v}" ] && [ "${candidate#v}" != "$version" ]; then
      echo "$candidate"
    fi
  done | sort -V | tail -n 1
) || true

# Build numbers must increase over that previous release, when one exists.
if [ -z "$previous" ]; then
  echo "note no earlier stable release tag; build number increase not checked"
else
  current_code=$(awk -F' = ' '/versionCode = /{print $2; exit}' apps/android/app/build.gradle.kts)
  previous_code=$(git show "$previous:apps/android/app/build.gradle.kts" | awk -F' = ' '/versionCode = /{print $2; exit}')
  if [ -n "$previous_code" ] && [ "$current_code" -le "$previous_code" ]; then
    fail "Android versionCode $current_code must be greater than $previous_code from $previous"
  else
    echo "ok   Android versionCode $current_code (previous $previous_code)"
  fi

  current_ios=$(ios_build_numbers < apps/ios/UniSync.xcodeproj/project.pbxproj)
  previous_ios=$(git show "$previous:apps/ios/UniSync.xcodeproj/project.pbxproj" 2>/dev/null | ios_build_numbers || true)
  for bundle in org.unisync.ios org.unisync.ios.share; do
    current_build=$(printf '%s\n' "$current_ios" | awk -v b="$bundle" '$1 == b { print $2 }')
    previous_build=$(printf '%s\n' "$previous_ios" | awk -v b="$bundle" '$1 == b { print $2 }')
    if [ -z "$current_build" ]; then
      fail "iOS target $bundle has no CURRENT_PROJECT_VERSION"
    elif [ -n "$previous_build" ] && [ "$current_build" -le "$previous_build" ]; then
      fail "iOS $bundle CURRENT_PROJECT_VERSION $current_build must be greater than $previous_build from $previous"
    else
      echo "ok   iOS $bundle CURRENT_PROJECT_VERSION $current_build (previous ${previous_build:-none})"
    fi
  done
fi

if [ "$failures" -gt 0 ]; then
  echo "::error::$failures release check(s) failed for $tag" >&2
  exit 1
fi
echo "All release checks passed for $tag"
