param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Repository,
    [Parameter(Mandatory, ParameterSetName='Local')][string]$Previous,
    [Parameter(Mandatory, ParameterSetName='Local')][string]$Digest,
    [Parameter(Mandatory, ParameterSetName='Hosted')][switch]$Hosted
)
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot\.."
function Invoke-Checked {
    $program = $args[0]
    $arguments = $args[1..($args.Length - 1)]
    & $program @arguments
    if ($LASTEXITCODE -ne 0) { throw "$program failed with exit code $LASTEXITCODE" }
}
$env:V2DPI_VERSION = $Version
$env:V2DPI_RELEASE_REPOSITORY = $Repository
$env:RUSTUP_TOOLCHAIN = 'stable'
$env:DOTNET_ROLL_FORWARD = 'Major'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\.dotnet\tools;$env:PATH"
[void][IO.Directory]::CreateDirectory((Join-Path $PWD '.build'))
if (!$Hosted) {
    $env:V2DPI_PREVIOUS_MSI = Join-Path $PWD '.build\previous.msi'
    if (!(Test-Path $env:V2DPI_PREVIOUS_MSI) -or (Get-FileHash $env:V2DPI_PREVIOUS_MSI).Hash -ne $Digest) {
        Invoke-Checked curl.exe -fsSL --retry 2 --max-time 300 -o $env:V2DPI_PREVIOUS_MSI "https://github.com/$Repository/releases/download/$Previous/V2DPI-windows-x64.msi"
    }
    if ((Get-FileHash $env:V2DPI_PREVIOUS_MSI).Hash -ne $Digest) { throw 'Previous MSI digest mismatch' }
}
Invoke-Checked python windows/build-engine.py --cache-name
# Use the same WiX as the hosted build without installing an SDK or a global tool.
$wix = Join-Path $PWD '.build\wix-4.0.6'
$package = "$wix.nupkg"
$sha = 'a94dd42ae1fb56b32da180e2173ceda4f0d10b4c8871c5ee59ecb502131a1eb6'
if (!(Test-Path $package) -or (Get-FileHash $package).Hash -ne $sha) {
    Invoke-Checked curl.exe -fsSL --retry 2 --max-time 180 -o $package https://api.nuget.org/v3-flatcontainer/wix/4.0.6/wix.4.0.6.nupkg
}
if ((Get-FileHash $package).Hash -ne $sha) { throw 'WiX digest mismatch' }
[void][IO.Directory]::CreateDirectory($wix)
Invoke-Checked tar.exe -xf $package -C $wix
$env:PATH = "$wix\tools\net6.0\any;$env:PATH"
Invoke-Checked wix --version
Invoke-Checked npm.cmd ci --prefix desktop
# In Actions the checks job runs these tests and the release workflow builds the delta.
if (!$Hosted) {
    Push-Location dns
    try { Invoke-Checked go test ./... } finally { Pop-Location }
    Invoke-Checked cargo test --locked -p v2dpi-windows-app -p v2dpi-windows-network -p zapret-core -p v2dpi-update -p v2dpi-profile -p v2dpi-finder
}
Invoke-Checked node windows/build.mjs
