param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Repository,
    [Parameter(Mandatory)][string]$Previous,
    [Parameter(Mandatory)][string]$Digest
)
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot\.."
function Invoke-Checked {
    param($program)
    & $program @args
    if ($LASTEXITCODE -ne 0) { throw "$program failed with exit code $LASTEXITCODE" }
}
$env:V2DPI_VERSION = $Version
$env:V2DPI_RELEASE_REPOSITORY = $Repository
$env:RUSTUP_TOOLCHAIN = 'stable'
$env:DOTNET_ROLL_FORWARD = 'Major'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\.dotnet\tools;$env:PATH"
$env:V2DPI_PREVIOUS_MSI = Join-Path $PWD '.build\previous.msi'
[void][IO.Directory]::CreateDirectory((Join-Path $PWD '.build'))
if (!(Test-Path $env:V2DPI_PREVIOUS_MSI) -or (Get-FileHash $env:V2DPI_PREVIOUS_MSI).Hash -ne $Digest) {
    Invoke-Checked curl.exe -fsSL --retry 2 --max-time 300 -o $env:V2DPI_PREVIOUS_MSI "https://github.com/$Repository/releases/download/$Previous/V2DPI-windows-x64.msi"
}
if ((Get-FileHash $env:V2DPI_PREVIOUS_MSI).Hash -ne $Digest) { throw 'Previous MSI digest mismatch' }
Invoke-Checked python windows/build-engine.py --cache-name
Invoke-Checked wix --version
Invoke-Checked npm.cmd ci --prefix desktop
Push-Location dns
try { Invoke-Checked go test ./... } finally { Pop-Location }
Invoke-Checked cargo test --locked -p v2dpi-windows-app -p v2dpi-windows-network -p zapret-core -p v2dpi-update -p v2dpi-profile -p v2dpi-finder
Invoke-Checked node windows/build.mjs
