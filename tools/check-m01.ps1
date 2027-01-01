param([switch]$Soak,[switch]$AppServer,[string]$AuthoringWorkspace)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    & .\tools\build.ps1 -Check -OutputName 'HaiyuePet-QA.exe'
    $bin=(Resolve-Path dist\HaiyuePet-QA.exe).Path
    $runDir = Join-Path $PSScriptRoot ("..\evidence\local\m01-" + (Get-Date -Format yyyyMMdd-HHmmss))
    New-Item -ItemType Directory -Path $runDir -Force | Out-Null
    $specs = @(
        ,@('--smoke', 'atlas_mask=111111 memory_panel=ok corner_passthrough=true body_hit=true focus_unchanged=true')
        ,@('--lifecycle-test','PASS simulated lock/suspend, 10 DPI roundtrips and monitor removal.')
    )
    foreach ($spec in $specs) {
        $info=[Diagnostics.ProcessStartInfo]::new($bin,$spec[0])
        $info.UseShellExecute=$false
        $info.RedirectStandardOutput=$true
        $info.RedirectStandardError=$true
        $p=[Diagnostics.Process]::Start($info)
        try {
            if (!$p.WaitForExit(20000)) { [void]$p.CloseMainWindow(); throw "Timeout $($spec[0])" }
            $out=$p.StandardOutput.ReadToEnd()
            $out | Tee-Object -FilePath (Join-Path $runDir ($spec[0].TrimStart('-')+'.txt'))
            if ($p.ExitCode -ne 0 -or !$out.Contains($spec[1])) { throw "Failed $($spec[0]) $($p.StandardError.ReadToEnd())" }
            if ($spec[0] -eq '--lifecycle-test' -and $out -notmatch 'pause_mask=2\s+pause_mask=3\s+pause_mask=2\s+pause_mask=0') {throw 'Unexpected lock/resume order'}
        } finally { $p.Dispose() }
    }
    if ($AuthoringWorkspace) {
        node --conditions=import tools/author.mjs $AuthoringWorkspace --check
        if ($LASTEXITCODE -ne 0) { throw 'HYA reproduction mismatch' }
    }
    if ($AppServer) {
        node tools/codex-probe.mjs
        if ($LASTEXITCODE -ne 0) { throw 'App Server probe failed' }
    }
    if ($Soak) { & .\tools\soak.ps1 -Exe $bin }
} finally { Pop-Location }
