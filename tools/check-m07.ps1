param([string]$OutputName='HaiyuePet-M07.exe',[string]$StudioWorkspace,[switch]$SkipInteractive,[switch]$ForgeOnly)
$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try{
    if(!$ForgeOnly){
        & .\tools\check-m06.ps1 -OutputName $OutputName -StudioWorkspace $StudioWorkspace -SkipInteractive:$SkipInteractive
    }
    $exe=(Resolve-Path -LiteralPath (Join-Path 'dist' $OutputName)).Path
    $run=& $exe --forge-test|Out-String
    $run
    if($LASTEXITCODE -or !$run.Contains('deleted=discarded cancelled=discarded deadline=stopped') -or
        !$run.Contains('E04 startup=reused scopes=isolated duplicate=2 missing_date=1 broken=1 original_writes=0') -or
        !$run.Contains('PASS rejected_upgrade=preserved rollback=restored disabled=empty late_install=blocked')){
        throw 'Forge acceptance failed'
    }
    & .\tools\check-workshop.ps1 -Exe $exe
    Get-FileHash -LiteralPath $exe
}finally{Pop-Location}
