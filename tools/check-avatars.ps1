#requires -Version 7.4
param([string]$Exe='dist/HaiyuePet.exe')
$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
$priorTemp=$env:TEMP
$priorTmp=$env:TMP
try {
    $app=(Resolve-Path -LiteralPath $Exe).Path
    $hash=(Get-FileHash -LiteralPath $app).Hash
    $base=(New-Item -ItemType Directory -Path (Join-Path '.tools' ('avatar-test-'+[guid]::NewGuid()))).FullName
    foreach($phase in 'install','motion','reopen','restore','safe'){
        if ($phase -eq 'safe') { $base=(New-Item -ItemType Directory -Path (Join-Path $base 'safe')).FullName }
        $env:TEMP=$base
        $env:TMP=$base
        $options=@('--avatar-qa',$phase)
        if ($phase -eq 'safe') { $options+='--safe-avatars' }
        $out=& $app @options 2>&1 | ForEach-Object { $_.ToString() }
        $out
        if ($LASTEXITCODE -ne 0 -or !($out -match '^PASS avatar')){throw "Failed $phase $LASTEXITCODE $out"}
        if ((Get-FileHash -LiteralPath $app).Hash -ne $hash){ throw 'EXE changed' }
    }
    "PASS unchanged SHA256 $hash"
}finally{
    $env:TEMP=$priorTemp
    $env:TMP=$priorTmp
    Pop-Location
}
