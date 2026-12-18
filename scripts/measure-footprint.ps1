<#
.SYNOPSIS
  Measures the research R2 footprint budgets for a running or launched executable.
.DESCRIPTION
  Launches Exe with Arguments, waits for its main window, then after IdleSeconds measures
  private working set, CPU over a 60 s window (or SampleSeconds), and the process tree.
  Child processes whose names match -ExcludeChildren (language servers) are reported
  separately and not counted against the IDE budget.
#>
param(
    [Parameter(Mandatory)] [string]$Exe,
    [string[]]$Arguments = @(),
    [int]$IdleSeconds = 30,
    [int]$SampleSeconds = 60,
    [string[]]$ExcludeChildren = @('Microsoft.CodeAnalysis.LanguageServer', 'dotnet', 'tsgo', 'node', 'git', 'conhost'),
    # Research R2 (amended 2026-12-17): idle shell <= 70 MB; pass 100 when a 10K-line file is open.
    [double]$MaxPrivateMB = 70,
    [double]$MaxColdStartMs = 1200
)
$ErrorActionPreference = 'Stop'

$sw = [Diagnostics.Stopwatch]::StartNew()
$proc = Start-Process -FilePath $Exe -ArgumentList $Arguments -PassThru
while ($proc.MainWindowHandle -eq 0 -and $sw.Elapsed.TotalSeconds -lt 30) {
    Start-Sleep -Milliseconds 20; $proc.Refresh()
}
$coldStart = $sw.Elapsed.TotalMilliseconds
if ($proc.MainWindowHandle -eq 0) { throw 'No main window within 30 s' }

Start-Sleep -Seconds $IdleSeconds

function Get-Tree([int]$rootId) {
    $all = Get-CimInstance Win32_Process
    $ids = [System.Collections.Generic.List[int]]::new(); $ids.Add($rootId)
    for ($i = 0; $i -lt $ids.Count; $i++) {
        $all | Where-Object ParentProcessId -eq $ids[$i] | ForEach-Object { $ids.Add([int]$_.ProcessId) }
    }
    $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
}

$tree = Get-Tree $proc.Id
$ide = $tree | Where-Object { $ExcludeChildren -notcontains $_.ProcessName }
$servers = $tree | Where-Object { $ExcludeChildren -contains $_.ProcessName }

$cpuStart = ($ide | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
Start-Sleep -Seconds $SampleSeconds
$ide | ForEach-Object { $_.Refresh() }
$cpuEnd = ($ide | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
$cpuPct = 100.0 * ($cpuEnd - $cpuStart) / ($SampleSeconds * 1000.0 * [Environment]::ProcessorCount)

$ide | ForEach-Object { $_.Refresh() }
$privateMb = (($ide | Measure-Object PrivateMemorySize64 -Sum).Sum) / 1MB
$wsMb = (($ide | Measure-Object WorkingSet64 -Sum).Sum) / 1MB

[pscustomobject]@{
    ColdStartMs            = [math]::Round($coldStart)
    IdeProcessCount        = @($ide).Count
    IdePrivateBytesMB      = [math]::Round($privateMb, 1)
    IdeWorkingSetMB        = [math]::Round($wsMb, 1)
    IdeCpuPercent          = [math]::Round($cpuPct, 2)
    LanguageServers        = ($servers | ForEach-Object { '{0} {1:N0} MB' -f $_.ProcessName, ($_.PrivateMemorySize64 / 1MB) }) -join '; '
    BudgetPass             = ($privateMb -le $MaxPrivateMB -and $cpuPct -le 0.5 -and @($ide).Count -eq 1 -and $coldStart -le $MaxColdStartMs)
}

Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
