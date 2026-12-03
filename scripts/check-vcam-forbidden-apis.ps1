# Garde-fou CI : la DLL de camera virtuelle (chargee par un service Windows)
# n'utilise ni fichier, ni reseau, ni processus, et ne peut pas paniquer par
# `unwrap` / `expect` / `panic!`. Les fichiers de tests sont exclus.
# Usage : pwsh scripts/check-vcam-forbidden-apis.ps1   (depuis la racine du depot)
# Developped by AzurHOSTS.com and powered by AzurWare.fr.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root 'crates/mcv-vcam/src'

$forbidden = @(
    'std::fs', 'std::net', 'std::process', 'std::env', 'File::', 'TcpStream', 'UdpSocket',
    'CreateFileW', 'CreateFileA', 'CreateProcess', 'ShellExecute', 'WinExec', 'LoadLibrary',
    'RegOpenKey', 'RegCreateKey', 'RegSetValue', 'OutputDebugString',
    'unwrap(', 'expect(', 'panic!(', 'unreachable!(', 'todo!(', 'unimplemented!(',
    'println!(', 'eprintln!(', 'dbg!('
)

$failures = New-Object System.Collections.Generic.List[string]
$files = Get-ChildItem -Path $src -Recurse -Filter '*.rs' -File |
    Where-Object { $_.Name -ne 'tests.rs' }
if ($files.Count -eq 0) { throw "aucun fichier source sous $src" }
foreach ($file in $files) {
    $rel = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
    $lines = [System.IO.File]::ReadAllLines($file.FullName)
    for ($i = 0; $i -lt $lines.Length; $i++) {
        # Tout ce qui suit le module de tests d'un fichier est du code de test.
        if ($lines[$i] -match '^\s*#\[cfg\(test\)\]\s*$' -and
            $i + 1 -lt $lines.Length -and $lines[$i + 1] -match '^\s*mod\s+tests\b') { break }
        $code = ($lines[$i] -replace '//.*$', '')
        foreach ($needle in $forbidden) {
            if ($code.Contains($needle)) {
                $failures.Add("${rel}:$($i + 1): API interdite dans la DLL : $needle")
            }
        }
    }
}

if ($failures.Count -gt 0) {
    $failures | ForEach-Object { Write-Host $_ }
    throw "check-vcam-forbidden-apis : $($failures.Count) probleme(s)"
}
Write-Host "check-vcam-forbidden-apis : OK ($($files.Count) fichiers)"
