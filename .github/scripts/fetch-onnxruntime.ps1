# Recupere ONNX Runtime selon third_party/onnxruntime.lock, verifie SHA-256 et SHA-512 du paquet,
# puis la taille et le SHA-256 de la DLL (echec sinon) et extrait onnxruntime.dll dans -OutDir.
# Reutilisable par release.yml et en local (dossier temporaire du systeme si RUNNER_TEMP est absent).
# Developped by AzurHOSTS.com and powered by AzurWare.fr.
# -WithNotices : extrait aussi LICENSE et ThirdPartyNotices.txt du paquet (livres par l'installeur).
param([Parameter(Mandatory = $true)][string]$OutDir, [switch]$WithNotices)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$lockPath = Join-Path $PSScriptRoot '..\..\third_party\onnxruntime.lock'
$lock = @{}
foreach ($line in Get-Content $lockPath) {
    if ($line -match '^\s*#' -or $line -notmatch '=') { continue }
    $k, $v = $line.Split('=', 2)
    $lock[$k.Trim()] = $v.Trim()
}
foreach ($key in 'url', 'package_sha256', 'package_sha512_base64', 'dll_path_in_package', 'dll_sha256', 'dll_size') {
    if (-not $lock.ContainsKey($key) -or [string]::IsNullOrWhiteSpace($lock[$key])) { throw "lock key missing: $key" }
}
if (-not $lock.url.StartsWith('https://')) { throw 'lock url must be https' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$tempRoot = if ([string]::IsNullOrEmpty($env:RUNNER_TEMP)) { [System.IO.Path]::GetTempPath() } else { $env:RUNNER_TEMP }
$work = Join-Path $tempRoot ('ort-' + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
    $pkg = Join-Path $work 'ort.nupkg'
    Invoke-WebRequest -Uri $lock.url -OutFile $pkg -UseBasicParsing
    $got = (Get-FileHash -Algorithm SHA256 $pkg).Hash.ToLowerInvariant()
    if ($got -ne $lock.package_sha256) { throw "package SHA-256 mismatch: $got" }
    $sha512 = [System.Security.Cryptography.SHA512]::Create()
    $stream = [System.IO.File]::OpenRead($pkg)
    try { $got512 = [Convert]::ToBase64String($sha512.ComputeHash($stream)) } finally { $stream.Dispose(); $sha512.Dispose() }
    if ($got512 -cne $lock.package_sha512_base64) { throw "package SHA-512 mismatch: $got512" }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($pkg)
    try {
        $entry = $zip.GetEntry($lock.dll_path_in_package)
        if ($null -eq $entry) { throw 'dll not found in package' }
        if ($entry.Length -ne [long]$lock.dll_size) { throw "dll size mismatch: $($entry.Length)" }
        $dest = Join-Path (Resolve-Path $OutDir) 'onnxruntime.dll'
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
        if ($WithNotices) {
            foreach ($pair in @(@('LICENSE', 'ONNXRUNTIME-LICENSE.txt'), @('ThirdPartyNotices.txt', 'ONNXRUNTIME-ThirdPartyNotices.txt'))) {
                $notice = $zip.GetEntry($pair[0])
                if ($null -eq $notice) { throw "notice not found in package: $($pair[0])" }
                if ($notice.Length -le 0 -or $notice.Length -gt 4MB) { throw "unexpected notice size: $($pair[0])" }
                $noticeDest = Join-Path (Resolve-Path $OutDir) $pair[1]
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($notice, $noticeDest, $true)
            }
        }
    } finally { $zip.Dispose() }
    $dll = (Get-FileHash -Algorithm SHA256 $dest).Hash.ToLowerInvariant()
    if ($dll -ne $lock.dll_sha256) { Remove-Item $dest; throw "dll SHA-256 mismatch: $dll" }
    Write-Host "onnxruntime $($lock.version) verified: $dest"
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
