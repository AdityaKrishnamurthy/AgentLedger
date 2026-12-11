# Builds the app and its installer, then collects the release files in dist\.
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

cargo build --release -p agent-ledger
if ($LASTEXITCODE) { exit $LASTEXITCODE }
cargo build --release -p agent-ledger-setup
if ($LASTEXITCODE) { exit $LASTEXITCODE }

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\agent-ledger-setup.exe "dist\AgentLedger-Setup-$version.exe" -Force
Copy-Item target\release\agent-ledger.exe "dist\agent-ledger-$version-portable.exe" -Force
$sha = [Security.Cryptography.SHA256]::Create()
Get-ChildItem dist\*.exe | ForEach-Object {
    $hash = -join ($sha.ComputeHash([IO.File]::ReadAllBytes($_.FullName)) | ForEach-Object { $_.ToString('x2') })
    "$hash  $($_.Name)"
} | Set-Content dist\SHA256SUMS.txt
Get-ChildItem dist | Format-Table Name, Length -AutoSize
