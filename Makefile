TESTDATA_REPO  := o3co/xx.hocon
TESTDATA_REF   := main
TESTDATA_DIR   := tests/testdata/hocon
EXPECTED_DIR   := tests/testdata/expected
# A fetched subdir used as the "fixtures already present" sentinel. Nothing
# under tests/testdata/{hocon,expected,format-ingestion,emitter-roundtrip,model-corpora}/ is
# committed: xx.hocon is their only source, and every fixture test enumerates
# the fetched directories (an empty or missing one fails the test).
FETCH_SENTINEL := $(TESTDATA_DIR)/concat-errors

.PHONY: testdata test

# Fetch conformance fixtures from xx.hocon. No CI cache is involved: the SHA is
# resolved once via `git ls-remote` (not the REST API, so no unauthenticated
# rate-limit), the archive is downloaded for that EXACT SHA (pin always matches
# content), and the same SHA is written to .xx-hocon-version. `set -e` makes any
# failed step abort rather than silently leaving partial/empty state. The
# early-exit skips the download only when the fetched-only sentinel is present
# AND the pin already matches the resolved SHA (local-dev convenience; in CI the
# checkout is always fresh so the sentinel is absent and the fetch always runs).
testdata:
	@set -e; \
	sha="$$(git ls-remote "https://github.com/$(TESTDATA_REPO).git" "$(TESTDATA_REF)" | head -1 | cut -f1)"; \
	if [ -z "$$sha" ]; then \
	  echo "error: could not resolve $(TESTDATA_REPO)@$(TESTDATA_REF) SHA via git ls-remote" >&2; \
	  exit 1; \
	fi; \
	if [ -f .xx-hocon-version ] && [ -d "$(EXPECTED_DIR)" ] && [ -d "$(FETCH_SENTINEL)" ] && \
	   [ -d tests/testdata/emitter-roundtrip ] && [ -d tests/testdata/format-ingestion ] && \
	   [ -d tests/testdata/model-corpora ] && \
	   [ "$$sha" = "$$(cat .xx-hocon-version)" ]; then \
	  echo "Fixtures up to date ($$sha)"; \
	  exit 0; \
	fi; \
	tmpdir="$$(mktemp -d)"; \
	trap 'rm -rf "$$tmpdir"' EXIT INT TERM; \
	curl -sfL "https://github.com/$(TESTDATA_REPO)/archive/$$sha.tar.gz" -o "$$tmpdir/archive.tar.gz"; \
	tar xzf "$$tmpdir/archive.tar.gz" -C "$$tmpdir" --strip-components=1; \
	rm -f .xx-hocon-version; \
	rm -rf "$(TESTDATA_DIR)" "$(EXPECTED_DIR)"; \
	mkdir -p "$(TESTDATA_DIR)" "$(EXPECTED_DIR)"; \
	cp -R "$$tmpdir/testdata/hocon/." "$(TESTDATA_DIR)/"; \
	cp -R "$$tmpdir/expected/hocon/." "$(EXPECTED_DIR)/"; \
	if [ -d "$$tmpdir/testdata/format-ingestion" ]; then \
	  rm -rf tests/testdata/format-ingestion; \
	  cp -R "$$tmpdir/testdata/format-ingestion" tests/testdata/format-ingestion; \
	fi; \
	if [ -d "$$tmpdir/testdata/emitter-roundtrip" ]; then \
	  rm -rf tests/testdata/emitter-roundtrip; \
	  cp -R "$$tmpdir/testdata/emitter-roundtrip" tests/testdata/emitter-roundtrip; \
	fi; \
	rm -rf tests/testdata/model-corpora; \
	cp -R "$$tmpdir/testdata/model-corpora" tests/testdata/model-corpora; \
	printf '%s\n' "$$sha" > .xx-hocon-version; \
	echo "Done. Fetched $$sha"

# `cargo test` alone leaves the adapters untested: their suites are
# `#![cfg(feature = "adapters")]`, so a featureless run compiles them to empty
# binaries that pass. --all-features is what actually exercises them.
test:
	cargo test
	cargo test --features serde
	cargo test --all-features
