# Installs the installer in "installer", starts MyTunes from there with its own
# data folder, checks that it stays open and uses the libmpv it was installed
# with, and uninstalls it. For CI: it would replace a MyTunes you have installed.
$ErrorActionPreference = 'Stop'
$installer = Get-Item (Join-Path $PSScriptRoot '..\..\installer\MyTunes_V*.exe')
$temp = Join-Path ([IO.Path]::GetTempPath()) "mytunes-check-$([guid]::NewGuid())"
$dir = Join-Path $temp 'app'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

$p = Start-Process $installer.FullName -Wait -PassThru -ArgumentList ($quiet + '/CURRENTUSER', "/DIR=`"$dir`"")
if ($p.ExitCode -ne 0) { throw "The installer returned $($p.ExitCode)" }

$env:MYTUNES_DATA_DIR = Join-Path $temp 'data'
$env:MYTUNES_AUDIO_OUTPUT = 'null'
$app = Start-Process (Join-Path $dir 'mytunes.exe') -PassThru
try {
    Start-Sleep 15
    if ($app.HasExited) { throw "MyTunes stopped with code $($app.ExitCode)" }
    $app.Refresh()
    $mpv = $app.Modules | Where-Object ModuleName -eq 'libmpv-2.dll'
    if (-not $mpv) { throw 'MyTunes did not load libmpv' }
    if ($mpv.FileName -ne (Join-Path $dir 'libmpv-2.dll')) { throw "MyTunes loaded $($mpv.FileName)" }
} finally {
    if (-not $app.HasExited) { Stop-Process -Id $app.Id; $app.WaitForExit() }
    $p = Start-Process (Join-Path $dir 'unins000.exe') -Wait -PassThru -ArgumentList $quiet
}
if ($p.ExitCode -ne 0) { throw "The uninstaller returned $($p.ExitCode)" }
if (Test-Path (Join-Path $dir 'mytunes.exe')) { throw 'Uninstalling left MyTunes behind' }
'Installed, started, and uninstalled.'
