#requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^m08-[a-z0-9-]{1,48}$')][string]$Run,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ReviewHash,
    [switch]$Apply,[string]$StudioWorkspace,[switch]$SkipInteractive
)
$ErrorActionPreference='Stop'
$project=(Resolve-Path "$PSScriptRoot\..").Path
. "$PSScriptRoot\idle-lab.ps1"
$folder=Join-Path $project "target\$Run"
Push-Location $project
try{
    $review=Get-PetReview $folder
    if($review.reviewHash -ne $ReviewHash){throw 'Unexpected review digest'}
    if($Apply){
        $destination=Join-Path $project 'src\redraw.rs'
        $current=(Get-FileHash $destination).Hash
        $approved=(Get-FileHash "$folder\candidate\src\redraw.rs").Hash
        if($current -ne $approved){
            if($current -ne (Get-FileHash "$folder\base\src\redraw.rs").Hash){throw 'Local edits present'}
            $temp="$destination.$([guid]::NewGuid().ToString('N')).new"
            [IO.File]::Copy("$folder\candidate\src\redraw.rs",$temp)
            if((Get-FileHash $temp).Hash -ne $approved){throw 'Changed candidate'}
            [IO.File]::Move($temp,$destination,$true)
        }
    }
    Assert-PetInputs $folder -Merged
    & .\tools\check-idle-gates.ps1
    # Build from the reviewed project tree. Never copy the benchmark program into dist.
    & .\tools\check-m07.ps1 -OutputName 'HaiyuePet-M08.exe' -StudioWorkspace $StudioWorkspace -SkipInteractive:$SkipInteractive
    $exe=(Resolve-Path 'dist\HaiyuePet-M08.exe').Path
    $probe=& $exe --lifecycle-test|Out-String
    if($LASTEXITCODE -or !$probe.Contains('PASS simulated lock/suspend, 10 DPI roundtrips and monitor removal.')){throw 'Wake regression'}
    $probe
    Assert-PetInputs $folder -Merged
    if((Get-PetReview $folder).reviewHash -ne $ReviewHash){throw 'Review changed during build'}
    # Record the version returned by the reviewed binary in a clean profile.
    $probe=[Diagnostics.ProcessStartInfo]::new($exe,'--update-probe')
    $probe.UseShellExecute=$false
    $probe.RedirectStandardOutput=$true
    $probe.Environment['LOCALAPPDATA']=Join-Path $folder 'probe'
    $running=[Diagnostics.Process]::Start($probe)
    try{
        $output=$running.StandardOutput.ReadToEndAsync()
        if(!$running.WaitForExit(15000) -or $running.ExitCode -or ($output.Result.Trim() -split '\r?\n')[-1] -cnotmatch '^READY (\d+\.\d+\.\d+)$'){throw 'Missing binary version receipt'}
        $version=$Matches[1]
    }finally{
        if(!$running.HasExited){$running.Kill();$running.WaitForExit()}
        $running.Dispose()
    }
    [ordered]@{reviewHash=$ReviewHash;version=$version;sha256=(Get-FileHash $exe).Hash;nativeForm=(!$SkipInteractive)}|ConvertTo-Json|Set-Content "$folder\build.json"
    Get-Content "$folder\build.json"
}finally{Pop-Location}
