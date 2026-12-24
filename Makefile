CARGO := mise x -- cargo

# Tools that are downloaded have a fixed version and SHA-256 (scripts/fetch-tool.sh
# checks it).
XWIN_VERSION := 0.23.1
XWIN_SHA256 := c492c6dfb7e5ac0eee586b796e0fc950ba13077e7f0bbb046f445d71790d5360
DENY_VERSION := 0.22.3
DENY_SHA256 := f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c

.PHONY: help build release app run smoke bigfile clean check-windows check-macos windows run-windows setup-windows \
	setup-deny check-deps check-crates allow-crates licenses check-licenses

help: ## List the targets
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  make %-14s %s\n", $$1, $$2}'

build: ## Debug build
	$(CARGO) build

release: ## Release build
	$(CARGO) build --release

app: release ## macOS: make target/release/yagura.app (with an ad-hoc signature)
	./macos/bundle.sh target/release/yagura target/release/yagura.app
	codesign --force --sign - target/release/yagura.app

check-windows: ## Cross-check for Windows (needs: rustup target add x86_64-pc-windows-msvc)
	$(CARGO) check --all-targets --target x86_64-pc-windows-msvc

setup-windows: ## Install what `make windows` needs (cargo-xwin and lld-link, no root)
	@if ! command -v $(HOME)/.local/bin/cargo-xwin >/dev/null; then \
		./scripts/fetch-tool.sh \
			https://github.com/rust-cross/cargo-xwin/releases/download/v$(XWIN_VERSION)/cargo-xwin-v$(XWIN_VERSION).x86_64-unknown-linux-musl.tar.gz \
			$(XWIN_SHA256) cargo-xwin $(HOME)/.local/bin/cargo-xwin; \
	fi
	@ln -sf $$(mise x -- rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld \
		$(HOME)/.local/bin/lld-link
	@$(HOME)/.local/bin/cargo-xwin --version && $(HOME)/.local/bin/lld-link --version

# The first run downloads the Windows SDK and CRT to ~/.cache/cargo-xwin, which
# counts as accepting Microsoft's license.
windows: ## Cross-build yagura.exe from Linux or WSL (needs: make setup-windows)
	PATH="$(HOME)/.local/bin:$$PATH" XWIN_ACCEPT_LICENSE=1 \
		$(CARGO) xwin build --release --target x86_64-pc-windows-msvc
	@echo "-> target/x86_64-pc-windows-msvc/release/yagura.exe"

run-windows: windows ## Cross-build and start it on Windows (from WSL)
	./target/x86_64-pc-windows-msvc/release/yagura.exe &

check-macos: ## Cross-check for macOS (needs: rustup target add aarch64-apple-darwin)
	$(CARGO) check --all-targets --target aarch64-apple-darwin

setup-deny: ## Install cargo-deny to ~/.local/bin (Linux x86_64)
	@if [ "$$($(HOME)/.local/bin/cargo-deny --version 2>/dev/null)" != "cargo-deny $(DENY_VERSION)" ]; then \
		./scripts/fetch-tool.sh \
			https://github.com/EmbarkStudios/cargo-deny/releases/download/$(DENY_VERSION)/cargo-deny-$(DENY_VERSION)-x86_64-unknown-linux-musl.tar.gz \
			$(DENY_SHA256) cargo-deny-$(DENY_VERSION)-x86_64-unknown-linux-musl/cargo-deny $(HOME)/.local/bin/cargo-deny; \
	fi

check-deps: check-crates ## Check the dependencies: allowed crates, advisories, licenses, sources (needs: make setup-deny)
	PATH="$(HOME)/.local/bin:$$PATH" $(CARGO) deny --locked check

check-crates: ## Are all crates in Cargo.lock allowed?
	@./scripts/check-crates.sh

allow-crates: ## Bring allowed-crates.txt in line with Cargo.lock
	@./scripts/check-crates.sh --update

licenses: ## Write THIRD-PARTY-LICENSES.txt anew (needs: rustup component add rust-src)
	@CARGO="$(CARGO)" ./scripts/third-party-licenses.sh

check-licenses: ## Does THIRD-PARTY-LICENSES.txt match Cargo.lock?
	@CARGO="$(CARGO)" ./scripts/third-party-licenses.sh --check

run: release ## Release build, then start it
	./target/release/yagura

smoke: build ## Does it start and stay alive for 5 seconds?
	@./target/debug/yagura > /tmp/yagura-smoke.log 2>&1 & echo $$! > /tmp/yagura-smoke.pid; \
	sleep 5; \
	if kill -0 $$(cat /tmp/yagura-smoke.pid) 2>/dev/null; then \
		echo "OK: alive after 5s"; kill $$(cat /tmp/yagura-smoke.pid); wait $$(cat /tmp/yagura-smoke.pid) 2>/dev/null || true; \
	else \
		echo "NG: process died"; cat /tmp/yagura-smoke.log; exit 1; \
	fi; \
	cat /tmp/yagura-smoke.log

bigfile: ## Make /tmp/big.txt, 20 MB for testing throughput
	base64 </dev/urandom | head -c 20000000 > /tmp/big.txt
	@echo "Done. In yagura, run: time cat /tmp/big.txt"

clean: ## Delete what was built
	$(CARGO) clean
