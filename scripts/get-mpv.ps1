# Downloads the LGPL build of libmpv for Windows (x64) to vendor/mpv.
# Source: https://github.com/zhongfly/mpv-winbuild (built from mpv and FFmpeg).
$ErrorActionPreference = 'Stop'
$tag = '2026-12-26-b7b815eabe'
$name = 'mpv-dev-lgpl-x86_64-20261226-git-b7b815eabe.7z'
$sha256 = '9919897592937602b174658177b70ed88b73a6a713ea44fcf805cb611222b18c'
$target = Join-Path $PSScriptRoot '..\vendor\mpv'
$temp = Join-Path ([IO.Path]::GetTempPath()) "mytunes-mpv-$([guid]::NewGuid())"
New-Item -ItemType Directory -Force $temp, $target | Out-Null
try {
    $file = Join-Path $temp $name
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest "https://github.com/zhongfly/mpv-winbuild/releases/download/$tag/$name" -OutFile $file
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $sha256) { throw 'The download does not match its checksum.' }
    & "$env:SystemRoot\System32\tar.exe" -xf $file -C $temp libmpv-2.dll
    if ($LASTEXITCODE -ne 0) { throw 'Cannot unpack the download.' }
    Move-Item -Force (Join-Path $temp 'libmpv-2.dll') $target
    Write-Output "libmpv is in $((Resolve-Path $target).Path)"
} finally {
    Remove-Item -Recurse -Force $temp
}
