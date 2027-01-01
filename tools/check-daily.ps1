#requires -Version 7.4
param([string]$Exe='dist\HaiyuePet-Daily.exe',[string]$EngineWorkspace='..\Engine')
$ErrorActionPreference='Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    . .\tools\test-windows.ps1
    $path=(Resolve-Path -LiteralPath $Exe).Path
    node --conditions=import tools/daily.mjs $EngineWorkspace --check
    if($LASTEXITCODE){throw 'HYA mismatch'}
    $result=& $path --daily-test | Out-String
    $result
    if($LASTEXITCODE -or !$result.Contains('PASS daily roles=2 actions=10 poses=24')){throw 'Incomplete daily preview'}
    $info=[Diagnostics.ProcessStartInfo]::new($path,'--interaction-test')
    $info.UseShellExecute=$false
    $info.WindowStyle='Hidden'
    $info.RedirectStandardOutput=$true
    $app=[Diagnostics.Process]::Start($info)
    try{
        $h=[IntPtr]::Zero
        for($i=0;$i -lt 100 -and !$app.HasExited;$i++){
            $app.Refresh()
            $h=$app.MainWindowHandle
            if([PetPractice]::Own($h,$app.Id) -and [PetPractice]::Read($h,$app.Id).Contains('(Pet QA)')){break}
            Start-Sleep -Milliseconds 80
        }
        if($i -ge 100 -or $app.HasExited){throw 'No isolated window'}
        Start-Sleep -Milliseconds 700
        if(!('PetDailyBounds' -as [type])){
            Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class PetDailyBounds {
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
}
"@
        }
        $size=[int](256*[PetDailyBounds]::GetDpiForWindow($h)/96)
        function Send-PetDailyPointer([int]$msg,[double]$x,[double]$y){
            $pt=([int]($size*$x)) -bor ([int]($size*$y) -shl 16)
            if($app.HasExited -or ![PetPractice]::Own($h,$app.Id) -or
              ![PetPractice]::PostMessageW($h,$msg,[int]($msg -eq 513),$pt)){throw 'Pointer event failed'}
        }
        foreach($op in 513,514){Send-PetDailyPointer $op 0.50 0.26}
        Start-Sleep -Milliseconds 450
        foreach($op in 513,514){Send-PetDailyPointer $op 0.50 0.62}
        Start-Sleep -Milliseconds 200
        foreach($x in 0.37,0.62,0.38){Send-PetDailyPointer 512 $x 0.26;Start-Sleep -Milliseconds 90}
        Start-Sleep -Milliseconds 450
        Send-PetDailyPointer 16 0 0
        if(!$app.WaitForExit(5000)){throw 'No exit'}
        $events=$app.StandardOutput.ReadToEnd()
        $events
        if($app.ExitCode -or $events -notmatch '(?s)gesture=pat.*presented=pat.*gesture=wave.*gesture=stroke.*presented=pat'){
            throw 'Missing native gesture'
        }
        'PASS tap, body wave and stroke'
    }finally{
        if(!$app.HasExited){$app.Kill();$app.WaitForExit()}
        $app.Dispose()
    }
    & $path --lifecycle-test | Out-String
    if($LASTEXITCODE){throw 'Lifecycle failed'}
} finally { Pop-Location }
