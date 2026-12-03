# Garde-fou CI : `unsafe` n'existe que dans les modules de frontiere Windows,
# et chaque bloc `unsafe` est precede d'un commentaire `// SAFETY:`.
# Usage : pwsh scripts/check-unsafe.ps1   (depuis la racine du depot)
# Developped by AzurHOSTS.com and powered by AzurWare.fr.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# Seuls endroits ou `unsafe` est autorise (chemins relatifs, separateur '/').
$allowed = @(
    'crates/mcv-ipc/src/win/',
    'crates/mcv-vcam/src/com/',
    'crates/mcv-vcam-client/src/backend.rs',
    'crates/mcv-vcam-client/src/tests.rs',
    'crates/mcv-vcam-client/tests/',
    'crates/mcv-vcam-client/examples/',
    'crates/mcv-vcam-setup/src/sys.rs',
    'crates/mcv-vcam-setup/src/platform.rs'
)
# Fichiers de tests : `unsafe` y reste confine aux memes dossiers, mais le
# commentaire SAFETY n'y est pas exige bloc par bloc.
$testFile = '(^|/)tests(\.rs|/)'

$failures = New-Object System.Collections.Generic.List[string]
$files = Get-ChildItem -Path (Join-Path $root 'crates') -Recurse -Filter '*.rs' -File
foreach ($file in $files) {
    $rel = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
    $lines = [System.IO.File]::ReadAllLines($file.FullName)
    $isAllowed = $false
    foreach ($prefix in $allowed) {
        if ($rel.StartsWith($prefix)) { $isAllowed = $true; break }
    }
    for ($i = 0; $i -lt $lines.Length; $i++) {
        $line = $lines[$i]
        $code = ($line -replace '//.*$', '')
        # Mentions dans les attributs de lint (`unsafe_code`) et les chaines : ignorees.
        if ($code -match 'unsafe_code') { continue }
        if ($code -notmatch '\bunsafe\b') { continue }
        if (-not $isAllowed) {
            $failures.Add("${rel}:$($i + 1): unsafe hors des modules de frontiere")
            continue
        }
        if ($rel -match $testFile) { continue }
        # Declarations (`unsafe fn`, `unsafe impl`, `unsafe extern`) : le
        # contrat est dans la doc ou le commentaire, verifie par clippy.
        if ($code -match '\bunsafe\s+(fn|impl|extern|trait)\b') { continue }
        # Bloc : un commentaire SAFETY doit preceder, dans les 12 lignes
        # au-dessus, sans autre bloc `unsafe` entre les deux.
        $found = $false
        for ($j = $i - 1; $j -ge [Math]::Max(0, $i - 12); $j--) {
            if ($lines[$j] -match '//\s*SAFETY:') { $found = $true; break }
            if (($lines[$j] -replace '//.*$', '') -match '\bunsafe\s*\{') { break }
        }
        if (-not $found) {
            $failures.Add("${rel}:$($i + 1): bloc unsafe sans commentaire // SAFETY:")
        }
    }
}

if ($failures.Count -gt 0) {
    $failures | ForEach-Object { Write-Host $_ }
    throw "check-unsafe : $($failures.Count) probleme(s)"
}
Write-Host "check-unsafe : OK ($($files.Count) fichiers)"
