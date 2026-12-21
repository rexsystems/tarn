# Tarn: common tasks on Linux and macOS. Run `make` or `make help` for the list.
#
# Use another Rust toolchain:  make dev TOOLCHAIN=1.100.0

SHELL := /bin/bash

# GPUI needs Rust 1.100 or newer. When the default toolchain is older, the
# newest installed one that is new enough is used instead.
RUST_MIN := 100
ifndef TOOLCHAIN
  RUST_MINOR := $(shell rustc --version 2>/dev/null | sed -E 's/^rustc 1\.([0-9]+).*/\1/')
  ifeq ($(shell [ -n "$(RUST_MINOR)" ] && [ "$(RUST_MINOR)" -lt $(RUST_MIN) ] && echo old),old)
    TOOLCHAIN := $(shell rustup toolchain list 2>/dev/null | sed -E 's/ .*//' | grep -E '^1\.[0-9]+' \
      | awk -F'[.-]' '$$2 >= $(RUST_MIN)' | sort -t. -k2,2n -k3,3n | tail -1)
    ifeq ($(TOOLCHAIN),)
      $(error Rust 1.$(RUST_MIN) or newer is needed (you have 1.$(RUST_MINOR)). Run: rustup update stable)
    endif
    $(info Default Rust is 1.$(RUST_MINOR); using $(TOOLCHAIN). Run `rustup update stable` to make this unnecessary.)
  endif
endif
ifdef TOOLCHAIN
  export RUSTUP_TOOLCHAIN := $(TOOLCHAIN)
endif

CARGO   ?= cargo
PNPM    ?= pnpm
TAURI   := src-tauri
APP     := tarn-gpui
FEATURES ?= native

UNAME := $(shell uname -s)
ifeq ($(UNAME),Darwin)
  OS      := macos
  BUNDLES ?= app
else ifeq ($(UNAME),Linux)
  OS      := linux
  BUNDLES ?= deb,rpm,appimage
else
  $(error Only Linux and macOS are supported by this Makefile (found $(UNAME)))
endif

# Installers are made from a clean copy of the last commit, because the
# preparation step edits Cargo.toml and moves source files.
# Its Rust build cache is kept between runs.
BUNDLE_DIR ?= $(CURDIR)/target-bundle
BUNDLE_CACHE ?= $(CURDIR)/target-bundle-cache
BUNDLE_OUT := $(CURDIR)/dist-bundle

# The web UI (used by the sign-in window) is rebuilt only when src/ changes.
WEB_SRC   := $(shell find src -type f 2>/dev/null) index.html remote.html vite.config.ts vite.remote.config.ts package.json
WEB_STAMP := dist/.built
DEPS_STAMP := node_modules/.installed

.DEFAULT_GOAL := help

.PHONY: help
help: ## Show this list
	@echo "Tarn ($(OS)). Usage: make <target>"
	@echo
	@grep -E '^[a-zA-Z0-9_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "} {printf "  \033[36m%-14s\033[0m %s\n", $$1, $$2}'

# ---------------------------------------------------------------- setup

$(DEPS_STAMP): package.json pnpm-lock.yaml
	$(PNPM) install
	@touch $@

.PHONY: deps
deps: $(DEPS_STAMP) ## Install the Node packages (pnpm install)

.PHONY: system-deps
system-deps: ## Install the system packages needed to build (apt / dnf / Xcode)
ifeq ($(OS),macos)
	@xcode-select -p >/dev/null 2>&1 || xcode-select --install
	@command -v cmake >/dev/null || { command -v brew >/dev/null && brew install cmake || echo "Install CMake (brew install cmake)"; }
	@echo "Xcode (not only the Command Line Tools) is needed for GPUI's Metal shaders."
else
	@if command -v apt-get >/dev/null; then \
		sudo apt-get install -y build-essential cmake libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libasound2-dev libdbus-1-dev pkg-config libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb-xkb-dev libwayland-dev wayland-protocols libvulkan-dev libegl-dev libfontconfig-dev libfreetype-dev nasm patchelf rpm; \
	elif command -v dnf >/dev/null; then \
		sudo dnf install -y gcc-c++ cmake webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel openssl-devel alsa-lib-devel dbus-devel pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel libX11-devel libxcb-devel wayland-devel wayland-protocols-devel vulkan-loader-devel mesa-libEGL-devel fontconfig-devel freetype-devel nasm patchelf rpm-build; \
	else \
		echo "Unknown package manager: install the packages listed in README.md (Build from source)"; exit 1; \
	fi
endif

# ---------------------------------------------------------------- web UI

$(WEB_STAMP): $(DEPS_STAMP) $(WEB_SRC)
	$(PNPM) run build
	@touch $@

.PHONY: web
web: $(WEB_STAMP) ## Build the web UI (only if src/ changed)

# ---------------------------------------------------------------- desktop app

.PHONY: dev
dev: $(WEB_STAMP) ## Run the desktop app (debug build)
	cd $(TAURI) && $(CARGO) run --features $(FEATURES) --bin $(APP)

.PHONY: run
run: $(WEB_STAMP) ## Run the desktop app (release build, to judge speed)
	cd $(TAURI) && $(CARGO) run --release --features $(FEATURES) --bin $(APP)

.PHONY: build
build: $(WEB_STAMP) ## Build the release binary (src-tauri/target/release/tarn-gpui)
	cd $(TAURI) && $(CARGO) build --release --features $(FEATURES) --bin $(APP)
	@echo "Built $(TAURI)/target/release/$(APP)"

.PHONY: build-debug
build-debug: $(WEB_STAMP) ## Build the debug binary
	cd $(TAURI) && $(CARGO) build --features $(FEATURES) --bin $(APP)

.PHONY: bundle
bundle: ## Make installers from the last commit (Linux: deb, rpm, AppImage; macOS: .app) into dist-bundle/
	@git diff --quiet HEAD || echo "Note: uncommitted changes are not in the installers (they are made from HEAD)."
	rm -rf "$(BUNDLE_DIR)"
	git worktree prune
	git worktree add --detach "$(BUNDLE_DIR)" HEAD
	cd "$(BUNDLE_DIR)" && export CARGO_TARGET_DIR="$(BUNDLE_CACHE)" && $(PNPM) install --frozen-lockfile && $(PNPM) run build \
		&& node .github/use-gpui-desktop.mjs \
		&& $(PNPM) run tauri build --features $(FEATURES) --bundles $(BUNDLES) --config '{"bundle":{"createUpdaterArtifacts":false}}'
	rm -rf "$(BUNDLE_OUT)" && mkdir -p "$(BUNDLE_OUT)"
	cp -R "$(BUNDLE_CACHE)/release/bundle/." "$(BUNDLE_OUT)/"
	git worktree remove --force "$(BUNDLE_DIR)"
	@echo "Installers in dist-bundle/"

# ---------------------------------------------------------------- checks

.PHONY: check
check: ## cargo check, all targets
	cd $(TAURI) && $(CARGO) check --all-targets

.PHONY: clippy
clippy: ## clippy like CI, plus the desktop app
	cd $(TAURI) && $(CARGO) clippy --all-targets -- -W clippy::correctness
	cd $(TAURI) && $(CARGO) clippy --features $(FEATURES) --bin $(APP)

.PHONY: test
test: ## Rust tests (library and playcheck, as CI runs them)
	cd $(TAURI) && $(CARGO) test --lib --bin playcheck

.PHONY: test-all
test-all: test ## Rust tests, plus Spotify and the server, and the Node tests
	cd $(TAURI) && $(CARGO) test --lib --features spotify
	cd $(TAURI) && $(CARGO) test --lib --features server
	node --test .github/tests/*.test.mjs

.PHONY: ci
ci: deps web check clippy test ## What CI runs on a pull request (warnings fail the build)
	node --test .github/tests/*.test.mjs
	cd $(TAURI) && RUSTFLAGS="-D warnings" $(CARGO) build --features $(FEATURES) --bin $(APP)

.PHONY: fmt
fmt: ## Format the Rust code
	cd $(TAURI) && $(CARGO) fmt

.PHONY: i18n
i18n: ## Check the translations
	node scripts/check-i18n.mjs

.PHONY: gen-dispatch
gen-dispatch: ## Regenerate server_api.rs after adding or changing a Tauri command
	python3 scripts/gen-server-dispatch.py

# ---------------------------------------------------------------- servers

.PHONY: server
server: $(WEB_STAMP) ## Run Tarn Server (Tarn in the browser)
	$(PNPM) run build:web
	cd $(TAURI) && $(CARGO) run --features server --bin tarn-server

.PHONY: relay
relay: ## Run the Listen Along relay (port 47821)
	cd server && $(CARGO) run

# ---------------------------------------------------------------- cleanup

.PHONY: clean
clean: ## Remove the web build and installers (keeps the Rust build cache)
	rm -rf dist dist-remote dist-out "$(BUNDLE_OUT)"

.PHONY: clean-all
clean-all: clean ## Also remove the Rust build caches and node_modules
	cd $(TAURI) && $(CARGO) clean
	rm -rf "$(BUNDLE_CACHE)"
	rm -rf node_modules
