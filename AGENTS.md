# UniSync Agent & Contributor Workflow

All changes to UniSync — features, bug fixes, refactors, docs, and release bumps — must follow this mandatory isolated worktree and Pull Request workflow.

## Mandatory Git & PR Rules

1. **Never commit or push directly to `main`.**
   - Treat `main` as protected and always releasable.
   - All work must land on `main` through a reviewed Pull Request.

2. **Always work in an isolated git worktree on a descriptive branch.**
   - Create a dedicated worktree branched from the latest `origin/main` before making edits.
   - Use clear branch prefixes:
     - `feat/<short-topic>` for new features
     - `fix/<short-topic>` for bug fixes
     - `chore/<short-topic>` for maintenance, tooling, docs, or version bumps
   - Example:
     ```bash
     git fetch origin
     git worktree add ../unisync-<topic> -b feat/<short-topic> origin/main
     ```

3. **Run verification checks before pushing.**
   - Run the relevant workspace build and test checks and ensure they pass cleanly (with zero compiler warnings where applicable):
     ```bash
     cargo check --workspace
     cargo test --workspace --exclude unisync-desktop
     cd apps/desktop && bun run build
     ```
   - When touching Android (`apps/android`) or FFI (`crates/unisync-ffi`), also verify the Android/NDK build as applicable.

4. **Push the branch, open a Pull Request into `main`, and verify before merging.**
   - Push the branch to `origin` and open a Pull Request targeting `main`.
   - Confirm:
     - Zero merge conflicts with `main` (rebase or merge `origin/main` if needed).
     - All required GitHub Actions CI checks pass.
   - Merge the PR cleanly into `main` **before** building, tagging (`vX.Y.Z`), or shipping a new release version.

## Release Versioning Checklist

When bumping the UniSync version across the monorepo, keep all manifests aligned in a dedicated worktree PR:

- `Cargo.toml` (`[workspace.package] version`) — workspace crates inherit via `version.workspace = true`
- `apps/desktop/package.json` (`version`)
- `apps/desktop/src-tauri/tauri.conf.json` (`version`)
- `apps/android/app/build.gradle.kts` (`versionCode` incremented, `versionName` updated)
- `apps/extension/manifest.json` (`version`)
- `Cargo.lock` (refreshed via `cargo check --workspace`)
