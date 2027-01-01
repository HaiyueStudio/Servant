$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
foreach ($role in 'whale','maple') {
    $directory=Join-Path $root "packs\$role\bow"
    $to=Join-Path $root "dist\packs\$role\bow"
    New-Item -ItemType Directory -Path $to -Force | Out-Null
    $names=if ($role -eq 'whale') { 'atlas.png','idle.hya','wave.hya' } else { 'maple.png','maple-idle.hya','maple-wave.hya' }
    foreach ($name in $names) { Copy-Item -LiteralPath (Join-Path $root "assets\$name") -Destination $to -Force }
    foreach ($name in 'pack.json','bow.hya') { Copy-Item -LiteralPath (Join-Path $directory $name) -Destination $to -Force }
}
