# Minecraft VTubing

Replace your webcam with your Minecraft skin. Minecraft VTubing is a native Rust application for Windows 11 that tracks your face locally and animates your Minecraft skin in real time.
Your webcam image never leaves your machine: only skin downloads use the network.
Built to be lightweight, secure and open source (MIT).

**Status: Milestone 1 done.**

## Installation

Windows 11 (64-bit) is required.

1. Download the latest installer (`MinecraftVTubing-Setup-<version>.exe`) and `SHA256SUMS.txt` from the Releases page: https://github.com/IzoukuSenpai/minecraft-vtubing/releases
2. Verify the download. In PowerShell, run `Get-FileHash .\MinecraftVTubing-Setup-<version>.exe -Algorithm SHA256` and compare the result with the matching line of `SHA256SUMS.txt`.
3. Run the installer. It installs for the current user only and does not need administrator rights.

The installer is not code-signed. Windows SmartScreen may show a warning: click "More info", then "Run anyway". On PCs where Smart App Control is enabled, Windows blocks unsigned installers entirely and offers no way around it: in that case the app cannot be installed until releases are code-signed.

## Build

```
cargo run --release
```

## Credits

- Developed by AzurHOSTS (https://azurhosts.com), powered by AzurWare.fr.
- Inspired by Minecraft VTuber, a web app by Niam (https://mc-vtuber.vercel.app). This is an independent rewrite, no code or asset is shared.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.

## Français

Remplacez votre webcam par votre skin Minecraft. Minecraft VTubing est une application native Rust pour Windows 11 qui suit votre visage en local et anime votre skin Minecraft en temps réel.
L'image de votre webcam ne quitte jamais votre machine : seul le téléchargement des skins utilise le réseau.

**État : jalon 1 terminé.**

### Installation

Windows 11 (64 bits) est requis.

1. Téléchargez le dernier installeur (`MinecraftVTubing-Setup-<version>.exe`) et `SHA256SUMS.txt` depuis la page Releases : https://github.com/IzoukuSenpai/minecraft-vtubing/releases
2. Vérifiez le téléchargement. Dans PowerShell, lancez `Get-FileHash .\MinecraftVTubing-Setup-<version>.exe -Algorithm SHA256` et comparez le résultat avec la ligne correspondante de `SHA256SUMS.txt`.
3. Lancez l'installeur. Il s'installe pour l'utilisateur courant uniquement, sans droits administrateur.

L'installeur n'est pas signé. Windows SmartScreen peut afficher un avertissement : cliquez sur "Informations complémentaires", puis "Exécuter quand même". Sur les PC où Smart App Control est activé, Windows bloque entièrement les installeurs non signés sans proposer de contournement : dans ce cas, l'application ne pourra pas être installée tant que les versions ne seront pas signées.

Compilation : `cargo run --release`

Crédits : développé par AzurHOSTS (https://azurhosts.com), propulsé par AzurWare.fr. Inspiré de Minecraft VTuber, une application web de Niam (https://mc-vtuber.vercel.app). Réécriture indépendante, aucun code ni asset n'est partagé.

Ceci n'est pas un produit Minecraft officiel. Non approuvé par Mojang ou Microsoft, et non affilié à ceux-ci.
