# Common developer tasks. Run `make help` for the list.

.PHONY: help build build-release fmt fmt-check clippy test audit mutants check ci ci-local clean docs docs-build

# There is no release target: merging a version bump to main is the release
# (.github/workflows/release.yml tags and publishes it).

help:
	@echo "targets:"
	@echo "  build      cargo build"
	@echo "  build-release  release binary with an embedded SBOM (cargo auditable)"
	@echo "  fmt        cargo fmt"
	@echo "  fmt-check  cargo fmt --check"
	@echo "  clippy     cargo clippy (workspace, all targets + features, warnings as errors)"
	@echo "  test       cargo test (workspace, all features)"
	@echo "  audit      cargo audit (RustSec advisories; skipped if not installed or SKIP_AUDIT=1)"
	@echo "  mutants    mutation-test one file against the full suite: make mutants FILE=src/transaction/journal.rs (local only, slow)"
	@echo "  check      local gate: fmt (fix) + clippy + test + audit"
	@echo "  ci         CI gate: fmt-check + clippy + test + audit"
	@echo "  ci-local   like ci but formats in place (fmt) instead of fmt-check"
	@echo "  docs       build the docs site and serve it locally with live reload"
	@echo "  docs-build build the docs site to docs/book"
	@echo "  clean      cargo clean"

build:
	cargo build

# The same build the release workflow ships (.github/workflows/release.yml):
# `cargo auditable` embeds a dependency SBOM in the binary, so `cargo audit bin
# <path>` can scan an already-built artifact without its source or lockfile.
# Keep this in step with the workflow's build step.
build-release:
	@command -v cargo-auditable >/dev/null || { echo "error: cargo-auditable not found; install the version release.yml pins: cargo install cargo-auditable --version 0.7.8 --locked"; exit 1; }
	cargo auditable build --release --locked --bin mind

fmt:
	cargo fmt

fmt-check:
	cargo fmt --check

clippy:
	cargo clippy --workspace --all-targets --all-features -- -D warnings

test:
	cargo test --workspace --all-features

# Scan the locked dependency tree against the RustSec advisory database.
#
# Skipped with a NOTE, not failed, when cargo-audit is absent: this runs inside
# `ci`, and the CI runner images do not ship the tool. The scan itself is gated
# in CI by a dedicated `audit` job that installs it, in ci.yml for pushes and pull
# requests and in release.yml for a release. This target exists so the same scan is
# exercised LOCALLY, before a push, rather than being first seen in CI, and a
# hard failure here would break CI to re-check what CI already does.
#
# The skip means `make ci` passing does NOT imply an advisory scan ran. Install
# cargo-audit locally if you want the gate to mean that.
#
# `cargo audit` fetches the RustSec advisory database, so this is the one step
# in the gate that reaches the network, and the one whose result can change
# without the tree changing: an advisory published upstream today fails a gate
# that passed yesterday, including for a transitive dependency with no fixed
# release to move to. `make ci-local SKIP_AUDIT=1` opts out when you are offline
# or unblocking unrelated work. It is not a way to ship past an advisory: CI
# scans every push and every release and does not read this variable.
#
# `cargo audit` exits non-zero on a vulnerability but not on an informational
# advisory (`unmaintained`, `unsound`, `notice`), which matches the CI job's
# behavior: those are reported as warnings and are frequently in a transitive
# dependency with no fixed release to move to.
audit:
	@if [ -n "$(SKIP_AUDIT)" ]; then \
		echo "note: NO advisory scan ran (SKIP_AUDIT set; CI scans every push and every release)" >&2; \
		exit 0; \
	fi; \
	command -v cargo-audit >/dev/null 2>&1 \
		|| { echo "note: NO advisory scan ran (cargo-audit not installed; CI scans every push and every release). Install: cargo install cargo-audit --locked" >&2; exit 0; }; \
	cargo audit

# Mutation testing (cargo-mutants): rewrites one expression at a time in FILE and
# reruns the whole suite; a mutant no test fails on is an assertion gap. Local
# only and slow (tens of minutes per file), so it is not part of `ci`.
# Install: cargo install cargo-mutants --locked
#
#   make mutants FILE=src/transaction/journal.rs
#   make mutants FILE=src/git/exec.rs MUTANTS_JOBS=4
#   make mutants FILE=src/transaction/journal.rs MUTANTS_ARGS=--iterate   # rerun only past misses
#
# Results: $(MUTANTS_DIR)/out/mutants.out/{missed,caught,timeout,unviable}.txt.
#
# The scratch copies and output live under MUTANTS_DIR, outside the repo:
# cargo-mutants copies the tree, so a scratch dir inside it recurses, and /tmp is
# often a small tmpfs. TMPDIR and HOME are siblings under MUTANTS_DIR because some
# tests expect paths under $HOME printed as `~`, which breaks when the sandbox
# temp dir sits under $HOME. cargo and rustup keep their real homes.
MUTANTS_DIR ?= $(abspath $(CURDIR)/../.mind-mutants)
MUTANTS_JOBS ?= 2
MUTANTS_TIMEOUT ?= 300
mutants:
	@test -n "$(FILE)" || { echo "error: set FILE, e.g. make mutants FILE=src/transaction/journal.rs"; exit 1; }
	@command -v cargo-mutants >/dev/null || { echo "error: cargo-mutants not found; install with 'cargo install cargo-mutants --locked'"; exit 1; }
	mkdir -p "$(MUTANTS_DIR)/tmp" "$(MUTANTS_DIR)/home"
	env HOME="$(MUTANTS_DIR)/home" TMPDIR="$(MUTANTS_DIR)/tmp" \
		CARGO_HOME="$(or $(CARGO_HOME),$(HOME)/.cargo)" RUSTUP_HOME="$(or $(RUSTUP_HOME),$(HOME)/.rustup)" \
		cargo mutants -f "$(FILE)" -j $(MUTANTS_JOBS) --timeout $(MUTANTS_TIMEOUT) \
		-o "$(MUTANTS_DIR)/out" $(MUTANTS_ARGS)

# Local developer gate: format in place, then lint, test, and scan advisories.
check: fmt clippy test audit

# CI gate: the same lints and tests, but verify formatting (fail if unformatted)
# rather than rewriting files. CI runs this; see .github/workflows/ci.yml.
ci: fmt-check clippy test audit

# Local pre-commit gate: identical to `ci` but formats in place (cargo fmt)
# instead of just checking, so a single command both fixes formatting and runs
# the full lint + test gate. Same set as `check`.
ci-local: fmt clippy test audit

# Serve the mdBook docs (docs/) locally with live reload, opening a browser.
# Same tool the Pages workflow uses; install with `cargo install mdbook` (or grab
# a prebuilt binary from the mdBook releases).
docs:
	@command -v mdbook >/dev/null || { echo "error: mdbook not found; install with 'cargo install mdbook'"; exit 1; }
	mdbook serve docs --open

# Build the static site to docs/book (what CI deploys to Pages).
docs-build:
	@command -v mdbook >/dev/null || { echo "error: mdbook not found; install with 'cargo install mdbook'"; exit 1; }
	mdbook build docs

clean:
	cargo clean
