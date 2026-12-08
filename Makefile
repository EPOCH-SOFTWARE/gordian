# The interface to the project. `make help` lists targets.
SHELL := /bin/bash
BENCH := cargo run --release --quiet --example bench --
DATA  := bench-data
APP   := target.noindex/release/bundle/macos/Gordian JSON Viewer.app
INSTALLED := /Applications/Gordian JSON Viewer.app
LSREGISTER := /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

.PHONY: help install dev dev-browser test lint app install-app release-mac bench-data bench compare clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-13s %s\n", $$1, $$2}'

install: ## Install JavaScript dependencies
	pnpm install

dev: ## Run the app with hot reload
	pnpm tauri dev

dev-browser: ## Run with the dev HTTP bridge; then open http://localhost:1420
	pnpm tauri dev --features devbridge

test: ## Engine tests, UI unit tests, type checks
	cargo test -p gordian-core
	pnpm test
	pnpm check

lint: ## Formatting, clippy (warnings are errors), svelte-check
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --features gordian/devbridge -- -D warnings
	pnpm check

app: ## Build "Gordian JSON Viewer.app"
	pnpm tauri build --bundles app

install-app: app ## Build and install into /Applications (enables Finder's Open With)
	rm -rf "$(INSTALLED)"
	cp -R "$(APP)" /Applications/
	$(LSREGISTER) -f "$(INSTALLED)"

# Signed and notarized macOS release. The identity and profile come from the
# maintainer's own Keychain and are passed in, so no personal details live in
# the repository. See "Releasing" in the README.
release-mac: ## Signed + notarized DMG: make release-mac SIGN_ID="Developer ID Application: …" NOTARY_PROFILE=…
	@test -n "$(SIGN_ID)" || { echo "Set SIGN_ID to your 'Developer ID Application: …' identity (security find-identity -v -p codesigning)"; exit 1; }
	@test -n "$(NOTARY_PROFILE)" || { echo "Set NOTARY_PROFILE to a profile saved with: xcrun notarytool store-credentials"; exit 1; }
	APPLE_SIGNING_IDENTITY="$(SIGN_ID)" pnpm tauri build --bundles app,dmg
	xcrun notarytool submit target.noindex/release/bundle/dmg/*.dmg --keychain-profile "$(NOTARY_PROFILE)" --wait
	xcrun stapler staple target.noindex/release/bundle/dmg/*.dmg
	spctl --assess --type open --context context:primary-signature -v target.noindex/release/bundle/dmg/*.dmg

bench-data: ## Generate 500 MB benchmark files
	mkdir -p $(DATA)
	$(BENCH) gen records 500 $(DATA)/records.json
	$(BENCH) gen geo 500 $(DATA)/geo.json
	$(BENCH) gen ndjson 500 $(DATA)/logs.ndjson
	$(BENCH) pretty $(DATA)/records.json $(DATA)/records-pretty.json

bench: ## Engine vs. serde_json DOM on the benchmark files
	@for f in records.json records-pretty.json geo.json logs.ndjson; do echo "== $$f"; $(BENCH) gordian $(DATA)/$$f; done
	@for f in records.json geo.json logs.ndjson; do echo "== $$f"; $(BENCH) serde $(DATA)/$$f; done

compare: app ## Gordian vs. Dadroit JSON Viewer on the benchmark files
	@for f in records.json logs.ndjson geo.json; do \
	  echo "== $$f"; \
	  python3 -I scripts/compare_apps.py "Dadroit JSON Viewer" DadroitViewer "$(CURDIR)/$(DATA)/$$f"; \
	  python3 -I scripts/compare_apps.py "$(CURDIR)/$(APP)" gordian "$(CURDIR)/$(DATA)/$$f"; \
	done

clean: ## Remove build output (keeps benchmark data)
	cargo clean
	rm -rf dist node_modules/.vite
