## Summary

<!-- What changes, and why. Describe the corrected behaviour, not an attack or exploit path. -->

## Linear

<!-- Issue id, for example PRO-163. -->

## Verification

- [ ] `cargo clippy --locked --workspace --exclude unisync-desktop --all-targets -- -D warnings`
- [ ] `cargo test --locked --workspace --exclude unisync-desktop`
- [ ] `cd apps/desktop && bun run build`
- [ ] Android or FFI touched: NDK build checked (`ci.yml` job `android-ndk`)
- [ ] `CI passed` check is green and the branch has no merge conflicts with `main`

## Notes for reviewers

<!-- User-visible changes, migrations, or anything that needs a real device. -->
