<#
.SYNOPSIS
  Constitution Quality Gate 4: line coverage of changed Rust lines must be >= Minimum percent.
.DESCRIPTION
  Reads an LCOV file, finds lines added or changed in *.rs files under crates/ since BaseRef,
  and computes coverage over those lines that LCOV reports as instrumented. Lines LCOV does
  not list (comments, blank lines, declarations) are not counted.
#>
param(
    [Parameter(Mandatory)] [string]$Lcov,
    [string]$BaseRef = 'origin/main',
    [int]$Minimum = 80
)
$ErrorActionPreference = 'Stop'
$root = (git rev-parse --show-toplevel).Trim()

# file (repo-relative, forward slashes) -> set of changed line numbers
$changed = @{}
$current = $null
foreach ($line in git diff --unified=0 --no-color "$BaseRef...HEAD" -- 'crates/**/*.rs') {
    if ($line -match '^\+\+\+ b/(.+)$') { $current = $Matches[1]; $changed[$current] = [System.Collections.Generic.HashSet[int]]::new(); continue }
    if ($line -match '^@@ -\S+ \+(\d+)(?:,(\d+))? @@' -and $current) {
        $start = [int]$Matches[1]; $count = if ($Matches[2]) { [int]$Matches[2] } else { 1 }
        for ($i = 0; $i -lt $count; $i++) { [void]$changed[$current].Add($start + $i) }
    }
}

$hit = 0; $total = 0; $file = $null
foreach ($line in Get-Content $Lcov) {
    if ($line -like 'SF:*') {
        $file = [IO.Path]::GetRelativePath($root, $line.Substring(3)).Replace('\', '/')
    } elseif ($line -like 'DA:*' -and $file -and $changed.ContainsKey($file)) {
        $parts = $line.Substring(3).Split(',')
        if ($changed[$file].Contains([int]$parts[0])) {
            $total++
            if ([int]$parts[1] -gt 0) { $hit++ }
        }
    }
}

if ($total -eq 0) { "No instrumented changed lines; gate passes."; exit 0 }
$pct = [math]::Round(100.0 * $hit / $total, 1)
"Changed-line coverage: $hit / $total = $pct% (minimum $Minimum%)"
if ($pct -lt $Minimum) { throw "Coverage gate failed: $pct% < $Minimum%" }
