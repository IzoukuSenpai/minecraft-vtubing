# Minecraft VTubing - Jalon 3 "Caméra virtuelle" - Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** L'app apparaît comme une webcam nommée "Minecraft VTubing" dans Discord, Teams, Zoom, les navigateurs et OBS sous Windows 11. L'image servie est celle du rendu (décor + skin), jamais inversée (le miroir reste réservé à l'aperçu). Quand l'app ne tourne pas ou ne fournit plus d'image, la caméra sert une image de remplacement intégrée à la DLL.

**Architecture:** Une DLL COM (`mcv-vcam`, source Media Foundation) est enregistrée une fois dans HKLM par l'installeur (UAC une seule fois, à l'installation) et chargée par le service Frame Server de Windows (LocalService, session 0). L'app (utilisateur standard, jamais élevée) crée une caméra virtuelle de type Session / CurrentUser avec `MFCreateVirtualCamera`. Un thread de rendu indépendant de la fenêtre lit l'image du GPU (anneau de 3 tampons), la convertit en NV12 sur CPU et l'écrit dans une section de mémoire partagée créée par la DLL avec une DACL limitée à LocalService et à l'utilisateur. La DLL cadence à 30 fps, copie la dernière image stable dans un tampon Media Foundation, ou sert l'image de remplacement si le battement de coeur de l'app est périmé.

**Tech Stack:** Rust stable ; crate `windows` (version épinglée avec `=`, features minimales par crate) ; `wgpu` 30 existant ; `sha2` pour le hachage de noms ; Inno Setup 6 existant ; aucun nouveau crate lourd dans la DLL (pas de `tokio`, `image`, `serde`).

**Spec:** `docs/superpowers/specs/2026-12-03-minecraft-vtubing-design.md` (sections 5.4, 5.5, 5.6, 6, 7, 8). Recherche : `.superpowers/sdd/2026-12-03-jalon-2-le-skin-bouge/m3-vcam-research.md` (toute ligne UNCONFIRMED de la recherche est traitée ci-dessous par une étape de validation de la Tâche 1, jamais comme une hypothèse).

## Écarts à la spec (Spec amendments, à approuver par le propriétaire du projet)

Chaque écart est rendu nécessaire par la recherche ou par la sécurité. Aucun n'est appliqué sans accord.

1. **Installeur en mode administrateur, installation machine entière.** Spec 5.5 : "droits admin à l'installation uniquement". Le plan garde ce principe (une seule élévation UAC, à l'installation ; l'app ne tourne jamais élevée) mais passe `PrivilegesRequired=admin` et installe aussi l'exe de l'app dans `Program Files`, pas seulement la DLL. Raison de sécurité : l'étape élevée (écriture HKLM) exécute `mcv-vcam-setup.exe`, qui doit se trouver dans un dossier non modifiable par un utilisateur standard, sinon un processus utilisateur pourrait le remplacer et obtenir une élévation de privilèges (lors de l'installation ou, pire, de la désinstallation). Une installation par utilisateur (0.2.0) existante est détectée et son retrait est demandé. Alternative décrite en question ouverte Q1.
2. **Image de remplacement intégrée, pas un fichier.** Spec 5.5 : image "générée à l'installation" et lue sur disque. Le plan la génère par code (`mcv-nv12::render_placeholder`, neutre en langue : logo pixel + symbole de pause) au démarrage du flux de la DLL. Aucun accès disque dans la DLL, aucune dépendance à un fichier modifiable, une seule taille de code pour toutes les résolutions.
3. **La section partagée est créée par la DLL, pas par l'app.** Un utilisateur standard n'a pas `SeCreateGlobalPrivilege` : seule la DLL (LocalService) peut créer un objet `Global\`. L'app l'ouvre puis vérifie propriétaire (LocalService) et DACL exacte avant tout accès (modèle observé chez rbs, voir recherche 4). Conséquence sur "nom non devinable par session" (spec 7) : le nom est dérivé du SID de l'utilisateur et, si le mécanisme retenu par la Tâche 1 permet un canal fiable (S-A, S-B ou S-C), d'un nonce aléatoire. Avec le repli S-D le nom est déterministe ; la barrière réelle est la DACL, pas le nom.
4. **Crates supplémentaires et périmètre de `unsafe`.** Spec 5 liste `mcv-vcam` et `mcv-ipc` ; le plan ajoute `mcv-nv12` (pur, `forbid(unsafe_code)`), `mcv-vcam-client` (cycle de vie de la caméra côté app, `unsafe` COM isolé) et `mcv-vcam-setup` (petit exe élevé : enregistrement HKLM). Spec 7 autorise `unsafe` dans `mcv-vcam`, `mcv-ipc`, `mcv-capture` ; le plan l'étend à `mcv-vcam-client` et `mcv-vcam-setup`. `mcv-app` et `mcv-render` restent `forbid(unsafe_code)`.
5. **Pas de réglage de miroir dédié pour la sortie.** Spec 5.4 : "un réglage dédié sera ajouté au jalon 3". Décision du propriétaire : la sortie n'est jamais inversée, le miroir reste un réglage d'aperçu. Aucun réglage n'est ajouté.
6. **La résolution servie suit le consommateur.** La DLL annonce plusieurs types NV12 (1280x720 en premier, 640x360, 1920x1080) et publie dans la section la taille réellement demandée. L'app redimensionne à la conversion NV12 (CPU). La résolution de sortie de la spec (réglage) reste celle du rendu et de l'aperçu.
7. **Signature de code : toujours absente en v1.** Spec 7 le prévoit déjà ; le plan ajoute qu'une DLL non signée peut être bloquée par Smart App Control / WDAC. C'est documenté honnêtement dans README et SECURITY (Tâche 10), avec un diagnostic dans l'app.
8. **Dossier temporaire `tools/vcam-spike/`** (Tâche 1) : code jetable hors workspace, supprimé en Tâche 10.

## Global Constraints

- Windows 11 uniquement (build 22000 ou plus). Licence MIT. Toute dépendance sous licence permissive déjà listée dans `deny.toml` ; `cargo deny check` reste vert. Le code de la DLL dérivé de VCamSample (MIT, smourier) conserve sa mention de copyright en tête de fichier et dans `THIRD-PARTY-LICENSES.html`.
- **Anti-objectif central inchangé : aucune image de la webcam ne sort de l'app.** La caméra virtuelle ne reçoit que le rendu synthétique (décor + skin) ; en cas d'erreur, de pause, d'absence de l'app ou de section invalide, la DLL sert l'image de remplacement, jamais autre chose.
- **Sécurité d'abord (règle AzurHOSTS), moindre privilège partout.** L'app ne s'élève jamais. Seule `mcv-vcam-setup` s'exécute élevée, uniquement lancée par l'installeur lui-même élevé, sans argument libre (voir Tâche 9). La DLL tourne dans `svchost.exe` (LocalService) : un plantage prive toutes les applications de leur caméra, donc : aucun `unwrap`/`expect`/indexation non bornée dans `mcv-vcam`, `catch_unwind` à chaque frontière COM et à chaque export, retour `E_UNEXPECTED`, pas de `panic = "abort"` pour ce crate, aucune initialisation lourde à la création des objets, aucun thread vivant après le dernier `Release`/`Shutdown`.
- **Entrées bornées et validées.** Tout octet venant de la section partagée est hostile : version, `header_len`, dimensions (paires, entre 16 et 1920 x 1080), taille d'emplacement, index, compteurs sont validés avant toute lecture ; aucun calcul d'offset sans `checked_*` ; aucune lecture hors de la section.
- La DLL n'exporte que `DllGetClassObject` et `DllCanUnloadNow` (pas de `DllRegisterServer`, pas de `DllMain` utile). Pas de réseau, pas de fichier (ni lecture ni écriture), pas de journal sur disque : ETW seulement. Vérifié par un test d'exports et par un garde-fou `grep` en CI (Tâche 10).
- `unsafe` : autorisé uniquement dans `mcv-ipc` (module `win`), `mcv-vcam`, `mcv-vcam-client`, `mcv-vcam-setup` ; un bloc par appel, chacun précédé d'un commentaire `// SAFETY:` qui énonce l'invariant. `[workspace.lints.rust] unsafe_code = "forbid"` ne peut pas être levé crate par crate : ces quatre crates n'héritent donc pas de `[lints] workspace = true` et déclarent leur propre table `[lints.rust] unsafe_code = "deny"` (plus les mêmes lints clippy que le workspace), avec `#![deny(unsafe_code)]` et `#[allow(unsafe_code)]` limité aux modules de frontière. Tous les autres crates gardent `forbid`. Un garde-fou CI vérifie qu'aucun autre fichier ne contient `unsafe`.
- Dépendance `windows` épinglée `=<version>` (0.101.0 d'après la recherche, à confirmer en Tâche 1), `Cargo.lock` versionné, `cargo build --locked` en release. Features minimales par crate.
- Compilation locale : le PC de développement compile et exécute désormais les binaires (le contrôle d'applications qui bloquait les exes a été désactivé par l'utilisateur) ; les essais manuels de la caméra se font donc sur ce PC. La CI (GitHub Actions `windows-latest`) ne peut pas tester la caméra elle-même (pas de Frame Server utilisable) : elle exécute tout ce qui est pur, plus les tests Windows qui n'exigent ni Frame Server ni objet `Global\`.
- Workflows : actions épinglées par SHA (déjà en place, tout nouvel `uses:` l'est aussi avec le tag en commentaire), aucun `${{ }}` dans un bloc `run:` (passer par `env:`), `permissions: contents: read` par défaut.
- Aucun secret, aucune télémétrie, aucun accès réseau ajouté.
- Chaque message de commit se termine par la ligne `Developped by AzurHOSTS.com and powered by AzurWare.fr.` et ne contient aucune ligne `Co-Authored-By`. Aucun tiret cadratin dans le code, les textes, les messages de commit ni les documents.
- CI verte exigée : `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (et `-p mcv-app --features smoke`), `cargo test --workspace`, lancement smoke, build release, `cargo deny check`.
- Prérequis : le jalon 2 est livré (tracker, `Pose` réelle, version 0.2.0). Les Tâches 2, 3 et 7 n'en dépendent pas et peuvent démarrer tout de suite.

## Shared constants (une seule source : `crates/mcv-ipc/src/ids.rs`, Tâche 3)

```rust
pub const CAMERA_NAME: &str = "Minecraft VTubing";
/// GUID généré une fois (`[guid]::NewGuid()`), puis figé. Même valeur dans la DLL, le client, le setup et l'installeur.
pub const VCAM_CLSID_STR: &str = "{........-....-....-....-............}";
pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
pub const MIN_DIM: u32 = 16;
pub const SLOT_COUNT: usize = 3;
pub const HEARTBEAT_TIMEOUT_MS: u64 = 500;
```

Un test (`ids_are_consistent`) vérifie que `VCAM_CLSID_STR` est un GUID valide et que le `.iss` (Tâche 9) contient la même valeur.

## Review Focus

1. **Plantage ou blocage de la DLL dans le Frame Server** : un `panic`, un `unwrap`, un thread qui survit au déchargement ou un verrou tenu pendant un appel COM prive tout le système de caméras. Tests : Tâche 5 (`every_export_survives_panic`, `shutdown_joins_pacing_thread`, `dll_can_unload_after_last_release`), checklist manuelle de la Tâche 5.
2. **Section partagée hostile ou corrompue** (en-tête aléatoire, dimensions géantes, `seq` impair pour toujours, section plus petite que prévu) : jamais de lecture hors bornes, repli sur l'image de remplacement. Tests : Tâche 3 (`fuzz_header_never_panics_or_overreads`, `stuck_odd_seq_gives_up`, `huge_dims_rejected`).
3. **DACL trop ouverte ou usurpation de section** : la DACL contient exactement LocalService et le SID autorisé ; l'app refuse une section dont le propriétaire n'est pas LocalService ou dont la DACL contient autre chose. Tests : Tâche 3 (`dacl_contains_only_expected_aces`), Tâche 4 (`open_verified_rejects_foreign_owner`, `open_verified_rejects_extra_ace`).
4. **Chemin de la DLL détourné** (jonction, lien symbolique, dossier hors Program Files) : l'étape élevée refuse. Tests : Tâche 3 (`path_policy_*`), Tâche 9 (`setup_refuses_junction_outside_program_files`).
5. **Fenêtre masquée ou réduite** : la caméra continue de recevoir des images à la cadence voulue. Tests : Tâche 7 (`worker_renders_with_ui_hidden`), Tâche 8, checklist manuelle (minimiser 5 minutes, Discord).
6. **Image réelle ou ancienne qui "colle"** : app fermée, plantée, en pause, ou rendu bloqué : la DLL passe à l'image de remplacement en moins de 1 s. Tests : Tâche 3 (`heartbeat_staleness`), Tâche 5 (`stale_heartbeat_serves_placeholder`), checklist manuelle.
7. **La sortie n'est jamais inversée** : le miroir n'est appliqué qu'à l'aperçu. Tests : Tâche 7 (`output_is_never_mirrored`), Tâche 8 (`mirror_setting_does_not_reach_the_sink`).
8. **Couleurs et orientation corrects chez le consommateur** (matrice BT.601 plage limitée déclarée dans le type média ; image à l'endroit). Tâche 2 (vecteurs de test), Tâche 5 (attributs du type), checklist manuelle avec mire.

---

## File Structure

```
tools/vcam-spike/                    Tâche 1, jetable, hors workspace (supprimé en Tâche 10)
  Cargo.toml  (avec sa propre table [workspace])
  src/lib.rs        cdylib de test : source MF minimale + sondes
  src/bin/app.rs    exe de test non élevé : MFCreateVirtualCamera
  register.ps1, unregister.ps1       scripts d'essai (élevés)
crates/mcv-nv12/                     Tâche 2, nouveau, forbid(unsafe_code)
  src/lib.rs        Nv12Error, nv12_len
  src/convert.rs    rgba_to_nv12, rgba_to_nv12_scaled
  src/placeholder.rs render_placeholder (+ police 5x7 intégrée)
crates/mcv-ipc/                      Tâches 3 et 4, nouveau
  src/lib.rs        réexports
  src/ids.rs        constantes partagées
  src/layout.rs     disposition de la section, validation
  src/ring.rs       FrameWriter, FrameReader (seqlock sur &[AtomicU64])
  src/policy.rs     SDDL de la DACL, validation de SID
  src/path_policy.rs  chemin final, "dans Program Files"
  src/win/          (feature "win", unsafe autorisé) section.rs, sid.rs, broker.rs
crates/mcv-vcam/                     Tâche 5, nouveau cdylib (mcv_vcam.dll)
  src/lib.rs        exports COM, catch_unwind
  src/factory.rs    IClassFactory, IMFActivate
  src/source.rs     IMFMediaSourceEx + états
  src/stream.rs     IMFMediaStream2, cadence, copie d'image
  src/types.rs      types média NV12 / RGB32, attributs
  src/frames.rs     FrameSource (trait) : section, placeholder
  tests/exports.rs  exports exactement {DllGetClassObject, DllCanUnloadNow}
crates/mcv-vcam-client/              Tâche 6, nouveau (unsafe COM isolé)
  src/lib.rs        VcamController, VcamStatus, VcamError
  src/backend.rs    MfBackend (réel) et trait VirtualCameraBackend
crates/mcv-render/src/readback.rs    Tâche 7, ReadbackRing, Readback
crates/mcv-app/src/render_worker.rs  Tâche 7, thread de rendu
crates/mcv-app/src/link.rs           Tâche 8, FrameLink (section -> NV12 -> écriture)
crates/mcv-app/src/{app.rs,ui.rs,i18n.rs,settings.rs,smoke.rs,main.rs}  Tâches 7 et 8
crates/mcv-vcam-setup/               Tâche 9, nouveau exe élevé (unsafe isolé)
installer/minecraft-vtubing.iss      Tâche 9
.github/workflows/{ci.yml,release.yml}  Tâches 9 et 10
scripts/check-unsafe.ps1, scripts/check-vcam-forbidden-apis.ps1  Tâche 10
README.md, SECURITY.md, Cargo.toml (0.3.0), about.toml  Tâche 10
```

## Ordre et parallélisme

```
Tâche 1 (spike, go / no-go) ---------------------------+
Tâche 2 (nv12)      ] indépendantes entre elles, de la Tâche 1 et du reste : lançables tout de suite
Tâche 3 (ipc pur)   ]
Tâche 7 (rendu thread) ]
Tâche 4 (ipc win)  : après 3 et verdict de 1
Tâche 6 (client)   : après 3 (ids seulement), parallèle avec 4 et 5, verdict de 1
Tâche 5 (DLL)      : après 2, 3, 4 et verdict de 1
Tâche 8 (app)      : après 4, 6, 7 (et 2)
Tâche 9 (setup + installeur) : crate setup parallèle dès verdict de 1 ; installeur après 5
Tâche 10 (CI, docs, release) : en dernier
```

Les Tâches 2, 3 et 7 sont sans risque quel que soit le verdict de la Tâche 1 (conversion et thread de rendu réutilisables même si on change d'approche). Les Tâches 4, 5, 6, 9 sont conditionnées au GO de la Tâche 1.

---

### Task 1: Spike de dé-risquage sur un vrai Windows 11 (go / no-go)

Répondre, avec le moins de code possible, à tout ce que la recherche marque UNCONFIRMED. Machine d'essai : le PC de développement (Windows 11, build à noter). Aucun code de ce dossier n'entre dans l'app.

**Files:**
- Create: `tools/vcam-spike/Cargo.toml` (table `[workspace]` vide pour rester hors du workspace racine), `src/lib.rs`, `src/bin/app.rs`, `register.ps1`, `unregister.ps1`
- Create (non versionné) : `.superpowers/sdd/2026-12-03-jalon-2-le-skin-bouge/m3-spike-report.md` (rapport de résultats, tableau P1 à P14)

**Interfaces:**
- Consumes: rien du workspace.
- Produces: un verdict écrit (GO / GO avec repli / NO-GO), le mécanisme d'identité retenu (S-A, S-B, S-C ou S-D), la version exacte de `windows` et la liste de features qui compile.

Le spike est la seule tâche autorisée à écrire un journal sur disque depuis la DLL (`C:\ProgramData\mcv-spike\probe.log`, dossier créé par `register.ps1` avec droit de modification pour LocalService, supprimé par `unregister.ps1`). Rien de cela ne passe dans `mcv-vcam`.

Contenu minimal :
- `lib.rs` : cdylib exportant `DllGetClassObject` et `DllCanUnloadNow`. Une classe `IMFActivate` qui crée une source (`IMFMediaSourceEx`, `IMFMediaEventGenerator`, `IKsControl`, `IMFGetService`) avec un flux (`IMFMediaStream2`) servant un motif NV12 1280x720 à 30 fps (dégradé qui se déplace, pour voir si l'image est vivante et à l'endroit). Sondes activées par une valeur REG_DWORD `HKLM\SOFTWARE\MinecraftVTubingSpike\Mode`.
- `app.rs` : exe non élevé : `CoInitializeEx` MTA, `MFStartup`, `MFCreateVirtualCamera(SoftwareCameraSource, Session, CurrentUser, "Minecraft VTubing (spike)", clsid, None)`, `Start`, attente d'une touche, `Remove`, `Shutdown`. Affiche chaque HRESULT en hexadécimal. Arguments : `--hold-seconds <n>`, `--kill-self` (se termine brutalement pour P9).
- `register.ps1` (à lancer dans un PowerShell administrateur) : copie la DLL dans `C:\Program Files\MCVSpike\`, écrit `HKLM\Software\Classes\CLSID\{clsid}\InprocServer32` (défaut = chemin, `ThreadingModel=Both`), crée le dossier de journal. `unregister.ps1` annule tout.

- [ ] **Step 1: Environnement.** Noter dans le rapport : build Windows (`winver`), état de Smart App Control (`HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy`, valeur `VerifiedAndReputablePolicyState` : 0 éteint, 1 actif, 2 évaluation), réglage Confidentialité > Caméra (accès des applications de bureau), version des applications testées (Discord, Teams, Zoom, Chrome, Edge, Firefox, OBS).
- [ ] **Step 2: Compilation (P12).** Compiler le spike en local avec `windows =0.101.0` (ou la dernière version disponible, notée) : confirmer la signature de `MFCreateVirtualCamera`, la présence de `MFIsVirtualCameraTypeSupported`, des interfaces `IMFMediaSourceEx`, `IMFMediaStream2`, `IMFActivate`, `IKsControl`, des constantes `MF_DEVICESTREAM_*` et `KSCATEGORY_*`, le comportement de `#[implement]` (exigence `Send + Sync`), et noter la liste de features minimale qui compile. Reporter les écarts avec la recherche.
- [ ] **Step 3: Cœur du go / no-go.** Pour chacune des sondes, relever le résultat (HRESULT, capture d'écran ou note) dans le rapport :
  - **P1** App non élevée, DLL sous `C:\Program Files\MCVSpike\`, enregistrement HKLM : `Start` réussit-il avec Session + CurrentUser ? (essai avec `whoami /groups` montrant un token non élevé)
  - **P2** Enregistrement HKCU seul : `Start` échoue-t-il (0x80070003 attendu) ? Confirme la nécessité de HKLM.
  - **P3** DLL sous `C:\Users\...` : échec (0x80070005 attendu) ? DLL sous Program Files sans modifier son ACL : LocalService la lit-il (héritage par défaut) ?
  - **P4** Visibilité et image : application Caméra Windows, Chrome (page `getUserMedia` locale, choix NV12), Edge, Firefox, OBS (source Capture vidéo), **Discord** (Paramètres > Voix et vidéo : aperçu, puis un vrai appel de test à deux comptes), Teams, Zoom, Meet. Relever pour chacune : liste le périphérique, affiche une image, à l'endroit, couleurs correctes, fluide.
  - **P5** Deux applications lisent la caméra en même temps (Caméra Windows + Chrome) : fonctionne-t-il ?
- [ ] **Step 4: Identité de l'utilisateur (le point non résolu de la recherche).** Tester dans cet ordre, s'arrêter au premier mécanisme qui fonctionne, mais consigner les autres si peu coûteux :
  - **S-A (préféré, aucun canal supplémentaire) : P6** Dans `ActivateObject`, `CreateStream`/`Start` et le thread du flux, journaliser : SID et session du token du processus, `OpenThreadToken(OpenAsSelf=false)` (le Frame Server usurpe-t-il l'utilisateur appelant ?), et le dump complet des attributs de l'`IMFActivate` et de `GetSourceAttributes` (lien symbolique du périphérique, nom, etc.). Si un SID utilisateur fiable y figure (token d'usurpation), S-A est retenu.
  - **S-B : P7** `IMFVirtualCamera::AddProperty` avec une `DEVPROPKEY` personnalisée (SID de l'app + nonce) : l'appel réussit-il sans admin ? La DLL peut-elle relire la propriété via le lien symbolique de son périphérique (`CM_Get_Device_Interface_Property`) en LocalService ? Valide aussi que le lien symbolique est bien fourni à la DLL.
  - **S-C : P8** Courtier par canal nommé : la DLL (au démarrage du flux) crée `\\.\pipe\MinecraftVTubing.Broker.v1` (`FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, DACL en connexion pour Authenticated Users) ; l'app s'y connecte ; la DLL appelle `ImpersonateNamedPipeClient` (LocalService a `SeImpersonatePrivilege`), lit le SID du client, puis crée la section. Questions : la DLL est-elle instanciée avant qu'un consommateur ouvre la caméra ? (si non, l'app doit-elle s'ouvrir elle-même comme lecteur pour forcer le chargement ?) ; combien de temps la DLL reste-t-elle chargée sans consommateur ?
  - **S-D (repli mono-utilisateur) : P9** SID de l'utilisateur d'installation écrit par l'installeur dans `HKLM\SOFTWARE\MinecraftVTubing\AllowedSids` (REG_MULTI_SZ), lu par la DLL. Sert de filet de sécurité ; documenter la limite (autres comptes Windows : commande `mcv-vcam-setup allow-user` élevée).
- [ ] **Step 5: Section partagée (P10).** Avec le SID obtenu : la DLL crée `Global\MCV-spike-<hash>` avec la DACL `O:LSD:P(A;;0xF001F;;;LS)(A;;0x20007;;;<SID>)` ; l'app non élevée l'ouvre en `FILE_MAP_WRITE | READ_CONTROL`, lit le propriétaire et la DACL (`GetSecurityInfo`) et compare. Vérifier : (a) un second compte Windows standard ne peut pas l'ouvrir ; (b) l'app seule ne peut pas créer un objet `Global\` (confirme l'absence de `SeCreateGlobalPrivilege`) ; (c) l'app peut-elle écrire et la DLL lire en direct ; (d) le bug `READ_CONTROL` signalé par rbs est évité ; (e) recréation après déchargement/rechargement de la DLL tant que l'app tient un handle ouvert.
- [ ] **Step 6: Cycle de vie (P11).** (a) `taskkill /f` de l'app : la caméra disparaît-elle de Discord et de l'application Caméra ? Que voit Discord (image figée, caméra déconnectée) ? (b) `Remove` préventif au démarrage suivant : sans effet ou erreur ? (c) Après remplacement de la DLL par une autre version : le Frame Server garde-t-il l'ancienne ? `sc stop FrameServer` suffit-il (sans consommateur actif) ? (d) La DLL reste-t-elle chargée dans `svchost.exe` après la fermeture de tous les lecteurs (Process Explorer / `tasklist /m mcv_spike.dll`) ?
- [ ] **Step 7: Formats (P13).** NV12 seul, puis NV12 + RGB32 : quelles applications exigent RGB32 ? Observer si Chrome/Teams demandent `IMFSampleAllocatorControl` ou `SetD3DManager` (compter les appels, ne pas implémenter). Vérifier les couleurs avec une mire (barres) : matrice BT.601 plage limitée déclarée (`MF_MT_YUV_MATRIX`, `MF_MT_VIDEO_NOMINAL_RANGE`) rend-elle les bonnes couleurs dans chaque application ?
- [ ] **Step 8: Confidentialité et Smart App Control (P14).** (a) Couper l'accès caméra des applications de bureau dans Paramètres > Confidentialité : `MFCreateVirtualCamera` renvoie-t-il `E_ACCESSDENIED` (0x80070005) ? Noter l'URI de réglage qui ouvre la bonne page (`ms-settings:privacy-webcam`). (b) Si une machine avec Smart App Control actif est disponible (sinon le noter comme non testé et le garder en case manuelle de la Tâche 10) : la DLL non signée est-elle chargée ? Quel message ? Quel événement dans le journal Code Integrity ?
- [ ] **Step 9: Rapport et verdict.** Écrire `m3-spike-report.md` (tableau P1 à P14 : question, méthode, résultat, preuve) et conclure :

| Condition | Verdict |
|---|---|
| P1 réussit ET P4 réussit au moins pour Caméra Windows, Chrome, OBS et Discord (aperçu) ET un mécanisme d'identité S-A, S-B, S-C ou S-D fonctionne avec la DACL stricte (P10) | **GO** (mécanisme retenu = le premier qui marche dans l'ordre S-A, S-B, S-C, S-D) |
| Tout vrai sauf Discord ne voit pas la caméra ou affiche du noir | Essayer RGB32 en plus, `IMFSampleAllocatorControl`, 30 fps fixe ; si toujours non : **NO-GO partiel**, revenir vers le propriétaire |
| P1 échoue en non élevé (élévation exigée pour Start) | **NO-GO** : ne pas lancer l'app élevée ; revenir vers le propriétaire. Repli de la spec (section 9) : filtre DirectShow, pas OBS |
| Aucun mécanisme d'identité ne marche sans ouvrir la DACL à un groupe large | **NO-GO** pour la DACL stricte ; le seul repli acceptable sans décision du propriétaire est S-D (mono-utilisateur). Toute DACL avec `INTERACTIVE` ou `Users` exige l'accord explicite du propriétaire |

  Le contrôleur lit le rapport et tranche avant de lancer les Tâches 4, 5, 6 et 9.

- [ ] **Step 10: Commit** `chore(spike): essai jetable de la camera virtuelle MF` (le rapport reste hors dépôt)

```
chore(spike): essai jetable de la camera virtuelle MF

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Tests / validation :** entièrement manuels (case à cocher par sonde dans le rapport). CI : le dossier `tools/vcam-spike/` est hors workspace donc ignoré par `cargo test --workspace` ; sa seule vérification CI est qu'il ne casse pas `cargo metadata` du workspace racine.
**Acceptance :** rapport complet, verdict écrit, version `windows` et features notées, mécanisme d'identité choisi, repli documenté.

---

### Task 2: `mcv-nv12` - conversion RGBA vers NV12 et image de remplacement

Crate pur, sans `unsafe`, entièrement testable en CI. Indépendant de la Tâche 1.

**Files:**
- Create: `crates/mcv-nv12/Cargo.toml` (`[lints] workspace = true`), `src/lib.rs`, `src/convert.rs`, `src/placeholder.rs`

**Interfaces:**
- Consumes: rien.
- Produces:

```rust
#![forbid(unsafe_code)]

pub const MAX_DIM: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Nv12Error {
    #[error("zero dimension")] ZeroDimension,
    #[error("odd dimension")] OddDimension,        // NV12 exige largeur et hauteur paires
    #[error("dimension too large")] TooLarge,
    #[error("buffer too small")] BufferTooSmall,
    #[error("bad stride")] BadStride,
}

/// Taille en octets d'une image NV12 : largeur * hauteur * 3 / 2. Erreur si dimension nulle, impaire ou > MAX_DIM.
pub fn nv12_len(width: u32, height: u32) -> Result<usize, Nv12Error>;

/// RGBA 8 bits (octets sRGB tels que rendus, alpha ignoré) vers NV12, BT.601 plage limitée.
/// `rgba_stride` en octets (>= width * 4). `dst` doit faire exactement `nv12_len`.
pub fn rgba_to_nv12(rgba: &[u8], width: u32, height: u32, rgba_stride: usize, dst: &mut [u8]) -> Result<(), Nv12Error>;

/// Idem avec changement de taille (filtrage bilinéaire, chemin rapide si tailles égales).
pub fn rgba_to_nv12_scaled(
    rgba: &[u8], src_width: u32, src_height: u32, rgba_stride: usize,
    dst: &mut [u8], dst_width: u32, dst_height: u32,
) -> Result<(), Nv12Error>;

/// Image de remplacement neutre en langue : fond sombre, logo pixel "bloc", texte "MINECRAFT VTUBING"
/// (police 5x7 intégrée, majuscules), symbole de pause. Déterministe, sans allocation hors `dst`.
pub fn render_placeholder(width: u32, height: u32, dst: &mut [u8]) -> Result<(), Nv12Error>;
```

Formules : `Y = 16 + ((66R + 129G + 25B + 128) >> 8)`, `U = 128 + ((-38R - 74G + 112B + 128) >> 8)`, `V = 128 + ((112R - 94G - 18B + 128) >> 8)`, U et V calculés sur la moyenne des 2x2 pixels. Les octets sRGB sont convertis tels quels (pratique vidéo standard). Les dimensions sont validées avant toute indexation, aucun `as` non borné sur des tailles, calculs en `u64` puis `usize::try_from`.

- [ ] **Step 1: Tests**

```rust
#[test] fn known_colors_match_bt601_limited()        // noir (16,128,128), blanc (235,128,128), rouge (82,90,240), vert (145,54,34), bleu (41,240,110), tolérance 1
#[test] fn nv12_len_matches_formula()                // 1280x720 -> 1_382_400 ; 640x360 ; 1920x1080
#[test] fn odd_dimensions_rejected()
#[test] fn zero_and_huge_dimensions_rejected()       // 0, 4098, u32::MAX : Err, sans panique ni allocation géante
#[test] fn short_buffers_rejected()                  // src ou dst trop court : Err(BufferTooSmall)
#[test] fn stride_larger_than_width_is_honoured()    // padding ignoré, résultat identique à stride serré
#[test] fn stride_smaller_than_width_rejected()
#[test] fn chroma_is_average_of_2x2()                // damier noir/blanc -> U = V = 128, Y alternés
#[test] fn gradient_roundtrip_stays_close()          // NV12 -> RGB de référence (fonction de test) à moins de 3 niveaux près
#[test] fn scaled_same_size_equals_unscaled()
#[test] fn scaled_down_and_up_have_correct_length()  // 1280x720 -> 640x360 et 1920x1080
#[test] fn scaled_uniform_color_stays_uniform()
#[test] fn placeholder_is_deterministic_and_nonblank() // empreinte (hash) stable pour 1280x720 ; Y non uniforme
#[test] fn placeholder_supports_all_advertised_sizes() // 640x360, 1280x720, 1920x1080
#[test] fn placeholder_is_upright()                  // la ligne du texte est dans la moitié supérieure d'un repère connu (pixels blancs attendus dans une zone donnée)
#[test] fn conversion_speed_is_reported()            // 1280x720 x 100 : affiche ms/image, toujours réussi (la valeur va dans le rapport ; cible < 3 ms en release)
```

- [ ] **Step 2: Lancer, vérifier l'échec** (stubs compilables ; `cargo test -p mcv-nv12`)
- [ ] **Step 3: Implémenter** (boucles scalaires simples et auto-vectorisables, aucun `unsafe`, aucune allocation par image)
- [ ] **Step 4: Lancer, vérifier le succès ; `cargo clippy -p mcv-nv12 --all-targets -- -D warnings`** ; reporter le temps de conversion mesuré en release
- [ ] **Step 5: Commit**

```
feat(nv12): conversion RGBA vers NV12 et image de remplacement

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Unit-testable en CI :** tout. **Manuel :** aspect de l'image de remplacement dans la checklist de la Tâche 10.
**Acceptance :** tous les tests verts, `forbid(unsafe_code)`, conversion 720p mesurée, aucune dépendance autre que `thiserror`.

---

### Task 3: `mcv-ipc` (partie pure) - en-tête, validation, seqlock, DACL, politique de chemin

Aucun `unsafe`, aucune dépendance Windows dans cette partie (feature `win` désactivée par défaut, ajoutée en Tâche 4). Indépendante de la Tâche 1 sauf le choix de la forme de nonce, sans impact sur ce code. Cette tâche commence par un commit de squelette (`ids.rs` + `layout.rs` avec les types) pour débloquer la Tâche 6.

**Files:**
- Create: `crates/mcv-ipc/Cargo.toml` (feature `win = []` vide pour l'instant ; `[lints] workspace = true` tant que `win/` n'existe pas), `src/lib.rs`, `src/ids.rs`, `src/layout.rs`, `src/ring.rs`, `src/policy.rs`, `src/path_policy.rs`
- Dépendances : `thiserror`, `sha2` (hash de nom de section)

**Interfaces:**
- Consumes: constantes de "Shared constants".
- Produces:

```rust
// ids.rs
pub fn section_name(user_sid: &str, nonce: Option<&[u8; 16]>) -> String;   // "Global\\MCV-v1-" + 32 hex de sha256(sid || nonce)

// layout.rs  (tout est un tableau de mots u64, little-endian ; aucune struct #[repr(C)] lue par cast)
pub const HEADER_LEN: usize = 256;        // 32 mots
pub const SLOT_HEADER_LEN: usize = 64;    // 8 mots : seq, width, height, frame_id, ...
pub const fn slot_stride() -> usize;      // SLOT_HEADER_LEN + nv12 max (1920x1080) arrondi à 4096
pub const fn section_len() -> usize;      // HEADER_LEN + SLOT_COUNT * slot_stride()  (~9,3 Mo)
pub const MAGIC: u64;                     // "MCVVCAM1"

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dims { pub width: u32, pub height: u32 }
impl Dims { pub fn validate(self) -> Result<Dims, IpcError>; pub fn nv12_len(self) -> usize; }  // paires, MIN_DIM..=MAX

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IpcError { BadMagic, BadVersion, BadHeaderLen, BadDims, BadSlot, SectionTooSmall, Torn, Stale, NoFrame }

// ring.rs
pub struct SharedFrames<'a> { /* &'a [AtomicU64], longueur validée == section_len()/8 */ }
impl<'a> SharedFrames<'a> {
    pub fn new(words: &'a [AtomicU64]) -> Result<Self, IpcError>;     // vérifie la longueur seulement
    pub fn initialize(&self);                                        // côté créateur (DLL) : écrit magic, version, header_len, remet les compteurs à 0
    pub fn validate_header(&self) -> Result<(), IpcError>;           // magic, version, header_len, bornes
    pub fn writer(&self) -> Result<FrameWriter<'a>, IpcError>;       // valide l'en-tête
    pub fn reader(&self) -> Result<FrameReader<'a>, IpcError>;
}

pub struct FrameWriter<'a> { .. }   // côté app
impl FrameWriter<'_> {
    /// Écrit une image NV12 dans l'emplacement libre (jamais celui annoncé "dernier"), seqlock, puis publie.
    pub fn publish(&mut self, dims: Dims, nv12: &[u8]) -> Result<u64, IpcError>;   // renvoie frame_id
    pub fn heartbeat(&self);                       // incrémente le battement (appelé au moins toutes les 100 ms)
    pub fn set_paused(&self, paused: bool);
    pub fn requested_dims(&self) -> Option<Dims>;  // taille demandée par la DLL (validée, sinon None)
    pub fn reader_count(&self) -> u32;             // lecteurs actifs annoncés par la DLL (borné)
}

pub struct FrameReader<'a> { .. }   // côté DLL
pub struct FrameMeta { pub dims: Dims, pub frame_id: u64 }
impl FrameReader<'_> {
    /// Copie la dernière image stable dans `dst` (au moins `nv12_len`). Réessaie au plus 3 fois ; Err(Torn) sinon.
    pub fn read_latest(&mut self, dst: &mut [u8]) -> Result<FrameMeta, IpcError>;
    /// true si le battement n'a pas changé depuis HEARTBEAT_TIMEOUT_MS (horloge locale de la DLL, jamais l'heure écrite par l'app) ou si `paused`.
    pub fn is_stale(&mut self, now: std::time::Instant) -> bool;
    pub fn publish_requested(&self, dims: Dims);   // la DLL annonce la taille négociée
    pub fn reader_started(&self); pub fn reader_stopped(&self);
}

// policy.rs
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError { NoSid, TooManySids, BadSid }
pub const MAX_ALLOWED_SIDS: usize = 4;
pub fn validate_sid_string(sid: &str) -> bool;                     // forme S-1-5-21-... uniquement, longueur bornée
/// "O:LSD:P(A;;0xF001F;;;LS)(A;;0x20007;;;<SID>)..." ; propriétaire LocalService ; DACL protégée ; pas de SACL.
pub fn section_sddl(allowed_sids: &[&str]) -> Result<String, PolicyError>;
pub const USER_MASK: u32 = 0x0002_0007;     // READ_CONTROL | SECTION_MAP_WRITE | SECTION_MAP_READ | SECTION_QUERY
pub const SERVICE_MASK: u32 = 0x000F_001F;  // SECTION_ALL_ACCESS

// path_policy.rs  (logique pure sur des chemins déjà "finaux")
pub fn strip_verbatim(path: &std::path::Path) -> Option<std::path::PathBuf>;   // retire \\?\ ; refuse \\?\UNC\ et les chemins relatifs
/// vrai si `candidate` est exactement `root` ou en dessous, comparaison par composants, insensible à la casse, sans `..`.
pub fn is_inside(root: &std::path::Path, candidate: &std::path::Path) -> bool;
```

Détails de protocole : mots d'en-tête `magic`, `version`, `header_len`, `slot_count`, `slot_stride`, `latest_slot`, `frame_counter` (app), `heartbeat` (app), `paused` (app), `writer_pid` (informatif, jamais utilisé pour décider), `requested_w`, `requested_h`, `reader_count` (DLL). Chaque emplacement : `seq` (impair pendant l'écriture), `width`, `height`, `frame_id`, puis les données. **Les octets d'image sont lus et écrits mot par mot avec `AtomicU64` (`Relaxed`) entourés de barrières `Acquire`/`Release`** : aucune course de données au sens du modèle mémoire de Rust, donc pas d'`unsafe` ici ; le coût (environ 170 000 opérations par image 720p) est négligeable. Les dimensions sont lues dans l'emplacement et revalidées après la lecture de `seq` (cohérentes grâce au seqlock).

- [ ] **Step 1: Tests**

```rust
// layout / validation
#[test] fn section_len_is_bounded_and_aligned()
#[test] fn dims_validation()                          // 0, impair, 15, 1921x1080, 1920x1081, u32::MAX : Err ; 1280x720, 640x360, 1920x1080 : Ok
#[test] fn bad_magic_version_header_len_rejected()
#[test] fn short_words_slice_rejected()               // section plus petite que section_len : Err(SectionTooSmall)
#[test] fn huge_dims_rejected()                       // un emplacement annonçant 65535x65535 n'est jamais lu
#[test] fn slot_index_out_of_range_rejected()         // latest_slot = 7 ou u64::MAX -> Err(BadSlot)
#[test] fn fuzz_header_never_panics_or_overreads()    // 200 000 en-têtes et emplacements pseudo-aléatoires (xorshift fixe) : read_latest / requested_dims / reader_count ne paniquent jamais, ne lisent jamais hors du slice
// seqlock et anneau
#[test] fn publish_then_read_roundtrip()
#[test] fn reader_never_sees_torn_frames()            // thread écrivain (images uniformes de valeur croissante) + thread lecteur 2 s : toute image acceptée est uniforme
#[test] fn stuck_odd_seq_gives_up()                   // seq impair posé à la main : Err(Torn) après 3 essais, sans boucle infinie
#[test] fn writer_never_overwrites_the_latest_slot()
#[test] fn read_before_any_frame_gives_no_frame()
#[test] fn frame_counter_wraparound_is_harmless()     // compteurs près de u64::MAX
#[test] fn heartbeat_staleness()                      // horloge factice : pas de changement depuis 500 ms -> stale ; un battement remet à frais ; paused -> stale tout de suite
#[test] fn requested_dims_ignores_invalid_values()
#[test] fn reader_count_is_bounded()                  // valeur hostile u64::MAX -> plafonnée
#[test] fn publish_rejects_wrong_buffer_length()
// politique
#[test] fn dacl_contains_only_expected_aces()         // chaîne exacte pour 1 SID ; pas de WD, AU, BU, IU, S-1-1-0, S-1-5-11, S-1-5-4
#[test] fn dacl_is_protected_and_owner_is_local_service()   // "O:LS" et "D:P"
#[test] fn sid_validation_rejects_injection()         // "S-1-5-21-1)(A;;GA;;;WD", espaces, chaîne de 10 000 caractères, caractères non ASCII
#[test] fn zero_or_too_many_sids_rejected()
#[test] fn section_name_is_stable_and_nonce_changes_it()
#[test] fn ids_are_consistent()                       // CLSID bien formé
// chemins
#[test] fn path_policy_accepts_program_files_children()
#[test] fn path_policy_rejects_prefix_tricks()        // "C:\Program Files Evil\x", "C:\Program Files\..\Users\x", casse mélangée acceptée
#[test] fn path_policy_rejects_unc_and_relative()     // "\\?\UNC\srv\share", "..\x", "C:x"
#[test] fn strip_verbatim_cases()
```

- [ ] **Step 2: Lancer, vérifier l'échec** (stubs ; `cargo test -p mcv-ipc`)
- [ ] **Step 3: Implémenter** (aucune indexation sans contrôle, `checked_*` pour tous les offsets, mêmes types d'erreur partout)
- [ ] **Step 4: Lancer, vérifier le succès ; clippy `-D warnings`**
- [ ] **Step 5: Commit**

```
feat(ipc): en-tete valide, seqlock, DACL et politique de chemin

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Unit-testable en CI :** tout (tests multi-thread dans un seul processus). **Manuel :** aucun ici.
**Acceptance :** fuzz et seqlock verts, `forbid(unsafe_code)` actif sur cette partie, DACL exacte figée par un test, aucun `unwrap` hors tests.

---

### Task 4: `mcv-ipc` (partie Windows) - section partagée, vérification, identité de l'utilisateur

Dépend du verdict de la Tâche 1 pour le mécanisme d'identité. Le crate passe ici à `[lints.rust] unsafe_code = "deny"` (table propre, pas `workspace = true`) ; `#[allow(unsafe_code)]` seulement sur `mod win`.

**Files:**
- Create: `crates/mcv-ipc/src/win/mod.rs`, `win/section.rs`, `win/sid.rs`, `win/broker.rs` (uniquement si S-C est retenu)
- Modify: `crates/mcv-ipc/Cargo.toml` (feature `win` : dépend de `windows` épinglé, features minimales : `Win32_Foundation`, `Win32_Security`, `Win32_Security_Authorization`, `Win32_System_Memory`, `Win32_System_Threading`, `Win32_Storage_FileSystem` si besoin), `src/lib.rs`

**Interfaces:**
- Consumes: Tâche 3 (`SharedFrames`, `section_sddl`, `section_name`, `section_len`), verdict Tâche 1.
- Produces:

```rust
#[cfg(feature = "win")]
pub mod win {
    /// Vue mappée de la section. `words()` renvoie `&[AtomicU64]` aligné (page), longueur == section_len()/8.
    pub struct Section { /* HANDLE + vue, Drop libère */ }
    impl Section { pub fn words(&self) -> &[std::sync::atomic::AtomicU64]; }

    #[derive(Debug, thiserror::Error)]
    pub enum SectionError { #[error("access denied")] Denied, #[error("not found")] NotFound,
        #[error("owner mismatch")] WrongOwner, #[error("unexpected acl")] UnexpectedAcl,
        #[error("too small")] TooSmall, #[error("os error {0:#x}")] Os(u32) }

    /// Côté DLL : crée (ou rouvre si elle existe déjà et est à nous) la section Global\ avec la DACL de `section_sddl`.
    pub fn create_section(name: &str, allowed_sids: &[&str]) -> Result<Section, SectionError>;

    /// Côté app : ouvre, puis vérifie AVANT tout accès : propriétaire == S-1-5-19 (LocalService) ET DACL == exactement {LocalService: SERVICE_MASK, user_sid: USER_MASK} ET taille >= section_len().
    pub fn open_section_verified(name: &str, user_sid: &str) -> Result<Section, SectionError>;

    pub fn current_user_sid() -> Result<String, SectionError>;        // token du processus courant
    pub fn local_user_sid_from_thread_token() -> Option<String>;      // S-A : OpenThreadToken, None si pas d'usurpation
}
```

Selon le verdict : **S-A** `local_user_sid_from_thread_token` (ou attributs de l'activate) utilisé par la DLL ; **S-B** `read_device_property_sid(symbolic_link)` côté DLL et `AddProperty` côté client (Tâche 6) ; **S-C** module `broker` : `serve_once(handler)` côté DLL (usurpe le client, lit son SID, rend le nom de section + nonce) et `request_section_name()` côté app, avec limite de 4 sections actives, limite de débit et lecture bornée à 256 octets ; **S-D** `allowed_sids_from_registry()` côté DLL (lecture HKLM seule, SID validés par `validate_sid_string`). Un seul mécanisme est implémenté, le plus fort qui a marché en Tâche 1 ; les autres ne sont pas écrits.

- [ ] **Step 1: Tests** (CI : les objets sont créés en `Local\`, jamais en `Global\`, le runner n'ayant ni Frame Server ni besoin de `Global\`)

```rust
#[test] fn create_then_open_roundtrip_local_namespace()     // helper de test : même code avec un préfixe "Local\" ; frames publiées par FrameWriter lues par FrameReader via deux Section
#[test] fn open_verified_rejects_foreign_owner()            // section créée par le processus de test (propriétaire = utilisateur du test, pas LocalService) -> Err(WrongOwner)
#[test] fn open_verified_rejects_extra_ace()                // DACL avec un ACE "Everyone" -> Err(UnexpectedAcl)
#[test] fn open_verified_rejects_missing_user_ace()
#[test] fn open_verified_rejects_too_small_section()
#[test] fn open_missing_section_is_not_found()
#[test] fn current_user_sid_is_well_formed()                // validate_sid_string(current_user_sid())
#[test] fn section_words_length_matches_layout()
#[test] fn drop_unmaps_and_closes()                         // pas de fuite de handle (compte des handles avant/après)
// Selon le mécanisme retenu (CI quand c'est possible, sinon #[ignore] manuel) :
#[test] fn sid_source_rejects_malformed_sid()               // S-B/S-D/S-C : SID invalide, trop long, multi-valeurs > 4 -> refus
```

Cas réservés à un PC réel (`#[ignore]`, lancés avec `cargo test -p mcv-ipc --features win -- --ignored`, résultat noté dans le rapport de tâche) : création réelle `Global\` par un processus LocalService (via la DLL, Tâche 5), refus d'un second compte Windows, `READ_CONTROL` présent chez l'utilisateur.

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter** (un bloc `unsafe` par appel Win32, `// SAFETY:` pour chacun ; libération du descripteur de sécurité et du SID alloués par `ConvertStringSecurityDescriptorToSecurityDescriptorW` / `GetSecurityInfo` via `LocalFree` dans un garde RAII ; aucune lecture de la vue avant la vérification du propriétaire et de la DACL)
- [ ] **Step 4: Lancer, vérifier le succès ; clippy `-D warnings` ; `cargo deny check`**
- [ ] **Step 5: Commit**

```
feat(ipc): section partagee Windows avec DACL stricte et verification

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Acceptance :** tests CI verts, vérification propriétaire + DACL prouvée par les tests négatifs, mécanisme d'identité conforme au verdict, un `// SAFETY:` par bloc.

---

### Task 5: `mcv-vcam` - DLL COM, source Media Foundation

Le crate le plus risqué. Écrit en s'appuyant sur VCamSample (MIT, mention de copyright conservée). Aucun réseau, aucun fichier, aucune dépendance lourde.

**Files:**
- Create: `crates/mcv-vcam/Cargo.toml` (`[lib] name = "mcv_vcam"`, `crate-type = ["cdylib", "rlib"]` pour tester les modules purs ; table `[lints.rust] unsafe_code = "deny"` propre ; PAS de `panic = "abort"` ; dépendances : `windows` épinglé, `mcv-ipc` (features `win`), `mcv-nv12`), `src/lib.rs`, `src/factory.rs`, `src/source.rs`, `src/stream.rs`, `src/types.rs`, `src/frames.rs`, `tests/exports.rs`

**Interfaces:**
- Consumes: Tâches 2, 3, 4.
- Produces (tout `pub(crate)` sauf les deux exports) :

```rust
#[no_mangle] pub extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT;
#[no_mangle] pub extern "system" fn DllCanUnloadNow() -> HRESULT;   // S_OK seulement si objets == 0 et verrous == 0

// frames.rs : isole le COM de la logique, testable sans Media Foundation
pub(crate) trait FrameProvider: Send {
    /// Remplit `dst` (NV12 de `dims`) avec la meilleure image disponible. Jamais de panique, jamais de blocage.
    fn next_frame(&mut self, dims: Dims, now: Instant, dst: &mut [u8]) -> FrameKind;
}
pub(crate) enum FrameKind { Live { frame_id: u64 }, Placeholder }
pub(crate) struct SharedProvider { /* FrameReader + Section + placeholder pré-rendu par taille */ }
pub(crate) struct TestProvider { /* pour les tests */ }

// types.rs
pub(crate) struct MediaTypeSpec { pub dims: Dims, pub fps: u32, pub subtype: Subtype /* Nv12, Rgb32 */ }
pub(crate) fn advertised_types() -> [MediaTypeSpec; N];   // NV12 1280x720@30 en premier, puis 640x360, 1920x1080, puis RGB32 1280x720

// stream.rs : machine à états pure
pub(crate) enum StreamState { Stopped, Started, Shutdown }
pub(crate) struct Pacer { /* file de jetons RequestSample, prochain instant à 33,3 ms */ }
```

Règles d'implémentation (issues de la recherche, chacune vérifiée par la Tâche 1) :
- Objets : `IMFActivate` (classe enregistrée) qui crée la source ; source `IMFMediaSourceEx` + `IMFMediaEventGenerator` + `IKsControl` + `IMFGetService` (peut renvoyer `MF_E_UNSUPPORTED_SERVICE`) ; flux `IMFMediaStream2` + `IMFMediaEventGenerator`. Files d'événements séparées pour la source et le flux. Pas de `MEEndOfStream`/`MEEndOfPresentation`.
- Attributs du flux : `MF_DEVICESTREAM_STREAM_CATEGORY = PINNAME_VIDEO_CAPTURE`, `MF_DEVICESTREAM_STREAM_ID = 0`, `MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES = MFFrameSourceTypes_Color`, `MF_DEVICESTREAM_FRAMESERVER_SHARED = 1`.
- Type média : NV12 prioritaire, RGB32 en repli (si la Tâche 1 l'a exigé) ; `MF_MT_YUV_MATRIX = BT601`, `MF_MT_VIDEO_NOMINAL_RANGE = 16_235`, `MF_MT_INTERLACE_MODE = Progressive`, `MF_MT_DEFAULT_STRIDE` positif (image à l'endroit), `MF_MT_FRAME_RATE`, `MF_MT_FRAME_SIZE`, `MF_MT_PIXEL_ASPECT_RATIO = 1:1`.
- Échantillons : `MFCreateSample` + `MFCreate2DMediaBuffer` (jamais `malloc`), horodatage QPC en 100 ns, durée renseignée, `MFSampleExtension_Token` repris, remis par `MEMediaSample`. Copie de l'image : une seule, de la section vers le tampon MF, après validation.
- Cadence : un thread de pacing par flux, démarré à `Start`, arrêté et **joint** dans `Stop`/`Shutdown` avant de répondre. Rien de lourd à la création (instanciée aussi pendant la génération du sensor group) : section, thread et image de remplacement sont créés à `Start` du flux.
- Section : créée à `Start` du flux (ou à l'arrivée de la demande selon le mécanisme d'identité retenu) ; la DLL publie la taille négociée (`publish_requested`) et le nombre de lecteurs ; si `is_stale()` ou `Err(_)` quelconque de `read_latest` : image de remplacement (pré-rendue une fois par taille).
- `windows-implement` 0.101 exige `'static + Send + Sync` : état interne dans `Mutex`/atomiques ; ne jamais tenir un verrou pendant un appel COM sortant ni pendant la copie de l'image.
- Chaque méthode COM et chaque export : `std::panic::catch_unwind(AssertUnwindSafe(...))`, `Err` -> `E_UNEXPECTED`. Pas d'initialisation COM manuelle (`ThreadingModel=Both`, threads MTA du pipeline). Traces : ETW (`TraceLogging`/`EventWriteString`) seulement ; aucune API `std::fs`, `std::net`, `CreateFileW`, `CreateProcess`.
- `[profile.release]` du workspace inchangé (`lto = "thin"`, `codegen-units = 1`, `strip = true`) ; si l'exécution de la DLL exige le runtime C statique, ajouter `.cargo/config.toml` `rustflags = ["-C", "target-feature=+crt-static"]` pour la cible MSVC et vérifier que les autres crates compilent toujours ; sinon retirer.

- [ ] **Step 1: Tests purs (CI)** dans `src/` et `tests/`

```rust
#[test] fn advertised_types_start_with_nv12_720p30()
#[test] fn advertised_dims_are_within_ipc_bounds()
#[test] fn pacer_emits_one_sample_per_token_at_30fps()          // horloge factice
#[test] fn pacer_never_exceeds_queue_bound()                    // jetons hostiles : file bornée (ex. 8), le surplus est ignoré
#[test] fn stream_state_machine_rejects_invalid_transitions()   // Start après Shutdown, Stop sans Start, doubles Start
#[test] fn stale_heartbeat_serves_placeholder()                 // SharedProvider + FrameWriter de test : pas de battement 600 ms -> Placeholder
#[test] fn live_frame_is_served_when_fresh()
#[test] fn corrupt_section_serves_placeholder_not_garbage()     // en-tête aléatoire : Placeholder, aucune panique
#[test] fn dims_mismatch_is_rescaled_by_app_not_dll()           // image de dims != demandées -> Placeholder (la DLL ne redimensionne pas)
#[test] fn every_export_survives_panic()                        // injecte un panic dans la fabrique de test : l'export renvoie E_UNEXPECTED
#[test] fn exports_are_exactly_the_allowed_set()                // tests/exports.rs : lit mcv_vcam.dll avec le crate `object` (dev-dependency) : {DllGetClassObject, DllCanUnloadNow}, rien d'autre
#[test] fn clsid_matches_shared_constant()
```

- [ ] **Step 2: Tests COM (Windows client uniquement, `#[ignore]` en CI)** : charger la DLL dans le processus de test, `DllGetClassObject`, `CreateInstance(IMFActivate)`, `ActivateObject`, appeler `GetCharacteristics`, `CreatePresentationDescriptor`, `Start`, demander 30 échantillons avec `RequestSample`, vérifier horodatages croissants, taille des tampons, puis `Shutdown` et `DllCanUnloadNow == S_OK` :

```rust
#[test] #[ignore] fn com_source_serves_thirty_placeholder_samples()
#[test] #[ignore] fn shutdown_joins_pacing_thread()
#[test] #[ignore] fn dll_can_unload_after_last_release()
#[test] #[ignore] fn start_twice_and_shutdown_twice_do_not_crash()
```

  Commande : `cargo test -p mcv-vcam -- --ignored` sur le PC de développement (Media Foundation exigé ; en CI Windows Server ces tests restent ignorés, un job de diagnostic de la Tâche 10 note si MF est présent).
- [ ] **Step 3: Lancer, vérifier l'échec**
- [ ] **Step 4: Implémenter** (squelette d'abord : exports + fabrique + source qui sert l'image de remplacement, sans section ; puis section ; un commit intermédiaire local autorisé)
- [ ] **Step 5: Lancer, vérifier le succès ; clippy `-D warnings` ; `cargo build --release -p mcv-vcam` ; `dumpbin /exports target\release\mcv_vcam.dll` (ou le test `object`) : deux exports exactement**
- [ ] **Step 6: Essai manuel sur le PC (check-list)** avec l'installation de la Tâche 9 ou, avant elle, l'enregistrement manuel du spike adapté : caméra visible dans l'application Caméra Windows avec l'image de remplacement ; 5 minutes sans plantage de `svchost` ; fermer/rouvrir la caméra 20 fois ; `sc stop FrameServer` possible après fermeture des lecteurs ; Process Explorer : la DLL se décharge.
- [ ] **Step 7: Commit**

```
feat(vcam): DLL COM source Media Foundation de la camera virtuelle

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Unit-testable en CI :** fournisseur d'images, machine à états, pacing, exports, constantes. **Manuel :** tout ce qui touche le Frame Server réel.
**Acceptance :** deux exports exactement, aucun `unwrap`/`expect` hors tests, `catch_unwind` partout, image de remplacement visible dans l'application Caméra, aucun fichier ni réseau (garde-fou de la Tâche 10 vert).

---

### Task 6: `mcv-vcam-client` - cycle de vie de la caméra côté app

Crée et supprime la caméra virtuelle depuis un thread dédié, sans jamais s'élever. `unsafe` COM isolé ici (table de lints propre comme en Tâche 4). Peut avancer en parallèle de la Tâche 5 (dépend seulement de `ids`).

**Files:**
- Create: `crates/mcv-vcam-client/Cargo.toml`, `src/lib.rs`, `src/backend.rs`
- Dépendances : `windows` épinglé (`Win32_Media_MediaFoundation`, `Win32_System_Com`, `Win32_System_Registry`, `Win32_UI_Shell`), `mcv-ipc` (ids, `path_policy`), `thiserror`

**Interfaces:**
- Consumes: `mcv_ipc::ids`, `mcv_ipc::path_policy`.
- Produces:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcamStatus {
    Off,
    Starting,
    Started,              // MFCreateVirtualCamera + Start réussis ; aucune garantie qu'un lecteur existe
    NotSupported,         // build < 22000 ou type SoftwareCameraSource non supporté
    NotInstalled,         // CLSID absent de HKLM, ou chemin de la DLL hors Program Files
    PrivacyBlocked,       // E_ACCESSDENIED : réglage Confidentialité > Caméra
    Failed(i32),          // HRESULT brut, jamais de texte système exposé
}

pub trait VirtualCameraBackend: Send + 'static {
    fn is_supported(&self) -> bool;
    fn is_installed(&self) -> bool;                      // lit HKLM\Software\Classes\CLSID\{id}\InprocServer32, vérifie le chemin sous Program Files (chemin final)
    fn start(&mut self) -> Result<(), VcamError>;        // MFCreateVirtualCamera(SoftwareCameraSource, Session, CurrentUser, CAMERA_NAME, CLSID, None) puis Start ; [S-B] + AddProperty
    fn stop(&mut self);                                  // Remove puis Shutdown, tolérant aux erreurs
    fn remove_stale(&mut self);                          // mêmes paramètres, Remove, sans Start
}
pub struct MfBackend { /* IMFVirtualCamera */ }

pub struct VcamController { /* thread dédié : CoInitializeEx(MTA), MFStartup, boucle de commandes */ }
impl VcamController {
    pub fn spawn(backend: impl VirtualCameraBackend, wake: Box<dyn Fn() + Send>) -> Self;   // `wake` : ctx.request_repaint côté app
    pub fn start(&self);                  // non bloquant ; statut Starting puis Started / erreur
    pub fn stop(&self);                   // non bloquant
    pub fn cleanup_stale(&self);          // Remove préventif, asynchrone
    pub fn status(&self) -> VcamStatus;
    // Drop : stop + attente du thread (au plus 3 s) + MFShutdown + CoUninitialize
}

/// Ouvre ms-settings:privacy-webcam (chaîne fixe, ShellExecute, aucun argument libre).
pub fn open_privacy_settings();
```

Règles : jamais d'appel depuis le thread d'interface ; `start` idempotent ; `Remove`/`Shutdown` aussi sur `Drop` et sur la sortie propre ; le HRESULT `0x80070005` devient `PrivacyBlocked` ; aucun texte d'erreur système n'est exposé ; `is_installed` refuse un chemin dont la forme finale n'est pas sous `Program Files` (défense en profondeur, l'écriture HKLM étant déjà réservée aux administrateurs).

- [ ] **Step 1: Tests (CI, avec un faux backend)**

```rust
#[test] fn start_reports_started_on_success()
#[test] fn privacy_denied_maps_to_privacy_blocked()           // E_ACCESSDENIED
#[test] fn unsupported_system_maps_to_not_supported_without_calling_start()
#[test] fn not_installed_maps_to_not_installed_without_calling_start()
#[test] fn other_hresult_maps_to_failed_and_is_not_retried_in_a_loop()
#[test] fn start_is_idempotent()                               // deux start : une seule création
#[test] fn stop_then_start_creates_a_new_camera()
#[test] fn cleanup_stale_calls_remove_without_start()
#[test] fn drop_stops_camera_and_joins_within_three_seconds()
#[test] fn backend_panic_does_not_kill_the_controller()        // catch_unwind côté thread : statut Failed
#[test] fn status_changes_wake_the_ui()                        // wake appelé à chaque transition
#[test] fn path_outside_program_files_is_not_installed()       // fonction pure is_registered_path_ok
```

Cas manuels (`#[ignore]`, vrai PC) : `mf_backend_starts_and_removes_camera` (la caméra apparaît dans l'application Caméra puis disparaît), `mf_backend_double_remove_is_harmless`, `mf_backend_reports_privacy_blocked_when_camera_access_off`.

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter** (un `unsafe` par appel COM avec `// SAFETY:` ; `catch_unwind` autour du corps du thread ; `windows` épinglé identique à la Tâche 4)
- [ ] **Step 4: Lancer, vérifier le succès ; clippy ; `cargo deny check`**
- [ ] **Step 5: Commit**

```
feat(vcam-client): creation et suppression de la camera virtuelle

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Acceptance :** machine à états testée avec faux backend, aucun appel bloquant depuis l'UI, aucun texte système exposé, essais manuels notés.

---

### Task 7: Thread de rendu et lecture GPU par anneau de 3 tampons

Sort le rendu de la trame egui pour que la caméra continue de recevoir des images fenêtre masquée ou réduite. Indépendante de la Tâche 1. `mcv-render` et `mcv-app` gardent `forbid(unsafe_code)`.

**Files:**
- Create: `crates/mcv-render/src/readback.rs`, `crates/mcv-app/src/render_worker.rs`
- Modify: `crates/mcv-render/src/lib.rs` (réexports), `crates/mcv-app/src/app.rs` (le `McvApp` ne possède plus le `Renderer` : état d'aperçu seulement), `crates/mcv-app/src/main.rs`

**Interfaces:**
- Consumes: `Renderer` (`new`, `render`, `resize`, `set_skin`, `set_background`, `output_view_unorm`, `output_texture`, `size`) ; `FrameLimiter` et `FpsMeter` existants de `ui.rs` ; la source de pose (`Pose::NEUTRAL` aujourd'hui, le `TrackerHandle::snapshot()` du jalon 2 ensuite, via un `Fn() -> Pose`).
- Produces:

```rust
// mcv-render/src/readback.rs
pub const RING_LEN: usize = 3;
pub fn padded_bytes_per_row(width: u32) -> u32;          // arrondi à wgpu::COPY_BYTES_PER_ROW_ALIGNMENT

/// Machine à états pure (testable sans GPU) : chaque tampon est Free, InFlight(frame) ou Ready(frame).
pub struct ReadbackRing { /* RING_LEN états */ }
impl ReadbackRing {
    pub fn new() -> Self;
    pub fn acquire(&mut self) -> Option<usize>;            // tampon libre pour copy_texture_to_buffer ; None -> image abandonnée
    pub fn mark_submitted(&mut self, slot: usize, frame: u64);
    pub fn mark_mapped(&mut self, slot: usize);            // appelé quand map_async a répondu
    pub fn take_oldest_ready(&mut self) -> Option<(usize, u64)>;   // du plus ancien au plus récent
    pub fn release(&mut self, slot: usize);
    pub fn dropped_frames(&self) -> u64;
}

pub struct Readback { /* 3 wgpu::Buffer MAP_READ | COPY_DST, taille bytes_per_row_padded * height */ }
impl Readback {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self;
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32);   // abandonne les images en vol
    /// Encode la copie texture -> tampon libre ; false si aucun tampon libre (image abandonnée, comptée).
    pub fn submit(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, frame: u64) -> bool;
    /// Non bloquant (`device.poll(PollType::Poll)`), appelle `on_frame(rgba_serre, width, height, frame)` pour chaque image prête
    /// (lignes sans bourrage), puis démappe. Latence : une image.
    pub fn poll(&mut self, device: &wgpu::Device, on_frame: &mut dyn FnMut(&[u8], u32, u32, u64));
}

// mcv-app/src/render_worker.rs
pub trait FrameSink: Send {
    fn wants_frame(&self) -> bool;                              // false -> aucune lecture GPU ni conversion
    fn frame(&mut self, rgba: &[u8], width: u32, height: u32);  // appelé sur le thread de rendu ; ne doit pas bloquer
}

pub enum RenderCommand {
    SetSkin(mcv_skin::Skin), SetBackground(mcv_render::Background), Resize { width: u32, height: u32 },
    SetFps(u32), SetSink(Option<Box<dyn FrameSink>>), Shutdown,
}

#[derive(Clone)]
pub struct OutputInfo { pub view: wgpu::TextureView, pub generation: u64 }   // l'interface ré-enregistre la texture egui quand `generation` change

pub struct WorkerStats { pub render_fps: f32, pub dropped_frames: u64, pub frames_to_sink: u64 }

pub struct RenderWorker { /* JoinHandle + Sender */ }
impl RenderWorker {
    pub fn spawn(device: wgpu::Device, queue: wgpu::Queue, size: (u32, u32), pose: std::sync::Arc<dyn Fn() -> mcv_avatar::Pose + Send + Sync>, ctx: egui::Context) -> Self;
    pub fn send(&self, command: RenderCommand);
    pub fn output(&self) -> OutputInfo;
    pub fn stats(&self) -> WorkerStats;
    pub fn ui_heartbeat(&self);       // l'interface l'appelle à chaque trame : "la fenêtre est visible"
    // Drop : Shutdown puis attente (au plus 2 s)
}
```

Politique de rendu (décision unique, testée par une fonction pure `should_render(sink_wants: bool, ui_recent: bool) -> bool`) : le thread rend quand le puits veut des images (caméra active) OU que l'interface a battu dans les 250 dernières ms (fenêtre visible) ; sinon il dort sans spin. Rendu toujours avec `mirror = false` (le miroir reste l'affaire des UV de l'aperçu). Cadence : `min(fps, 30)` quand un puits est actif, `fps` sinon. La boucle ne bloque jamais plus de 100 ms (le battement de la Tâche 8 en dépend). Pas de `Mutex` tenu pendant un rendu ou un `poll`. Le rendu utilise le `device`/`queue` d'egui (clones) ; une écriture de l'image suivante pendant que egui échantillonne la même texture est acceptée (au pire un déchirement dans l'aperçu, jamais dans la sortie, qui est lue par copie).

- [ ] **Step 1: Tests**

```rust
// purs (CI)
#[test] fn padded_bytes_per_row_is_aligned_and_minimal()          // 640 -> 2560 ; 641 -> 2816 ; 1280 -> 5120 ; 1920 -> 7680
#[test] fn ring_acquire_until_exhausted_then_none()
#[test] fn ring_never_hands_out_a_busy_slot()
#[test] fn ring_delivers_oldest_ready_first()
#[test] fn ring_counts_dropped_frames()
#[test] fn ring_release_makes_slot_available_again()
#[test] fn should_render_policy_table()                            // 4 combinaisons
#[test] fn rate_is_capped_at_30_with_active_sink()
#[test] fn heartbeat_age_policy_250ms()
// GPU (CI, adaptateur logiciel WARP comme les tests de rendu existants)
#[test] fn readback_matches_rendered_pixels()                       // rendu d'un décor uni connu + lecture : pixels (octets sRGB) égaux à ceux de la texture
#[test] fn readback_handles_non_aligned_widths()                    // 641x359 (rendu) : lignes serrées correctes
#[test] fn readback_resize_drops_inflight_frames_safely()
#[test] fn readback_one_frame_latency_at_most()                     // l'image N est livrée au plus à l'appel N+1 de poll
// thread
#[test] fn worker_renders_with_ui_hidden()                          // sink actif, aucun ui_heartbeat : le puits reçoit >= 20 images en 1 s
#[test] fn worker_idles_when_nobody_needs_frames()                  // pas de puits, pas de battement UI : 0 image rendue sur 500 ms
#[test] fn output_is_never_mirrored()                               // décor asymétrique : l'image reçue par le puits est à l'endroit, quel que soit le réglage d'aperçu
#[test] fn output_generation_increments_on_resize()
#[test] fn drop_stops_the_thread_within_two_seconds()
#[test] fn sink_panic_does_not_kill_the_worker()                    // catch_unwind autour de frame()
```

- [ ] **Step 2: Lancer, vérifier l'échec** (`cargo test -p mcv-render`, `cargo test -p mcv-app`)
- [ ] **Step 3: Implémenter.** Remplacer dans `app.rs` `draw_preview` / `render_if_due` / le champ `renderer` par un `RenderWorker` ; `ui()` appelle `ui_heartbeat()`, ré-enregistre la texture si `generation` a changé, et demande un repaint toutes les `1/fps` seulement quand la fenêtre est visible ; le mode smoke et ses compteurs (`frame_rendered`) sont adaptés (la CI doit toujours produire `window.png` et `smoke.txt`).
- [ ] **Step 4: Lancer, vérifier le succès ; clippy (`-p mcv-app --features smoke` aussi) ; smoke CI**
- [ ] **Step 5: Essai manuel** : fenêtre réduite pendant 5 minutes avec un puits de test branché (compteur d'images dans la barre) : cadence stable ; fenêtre masquée sans puits : CPU/GPU au repos (Gestionnaire des tâches).
- [ ] **Step 6: Commit**

```
feat(render): thread de rendu independant et lecture GPU par anneau de 3 tampons

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Acceptance :** les tests GPU WARP passent, aucune allocation par image dans le chemin de lecture, aperçu inchangé visuellement (smoke), `forbid(unsafe_code)` intact.

---

### Task 8: `mcv-app` - intégration : bascule, état, réglages, nettoyage

Relie le client (Tâche 6), la section (Tâche 4), le thread de rendu (Tâche 7) et la conversion (Tâche 2).

**Files:**
- Create: `crates/mcv-app/src/link.rs`
- Modify: `crates/mcv-app/src/{app.rs,ui.rs,i18n.rs,settings.rs,smoke.rs,main.rs}`, `crates/mcv-app/Cargo.toml` (dépendances : `mcv-ipc` avec `win`, `mcv-nv12`, `mcv-vcam-client`)

**Interfaces:**
- Consumes: Tâches 2, 4, 6, 7.
- Produces:

```rust
// link.rs : lie la section partagée au puits d'images
#[derive(Debug, Clone, PartialEq)]
pub enum LinkStatus { Idle, WaitingForReader, Streaming { fps: f32 }, Paused, SectionRejected, Lost }

pub trait SectionOpener: Send + 'static { fn open(&mut self) -> Result<Box<dyn SharedSection>, SectionError>; }
// Impl réelle : [S-A/S-B/S-D] open_section_verified(nom dérivé du SID) ; [S-C] demande du nom au courtier puis open_section_verified.

pub struct FrameLink { /* sink + état partagé */ }
impl FrameLink {
    pub fn new(opener: impl SectionOpener) -> Self;
    pub fn sink(&self) -> Box<dyn FrameSink>;   // wants_frame() == reader_count > 0 && !paused ; frame() : taille demandée par la DLL -> rgba_to_nv12_scaled -> FrameWriter::publish
    pub fn status(&self) -> LinkStatus;
    pub fn set_paused(&self, paused: bool);
    pub fn tick(&self);                         // appelé par le thread de rendu au moins toutes les 100 ms : heartbeat, réouverture avec backoff (250 ms puis x2 jusqu'à 2 s), détection de perte
}
```

Réglages ajoutés (`settings.rs`, valeurs par défaut et bornage dans `sanitized`) : `vcam_autostart: bool` (false : la caméra n'est jamais démarrée sans action de l'utilisateur, sauf choix explicite). L'état marche/arrêt courant n'est pas persisté.

Interface : nouvelle section "Caméra virtuelle" dans le panneau, sous "Sortie" : bouton **Démarrer / Arrêter**, case **Pause** (la DLL sert l'image de remplacement tout de suite), case "Démarrer au lancement", ligne d'état traduite : `Off` -> "Arrêtée", `Starting`, `Started` + `WaitingForReader` -> "Active, en attente d'une application", `Streaming` -> "Active, N fps", `NotSupported` -> "Windows 11 requis", `NotInstalled` -> "Caméra non installée : réinstallez l'application", `PrivacyBlocked` -> message + bouton "Ouvrir les réglages de confidentialité" (appelle `open_privacy_settings`), `Failed(code)` -> "Échec (code 0x...)", `SectionRejected` -> "Liaison refusée par sécurité". La barre du bas : "Caméra virtuelle : ACTIVE  31 fps" (maquette de la spec 5.6). Textes FR et EN, tous les `Key` ont les deux langues (test existant), aucun tiret cadratin.

Cycle de vie : au lancement, `cleanup_stale()` (Remove préventif) puis, si `vcam_autostart`, `start()`. `on_exit` et `Drop` : `stop()` (Remove + Shutdown) avant la fin ; un crash fait disparaître la caméra par la durée de vie Session. En mode `smoke` (CI) et dans tous les tests, le backend est un faux : la CI ne touche jamais `MFCreateVirtualCamera`.

- [ ] **Step 1: Tests**

```rust
#[test] fn link_idle_until_camera_started()
#[test] fn link_waits_when_section_missing_with_backoff()            // horloge factice : 250 ms, 500 ms, 1 s, 2 s, 2 s
#[test] fn link_rejects_section_with_wrong_owner_and_never_writes()  // opener renvoie WrongOwner : SectionRejected, aucune écriture
#[test] fn link_publishes_nv12_at_requested_size()                   // DLL de test demande 640x360, rendu 1280x720 : frame publiée en 640x360
#[test] fn link_sink_wants_frames_only_with_readers()                // reader_count 0 : wants_frame false (le rendu et la lecture GPU s'arrêtent)
#[test] fn link_heartbeat_continues_while_idle()
#[test] fn link_pause_sets_flag_and_stops_publishing()
#[test] fn link_survives_dll_restart()                               // nouveau magic/compteurs : réouverture, pas de panique
#[test] fn mirror_setting_does_not_reach_the_sink()                  // miroir actif : l'image publiée est identique, miroir inactif
#[test] fn settings_vcam_fields_are_sanitized()
#[test] fn every_text_key_has_both_languages()                       // étendu aux nouvelles clés
#[test] fn panel_runs_headless_with_every_vcam_state()               // VcamStatus x LinkStatus x {Fr, En}, sans panique
#[test] fn start_button_is_disabled_while_starting_and_when_not_supported()
#[test] fn privacy_button_only_shown_when_blocked()
#[test] fn exit_stops_the_camera_once()                              // faux backend : stop appelé exactement une fois par on_exit
#[test] fn smoke_mode_never_uses_the_real_backend()
```

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter**
- [ ] **Step 4: CI verte ; consulter `window.png` du smoke : section "Caméra virtuelle" lisible, rien de coupé**
- [ ] **Step 5: Essai manuel complet sur le PC** (après Tâches 5 et 9) : bouton Démarrer -> la caméra "Minecraft VTubing" apparaît dans Discord, l'image est celle de l'aperçu, non inversée (texte du décor lisible, bras droit de l'avatar à droite pour la personne vue de face) ; Pause -> image de remplacement ; Arrêter -> la caméra disparaît ; fermer l'app -> la caméra disparaît ; relancer ; fenêtre réduite 5 minutes -> l'image continue.
- [ ] **Step 6: Commit**

```
feat(app): camera virtuelle, bascule, etat et nettoyage

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Acceptance :** toutes les cases de l'essai manuel validées, tests verts, `forbid(unsafe_code)` intact dans `mcv-app`, la CI n'appelle jamais l'API de caméra.

---

### Task 9: `mcv-vcam-setup` et installeur

Une seule élévation UAC, à l'installation. L'étape élevée est une petite exe sans argument libre qui écrit HKLM ; l'installeur entier est élevé (voir Spec amendment 1). L'app ne s'élève jamais.

**Files:**
- Create: `crates/mcv-vcam-setup/Cargo.toml` (table de lints propre, `unsafe_code = "deny"`, binaire `mcv-vcam-setup`), `src/main.rs`, `src/registry.rs`, `src/service.rs`, `src/paths.rs`
- Modify: `installer/minecraft-vtubing.iss`, `.github/workflows/release.yml` (build et copie de la DLL et de l'exe, voir Tâche 10 pour les garde-fous), `Cargo.toml` (membre déjà couvert par `crates/*`)

**Interfaces:**
- Consumes: `mcv_ipc::{ids, path_policy}`.
- Produces: exe en ligne de commande. Sous-commandes exactes, tout le reste est refusé avec un code de sortie non nul :

```text
mcv-vcam-setup install        # enregistre {dossier de l'exe}\mcv_vcam.dll sous HKLM
mcv-vcam-setup uninstall      # supprime la clé CLSID, arrête FrameServer (au mieux)
mcv-vcam-setup verify         # lecture seule : état de l'enregistrement, code de sortie 0 / 1
mcv-vcam-setup allow-user     # uniquement si S-D est retenu (voir note en fin de tâche)
```

```rust
// paths.rs (pur, testable en CI)
pub fn resolve_dll_path(exe_dir: &Path, program_files: &Path) -> Result<PathBuf, SetupError>;
//   chemin = exe_dir.join("mcv_vcam.dll") ; fs::canonicalize (résout liens et jonctions) ; strip_verbatim ;
//   refus si hors `program_files` (is_inside), si ce n'est pas un fichier ordinaire, si l'un des composants est un point d'analyse après résolution
pub fn program_files_dir() -> Result<PathBuf, SetupError>;   // SHGetKnownFolderPath(FOLDERID_ProgramFilesX64), jamais une variable d'environnement
// registry.rs
pub fn write_registration(dll: &Path) -> Result<(), SetupError>;   // HKLM\Software\Classes\CLSID\{id}\InprocServer32 : (défaut)=chemin, ThreadingModel=Both ; nom de la classe = CAMERA_NAME
pub fn remove_registration() -> Result<(), SetupError>;            // supprime l'arbre de la clé du CLSID uniquement
// service.rs
pub fn stop_frame_server(timeout: Duration) -> Result<(), SetupError>;   // SCM, au mieux, jamais fatal
```

Sécurité de l'exe : refuse de s'exécuter si le token n'est pas élevé (message clair) ; n'accepte ni chemin ni GUID en argument (tout est dérivé de son propre emplacement et des constantes) ; refuse si son propre dossier n'est pas sous `Program Files` après résolution ; n'écrit que sous la clé du CLSID ; n'écoute rien, aucun réseau ; sortie standard minimale, codes de sortie distincts.

Installeur (`minecraft-vtubing.iss`) :
- `PrivilegesRequired=admin` ; `DefaultDirName={autopf}\{#AppName}` (Program Files) ; `MinVersion=10.0.22000` inchangé.
- `[Files]` : l'exe de l'app, `mcv_vcam.dll`, `mcv-vcam-setup.exe`, licences, `THIRD-PARTY-LICENSES.html`. La DLL a `Flags: ignoreversion restartreplace uninsrestartdelete`.
- `[Code]` : `PrepareToInstall` arrête `FrameServer` (`{sys}\sc.exe stop FrameServer`, erreurs ignorées) pour libérer l'ancienne DLL ; `InitializeSetup` détecte une installation par utilisateur existante (clé de désinstallation sous HKCU) et demande de la retirer d'abord (les données de `%APPDATA%\MinecraftVTubing` et `%LOCALAPPDATA%\MinecraftVTubing` ne sont jamais touchées).
- `[Run]` : `{app}\mcv-vcam-setup.exe install` (`Flags: runhidden waituntilterminated`, échec = installation en erreur avec message) ; lancement de l'app en fin d'installation avec `runasoriginaluser` (jamais élevée).
- `[UninstallRun]` : `{app}\mcv-vcam-setup.exe uninstall` avant la suppression des fichiers (`RunOnceId`). Désinstallation : "fermez les applications qui utilisent la caméra" si la DLL reste verrouillée (suppression au redémarrage prévue par `uninsrestartdelete`).
- Commentaire d'en-tête : "Unique élévation : l'installeur. L'app ne tourne jamais élevée."
- Le `.iss` contient la même valeur de CLSID que `ids.rs` (test de cohérence, Tâche 3) ; l'installeur n'écrit aucune clé de registre lui-même (tout passe par `mcv-vcam-setup`, une seule route auditée).

- [ ] **Step 1: Tests (CI)**

```rust
#[test] fn setup_refuses_junction_outside_program_files()      // dossier temporaire + jonction (mklink /J) vers un dossier hors racine factice : resolve_dll_path -> Err
#[test] fn setup_refuses_symlink_dll_outside_root()            // privilège de lien symbolique requis : #[ignore] en CI si indisponible, jonction suffit
#[test] fn setup_accepts_plain_file_under_root()               // racine factice (tempdir) comme program_files
#[test] fn setup_refuses_missing_or_directory_dll()
#[test] fn setup_refuses_unc_and_relative_paths()
#[test] fn unknown_subcommand_or_extra_args_are_refused()      // parseur d'arguments pur
#[test] fn registry_paths_are_built_from_constants_only()      // fonction pure qui construit la clé : aucune entrée externe
#[test] fn guid_is_the_shared_constant()
#[test] fn refuses_when_not_elevated()                         // fonction de décision pure sur un booléen "élevé"
```

Manuel (PC de développement, une machine avec UAC) :
- [ ] Installer (UAC une fois) : `reg query HKLM\Software\Classes\CLSID\{id}\InprocServer32` correct ; app lancée non élevée (Process Explorer : intégrité Moyenne) ; la caméra apparaît.
- [ ] Mettre à jour (installer par-dessus avec Discord ouvert) : DLL remplacée (redémarrage si verrouillée), aucune clé en double.
- [ ] Désinstaller : clé CLSID supprimée (`reg query` échoue), dossier Program Files supprimé, données utilisateur intactes.
- [ ] Ancienne installation par utilisateur : message affiché.
- [ ] Essai négatif : copier l'exe de setup ailleurs (Bureau) et l'exécuter élevé : refus.
- [ ] Essai négatif : remplacer `{app}` par une jonction vers `C:\Users\...` (après installation) puis `mcv-vcam-setup verify` : échec.
- [ ] `iscc` compile sans avertissement ; l'installeur en `/SILENT` fonctionne.

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter**
- [ ] **Step 4: Lancer, vérifier le succès ; clippy ; `cargo deny check`**
- [ ] **Step 5: Commit**

```
feat(installer): enregistrement HKLM par une exe elevee minimale

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Note S-D :** `allow-user` n'existe que si le verdict de la Tâche 1 retient S-D ; il n'accepte alors aucun SID en argument (il utilise le SID du compte interactif dont l'élévation vient, obtenu par `WTSGetActiveConsoleSessionId` + `WTSQueryUserToken` côté setup élevé, qui a le privilège) et en vérifie la forme. Sinon cette sous-commande n'est pas écrite.
**Acceptance :** installation, mise à jour et désinstallation propres sur le PC, un seul UAC, refus des chemins détournés prouvé par test, aucun accès réseau, aucune clé laissée.

---

### Task 10: CI, documentation, version 0.3.0 et essai à blanc de la release

**Files:**
- Modify: `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `deny.toml` (si nouvelle licence), `about.toml`, `README.md`, `SECURITY.md`, `Cargo.toml` (version 0.3.0 + exigences de version des dépendances chemin), `installer/minecraft-vtubing.iss` (si besoin)
- Create: `scripts/check-unsafe.ps1`, `scripts/check-vcam-forbidden-apis.ps1`
- Delete: `tools/vcam-spike/`

**Interfaces:** aucune nouvelle API.

- [ ] **Step 1: Garde-fous CI.** Dans `ci.yml` (actions épinglées, aucun `${{ }}` dans `run:`) :
  - `scripts/check-unsafe.ps1` : échoue si `unsafe` apparaît (hors commentaires de test) ailleurs que dans `crates/mcv-ipc/src/win/`, `crates/mcv-vcam/src/`, `crates/mcv-vcam-client/src/`, `crates/mcv-vcam-setup/src/`, `crates/mcv-capture/src/` (et `mcv-tracking/src/runtime.rs` si le jalon 2 l'a autorisé) ; échoue si un bloc `unsafe` n'est pas précédé d'un commentaire `// SAFETY:`.
  - `scripts/check-vcam-forbidden-apis.ps1` : échoue si `crates/mcv-vcam/src/` contient `std::fs`, `std::net`, `std::process`, `File::`, `TcpStream`, `UdpSocket`, `CreateFileW`, `CreateProcess`, `unwrap(`, `expect(`, `panic!(` (hors `#[cfg(test)]`).
  - `cargo build --release -p mcv-vcam --locked` puis `cargo test -p mcv-vcam --test exports` (exports exactement `DllGetClassObject` et `DllCanUnloadNow`).
  - Job de diagnostic non bloquant (`continue-on-error: true`) : `sc query FrameServer` et présence de Media Foundation sur `windows-latest`, pour garder trace de ce que la CI ne peut pas tester.
  - `cargo test --workspace` couvre `mcv-nv12`, `mcv-ipc`, `mcv-vcam-client`, `mcv-vcam-setup` et les tests `#[ignore]` restent ignorés.
- [ ] **Step 2: `release.yml`.** `cargo build --release --locked -p mcv-app -p mcv-vcam -p mcv-vcam-setup` ; les mêmes garde-fous que la CI avant `iscc` ; `cargo about generate` pour `mcv-app`, `mcv-vcam` et `mcv-vcam-setup` (la page finale couvre les trois ; `windows` est MIT / Apache-2.0, déjà autorisé) ; vérification que `THIRD-PARTY-LICENSES.html` mentionne VCamSample (MIT, smourier). Le contrôle "Unexpected artifact content" de la publication reste inchangé (le seul artefact est l'installeur et `SHA256SUMS.txt`). Étape en plus : publier le SHA-256 de `mcv_vcam.dll` dans le journal du job (pas dans les artefacts).
- [ ] **Step 3: Version 0.3.0** dans `[workspace.package]` et dans toutes les exigences `version = "..."` des dépendances chemin des crates du workspace (sinon `cargo metadata --locked` échoue) ; `Cargo.lock` mis à jour ; le contrôle de version de `release.yml` (tag `v0.3.0`) reste valide.
- [ ] **Step 4: README (anglais puis section française) et SECURITY.** Contenu, sans promesse non vérifiée :
  - La caméra virtuelle existe : comment démarrer/arrêter, choisir "Minecraft VTubing" dans Discord, Teams, Zoom, navigateurs, OBS ; la sortie n'est pas inversée (miroir = aperçu seulement) ; image de remplacement quand l'app est fermée/en pause ; la caméra disparaît à la fermeture de l'app (v1).
  - Windows 11 requis (build 22000+). Paramètres de confidentialité de la caméra (accès des applications de bureau).
  - **Honnêteté sur la sécurité** (README et SECURITY) : l'installeur demande les droits administrateur **une seule fois** pour copier la DLL dans Program Files et l'enregistrer dans HKLM ; l'app ne tourne jamais élevée ; la DLL **n'est pas signée** (SmartScreen peut avertir ; Smart App Control ou une stratégie WDAC peut bloquer son chargement, la caméra n'apparaît alors pas) ; la DLL est chargée par le service Frame Server de Windows (LocalService), c'est une frontière de confiance sensible : elle n'a ni réseau ni accès fichier et valide toute donnée partagée ; comment vérifier les empreintes SHA-256 ; comment désinstaller proprement ; où signaler une faille.
  - Limites connues : une seule application à la fois sur certaines configurations (à confirmer par la matrice), Teams peut afficher l'aperçu local sans transmission (voir matrice), pas de signature en v1.
  - Mentions : AzurHOSTS (développement), Niam (inspiration), Mojang, VCamSample (smourier, MIT).
- [ ] **Step 5: Supprimer `tools/vcam-spike/`**, vérifier que `cargo metadata` et la CI n'y font plus référence.
- [ ] **Step 6: Matrice manuelle de livraison** (PC Windows 11 réel ; chaque ligne : OK / KO / non testé, avec version de l'application ; consigner dans `.superpowers/sdd/2026-12-03-jalon-2-le-skin-bouge/m3-matrix.md`, non versionné) :

| Application | Liste la caméra | Image à l'endroit, couleurs correctes | Fluide 30 fps | Après pause de l'app | Après fermeture de l'app |
|---|---|---|---|---|---|
| Caméra Windows | | | | | |
| Chrome, Edge, Firefox | | | | | |
| Discord (aperçu + appel) | | | | | |
| Teams | | | | | |
| Zoom | | | | | |
| Meet (Chrome) | | | | | |
| OBS (Capture vidéo) | | | | | |

  Cas transversaux : deux applications en même temps ; app relancée ; app tuée (`taskkill /f`) ; désinstallation ; mise à jour par-dessus ; second compte Windows ; Smart App Control actif (si une machine est disponible, sinon noter "non testé" et le dire dans le README) ; réglage de confidentialité coupé ; fenêtre réduite 5 minutes ; 30 minutes d'appel sans fuite mémoire notable (budget de la spec section 6 : mesures CPU, GPU, RAM relevées dans le rapport).
- [ ] **Step 7: Essai à blanc.** `gh workflow run release.yml -f dry_run=true` vert ; l'artefact `installer-dry-run` contient `MinecraftVTubing-Setup-0.3.0.exe` et `SHA256SUMS.txt` ; installer cet installeur sur le PC (Tâche 9, liste manuelle) et passer la matrice. Ne pousser aucun tag : le contrôleur pousse `v0.3.0` après la relecture finale.
- [ ] **Step 8: CI complète verte** (`cargo fmt --check`, clippy, tests, smoke, release, `cargo deny check`).
- [ ] **Step 9: Commit**

```
feat(release): camera virtuelle, installeur administrateur, version 0.3.0

Developped by AzurHOSTS.com and powered by AzurWare.fr.
```

**Acceptance :** garde-fous CI actifs et verts, documentation honnête relue, matrice remplie (les KO sont reportés tels quels), essai à blanc vert, spike supprimé, aucun tag poussé.

---

## Questions ouvertes pour le propriétaire du projet

1. **Installation machine entière (Amendment 1).** Acceptez-vous que l'installeur soit entièrement administrateur (app et DLL dans Program Files, app jamais élevée) ? L'alternative "app par utilisateur + seule la DLL dans Program Files" exige une étape élevée lancée depuis un dossier modifiable par l'utilisateur, ce qui ouvre une élévation de privilèges locale : déconseillée.
2. **Mécanisme d'identité de l'utilisateur** : si la Tâche 1 ne trouve que S-D (SID de l'utilisateur d'installation), la caméra ne marche d'office que pour ce compte Windows ; les autres comptes doivent passer par une commande élevée. Acceptable en v1 ?
3. **Machine avec Smart App Control actif** : en avez-vous une (ou une VM d'évaluation) pour tester le chargement d'une DLL non signée ? Sinon cette ligne reste "non testée".
4. **Signature de code** : voulez-vous évaluer Azure Trusted Signing pour la DLL en 0.3.x, vu le risque Smart App Control ? Hors périmètre de ce plan.
5. **Résolutions annoncées** : 1280x720 (défaut), 640x360 et 1920x1080 suffisent-ils ? 15 fps annoncé en plus ?
6. **Démarrage automatique de la caméra** : le plan met `vcam_autostart = false` par défaut (action explicite de l'utilisateur). OK ?
7. **Nom de la caméra** : "Minecraft VTubing" exact (accents, espaces) comme dans la spec ?
8. **Si Discord ne voit pas la caméra** (Tâche 1) : revenir vers vous avant tout changement d'approche, comme le demande la spec section 9 (repli naturel : filtre DirectShow).
