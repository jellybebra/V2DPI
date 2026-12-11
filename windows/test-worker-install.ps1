param([switch]$CompareMsiUpgrade)

$ErrorActionPreference = 'Stop'
$dist = Join-Path $PSScriptRoot '..\dist\windows'
$msiName = 'V2DPI-windows-x64.msi'
$msi = (Resolve-Path (Join-Path $dist $msiName)).Path
$archive = (Resolve-Path (Join-Path $dist 'V2DPI-windows-x64.zip')).Path
$inventory = Get-Content (Join-Path $PSScriptRoot '..\.build\windows\installed-files.json') -Raw | ConvertFrom-Json -AsHashtable
$stage = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$runtime = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'V2DPI Network'
$app = Join-Path $runtime 'V2DPI.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'V2DPI.lnk'
$data = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'V2DPI'
$runKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
if ((Test-Path $runtime) -or (Test-Path $data) -or (Test-Path $shortcut) -or $null -ne $runKey.GetValue('V2DPI')) {
    throw 'The Windows installation tests require a clean runner.'
}
function Invoke-Msi($action, $path, [string]$transition) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-Process "$env:SystemRoot\System32\msiexec.exe" -ArgumentList "$action `"$path`" /qn /norestart" -Wait -PassThru
    $timer.Stop()
    if ($process.ExitCode -ne 0) { throw "Windows Installer returned $($process.ExitCode)." }
    if ($transition) {
        $message = "Windows Installer $transition took $($timer.Elapsed.TotalSeconds.ToString('F2')) s."
        Write-Host $message
        if ($env:GITHUB_STEP_SUMMARY) { Add-Content $env:GITHUB_STEP_SUMMARY "- $message" }
    }
    if ($action -eq '/x' -and (Get-Service V2DPINetwork -ErrorAction SilentlyContinue)) {
        throw 'The V2DPI network service survived uninstall.'
    }
}
function Expand-Package($path, $dest) {
    [void][IO.Directory]::CreateDirectory($dest)
    & "$env:SystemRoot\System32\tar.exe" -xf $path -C $dest
    if ($LASTEXITCODE -ne 0) { throw "Cannot extract $path." }
}
function Test-DependencyNotices {
    $docs = Join-Path $stage 'dependency-notices'
    Expand-Package (Join-Path $runtime 'licenses\dependencies.zip') $docs
    $index = Get-Content -LiteralPath (Join-Path $docs 'index.json') -Raw | ConvertFrom-Json
    if (!$index.Count) { throw 'Empty dependency index.' }
    foreach ($record in $index) {
        foreach ($notice in $record.notices) {
            if (!(Test-Path -LiteralPath (Join-Path $docs $notice) -PathType Leaf)) {
                throw "Missing dependency notice: $notice"
            }
        }
    }
}
function Test-Installation {
    $service = Get-CimInstance Win32_Service -Filter "Name='V2DPINetwork'"
    if (!$service -or $service.StartMode -ne 'Manual' -or $service.State -ne 'Stopped' -or
        $service.StartName -ne 'LocalSystem' -or $service.PathName -ne ('"' + $app + '" --network-service')) {
        throw 'Incorrect on-demand V2DPI network service registration.'
    }
    $sddl = (& sc.exe sdshow V2DPINetwork) -join ''
    $acl = [Security.AccessControl.RawSecurityDescriptor]::new($sddl.Trim())
    $interactive = @($acl.DiscretionaryAcl | Where-Object { $_.SecurityIdentifier.Value -eq 'S-1-5-4' })
    # SERVICE_START | SERVICE_QUERY_STATUS. Changing the service image stays privileged.
    if ($interactive.Count -ne 1 -or $interactive[0].AceType -ne 'AccessAllowed' -or $interactive[0].AccessMask -ne 0x14) {
        throw 'Incorrect V2DPI service permissions for interactive users.'
    }
    # Exercise two real service lifetimes without touching the runner's routes.
    # This process is not the installed GUI, so the worker must reject its PID.
    $controller = Get-Service V2DPINetwork
    try {
        foreach ($attempt in 1..2) {
            $controller.Start([string[]]@([string]$PID))
            $controller.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(20))
            $status = Get-CimInstance Win32_Service -Filter "Name='V2DPINetwork'"
            if ($status.ExitCode -ne 1067) { throw "Unexpected worker exit on attempt $attempt ($($status.ExitCode))." }
        }
    } finally { $controller.Dispose() }
    if (!(Test-Path -LiteralPath $shortcut)) { throw 'Start menu shortcut is missing.' }
    foreach ($relative in $inventory.Keys) {
        if ((Get-FileHash -LiteralPath (Join-Path $runtime $relative)).Hash -ne $inventory[$relative]) {
            throw "Unexpected installed file: $relative"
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
}
function Get-LegacyAsset($tag, $name, $sha256) {
    $path = Join-Path $stage "$tag-$name"
    $url = "https://github.com/jellybebra/V2DPI/releases/download/$tag/$name"
    & "$env:SystemRoot\System32\curl.exe" -fsSL --retry 2 --max-time 180 -o $path $url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash $path).Hash -ne $sha256) { throw "Invalid fixture: $tag/$name" }
    return $path
}
[void][IO.Directory]::CreateDirectory($stage)
try {
    Invoke-Msi '/i' $msi
    try {
        Test-Installation
        Test-DependencyNotices
        $candidateVersion = [version][IO.File]::ReadAllText((Join-Path $runtime 'version.txt'))
        $desktop = @(Get-ChildItem $dist -Filter 'V2DPI-windows-desktop-*.exe')
        if ($desktop.Count -ne 1 -or $desktop[0].Name -notmatch '^V2DPI-windows-desktop-[0-9a-f]{64}\.exe$' -or
            (Get-FileHash $desktop[0].FullName).Hash -ne (Get-FileHash (Join-Path $runtime 'v2dpi-desktop.exe')).Hash) {
            throw 'Invalid standalone desktop update.'
        }
        & node (Join-Path $PSScriptRoot 'test-management-window.mjs') $desktop[0].FullName $stage (Join-Path $dist 'screenshots')
        if ($LASTEXITCODE -ne 0) { throw 'Installed management window smoke test failed.' }
    } finally { Invoke-Msi '/x' $msi }

    if ($CompareMsiUpgrade -and $candidateVersion -gt [version]'0.1.45') {
        $baseline = $env:V2DPI_PREVIOUS_MSI
        if (!$baseline) {
            $baseline = Get-LegacyAsset 'v0.1.45' $msiName 'c0710e6cfb0d88c7e52cca0b80d720cd518b8044f2a2efbe20299becfbe7671d'
        }
        $delta = Get-ChildItem $dist -Filter 'V2DPI-windows-from-*.delta' | Select-Object -ExpandProperty FullName
        & (Join-Path $PSScriptRoot 'compare-msi-upgrade.ps1') -Baseline $baseline -Target $msi `
            -Inventory (Join-Path $PSScriptRoot '..\.build\windows\installed-files.json') `
            -Results (Join-Path $dist ('msi-comparison-' + [guid]::NewGuid())) -Delta $delta
    }

    [void][IO.Directory]::CreateDirectory($data)
    $sentinel = Join-Path $data 'migration-test.txt'
    [IO.File]::WriteAllText($sentinel, 'preserve')
    if ($candidateVersion -gt [version]'0.1.42') {
        # Time only msiexec. Both complete release packages are on disk before either upgrade.
        $old = Get-LegacyAsset 'v0.1.41' $msiName 'ecb640b385237dcb9bdc6d81066de78a084a43bc3483302937bc2f9de3b68c13'
        $previous = Get-LegacyAsset 'v0.1.42' $msiName '44e25e2167c03aba4046b7d4337d2db824b7aeb6d3672c2ddf0adc390d56c9fa'
        Invoke-Msi '/i' $old
        $installed = $old
        try {
            Invoke-Msi '/i' $previous '0.1.41 → 0.1.42'
            $installed = $previous
            if (!(Test-Path (Join-Path $runtime 'licenses\dependencies\index.json'))) {
                throw 'Expected separately installed dependency notices in the previous release.'
            }
            Invoke-Msi '/i' $msi "0.1.42 → $candidateVersion"
            $installed = $msi
            Test-Installation
            if (Test-Path (Join-Path $runtime 'licenses\dependencies')) {
                throw 'Old dependency files survived the upgrade.'
            }
            if ([IO.File]::ReadAllText($sentinel) -ne 'preserve') { throw 'User data changed.' }
        } finally { Invoke-Msi '/x' $installed }
    }
    foreach ($tag in @('v0.1.10', 'v0.1.12')) {
        $case = Join-Path $stage $tag
        $install = Join-Path $case 'V2DPI'
        $next = Join-Path $case 'update'
        if ($tag -eq 'v0.1.10') {
            # A portable client whose user never installed the old worker.
            $zipHash = '16770afe5907af6d2a24f9a38d373ef94447da320be4ca46610c8c653b6970d1'
        } else {
            $zipHash = 'fa02ee84e48df5299c6f04d297c5f97a6874cdde3dd0d932c69e272a95b27502'
            $oldMsi = Get-LegacyAsset $tag 'V2DPI-network-x64.msi' '1ff34f1e38a5d167c9b49d7b70e2f25b986c1fb78709a0f9763ccade24974d2a'
            Invoke-Msi '/i' $oldMsi
        }
        Expand-Package (Get-LegacyAsset $tag 'V2DPI-windows-x64.zip' $zipHash) $case
        Expand-Package $archive $next
        $runKey.SetValue('V2DPI', ('"' + (Join-Path $install 'V2DPI.exe') + '" --background'))
        # Exercise the actual swap/relaunch script embedded in the released client.
        $legacyScript = (git show "${tag}:windows/app/src/install-update.ps1") -join [Environment]::NewLine
        if ($LASTEXITCODE -ne 0) { throw "Missing $tag updater script" }
        $env:V2DPI_UPDATE_PARENT = '2147483000'
        $env:V2DPI_UPDATE_INSTALL = $install
        $env:V2DPI_UPDATE_STAGE = $next
        & ([scriptblock]::Create($legacyScript))
        $deadline = [DateTime]::UtcNow.AddMinutes(2)
        do {
            $gui = Get-Process -Name V2DPI -ErrorAction SilentlyContinue | Where-Object Path -eq $app
            if ($gui) { break }
            Start-Sleep -Milliseconds 250
        } while ([DateTime]::UtcNow -lt $deadline)
        if (!$gui) { throw "Migration from $tag did not launch the installed GUI." }
        # The hosted runner is elevated, so the GUI waits in its standard-user dialog.
        $gui | Stop-Process -Force
        try {
            Test-Installation
            if ($runKey.GetValue('V2DPI') -ne ('"' + $app + '" --background')) { throw 'Autostart still points to the portable folder.' }
            if ([IO.File]::ReadAllText($sentinel) -ne 'preserve') { throw 'User data changed.' }
            if (Test-Path (Join-Path $runtime 'V2DPI-worker.exe')) { throw 'The old worker was left installed.' }
        } finally { Invoke-Msi '/x' $msi }
    }
} finally {
    $runKey.DeleteValue('V2DPI', $false)
    $runKey.Dispose()
    if (Test-Path $data) { [IO.Directory]::Delete($data, $true) }
    [IO.Directory]::Delete($stage, $true)
}
