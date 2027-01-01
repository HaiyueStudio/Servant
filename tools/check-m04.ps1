param([string]$StudioWorkspace,[string]$OutputName='HaiyuePet-M04.exe')
$ErrorActionPreference='Stop'
$studio=if($StudioWorkspace){(Resolve-Path -LiteralPath $StudioWorkspace).Path}
function Invoke-PetNode {
    & node @args
    if ($LASTEXITCODE -ne 0) { throw "Failed: node $args" }
}
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if (!(Test-Path 'harness\node_modules\@deepseek-ai\cordis')) { throw 'Install test packages with npm ci --ignore-scripts in harness first.' }
    & .\tools\check-m03.ps1 -OutputName $OutputName
    $exe=(Resolve-Path -LiteralPath (Join-Path 'dist' $OutputName)).Path
    Invoke-PetNode --test harness/test/plugin.test.mjs
    Invoke-PetNode harness/test/native.mjs $exe
    if($studio){Invoke-PetNode --conditions=import harness/check-studio.mjs $studio}
    Get-FileHash -LiteralPath $exe
} finally { Pop-Location }
