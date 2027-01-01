param([string]$Exe = "$PSScriptRoot\..\target\release\haiyue-pet.exe",[switch]$Daily,[switch]$Speech)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class TestSurface {
 [DllImport("user32.dll")] public static extern bool SetThreadDpiAwarenessContext(IntPtr value);
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w, int n);
}
"@
[void][TestSurface]::SetThreadDpiAwarenessContext([IntPtr](-4))
$folder = Join-Path $PSScriptRoot '..\evidence\local'
New-Item -ItemType Directory -Force -Path $folder | Out-Null
$area = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
# Back the test window with our own solid surface so evidence contains no other app.
$form = [System.Windows.Forms.Form]::new()
$form.FormBorderStyle = 'None'
$form.StartPosition = 'Manual'
$form.Bounds = [System.Drawing.Rectangle]::new(($area.Right-620),($area.Bottom-600),620,600)
if($Speech){ $form.Bounds=[System.Drawing.Rectangle]::new(($area.Right-720),($area.Bottom-710),720,710) }
$form.BackColor = [System.Drawing.Color]::FromArgb(190,227,229)
$form.TopMost = $true
try {
    [void][TestSurface]::ShowWindow($form.Handle,4)
    $form.Refresh()
    $proc = [System.Diagnostics.Process]::new()
    $proc.StartInfo.FileName = (Resolve-Path $Exe).Path
    $proc.StartInfo.Arguments = if($Speech){'--speech-test'}elseif($Daily){'--daily-test'}else{'--smoke'}
    $proc.StartInfo.UseShellExecute = $false
    $proc.StartInfo.CreateNoWindow = $true
    $proc.StartInfo.RedirectStandardOutput = $true
    $proc.StartInfo.RedirectStandardError = $true
    [void]$proc.Start()
    $line = $proc.StandardOutput.ReadLine()
    Write-Output $line
    if ($line -notmatch 'window (-?\d+) (-?\d+) (\d+) (\d+)') { throw $proc.StandardError.ReadToEnd() }
    $rect = [System.Drawing.Rectangle]::new([int]$Matches[1],[int]$Matches[2],[int]$Matches[3],[int]$Matches[4])
    if($Speech){$rect=[System.Drawing.Rectangle]::new(($rect.Left-82),($area.Bottom-628),420,628)}
    if (!$form.Bounds.Contains($rect)) {throw 'Pet window is outside test area'}
    $times=if($Speech){[ordered]@{'speech-wait'=850;'speech-reply'=2730;'speech-done'=4580}}elseif($Daily){
        [ordered]@{'whale-think'=650;'whale-play'=3070;'whale-sleep'=5600;'whale-eat'=8700;'whale-pat'=10900;
                   'maple-think'=11900;'maple-play'=14400;'maple-sleep'=17100;'maple-eat'=20100;'maple-pat'=22280}
    }else{[ordered]@{wave=520;idle=2070}}
    $begin=[DateTime]::UtcNow
    foreach($stage in $times.Keys){
        $until = $begin.AddMilliseconds($times[$stage])
        while ([DateTime]::UtcNow -lt $until) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 12 }
        $image = [System.Drawing.Bitmap]::new($rect.Width,$rect.Height)
        $g = [System.Drawing.Graphics]::FromImage($image)
        try {
            $g.CopyFromScreen($rect.Location,[System.Drawing.Point]::Empty,$rect.Size)
            if ($image.GetPixel(4,4).ToArgb() -ne $form.BackColor.ToArgb()) {throw 'Unexpected background'}
            if (!$Speech -and $image.GetPixel([int]($rect.Width/2),[int]($rect.Height/2)).ToArgb() -eq $form.BackColor.ToArgb()) {throw 'Empty render'}
            $image.Save((Join-Path $folder "$stage.png"),[System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $g.Dispose(); $image.Dispose() }
    }
    while (!$proc.HasExited) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 30 }
    Write-Output $proc.StandardOutput.ReadToEnd()
    if ($proc.ExitCode -ne 0) { throw $proc.StandardError.ReadToEnd() }
} finally { $form.Dispose() }
