# Runs OxideMerge from PowerShell and cmd as a user types it, `oxidemerge`, which they take for
# oxidemerge.com (launcher/), and checks that they wait for it:
#
#   scripts/launcher-smoke.ps1 target/release
#
# The folder holds oxidemerge.exe and oxidemerge.com. Run it from the repository folder on
# Windows, after `make release`. The Windows job of the CI runs it too.
param([Parameter(Mandatory)] [string] $Folder)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$env:Path = "$((Resolve-Path $Folder).Path);$env:Path"
$work = Join-Path ([IO.Path]::GetTempPath()) "oxidemerge-launcher-smoke-$PID"
New-Item -ItemType Directory $work | Out-Null
$env:OXIDEMERGE_CONFIG_DIR = Join-Path $work 'settings'
$failed = 0
function check([string] $what, [bool] $right) {
  if ($right) { "ok      $what" } else { "FAILED  $what"; $script:failed++ }
}
try {
  $out = Join-Path $work 'out.txt'
  $cases = @(0, 'samples/left/same.txt', 'samples/right/same.txt'),
           @(1, 'samples/left', 'samples/right'),
           @(2, 'samples/left', 'no-such-folder')
  $shells = 'pwsh', 'powershell' | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue }
  foreach ($case in $cases) {
    $want, $left, $right = $case
    foreach ($shell in $shells) {
      # An earlier command's exit code must not stay.
      & $shell -NoProfile -Command "cmd /c exit 99; oxidemerge --cli -r $left $right > '$out' 2> `$null; exit `$LASTEXITCODE"
      check "$shell, $left ${right}: exit code $LASTEXITCODE" ($LASTEXITCODE -eq $want)
      if ($want -eq 1) { check "$shell, the text in a file" ([bool] (Select-String -Quiet 'main.rs' $out)) }
    }
    cmd /c "oxidemerge --cli -r $left $right > `"$out`" 2>nul"
    check "cmd, $left ${right}: exit code $LASTEXITCODE" ($LASTEXITCODE -eq $want)
    if ($want -eq 1) { check 'cmd, the text in a file' ([bool] (Select-String -Quiet 'main.rs' $out)) }
  }
} finally {
  Remove-Item -Recurse -Force $work
}
if ($failed) { Write-Host "$failed checks failed"; exit 1 }
exit 0
