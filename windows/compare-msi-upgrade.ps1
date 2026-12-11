# Run on a disposable, English-language Windows runner. Packages must be local.
param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][string]$Inventory,
    [Parameter(Mandatory)][string]$Results,
    [int]$Pairs = 3
)
$ErrorActionPreference = 'Stop'
$runtime = Join-Path $env:ProgramFiles 'V2DPI Network'
$data = Join-Path $env:LOCALAPPDATA 'V2DPI'
$link = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'V2DPI.lnk'
if ((Test-Path $runtime) -or (Test-Path $data) -or (Test-Path $link) -or
    (Get-Service V2DPINetwork -ErrorAction SilentlyContinue) -or (Test-Path $Results)) {
    throw 'The benchmark needs a clean runner and a new results directory.'
}
$Baseline = (Resolve-Path $Baseline).Path
$Target = (Resolve-Path $Target).Path
$files = (Get-Content $Inventory -Raw | ConvertFrom-Json).PSObject.Properties
[void][IO.Directory]::CreateDirectory($Results)
$Results = (Resolve-Path $Results).Path
$control = Join-Path $Results 'control.msi'
# Identical cabinet, ProductCode and target files. Only the upgrade schedule
# differs. A modified MSI database must have its own PackageCode.
function New-Control {
    Copy-Item $Target $control
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.OpenDatabase($control, 1)
    foreach ($sql in @(
        "DELETE FROM InstallExecuteSequence WHERE Action='InstallExecute'",
        "UPDATE InstallExecuteSequence SET Sequence=1501 WHERE Action='RemoveExistingProducts'"
    )) {
        $view = $db.OpenView($sql)
        $view.Execute()
        $view.Close()
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
    }
    $summary = $db.SummaryInformation(1)
    $summary.Property(9) = [guid]::NewGuid().ToString('B').ToUpperInvariant()
    $summary.Persist()
    $db.Commit()
    foreach ($object in $summary,$db,$installer) {
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($object)
    }
}
function Invoke-Installer($action, $package, $log) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $arguments = "$action ""$package"" /qn /norestart /l*v ""$log"""
    $child = Start-Process "$env:SystemRoot\System32\msiexec.exe" -ArgumentList $arguments -PassThru
    $child.WaitForExit()
    $timer.Stop()
    if ($child.ExitCode) { throw "msiexec returned $($child.ExitCode). See $log" }
    $timer.Elapsed.TotalSeconds
}
New-Control
[void][IO.Directory]::CreateDirectory($data)
$sentinel = Join-Path $data 'migration-test.txt'
[IO.File]::WriteAllText($sentinel, 'preserve')
$rows = @()
try {
    for ($i = 1; $i -le $Pairs; $i++) {
        $order = if ($i % 2) { 'control','candidate' } else { 'candidate','control' }
        foreach ($mode in $order) {
            $prefix = Join-Path $Results "$i-$mode"
            $null = Invoke-Installer '/i' $Baseline "$prefix-base.log"
            $installed = $Baseline
            try {
                $unchanged = foreach ($engine in 'sing-box.exe','xray.exe') {
                    $relative = "network\$engine"
                    $expected = $files | Where-Object Name -eq $relative
                    if ((Get-FileHash (Join-Path $runtime $relative)).Hash -eq $expected.Value) { $engine }
                }
                $package = if ($mode -eq 'control') { $control } else { $Target }
                $seconds = Invoke-Installer '/i' $package "$prefix.log"
                $installed = $package
                foreach ($file in $files) {
                    if ((Get-FileHash (Join-Path $runtime $file.Name)).Hash -ne $file.Value) {
                        throw "Incorrect target payload: $($file.Name)"
                    }
                }
                if ([IO.File]::ReadAllText($sentinel) -ne 'preserve') { throw 'User data changed.' }
                $log = Get-Content "$prefix.log" -Raw
                foreach ($engine in $unchanged) {
                    $name = [regex]::Escape($engine)
                    $deleted = $log -match "Executing op: FileRemove\([^\r\n]*FileName=$name,"
                    if ($mode -eq 'control') {
                        if (!$deleted -or $log -notmatch "File: [^\r\n]*\\$name;\s*To be installed;") {
                            throw "Control did not reinstall $engine"
                        }
                    } elseif ($deleted -or $log -notmatch "File: [^\r\n]*\\$name;\s*Won't Overwrite;" -or
                        $log -match "File: [^\r\n]*\\$name;\s*To be installed;") {
                        throw "Cannot confirm preservation of $engine"
                    }
                }
                $rows += [pscustomobject]@{ Run = $i; Mode = $mode; Seconds = $seconds; Bytes = (Get-Item $package).Length }
            } finally { $null = Invoke-Installer '/x' $installed "$prefix-remove.log" }
            if ((Test-Path $runtime) -or (Test-Path $link) -or (Get-Service V2DPINetwork -ErrorAction SilentlyContinue)) {
                throw 'Uninstall left machine resources.'
            }
        }
    }
    $rows | Export-Csv (Join-Path $Results 'runs.csv') -NoTypeInformation
    foreach ($mode in 'control','candidate') {
        $times = @($rows | Where-Object Mode -eq $mode | Sort-Object Seconds | ForEach-Object Seconds)
        $middle = [int][Math]::Floor($times.Count / 2)
        $median = ($times[$middle] + $times[[int][Math]::Floor(($times.Count - 1) / 2)]) / 2
        $message = "$mode MSI median over $Pairs runs = $($median.ToString('F3')) s"
        Write-Host $message
        if ($env:GITHUB_STEP_SUMMARY) { Add-Content $env:GITHUB_STEP_SUMMARY "- $message" }
    }
} finally {
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($data)
}
