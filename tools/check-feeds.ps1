#requires -Version 7.4
param(
   [string]$Executable='HaiyuePet.exe',
   [switch]$Live,
   [string]$StudioWorkspace='../AIStudio',
   [switch]$TrustedHooks
)
$ErrorActionPreference='Stop'
if($Executable -notmatch '^HaiyuePet[-a-zA-Z0-9.]*\.exe$'){throw 'Expected staged Pet executable'}
$old=@{}
foreach($n in 'Path','RUSTUP_HOME','CARGO_HOME','PET_FEED_EXE','PET_STUDIO_ROOT'){
    $old[$n]=[Environment]::GetEnvironmentVariable($n,'Process')
}
Push-Location "$PSScriptRoot/.."
try {
    if(Test-Path .tools/cargo/bin/cargo.exe){
        $env:CARGO_HOME=(Resolve-Path .tools/cargo).Path
        $env:RUSTUP_HOME=(Resolve-Path .tools/rustup).Path
        $env:Path="$env:CARGO_HOME\bin;$env:Path"
    }
    $env:PET_FEED_EXE=$Executable
    $app=(Resolve-Path -LiteralPath "dist/$Executable").Path
    $before=(Get-FileHash -LiteralPath $app).Hash
    foreach($id in 'example.review','source.codex','source.studio'){
        & $app --inspect-feed "dist/sources/$id" | Out-Host
        if($LASTEXITCODE -ne 0){throw "Bad package $id"}
    }
    node tools/check-feed-provider.mjs
    if($LASTEXITCODE -ne 0){throw 'Example provider failed'}
    cargo test --release --locked --bin haiyue-pet feeds::qa -- --include-ignored --skip live --nocapture --test-threads=1
    if($LASTEXITCODE -ne 0){throw 'Offline feed acceptance failed'}
    if($Live){
        $env:PET_STUDIO_ROOT=(Resolve-Path -LiteralPath $StudioWorkspace).Path
        cargo test --release --locked --bin haiyue-pet feeds::qa::live -- --ignored --nocapture --test-threads=1
        if($LASTEXITCODE -ne 0){throw 'Live App Server or AIStudio acceptance failed'}
    }
    if($TrustedHooks){
        cargo test --release --locked --bin haiyue-pet feeds::qa::hooks_live -- --ignored --nocapture
        if($LASTEXITCODE -ne 0){throw 'Global hooks not trusted or no delivery'}
    }
    if((Get-FileHash -LiteralPath $app).Hash -ne $before){throw 'Host hash changed'}
    "PASS unchanged host SHA256 $before"
}finally{
    foreach($n in $old.Keys){[Environment]::SetEnvironmentVariable($n,$old[$n],'Process')}
    Pop-Location
}
