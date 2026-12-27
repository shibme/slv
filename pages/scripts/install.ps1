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
# A 32-bit process only finds the real processor in the first one.
$Processor = "${env:PROCESSOR_ARCHITEW6432}"
if (!$Processor) {
  $Processor = "${env:PROCESSOR_ARCHITECTURE}"
}
$Target = switch ($Processor) {
  'ARM64' { 'windows_arm64' }
  { $_ -in 'AMD64', '' } { 'windows_amd64' }
  default { throw "There is no SLV for ${Processor}" }
}

$SlvRepo = if ($env:SLV_REPO) { $env:SLV_REPO } else { '__SLV_REPOSITORY__' }
if ($SlvRepo -like '*__SLV_*') {
  Write-Error 'SLV_REPO is not configured'
  exit 1
}

$Release = if (!$Version) {
  "https://github.com/${SlvRepo}/releases/latest/download"
} else {
  "https://github.com/${SlvRepo}/releases/download/${Version}"
}
$DownloadUrl = "${Release}/slv_${Target}.zip"

if (!(Test-Path $BinDir)) {
  New-Item $BinDir -ItemType Directory | Out-Null
}

curl.exe --fail -Lo $SLVZip $DownloadUrl
if ($LASTEXITCODE -ne 0) {
  throw "Could not download ${DownloadUrl}"
}

$Checksums = "$BinDir\slv_checksums.txt"
curl.exe --fail --silent -Lo $Checksums "${Release}/slv_checksums.txt"
$Expected = if ($LASTEXITCODE -eq 0) {
  Get-Content $Checksums | Where-Object { $_.EndsWith("  slv_${Target}.zip") } | ForEach-Object { $_.Split(' ')[0] }
}
Remove-Item $Checksums -ErrorAction SilentlyContinue
if (!$Expected) {
  Write-Warning 'The checksum of the download could not be verified'
} elseif ((Get-FileHash -Algorithm SHA256 $SLVZip).Hash -ne $Expected) {
  Remove-Item $SLVZip
  throw 'The download is damaged, because its checksum is wrong. Please try again'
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
