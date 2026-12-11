# Run on a disposable, English-language Windows runner. Packages must be local.
param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][string]$Inventory,
    [Parameter(Mandatory)][string]$Results,
    [string]$Delta,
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
$targetHash = (Get-FileHash $Target).Hash
$controlHash = (Get-FileHash $control).Hash
if ($Delta) {
    $deltaHash = (Get-FileHash $Delta).Hash
    $baselineHash = (Get-FileHash $Baseline).Hash
    if ((Split-Path $Delta -Leaf) -ne "V2DPI-windows-from-$baselineHash.delta") { throw 'Incorrect delta baseline' }
    Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public static class V2DpiPatch {
    [DllImport("msdelta.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    public static extern bool ApplyDeltaW(long flags, string source, string patch, string output);
}
'@
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.OpenDatabase($Baseline, 0)
    $view = $db.OpenView("SELECT Value FROM Property WHERE Property='ProductCode'")
    $view.Execute()
    $baseProduct = $view.Fetch().StringData(1)
    $view.Close()
}
[void][IO.Directory]::CreateDirectory($data)
$sentinel = Join-Path $data 'migration-test.txt'
[IO.File]::WriteAllText($sentinel, 'preserve')
$rows = @()
$modes = if ($Delta) { 'control','candidate','full' } else { 'control','full' }
try {
    for ($i = 1; $i -le $Pairs; $i++) {
        # Rotate all modes, including the compact and full forms of the exact
        # same optimized target MSI, across warm/cold positions.
        $order = for ($j = 0; $j -lt $modes.Count; $j++) { $modes[($i - 1 + $j) % $modes.Count] }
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
                $bytes = (Get-Item $package).Length
                $compact = $Delta -and $mode -eq 'candidate'
                if ($compact) {
                    $cache = $installer.ProductInfo($baseProduct, 'LocalPackage')
                    if ((Get-FileHash $cache).Hash -ne $baselineHash) { throw 'Installed MSI cache differs from release' }
                }
                $elapsed = [Diagnostics.Stopwatch]::StartNew()
                if ($compact) {
                    $package = Join-Path $Results 'restored.msi'
                    # Download verification followed by verification under a read lock.
                    if ((Get-FileHash $Delta).Hash -ne $deltaHash) { throw 'Incorrect download' }
                    if ((Get-FileHash $Delta).Hash -ne $deltaHash) { throw 'Invalid delta' }
                    if (![V2DpiPatch]::ApplyDeltaW(0, $cache, $Delta, $package)) {
                        throw "ApplyDeltaW failed with $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
                    }
                    if ((Get-FileHash $package).Hash -ne $targetHash) { throw 'Incorrect restored MSI' }
                    $bytes = (Get-Item $Delta).Length
                } else {
                    $downloadHash = if ($mode -eq 'control') { $controlHash } else { $targetHash }
                    if ((Get-FileHash $package).Hash -ne $downloadHash) { throw 'Incorrect download' }
                }
                $expectedHash = if ($mode -eq 'control') { $controlHash } else { $targetHash }
                if ((Get-FileHash $package).Hash -ne $expectedHash) { throw 'Incorrect installer hash' }
                $seconds = Invoke-Installer '/i' $package "$prefix.log"
                $elapsed.Stop()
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
                $rows += [pscustomobject]@{ Run = $i; Mode = $mode; Seconds = $seconds; AfterDownload = $elapsed.Elapsed.TotalSeconds; Bytes = $bytes }
            } finally { $null = Invoke-Installer '/x' $installed "$prefix-remove.log" }
            if ($compact) { [IO.File]::Delete($package) }
            if ((Test-Path $runtime) -or (Test-Path $link) -or (Get-Service V2DPINetwork -ErrorAction SilentlyContinue)) {
                throw 'Uninstall left machine resources.'
            }
        }
    }
    $rows | Export-Csv (Join-Path $Results 'runs.csv') -NoTypeInformation
    foreach ($mode in $modes) {
        $runs = @($rows | Where-Object Mode -eq $mode)
        foreach ($metric in 'Seconds','AfterDownload') {
            $times = @($runs.$metric | Sort-Object)
            $low = [int][Math]::Floor(($times.Count - 1) / 2)
            $high = [int][Math]::Floor($times.Count / 2)
            $median = ($times[$low] + $times[$high]) / 2
            $message = "$mode $metric median over $Pairs runs = $($median.ToString('F3')) s ($($runs[0].Bytes) bytes)"
            Write-Host $message
            if ($env:GITHUB_STEP_SUMMARY) { Add-Content $env:GITHUB_STEP_SUMMARY "- $message" }
        }
    }
} finally {
    [IO.File]::Delete($sentinel)
    [IO.Directory]::Delete($data)
}
