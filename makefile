# Cirrus build entry points. Daily: make build. Release: make release / make release-all.

SHELL := bash
.DEFAULT_GOAL := help

FRONTEND := frontend
DIST := dist

# Release matrix (must match .github/workflows/release.yml)
WIN_TARGET := x86_64-pc-windows-msvc
LINUX_TARGET := x86_64-unknown-linux-gnu
MUSL_TARGET := x86_64-unknown-linux-musl
MACOS_TARGET := aarch64-apple-darwin
MACOS_DEPLOY := 11.0
MUSL_CC := musl-gcc

VERSION := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n 1)

ifeq ($(OS),Windows_NT)
EXE := .exe
else
EXE :=
endif

.PHONY: help init init-ci webui frontend build debug release run dev dev-mock mock mock-probe \
	fmt fmt-check clippy test check check-types check-types-selftest tsc format format-check \
	gen-api gen-api-check icons verify smoke clean distclean \
	windows linux linux-musl macos release-all \
	_windows _linux _linux-musl _macos \
	package-windows package-linux package-linux-musl package-macos package

help:
	@echo "make init          submodules + frontend deps (npm install)"
	@echo "make init-ci       submodules + frontend deps (npm ci, for CI)"
	@echo "make build         debug binary -> target/debug/cirrus$(EXE)"
	@echo "make release       release binary -> target/release/cirrus$(EXE)"
	@echo "make run           run debug server (127.0.0.1:13900)"
	@echo "make webui         build frontend -> frontend/dist"
	@echo "make dev           vite dev server (5173 -> 13900)"
	@echo "make dev-mock      vite dev server against mock (5173 -> 13901)"
	@echo "make mock          mock API (13901)"
	@echo "make mock-probe    contract probe"
	@echo "make smoke         start debug build with temp config and smoke test"
	@echo "make check         fmt + clippy + test + gen-api + types + prettier"
	@echo "make gen-api       regenerate contract schema + frontend TS types"
	@echo "make gen-api-check verify generated contract/TS files are up to date"
	@echo "make check-types   frontend strict type check"
	@echo "make tsc           vue-tsc type check"
	@echo "make fmt           cargo fmt --all"
	@echo "make fmt-check     cargo fmt check"
	@echo "make clippy        cargo clippy --all-targets"
	@echo "make test          cargo test"
	@echo "make format        prettier write"
	@echo "make format-check  prettier check"
	@echo "make icons         render icons"
	@echo "make verify        browser regression (mock + dev must be running)"
	@echo "make windows       release cross-build $(WIN_TARGET)"
	@echo "make linux         release cross-build $(LINUX_TARGET)"
	@echo "make linux-musl    release cross-build $(MUSL_TARGET)"
	@echo "make macos         release cross-build $(MACOS_TARGET) (deploy $(MACOS_DEPLOY))"
	@echo "make release-all   all four release targets"
	@echo "make package       all four packages -> dist/"
	@echo "make clean         cargo clean"
	@echo "make distclean     cargo clean + remove frontend/dist"

init:
	git submodule update --init --recursive
	npm --prefix $(FRONTEND) install

init-ci:
	git submodule update --init --recursive
	npm --prefix $(FRONTEND) ci

# ---- build / run ----------------------------------------------------------
webui frontend:
	npm --prefix $(FRONTEND) run build

build debug:
	cargo build -p cirrus

release: webui
	cargo build -p cirrus --release

run:
	cargo run -p cirrus

dev:
	npm --prefix $(FRONTEND) run dev

dev-mock:
	CIRRUS_API_TARGET=http://127.0.0.1:13901 npm --prefix $(FRONTEND) run dev

mock:
	npm --prefix $(FRONTEND) run mock

mock-probe:
	npm --prefix $(FRONTEND) run mock:probe

# ---- checks ---------------------------------------------------------------
fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

clippy:
	cargo clippy --all-targets

test:
	cargo test

check-types:
	npm --prefix $(FRONTEND) run check:types

check-types-selftest:
	npm --prefix $(FRONTEND) run check:types:selftest

tsc:
	cd $(FRONTEND) && npx vue-tsc -b

format:
	npm --prefix $(FRONTEND) run format

format-check:
	npm --prefix $(FRONTEND) run format:check

gen-api:
	npm --prefix $(FRONTEND) run gen:api

gen-api-check:
	npm --prefix $(FRONTEND) run gen:api:check

icons:
	npm --prefix $(FRONTEND) run icons

check: fmt-check clippy test gen-api-check check-types tsc format-check

verify:
	npm --prefix $(FRONTEND) run verify

# ---- smoke ----------------------------------------------------------------
# Start the debug build with a temp config/cache dir (no tray), read the actual
# port from its log, verify version and homepage, then stop it.
smoke: build
	@set -u; \
	tmp=$$(mktemp -d); \
	mkdir -p "$$tmp/config" "$$tmp/cache"; \
	printf 'port = 14655\n' > "$$tmp/config/config.toml"; \
	bin="target/debug/cirrus$(EXE)"; \
	CIRRUS_CONFIG_DIR="$$tmp/config" CIRRUS_CACHE_DIR="$$tmp/cache" CIRRUS_NO_TRAY=1 "$$bin" --hidden >"$$tmp/log" 2>&1 & \
	pid=$$!; \
	cleanup() { kill "$$pid" >/dev/null 2>&1 || true; rm -rf "$$tmp"; }; \
	trap cleanup EXIT INT TERM; \
	url=""; \
	for i in $$(seq 1 100); do \
		if ! kill -0 "$$pid" >/dev/null 2>&1; then break; fi; \
		port=$$(sed -n 's/.*127\.0\.0\.1:\([0-9][0-9]*\).*/\1/p' "$$tmp/log" | head -n 1); \
		if [ -n "$$port" ] && curl -fs "http://127.0.0.1:$$port/api/system/info" >/dev/null 2>&1; then \
			url="http://127.0.0.1:$$port"; break; \
		fi; \
		sleep 0.1; \
	done; \
	if [ -z "$$url" ]; then cat "$$tmp/log"; echo "smoke failed: server did not start"; exit 1; fi; \
	info=$$(curl -fs "$$url/api/system/info"); \
	case "$$info" in \
		*"\"version\":\"$(VERSION)\""*) ;; \
		*) echo "smoke failed: version is not $(VERSION)"; exit 1 ;; \
	esac; \
	curl -fs "$$url/" >/dev/null; \
	echo "smoke ok: $$url ($(VERSION))"

# ---- release matrix -------------------------------------------------------
_windows:
	cargo build --release --target $(WIN_TARGET)
_linux:
	cargo build --release --target $(LINUX_TARGET)
_linux-musl:
	CC_$(subst -,_,$(MUSL_TARGET))=$(MUSL_CC) cargo build --release --target $(MUSL_TARGET)
_macos:
	MACOSX_DEPLOYMENT_TARGET=$(MACOS_DEPLOY) cargo build --release --target $(MACOS_TARGET)

windows: webui _windows
linux: webui _linux
linux-musl: webui _linux-musl
macos: webui _macos

release-all: webui _windows _linux _linux-musl _macos

# ---- packages -------------------------------------------------------------
package-windows: windows
	@mkdir -p $(DIST)
	powershell -NoProfile -Command "Compress-Archive -Force -Path 'target/$(WIN_TARGET)/release/cirrus.exe' -DestinationPath '$(DIST)/cirrus-$(VERSION)-win-x64.zip'"

package-linux: linux
	@mkdir -p $(DIST)
	tar -C target/$(LINUX_TARGET)/release -czf $(DIST)/cirrus-$(VERSION)-linux-gnu-x64.tar.gz cirrus

package-linux-musl: linux-musl
	@mkdir -p $(DIST)
	tar -C target/$(MUSL_TARGET)/release -czf $(DIST)/cirrus-$(VERSION)-linux-musl-x64.tar.gz cirrus

package-macos: macos
	@mkdir -p $(DIST)
	tar -C target/$(MACOS_TARGET)/release -czf $(DIST)/cirrus-$(VERSION)-macos-arm64.tar.gz cirrus

package: package-windows package-linux package-linux-musl package-macos

# ---- clean ----------------------------------------------------------------
clean:
	cargo clean

distclean: clean
	rm -rf $(FRONTEND)/dist
