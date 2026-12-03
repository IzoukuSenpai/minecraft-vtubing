# Minecraft VTubing - Jalon 2 "Le skin bouge" - Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Le skin suit l'utilisateur en temps réel à partir de sa webcam : tête (3 axes), buste, bras (épaule + coude), position et taille dans le cadre.

**Architecture:** Un thread de suivi fait capture webcam -> détection de 17 points du corps (MoveNet, ONNX Runtime sur CPU) -> conversion en `Pose` -> lissage, et publie la dernière `Pose` au thread d'interface, qui la passe au rendu existant. L'image de la webcam ne sort jamais de ce thread.

**Tech Stack:** Rust stable ; `ort` (ONNX Runtime, feature `load-dynamic`, fournisseur CPU) avec la `onnxruntime.dll` officielle de Microsoft épinglée par SHA-256 ; modèle MoveNet SinglePose (Apache-2.0) embarqué dans le binaire ; `nokhwa` (Media Foundation) pour la webcam ; crates existants `mcv-avatar`, `mcv-render`, `mcv-app`.

**Spec:** `docs/superpowers/specs/2026-12-03-minecraft-vtubing-design.md` (sections 5.1, 5.2, 6, 7).

Écarts assumés par rapport au design, décidés après recherche (à valider par Dylan à la livraison) :
- **Détection sur CPU, pas sur GPU (DirectML).** MoveNet coûte quelques millisecondes par image sur un seul coeur ; le GPU reste entièrement disponible pour le jeu, et on évite d'embarquer DirectML.
- **Un seul modèle (17 points 2D) pour tête, buste et bras**, au lieu de deux modèles. La profondeur des bras est estimée par raccourcissement apparent. Le modèle de visage (bouche, clignement, tête plus précise) reste au jalon 4.

## Global Constraints

- Windows 11 uniquement. Licence MIT ; dépendances et poids de modèle sous licence permissive (MIT, Apache-2.0, BSD, ISC, Zlib, et les identifiants déjà listés dans `deny.toml`). Pas de GPL / AGPL, pas de poids "non-commercial" ou "research only".
- **Anti-objectif central : aucune image de la webcam ne quitte le thread de suivi.** Elle n'est jamais écrite sur disque, jamais affichée, jamais envoyée à `mcv-render`, à l'interface ou au réseau. Seules sortent : la `Pose`, les 17 points (pour la vue debug) et des compteurs.
- Aucun nouvel accès réseau à l'exécution. Le modèle est embarqué dans le binaire (`include_bytes!`). La `onnxruntime.dll` est installée à côté de l'exe et chargée par chemin absolu depuis le dossier de l'exe uniquement, après vérification de son SHA-256 contre une constante compilée.
- `unsafe` interdit partout sauf, si l'API de `ort` ou de la capture l'exige, dans `mcv-tracking/src/runtime.rs` et `mcv-capture`, un bloc par appel, chacun avec un commentaire `// SAFETY:`. Les autres crates gardent `#![forbid(unsafe_code)]`.
- Budget (design section 6) : suivi à 30 Hz, moins de 5 % d'un CPU 8 coeurs, latence mouvement -> image inférieure à 100 ms. ONNX Runtime limité à 1 thread intra-op et 1 inter-op.
- Perte de suivi (confiance basse plus de 0,5 s) : retour progressif à `Pose::NEUTRAL` en 0,5 s. Pas de webcam, webcam occupée ou débranchée : message clair, skin en pose neutre, jamais de plantage.
- La sortie du rendu n'est pas inversée ; le miroir ne s'applique qu'à l'aperçu. La personne à gauche de l'image caméra est à gauche de la sortie ; son bras droit est le bras droit de l'avatar.
- Chaque message de commit se termine par `Developped by AzurHOSTS.com and powered by AzurWare.fr.` et ne contient aucune ligne `Co-Authored-By`. Aucun tiret cadratin.
- CI verte exigée : `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` (et `-p mcv-app --features smoke`), `cargo test --workspace`, lancement smoke, build release, `cargo deny check`.
- Compilation locale impossible sur le PC de développement (contrôle d'applications Windows, à ne pas contourner) : la CI GitHub est la seule preuve de build et de test.

## Review Focus

1. **Aucune webcam, ou webcam prise par une autre application** (cas de la CI et de beaucoup de PC) : l'app démarre, affiche "Aucune webcam détectée" ou "Webcam indisponible", le skin reste en pose neutre. Test : Tâche 4 (`no_camera_yields_status_not_panic`), Tâche 5 (`tracking_unavailable_keeps_neutral_pose`).
2. **Webcam débranchée en cours de route** : le thread signale l'erreur, repasse en pose neutre, retente l'ouverture toutes les 2 s sans boucle serrée. Test : Tâche 5 (`capture_error_triggers_retry_with_backoff`).
3. **Personne hors cadre, de dos, ou points de faible confiance** (bras cachés sous le bureau) : pas de membres qui s'agitent ; le membre concerné revient à sa position de repos. Test : Tâche 2 (`low_score_arm_relaxes_to_rest`, `lost_tracking_returns_to_neutral`).
4. **`onnxruntime.dll` absente, modifiée ou d'une autre version** : refus de charger, message "Moteur de suivi indisponible", l'app reste utilisable sans suivi. Test : Tâche 3 (`rejects_missing_dll`, `rejects_dll_with_wrong_hash`).
5. **Valeurs non finies ou absurdes en sortie du modèle** (NaN, points hors de [0, 1]) : filtrées avant le solveur ; la `Pose` reste finie et bornée. Test : Tâche 2 (`nan_keypoints_never_reach_pose`).

---

## File Structure

```
crates/mcv-avatar/src/pose.rs        + champ ArmPose.twist, ArmPose::from_directions
crates/mcv-avatar/src/rig.rs         + rotation de torsion du bras
crates/mcv-tracking/                 nouveau crate
  src/lib.rs        réexports, TrackingError
  src/keypoints.rs  Keypoint, Keypoints, KP_* (indices), nettoyage
  src/solver.rs     Calibration, solve(&Keypoints, &Calibration) -> Pose
  src/filter.rs     OneEuro, PoseFilter, retour au neutre
  src/model.rs      modèle embarqué, prétraitement image -> tenseur, sortie -> Keypoints
  src/runtime.rs    chargement vérifié de onnxruntime.dll, session ort
  models/           movenet .onnx, MODEL-LICENSE, README (source, commit, SHA-256)
crates/mcv-capture/                  nouveau crate
  src/lib.rs        CameraInfo, list_cameras, Camera, Frame, CaptureError
crates/mcv-app/src/
  tracker.rs        thread de suivi, TrackerHandle, TrackerStatus
  ui.rs, i18n.rs, settings.rs, app.rs  réglages et affichage du suivi
third_party/onnxruntime.lock         version, URL officielle, SHA-256 du zip et de la DLL
.github/workflows/ci.yml, release.yml  téléchargement vérifié de la DLL
installer/minecraft-vtubing.iss      + onnxruntime.dll et sa licence
```

---

### Task 1: `mcv-avatar` - torsion du bras et bras par directions

Le squelette actuel ne plie le coude que vers l'avant. Pour qu'un avant-bras levé sur le côté (signe de la main) soit rendu correctement, le haut du bras reçoit une torsion autour de son axe.

**Files:**
- Modify: `crates/mcv-avatar/src/pose.rs`, `crates/mcv-avatar/src/rig.rs`, `crates/mcv-avatar/src/lib.rs`

**Interfaces:**
- Consumes: l'existant (`Pose`, `ArmPose { pitch, roll, elbow }`, `part_transforms`, pivots : épaule `(∓5, 22, 0)`, coude `y = 18`).
- Produces:

```rust
pub struct ArmPose { pub pitch: f32, pub roll: f32, pub twist: f32, pub elbow: f32 }   // twist borné à -1.6..=1.6, neutre 0

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side { Right, Left }      // côté du personnage

impl ArmPose {
    /// Angles tels que, une fois passés à `part_transforms`, le haut du bras pointe vers `upper`
    /// et l'avant-bras vers `lower` (vecteurs monde, repère +X droite écran, +Y haut, +Z caméra ; non normalisés acceptés).
    pub fn from_directions(side: Side, upper: glam::Vec3, lower: glam::Vec3) -> ArmPose;
}
```

`Pose::NEUTRAL` et `clamped` prennent en compte `twist`. Ordre des rotations du haut du bras : l'existant (roll puis pitch), puis la torsion autour de l'axe du bras (Y local), puis le coude inchangé.

- [ ] **Step 1: Tests**

```rust
#[test] fn neutral_twist_changes_nothing()           // twist = 0 : matrices identiques à avant
#[test] fn twist_alone_keeps_upper_arm_axis()        // twist = 1.0 : le coude (∓6,18,0) ne bouge pas
#[test] fn from_directions_rest_pose()               // upper = lower = (0,-1,0) -> angles ≈ 0, coude ≈ 0
#[test] fn from_directions_roundtrip()               // pour ~12 couples (upper, lower) plausibles et les deux côtés :
    // part_transforms(pose) appliqué à l'os de repos donne des directions à moins de 0.05 rad de celles demandées.
    // Cas imposés : bras tendu sur le côté ; bras tendu vers l'avant ; bras levé au-dessus de la tête ;
    // "signe de la main" (upper = côté horizontal, lower = (0,1,0)) ; main sur le bureau (upper bas, lower +Z) ;
    // main vers la caméra (upper +Z, lower +Z).
#[test] fn from_directions_handles_degenerate_input() // vecteurs nuls, NaN, upper == lower, opposés : résultat fini et borné
#[test] fn from_directions_respects_clamp()           // direction impossible (bras traversant le buste) : angles dans les bornes
```

Les directions "obtenues" se mesurent en transformant les points de repos : épaule `(∓6, 24, 0)`, coude `(∓6, 18, 0)`, poignet `(∓6, 12, 0)`.

- [ ] **Step 2: Lancer, vérifier l'échec** (CI : `cargo test -p mcv-avatar`)
- [ ] **Step 3: Implémenter** (décomposition analytique ; quand la direction demandée sort des bornes, viser la pose bornée la plus proche plutôt que d'échouer)
- [ ] **Step 4: Lancer, vérifier le succès ; vérifier que les tests de rendu de `mcv-render` passent toujours**
- [ ] **Step 5: Commit** `feat(avatar): torsion du bras et pose par directions`

---

### Task 2: `mcv-tracking` - points, solveur et lissage (sans modèle)

Mathématiques pures, testées avec des points synthétiques.

**Files:**
- Create: `crates/mcv-tracking/Cargo.toml`, `src/lib.rs`, `src/keypoints.rs`, `src/solver.rs`, `src/filter.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:

```rust
pub const KP_COUNT: usize = 17;
// Ordre MoveNet / COCO. "left" = gauche de la personne.
pub const NOSE: usize = 0; pub const LEFT_EYE: usize = 1; pub const RIGHT_EYE: usize = 2;
pub const LEFT_EAR: usize = 3; pub const RIGHT_EAR: usize = 4;
pub const LEFT_SHOULDER: usize = 5; pub const RIGHT_SHOULDER: usize = 6;
pub const LEFT_ELBOW: usize = 7; pub const RIGHT_ELBOW: usize = 8;
pub const LEFT_WRIST: usize = 9; pub const RIGHT_WRIST: usize = 10;
pub const LEFT_HIP: usize = 11; pub const RIGHT_HIP: usize = 12;   // 13..16 : genoux, chevilles (inutilisés)

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keypoint { pub x: f32, pub y: f32, pub score: f32 }   // x, y normalisés 0..1 dans l'image (x vers la droite, y vers le bas)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keypoints { pub points: [Keypoint; KP_COUNT], pub aspect: f32 }   // aspect = largeur / hauteur de l'image
impl Keypoints { pub fn sanitized(self) -> Keypoints; }   // non fini -> score 0 ; x, y bornés à -0.5..=1.5

pub const MIN_SCORE: f32 = 0.3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration { pub center: (f32, f32), pub shoulder_width: f32, pub upper_arm: f32, pub forearm: f32, pub head_pitch_ratio: f32 }
pub struct Calibrator { /* privé */ }
impl Calibrator {
    pub fn new() -> Self;
    pub fn observe(&mut self, kp: &Keypoints);          // apprend en continu (longueurs = maximum glissant)
    pub fn recenter(&mut self);                         // la prochaine observation fiable redéfinit le centre
    pub fn calibration(&self) -> Option<Calibration>;   // None tant que les épaules n'ont pas été vues
}

pub fn solve(kp: &Keypoints, cal: &Calibration) -> mcv_avatar::Pose;

pub struct OneEuro { /* privé */ }
impl OneEuro { pub fn new(min_cutoff: f32, beta: f32, d_cutoff: f32) -> Self; pub fn filter(&mut self, value: f32, dt: f32) -> f32; pub fn reset(&mut self); }

pub struct PoseFilter { /* privé */ }
impl PoseFilter {
    pub fn new(smoothing: f32) -> Self;                       // 0.0 = réactif, 1.0 = très lissé
    pub fn set_smoothing(&mut self, smoothing: f32);
    pub fn update(&mut self, raw: Option<mcv_avatar::Pose>, dt: f32) -> mcv_avatar::Pose;   // None = pas de détection sur cette image
}
```

Règles du solveur (toutes les distances sont calculées avec `x * aspect` pour être isotropes) :

- `confidence` = moyenne des scores du nez et des deux épaules. Si une épaule a un score inférieur à `MIN_SCORE`, `solve` renvoie `Pose::NEUTRAL` avec cette `confidence`.
- Position : `x = 2 * (milieu_épaules.x - centre.x)`, `y = -2 * (milieu_épaules.y - centre.y)`, `scale = largeur_épaules / cal.shoulder_width`, bornés par `Pose::clamped`.
- `torso_roll` : inclinaison de la ligne des épaules par rapport à l'horizontale. `torso_yaw` : laissé à 0 dans ce jalon (non observable de façon fiable en 2D).
- `head_roll` : inclinaison de la ligne des yeux, moins `torso_roll` (la tête hérite du buste).
- `head_yaw` : décalage horizontal du nez par rapport au milieu des oreilles, divisé par la demi-distance entre les oreilles, puis `asin` borné. Repli sur les yeux si une oreille manque. Une oreille invisible parce que la tête est tournée doit augmenter le yaw, pas le remettre à zéro.
- `head_pitch` : `gain * (cal.head_pitch_ratio - r)` avec `r = (nez.y - milieu_yeux.y) / distance_entre_yeux`, gain 1.2. Axe grossier, assumé.
- Bras, pour chaque côté : vecteurs image `u = coude - épaule`, `f = poignet - coude`. Composante de profondeur de `u` : `z = sqrt(max(0, L² - |u|²))` avec `L = cal.upper_arm` (toujours vers la caméra, +Z) ; idem pour `f` avec `cal.forearm`. Les vecteurs monde `(u.x, -u.y, z_u)` et `(f.x, -f.y, z_f)` passent à `ArmPose::from_directions`. Si le coude a un score inférieur à `MIN_SCORE` : bras au repos. Si seul le poignet manque : avant-bras dans le prolongement du haut du bras.
- Signes : vérifiés par les tests ci-dessous, exprimés en positions à l'écran via `part_transforms`, pas en signes d'angles.

Règles du filtre : un `OneEuro` par champ scalaire de la `Pose`. `smoothing` règle `min_cutoff` de 3.0 (0.0) à 0.3 (1.0), `beta = 0.02`, `d_cutoff = 1.0`. `update(None, dt)` cumule le temps sans détection ; au-delà de 0,5 s, la sortie est interpolée vers `Pose::NEUTRAL` en 0,5 s. Une détection de `confidence` inférieure à `MIN_SCORE` compte comme `None`. `dt` non fini ou inférieur ou égal à 0 est traité comme 1/30.

- [ ] **Step 1: Tests du solveur** (fonction d'aide `seated(…)` qui construit des points plausibles : épaules à y = 0.55, écartées de 0.30, tête au-dessus, bras le long du corps)

```rust
#[test] fn rest_pose_is_near_neutral()               // personne de face au centre -> angles < 0.1 rad, x ≈ y ≈ 0, scale ≈ 1
#[test] fn moving_right_in_image_moves_avatar_right() // épaules décalées de +0.2 en x -> pose.x > 0.3
#[test] fn moving_closer_scales_up()                 // largeur d'épaules x1.5 -> scale ≈ 1.5
#[test] fn leaning_tilts_torso_same_way_on_screen()  // épaule gauche (image droite) plus basse -> via part_transforms, le haut du buste part vers +X
#[test] fn head_turn_follows_nose()                  // nez décalé vers l'image droite -> via part_transforms, l'avant de la tête (0,28,4) part vers +X
#[test] fn head_tilt_follows_eye_line()
#[test] fn looking_up_raises_pitch()                 // nez qui remonte vers les yeux -> head_pitch > 0
#[test] fn raised_arm_puts_avatar_wrist_above_shoulder()   // bras droit de la personne (image gauche) levé -> poignet de l'avatar droit (x négatif) au-dessus de y = 24
#[test] fn arm_out_to_the_side_extends_sideways()    // coude et poignet à hauteur d'épaule, vers l'extérieur -> poignet avatar à |x| > 12, y ≈ 23
#[test] fn waving_forearm_points_up()                // haut du bras horizontal, avant-bras vertical -> poignet avatar au-dessus du coude, z ≈ 0
#[test] fn foreshortened_arm_points_at_camera()      // |u| = 0.3 * L -> coude avatar à z > 3
#[test] fn right_arm_drives_right_arm_only()         // seul le bras droit bouge -> matrices du bras gauche identiques au repos
#[test] fn low_score_arm_relaxes_to_rest()           // coude score 0.1 -> ArmPose neutre pour ce côté
#[test] fn missing_shoulder_gives_neutral_with_confidence()
#[test] fn turned_head_with_hidden_ear_keeps_yaw()   // oreille droite score 0 et nez décalé -> |head_yaw| > 0.3
#[test] fn nan_keypoints_never_reach_pose()          // NaN, infini, coordonnées 1e9 -> Pose finie, égale à sa version clamped()
#[test] fn calibrator_learns_lengths_and_recenter()
```

- [ ] **Step 2: Tests du filtre**

```rust
#[test] fn one_euro_converges_to_constant()
#[test] fn one_euro_reduces_jitter()                 // signal constant + bruit ±0.05 : écart-type en sortie < 30 % de l'entrée
#[test] fn one_euro_follows_fast_motion()            // échelon de 1.0 à 30 Hz : > 0.8 atteint en moins de 0.15 s avec smoothing 0.3
#[test] fn lost_tracking_returns_to_neutral()        // None pendant 0.5 s : inchangé ; à 1.0 s : NEUTRAL (± 1e-3)
#[test] fn recovery_after_loss_does_not_jump()       // après un retour au neutre, la première détection n'est pas appliquée d'un coup
#[test] fn low_confidence_counts_as_missing()
#[test] fn bad_dt_is_tolerated()                     // dt = 0, négatif, NaN
```

- [ ] **Step 3: Lancer, vérifier l'échec** (stubs compilables, CI)
- [ ] **Step 4: Implémenter** `keypoints.rs`, `solver.rs`, `filter.rs` (`#![forbid(unsafe_code)]` dans ces fichiers ; le crate n'autorise `unsafe` que dans `runtime.rs`, créé en Tâche 3)
- [ ] **Step 5: Lancer, vérifier le succès**
- [ ] **Step 6: Commit** `feat(tracking): solveur de pose et lissage`

---

### Task 3: `mcv-tracking` - modèle et moteur d'inférence

**Files:**
- Create: `crates/mcv-tracking/src/model.rs`, `src/runtime.rs`, `crates/mcv-tracking/models/*`, `third_party/onnxruntime.lock`
- Modify: `crates/mcv-tracking/src/lib.rs`, `.github/workflows/ci.yml`, `deny.toml` si nécessaire

**Interfaces:**
- Consumes: `Keypoints` (Task 2).
- Produces:

```rust
pub const ORT_DLL_NAME: &str = "onnxruntime.dll";
pub const ORT_DLL_SHA256: &str = "<valeur de third_party/onnxruntime.lock>";

#[derive(Debug, thiserror::Error)]
pub enum TrackingError {
    #[error("tracking runtime not found")]          RuntimeMissing,
    #[error("tracking runtime failed verification")] RuntimeTampered,
    #[error("tracking runtime failed to load")]     RuntimeLoad,
    #[error("pose model failed to load")]           Model,
    #[error("inference failed")]                    Inference,
    #[error("invalid frame")]                       BadFrame,
}

/// Image RGB 8 bits, lignes contiguës. Empruntée : l'estimateur ne la conserve pas.
pub struct RgbFrame<'a> { pub data: &'a [u8], pub width: u32, pub height: u32 }

pub struct PoseEstimator { /* privé */ }
impl PoseEstimator {
    /// `dll_dir` : dossier contenant onnxruntime.dll (le dossier de l'exe en production).
    pub fn new(dll_dir: &std::path::Path) -> Result<Self, TrackingError>;
    pub fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError>;
    pub fn input_size(&self) -> u32;
}
```

- [ ] **Step 1: Choisir et figer les artefacts**

- Modèle : MoveNet SinglePose **Lightning** au format ONNX, pris sur un dépôt Hugging Face dont la fiche indique explicitement la licence Apache-2.0, à un commit précis. Si la licence du fichier Lightning n'est pas explicitement Apache-2.0, prendre **Thunder** (même format de sortie). Ne jamais prendre un fichier dont la licence n'est pas vérifiable. Ajouter dans `models/` : le `.onnx`, `MODEL-LICENSE` (texte Apache-2.0 + attribution Google), `README.md` (URL, commit, SHA-256, taille, type et forme de l'entrée et de la sortie tels que lus dans le fichier).
- Moteur : dernière version stable de ONNX Runtime publiée sur `github.com/microsoft/onnxruntime/releases` (zip `onnxruntime-win-x64-<version>.zip`, CPU). `third_party/onnxruntime.lock` contient version, URL, SHA-256 du zip, SHA-256 de `onnxruntime.dll`. Les SHA-256 sont calculés sur le fichier téléchargé, puis comparés à ceux publiés par Microsoft quand ils existent.
- Crate `ort` : version courante compatible avec cette version de ONNX Runtime, features minimales avec `load-dynamic` (aucun téléchargement de binaire par le script de build). Vérifier dans sa documentation l'API d'initialisation par chemin et si elle est `unsafe`.

- [ ] **Step 2: CI** - étape "Fetch ONNX Runtime" dans le job Windows : téléchargement du zip épinglé, vérification du SHA-256 (échec sinon), extraction de `onnxruntime.dll` dans un dossier passé aux tests par la variable `MCV_ORT_DIR`. Même étape réutilisable par `release.yml` (Tâche 6).

- [ ] **Step 3: Tests**

```rust
#[test] fn model_bytes_match_pinned_hash()          // SHA-256 du modèle embarqué == valeur de models/README
#[test] fn rejects_missing_dll()                    // dossier vide -> Err(RuntimeMissing)
#[test] fn rejects_dll_with_wrong_hash()            // fichier onnxruntime.dll de 1 Ko quelconque -> Err(RuntimeTampered), sans tentative de chargement
#[test] fn rejects_bad_frames()                     // largeur 0, data trop courte, 20000x20000 -> Err(BadFrame)
#[test] fn letterbox_keeps_aspect()                 // fonction pure : image 640x480 -> carré d'entrée, bandes haut et bas, et conversion inverse des points exacte à 1e-4
#[test] fn output_parsing_maps_yx_score()           // fonction pure : tenseur [1,1,17,3] (y, x, score) -> Keypoints, avec retrait du letterbox
// Les trois suivants exigent MCV_ORT_DIR ; en CI (variable CI définie) son absence fait ÉCHOUER le test, hors CI il est ignoré.
#[test] fn estimator_runs_on_blank_frame()          // image grise 640x480 -> Ok, 17 points finis, scores bas
#[test] fn estimator_is_deterministic()             // deux appels sur la même image -> mêmes points
#[test] fn estimator_speed_is_reported()            // 50 inférences : affiche la moyenne en ms (toujours réussi ; la valeur va dans le rapport)
```

Un test sur une vraie photo de personne assise n'est ajouté que si une image sous licence CC0 ou domaine public, vérifiable, est trouvée ; sinon c'est noté comme non couvert.

- [ ] **Step 4: Lancer, vérifier l'échec**
- [ ] **Step 5: Implémenter**

- `runtime.rs` : chemin = `dll_dir.join(ORT_DLL_NAME)`, refusé s'il n'est pas absolu ; lecture bornée à 64 Mio ; SHA-256 comparé à `ORT_DLL_SHA256` avant tout chargement ; initialisation de `ort` avec ce chemin exact. Session : fournisseur CPU, 1 thread intra-op, 1 thread inter-op, optimisations de graphe activées.
- `model.rs` : modèle par `include_bytes!`. Prétraitement : redimensionnement bilinéaire avec letterbox vers la taille d'entrée, dans un tampon réutilisé d'une image à l'autre (aucune allocation par image). Type d'entrée (entier ou flottant) tel que lu dans la session.
- `estimate` valide la sortie (forme, valeurs finies) et renvoie `keypoints.sanitized()`.

- [ ] **Step 6: Lancer, vérifier le succès ; relever le temps moyen d'inférence affiché par la CI**
- [ ] **Step 7: Commit** `feat(tracking): modele MoveNet et moteur ONNX Runtime verifie`

---

### Task 4: `mcv-capture` - webcam

**Files:**
- Create: `crates/mcv-capture/Cargo.toml`, `src/lib.rs`

**Interfaces:**
- Produces:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraInfo { pub index: u32, pub name: String }

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("no camera found")]        NoCamera,
    #[error("camera unavailable")]     Unavailable,     // occupée, refusée par Windows, débranchée
    #[error("unsupported camera format")] Format,
    #[error("capture failed")]         Failed,
}

pub fn list_cameras() -> Result<Vec<CameraInfo>, CaptureError>;   // liste vide = Ok(vec![])

pub struct Camera { /* privé */ }
impl Camera {
    /// Ouvre la caméra au format le plus proche de 640x480 à 30 fps.
    pub fn open(index: u32) -> Result<Self, CaptureError>;
    pub fn size(&self) -> (u32, u32);
    /// Bloque jusqu'à la prochaine image et la décode en RGB dans `buf` (réutilisé, redimensionné si besoin).
    pub fn read_rgb(&mut self, buf: &mut Vec<u8>) -> Result<(u32, u32), CaptureError>;
}
```

- [ ] **Step 1: Tests** (la CI n'a pas de webcam)

```rust
#[test] fn list_cameras_never_panics()               // Ok(liste, éventuellement vide) ou Err : pas de panique
#[test] fn open_missing_camera_is_an_error()         // index 9999 -> Err(NoCamera) ou Err(Unavailable)
#[test] fn no_camera_yields_status_not_panic()       // list vide + open(0) -> Err, jamais de panique
#[test] fn camera_names_are_sanitized()              // fonction pure : nom avec caractères de contrôle ou > 128 caractères -> nettoyé et tronqué
#[test] fn format_choice_prefers_640x480_30()        // fonction pure sur une liste de formats candidats (dont 1920x1080@30, 640x480@15, 640x480@30, 320x240@60)
```

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter** avec `nokhwa` (backend Media Foundation, features minimales). Aucune image n'est écrite sur disque ni journalisée. `Drop` libère la caméra. Les erreurs de `nokhwa` sont converties sans exposer leur texte brut. Si `nokhwa` ne compile pas ou n'est plus utilisable avec le toolchain courant, s'arrêter et le signaler (le repli est Media Foundation via le crate `windows`, à décider par le contrôleur).
- [ ] **Step 4: Lancer, vérifier le succès**
- [ ] **Step 5: Commit** `feat(capture): lecture de la webcam`

---

### Task 5: `mcv-app` - thread de suivi et interface

**Files:**
- Create: `crates/mcv-app/src/tracker.rs`
- Modify: `crates/mcv-app/src/{app.rs,ui.rs,i18n.rs,settings.rs,smoke.rs,main.rs}`, `crates/mcv-app/Cargo.toml`

**Interfaces:**
- Consumes: Tasks 2, 3, 4.
- Produces:

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum TrackerStatus { Off, Starting, Running { fps: f32, inference_ms: f32, confidence: f32 }, NoCamera, CameraUnavailable, RuntimeUnavailable }

#[derive(Debug, Clone, Copy)]
pub struct TrackerConfig { pub camera_index: u32, pub smoothing: f32, pub track_head: bool, pub track_arms: bool }

pub struct TrackerSnapshot { pub pose: mcv_avatar::Pose, pub keypoints: Option<mcv_tracking::Keypoints>, pub status: TrackerStatus }

pub struct TrackerHandle { /* privé */ }
impl TrackerHandle {
    pub fn spawn(config: TrackerConfig, dll_dir: std::path::PathBuf, ctx: egui::Context) -> Self;
    pub fn snapshot(&self) -> TrackerSnapshot;        // dernière valeur, non bloquant
    pub fn set_config(&self, config: TrackerConfig);  // changement de caméra = réouverture
    pub fn recenter(&self);
    // Drop : demande l'arrêt et attend le thread (au plus 2 s).
}
```

La boucle du thread est écrite contre deux traits internes (`FrameSource`, `Estimator`) pour être testée avec des faux. Cadence : 30 Hz au plus ; si une image n'est pas prête, pas d'attente active. En cas d'erreur de capture : statut `CameraUnavailable`, pose vers le neutre, nouvelle tentative toutes les 2 s. `track_head = false` remet les angles de tête à 0 ; `track_arms = false` remet les bras au repos. Le tampon d'image appartient au thread et n'est jamais cloné vers l'extérieur.

Réglages ajoutés (`settings.rs`, avec valeurs par défaut et bornage dans `sanitized`) : `tracking_enabled: bool` (true), `camera_index: u32` (0), `smoothing: f32` (0.5, borné 0..=1), `track_head: bool` (true), `track_arms: bool` (true).

Interface (panneau, nouvelle section "Suivi" sous "Skin") : case "Activer le suivi" ; liste des webcams par nom avec bouton d'actualisation ; cases "Tête" et "Bras" ; curseur "Lissage" ; bouton "Recentrer" ; ligne d'état traduite (dont "Aucune webcam détectée", "Webcam indisponible", "Moteur de suivi indisponible", et en marche : images par seconde, temps d'inférence en ms, confiance) ; case "Vue debug" qui dessine, dans un petit cadre sur fond uni, les 17 points et les segments du squelette, jamais l'image. La barre du bas remplace "Aperçu : N fps" par "Aperçu : N fps - Suivi : M fps".

`app.rs` : la `Pose` passée à `Renderer::render` vient de `TrackerHandle::snapshot()` (ou `Pose::NEUTRAL` si le suivi est désactivé). Le bouton "Pose de test" est supprimé. `dll_dir` = dossier de l'exe courant.

Mode smoke (CI, sans webcam) : `smoke.txt` reçoit en plus `tracker_status` et `inference_ms` ; pour prouver la chaîne complète sans webcam, le mode smoke utilise une `FrameSource` synthétique (image grise fixe) et la vraie `onnxruntime.dll` copiée à côté de l'exe par la CI.

- [ ] **Step 1: Tests**

```rust
#[test] fn tracking_unavailable_keeps_neutral_pose()     // source en erreur -> snapshot.pose == NEUTRAL, statut NoCamera ou CameraUnavailable
#[test] fn capture_error_triggers_retry_with_backoff()   // source qui échoue : au plus 1 tentative d'ouverture par 2 s (horloge factice)
#[test] fn runtime_missing_reports_status()              // fabrique d'estimateur en erreur -> RuntimeUnavailable, pas de panique, pas de tentative de capture
#[test] fn loop_publishes_pose_from_fake_keypoints()     // faux estimateur renvoyant un bras levé -> le snapshot converge vers un bras levé
#[test] fn disabling_head_or_arms_zeroes_them()
#[test] fn config_change_reopens_camera_once()
#[test] fn drop_stops_the_thread()                       // Drop revient en moins de 2 s
#[test] fn settings_tracking_fields_are_sanitized()      // smoothing 7.0 -> 1.0 ; NaN -> 0.5
#[test] fn every_text_key_has_both_languages()           // existant, étendu aux nouvelles clés
#[test] fn panel_runs_headless_with_tracking_states()    // le panneau s'affiche sans panique pour chaque TrackerStatus, en Fr et En
#[test] fn debug_view_draws_only_points()                // fonction pure : Keypoints -> liste de segments et de points ; aucun accès à une image
```

- [ ] **Step 2: Lancer, vérifier l'échec**
- [ ] **Step 3: Implémenter**
- [ ] **Step 4: CI verte ; télécharger l'artefact `smoke-window` et regarder `window.png`** : section "Suivi" lisible, rien de coupé, statut "en marche" avec un temps d'inférence, skin en pose neutre (image grise = personne non détectée). Reporter `inference_ms`.
- [ ] **Step 5: Commit** `feat(app): suivi du corps par la webcam`

---

### Task 6: Installeur, documentation et release 0.2.0

**Files:**
- Modify: `.github/workflows/release.yml`, `installer/minecraft-vtubing.iss`, `README.md`, `SECURITY.md`, `Cargo.toml` (version 0.2.0), `about.toml` / gabarit des licences tierces

- [ ] **Step 1:** `release.yml` : même étape "Fetch ONNX Runtime" vérifiée par SHA-256 que la CI ; `onnxruntime.dll` et la licence de ONNX Runtime (MIT) sont ajoutées aux fichiers de l'installeur, dans `{app}` ; les notices tierces mentionnent ONNX Runtime et le modèle MoveNet (Apache-2.0, Google). Toutes les règles existantes du workflow restent en place.
- [ ] **Step 2:** version `0.2.0` dans le workspace.
- [ ] **Step 3:** README (anglais et français) et SECURITY : le suivi du haut du corps existe ; la webcam est lue en local, aucune image n'est stockée, affichée ni envoyée ; limites connues (profondeur des bras estimée, tête approximative en inclinaison avant/arrière, bouche et yeux à venir, caméra virtuelle à venir) ; comment choisir la webcam, recentrer, régler le lissage.
- [ ] **Step 4:** essai à blanc `gh workflow run release.yml -f dry_run=true` vert ; l'artefact contient l'installeur et `SHA256SUMS.txt`. Ne pousser aucun tag : le contrôleur pousse `v0.2.0` après la relecture finale.
- [ ] **Step 5: Commit** `feat(release): suivi embarque dans l'installeur, version 0.2.0`
