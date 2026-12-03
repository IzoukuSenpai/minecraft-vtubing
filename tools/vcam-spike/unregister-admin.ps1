#Requires -RunAsAdministrator
<#
.SYNOPSIS
  Spike only. Exact mirror of register-admin.ps1: removes the one CLSID key and the one DLL (and its folder if empty).
  Close every camera app and stop the spike app first, otherwise Windows keeps the DLL loaded in the
  Frame Server (svchost) and the file cannot be deleted; the script then tells you and leaves it in place.
#>
[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Clsid   = '{ed53a7fa-3b19-4592-9a3f-07518c2b30de}'
$DestDir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'MCVSpike'
$DestDll = Join-Path $DestDir 'mcv_spike.dll'
$ClsidKey = "Registry::HKEY_LOCAL_MACHINE\Software\Classes\CLSID\$Clsid"
$InprocKey = "$ClsidKey\InprocServer32"

if (-not [Environment]::Is64BitProcess) { throw 'Run this in a 64-bit PowerShell.' }

# Registry: only remove our key, and only if it still points at our DLL.
if (Test-Path -LiteralPath $ClsidKey) {
    $cur = (Get-ItemProperty -LiteralPath $InprocKey -ErrorAction SilentlyContinue).'(default)'
    if ($cur -and ($cur -ne $DestDll)) { throw "CLSID $Clsid points at '$cur', not at $DestDll. Not touching it." }
    Remove-Item -LiteralPath $ClsidKey -Recurse -Force
    Write-Host "Removed $ClsidKey"
} else { Write-Host 'CLSID key not present.' }

# Files: only our DLL, and the folder only if it is then empty (never recursive).
if (Test-Path -LiteralPath $DestDll) {
    try { Remove-Item -LiteralPath $DestDll -Force; Write-Host "Removed $DestDll" }
    catch { Write-Warning "Could not delete $DestDll (still loaded by the Frame Server?). Close camera apps and re-run this script. $_"; exit 1 }
}
if ((Test-Path -LiteralPath $DestDir) -and -not (Get-ChildItem -LiteralPath $DestDir -Force)) {
    Remove-Item -LiteralPath $DestDir -Force
    Write-Host "Removed $DestDir"
} elseif (Test-Path -LiteralPath $DestDir) { Write-Warning "$DestDir is not empty; left in place." }
Write-Host 'Done.'
