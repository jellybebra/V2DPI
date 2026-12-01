$ErrorActionPreference = 'Stop'
$dist = Join-Path $PSScriptRoot '..\dist\windows'
$msi = (Resolve-Path (Join-Path $dist 'V2DPI-network-x64.msi')).Path
$archive = (Resolve-Path (Join-Path $dist 'V2DPI-windows-x64.zip')).Path
$stage = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$runtime = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'V2DPI Network'
if (Test-Path -LiteralPath $runtime) { throw 'The worker install test requires a clean runner.' }
function Invoke-Msi([string]$action) {
    $process = Start-Process "$env:SystemRoot\System32\msiexec.exe" -ArgumentList "$action `"$msi`" /qn /norestart" -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Windows Installer returned $($process.ExitCode)." }
}
[void][IO.Directory]::CreateDirectory($stage)
try {
    Invoke-Msi '/i'
    try {
        & "$env:SystemRoot\System32\tar.exe" -xf $archive -C $stage
        if ($LASTEXITCODE -ne 0) { throw 'Cannot extract the portable package.' }
        $portable = Join-Path $stage 'V2DPI'
        $protectedFile = Join-Path $runtime 'V2DPI-worker.exe'
        if ((Get-FileHash $protectedFile).Hash -ne (Get-FileHash (Join-Path $portable 'V2DPI.exe')).Hash) {
            throw 'The installed worker differs from the client.'
        }
        $network = Join-Path $portable 'network'
        foreach ($file in Get-ChildItem -LiteralPath $network -Recurse -File) {
            $relative = [IO.Path]::GetRelativePath($portable, $file.FullName)
            if ((Get-FileHash $file.FullName).Hash -ne (Get-FileHash (Join-Path $runtime $relative)).Hash) {
                throw "Unexpected runtime file contents: $relative"
            }
        }
        $writes = [Security.AccessControl.FileSystemRights]'Write, Delete, DeleteSubdirectoriesAndFiles, ChangePermissions, TakeOwnership'
        foreach ($item in @((Get-Item $runtime)) + @(Get-ChildItem $runtime -Force -Recurse)) {
            $acl = Get-Acl -LiteralPath $item.FullName
            foreach ($ace in $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])) {
                if ($ace.AccessControlType -eq 'Allow' -and ($ace.FileSystemRights -band $writes) -and
                    $ace.IdentityReference.Value -notin @('S-1-5-18','S-1-5-32-544')) {
                    throw "Writable machine runtime: $($item.FullName) ($($ace.IdentityReference))"
                }
            }
        }
    } finally { Invoke-Msi '/x' }
} finally { [IO.Directory]::Delete($stage, $true) }
