$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$install = $env:V2DPI_UPDATE_INSTALL
$stage = $env:V2DPI_UPDATE_STAGE
$next = [IO.Path]::Combine($stage, 'V2DPI')
$previous = [IO.Path]::Combine($stage, 'previous')
$executable = [IO.Path]::Combine($install, 'V2DPI.exe')
function Test-Package([string]$root) {
    # Compare real files to the release inventory; preserve user files and edits.
    $reparse = [IO.FileAttributes]::ReparsePoint
    $entry = Get-Item -LiteralPath $root -Force
    if (-not $entry.PSIsContainer -or ($entry.Attributes -band $reparse)) { throw "Нужна отдельная папка V2DPI." }
    $manifest = Join-Path $root 'update-files.json'
    if ((Get-Item -LiteralPath $manifest -Force).Attributes -band $reparse) { throw "Недопустимый файл состава сборки." }
    $inventory = [IO.File]::ReadAllText($manifest) | ConvertFrom-Json
    if ($inventory.schema -ne 1) { throw "Неизвестный формат пакета." }
    $files = @{}
    $directories = @{}
    foreach ($property in $inventory.files.psobject.Properties) {
        $path = $property.Name
        $files[$path] = $property.Value
        for ($i = $path.LastIndexOf('/'); $i -gt 0; $i = $path.LastIndexOf('/')) {
            $path = $path.Substring(0,$i)
            $directories[$path] = $true
        }
    }
    if (!$files.ContainsKey('V2DPI.exe') -or !$files.ContainsKey('v2dpi-update.exe')) { throw "Неполный пакет V2DPI." }
    $pending = [Collections.Generic.Stack[string]]::new()
    # PowerShell expands 8.3 aliases in FullName (runner TEMP may use RUNNER~1).
    # Construct each relative path from its directory entries, independent of that spelling.
    $pending.Push('')
    while ($pending.Count) {
        $prefix = $pending.Pop()
        $dir = [IO.Path]::Combine($root, $prefix)
        foreach ($item in (Get-ChildItem -LiteralPath $dir -Force)) {
            $rel = if ($prefix) { $prefix + '/' + $item.Name } else { $item.Name }
            if ($item.Attributes -band $reparse) { throw "Пакет содержит ссылку: $rel" }
            if ($item.PSIsContainer) {
                if (!$directories.ContainsKey($rel)) { throw "В папке приложения есть дополнительные данные: $rel" }
                $pending.Push($rel)
            } elseif ($rel -ne 'update-files.json') {
                if (!$files.ContainsKey($rel)) { throw "В папке приложения есть дополнительный файл: $rel" }
                $hash = [Security.Cryptography.SHA256]::Create()
                $stream = [IO.File]::OpenRead($item.FullName)
                try { $digest = [BitConverter]::ToString($hash.ComputeHash($stream)).Replace('-','') }
                finally { $stream.Dispose(); $hash.Dispose() }
                if ($digest -ne $files[$rel]) {
                    throw "Файл приложения изменён: $rel"
                }
                $files.Remove($rel)
            }
        }
    }
    if ($files.Count) { throw "В папке приложения отсутствуют файлы сборки." }
}
function Start-App {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $executable
    $info.WorkingDirectory = $install
    $info.UseShellExecute = $false
    [void][Diagnostics.Process]::Start($info)
}
$swapped = $false
$stopped = $false
try {
    $parentProcess = Get-Process -Id ([int]$env:V2DPI_UPDATE_PARENT) -ErrorAction SilentlyContinue
    if ($parentProcess -and !$parentProcess.WaitForExit(120000)) { throw "V2DPI продолжает работу. Повторите обновление после отключения." }
    $stopped = $true
    foreach ($key in @('V2DPI_UPDATE_PARENT','V2DPI_UPDATE_STAGE','V2DPI_UPDATE_INSTALL')) {
        [Environment]::SetEnvironmentVariable($key, $null, 'Process')
    }
    Test-Package $next
    Test-Package $install
    # Rename and inspect the original at its backup path before removing any old file.
    [IO.Directory]::Move($install,$previous)
    Test-Package $previous
    [IO.Directory]::Move($next,$install)
    $swapped = $true
    Start-App
} catch {
    $reason = $_.Exception.Message
    try {
        if ($swapped) { [IO.Directory]::Move($install,$next) }
        if ([IO.Directory]::Exists($previous)) { [IO.Directory]::Move($previous,$install) }
        if ($stopped -and [IO.File]::Exists($executable)) { Start-App }
    } catch {
        $reason += [Environment]::NewLine + "Резервная копия: $previous"
    }
    # Keep a backup if rollback was interrupted.
    if (![IO.Directory]::Exists($previous)) { [IO.Directory]::Delete($stage,$true) }
    Add-Type -AssemblyName System.Windows.Forms
    [void][Windows.Forms.MessageBox]::Show($reason,'Обновление V2DPI')
    exit 1
}
[IO.Directory]::Delete($stage,$true)
