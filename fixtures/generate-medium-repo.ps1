<#
.SYNOPSIS
  Generates fixtures/medium-repo: ~5,000 files of mixed C#/TS/JSON for footprint and
  search tests (research R2, SC-007). Deterministic: same output on every run.
#>
param(
    [string]$Path = (Join-Path $PSScriptRoot 'medium-repo'),
    [int]$Modules = 50,
    [int]$FilesPerModule = 100
)
$ErrorActionPreference = 'Stop'
if (Test-Path $Path) { Remove-Item $Path -Recurse -Force }
New-Item -ItemType Directory -Path $Path | Out-Null
Set-Content -Path (Join-Path $Path '.gitignore') -Value "bin/`nobj/`nnode_modules/`n" -Encoding utf8
for ($m = 0; $m -lt $Modules; $m++) {
    $mod = 'Module{0:D2}' -f $m
    $dirs = @("src/$mod/Services", "src/$mod/Models", "web/$mod/components", "config/$mod")
    foreach ($d in $dirs) { New-Item -ItemType Directory -Force -Path (Join-Path $Path $d) | Out-Null }
    for ($f = 0; $f -lt $FilesPerModule; $f++) {
        $name = 'Item{0:D3}' -f $f
        switch ($f % 4) {
            0 { Set-Content (Join-Path $Path "src/$mod/Services/${name}Service.cs") "namespace $mod.Services;`n`npublic sealed class ${name}Service`n{`n    public int Compute(int x) => x * $f + $m;`n}`n" -Encoding utf8 }
            1 { Set-Content (Join-Path $Path "src/$mod/Models/${name}.cs") "namespace $mod.Models;`n`npublic sealed record ${name}(int Id, string Name);`n" -Encoding utf8 }
            2 { Set-Content (Join-Path $Path "web/$mod/components/${name}.ts") "export function ${name}Label(id: number): string {`n  return ``${mod}-${name}-`${id}``;`n}`n" -Encoding utf8 }
            3 { Set-Content (Join-Path $Path "config/$mod/${name}.json") "{ `"module`": `"$mod`", `"item`": $f, `"enabled`": true }" -Encoding utf8 }
        }
    }
}
# One ~10,000-line C# file for editor performance (research R12, plan performance goals).
$big = [System.Text.StringBuilder]::new()
[void]$big.AppendLine('namespace Large;')
[void]$big.AppendLine('')
[void]$big.AppendLine('public static class BigFile')
[void]$big.AppendLine('{')
for ($i = 0; $i -lt 1665; $i++) {
    [void]$big.AppendLine("    /// <summary>Generated method $i.</summary>")
    [void]$big.AppendLine("    public static int Method$i(int value)")
    [void]$big.AppendLine('    {')
    [void]$big.AppendLine("        var result = value * $i + `"$i`".Length;")
    [void]$big.AppendLine('        return result;')
    [void]$big.AppendLine('    }')
}
[void]$big.AppendLine('}')
New-Item -ItemType Directory -Force -Path (Join-Path $Path 'src/Large') | Out-Null
[IO.File]::WriteAllText((Join-Path $Path 'src/Large/BigFile.cs'), $big.ToString())

Push-Location $Path
try { git init -q -b main; git config core.autocrlf false; git add -A; git -c user.name=fixture -c user.email=fixture@example.invalid commit -q -m "fixture" }
finally { Pop-Location }
"Generated $((Get-ChildItem $Path -Recurse -File | Where-Object FullName -notmatch '\\.git\\').Count) files in $Path"
