param([Parameter(Mandatory)][string]$StudioWorkspace)
$ErrorActionPreference = 'Stop'
$studio = (Resolve-Path $StudioWorkspace).Path
$bridge = Join-Path $studio 'apps\ai-studio\dist\pet-bridge.js'
if (!(Test-Path -LiteralPath $bridge)) { throw 'Build @haiyue/ai-studio first.' }
$oldBridge = $env:HAIYUE_QA_STUDIO_MODULE
$oldCargo = $env:CARGO_HOME
$oldRustup = $env:RUSTUP_HOME
$oldPath = $env:Path
Push-Location (Join-Path $PSScriptRoot '..')
try {
    & .\tools\build.ps1 -Check -OutputName HaiyuePet-QA.exe
    node tools/check-hooks.mjs dist/HaiyuePet-QA.exe
    if ($LASTEXITCODE -ne 0) { throw 'Isolated hook checks failed' }
    if (Test-Path '.tools\cargo\bin\cargo.exe') {
        $env:CARGO_HOME = Join-Path $PWD '.tools\cargo'
        $env:RUSTUP_HOME = Join-Path $PWD '.tools\rustup'
        $env:Path = "$env:CARGO_HOME\bin;$env:Path"
    }
    Push-Location $studio
    try {
        node --test apps/ai-studio/test/pet-bridge.test.mjs apps/ai-studio/test/desktop-notifications.test.mjs
        if ($LASTEXITCODE -ne 0) { throw 'AIStudio tests failed' }
    } finally { Pop-Location }
    $env:HAIYUE_QA_STUDIO_MODULE = $bridge
    cargo test --release --locked --offline live_adapters -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'IPC test failed' }
} finally {
    $env:HAIYUE_QA_STUDIO_MODULE = $oldBridge
    $env:CARGO_HOME = $oldCargo
    $env:RUSTUP_HOME = $oldRustup
    $env:Path = $oldPath
    Pop-Location
}
