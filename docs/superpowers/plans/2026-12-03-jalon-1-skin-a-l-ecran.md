# Minecraft VTubing - Jalon 1 "Skin à l'écran" - Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Un `.exe` Windows qui ouvre une fenêtre, télécharge le skin `Izouku`, et l'affiche en 3D sur un décor, avec les réglages de base sauvegardés.

**Architecture:** Workspace Cargo. `mcv-skin` (validation, API Mojang, cache), `mcv-avatar` (géométrie du joueur + structure `Pose`), `mcv-render` (wgpu, rendu hors écran décor + avatar), `mcv-app` (eframe/egui, affiche la texture rendue et les réglages). Le rendu se fait dans une texture hors écran dès maintenant, car c'est cette même texture qui sera envoyée à la caméra virtuelle au jalon 3.

**Tech Stack:** Rust stable (edition 2021), wgpu, eframe/egui (backend wgpu), glam, image, ureq (rustls), serde, toml, thiserror, directories, rfd. Versions : dernière stable au moment du `cargo add`, en gardant la version de wgpu imposée par eframe (une seule version de wgpu dans `Cargo.lock`).

**Spec:** `docs/superpowers/specs/2026-12-03-minecraft-vtubing-design.md`

Jalons 2 à 5 (tracking, caméra virtuelle, visage, finition) : un plan séparé chacun, écrit quand le précédent est livré.

## Global Constraints

- Windows 11 uniquement. Backend wgpu : DirectX 12.
- Licence MIT. Dépendances : MIT, Apache-2.0, BSD, ISC, Zlib, Unicode uniquement. Pas de GPL. Vérifié par `cargo deny`.
- `#![forbid(unsafe_code)]` dans les quatre crates de ce jalon.
- Aucun skin embarqué dans le dépôt. Aucun code, asset ou texte repris de mc-vtuber.vercel.app.
- Réseau : uniquement pour récupérer un skin, HTTPS uniquement, hôtes autorisés en dur : `api.mojang.com`, `sessionserver.mojang.com`, `textures.minecraft.net`. Aucune redirection suivie. Délai 10 s. Réponse limitée à 1 Mo.
- Pseudo valide : 3 à 16 caractères, `[A-Za-z0-9_]`.
- Skin valide : PNG, exactement 64x64 ou 64x32, fichier de 1 Mo maximum.
- Décor valide : PNG ou JPEG, 8192x8192 maximum.
- Pseudo par défaut : `Izouku`. Sortie par défaut : 1280x720, 30 fps. Miroir activé par défaut.
- Cache des skins : `%LOCALAPPDATA%\MinecraftVTubing\skins\`. Réglages : `%APPDATA%\MinecraftVTubing\settings.toml`.
- Mention obligatoire dans le README et la fenêtre "À propos" : "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft."
- Chaque message de commit se termine par la ligne `Developped by AzurHOSTS.com and powered by AzurWare.fr.` et ne contient aucune ligne `Co-Authored-By`.
- Aucun caractère tiret cadratin dans les textes : utiliser `-`.
- CI verte exigée : `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check`.

## Review Focus

1. **Premier lancement hors ligne** : cache vide et pas de réseau. Attendu : l'app s'ouvre avec le skin neutre généré par le code et un message "Skin introuvable hors ligne", sans plantage. Test : Tâche 2 (`fetch_offline_returns_network_error`) et Tâche 6 (`resolve_skin_falls_back_when_offline_and_cache_empty`).
2. **Pseudo inexistant ou API Mojang en erreur (404, 204, 429, JSON inattendu)** : attendu, un message clair et le skin courant reste affiché. Test : Tâche 2 (`unknown_user_maps_to_not_found`, `rate_limited_maps_to_network_error`, `malformed_profile_is_rejected`).
3. **Fichier de skin ou de décor invalide** (pas un PNG, 128x128, 5 Mo, PNG tronqué) : attendu, refus avec message, rien ne change à l'écran. Test : Tâche 2 (`rejects_*`) et Tâche 5 (`background_rejects_*`).
4. **`settings.toml` corrompu, vide, ou avec des champs inconnus ou hors bornes** : attendu, retour aux valeurs par défaut pour ce qui est illisible, sans plantage. Test : Tâche 6 (`corrupt_settings_fall_back_to_defaults`, `out_of_range_values_are_clamped`).
5. **Fenêtre réduite ou redimensionnée à 0 px, ou aucun GPU compatible** : attendu, pas de panique ; sans GPU, une boîte de dialogue d'erreur explicite puis sortie propre. Test : Tâche 5 (`resize_to_zero_is_ignored`) ; l'absence de GPU est vérifiée à la main en Tâche 7.

---

## File Structure

```
Cargo.toml                      workspace, lints communs, profil release
rust-toolchain.toml             channel = "stable"
deny.toml                       licences autorisées + avis de sécurité
.gitignore  LICENSE  README.md  SECURITY.md  CONTRIBUTING.md
.github/workflows/ci.yml        fmt, clippy, test, deny sur windows-latest
crates/mcv-skin/src/
  lib.rs        réexports, SkinError
  username.rs   validate_username
  decode.rs     decode_skin_png, convert_legacy, detect_model, fallback_skin
  mojang.rs     HttpGet, UreqClient, fetch_by_username
  cache.rs      SkinCache
crates/mcv-avatar/src/
  lib.rs        réexports
  pose.rs       Pose
  mesh.rs       Vertex, Mesh, Part, build_mesh, box_uv
  rig.rs        part_transforms
crates/mcv-render/src/
  lib.rs        réexports, RenderError
  background.rs Background, decode_background, default_background
  renderer.rs   Renderer
  shader.wgsl
crates/mcv-app/src/
  main.rs       point d'entrée, création eframe, erreur GPU
  settings.rs   Settings, load, save
  skin_loader.rs resolve_skin, chargement en thread
  ui.rs         panneau de réglages + aperçu
```

---

### Task 1: Dépôt, toolchain et workspace

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `deny.toml`, `.gitignore`, `LICENSE`, `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, `.github/workflows/ci.yml`
- Create: `crates/mcv-skin/`, `crates/mcv-avatar/`, `crates/mcv-render/` (lib), `crates/mcv-app/` (bin), chacun avec un `Cargo.toml` et un `src/lib.rs` ou `src/main.rs` minimal

**Interfaces:**
- Produces: workspace qui compile ; dépôt public `IzoukuSenpai/minecraft-vtubing` ; CI.

- [ ] **Step 1: Installer Rust**

Run: `winget install Rustlang.Rustup` puis, dans un nouveau terminal, `rustup default stable` et `cargo install cargo-deny --locked`
Expected: `cargo --version` affiche une version stable.

- [ ] **Step 2: Créer le workspace**

`Cargo.toml` racine : `resolver = "2"`, `members = ["crates/*"]`, `[workspace.package]` avec `edition = "2021"`, `license = "MIT"`, `repository = "https://github.com/IzoukuSenpai/minecraft-vtubing"`, `authors = ["AzurHOSTS"]`. `[workspace.lints.rust] unsafe_code = "forbid"`. `[profile.release]` : `lto = "thin"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`. Chaque crate hérite avec `[lints] workspace = true`. Le binaire `mcv-app` produit `minecraft-vtubing.exe` (`[[bin]] name = "minecraft-vtubing"`) et porte `#![windows_subsystem = "windows"]` en release.

- [ ] **Step 3: Fichiers du dépôt**

- `LICENSE` : MIT, `Copyright (c) 2026 AzurHOSTS`.
- `README.md` (anglais, puis section "Français") : description en 3 lignes, état "work in progress - milestone 1", build (`cargo run --release`), crédits : "Developed by AzurHOSTS (https://azurhosts.com), powered by AzurWare.fr" et "Inspired by Minecraft VTuber, a web app by Niam (https://mc-vtuber.vercel.app). This is an independent rewrite, no code or asset is shared.", puis la mention Mojang de Global Constraints.
- `SECURITY.md` : signalement privé via GitHub Security Advisories, résumé des garanties (image webcam jamais transmise, réseau limité aux skins).
- `CONTRIBUTING.md` : commandes de la CI à lancer avant une PR, règle `unsafe`, règle licences.
- `deny.toml` : `[licenses] allow = ["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0", "Unicode-DFS-2016", "CC0-1.0", "BSL-1.0", "MPL-2.0", "OFL-1.1", "Ubuntu-font-1.0"]` (les polices embarquées par egui expliquent les deux dernières) ; `[advisories]` en refus ; `[bans] multiple-versions = "warn"`.
- `.gitignore` : `target/`, `*.pdb`, `.vscode/`, `.idea/`.

- [ ] **Step 4: CI**

`.github/workflows/ci.yml` : déclencheurs `push` et `pull_request` ; `permissions: contents: read` ; job unique `windows-latest` ; étapes `actions/checkout`, toolchain stable avec `rustfmt` et `clippy`, cache cargo, puis les quatre commandes de Global Constraints (`cargo deny` via `EmbarkStudios/cargo-deny-action`). Actions tierces épinglées par SHA de commit.

- [ ] **Step 5: Vérifier en local**

Run: `cargo fmt --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace`
Expected: tout passe, 0 test.

- [ ] **Step 6: Commit et création du dépôt**

```
git init -b main
git add -A
git commit -m "chore: workspace, licence MIT et CI" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."
gh repo create IzoukuSenpai/minecraft-vtubing --public --source . --push --description "Replace your webcam with your Minecraft skin. Native Rust app for Windows 11. By AzurHOSTS."
```
Expected: dépôt public créé, CI verte sur `main`.

---

### Task 2: `mcv-skin` - validation et décodage

**Files:**
- Create: `crates/mcv-skin/src/{lib.rs,username.rs,decode.rs}`
- Test: tests unitaires dans chaque fichier (`#[cfg(test)]`)

**Interfaces:**
- Produces:

```rust
pub const SKIN_SIZE: u32 = 64;
pub const MAX_SKIN_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SkinModel { Classic, Slim }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    pub rgba: Vec<u8>,        // toujours 64 * 64 * 4 octets
    pub model: SkinModel,
}

#[derive(Debug, thiserror::Error)]
pub enum SkinError {
    #[error("invalid username")]            InvalidUsername,
    #[error("player not found")]            NotFound,
    #[error("network error: {0}")]          Network(String),
    #[error("unexpected response from Mojang")] BadResponse,
    #[error("file too large")]              TooLarge,
    #[error("not a valid PNG")]             NotPng,
    #[error("skin must be 64x64 or 64x32, got {0}x{1}")] BadDimensions(u32, u32),
    #[error("io error: {0}")]               Io(String),
}

pub fn validate_username(name: &str) -> Result<(), SkinError>;
pub fn decode_skin_png(bytes: &[u8], model: Option<SkinModel>) -> Result<Skin, SkinError>;
pub fn fallback_skin() -> Skin;
```

- [ ] **Step 1: Tests de `validate_username`**

```rust
#[test] fn accepts_izouku() { assert!(validate_username("Izouku").is_ok()); }
#[test] fn accepts_bounds() { assert!(validate_username("abc").is_ok()); assert!(validate_username("a_b_c_d_e_f_g_h1").is_ok()); }
#[test] fn rejects_bad() {
    for n in ["", "ab", "abcdefghijklmnopq", "izou ku", "izou-ku", "../etc", "izouku\n", "ïzouku", "a/b"] {
        assert!(matches!(validate_username(n), Err(SkinError::InvalidUsername)), "{n:?}");
    }
}
```

- [ ] **Step 2: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-skin username`
Expected: FAIL (fonction absente).

- [ ] **Step 3: Implémenter `validate_username` dans `username.rs`**

Vérification octet par octet (pas de regex) : longueur 3..=16 et chaque octet dans `A-Z a-z 0-9 _`.

- [ ] **Step 4: Tests de `decode_skin_png`**

Les PNG de test sont fabriqués en mémoire avec le crate `image` (aucun fichier de skin dans le dépôt).

```rust
#[test] fn decodes_64x64()            // 64x64 opaque -> Ok, rgba.len() == 16384
#[test] fn converts_64x32_to_64x64()  // 64x32 -> Ok, rgba.len() == 16384, model == Classic
#[test] fn legacy_left_limbs_are_mirrored() // pixel (44,20) rouge en 64x32 -> le pixel (39,52) du résultat est rouge
#[test] fn rejects_bad_dimensions()   // 128x128 -> Err(BadDimensions(128,128)) ; 64x63 idem
#[test] fn rejects_not_png()          // b"hello" et un JPEG valide -> Err(NotPng)
#[test] fn rejects_truncated_png()    // PNG 64x64 coupé à la moitié -> Err(NotPng)
#[test] fn rejects_too_large()        // MAX_SKIN_BYTES + 1 octets -> Err(TooLarge), sans tenter de décoder
#[test] fn detects_slim()             // 64x64 avec pixel (54,20) alpha 0 -> Slim ; alpha 255 -> Classic
#[test] fn model_hint_wins()          // hint Some(Slim) sur un skin détecté Classic -> Slim
#[test] fn fallback_is_valid()        // fallback_skin().rgba.len() == 16384, model == Classic, face avant de la tête opaque
```

- [ ] **Step 5: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-skin decode`
Expected: FAIL.

- [ ] **Step 6: Implémenter `decode.rs`**

- Contrôle de taille avant tout, puis lecture des dimensions par l'en-tête PNG avant le décodage complet ; format forcé à PNG (`image::load_from_memory_with_format`).
- Conversion 64x32 : copie dans la moitié haute, moitié basse transparente, puis bras gauche et jambe gauche obtenus par miroir horizontal face par face du bras droit `(40,16)` vers `(32,48)` et de la jambe droite `(0,16)` vers `(16,48)`.
- Détection slim sans hint : alpha du pixel `(54,20)` égal à 0.
- `fallback_skin` : personnage uni généré par le code (tête beige, buste bleu AzurHOSTS `#1E90FF`, jambes gris foncé), sans seconde couche.

- [ ] **Step 7: Lancer, vérifier le succès**

Run: `cargo test -p mcv-skin`
Expected: PASS.

- [ ] **Step 8: Commit**

`git commit -m "feat(skin): validation du pseudo et decodage des skins" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`

---

### Task 3: `mcv-skin` - API Mojang et cache

**Files:**
- Create: `crates/mcv-skin/src/{mojang.rs,cache.rs}`
- Modify: `crates/mcv-skin/src/lib.rs` (réexports)

**Interfaces:**
- Consumes: Task 2.
- Produces:

```rust
pub trait HttpGet {
    /// GET HTTPS. Ok(None) pour un statut 204 ou 404. Corps limité à MAX_SKIN_BYTES.
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>, SkinError>;
}
pub struct UreqClient;                       // impl HttpGet, impl Default
pub fn fetch_by_username(http: &dyn HttpGet, name: &str) -> Result<(Skin, Vec<u8>), SkinError>; // (skin, octets PNG d'origine)

pub struct SkinCache { /* dir: PathBuf */ }
impl SkinCache {
    pub fn new(dir: std::path::PathBuf) -> Self;
    pub fn default_dir() -> Option<std::path::PathBuf>;   // %LOCALAPPDATA%\MinecraftVTubing\skins
    pub fn load(&self, name: &str) -> Option<Skin>;
    pub fn store(&self, name: &str, png: &[u8], model: SkinModel) -> Result<(), SkinError>;
}
```

- [ ] **Step 1: Tests de `fetch_by_username` avec un faux `HttpGet`**

Le faux client associe des URL exactes à des réponses et enregistre les URL demandées.

```rust
#[test] fn fetches_skin_through_three_calls()
// attend, dans l'ordre :
//   https://api.mojang.com/users/profiles/minecraft/Izouku
//   https://sessionserver.mojang.com/session/minecraft/profile/<uuid>
//   https://textures.minecraft.net/texture/<hash>
// le profil annonce l'URL en http:// : elle doit être demandée en https://
#[test] fn slim_metadata_sets_model()            // "metadata":{"model":"slim"} -> Slim
#[test] fn invalid_username_makes_no_request()   // "../x" -> InvalidUsername, 0 appel
#[test] fn unknown_user_maps_to_not_found()      // 1er appel Ok(None) -> NotFound
#[test] fn rate_limited_maps_to_network_error()  // 1er appel Err(Network("429")) -> Network
#[test] fn fetch_offline_returns_network_error() // 1er appel Err(Network(..)) -> Network
#[test] fn malformed_profile_is_rejected()       // JSON invalide, base64 invalide, pas de "SKIN" -> BadResponse
#[test] fn texture_url_on_other_host_is_rejected() // url "https://evil.example/texture/x" et "https://textures.minecraft.net.evil.example/x" -> BadResponse, pas de 3e appel
#[test] fn uuid_with_unexpected_chars_is_rejected() // "id":"../../x" -> BadResponse, pas de 2e appel
```

- [ ] **Step 2: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-skin mojang`
Expected: FAIL.

- [ ] **Step 3: Implémenter `mojang.rs`**

- Étape 1 : `{"id": "<32 hex>"}`. L'UUID doit faire exactement 32 caractères hexadécimaux.
- Étape 2 : `properties[]` avec `name == "textures"`, `value` en base64 d'un JSON `{"textures":{"SKIN":{"url":..., "metadata":{"model":"slim"}}}}`.
- Étape 3 : l'URL de texture est analysée (crate `url`), l'hôte doit être exactement `textures.minecraft.net`, le chemin doit commencer par `/texture/` suivi uniquement de caractères hexadécimaux ; le schéma est remplacé par `https`.
- `UreqClient` : agent ureq avec TLS rustls, `redirects(0)`, délai global 10 s, lecture du corps bornée à `MAX_SKIN_BYTES` (au-delà : `TooLarge`), refus de toute URL dont le schéma n'est pas `https` ou dont l'hôte n'est pas dans la liste de Global Constraints. 204 et 404 donnent `Ok(None)` ; tout autre statut hors 200 donne `Network("<code>")`.

- [ ] **Step 4: Tests de `UreqClient` sans réseau**

```rust
#[test] fn client_refuses_http_scheme()     // get("http://api.mojang.com/x") -> Err(Network), aucun appel
#[test] fn client_refuses_unlisted_host()   // get("https://example.com/") -> Err(Network), aucun appel
```

- [ ] **Step 5: Tests de `SkinCache` (dans un `tempfile::tempdir`)**

```rust
#[test] fn store_then_load_roundtrip()        // même Skin, même modèle
#[test] fn load_is_case_insensitive()         // store("Izouku") puis load("izouku") -> Some
#[test] fn load_missing_is_none()
#[test] fn load_corrupt_file_is_none()        // fichier .png remplacé par des octets quelconques -> None, pas de panique
#[test] fn store_rejects_invalid_username()   // "../x" -> InvalidUsername, rien n'est écrit hors du dossier
```

- [ ] **Step 6: Implémenter `cache.rs`**

Fichiers `<pseudo en minuscules>.png` et `<pseudo en minuscules>.model` (contenu `classic` ou `slim`). `validate_username` est appelé avant de construire tout chemin. Écriture atomique : fichier temporaire dans le même dossier puis renommage. `load` repasse par `decode_skin_png`.

- [ ] **Step 7: Lancer, vérifier le succès**

Run: `cargo test -p mcv-skin`
Expected: PASS.

- [ ] **Step 8: Test manuel réseau (ignoré en CI)**

`#[test] #[ignore] fn live_fetch_izouku()` : `fetch_by_username(&UreqClient::default(), "Izouku")` renvoie `Ok`.
Run: `cargo test -p mcv-skin live_fetch_izouku -- --ignored`
Expected: PASS avec une connexion Internet.

- [ ] **Step 9: Commit**

`git commit -m "feat(skin): recuperation Mojang et cache local" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`

---

### Task 4: `mcv-avatar` - pose, géométrie et squelette

**Files:**
- Create: `crates/mcv-avatar/src/{lib.rs,pose.rs,mesh.rs,rig.rs}`

**Interfaces:**
- Consumes: `mcv_skin::SkinModel`.
- Produces:

```rust
/// Angles en radians. Repère : +X à droite de l'écran, +Y vers le haut, +Z vers la caméra.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub head_yaw: f32, pub head_pitch: f32, pub head_roll: f32,
    pub torso_yaw: f32, pub torso_roll: f32,
    pub right_arm: ArmPose, pub left_arm: ArmPose,
    pub mouth_open: f32, pub eye_left: f32, pub eye_right: f32,   // 0.0..=1.0 (yeux : 1.0 = ouvert)
    pub x: f32, pub y: f32,          // décalage dans le cadre, -1.0..=1.0, 0 = centre
    pub scale: f32,                  // 1.0 = plan buste par défaut
    pub confidence: f32,             // 0.0..=1.0
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmPose { pub pitch: f32, pub roll: f32, pub elbow: f32 }  // elbow : 0 = tendu
impl Pose { pub const NEUTRAL: Pose; pub fn clamped(self) -> Pose; }

#[repr(u32)] #[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part { Head, Torso, RightArmUpper, RightArmLower, LeftArmUpper, LeftArmLower, RightLeg, LeftLeg }
pub const PART_COUNT: usize = 8;

#[repr(C)] #[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex { pub pos: [f32; 3], pub uv: [f32; 2], pub part: u32, pub normal: [f32; 3] }
pub struct Mesh { pub vertices: Vec<Vertex>, pub indices: Vec<u32> }

pub fn build_mesh(model: SkinModel) -> Mesh;
pub fn part_transforms(pose: &Pose) -> [glam::Mat4; PART_COUNT];
```

Unités : 1.0 = 1 pixel de skin. Pieds à `y = 0`, haut de la tête à `y = 32`, personnage centré sur `x = 0`, `z = 0`. `Pose::NEUTRAL` : tous les angles à 0, bouche 0, yeux 1, `x = y = 0`, `scale = 1`, `confidence = 0`.

Bornes de `clamped` : tête yaw ±1.2, pitch ±0.9, roll ±0.6 ; buste yaw ±0.6, roll ±0.4 ; bras pitch -3.2..=1.0, roll -0.2..=2.8, coude 0..=2.4 ; `x`, `y` ±1 ; `scale` 0.5..=2.0 ; valeurs non finies (NaN, infini) remplacées par la valeur neutre.

Boîtes (largeur x hauteur x profondeur, origine UV de la couche de base, origine UV de la seconde couche, pivot) :

| Partie | Taille | UV base | UV couche 2 | Pivot (x, y, z) |
|---|---|---|---|---|
| Tête | 8x8x8 | (0,0) | (32,0) | (0, 24, 0) |
| Buste | 8x12x4 | (16,16) | (16,32) | (0, 12, 0) |
| Bras droit | 4x12x4 (slim : 3) | (40,16) | (40,32) | (-5, 22, 0) |
| Bras gauche | 4x12x4 (slim : 3) | (32,48) | (48,48) | (5, 22, 0) |
| Jambe droite | 4x12x4 | (0,16) | (0,32) | (-2, 12, 0) |
| Jambe gauche | 4x12x4 | (16,48) | (0,48) | (2, 12, 0) |

"Droit" = le côté droit du personnage, donc `x` négatif vu de face. Chaque bras est coupé en deux moitiés de 6 px de haut (haut du bras, avant-bras) qui se partagent la zone UV du bras ; le coude pivote à `y = 16`. Dépliage UV standard d'une boîte `(u, v, w, h, d)` : dessus `(u+d, v, w, d)`, dessous `(u+d+w, v, w, d)`, côté droit `(u, v+d, d, h)`, face `(u+d, v+d, w, h)`, côté gauche `(u+d+w, v+d, d, h)`, dos `(u+2d+w, v+d, w, h)`. La seconde couche est la même boîte gonflée de 0,5 px (tête) ou 0,25 px (reste), mêmes indices de partie.

- [ ] **Step 1: Tests de `mesh.rs`**

```rust
#[test] fn classic_mesh_counts()   // 8 parties x 2 couches x 6 faces x 4 sommets = 384 sommets, 576 indices
#[test] fn uvs_are_normalized()    // tous les uv dans 0.0..=1.0
#[test] fn head_front_face_uv()    // la face +Z de la tête (couche de base) couvre exactement (8,8)..(16,16) / 64
#[test] fn slim_arms_are_3_wide()  // étendue en x des sommets RightArmUpper couche de base == 3.0 ; Classic == 4.0
#[test] fn mesh_bounds()           // couche de base Classic : x dans -8..=8, y dans 0..=32, z dans -4..=4
#[test] fn arm_halves_split_uv()   // face avant du haut du bras droit : v de 20 à 26 ; avant-bras : v de 26 à 32
#[test] fn indices_in_range()
```

- [ ] **Step 2: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-avatar mesh`
Expected: FAIL.

- [ ] **Step 3: Implémenter `mesh.rs`** (une fonction `push_box` commune, table ci-dessus)

- [ ] **Step 4: Tests de `rig.rs` et `pose.rs`**

```rust
#[test] fn neutral_is_identity()            // toutes les matrices ≈ identité (epsilon 1e-5)
#[test] fn head_yaw_keeps_pivot_fixed()     // head_yaw = 0.5 : le point (0,24,0) reste en place, (0,28,4) bouge
#[test] fn torso_roll_carries_head_and_arms() // torso_roll = 0.3 : Head, bras bougent ; RightLeg, LeftLeg ≈ identité
#[test] fn elbow_moves_only_lower_arm()     // right_arm.elbow = 1.0 : RightArmLower change, RightArmUpper ≈ identité
#[test] fn lower_arm_follows_shoulder()     // right_arm.pitch = 1.0 : le coude (-6,16,0) est au même endroit par les deux matrices
#[test] fn clamped_limits_and_nan()         // head_yaw = 9.0 -> 1.2 ; scale = f32::NAN -> 1.0 ; x = INFINITY -> 0.0
```

- [ ] **Step 5: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-avatar`
Expected: FAIL sur rig et pose.

- [ ] **Step 6: Implémenter `pose.rs` et `rig.rs`**

Hiérarchie : jambes fixes ; buste pivote autour de `(0,12,0)` ; tête et hauts de bras héritent du buste ; avant-bras hérite du haut du bras. `part_transforms` appelle `pose.clamped()` en premier. `x`, `y`, `scale` ne sont pas dans ces matrices : ils sont appliqués par la caméra du rendu (Task 5).

- [ ] **Step 7: Lancer, vérifier le succès**

Run: `cargo test -p mcv-avatar`
Expected: PASS.

- [ ] **Step 8: Commit**

`git commit -m "feat(avatar): modele du joueur, pose et squelette" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`

---

### Task 5: `mcv-render` - rendu hors écran

**Files:**
- Create: `crates/mcv-render/src/{lib.rs,background.rs,renderer.rs,shader.wgsl}`
- Test: `crates/mcv-render/tests/headless.rs`

**Interfaces:**
- Consumes: `mcv_skin::Skin`, `mcv_avatar::{Pose, build_mesh, part_transforms, PART_COUNT}`.
- Produces:

```rust
pub const MAX_BACKGROUND_DIM: u32 = 8192;
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub struct Background { pub rgba: Vec<u8>, pub width: u32, pub height: u32 }
pub fn decode_background(bytes: &[u8]) -> Result<Background, RenderError>;
pub fn default_background() -> Background;      // dégradé vertical 16x9 généré par le code, #0B1020 en haut vers #1E90FF en bas

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("unsupported image format (PNG or JPEG only)")] UnsupportedFormat,
    #[error("image too large: {0}x{1}")]                    TooLarge(u32, u32),
    #[error("invalid image")]                               InvalidImage,
}

pub struct Renderer { /* privé */ }
impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Self;
    pub fn set_skin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, skin: &mcv_skin::Skin);
    pub fn set_background(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bg: &Background);
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32);   // ignoré si width == 0 ou height == 0
    pub fn size(&self) -> (u32, u32);
    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pose: &mcv_avatar::Pose, mirror: bool);
    pub fn output_view(&self) -> &wgpu::TextureView;      // texture OUTPUT_FORMAT, usages RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC
    pub fn output_texture(&self) -> &wgpu::Texture;
}
```

- [ ] **Step 1: Tests de `background.rs`**

```rust
#[test] fn background_accepts_png_and_jpeg()
#[test] fn background_rejects_other_formats()   // GIF, BMP, texte -> UnsupportedFormat
#[test] fn background_rejects_oversized()       // en-tête PNG annonçant 8193x10 -> TooLarge(8193,10), sans allouer l'image
#[test] fn background_rejects_truncated()       // -> InvalidImage
#[test] fn default_background_is_16_by_9()
```

- [ ] **Step 2: Tests de rendu sans écran (`tests/headless.rs`)**

Un utilitaire de test crée un `Device` wgpu sans surface (adaptateur matériel, sinon logiciel WARP avec `force_fallback_adapter`), rend en 320x180 et relit les pixels. Si aucun adaptateur n'existe, le test affiche "skipped: no adapter" et réussit.

```rust
#[test] fn corner_shows_background()     // décor uni rouge (255,0,0) : le pixel (2,2) est rouge à ±2
#[test] fn center_shows_avatar()         // skin uni vert opaque, décor rouge : le pixel central est à dominante verte
#[test] fn transparent_overlay_is_invisible() // seconde couche entièrement alpha 0, base verte : pixel central vert, pas noir
#[test] fn mirror_flips_horizontally()   // skin dont seul le bras droit est bleu : le bleu est d'un côté sans miroir, de l'autre avec
#[test] fn pose_x_moves_avatar()         // pose.x = 0.8 : le pixel central redevient le décor
#[test] fn resize_to_zero_is_ignored()   // resize(0, 0) puis render : pas de panique, size() inchangé
#[test] fn skin_swap_updates_output()    // set_skin vert puis bleu : le pixel central passe du vert au bleu
```

- [ ] **Step 3: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-render`
Expected: FAIL.

- [ ] **Step 4: Implémenter**

- `decode_background` : format détecté par les octets d'en-tête (PNG ou JPEG seulement), dimensions lues avant décodage, limites d'allocation du décodeur activées.
- Passe 1 : triangle plein écran avec la texture du décor, mode "cover" (remplit le cadre, rogne ce qui dépasse), filtrage linéaire.
- Passe 2 : maillage du joueur, tampon de profondeur `Depth32Float`, texture du skin en `Rgba8UnormSrgb` filtrage `Nearest`, pixels d'alpha inférieur à 0,5 écartés dans le fragment shader (`discard`), pas de mélange alpha, culling désactivé pour la seconde couche (visible des deux côtés). Les 8 matrices de `part_transforms` sont envoyées dans un tampon uniforme, indexées par `Vertex.part`.
- Éclairage fixe simple : `0.75 + 0.25 * max(dot(normal, direction_lumière), 0)` pour donner du relief sans réglage.
- Caméra : perspective, champ vertical 30 degrés, visée sur `(0, 24, 0)` (cou), distance telle que le cadre vertical couvre de `y = 10` à `y = 34` quand `scale = 1` (plan buste). `pose.scale` divise la distance ; `pose.x` et `pose.y` déplacent l'avatar d'une demi-largeur et d'une demi-hauteur de cadre au maximum. `mirror` inverse l'axe X de la projection.

- [ ] **Step 5: Lancer, vérifier le succès**

Run: `cargo test -p mcv-render`
Expected: PASS (ou "skipped: no adapter" sur une machine sans GPU ni WARP).

- [ ] **Step 6: Commit**

`git commit -m "feat(render): rendu wgpu du decor et de l'avatar" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`

---

### Task 6: `mcv-app` - réglages et chargement du skin

**Files:**
- Create: `crates/mcv-app/src/{settings.rs,skin_loader.rs}`

**Interfaces:**
- Consumes: Tasks 2 et 3.
- Produces:

```rust
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub skin_username: String,                 // "Izouku"
    pub skin_file: Option<std::path::PathBuf>, // prioritaire sur le pseudo si présent
    pub background: Option<std::path::PathBuf>,
    pub mirror: bool,                          // true
    pub output_width: u32, pub output_height: u32,   // 1280, 720
    pub fps: u32,                              // 30
    pub language: Language,                    // Fr
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language { Fr, En }
impl Settings {
    pub fn default_path() -> Option<std::path::PathBuf>;   // %APPDATA%\MinecraftVTubing\settings.toml
    pub fn load(path: &std::path::Path) -> Settings;       // ne renvoie jamais d'erreur
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()>;
    pub fn sanitized(self) -> Settings;
}

pub enum SkinSource { File, Network, Cache, Fallback }
pub struct ResolvedSkin { pub skin: mcv_skin::Skin, pub source: SkinSource, pub warning: Option<String> }
pub fn resolve_skin(settings: &Settings, http: &dyn mcv_skin::HttpGet, cache: &mcv_skin::SkinCache) -> ResolvedSkin;
pub fn spawn_resolve(settings: Settings, ctx: egui::Context) -> std::sync::mpsc::Receiver<ResolvedSkin>;
```

`sanitized` : résolutions autorisées `(640,360)`, `(1280,720)`, `(1920,1080)`, sinon `(1280,720)` ; fps autorisés 15, 30, 60, sinon 30 ; pseudo invalide remplacé par `Izouku`.

Ordre de `resolve_skin` : fichier local s'il est défini et valide ; sinon cache (affichage immédiat) ; sinon réseau puis mise en cache ; sinon `fallback_skin()` avec `warning`. Quand le cache a répondu, `spawn_resolve` tente ensuite un rafraîchissement réseau et envoie un second `ResolvedSkin` si le skin a changé.

- [ ] **Step 1: Tests de `settings.rs`**

```rust
#[test] fn defaults_match_spec()                 // Izouku, miroir, 1280x720, 30, Fr
#[test] fn save_then_load_roundtrip()
#[test] fn missing_file_gives_defaults()
#[test] fn corrupt_settings_fall_back_to_defaults()  // contenu "{{{{" et fichier vide
#[test] fn unknown_fields_are_ignored()          // "future_option = 3" -> chargé sans erreur
#[test] fn partial_file_keeps_other_defaults()   // seulement "mirror = false"
#[test] fn out_of_range_values_are_clamped()     // 99999x1, fps 1000, pseudo "../x" -> 1280x720, 30, "Izouku"
```

- [ ] **Step 2: Tests de `resolve_skin`** (faux `HttpGet`, cache dans un dossier temporaire)

```rust
#[test] fn file_wins_over_username()
#[test] fn invalid_file_falls_through_with_warning()     // fichier 128x128 -> source Cache ou Network, warning présent
#[test] fn cache_hit_makes_no_request()
#[test] fn network_result_is_cached()                    // après résolution, cache.load("Izouku") est Some
#[test] fn resolve_skin_falls_back_when_offline_and_cache_empty()  // source Fallback, warning présent
#[test] fn unknown_user_falls_back_with_warning()
```

- [ ] **Step 3: Lancer, vérifier l'échec**

Run: `cargo test -p mcv-app`
Expected: FAIL.

- [ ] **Step 4: Implémenter `settings.rs` et `skin_loader.rs`**

`save` : écriture atomique (fichier temporaire puis renommage), création du dossier si absent. Les fichiers choisis par l'utilisateur sont lus avec une limite de taille avant décodage (1 Mo pour un skin, 64 Mo pour un décor).

- [ ] **Step 5: Lancer, vérifier le succès**

Run: `cargo test -p mcv-app`
Expected: PASS.

- [ ] **Step 6: Commit**

`git commit -m "feat(app): reglages persistants et resolution du skin" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`

---

### Task 7: `mcv-app` - fenêtre, aperçu et réglages

**Files:**
- Create: `crates/mcv-app/src/ui.rs`
- Modify: `crates/mcv-app/src/main.rs`

**Interfaces:**
- Consumes: Tasks 5 et 6.
- Produces: `minecraft-vtubing.exe`.

- [ ] **Step 1: Point d'entrée (`main.rs`)**

eframe avec le backend wgpu, DirectX 12, titre "Minecraft VTubing", taille initiale 1100x620, minimale 800x480. Si la création échoue (pas de GPU compatible), afficher une boîte de dialogue native (`rfd::MessageDialog`) "Aucune carte graphique compatible DirectX 12 n'a été trouvée." puis sortir avec le code 1, sans panique.

- [ ] **Step 2: Aperçu**

À la création : `Renderer::new` avec le `Device` et la `Queue` d'eframe, à la résolution de sortie des réglages ; `output_view()` enregistrée comme texture egui (`register_native_texture`, filtrage linéaire). À chaque image : `render(&Pose::NEUTRAL, settings.mirror)`, puis affichage dans le panneau central en conservant le ratio 16:9 (bandes si nécessaire). La cadence de rendu est limitée à `settings.fps` (`request_repaint_after`). Quand la fenêtre est réduite, aucun rendu.

Pour vérifier visuellement les articulations sans tracking, un bouton "Pose de test" (visible seulement en build debug) applique une pose qui oscille : tête yaw ±0.5, bras droit levé, coude plié.

- [ ] **Step 3: Panneau de réglages (droite, largeur 300)**

- Skin : champ pseudo + bouton "Charger" (désactivé si le pseudo est invalide) ; bouton "Fichier .png..." (`rfd::FileDialog`, filtre png) ; bouton "Revenir au pseudo" si un fichier est actif ; ligne d'état : source du skin et avertissement éventuel.
- Décor : "Choisir une image..." (png, jpg, jpeg) ; "Décor par défaut".
- Sortie : liste résolution (360p, 720p, 1080p) ; liste fps (15, 30, 60). Un changement appelle `Renderer::resize` et réenregistre la texture egui.
- Miroir : case à cocher.
- Langue : Français / English. Tous les libellés passent par une fonction `t(lang, Key) -> &'static str`.
- "À propos" : version, "Développé par AzurHOSTS (azurhosts.com), propulsé par AzurWare.fr", crédit Niam, mention Mojang, licence MIT.
- Barre du bas : fps mesuré de l'aperçu ; "Caméra virtuelle : bientôt (jalon 3)".

Tout changement de réglage est sauvegardé (au plus une écriture par seconde, et une dernière à la fermeture). Les chargements de skin et de décor se font dans un thread, jamais dans le thread d'interface ; une erreur s'affiche dans la ligne d'état et laisse l'affichage courant intact.

- [ ] **Step 4: Compiler et lancer**

Run: `cargo run -p mcv-app`
Expected: la fenêtre s'ouvre ; le skin Izouku apparaît en plan buste sur le dégradé en moins de 3 secondes.

- [ ] **Step 5: Vérification manuelle**

Chaque ligne doit être constatée à l'écran :
1. Le skin Izouku est net (pixels carrés, pas de flou), seconde couche visible.
2. "Pose de test" : tête, bras et coude bougent, aucun trou entre les parties.
3. Pseudo `Notch` + "Charger" : le skin change. Pseudo `zzzzzzzzzzzzzzzz` : message "joueur introuvable", le skin reste.
4. Fichier `.png` qui n'est pas un skin : message d'erreur, le skin reste.
5. Décor : une photo JPEG remplit le cadre sans déformation.
6. Miroir : l'image s'inverse.
7. Réduire, restaurer, redimensionner au minimum : pas de plantage.
8. Fermer et relancer : tous les réglages sont revenus.
9. Couper le réseau, vider `%LOCALAPPDATA%\MinecraftVTubing\skins\`, relancer : skin neutre et avertissement.
10. Gestionnaire des tâches, fenêtre visible, 720p 30 fps : relever CPU, GPU et RAM, et les noter dans la description du commit.

- [ ] **Step 6: Build release et contrôles**

Run: `cargo build --release; cargo fmt --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace; cargo deny check`
Expected: tout passe ; `target\release\minecraft-vtubing.exe` existe et se lance sans console.

- [ ] **Step 7: README et commit**

Ajouter au README une capture d'écran de la fenêtre (avec le skin neutre généré par le code, pas un skin de joueur) et l'état "Milestone 1 done".

`git commit -m "feat(app): fenetre, apercu du skin et reglages" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."` puis `git push`.
Expected: CI verte sur `main`.

---

### Task 8: Installeur simple publié sur GitHub Releases

Ajoutée à la demande de Dylan pendant l'exécution ("créer sur GitHub un installeur simple").

**Files:**
- Create: `installer/minecraft-vtubing.iss`, `.github/workflows/release.yml`
- Modify: `README.md` (section installation)

**Interfaces:**
- Consumes: `target\release\minecraft-vtubing.exe` (Task 7).
- Produces: à chaque tag `v*`, une release GitHub avec `MinecraftVTubing-Setup-<version>.exe` et `SHA256SUMS.txt`.

- [ ] **Step 1: Script Inno Setup (`installer/minecraft-vtubing.iss`)**

- `AppName=Minecraft VTubing`, `AppPublisher=AzurHOSTS`, `AppPublisherURL=https://azurhosts.com`, `AppVersion` passé en ligne de commande (`/DAppVersion=...`), `AppId` = un GUID fixe généré une fois.
- Installation par utilisateur, sans droits admin : `PrivilegesRequired=lowest`, `DefaultDirName={autopf}\Minecraft VTubing`. (Le jalon 3 passera en admin pour enregistrer la DLL de caméra virtuelle.)
- `MinVersion=10.0.22000` (Windows 11), `ArchitecturesAllowed=x64compatible`, `ArchitecturesInstallIn64BitMode=x64compatible`.
- Fichiers : l'exe et `LICENSE`. Raccourci menu Démarrer, raccourci bureau en option décochée, case "Lancer Minecraft VTubing" en fin d'installation.
- Langues : français et anglais. Compression `lzma2`, `SolidCompression=yes`.
- Désinstallation : supprime les fichiers installés ; ne touche pas à `%APPDATA%\MinecraftVTubing` ni `%LOCALAPPDATA%\MinecraftVTubing`.
- `OutputBaseFilename=MinecraftVTubing-Setup-{#AppVersion}`.

- [ ] **Step 2: Workflow de release (`.github/workflows/release.yml`)**

- Déclencheur : `push` sur les tags `v*.*.*` uniquement. `permissions: contents: write` sur le seul job de publication, `contents: read` ailleurs.
- `windows-latest` : checkout, toolchain stable, `cargo test --workspace`, `cargo build --release --locked`, vérification que la version du tag égale la version de `mcv-app` dans `Cargo.toml` (échec sinon), compilation de l'installeur avec `iscc` (Inno Setup est préinstallé sur les runners `windows-latest` ; sinon `choco install innosetup -y`), génération de `SHA256SUMS.txt` (`Get-FileHash`), publication avec `gh release create "$tag" --generate-notes` et les deux fichiers.
- Actions tierces épinglées par SHA. Aucun secret autre que `GITHUB_TOKEN`. Le nom du tag n'est jamais interpolé directement dans un script : il passe par une variable d'environnement.

- [ ] **Step 3: README**

Section "Installation" (anglais + français) : lien vers la page Releases, vérification du SHA-256, avertissement SmartScreen (binaire non signé : "Informations complémentaires" puis "Exécuter quand même"), Windows 11 requis.

- [ ] **Step 4: Vérifier en local si Inno Setup est disponible**

Run: `iscc /DAppVersion=0.1.0 installer\minecraft-vtubing.iss`
Expected: `MinecraftVTubing-Setup-0.1.0.exe` produit. Si `iscc` est absent en local, le noter et s'appuyer sur le workflow.

- [ ] **Step 5: Commit, tag et release**

`git commit -m "feat(installer): installeur Inno Setup et workflow de release" -m "Developped by AzurHOSTS.com and powered by AzurWare.fr."`, `git push`, puis `git tag v0.1.0; git push origin v0.1.0`.
Expected: le workflow "release" passe ; la page Releases contient l'installeur et `SHA256SUMS.txt` ; les notes de release créditent AzurHOSTS.
