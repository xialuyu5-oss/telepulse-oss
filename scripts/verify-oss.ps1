param(
    [switch]$CargoMirrorRsproxy,
    [switch]$Offline
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot

function Invoke-Cargo([string[]]$CargoArgs, [string[]]$PostDashArgs = @()) {
    $allArgs = @() + $CargoArgs
    if ($Offline) {
        $allArgs += "--offline"
    }
    if ($CargoMirrorRsproxy) {
        $allArgs += @("--config", "source.crates-io.replace-with='rsproxy-sparse'")
        $allArgs += @("--config", "source.rsproxy-sparse.registry='sparse+https://rsproxy.cn/index/'")
    }
    if ($PostDashArgs.Count -gt 0) {
        $allArgs += "--"
        $allArgs += $PostDashArgs
    }
    Write-Host ">> cargo $($allArgs -join ' ')" -ForegroundColor Cyan
    & cargo @allArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo failed with exit code $LASTEXITCODE"
    }
}

try {
    Write-Host "[1/4] Frontend typecheck & Vite build..." -ForegroundColor Yellow
    Push-Location (Join-Path $RepoRoot "frontend")
    try {
        & npm run build
        if ($LASTEXITCODE -ne 0) {
            throw "npm run build failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }

    Write-Host "[2/4] Rust workspace unit & security tests..." -ForegroundColor Yellow
    Invoke-Cargo @("test", "--workspace", "-j", "2")

    Write-Host "[3/4] Rust workspace Clippy (-D warnings)..." -ForegroundColor Yellow
    Invoke-Cargo @("clippy", "--workspace", "--all-targets", "-j", "2") @("-D", "warnings")

    Write-Host "[4/4] Hygiene check (no commercial/editor/payment symbols)..." -ForegroundColor Yellow
    $forbiddenPattern = "afdian|creem|telepulse-resolver|core-licensing|core-extensions|MembershipModal|redeem_membership|create_order_intent|create_lan_share|probe_and_prepare_editor"
    $targets = @(
        (Join-Path $RepoRoot "crates"),
        (Join-Path $RepoRoot "frontend\src")
    )
    $hits = Get-ChildItem -Path $targets -Recurse -File -Include *.rs,*.ts,*.tsx,*.toml,*.json |
        Select-String -Pattern $forbiddenPattern -CaseSensitive:$false
    if ($hits) {
        $hits | ForEach-Object { Write-Host "$($_.Path):$($_.LineNumber): $($_.Line)" -ForegroundColor Red }
        throw "Hygiene check found forbidden commercial references!"
    }

    Write-Host "ALL 4/4 CHECKS PASSED (TelePulse OSS)." -ForegroundColor Green
} finally {
    Pop-Location
}
