param(
    [ValidateSet('all', 'contract', 'backend', 'nsh', 'visual')]
    [string]$Suite = 'all'
)

$ErrorActionPreference = 'Stop'
$RepoRoot = Split-Path -Parent $PSScriptRoot

function Invoke-Step([string]$Title, [scriptblock]$Action) {
    Write-Host "`n==> $Title" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($LASTEXITCODE): $Title"
    }
}

Push-Location $RepoRoot
try {
    if ($Suite -in @('all', 'contract')) {
        Invoke-Step 'Rust backend & Pure Rust NSH client cross-stack contract roundtrip' {
            cargo test -p oarchat-server --test contract_snapshots
            if ($LASTEXITCODE -ne 0) { return }
            cargo test --manifest-path apps/Cargo.toml -p oarchat-core --test contract_roundtrip
        }
    }

    if ($Suite -in @('all', 'backend')) {
        Invoke-Step 'Backend clippy & full test suite (with embedded Pure Rust ops_console)' {
            cargo clippy --workspace --all-targets -- -D warnings
            if ($LASTEXITCODE -ne 0) { return }
            cargo test -p oarchat-server --features require-ops-dist
        }
    }

    if ($Suite -in @('all', 'nsh')) {
        Invoke-Step 'Pure Rust NSH fmt, ops-verify, tests, wasm32 -D warnings, design guards & SEO gate' {
            cargo fmt --all --check
            if ($LASTEXITCODE -ne 0) { return }
            cargo fmt --manifest-path apps/Cargo.toml --all --check
            if ($LASTEXITCODE -ne 0) { return }
            cargo test -p oarchat-protocol -p oarchat-design-guard -p xtask
            if ($LASTEXITCODE -ne 0) { return }
            cargo run -p xtask -- ops-verify backend/assets/ops_console_dist
            if ($LASTEXITCODE -ne 0) { return }
            cargo test -p oarchat-server --features require-ops-dist --lib ops_web::tests
            if ($LASTEXITCODE -ne 0) { return }
            $prevRustFlags = $env:RUSTFLAGS
            try {
                $env:RUSTFLAGS = '-D warnings'
                cargo check -p oarchat-protocol --target wasm32-unknown-unknown
                if ($LASTEXITCODE -ne 0) { return }
                cargo check --manifest-path apps/Cargo.toml --workspace --target wasm32-unknown-unknown
                if ($LASTEXITCODE -ne 0) { return }
            } finally {
                $env:RUSTFLAGS = $prevRustFlags
            }
            cargo test --manifest-path apps/Cargo.toml --workspace
            if ($LASTEXITCODE -ne 0) { return }
            cargo clippy --manifest-path apps/Cargo.toml --workspace --all-targets -- -D warnings
            if ($LASTEXITCODE -ne 0) { return }
            cargo run -p xtask -- site-build
        }
    }

    if ($Suite -in @('all', 'visual')) {
        Invoke-Step 'Pure Rust NSH visual & <=0.5pt geometry parity gate' {
            cargo run -p xtask -- visual-check
        }
    }

    Write-Host "`nAll requested test suites ($Suite) passed!" -ForegroundColor Green
} finally {
    Pop-Location
}
