param([switch]$LiveChat,[switch]$LiveHooks,[switch]$SystemSound,[string]$OutputName='HaiyuePet-M03-QA.exe')
$ErrorActionPreference = 'Stop'
$oldRust=$env:RUSTUP_HOME
$oldCargo=$env:CARGO_HOME
$oldPath=$env:Path
Push-Location (Join-Path $PSScriptRoot '..')
try {
    & .\tools\build.ps1 -Check -OutputName $OutputName
    $exe=(Resolve-Path (Join-Path dist $OutputName)).Path
    $hash=(Get-FileHash -LiteralPath $exe).Hash
    & .\tools\install-samples.ps1
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $hash) { throw 'Sample pack changed the binary' }
    $output=& $exe --smoke --cast-test --pack-test | Out-String
    $output
    if ($LASTEXITCODE -ne 0 -or $output -notmatch 'external_hya=bow' -or $output -notmatch 'chat_dpi=' -or $output -notmatch 'native_ime_composition=ok' -or $output -notmatch 'role=maple\s+role=whale' -or $output -notmatch 'chat_multiline=ok memory_context=ok' -or $output -notmatch 'focus_unchanged=true') {throw 'Cast and input check failed'}
    if (Test-Path '.tools\cargo\bin\cargo.exe') {
        $env:CARGO_HOME=Join-Path $PWD '.tools\cargo'
        $env:RUSTUP_HOME=Join-Path $PWD '.tools\rustup'
        $env:Path="$env:CARGO_HOME\bin;$env:Path"
    }
    $tests=@()
    if($SystemSound){$tests+='windows_beep'}
    if($LiveChat){$tests+='chat_live'; $tests+='retry_live'}
    if($LiveHooks){$tests+='hooks_live'}
    foreach($name in $tests) {
        cargo test --release --locked --offline $name -- --ignored --nocapture
        if($LASTEXITCODE -ne 0){throw "Failed: $name"}
    }
} finally {
    Pop-Location
    $env:RUSTUP_HOME=$oldRust
    $env:CARGO_HOME=$oldCargo
    $env:Path=$oldPath
}
