# Delete build directories on Windows, including trees nested past MAX_PATH.
#
# Remove-Item stops at about 260 characters. cmd's rmdir rewrites a \\?\ path
# into 8.3 short names (BENCH-~1) that are not on disk. Robocopy mirrors an
# empty directory over the tree, which removes those folders. Exit codes 0
# through 7 mean it finished; the destination directory itself is left behind
# and removed afterwards.

param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]] $Paths
)

$ErrorActionPreference = 'Stop'

function Remove-Tree([string] $Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        return
    }
    $full = (Resolve-Path -LiteralPath $Path).ProviderPath.Replace('/', '\')
    if ($full.Length -gt 3) {
        $full = $full.TrimEnd('\')
    }
    $empty = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('n'))
    New-Item -ItemType Directory -Path $empty | Out-Null
    try {
        & robocopy.exe $empty $full /MIR /R:0 /W:0 /XJ /NFL /NDL /NJH /NJS /NP | Out-Null
        $code = $LASTEXITCODE
    } finally {
        Remove-Item -LiteralPath $empty -Force -ErrorAction SilentlyContinue
    }
    if ($code -ge 8) {
        Write-Host "could not delete ${full}: robocopy exited $code"
        exit $code
    }
    Remove-Item -LiteralPath $full -Force
    if (Test-Path -LiteralPath $full) {
        Write-Host "could not delete $full"
        exit 1
    }
}

foreach ($p in $Paths) {
    Remove-Tree $p
}
