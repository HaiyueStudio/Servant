param([string]$Exe='dist\HaiyuePet-M06.exe')
$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    & .\tools\install-samples.ps1
    $output=Join-Path 'target' ('moods-'+[Guid]::NewGuid().ToString('N'))
    & $Exe --make-moods authoring\whale-moods.png $output | Out-Host
    if($LASTEXITCODE){ throw 'Rejected sprite atlas' }
    foreach($mood in 'shy','sleepy','cheer'){
        $dir="dist\packs\whale\$mood"
        New-Item -ItemType Directory -Force $dir |Out-Null
        foreach($file in 'pack.json','atlas.png','idle.hya','wave.hya','extra.hya'){
            Copy-Item -LiteralPath "$output\$mood\$file" -Destination $dir -Force
        }
    }
    New-Item -ItemType Directory -Force dist\plugins\hello | Out-Null
    Copy-Item -LiteralPath 'plugins\hello\plugin.json','plugins\hello\main.wasm','plugins\hello\main.wat' -Destination dist\plugins\hello -Force
    Copy-Item -LiteralPath Start-Computer.cmd,Start-Moods.cmd -Destination dist -Force
    if($Exe -match 'M0[78]|[\\/]HaiyuePet\.exe$'){Copy-Item -LiteralPath Start-Workshop.cmd -Destination dist -Force}
} finally { Pop-Location }
