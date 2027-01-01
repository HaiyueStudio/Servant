$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
$old=@($env:CARGO_HOME,$env:RUSTUP_HOME,$env:Path)
try{
    if(Test-Path .tools\cargo\bin\cargo.exe){
        $env:CARGO_HOME=Join-Path $PWD '.tools\cargo'
        $env:RUSTUP_HOME=Join-Path $PWD '.tools\rustup'
        $env:Path="$env:CARGO_HOME\bin;$env:Path"
    }
    cargo build --manifest-path forge-agent/Cargo.toml --target wasm32-unknown-unknown --target-dir target/forge --release --locked
    if($LASTEXITCODE){throw 'Offline compiler build failed'}
    Copy-Item -LiteralPath 'target\forge\wasm32-unknown-unknown\release\pet_forge_agent.wasm' -Destination 'forge-agent\agent.wasm' -Force
    Get-FileHash forge-agent\agent.wasm
}finally{
    $env:CARGO_HOME,$env:RUSTUP_HOME,$env:Path=$old
    Pop-Location
}
