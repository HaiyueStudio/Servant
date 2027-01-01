$ErrorActionPreference = 'Stop'
$utf8 = [Text.UTF8Encoding]::new($false)
$pins = @()
foreach ($item in @('source.codex','source.studio','example.review')) {
    $demo = $item -eq 'example.review'
    $bin = if ($demo) { 'example-feed' } else { 'work-source' }
    $name = if ($demo) { 'example-feed.exe' } else { $item.Replace('.','-')+'.exe' }
    $dir = (New-Item -ItemType Directory -Force -Path "dist\sources\$item").FullName
    $exe = Join-Path $dir $name
    Copy-Item -LiteralPath "target\release\$bin.exe" -Destination $exe -Force
    $manifest = & $exe --describe
    if ($LASTEXITCODE -ne 0 -or ($manifest|ConvertFrom-Json).id -ne $item) {throw "Bad manifest $item"}
    [IO.File]::WriteAllText((Join-Path $dir 'plugin.json'),$manifest,$utf8)
    if (!$demo) { $pins += "$item $((Get-FileHash $exe).Hash.ToLowerInvariant())" }
}
[IO.File]::WriteAllText((Join-Path (Resolve-Path src).Path 'feed-pins.txt'),($pins -join [Environment]::NewLine),$utf8)
