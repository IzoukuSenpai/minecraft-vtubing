#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Spike only (milestone 3, task 1). Run by the PROJECT OWNER in an elevated PowerShell. Read it first.

.DESCRIPTION
  Does exactly two things, nothing else:
    1. copies the spike DLL to  C:\Program Files\MCVSpike\mcv_spike.dll
    2. creates ONE registry key  HKLM\Software\Classes\CLSID\{ed53a7fa-3b19-4592-9a3f-07518c2b30de}\InprocServer32
       (default value = that DLL path, ThreadingModel = Both)
  It refuses to run unless the source DLL's SHA-256 equals the -ExpectedSha256 you pass
  (compare with the hash printed by build-spike.ps1 / Get-FileHash after the build).
  It never touches ACLs, services, firewall, privacy or any security setting.
  Undo with unregister-admin.ps1 (exact mirror).

.EXAMPLE
  .\register-admin.ps1 -DllPath "$HOME\.vcam-spike-target\release\mcv_spike.dll" -ExpectedSha256 <hash>
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$DllPath,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Clsid   = '{ed53a7fa-3b19-4592-9a3f-07518c2b30de}'
$DestDir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'MCVSpike'
$DestDll = Join-Path $DestDir 'mcv_spike.dll'
$KeyPath = "HKLM:\Software\Classes\CLSID\$Clsid\InprocServer32"

if (-not [Environment]::Is64BitProcess) { throw 'Run this in a 64-bit PowerShell (the DLL is x64).' }

# 1. Source checks: a regular file (not a link/junction), and the exact build the owner expects.
$src = Get-Item -LiteralPath $DllPath -Force
if ($src.PSIsContainer -or ($src.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Source is not a regular file: $DllPath" }
$srcHash = (Get-FileHash -LiteralPath $src.FullName -Algorithm SHA256).Hash
if ($srcHash -ne $ExpectedSha256.ToUpperInvariant()) { throw "SHA-256 mismatch. Expected $ExpectedSha256 but the file is $srcHash. Refusing." }

# 2. Destination checks: must not pre-exist as anything unexpected.
if (Test-Path -LiteralPath $DestDir) {
    $d = Get-Item -LiteralPath $DestDir -Force
    if ($d.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$DestDir is a link/junction. Refusing." }
}
if (Test-Path -LiteralPath "Registry::HKEY_LOCAL_MACHINE\Software\Classes\CLSID\$Clsid") { throw "CLSID $Clsid already registered. Run unregister-admin.ps1 first. Refusing." }

New-Item -ItemType Directory -Path $DestDir -Force | Out-Null
Copy-Item -LiteralPath $src.FullName -Destination $DestDll -Force
$dstHash = (Get-FileHash -LiteralPath $DestDll -Algorithm SHA256).Hash
if ($dstHash -ne $srcHash) { Remove-Item -LiteralPath $DestDll -Force; throw 'Copied file hash differs from source. Removed the copy. Refusing.' }

# 3. The single registry key (InprocServer32 only; parent CLSID key is created implicitly).
New-Item -Path $KeyPath -Force | Out-Null
Set-ItemProperty -Path $KeyPath -Name '(default)' -Value $DestDll
New-ItemProperty -Path $KeyPath -Name 'ThreadingModel' -Value 'Both' -PropertyType String -Force | Out-Null

Write-Host "OK. DLL: $DestDll (SHA-256 $dstHash)"
Write-Host "OK. Registered $KeyPath"
Write-Host 'Now, in a NON-elevated terminal, run the spike app (see task-1-report.md).'
