param([Parameter(Mandatory)][string]$StudioWorkspace,[switch]$Triple)
$ErrorActionPreference='Stop'
$before = @{}
foreach($name in 'PET_STUDIO_ROOT','PET_LIVE_TRIPLE','RUSTUP_HOME','CARGO_HOME','Path') {
    $before[$name]=[Environment]::GetEnvironmentVariable($name,'Process')
}
$env:PET_STUDIO_ROOT=(Resolve-Path $StudioWorkspace).Path
$env:PET_LIVE_TRIPLE=if($Triple){'1'}else{'0'}
Push-Location (Join-Path $PSScriptRoot '..')
try {
  if (Test-Path '.tools\cargo\bin\cargo.exe') {
    $env:CARGO_HOME=Join-Path $PWD '.tools\cargo'
    $env:RUSTUP_HOME=Join-Path $PWD '.tools\rustup'
    $env:Path="$env:CARGO_HOME\bin;$env:Path"
  }
  cargo test --release --locked --offline studio_live -- --ignored --nocapture
  if ($LASTEXITCODE -ne 0) {throw 'AIStudio live check failed'}
} finally {
  Pop-Location
  foreach($name in $before.Keys) { [Environment]::SetEnvironmentVariable($name,$before[$name],'Process') }
}
