param([string]$StudioWorkspace,[switch]$NativeOnly,[string]$OutputName='HaiyuePet-M05.exe')
$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if(!$NativeOnly){
        & .\tools\check-m04.ps1 -OutputName $OutputName -StudioWorkspace $StudioWorkspace
    }
    $exe=(Resolve-Path -LiteralPath (Join-Path 'dist' $OutputName)).Path
    $lifecycle=& $exe --lifecycle-test | Out-String
    $lifecycle
    if($LASTEXITCODE -ne 0 -or $lifecycle -notmatch 'pause_mask=2\s+pause_mask=3\s+pause_mask=2\s+pause_mask=0' -or
        !$lifecycle.Contains('PASS simulated lock/suspend, 10 DPI roundtrips and monitor removal.')){
        throw 'Lifecycle check failed'
    }
    $trial=& $exe --smoke --computer-test | Out-String
    $trial
    if($LASTEXITCODE -ne 0){throw 'The local form check requires an unlocked, unobstructed interactive desktop. Keep the cursor still during the test.'}
    foreach($marker in 'preapproval_writes=0 denied=4 wrong_target=blocked wrong_focus=blocked',
        'expected: Moved, legacy: Ok(()), guarded: Err(Moved)',
        'moved=blocked overlay=blocked hide_restore=ok','replay_writes=0 queue=0',
        'PASS form_writes=100 wrong_window=0 readback=100','computer_frames='){
        if(!$trial.Contains($marker)){throw "Missing evidence: $marker"}
    }
    & .\tools\check-practice.ps1 -Exe $exe
    Get-FileHash -LiteralPath $exe
} finally { Pop-Location }
