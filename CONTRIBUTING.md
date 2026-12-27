# Contributing to UniSync

Thank you for helping. This guide covers how to build and test UniSync and how
changes reach `main`. The full agent and maintainer rules are in
[AGENTS.md](AGENTS.md).

## Workflow

1. Never push directly to `main`. Work on a branch named `feat/<topic>`,
   `fix/<topic>` or `chore/<topic>`, ideally in its own git worktree:

   ```bash
   git fetch origin
   git worktree add ../unisync-<topic> -b fix/<topic> origin/main
   ```

2. Open a pull request into `main`. The pull request template lists the checks.
3. The **CI passed** check (workflow `ci.yml`) must pass and the branch must
   merge cleanly with `main` before merging.

## Build and test

These are the same commands the CI workflow (`.github/workflows/ci.yml`) runs.
Run the ones that match the area you changed before you open a pull request.

### Rust (workspace)

```bash
cargo clippy --locked --workspace --exclude unisync-desktop --all-targets -- -D warnings
cargo test --locked --workspace --exclude unisync-desktop
cargo clippy --locked -p unisync-desktop --all-targets -- -D warnings
cargo test --locked -p unisync-desktop
```

The Rust toolchain version is pinned in CI (`RUST_TOOLCHAIN` in the workflow
files). Install the same version with `rustup toolchain install <version>`.

### Desktop app (Tauri 2 + React)

```bash
cd apps/desktop
bun install --frozen-lockfile
bun run build
bun test
```

### Web Companion and Cloudflare relay Worker

```bash
cd apps/web
bun install --frozen-lockfile
bunx tsc --noEmit
bun test
bun run build

cd ../..
bun test crates/unisync-relay/cloudflare/worker.test.ts
```

### Browser extension

```bash
node --test apps/extension/tests/*.test.mjs
```

### Android

```bash
node apps/android/tools/static-audit.mjs
cd apps/android
bash gradlew --no-daemon testDebugUnitTest
```

Building the Android native library needs `cargo-ndk`, the NDK and the SDK
components listed under [Prerequisites](README.md#prerequisites). The
`android-ndk` CI job runs this build when `apps/android` or `crates/unisync-ffi`
changes.

### iOS

The iOS typecheck runs on macOS in the `ios-typecheck` CI job. See
[apps/ios/README.md](apps/ios/README.md) for the Xcode build and the simulator
test script.

## Tests that are ignored by default

Some tests need a special environment, so they run only when asked. CI runs them
in the `rust-linux` job.

| Test | What it needs |
| --- | --- |
| `nearby_pairing_end_to_end_denial_and_approval_into_three_node_circle` | A LAN that allows IPv4 multicast discovery |
| `replication_native_mailbox_survives_relay_and_client_restarts` | `UNISYNC_RELAY_TEST_BIN` set to a built `unisync-relay` binary |
| `matching_clear_releases_only_our_window_and_allows_reacquisition` | A disposable X11 display (`xvfb-run`) |
| `linux_native` tests | X11 (`xvfb-run`) and a headless Sway compositor for Wayland |

## Releases

Releases are made from version tags only (`vMAJOR.MINOR.PATCH`) on a commit
already on `main`. The release workflow (`.github/workflows/release.yml`) first
checks that the tag matches every version file and that the commit is on `main`
(`.github/scripts/verify-release-version.sh`). It needs a matching
`CHANGELOG.md` entry. Signing secrets are available only to that workflow's
`release` environment. Contributors do not create tags.

## Security

Please report security problems privately, not in a public issue or pull
request. Use GitHub's private vulnerability reporting for this repository if the
maintainers have enabled it. Describe the behaviour and its impact; do not post
exploit steps publicly.

## Licence

By contributing, you agree that your contribution is licensed under
GPL-3.0-or-later, the licence of this project. Third-party components are listed
in [NOTICE](NOTICE).
