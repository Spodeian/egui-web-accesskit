# This repo's checks. Sourced by tools/local-ci.sh, which explains `step`, `fresh`, `slow`,
# `skip`, `gap` and `missing`. GitHub Actions repeats them on `main` (.github/workflows).

# Firefox, WebKit and the post-deploy smoke test are left to GitHub Actions.
step "fmt" bash -c "cargo fmt --check && cd examples/demo && cargo fmt --check"
step "tests" run_tests
step "doc tests" cargo test --doc
step "clippy" cargo clippy --all-targets -- -D warnings
step "clippy wasm32" cargo clippy --target wasm32-unknown-unknown -- -D warnings
slow step "docs" bash -c "cargo doc --no-deps && cargo doc --no-deps --target wasm32-unknown-unknown"
step "demo build" bash -c "cd examples/demo && cargo build"
if [ -n "${CHROMEDRIVER:-}" ]; then
  slow step "wasm browser tests" env CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
    WASM_BINDGEN_TEST_TIMEOUT=60 cargo test --target wasm32-unknown-unknown
else
  slow gap "wasm browser tests" "set CHROMEDRIVER to match your Chrome"
fi
fresh "licences and advisories" cargo deny --all-features check licenses advisories
if command -v cargo-semver-checks >/dev/null; then
  # The target folder is outside the checkout because the deep paths in it pass Windows' 260
  # characters in a worktree; sharing it also keeps the build of main between worktrees.
  slow fresh "semver" env CARGO_TARGET_DIR="$HOME/.cache/local-ci/semver" cargo semver-checks check-release --baseline-rev origin/main
else
  slow missing "semver" cargo-semver-checks
fi
if command -v trunk >/dev/null && command -v wasm-opt >/dev/null && command -v npx >/dev/null; then
  slow step "e2e" bash -c 'MSYS_NO_PATHCONV=1 examples/demo/build-dist.sh / && cd e2e && npm ci && npm run format:check -- --end-of-line auto && npx playwright install chrome && npm test'
else
  slow missing "e2e" "trunk wasm-opt npx"
fi
