# Mirrors the jobs of .github/workflows/ci.yml. Sourced by tools/local-ci.sh, which provides
# `step`, `skip` and `missing` (see there).
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 RUSTC_WRAPPER=""

# Firefox, WebKit and the post-deploy smoke test are left to GitHub Actions.
step "fmt" bash -c "cargo fmt --check && cd examples/demo && cargo fmt --check"
step "tests" cargo test
step "clippy" cargo clippy --all-targets -- -D warnings
step "clippy wasm32" cargo clippy --target wasm32-unknown-unknown -- -D warnings
step "docs" bash -c "cargo doc --no-deps && cargo doc --no-deps --target wasm32-unknown-unknown"
step "demo build" bash -c "cd examples/demo && cargo build"
if [ -n "${CHROMEDRIVER:-}" ]; then
  step "wasm browser tests" env CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
    WASM_BINDGEN_TEST_TIMEOUT=60 cargo test --target wasm32-unknown-unknown
else
  skip "wasm browser tests" "set CHROMEDRIVER to match your Chrome"
fi
step "licences and advisories" cargo deny --all-features check licenses advisories
if command -v cargo-semver-checks >/dev/null; then
  step "semver" cargo semver-checks check-release --baseline-rev origin/main
else
  missing "semver" cargo-semver-checks
fi
if command -v trunk >/dev/null && command -v wasm-opt >/dev/null && command -v npx >/dev/null; then
  step "e2e" bash -c 'MSYS_NO_PATHCONV=1 examples/demo/build-dist.sh / && cd e2e && npm ci && npm run format:check -- --end-of-line auto && npx playwright install chrome && npm test'
else
  missing "e2e" "trunk wasm-opt npx"
fi
