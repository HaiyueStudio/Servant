param(
    [string]$EngineWorkspace='..\Engine',[string]$StudioWorkspace,
    [string]$AuthorA,[string]$AuthorB,[ValidateSet('whale','maple')][string]$Role='whale',
    [switch]$Hour,[switch]$SkipInteractive,
    [string]$OutputName='HaiyuePet-M06-QA.exe'
)
$ErrorActionPreference='Stop'
$before=@{}
foreach($var in 'CARGO_HOME','RUSTUP_HOME','PATH','PET_AUTHOR_A','PET_AUTHOR_B','PET_AUTHOR_ROLE'){
    $before[$var]=[Environment]::GetEnvironmentVariable($var)
}
Push-Location (Join-Path $PSScriptRoot '..')
try{
    if(Test-Path .tools\cargo\bin\cargo.exe){
        $env:CARGO_HOME=Join-Path $PWD '.tools\cargo'
        $env:RUSTUP_HOME=Join-Path $PWD '.tools\rustup'
        $env:Path="$env:CARGO_HOME\bin;$env:Path"
    }
    foreach($script in 'tools/author.mjs','tools/moods.mjs'){
        node --conditions=import $script $EngineWorkspace --check
        if($LASTEXITCODE){throw "HYA mismatch in $script"}
    }
    & .\tools\check-m04.ps1 -StudioWorkspace $StudioWorkspace -OutputName $OutputName
    $exe=(Resolve-Path -LiteralPath (Join-Path dist $OutputName)).Path
    & .\tools\install-content.ps1 -Exe $exe
    $fixture=Join-Path 'target' ('creator-'+[Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path "$fixture\source" -Force|Out-Null
    Copy-Item -LiteralPath authoring\creator.json,dist\packs\whale\shy\atlas.png -Destination "$fixture\source"
    node --conditions=import tools/create-pack.mjs $EngineWorkspace "$fixture\source" "$fixture\result" $exe
    if($LASTEXITCODE){throw 'Creator example failed'}
    foreach($roleId in 'whale','maple'){
        & $exe --check-pack "dist\packs\$roleId\bow" $roleId | Out-Host
        if($LASTEXITCODE){throw 'V1 compatibility failed'}
    }
    $plugin=& $exe --plugin-test|Out-String
    $plugin
    if($LASTEXITCODE -or !$plugin.Contains('recovery=ok')){throw 'WASM test failed'}
    $preview=& $exe --smoke --moods-test |Out-String
    $preview
    if($LASTEXITCODE -or !$preview.Contains('PASS 3 previews rollback=sleepy reset=builtin')){throw 'Mood preview test failed'}
    if($AuthorA -or $AuthorB){
        if(!$AuthorA -or !$AuthorB){throw 'Supply both independent author directories'}
        $env:PET_AUTHOR_A=(Resolve-Path -LiteralPath $AuthorA).Path
        $env:PET_AUTHOR_B=(Resolve-Path -LiteralPath $AuthorB).Path
        $env:PET_AUTHOR_ROLE=$Role
        cargo test --release --locked independent_creators -- --ignored --nocapture
        if($LASTEXITCODE){throw 'External package validation failed'}
    }else{'OPEN independent creator packs not supplied'}
    if(!$SkipInteractive){& .\tools\check-m05.ps1 -NativeOnly -OutputName $OutputName}
    if($Hour){& .\tools\soak.ps1 -Exe $exe -Hour}
    Get-FileHash $exe
}finally{
    Pop-Location
    foreach($var in $before.Keys){[Environment]::SetEnvironmentVariable($var,$before[$var])}
}
