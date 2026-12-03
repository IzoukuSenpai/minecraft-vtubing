# Minecraft VTubing - Design

Date : 2026-12-03
Auteur : AzurHOSTS, rédigé avec Claude
Statut : approuvé le 2026-12-03

## 1. Intention

Une application Windows native en Rust, distribuée en `.exe`, open source, qui remplace la webcam de l'utilisateur par son skin Minecraft animé par ses mouvements. L'image envoyée à Discord ou à une visio est entièrement synthétique : un décor choisi + le skin qui suit la personne. Rien de réel (visage, corps, pièce) n'apparaît jamais à l'image.

Pourquoi : Dylan veut se montrer en appel Discord / visio sous la forme de son skin (Izouku), avec un autre "setup" derrière lui, sans dépendre d'un site web ni d'OBS, et avec une app assez légère pour tourner en fond pendant qu'il joue.

Origine : l'idée vient de l'app web https://mc-vtuber.vercel.app/ (three.js, "Made by Niam"). Aucune licence ni dépôt public n'a été trouvé. Ce projet est donc une réécriture indépendante : aucun code, asset ou texte du site n'est copié. Niam est crédité comme inspiration dans le README.

## 2. Objectifs, non-objectifs, anti-objectifs

### Objectifs (v1)

- Un `.exe` Windows 11 qui expose une caméra virtuelle nommée "Minecraft VTubing", sélectionnable dans Discord, Meet, Teams, Zoom.
- Skin par défaut : celui du compte Minecraft `Izouku`, récupéré par pseudo. Changement possible par pseudo ou par fichier `.png` local.
- Le skin suit l'utilisateur : rotation de la tête (3 axes), inclinaison du buste, bras (épaule + coude), position et taille dans le cadre.
- Décor de remplacement : une image choisie par l'utilisateur (plus 2 ou 3 décors fournis, créés pour le projet ou sous licence libre).
- Bouche et clignement des yeux pilotés par le visage.
- Fenêtre de réglages avec aperçu en direct.
- Léger : voir budget de performance (section 6).

### Non-objectifs (v1, possibles plus tard)

- Windows 10, Linux, macOS.
- Suivi des doigts, des jambes, corps entier debout.
- Expressions personnalisées dessinées par l'utilisateur, bouche pilotée par le micro, animation idle, éclairage réglable (présents sur le site d'origine, prévus en v2).
- Décors en 3D ou en vidéo.
- Source navigateur OBS (OBS peut déjà capturer la caméra virtuelle).
- Découpe de la vraie silhouette (segmentation) : inutile puisque l'image est 100 % synthétique.

### Anti-objectifs

- Une image réelle de la webcam ne doit jamais sortir de l'app, y compris en cas d'erreur, de perte de tracking ou au démarrage. Dans ces cas la caméra virtuelle montre le skin en pose neutre sur le décor.
- Aucune télémétrie, aucun envoi d'image ou de données de tracking sur le réseau.
- Aucun code repris du site de Niam.
- Ne pas exiger OBS ou un autre logiciel tiers.

## 3. Contraintes

- Langage : Rust (demande de Dylan). Livrable : `.exe` + installeur.
- Windows 11 uniquement (build 22000 ou plus), imposé par l'API de caméra virtuelle retenue.
- Sécurité prioritaire (règle AzurHOSTS) : voir section 7.
- Licence du projet : MIT. Toutes les dépendances et tous les modèles doivent avoir une licence compatible (MIT, Apache-2.0, BSD). Pas de GPL.
- Les skins Minecraft appartiennent à leurs auteurs et à Mojang : aucun skin n'est embarqué dans le dépôt, ils sont téléchargés à l'exécution. Le projet affiche la mention "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft."
- Les messages de commit se terminent par "Developped by AzurHOSTS.com and powered by AzurWare.fr." et ne contiennent pas de ligne Co-Authored-By.

## 4. Approches considérées

| | A. Rust natif complet | B. Rust + webview (Tauri) | C. Rust natif + caméra virtuelle d'OBS |
|---|---|---|---|
| Rendu | wgpu | three.js dans une webview | wgpu |
| Tracking | modèles ONNX, accélération GPU DirectML | MediaPipe web | modèles ONNX |
| Caméra virtuelle | API native Windows 11 intégrée | idem, avec copie webview vers Rust à chaque image | pilote d'OBS |
| Performance | la meilleure | la moins bonne | la meilleure |
| Effort | le plus gros | le plus faible | moyen |
| Limite | Windows 11, installation admin une fois | lourd, navigateur embarqué | OBS obligatoire |

**Choix de Dylan : A.** Raison : il veut un `.exe` Rust optimisé qui remplace sa caméra. B contredit l'optimisation, C impose OBS à chaque utilisateur d'un projet open source.

## 5. Architecture

Workspace Cargo à plusieurs crates :

```
minecraft-vtubing/
  crates/
    mcv-app/        exe : fenêtre, réglages (egui), orchestration des threads
    mcv-capture/    lecture de la webcam (Media Foundation)
    mcv-tracking/   inférence ONNX + filtrage -> structure Pose
    mcv-avatar/     modèle de joueur Minecraft, skin, application de la Pose
    mcv-render/     rendu wgpu : décor + avatar -> image RGBA/NV12
    mcv-skin/       téléchargement, validation et cache des skins
    mcv-vcam/       cdylib : source Media Foundation chargée par Windows (caméra virtuelle)
    mcv-ipc/        format et accès à la mémoire partagée app <-> mcv-vcam
  assets/           décors fournis, icône
  models/           modèles ONNX (ou script de téléchargement avec empreintes SHA-256)
  installer/        script d'installeur
  docs/
```

Flux par image :

```
webcam -> mcv-capture -> mcv-tracking -> Pose (filtrée)
                                           |
                 skin + décor -> mcv-avatar + mcv-render -> image
                                           |
                        aperçu fenêtre  <--+--> mcv-ipc -> mcv-vcam -> Discord
```

### 5.1 Capture (`mcv-capture`)

- Lit la webcam choisie en 640x480 ou 1280x720 à 30 fps. Une résolution basse suffit, l'image ne sert qu'au tracking.
- L'image capturée vit uniquement en mémoire, dans le thread de tracking. Elle n'est jamais écrite sur disque ni transmise à `mcv-render` ou `mcv-ipc`. Seule la structure `Pose` sort de ce module. C'est ce cloisonnement qui garantit l'anti-objectif "aucune image réelle ne sort".
- Un aperçu "debug" est disponible dans la fenêtre de réglages, désactivé par défaut. Il affiche uniquement les points détectés (squelette sur fond uni), jamais l'image de la webcam : le cloisonnement ne souffre aucune exception, et une fenêtre de réglages partagée par erreur en partage d'écran ne montre rien de réel. (Choix de Claude.)

### 5.2 Tracking (`mcv-tracking`)

- ONNX Runtime via le crate `ort`, fournisseur DirectML (GPU), repli CPU.
- Deux modèles, sous licence Apache-2.0, issus de la famille MediaPipe et convertis en ONNX :
  - pose du haut du corps (type BlazePose) : épaules, coudes, poignets, hanches, position et taille dans le cadre ;
  - visage (type FaceMesh avec coefficients d'expression) : rotation de la tête, ouverture de la bouche, clignement.
- Sortie : une structure `Pose` (rotation tête, rotation buste, angles des deux bras, ouverture bouche, yeux gauche/droit, position x/y et échelle dans le cadre, indice de confiance).
- Filtrage anti-tremblement (filtre One Euro) sur chaque valeur.
- Perte de tracking (confiance basse pendant plus de 0,5 s) : retour progressif vers la pose neutre.
- Le choix exact des fichiers de modèles est validé par un essai rapide en début d'implémentation (voir section 9).

### 5.3 Avatar et skin (`mcv-avatar`, `mcv-skin`)

- Modèle de joueur Minecraft standard : tête, buste, 2 bras, 2 jambes, avec la seconde couche (chapeau, veste). Variantes bras 4 px (classic) et 3 px (slim), détectées depuis les métadonnées du skin.
- Formats de skin acceptés : PNG 64x64, et ancien format 64x32 converti.
- Rendu en pixels nets (filtrage "nearest"), fidèle au jeu.
- Bouche et clignement : modification de quelques pixels de la texture du visage (bouche ouverte / fermée, yeux ouverts / fermés). Règle (choix de Claude) : les zones des yeux et de la bouche sont proposées par une détection simple sur la face 8x8 du skin, et l'utilisateur peut les corriger dans les réglages en cliquant les pixels concernés sur une vue agrandie du visage. Yeux fermés = pixels remplacés par la couleur de peau voisine ; bouche ouverte = pixels assombris. Si aucune zone n'est définie ou détectée, la partie concernée n'est simplement pas animée. Les faces entièrement dessinées à la main sont en v2.
- Récupération par pseudo : API Mojang (pseudo -> UUID -> profil -> URL de texture). Mise en cache locale dans `%LOCALAPPDATA%\MinecraftVTubing\skins\`. L'app démarre hors ligne avec le dernier skin en cache, ou un skin neutre généré par le code si le cache est vide.
- Pseudo par défaut au premier lancement : `Izouku`.

### 5.4 Rendu (`mcv-render`)

- wgpu (backend DirectX 12). Une seule passe : décor en plein écran, puis avatar.
- Sortie 1280x720 à 30 fps par défaut (réglable : 640x360, 1920x1080 ; 15 / 30 / 60 fps).
- Cadrage par défaut : plan buste. Les jambes sont rendues mais hors cadre la plupart du temps.
- L'avatar se déplace et change de taille dans le cadre selon la position de l'utilisateur, avec des limites pour rester visible.
- Effet miroir réglable. Le miroir s'applique à l'aperçu ; la sortie destinée à la caméra virtuelle n'est pas inversée (un réglage dédié sera ajouté au jalon 3).

### 5.5 Caméra virtuelle (`mcv-vcam`, `mcv-ipc`)

- API Windows 11 `MFCreateVirtualCamera`. Pas de pilote noyau.
- `mcv-vcam` est une DLL COM (source Media Foundation) chargée par le service caméra de Windows. Elle est enregistrée une fois par l'installeur (droits admin nécessaires à l'installation uniquement, pas à l'usage).
- La caméra est de type "session" : elle existe tant que l'app tourne et disparaît à la fermeture.
- L'app écrit chaque image dans une mémoire partagée ; la DLL la lit et la sert aux applications. Format NV12 (le plus compatible avec Discord et les navigateurs).
- Si l'app tourne mais ne fournit plus d'image (pause demandée, rendu bloqué), la DLL sert une image fixe "Minecraft VTubing en pause" générée à l'installation, jamais une image de webcam.
- Si l'app se ferme ou plante, la caméra disparaît de Windows (conséquence du type "session") et Discord affiche une caméra déconnectée. C'est accepté en v1 : pas de processus hôte séparé, pas de caméra persistante. (Choix de Claude : plus simple, et aucun risque de fuite.)
- La DLL est volontairement minimale : pas de réseau, pas d'accès disque en dehors de la lecture de l'image de pause, aucune dépendance au rendu ou au tracking.

### 5.6 Interface (`mcv-app`)

Une seule fenêtre egui : aperçu à gauche, réglages à droite.

```
+--------------------------------------+---------------------------+
|                                      | Skin      [Izouku   ] [..]|
|                                      | Webcam    [Logitech  v]   |
|          aperçu en direct            | Décor     [setup-1   v][+]|
|        (ce que voit Discord)         | Sortie    [720p v][30 v]  |
|                                      | Miroir    [x]             |
|                                      | Tracking  bras [x] tête[x]|
|                                      | Lissage   [----o---]      |
| Caméra virtuelle : ACTIVE   31 fps   | [ Pause ]  [ Debug ]      |
+--------------------------------------+---------------------------+
```

- Réglages sauvegardés dans `%APPDATA%\MinecraftVTubing\settings.toml`.
- Réduction dans la zone de notification, l'app continue de tourner en fond.
- Langues : français et anglais.

## 6. Budget de performance

Cible sur un PC de jeu milieu de gamme (GPU dédié), sortie 720p à 30 fps :

- moins de 5 % d'un CPU 8 coeurs ;
- moins de 10 % du GPU ;
- moins de 300 Mo de RAM ;
- latence mouvement -> image inférieure à 100 ms.

Moyens : tracking sur GPU, capture en basse résolution, aucune copie d'image inutile, rendu limité au fps de sortie, tracking mis en veille quand aucune application ne lit la caméra virtuelle.

Ces chiffres sont une proposition de Claude, à mesurer sur la machine de Dylan. Ce sont des cibles, pas des critères bloquants. Si le budget est dépassé, on sacrifie dans cet ordre : fréquence du tracking (15 Hz avec interpolation), puis fréquence du modèle visage, puis résolution de sortie. Le repli CPU n'est utilisé que si DirectML est indisponible.

Les modèles ONNX sont embarqués dans la release (téléchargés et vérifiés au moment du build uniquement, avec leurs fichiers de licence). L'app installée ne télécharge jamais de modèle.

## 7. Sécurité et vie privée

- Cloisonnement de l'image webcam (5.1) : elle ne quitte jamais le thread de tracking.
- Aucun appel réseau, sauf la récupération d'un skin, à la demande : HTTPS uniquement, domaines Mojang fixés en dur (`api.mojang.com`, `sessionserver.mojang.com`, `textures.minecraft.net`), pas de redirection vers un autre domaine, délai maximal, taille maximale de réponse (1 Mo).
- Pseudo validé avant tout appel : 3 à 16 caractères, `[A-Za-z0-9_]`.
- Skin (téléchargé ou fichier local) traité comme une entrée non fiable : vérification PNG, dimensions exactes 64x64 ou 64x32, taille maximale, décodage par un crate Rust sûr.
- Décor choisi par l'utilisateur : mêmes vérifications (formats PNG / JPEG, dimensions maximales 8192x8192).
- Mémoire partagée app <-> DLL : nom non devinable par session, droits limités à l'utilisateur courant et au service caméra, en-tête validé (version, dimensions, taille) avant toute lecture côté DLL. La DLL ne fait jamais confiance aux dimensions annoncées sans les borner.
- `unsafe` limité aux frontières Windows (COM, mémoire partagée), isolé dans `mcv-vcam`, `mcv-ipc` et `mcv-capture`, chaque bloc commenté. `#![forbid(unsafe_code)]` dans les autres crates.
- Modèles ONNX vérifiés par empreinte SHA-256 au chargement.
- CI : `cargo clippy -D warnings`, `cargo test`, `cargo audit`, `cargo deny` (licences et avis de sécurité).
- Releases : binaires construits par GitHub Actions, empreintes SHA-256 publiées. Signature de code : non prévue en v1 (certificat payant), donc SmartScreen affichera un avertissement, documenté dans le README.

## 8. Dépôt et livraison

- Dépôt GitHub public `minecraft-vtubing`, licence MIT. Dépôt : github.com/IzoukuSenpai/minecraft-vtubing.
- README en anglais avec section française : présentation, capture d'écran, installation, crédits (AzurHOSTS pour le développement, Niam pour l'idée d'origine), mention Mojang.
- `SECURITY.md`, `CONTRIBUTING.md`, modèles d'issues.
- Installeur Windows (enregistre la DLL, crée le raccourci, désinstallation propre).

### Jalons

1. **Skin à l'écran** : workspace, fenêtre, rendu du skin Izouku sur un décor, réglages de base.
2. **Le skin bouge** : capture webcam, tracking tête + buste + bras, filtrage, pose neutre de repli.
3. **Caméra virtuelle** : DLL, mémoire partagée, installeur, test dans Discord.
4. **Visage** : bouche et clignement.
5. **Finition** : zone de notification, langues, CI, première release.

Chaque jalon donne une app qui se lance et se teste. Le jalon 3 est le plus risqué techniquement.

## 9. Laissé à la personne qui implémente

- Choix exact des fichiers de modèles ONNX (pose et visage), sous réserve de la licence Apache-2.0 / MIT et du budget de performance. À valider par un essai rapide au début du jalon 2.
- Crate de capture webcam (`nokhwa` ou Media Foundation direct via `windows`).
- Mécanisme exact de synchronisation de la mémoire partagée (événement nommé, compteur d'image).
- Outil d'installeur (Inno Setup, WiX ou NSIS).
- Mapping précis points détectés -> angles des membres, et valeurs par défaut du lissage.
- Organisation interne des threads.

Si l'essai du jalon 3 montre que `MFCreateVirtualCamera` n'est pas utilisable depuis Rust dans un délai raisonnable, revenir vers Dylan avant de changer d'approche (le repli naturel serait un filtre DirectShow, pas OBS).
