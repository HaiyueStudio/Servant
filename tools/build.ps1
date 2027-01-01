param([switch]$Check,[string]$OutputName='HaiyuePet.exe')
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$oldCargo = $env:CARGO_HOME
$oldRust = $env:RUSTUP_HOME
$oldPath = $env:Path
function Invoke-PetCargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "cargo $args failed" }
}
$oldTarget=$env:CARGO_TARGET_DIR
Push-Location $root
try {
    $env:CARGO_TARGET_DIR=Join-Path $PWD 'target'
    if (Test-Path '.tools\cargo\bin\cargo.exe') {
        $env:CARGO_HOME = Join-Path $root '.tools\cargo'
        $env:RUSTUP_HOME = Join-Path $root '.tools\rustup'
        $env:Path = "$env:CARGO_HOME\bin;$env:Path"
    }
    if ($Check) {
        Invoke-PetCargo fmt --check
        Invoke-PetCargo clippy --release --locked --all-targets '--' -D warnings
        Invoke-PetCargo test --release --locked '--' --nocapture
    }
    Invoke-PetCargo build --release --locked --bin work-resume
    & ./tools/stage-services.ps1
    Invoke-PetCargo build --release --locked --bin work-source --bin example-feed
    & ./tools/stage-feeds.ps1
    Invoke-PetCargo build --release --locked --bin haiyue-pet
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    if ($OutputName -notmatch '^HaiyuePet[-a-zA-Z0-9.]*\.exe$') {throw 'Expected a Pet executable filename'}
    $destination = Join-Path 'dist' $OutputName
    Copy-Item -LiteralPath target\release\haiyue-pet.exe -Destination $destination -Force
    Get-FileHash $destination
} finally {
    $env:CARGO_TARGET_DIR=$oldTarget

    Pop-Location
    $env:CARGO_HOME = $oldCargo
    $env:RUSTUP_HOME = $oldRust
    $env:Path = $oldPath
}
