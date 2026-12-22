.PHONY: db-up db-down backend app check-ios package-macos package-ios package-android test test-backend test-contract test-nsh update-contracts fmt fmt-check lint site-build ops-build ops-verify nsh-version-check visual-check ci-local ci-nsh seed-reset

NSH_CLI_VERSION ?= 0.10.1

nsh-version-check:
	@ver="$$(nsh --version 2>/dev/null || true)"; \
	case "$$ver" in *"$(NSH_CLI_VERSION)"*) echo "nsh CLI version OK: $$ver" ;; \
	*) echo "ERROR: expected nsh $(NSH_CLI_VERSION), got '$$ver'" >&2; exit 1 ;; esac

db-up:
	@test -n "$$POSTGRES_PASSWORD" || { echo "ERROR: set POSTGRES_PASSWORD (e.g. export POSTGRES_PASSWORD=\$$(openssl rand -hex 24))" >&2; exit 1; }
	docker compose -f infra/docker-compose.yml up -d
	@echo "Postgres: postgres://$${POSTGRES_USER:-omachat}:***@127.0.0.1:5433/$${POSTGRES_DB:-omachat}"
	@echo "Redis:    redis://127.0.0.1:6380"
	@echo "Note:     If reusing an existing pgdata volume after changing POSTGRES_PASSWORD, update the role via ALTER USER or recreate the volume."

db-down:
	docker compose -f infra/docker-compose.yml down

backend:
	cargo run -p oarchat-server --features require-ops-dist

app:
	nsh run apps/oarchat --target macos

check-ios:
	RUSTFLAGS="-D warnings" cargo check --manifest-path apps/Cargo.toml -p oarchat -p oarchat-nshm -p oarchat-views -p oarchat-core --target aarch64-apple-ios

package-macos: nsh-version-check
	nsh package apps/oarchat --target macos --id com.omachat.omachatApp

package-ios: nsh-version-check
	nsh package apps/oarchat --target ios --id com.oarchat.app

package-android: nsh-version-check
	nsh package apps/oarchat --target android --id com.omachat.omachat_app

test-backend:
	cargo test -p oarchat-server --features require-ops-dist

test-contract:
	cargo test -p oarchat-server --test contract_snapshots
	cargo test --manifest-path apps/Cargo.toml -p oarchat-core --test contract_roundtrip

test-nsh: nsh-version-check
	cargo test -p oarchat-protocol -p oarchat-design-guard -p xtask
	RUSTFLAGS="-D warnings" cargo check -p oarchat-protocol --target wasm32-unknown-unknown
	cargo test --manifest-path apps/Cargo.toml --workspace
	RUSTFLAGS="-D warnings" cargo check --manifest-path apps/Cargo.toml --workspace --target wasm32-unknown-unknown

update-contracts:
	UPDATE_CONTRACTS=1 cargo test -p oarchat-server --test contract_snapshots

test: test-backend test-nsh test-contract

fmt:
	cargo fmt --all
	cargo fmt --manifest-path apps/Cargo.toml --all

fmt-check:
	cargo fmt --all --check
	cargo fmt --manifest-path apps/Cargo.toml --all --check

lint: ops-verify
	cargo clippy --workspace --all-targets -- -D warnings
	cargo clippy --manifest-path apps/Cargo.toml --workspace --all-targets -- -D warnings
	cargo test -p oarchat-design-guard
	cargo test -p oarchat-server --features require-ops-dist --lib ops_web::tests

ops-build: nsh-version-check
	PATH="/opt/homebrew/opt/llvm/bin:/usr/local/opt/llvm/bin:$$PATH" \
	CARGO_BUILD_RUSTFLAGS="--remap-path-prefix=$$HOME=/build --remap-path-prefix=$$(pwd)=/workspace" \
	RUSTFLAGS="--remap-path-prefix=$$HOME=/build --remap-path-prefix=$$(pwd)=/workspace" \
	nsh package apps/ops_console --target web --out apps/ops_console/.nsh/out
	rm -rf backend/assets/ops_console_dist && mkdir -p backend/assets/ops_console_dist
	cp -R "apps/ops_console/.nsh/out/OarChat Ops Console/." backend/assets/ops_console_dist/
	find backend/assets/ops_console_dist -name "*.gz" -delete
	cargo run -p xtask -- ops-manifest backend/assets/ops_console_dist
	cargo run -p xtask -- ops-verify backend/assets/ops_console_dist

ops-verify:
	cargo run -p xtask -- ops-verify backend/assets/ops_console_dist

site-build:
	cargo run -p xtask -- site-build

visual-check:
	cargo run -p xtask -- visual-check

ci-nsh: fmt-check lint ops-verify test-nsh test-contract site-build visual-check
	cargo test -p oarchat-server --features require-ops-dist --lib -- --skip integration_tests

ci-local: fmt-check lint ops-verify test-backend test-nsh test-contract site-build visual-check

seed-reset:
	@test -n "$$POSTGRES_PASSWORD" || { echo "ERROR: set POSTGRES_PASSWORD (e.g. export POSTGRES_PASSWORD=\$$(openssl rand -hex 24))" >&2; exit 1; }
	docker compose -f infra/docker-compose.yml down -v
	docker compose -f infra/docker-compose.yml up -d
