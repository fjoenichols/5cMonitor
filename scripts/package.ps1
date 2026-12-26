# Puts the app and its licences in dist\5cMonitor-<version>-x64.zip, with a SHA-256 checksum beside it.
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force dist | Out-Null
$zip = "dist/5cMonitor-$Version-x64.zip"
Compress-Archive -Path $Exe, LICENSE, THIRD-PARTY-NOTICES.txt -DestinationPath $zip -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
# A Windows line ending here would make `sha256sum -c` look for the wrong file name.
"$hash  $(Split-Path $zip -Leaf)`n" | Out-File "$zip.sha256" -Encoding ascii -NoNewline
