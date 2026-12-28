# The same as packaging/version, for the .bat files.
Set-Location (Join-Path $PSScriptRoot '..')
$base = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches.Groups[1].Value
if (-not $base) { [Console]::Error.WriteLine('version: Cargo.toml has no version'); exit 1 }
$count = 0
if (Get-Command git -ErrorAction SilentlyContinue) {
    $n = git rev-list --count HEAD 2>$null
    if ($LASTEXITCODE -eq 0) { $count = $n }
}
New-Item -ItemType Directory -Force build | Out-Null
Set-Content -Encoding ascii build\installer_version "$base.$count"
"$base.$count"
exit 0
