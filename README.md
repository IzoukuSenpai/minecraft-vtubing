# Minecraft VTubing

Minecraft VTubing is a native Rust application for Windows 11, lightweight, secure and open source (MIT).

**What v0.1.0 does today:** it shows your Minecraft skin in 3D on a background of your choice, with saved settings. Nothing else yet.
The only network access is downloading your skin from Mojang (HTTPS). There is no telemetry.

**Planned milestones** (not in v0.1.0):

- Face tracking and body tracking, to animate your skin from your webcam, locally.
- A virtual camera, so that other applications can use your animated skin as a webcam.

**Status: Milestone 1 done.**

## Installation

Windows 11 (64-bit) is required.

1. Download the latest installer (`MinecraftVTubing-Setup-<version>.exe`) and `SHA256SUMS.txt` from the Releases page: https://github.com/IzoukuSenpai/minecraft-vtubing/releases
2. Verify the download. In PowerShell, run `Get-FileHash .\MinecraftVTubing-Setup-<version>.exe -Algorithm SHA256` and compare the result with the matching line of `SHA256SUMS.txt`.
3. Run the installer. It installs for the current user only and does not need administrator rights.

The installer is not code-signed. Windows SmartScreen may show a warning: click "More info", then "Run anyway". On PCs where Smart App Control is enabled, Windows may block unsigned installers; in that case the app cannot be installed until releases are code-signed. The SHA-256 only proves that the download is intact, not who built it. Releases are built by the public GitHub Actions workflow in this repository.

## Uninstalling and your data

Uninstalling removes the installed files only. Your settings and your skin cache stay in `%APPDATA%\MinecraftVTubing` and `%LOCALAPPDATA%\MinecraftVTubing`: delete these folders by hand if you want to remove them.

## Files and network drives

Network (UNC) paths such as `\\server\share` are refused. A file that you choose on a mapped network drive (a drive letter such as `Z:`) is treated as a local path.

## Third-party notices

The notices of the third-party software included in the application (Rust crates and the default fonts of egui) are installed next to the app, in `THIRD-PARTY-LICENSES.html`.

## Build

```
cargo run --release
```

## Credits

- Developed by AzurHOSTS (https://azurhosts.com), powered by AzurWare.fr.
- Inspired by Minecraft VTuber, a web app by Niam (https://mc-vtuber.vercel.app). This is an independent rewrite, no code or asset is shared.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.

## Français

Minecraft VTubing est une application native Rust pour Windows 11, légère, sécurisée et open source (MIT).

**Ce que fait la v0.1.0 aujourd'hui :** elle affiche votre skin Minecraft en 3D sur un décor de votre choix, avec des réglages enregistrés. Rien d'autre pour l'instant.
Le seul accès réseau est le téléchargement de votre skin depuis Mojang (HTTPS). Il n'y a aucune télémétrie.

**Jalons prévus** (absents de la v0.1.0) :

- Suivi du visage et du corps, pour animer votre skin à partir de votre webcam, en local.
- Une caméra virtuelle, pour que d'autres applications utilisent votre skin animé comme webcam.

**État : jalon 1 terminé.**

### Installation

Windows 11 (64 bits) est requis.

1. Téléchargez le dernier installeur (`MinecraftVTubing-Setup-<version>.exe`) et `SHA256SUMS.txt` depuis la page Releases : https://github.com/IzoukuSenpai/minecraft-vtubing/releases
2. Vérifiez le téléchargement. Dans PowerShell, lancez `Get-FileHash .\MinecraftVTubing-Setup-<version>.exe -Algorithm SHA256` et comparez le résultat avec la ligne correspondante de `SHA256SUMS.txt`.
3. Lancez l'installeur. Il s'installe pour l'utilisateur courant uniquement, sans droits administrateur.

L'installeur n'est pas signé. Windows SmartScreen peut afficher un avertissement : cliquez sur "Informations complémentaires", puis "Exécuter quand même". Sur les PC où Smart App Control est activé, Windows peut bloquer les installeurs non signés : dans ce cas, l'application ne pourra pas être installée tant que les versions ne seront pas signées. Le SHA-256 prouve seulement que le téléchargement est intact, pas qui l'a compilé. Les versions sont compilées par le workflow GitHub Actions public de ce dépôt.

### Désinstallation et vos données

La désinstallation ne retire que les fichiers installés. Vos réglages et votre cache de skins restent dans `%APPDATA%\MinecraftVTubing` et `%LOCALAPPDATA%\MinecraftVTubing` : supprimez ces dossiers à la main si vous le souhaitez.

### Fichiers et lecteurs réseau

Les chemins réseau (UNC) comme `\\serveur\partage` sont refusés. Un fichier que vous choisissez sur un lecteur réseau mappé (une lettre de lecteur comme `Z:`) est traité comme un chemin local.

### Avis des composants tiers

Les avis des logiciels tiers inclus dans l'application (crates Rust et polices par défaut d'egui) sont installés à côté de l'application, dans `THIRD-PARTY-LICENSES.html`.

Compilation : `cargo run --release`

Crédits : développé par AzurHOSTS (https://azurhosts.com), propulsé par AzurWare.fr. Inspiré de Minecraft VTuber, une application web de Niam (https://mc-vtuber.vercel.app). Réécriture indépendante, aucun code ni asset n'est partagé.

Ceci n'est pas un produit Minecraft officiel. Non approuvé par Mojang ou Microsoft, et non affilié à ceux-ci.
