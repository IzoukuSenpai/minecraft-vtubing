# Recupere ONNX Runtime selon third_party/onnxruntime.lock, verifie les SHA-256 (echec sinon)
# et extrait onnxruntime.dll dans -OutDir. Reutilisable par release.yml.
# Developped by AzurHOSTS.com and powered by AzurWare.fr.
param([Parameter(Mandatory = $true)][string]$OutDir)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$lockPath = Join-Path $PSScriptRoot '..\..\third_party\onnxruntime.lock'
$lock = @{}
foreach ($line in Get-Content $lockPath) {
    if ($line -match '^\s*#' -or $line -notmatch '=') { continue }
    $k, $v = $line.Split('=', 2)
    $lock[$k.Trim()] = $v.Trim()
}
if (-not $lock.url.StartsWith('https://')) { throw 'lock url must be https' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$work = Join-Path $env:RUNNER_TEMP ('ort-' + [guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $work | Out-Null
$pkg = Join-Path $work 'ort.nupkg'
Invoke-WebRequest -Uri $lock.url -OutFile $pkg -UseBasicParsing
$got = (Get-FileHash -Algorithm SHA256 $pkg).Hash.ToLowerInvariant()
if ($got -ne $lock.package_sha256) { throw "package SHA-256 mismatch: $got" }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($pkg)
try {
    $entry = $zip.GetEntry($lock.dll_path_in_package)
    if ($null -eq $entry) { throw 'dll not found in package' }
    $dest = Join-Path (Resolve-Path $OutDir) 'onnxruntime.dll'
    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
} finally { $zip.Dispose() }
$dll = (Get-FileHash -Algorithm SHA256 $dest).Hash.ToLowerInvariant()
if ($dll -ne $lock.dll_sha256) { Remove-Item $dest; throw "dll SHA-256 mismatch: $dll" }
Write-Host "onnxruntime $($lock.version) verified: $dest"
