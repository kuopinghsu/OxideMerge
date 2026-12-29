# Run on a disposable Windows CI runner with administrator rights.
param(
  [Parameter(Mandatory)] [string] $Installer,
  [Parameter(Mandatory)] [string] $PackageDir
)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path $Installer).Path
$PackageDir = (Resolve-Path $PackageDir).Path
$logDir = (Resolve-Path target).Path
$shell = New-Object -ComObject WScript.Shell
$flags = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

$scopes = @(
  @{
    Mode = 'CURRENTUSER'
    AppDir = Join-Path $env:LOCALAPPDATA 'Programs/OxideMerge'
    Desktop = [Environment]::GetFolderPath('DesktopDirectory', 'DoNotVerify')
  },
  @{
    Mode = 'ALLUSERS'
    AppDir = Join-Path $env:ProgramW6432 'OxideMerge'
    Desktop = [Environment]::GetFolderPath('CommonDesktopDirectory', 'DoNotVerify')
  }
)
$shortcuts = $scopes | ForEach-Object { Join-Path $_.Desktop 'OxideMerge.lnk' }
foreach ($path in @($scopes.AppDir) + $shortcuts) {
  if (Test-Path -LiteralPath $path) { throw "Smoke test requires a clean runner: $path exists" }
}

foreach ($scope in $scopes) {
  $mode = $scope.Mode
  $shortcut = Join-Path $scope.Desktop 'OxideMerge.lnk'
  $program = Join-Path $scope.AppDir 'oxidemerge.exe'
  $setup = Start-Process $Installer -Wait -PassThru -WindowStyle Hidden -ArgumentList (
    $flags + '/SP-' + "/$mode" + "/LOG=`"$logDir/oxidemerge-setup-$mode.log`""
  )
  if ($setup.ExitCode -ne 0) { throw "$mode setup failed with exit code $($setup.ExitCode)" }

  foreach ($file in Get-ChildItem -LiteralPath $PackageDir -Recurse -File) {
    $relative = [IO.Path]::GetRelativePath($PackageDir, $file.FullName)
    $installed = Join-Path $scope.AppDir $relative
    if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
      throw "$mode installed file differs from the ZIP: $relative"
    }
  }
  $created = @($shortcuts | Where-Object { Test-Path -LiteralPath $_ })
  if ($created.Count -ne 1 -or $created[0] -ne $shortcut -or $shell.CreateShortcut($shortcut).TargetPath -ne $program) {
    throw "$mode setup did not create the expected desktop shortcut to $program"
  }

  $uninstall = Start-Process (Join-Path $scope.AppDir 'unins000.exe') -Wait -PassThru -WindowStyle Hidden -ArgumentList (
    $flags + "/LOG=`"$logDir/oxidemerge-uninstall-$mode.log`""
  )
  if ($uninstall.ExitCode -ne 0) { throw "$mode uninstall failed with exit code $($uninstall.ExitCode)" }
  if ((Test-Path -LiteralPath $program) -or (Test-Path -LiteralPath $shortcut)) {
    throw "$mode uninstall left the program or desktop shortcut behind"
  }
  Write-Host "$mode installation, desktop shortcut and uninstall passed"
}
