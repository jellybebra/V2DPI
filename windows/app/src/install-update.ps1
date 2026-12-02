$ErrorActionPreference = 'Stop'
$msi = $env:V2DPI_MSI
$expected = $env:V2DPI_MSI_HASH
$version = [version]$env:V2DPI_NEXT_VERSION
$parentId = $env:V2DPI_UPDATE_PARENT
$legacy = $env:V2DPI_LEGACY_EXE
$background = $env:V2DPI_BACKGROUND -eq '1'
$install = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'V2DPI Network'
$app = Join-Path $install 'V2DPI.exe'
$marker = Join-Path $install 'version.txt'
function Test-Installed {
    [IO.File]::Exists($app) -and [IO.File]::Exists($marker) -and ([version][IO.File]::ReadAllText($marker) -ge $version)
}
function Open-App([string]$path) {
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $path
    $info.WorkingDirectory = $install
    if ($background) { $info.Arguments = '--background' }
    $info.UseShellExecute = $false
    [void][Diagnostics.Process]::Start($info)
}
$stopped = $false
$reboot = $false
$failed = $false
try {
    if ($parentId) {
        $parent = Get-Process -Id ([int]$parentId) -ErrorAction SilentlyContinue
        if ($parent -and !$parent.WaitForExit(120000)) { throw 'V2DPI продолжает работу. Повторите обновление после отключения.' }
        $stopped = $true
    }
    if (!(Test-Installed)) {
        # Keep the verified package open without write or delete sharing through installation.
        $stream = [IO.File]::Open($msi, 'Open', 'Read', 'Read')
        try {
            $hash = [Security.Cryptography.SHA256]::Create()
            try { $actual = [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-','') }
            finally { $hash.Dispose() }
            if ($actual -ne $expected) { throw 'Контрольная сумма установщика V2DPI не совпадает.' }
            $info = New-Object Diagnostics.ProcessStartInfo
            $info.FileName = Join-Path ([Environment]::SystemDirectory) 'msiexec.exe'
            $info.WorkingDirectory = [Environment]::SystemDirectory
            $info.Arguments = '/i "' + $msi + '" /qb /norestart'
            $info.UseShellExecute = $false
            $process = [Diagnostics.Process]::Start($info)
            $process.WaitForExit()
            switch ($process.ExitCode) {
                0 {}
                1602 { throw 'Установка V2DPI отменена.' }
                3010 { $reboot = $true; throw 'Для завершения установки V2DPI перезагрузите Windows.' }
                default { throw "Windows Installer завершился с кодом $($process.ExitCode)." }
            }
        } finally { $stream.Dispose() }
        if (!(Test-Installed)) { throw 'Windows Installer не установил запрошенную версию V2DPI.' }
    }
    if ($legacy) {
        $run = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run', $true)
        if ($run) {
            try {
                if ($run.GetValue('V2DPI') -eq ('"' + $legacy + '" --background')) {
                    $run.SetValue('V2DPI', ('"' + $app + '" --background'))
                }
            } finally { $run.Dispose() }
        }
    }
    Open-App $app
} catch {
    $failed = $true
    $reason = $_.Exception.Message
    Add-Type -AssemblyName System.Windows.Forms
    [void][Windows.Forms.MessageBox]::Show($reason, 'V2DPI')
    if (!$reboot) {
        if ($stopped -and [IO.File]::Exists($app)) { Open-App $app }
        elseif ($legacy) {
            # Legacy MSIs installed the complete old GUI under its worker filename.
            # The old ZIP updater has already removed the portable copy at this point.
            $oldApp = Join-Path $install 'V2DPI-worker.exe'
            if ([IO.File]::Exists($oldApp)) { Open-App $oldApp }
        }
    }
} finally {
    # Only the updater owns its temporary MSI. Keep the legacy copy for retries.
    if ($parentId) {
        [IO.File]::Delete($msi)
        [IO.Directory]::Delete([IO.Path]::GetDirectoryName($msi))
    }
}
if ($failed) { exit 1 }
