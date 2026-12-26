#!/usr/bin/env pwsh

$ErrorActionPreference = 'Stop'

if ($v) {
  $Version = "v" + ($v -replace '^v', '')
}
if ($Args.Length -eq 1) {
  $Version = $Args.Get(0)
}

$SLVInstall = $env:SLV_INSTALL
$BinDir = if ($SLVInstall) {
  "${SLVInstall}\bin"
} else {
  "${Home}\.slv\bin"
}

$SLVZip = "$BinDir\slv.zip"
$SLVExe = "$BinDir\slv.exe"
$Target = 'windows_amd64'

$SlvRepo = if ($env:SLV_REPO) { $env:SLV_REPO } else { '__SLV_REPOSITORY__' }
if ($SlvRepo -like '*__SLV_*') {
  Write-Error 'SLV_REPO is not configured'
  exit 1
}

$DownloadUrl = if (!$Version) {
  "https://github.com/${SlvRepo}/releases/latest/download/slv_${Target}.zip"
} else {
  "https://github.com/${SlvRepo}/releases/download/${Version}/slv_${Target}.zip"
}

if (!(Test-Path $BinDir)) {
  New-Item $BinDir -ItemType Directory | Out-Null
}

curl.exe --fail -Lo $SLVZip $DownloadUrl
if ($LASTEXITCODE -ne 0) {
  throw "Could not download ${DownloadUrl}"
}

tar.exe xf $SLVZip -C $BinDir
if ($LASTEXITCODE -ne 0) {
  throw "Could not extract ${SLVZip}"
}

Remove-Item $SLVZip

$User = [System.EnvironmentVariableTarget]::User
$Path = [System.Environment]::GetEnvironmentVariable('Path', $User)
if (!(";${Path};".ToLower() -like "*;${BinDir};*".ToLower())) {
  [System.Environment]::SetEnvironmentVariable('Path', "${Path};${BinDir}", $User)
  $Env:Path += ";${BinDir}"
}

Write-Output "SLV was installed successfully to ${SLVExe}"
Write-Output "Run 'slv --help' to get started"
