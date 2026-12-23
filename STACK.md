# Explorateur — stack technique (document de référence)

Doc de référence du projet. La présentation publique (en anglais, avec les performances) est dans [README.md](README.md).
Tout ce qui suit est relevé dans le code de `main` (version 0.22.2). Rapports de relecture (EGM) dans `egm/`,
hors dépôt.

## 1. But et direction

- **À quoi ça sert** : explorateur de fichiers Windows rapide, pensé pour travailler avec des agents IA qui
  modifient des fichiers en continu. Les changements sur le disque apparaissent en direct, sans recharger la vue.
- **Ce qu'il remplace** : l'Explorateur Windows au quotidien (il peut devenir l'explorateur par défaut :
  Win+E et dossiers ouverts depuis le Bureau ou d'autres applis). Le Bureau et la barre des tâches restent à Windows.
- **Principes** :
  - léger : rendu CPU sans contexte GPU (~40–45 Mo de RAM **sans** l'index global ; ~160 Mo juste après son
    premier parcours, et il est activé par défaut ; exe unique de ~21 Mo) ;
  - jamais bloquer l'interface : lectures de dossiers, contenus de fichiers, réseau, git, décodages et calculs
    lourds tournent sur des threads ; le fil de l'interface ne fait que des vérifications ponctuelles d'un seul
    chemin (existe-t-il, est-ce un dossier) après une action ou un événement ;
  - pas de droits admin, pas d'installateur, réglages dans un simple fichier JSON ;
  - comportement Windows natif là où ça compte (presse-papiers, glisser-déposer, menu clic droit, miniatures).

- **Hors périmètre** : le Bureau et la barre des tâches, les disques réseau comme cible principale (ils
  marchent, sans index ni vérifications), macOS et Linux, le stockage en ligne (la **synchro de dossiers entre
  PC** passe par Syncthing piloté, voir § 6, pas par un cloud).
- **Vocabulaire** : vue **Bureau** (navigation de tous les jours) et vue **Dev** (git, diff, commit, activité
  en direct, passes) se choisissent en haut de la barre latérale ; « **recherche globale** » = le réglage `global_index`
  (index de tous les noms de fichiers, actif par défaut, qui donne aussi l'onglet « Récents ») ; « **Pause** »
  = bouton du flux d'activité de la vue Dev ; E1 / E2 / E3 / T3 = numéros des pistes dans `C:\Dev\QOL.md`
  (E1 rafales d'agent, E2 récents partout, E3 carte de l'espace, T3 aperçu rapide par le lecteur).

## 2. Stack

| Domaine | Choix |
|---|---|
| Langage | Rust, édition 2024 (`rust-version = "1.95"` dans Cargo.toml, toolchain MSVC). Testé avec rustc 1.99.1 |
| UI | `egui` 0.37.0 (mode immédiat) — pourquoi : listes virtualisées et état simple à redessiner à chaque événement disque ; même base que les autres apps (thème et composants du socle) |
| Fenêtre / entrées | `winit` 0.30.13 + `egui-winit` 0.37.0 (features `clipboard`, `links`), boucle d'événements écrite à la main (pas d'eframe : eframe impose un contexte GPU, et il faut garder la main sur le moment où l'on redessine pour rester à 0 % au repos) |
| Rendu | CPU : `hdrshot-egui-backend` 0.2.0 (rastériseur egui logiciel, cache par tuiles de 64 px, crate `egui_software_backend`) + `softbuffer` 0.4.8 (présentation GDI). Ordre des pixels `Bgra`. Pourquoi : un contexte OpenGL/DirectX coûte ~150 Mo de mémoire pilote à lui seul. Repli si la crate tierce casse : la forker (petite, sans dépendance lourde), ou revenir à `egui_glow` en acceptant ~150 Mo de plus |
| Fichiers | `notify` 8.2.2 (suivi live), `trash` 5.4.0 (corbeille + restauration), `open` 5.4.5, `zip` 9.7.3 (deflate), `ignore` 0.4.34 (parcours ripgrep, `.gitignore`), `rayon` 1.12.0, `memchr` 2.8.3 |
| Socle commun | [`socle`](https://github.com/Desarrh/socle) v0.8.0 (tag git ; pour développer le socle en même temps, renommer `.cargo/config.toml.off` en `config.toml`, qui le remplace par `../socle` — fichier ignoré par git), features `ui images img-svg img-wic settings crash instance update testmode habillage` : thème, icônes vectorielles, composants (champ avec autocomplétion, palette Ctrl+K, aide F1, contrôle segmenté), recherche floue, raccourcis (`keys`), miniatures + cache disque, réglages, journal de plantage, instance unique, mise à jour |
| Images | décodeurs du socle (`socle::images` : png, jpeg, gif, webp, bmp, ico, tiff, qoi, tga, dds (BC1-3), hdr, psd/psb, svg, aperçus RAW, + tout ce que WIC sait lire : HEIC, AVIF…) ; pas d'EXR ni de JXL (features `img-exr` / `img-jxl` du socle non activées) ; `image` 0.25.10 reste pour l'icône de fenêtre et les tests |
| Divers | `crossbeam-channel` 0.5.17, `serde`/`serde_json` 1, `chrono` 0.4.45, `dirs` 7.0.0, `regex` 1.13.2, `bytemuck` 1 |
| API Windows | `windows-sys` 0.61.2 (FindFirstFileExW, GetDiskFreeSpaceExW, presse-papiers CF_HDROP, registre, ShellExecuteExW « properties », GetAsyncKeyState) et `windows` 0.62, comme le socle (IShellItemImageFactory pour les miniatures, IContextMenu/2/3 + SetWindowSubclass pour le menu natif, GDI) |
| Build | `build.rs` + `winresource` 0.1.34 : icône `assets/icon.ico` et nom « Explorateur » intégrés à l'exe |
| Synchro (optionnelle) | **Syncthing** (open source, MPL 2.0) piloté par son API REST locale : `syncthing.exe` téléchargé à la demande depuis `github.com/syncthing/` (empreinte SHA-256 du champ `digest`, `sha2` 0.10.9), lancé sans fenêtre, mis à jour par lui-même. Choix et mesures : [docs/SYNCHRO-FAISABILITE.md](docs/SYNCHRO-FAISABILITE.md) |
| Outils externes (optionnels) | `git` (vue Dev ; la commande `git` plutôt que `gix` : même comportement que le git de l'utilisateur, hooks et configuration compris), `curl.exe` (mises à jour, fourni avec Windows 10/11), Windows Terminal / PowerShell, VS Code (`code`), app Claude (lien `claude://code/new?folder=`), [lecteur universel](https://github.com/Desarrh/lecteur-universel) |

**Build release** : `cargo build --release` → `target\release\explorateur.exe`.
Profil release : `lto = "thin"`, `codegen-units = 4`, `strip = true`. En dev, dépendances en `opt-level = 2`.
**Exe utilisé au quotidien** : `dist\Explorateur.exe` (raccourci du menu Démarrer), mis à jour par `scripts\maj.ps1`.

## 3. Architecture

| Fichier | Rôle |
|---|---|
| `src/main.rs` | Boucle winit, une ou plusieurs fenêtres (`Runner` / `Fenetre`), rendu CPU (egui → tessellation → rastériseur → softbuffer), glisser-sortir OLE, menu natif, mode test (`socle::testmode`) |
| `src/app.rs` | État (`App`, `Tab`, `Repo`, `Settings`), actions (`enum Action`), suivi live, tri/filtre, git, raccourcis clavier |
| `src/ui.rs` | Dessin : onglets, barre d'outils, barre latérale, liste et grille virtualisées, double volet, aperçu, vue Dev, fenêtres |
| `src/extras.rs` | Palette « Aller à » (Ctrl+P), aperçu plein écran (Espace), renommage en lot |
| `src/commands.rs` | Liste des commandes de la palette Ctrl+K et de l'aide F1 (`App::commands`, `App::run_command`) |
| `src/fsx.rs` | Lecture des dossiers, `Entry`, formats taille/date, types de fichiers ; **seule** liste des dossiers bruyants (`is_build_dir`, `is_system_dir`, `is_noisy_dir`) et **seule** boucle `FindFirstFileExW` (`for_each_entry`) |
| `src/thumbs.rs` | Miniatures sur 2–4 threads, la demande la plus récente d'abord, 200 en attente au plus (décodeurs du socle + cache disque QOI, sinon fournisseur Windows) |
| `src/ops.rs` | File d'opérations (copie, déplacement, renommage, corbeille, zip, conversion) avec annulation |
| `src/copie.rs` | Copie, et déplacement d'un disque à l'autre : huit fils pour les petits fichiers, un seul pour les gros, « .partiel » jusqu'au dernier octet, seul ce qui a été copié est effacé |
| `src/corbeille.rs` | Seule porte vers la Corbeille (jeter, restaurer, message clair) ; pendant les tests, un dossier temporaire la remplace |
| `src/sizes.rs` | Taille des dossiers en parallèle (rayon + `fsx::for_each_entry`), cache des sous-dossiers réutilisé par les calculs suivants |
| `src/spacemap.rs` | Carte de l'espace disque (E3) : arbre lu sur un thread, disposition « en carrés », dessin et clics |
| `src/index.rs` | Index global des noms de fichiers (Ctrl+P) avec date de modification et taille approchée (un octet logarithmique pris sur le remplissage du nœud : 0 octet de plus ; la borne exacte est vérifiée sur le disque), sauvegardé sur disque (`EXPLIDX3`, v1 et v2 relues) |
| `src/filtre.rs` | Recherche à filtres (`type:` `ext:` `size:` `dm:`, jokers), commune au filtre du dossier, à la recherche récursive, à Ctrl+P et à l'API |
| `src/api.rs` | Interface JSON pour agents (`Files.exe --api`, mode d'emploi `docs/API.md`) : la demande passe par le tube d'instance, la réponse par un tube à usage unique créé par le client (`\\.\pipe\Files-api-<128 bits>`, seul nom accepté) ; traitée dans `user_event`, donc aussi fenêtre réduite ; lecture, `open`, `reveal`, jamais d'écriture ; coffres traités comme absents |
| `src/commentaires.rs` | Remarques sur un diff (vue Dev) et demande prête pour l'agent ; en mémoire seulement |
| `src/bloque.rs` | Programmes qui utilisent un fichier (Restart Manager, sans admin), appelé par `ops.rs` quand une opération échoue ; ne ferme rien |
| `src/recents.rs` | Récents partout (E2) : onglet virtuel `::Récents`, surveillance en direct des disques fixes, filtres de bruit |
| `src/bursts.rs` | Rafales d'agent (E1) : regroupement des changements d'un dépôt en passes, instantanés avant/après |
| `src/git.rs` | Statut, diff, commit, push, restauration ; instantanés des passes (index temporaire + `write-tree`) |
| `src/places.rs` | Barre latérale : accès rapide personnalisable, groupes d'épingles repliables, couleurs de fichiers et dossiers (et leur suivi lors des renommages / déplacements) |
| `src/sysicons.rs` | Icônes Windows (réglage « Icônes des fichiers ») : lues par le Shell sur un thread, cache par extension (par fichier pour `.exe` `.lnk` `.ico` `.url` `.msc`) |
| `src/winx.rs` | Presse-papiers de fichiers, glisser vers l'extérieur (`SHDoDragDrop`), menu Windows natif, explorateur par défaut (registre HKCU), Claude Code, ouvrir avec, terminal |
| `src/synchro.rs` | Synchro de dossiers : installation de Syncthing, config, démarrage, client HTTP/1.0 de l'API locale, invitations, versions (« remonter le temps »), conflits, clé « Exécuter », fil de suivi (`Hub`) |
| `src/synchro_ui.rs` | Interface de la synchro : section de la barre latérale, menus, fenêtres, pastilles, auteur dans l'aperçu (`SyncState`, `SyncAct`) |
| `src/shellwin.rs` | Fenêtre inscrite dans `IShellWindows` (explorateur par défaut) : « Afficher dans le dossier » des autres applis (`SHOpenFolderAndSelectItems`) |
| `src/partage.rs` | Envoi par lien : liens (`liens.json`), serveur HTTP/1.1 minimal (page, téléchargement avec reprise `Range`, mot de passe), tunnel Cloudflare rapide (`cloudflared`), processus de fond `--partage` |
| `src/partage_ui.rs` | Fenêtres « Envoyer par lien » et « Mes liens », QR code (`qrcode`, aussi pour appairer un téléphone Android) |
| `src/viewer.rs` | Lien avec le lecteur universel (ouvrir, aperçu via `--apercu`, `--formats`, `--convert`) |
| `src/mesure.rs` | Banc de mesure, mode test seulement (`EXPLORATEUR_MESURE`, `EXPLORATEUR_DEFILER`) : 1re image, dossier affiché, temps par image en défilant (§ 4, Habillage) |
| `src/tests.rs` | Tests unitaires (`cargo test --release`) + 3 benchmarks et 4 captures sans fenêtre, ignorés par défaut (`bench_affichage` : 10 000 fichiers) ; bancs de l’intégration Windows dans `src/shellwin.rs` (§ 6, explorateur par défaut) |

**Plusieurs fenêtres** : un seul processus, un seul fil d'interface ; chaque `Fenetre` a son contexte egui et son
`App`. La première (`App::principale`) enregistre les réglages, cherche les mises à jour et suit la synchro ; si on la
ferme, la suivante prend sa place (`App::succeder`). Index et « Récents » sont partagés (`Arc`, `Rc`) ; ce qui leur
survit réveille la première par `CTX_COMMUN`. Réglages communs fusionnés clé par clé (`App::changements`,
`recevoir_reglages`) : seuls onglets, vue et taille sont propres à une fenêtre (`PROPRES`, `AutreFenetre`, rouverts au
lancement). Glisser d'une fenêtre à l'autre passe par le glisser-déposer de Windows, comme vers une autre appli.
**Dossiers dépliés** : leur contenu est dans `Tab::entries` avec `niveau` > 0, la vue reste une liste plate
virtualisée. Une seule surveillance récursive sur le dossier de l'onglet (une par dossier déplié empêcherait de renommer
leurs parents), filtrée avant de réveiller l'interface (`App::utiles`).
**Arbres de travail** : `git worktree list` et un `git status` sans verrou par arbre, sur un thread, quand un de leurs
fichiers change (2 s au plus), jamais de sondage.

**Flux de données** : à chaque image, `App::tick()` vide les canaux (chargements de dossiers, événements
`notify`, résultats git, opérations, miniatures, tailles, index, mises à jour, dossiers reçus d'une 2ᵉ instance),
puis `handle_keys()`, puis `draw()` qui ne fait que **collecter des `Action`**, appliquées ensuite par
`apply_actions()`. Règle : ce qui touche aux fichiers, au disque ou à plusieurs parties de l'état passe par une
`Action`. Exceptions assumées, modifiées directement pendant le dessin : bascules de réglages (thème, vue, options
du menu ⋯, dont l'index global et l'explorateur par défaut), effacement du flux d'activité, commandes de la
palette Ctrl+K, envoi du renommage en lot à la file, demandes `--formats` au lecteur, et le volet actif pendant
le dessin du double volet.
Les événements disque sont regroupés par image et appliqués en place à la liste (pas de rechargement).

**Threads** : boucle UI (principal : pas de lecture de dossier ni de contenu de fichier ; seulement des
vérifications ponctuelles d'un chemin, sur les disques fixes locaux seulement — événements, actions, Ctrl+P
(dossiers de l'historique : un chemin réseau ou amovible n'est pas vérifié), les 40 résultats d'une frappe, aperçu du
renommage en lot quand un champ change, sonde de conteneur au réglage « explorateur par défaut ») ; 1 icônes
Windows (si le réglage est actif) ; 1 thread par chargement de dossier ; 2–4
miniatures ; 1 file d'opérations ; 1 git (+ 1 thread par push) ; 1 pool rayon (4–16) pour les tailles ; 1 index ;
pool `ignore` pour la recherche récursive ; watcher `notify` (onglets + dépôt) ; watcher `notify` récursif des
disques fixes (récents, si la recherche globale est active) ; 1 écoute du tube d'instance (bloquante, 0 % CPU) ;
1 suivi de la synchro si elle est active (attente longue sur l'API d'événements de Syncthing, 55 s, 0 % CPU) ;
1 inscription au Shell (`shellwin`, COM multithread, seulement en explorateur par défaut ; attend sur un canal) ;
1 ménage du cache de miniatures au lancement ; threads ponctuels (mise à jour, disques et espace libre toutes
les 10 s, début d'un fichier texte pour l'aperçu, écriture des réglages, candidats d'autocomplétion de la barre
d'adresse, lecture de l'onglet « Récents », lecture de l'arbre de la carte de l'espace, réinscription de
l'explorateur par défaut).

**Au repos (CPU ~0 %)** : rien ne redessine sans raison. Seules exceptions bornées : estompage des
surlignages (8 s), toasts, vue Dev (« il y a N s » : chaque seconde la 1re minute, toutes les 30 s jusqu'à 1 h).
Les événements disque ignorés par `.gitignore` sont écartés avant tout accès au disque.
Repaint demandé par les threads via `ctx.request_repaint()` → `EventLoopProxy`.

### Traduction (français + anglais, v0.4.0)

- `socle::i18n` (socle v0.1.7) : la clé est le texte français, entouré de `socle::tr!` (`tr!("Nouveau dossier")`,
  `tr!("{n} élément|{n} éléments", n = k)`) ; l'anglais est dans `lang/en.txt` (`français = English`, anglais
  américain écrit à la main, vocabulaire de File Explorer), compilé dans l'exe. Un texte absent reste en français.
- Langue : réglage `langue` (`""` = celle de Windows, `"fr"`, `"en"`), `i18n::init` dans `main` avant la 1re image ;
  choix dans le menu ⋯ (« Langue ») ou Ctrl+K (« Langue : English »), immédiat, sans redémarrage. Le serveur
  d'envoi par lien (`--partage`) relit la langue toutes les 15 s pour la page du destinataire.
- Ce qui n'est **pas** traduit : clés et valeurs enregistrées (noms de l'accès rapide et groupe « Épinglés » :
  traduits seulement à l'affichage, `places::quick_name` / `group_name`), ids de commandes, arguments git /
  Syncthing / curl, registre, journaux, nom de l'app « Explorateur ».
- Tailles, dates et types de fichiers (`fsx.rs`) : choisis selon `i18n::current()` sans passer par la table (point
  décimal et KB / MB / GB, « File folder », « Text Document »…), sans allocation de plus en français.
- Tests : `tests::anglais_complet` (`i18n::check` + `i18n::missing` : tout `tr!("…")` du code a son anglais) ;
  captures sans fenêtre en anglais avec `CAPTURE_LANG=en`. Un texte passé par une constante (`app::NOM_INTERDIT`,
  `app::LECTEUR_ABSENT`) est ajouté à la main à la table.

### Coffre (v0.5.0)

Notes texte privées et quelques fichiers dans **un seul fichier chiffré** (`Documents\Coffre.coffre` par défaut,
tout `*.coffre` s'ouvre aussi par double-clic). Accès : entrée « Coffre » sous l'accès rapide, Ctrl+K, raccourci
réglable (Ctrl+Maj+L par défaut). Code : `src/coffre.rs` (format, cryptographie, état ouvert, fermeture
automatique, presse-papiers) et `src/coffre_ui.rs` (fenêtre).
- **Cryptographie** (RustCrypto, rien de maison) : clé maître aléatoire de 256 bits ; contenu chiffré en
  XChaCha20-Poly1305, nonce aléatoire neuf à chaque écriture, tout l'en-tête en données associées. Clé maître
  enveloppée par le mot de passe (Argon2id 128 Mo, 3 passes, 4 voies ; 12 caractères au moins ; paramètres lus
  bornés à 1 Go) et, si activé, par **Windows Hello** : une clé `KeyCredentialManager` par coffre (TPM ou
  protégée par Windows) signe un défi fixe ; la clé d'enveloppe est le SHA-256 de la signature (RSA PKCS#1 v1.5,
  déterministe). Sans geste Hello, pas de signature, donc pas de clé. L'ancienne enveloppe DPAPI seule n'est plus
  lue : un tel coffre s'ouvre une fois par le mot de passe, puis Hello est refait. Sans Hello sur le PC,
  l'enveloppe est retirée et seul le mot de passe sert. Changer de mot de passe retire Hello (à réactiver).
- **Jamais en clair sur le disque** : contenu déchiffré en mémoire seulement (`zeroize` à la fermeture), écriture
  atomique de chiffré ; `.coffre` exclu de l'index, des « Récents », des miniatures, de l'aperçu (volet et plein
  écran). Les fichiers ajoutés sont copiés (l'original reste) ; « Enregistrer une copie » écrit en clair là où
  l'utilisateur le demande, sous un nom nettoyé (`coffre::nom_sur`, contrôle du dossier parent).
- **Fermeture** : un fil referme après N minutes sans activité (5 par défaut, réglable, même fenêtre réduite),
  plus `WM_WTSSESSION_CHANGE` (verrouillage) et `WM_POWERBROADCAST` (veille) sur la fenêtre principale.
- **Copier** une ligne / « Copier la valeur » d'une ligne « libellé : valeur » : formats
  `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0`,
  `CanUploadToCloudClipboard = 0`, effacé après 30 s s'il n'a pas changé.
- **Écritures** : en arrière-plan après 0,8 s sans frappe ; un numéro de version empêche une écriture plus
  ancienne d'écraser une plus récente (changement de mot de passe compris, test `coffre_ordre_des_ecritures`).
- **Limites** : une fois ouvert, le contenu est en mémoire du processus (un programme qui tourne sous le même
  compte pourrait le lire) ; egui peut garder des copies de texte (annulation des champs, mise en page) jusqu'à
  leur réutilisation ; la fenêtre Windows Hello n'est pas rattachée à celle de l'Explorateur (pas d'interop pour
  `KeyCredentialManager`) ; activer Hello demande deux gestes (création de la clé, puis signature) ; la vraie
  fenêtre Hello n'est pas testée automatiquement (règle n° 0) : les tests utilisent des signatures factices.

## 4. Direction artistique

### Habillage (v0.6.0, socle 0.2 ; v0.6.1, socle 0.2.1 ; v0.7.0, socle 0.2.2)

Direction « verre clair » : la maquette A (`C:\Dev\maquettes\explorateur\explorateur-a-verre.png`, code
`explorateur_verre` dans `socle/examples/maquettes.rs`) est la **référence visuelle stricte** depuis la v0.6.1 ;
sans halo ni ombre colorée.
- **Personnalisation** (v0.9.0, socle 0.3.0) : Apparence (une colonne qui défile) ajoute police, taille du texte,
  densité, coins, profil Nuit, thèmes partagés, et une section Raccourcis. Marges et écarts des blocs × densité,
  lignes de la liste = 28 × densité (au moins la hauteur du texte + 8), écart des cartes de la grille × densité et
  bas des cartes × taille du texte ; rayons des blocs, cartes et lignes à l'échelle des coins choisis (12 = défaut,
  rien ne change sans choix). Espacements egui de l'appli posés **avant** `Habillage::new` (la densité part d'eux).
- **Raccourci du coffre** : éditeur commun du socle (Apparence et réglages du coffre) ; n'importe quelle
  combinaison, relue par `Raccourci::lire` (les anciens choix Ctrl+Maj+L / Ctrl+Alt+L / Ctrl+Maj+Y se relisent
  tels quels) ; raccourcis de l'appli et Ctrl+K suspendus pendant la saisie.
  Mesuré le 12/12 (machine chargée, 3 lancements alternés, médiane) : 1re image 87 → 102 ms (84 à 133 des deux
  côtés : bruit), CPU au repos 0 → 0, RAM 28,8 → 29,4 Mo.
- **Thème** (v0.6.1) : Sombre / Clair / Comme Windows dans Apparence et Ctrl+K (`hab.reglages`,
  `hab.commandes`, `hab.executer`) ; l'habillage décide (`hab.sombre()`), « Comme Windows » suit Windows en
  direct. Le bouton soleil / lune bascule Clair ↔ Sombre (`set_mode_theme`). L'ancien réglage `dark` est lu une
  fois, converti en `apparence.theme`, puis n'est plus écrit.
- **Opacité choisie** (v0.7.0, socle 0.2.2) : curseur « Opacité » de 0 à 100 % dans Apparence et Ctrl+K
  (`apparence.verre.moins / plus / zero / auto`). Les aplats que l'appli peint elle-même sur le verre (onglet
  actif, carte choisie, Bureau / Dev, champ de recherche, boutons de l'aperçu) suivent cette opacité
  (`App::opacite`, `App::voile`) ; à 0 % on voit le fond d'écran. Le verre clair est translucide.
- **Fidélité à la maquette A** (v0.7.0) : mêmes nombres que `explorateur_verre` (points egui ; captures à
  `CAPTURE_PPP=1.25`, comparées au pixel près, `C:\Dev\maquettes\explorateur\comparaison.png`) : marge 14, écart
  10, barre latérale 232 (rayon 16, entrées de 32 tous les 33, icône à 22, texte à 40, barre d'accent 3 × 16),
  onglets 36 de haut (rayon 12, actif seul en verre, texte 13), barre d'adresse 46 (rayon 14), recherche en
  pilule 30 (rayon 15), contenu (rayon 16, titre gras 18 centré à 26, cartes à 54 : vignette + 58, 12 entre
  deux, rayon 12, nom 13, détail 11,5), aperçu 300 (image 176, nom gras 17, détails toutes les 32, bouton
  d.accent 40 en pilule rayon 20, boutons secondaires 36 rayon 18 ; ombre douce sous l'image, v0.7.1), disques 54 chacun (barre 5).
- **Textes courts** (v0.7.0) : icône + infobulle partout où c'est possible ; plus de lignes d'aide ni de
  phrases d'état (« ● suivi live » → point coloré, « ouvert en 3 ms » → « 3 ms », « + Nouveau groupe » → « + »
  sur l'en-tête du dernier groupe) ; libellés du menu ⋯ raccourcis.
- **Fond** : par défaut le fond d'écran Windows flouté (`identite::EXPLORATEUR`, accent sarcelle `#0F7366` en
  clair, `#3EC6B5` en sombre) ; image, dossier en diaporama, Spotlight ou uni au choix dans **Apparence**
  (menu ⋯ ou Ctrl+K). La vue Dev peut avoir son propre fond (`hab.vue("dev")`, case « Fond propre à cette vue »).
  Réglage `apparence` dans `settings.json`. Cache des fonds : `%LOCALAPPDATA%\Explorateur\fonds\`
  (`ExplorateurTest` en mode test).
- **Blocs flottants séparés** (v0.6.1), le fond visible entre eux (marge 14, écart 10) : barre latérale,
  onglets en pastilles de verre, barre d'adresse, contenu (en-tête, liste ou grille, barre d'état), aperçu.
  Dedans, des aplats nets et des traits fins. Pas de halo, pas d'ombre colorée, pas de texte de remplissage.
- **Hiérarchie** : nom de l'appli en tête de la barre latérale ; gros titre du dossier (gras 18) + nombre
  d'éléments et taille des fichiers ; onglet actif plus clair et en gras ; dossier courant en pastille
  d'accent dans la barre d'adresse ; élément actif de la barre latérale en gras avec une barre d'accent ; titres
  de sections en petites capitales grasses. Segoe UI Bold chargé (`FontOptions { bold: true }`, ~1 Mo).
- **Barre latérale** : Bureau / Dev en haut (déplacé de la barre d'outils), icônes propres à chaque entrée
  par défaut de l'accès rapide, disques avec barre d'espace et espace libre.
- **Grille** : grandes vignettes (colonnes d'au moins 160 points étirées, photo rognée au cadre), survol en aplat,
  sélection en aplat + liseré d'accent 2 px, étiquette « modifié · 3 s » (couleur
  live, s'estompe en 8 s) sur la vignette d'un fichier changé sur le disque. Pas d'animation par cellule (un
  état par fichier vu resterait en mémoire).
- **Aperçu** : sa propre carte ; grande vignette arrondie, nom en gras, type, détails libellé / valeur séparés
  par des traits fins ; gros bouton d'accent « Mettre en fond ici » pour une image (« Ouvrir » sinon), puis
  « Ouvrir » et « Copier le chemin » côte à côte (« Mettre en fond ici » aussi au clic droit et dans Ctrl+K).
- **Dépôt** : déposer des fichiers copie ou déplace comme avant ; seulement quand la fenêtre **Apparence** est
  ouverte, une image ou un dossier déposé devient le fond (`Habillage::reglages`).
- **Mesures** (banc `src/mesure.rs`, exe release lancé caché `--test-hors-ecran`, dossier `C:\Windows\System32`
  (5 046 éléments), fenêtre 1280 × 800, médianes de 9 lancements pour le démarrage, de 3 pour le reste ;
  v0.5.0 + banc identique contre v0.6.0, fond d'écran Windows actif) :

  | | v0.5.0 | v0.6.0 |
  |---|---|---|
  | 1re image (depuis la création du processus) | 65 ms | 76 ms |
  | Dossier affiché | 83 ms | 95 ms |
  | CPU au repos (20 s) | 0 ms | 0 ms |
  | RAM privée au repos | 29 Mo | 32 Mo |
  | Défilement liste, temps par image (médiane / p95) | 5,7 / 8,7 ms | 5,2 / 7,1 ms |
  | Défilement grille (médiane / p95) | 6,0 / 7,9 ms | 5,3 / 7,0 ms |
  | Exe | 16,9 Mo | 17,8 Mo |

  v0.6.1 (blocs flottants, thème Sombre / Clair / Comme Windows), même banc, v0.6.0 remesurée le même jour
  (démarrage : 8 lancements alternés de chaque exe ; le reste : médiane de 3) :

  | | v0.6.0 | v0.6.1 |
  |---|---|---|
  | 1re image | 55 ms | 54 ms |
  | Dossier affiché | 70 ms | 68 ms |
  | CPU au repos (20 s) | 0 ms | 0 ms |
  | RAM privée au repos | 32 Mo | 32 Mo |
  | Défilement liste (médiane / p95) | 4,1 / 5,5 ms | 4,0 / 5,0 ms |
  | Défilement grille (médiane / p95) | 4,1 / 5,7 ms | 5,0 / 7,8 ms |
  | Exe | 17,8 Mo | 17,9 Mo |

  Grille : +1 ms par image (cinq zones de verre au lieu de deux, vignettes plus grandes), toujours loin des
  16 ms d'une image à 60 Hz.

  v0.7.0 (opacité choisie, maquette au pixel, textes courts), même banc, v0.6.1 remesurée le même jour
  (démarrage : 8 lancements alternés de chaque exe ; grille : 4 alternés ; le reste : médiane de 3) :

  | | v0.6.1 | v0.7.0 |
  |---|---|---|
  | 1re image | 85 ms | 77 ms |
  | Dossier affiché | 105 ms | 99 ms |
  | CPU au repos (20 s) | 0 ms | 0 ms |
  | RAM privée au repos | 31,9 Mo | 31,5 Mo |
  | Défilement liste (médiane / p95) | 5,5 / 7,6 ms | 5,5 / 7,5 ms |
  | Défilement grille (médiane / p95) | 6,4 / 9,5 ms | 5,8 / 8,2 ms |
  | Exe | 17,9 Mo | 18,0 Mo |

  (Machine plus chargée ce soir-là que pour les tableaux précédents : comparer les colonnes entre elles.)

  Le fond arrive sur un thread après la 1re image ; le verre ne ralentit pas le défilement (les panneaux
  transparents laissent moins de surfaces à peindre à egui). +11 ms au démarrage : police grasse et habillage.
  Défilement : 300 crans de molette injectés comme événements egui dans l'instance de test, une image par cran.


Défini dans le **socle** (`socle::theme` : `palette()`, `apply()`, `taille`, `arrondi`, `dim`) ; polices
chargées par `socle::theme::install_fonts` (depuis le socle 0.1.3 : **sans** la police emoji ni le gras, −13 Mo de
RAM ; Segoe UI Symbol gardée) ;
dimensions propres à l'explorateur dans `src/ui.rs` et `src/app.rs`.
Maquettes d'origine : canevas Claude Design « Explorateur Rust », artboard « B retenu ».

### Couleurs (`Palette`)

| Rôle | Clair « crème » | Sombre « bleu nuit » | Usage |
|---|---|---|---|
| `bg` | `#EFE6D3` | `#0F1B2D` | fond de fenêtre (clear color) |
| `chrome` | `#E4D8BF` | `#0B1525` | bande d'onglets, barre d'état |
| `surface` | `#F5EDDC` | `#13223A` | panneaux, liste, onglet actif |
| `side` | `#EEE4CF` | `#101D31` | barre latérale, aperçu, zone de commit |
| `code` | `#F7F0E1` | `#0D182A` | champs texte, diff, code |
| `border` | `#D6C8AA` | `#243756` | traits de 1 px |
| `soft` | `#E8DCC3` | `#1C2D48` | boutons au repos, fonds de cartes, pastilles |
| `text` | `#2A2620` | `#E7ECF4` | texte principal |
| `muted` | `#625846` | `#9FB0C8` | texte secondaire, en-têtes |
| `accent` | `#2E5E9E` | `#6FA8FF` | sélection, boutons principaux, dossiers |
| `on_accent` | `#FFFFFF` | `#0B1525` | texte sur l'accent |
| `live` | `#A9561A` | `#F2A65A` | fichier modifié en direct, pastilles « live » |
| `add` / `add_bg` | `#2F7346` / `#E0EBD6` | `#7FD49C` / `#123024` | créé, lignes ajoutées |
| `del` / `del_bg` | `#A83434` / `#F2DCD4` | `#F0A7A7` / `#341C24` | supprimé, lignes retirées, actions destructrices |
| `live_bg` | `#F1DFC4` | `#2A2420` | surlignage d'un fichier modifié |
| `sel_bg` | `#D5DDE6` | `#23406B` | ligne sélectionnée, cible de dépôt |
| `hover_bg` | `#EBE1CB` | `#182A44` | survol |

Bouton de mode actif en sombre : `#2B4470` (`Palette::seg_on()` du socle, utilisé par `socle::ui::segmented`).
**Couleurs de fichiers** (`places::file_color`, 8 teintes, contraste ≥ 3:1 sur `surface` vérifié par un test) :
clair rouge `#C0392B`, orange `#C2620F`, jaune `#9A7600`, vert `#2F7D3B`, turquoise `#0F7F78`, bleu `#2E62B8`, violet
`#7A4BB0`, rose `#B83D78` ; sombre `#FF7B72`, `#FFA657`, `#E3C75C`, `#7EE787`, `#56D4C8`, `#79B8FF`, `#C3A1FF`,
`#FF8BC4`. Menu clic droit : Renommer en `accent`, corbeille et suppression définitive en `del`. Sélection de texte : `accent` à 35 %.
Le logo (`assets/icon.ico`, `assets/icon.png` 1024 px, `assets/icon64.png` pour la fenêtre) : dossier en relief
sur un paysage turquoise, chaque taille dessinée à part (icônes D2, `C:\Dev\maquettes\icones\final-D2\explorateur\` ; `assets/icon128.png` pour le logo du panneau).

### Typographie

- Proportionnelle : **Segoe UI** (`C:\Windows\Fonts\segoeui.ttf`), secours Segoe UI Symbol puis polices egui.
- Chasse fixe : **Consolas** (chemins git, diff, code, motifs).
- Tailles (px egui) : onglets 15 ; nom de fichier 13,5 en liste, 13 en grille (méta 11,5) ; colonnes et méta 12,5 ; barre d'état 12 ;
  en-têtes de colonnes et de sections 11, en MAJUSCULES, couleur `muted` ; palette Ctrl+P 17 (saisie),
  14,5 (nom), 11,5 (chemin) ; titres de volet 15 gras.

### Formes et espacements

- Arrondis : widgets 6 ; menus 8 ; fenêtres 10 ; onglets 10 en haut seulement ; cartes de grille et
  palette 12 ; sélecteur Bureau/Dev 9 (conteneur) ; pastilles 10.
- Espacements globaux : `item_spacing` 8 × 6, `button_padding` 10 × 5.
- Hauteurs : ligne de liste 28 ; onglet 34 (largeur 130–260) ; boutons d'outils 32 × 32 ; lignes de la vue
  Dev 34 ; lignes de palette 40. Grille : cellules 156 × 176, écart 12, vignette 112 de haut.
- Panneaux : latéral 228 (min 180), aperçu 300 (min 220), diff 560 (min 320), activité 260.
- Marges : barre d'outils 12 × 8, latéral 10 × 14, aperçu 16.

### Icônes et signes

- **Icônes vectorielles du socle** (`socle::icons`, grille 24 × 24, traits colorés par le thème) :
  `Icon::for_extension` pour les fichiers (`ui::entry_icon`), `Icon::Folder` en `accent`.
- Barre d'outils : `icons::button` (32 px, `Look::tool` / `Look::active`) — ArrowLeft/Right/Up, Refresh,
  ListView / Grid / Chart (carte de l'espace), SearchDeep (recherche récursive), Sun / Moon, More (menu ⋯), Plus
  (nouvel onglet) ; barre latérale Git, Folder, Clock (Récents), Pin, Drive, ChevronRight/Down (groupes) ; tri
  ChevronUp/Down.
- Icônes des fichiers au choix (menu ⋯) : celles de l'app (vectorielles, par défaut) ou celles de Windows.
- Badge « lecture » vidéo : disque noir 59 % + triangle blanc (`play_badge`).
- « Live » : fond `live_bg` (ou `add_bg` pour un fichier créé) qui s'estompe en 8 s (`MARK_SECS`) +
  barre verticale de 3 px à gauche ; texte « modifié · 3 s ».

### Composants réutilisables

Du socle (`socle::ui`) : `paint_text_left` / `paint_text_right` / `trunc` (texte tronqué avec « … »),
`blend` (fondu de couleur), `ago` (« 3 s », « 2 min »), `segmented` (Bureau / Dev), `autocomplete_field`
(barre d'adresse et filtre : historique + dossiers / noms du dossier, flou), `Palette` (Ctrl+K),
`help_window` (F1). Propres à l'explorateur (`ui.rs` / `extras.rs`) : `play_badge`, `sort_header` (en-tête cliquable ▲▼), `rename_box` (champ de
renommage qui présélectionne le nom sans extension), lignes dessinées au `painter` + `ui.interact`
(rapide, pas de widgets par ligne), sélecteur segmenté (Bureau / Dev), fenêtres modales sur fond assombri
(Ctrl+P, plein écran), toasts dans la barre d'état.

## 5. Conventions

**Raccourcis** (liste complète avec F1 dans l'app) : Ctrl+T/W onglets, Ctrl+Tab, Ctrl+L chemin, Ctrl+F
filtre, **Ctrl+K palette de commandes**, Ctrl+P aller à (dossiers et fichiers), Alt+←/→, Retour arrière (parent), Entrée ouvrir, F2 renommer (lot si plusieurs),
Suppr / Maj+Suppr, Ctrl+C/X/V, Ctrl+Maj+C chemin, Ctrl+Maj+N dossier, Ctrl+A, Ctrl+Maj+A inverser la sélection, Ctrl+H cachés,
Ctrl+1/2/3 (et Ctrl+Maj+L / G / M) liste/grille/carte de l'espace, Ctrl+Maj+D Bureau/Dev, F3 double volet, F6 / Maj+F6 vers
l'autre volet, Ctrl+Z annuler, Ctrl+Y (ou Ctrl+Maj+Z) rétablir, Espace plein écran, F5, Maj+clic droit menu Windows, clic molette = nouvel
onglet, lettres = aller au fichier ; aussi Ctrl+Maj+Tab (onglet précédent), Alt+↑ (parent), boutons
précédent / suivant de la souris, Début / Fin / Pg.préc / Pg.suiv (Maj : étendre la sélection), Échap (vide le
filtre, puis la sélection), Entrée dans le filtre (ouvre le 1er résultat), Ctrl+Entrée (commit en vue Dev ;
dans Ctrl+P : dossier dans un nouvel onglet ou ouvrir le fichier). Ctrl+chiffre marche en AZERTY grâce à `socle::keys::consume_ctrl_digit`
(touche physique).

**Réglages** : `%APPDATA%\Explorateur\settings.json` (`Settings` sérialisé par serde, `#[serde(default)]`,
écriture atomique). Écrits peu après chaque changement par `socle::settings::Saver` sur un thread (empreinte
des réglages comparée au plus une fois par seconde quand l'interface se redessine ; `Saver::debounced` : écrit
300 ms après le dernier changement, au plus tard 2 s après le premier ; erreur → toast), et à la
fermeture (`flush`). Contenu : thème, mode, vue, onglets, groupes d'épingles (`pin_groups` ; l'ancienne liste
`pinned` est migrée au lancement dans un groupe « Épinglés »), accès rapide personnalisé (`quick_custom`, `None` =
entrées par défaut), couleurs par chemin en minuscules (`colors`), icônes Windows (`windows_icons`), visites (Ctrl+P), taille de
fenêtre, historiques d'autocomplétion (adresse, filtre), commandes récentes de Ctrl+K, options
(`socle::settings`), synchro active (`sync`) et invitations ouvertes (`sync_invites`). Autres fichiers : `%APPDATA%\Explorateur\crash.log` (`socle::crash`),
`%LOCALAPPDATA%\Explorateur\index.bin`, `%LOCALAPPDATA%\Explorateur\miniatures\` (cache QOI, 500 Mo max,
ménage au lancement), `%LOCALAPPDATA%\Explorateur\synchro\` (`syncthing.exe` et sa config `home\` : clé
d'appareil, base, journal `syncthing.log`).

**Style de code** : commentaires et textes d'UI en français ; modules courts par domaine ; état
centralisé dans `App` ; actions différées ; pas d'`unwrap` sur les E/S (erreurs → toast rouge dans la barre
d'état) ; `unsafe` limité aux appels Win32 de `winx.rs`, `fsx.rs`, `index.rs`, `thumbs.rs`, `ops.rs` (espace
libre), `viewer.rs` (ressource de version), `mesure.rs` (heure de création du processus), `sysicons.rs` (COM), `shellwin.rs` (COM) et `app.rs` (vidage du presse-papiers) : Win32 et COM
seulement ; `grep unsafe src` fait foi.
Panique → `crash.log` avec pile d'appels, signalé au lancement suivant.

**Lancement / installation / mise à jour** : exe portable (zip de release à décompresser), aucun
installateur. `Explorateur.exe [dossier]`. Une 2ᵉ instance transmet le dossier à la première par
`socle::instance` (mutex nommé + tube, < 1 ms, plus de sondage). Mise à jour (`socle::update`, constante
`app::UPDATER`) : vérification de `https://api.github.com/repos/Desarrh/explorateur/releases/latest` une
fois par 24 h, asset `*windows-x64.zip` vérifié par son empreinte SHA-256 (champ `digest` de GitHub), l'exe
en cours est renommé `.old`, le nouveau le remplace, relance avec `--apres-maj`. **Essai et retour arrière**
(socle 0.1.6) : `rollback_on_panic()` et `startup()` au début de `main`, `confirm_started()` après la 1re image ;
si la nouvelle version plante, ou démarre 2 fois sans afficher d'image, l'ancienne est remise et relancée
(`--retour-maj`) et la version ratée n'est plus proposée. En dev : `scripts\maj.ps1`.
`Explorateur.exe --synchro` (clé « Exécuter » `Explorateur synchro`, HKCU) : relance Syncthing si la synchro est
active, sans fenêtre, puis s'arrête ; traité avant `socle::update::startup` (ce n'est pas un démarrage à l'essai).

**Explorateur par défaut** (HKCU seulement, `winx::default_explorer`) : verbe par défaut des classes
`Directory` et `Drive` + Win+E (`CLSID\{52205fd8-…}\shell\opennewwindow`) + verbes explicites `open` et `explore`
de ces deux classes (appels `ShellExecute` avec verbe, issue #1), seulement s'ils ne sont pas déjà définis par une
autre appli, marqués d'une valeur `Explorateur` pour ne retirer que les nôtres ; une inscription d'avant la 0.3.3 les
reçoit au démarrage. `explorer.exe <chemin>` lancé directement par une appli reste à l'Explorateur Windows. Commande `"exe" "%1"` pour un dossier
et `"exe" %1` pour un disque (avec guillemets, « C:\" » arrivait en « C:" » ; un guillemet final est de toute façon
retiré à la réception). L'ancienne valeur par défaut est gardée (`AncienDefaut`, `AncienWinE`) et remise à la
désactivation. Jamais activé depuis `target\` ni depuis un conteneur d'app ; au démarrage, chemin réinscrit si
l'exe a bougé. Secours : `Explorateur.exe --retablir-explorateur`.
« Afficher dans le dossier » (`SHOpenFolderAndSelectItems`, issue #2), comportement de Windows relevé au banc :
il cherche une fenêtre du dossier dans `IShellWindows` (entrées « en attente » comprises) ; trouvée, il lui demande
`IWebBrowserApp` → `HWND`, `Document` → service `SID_SFolderView` → `IShellView::SelectItem` ; pas trouvée, il
ouvre le dossier (verbe par défaut → 2ᵉ instance → onglet) puis attend **l'inscription** d'une fenêtre pour ce
dossier, 20 s au plus (`E_ABORT`) ; une fenêtre déjà inscrite qui change de dossier (`OnNavigate`) ne compte pas.
Donc (`src/shellwin.rs`, thread `shellwin`, après la 1re image) : à chaque changement de dossier de l'onglet actif,
réinscription sous `SWC_EXPLORER` et `SWC_BROWSER`, dossier annoncé d'abord (`RegisterPending` avec le thread de
la fenêtre, que `Register` reprend sous le même cookie : une entrée en attente orpheline ferait attendre Windows
20 s pour ce dossier) ; le fichier reçu par `SelectItem` (ou `IFolderView::SelectAndPositionItems`, ou l'ancien
chemin `SID_STopLevelBrowser` → `IShellBrowser`) part dans la boîte de réception, qui fait `ShowInFolder`.
La 0.3.3 ne fournissait pas `IWebBrowserApp` (échec immédiat en `E_NOINTERFACE`) et ne se réinscrivait pas
(20 s) ; son test appelait `QueryService` directement, sans passer par Windows. Mesures (Windows 11, instance de
test cachée) : dossier déjà affiché 22–28 ms, autre dossier affiché 87–100 ms, explorateur fermé 155–189 ms ;
le fichier est sélectionné à chaque fois. Un fichier passé en argument (ou par une 2ᵉ instance) est aussi montré
dans son dossier. Pas en mode test (sauf banc) ni depuis un conteneur. Non redirigé : `explorer.exe <chemin>` lancé
directement.

**Fenêtre réduite (issue #2, v0.7.4).** Réduite, la fenêtre n'a plus de surface : `paint` ne tourne plus, donc
le dossier transmis par la 2ᵉ instance n'était ni ouvert ni inscrit, et Windows attendait 20 s (`E_ABORT`) à
chaque « Afficher dans le dossier » d'un autre dossier — typiquement le 2ᵉ essai, une fois l'explorateur réduit.
Le fil qui reçoit la 2ᵉ instance rouvre désormais la fenêtre sans l'activer (`winx::restore_no_activate`,
`ShowWindowAsync`). Mesures (10 appels d'affilée, fil STA qui pompe comme Chrome ou MTA, PIDL relatif ou
absolu) : fenêtre réduite sur un autre dossier 120–790 ms au 1er appel (lancement de la 2ᵉ instance), puis
6–120 ms ; avant : 20 s à chaque appel. Si Windows trouve déjà la fenêtre, il lui envoie des messages : le fil de
la fenêtre doit les pomper (le test le fait).

**Bancs de l'intégration Windows** (ignorés par défaut, `cargo build --release` d'abord, depuis une session Claude :
ils exigent le conteneur MSIX) : `banc_selection_lancement` (issue #2 ; `BANC_DEJA_OUVERT=1`, `BANC_FERME=1`, `BANC_REDUIT=1`,
`BANC_STA=1`, `BANC_PIDL_ABSOLU=1`, `BANC_APPELS=n` (10), `BANC_PAUSE=ms` (400)),
`banc_verbes_open_explore` et `banc_depot_ole_meme_disque` (issue #1), `banc_menage` (retire les entrées en
attente orphelines des dossiers de banc). Règle n° 0 : instances `--test-hors-ecran` ; l'association de test
n'est écrite que dans le registre virtualisé du conteneur (vérifié avant tout appel à Windows) ;
`LockSetForegroundWindow` pendant l'appel ; instances fermées (WM_CLOSE, puis arrêt) après vérification du chemin de l'exe. En mode
test, `EXPLORATEUR_BANC_SHELL=<journal>` active l'inscription et note ce que l'instance reçoit,
`EXPLORATEUR_BANC_DEPOT=<fichier>` dépose ce fichier sur la fenêtre par son `IDropTarget` OLE (`shellwin::banc_drop`).
Toujours actifs dans `cargo test` : le vrai `SHOpenFolderAndSelectItems` sur une fenêtre « message seulement »,
10 appels d'affilée depuis un fil STA puis 10 depuis un fil MTA (< 500 ms chacun, chaque fichier reçu) et l'absence d'entrée orpheline.

**Conteneur MSIX** : tout ce que lance l'app Claude (commandes, `maj.ps1`) écrit ses nouveaux fichiers
d'AppData dans `%LOCALAPPDATA%\Packages\Claude_…\LocalCache`, invisible pour l'utilisateur, et son registre
HKCU est aussi virtualisé. Donc : relancer l'explorateur via `explorer.exe "<exe>"` (`maj.ps1 -Relancer` le
fait), sauvegardes et fichiers de test sous `C:\Dev`. `winx::virtualized()` le détecte (fichier sonde) ; le
réglage « explorateur par défaut » refuse alors d'écrire. Pour lire ou réparer les vraies données depuis une
session Claude : petit exe sans fenêtre lancé par `explorer.exe` (voir `target\horsboite`, non versionné).

**Mode test (règle n° 0)** : `--test-hors-ecran` ou `SOCLE_TEST=1` → fenêtre invisible et sans focus
(`socle::testmode::hide`), priorité basse, nom d'app `ExplorateurTest` (mutex, tube, cache, journal à part),
réglages d'`ExplorateurTest`. Les tests visuels se font **sans fenêtre** : `tests::capture_png`
(egui + rendu CPU dans un tampon → PNG), p. ex. `CAPTURE_DIR=<dossier> cargo test --release capture_ -- --ignored`.
Un test ne surveille jamais les vrais disques ni l'instance de l'utilisateur.

**Git** : auteur `Desarrh <175427122+Desarrh@users.noreply.github.com>`, pas de mention de Claude dans
les commits. Dépôt public `Desarrh/explorateur`.

## 6. Fonctionnalités (codées et testées ; celles pas encore vérifiées à l'écran sont listées au § 8)

- Onglets, historique, fil d'Ariane cliquable ou éditable, accès rapide, épingles, disques avec espace libre.
- Liste triable (tri naturel) ou grille de miniatures ; aperçu (image, image de vidéo, texte/code, méta).
- Miniatures de presque tous les formats d'image (socle, cache disque : 2ᵉ affichage instantané) ; sinon
  miniatures Windows : vidéos, PDF, Office, PSD, pochettes audio.
- Suivi live (surlignage 8 s, pas de rechargement, écritures atomiques sans clignotement).
- Filtre flou avec autocomplétion (historique + noms du dossier), recherche récursive parallèle qui
  respecte `.gitignore` ; barre d'adresse avec autocomplétion (sous-dossiers + dossiers fréquents).
- Palette de commandes Ctrl+K (toutes les actions, récentes en tête) ; aide F1 générée depuis la même liste.
- Ctrl+P : dossiers fréquents/récents + index des fichiers des disques fixes (~2 M noms, ~5 ms) ; jamais indexés
  (à toute profondeur) : `Windows`, `WinSxS`, `.git`, `$Recycle.Bin`, `System Volume Information`, `$Windows.~BT`,
  `$WinREAgent` et les dossiers de build (`fsx::is_system_dir`, `is_build_dir`).
- Taille des dossiers en arrière-plan (parallèle, cache).
- Double volet, renommage en lot (motifs, regex, aperçu des conflits).
- Aperçu rapide (Espace, T3) : `lecteur-universel --apercu <fichier>`, qui transmet lui-même à son aperçu déjà
  ouvert (instance unique du socle) ; si le lecteur manque, échoue ou sort en erreur dans les 1,2 s, aperçu plein
  écran intégré (← → pour naviguer), sans erreur. On ne parle jamais directement au tube du lecteur.
- Copier/couper/coller compatible Explorateur, glisser-déposer entrant et **sortant** (Bureau, Discord…).
  Copie et zip : l'élément choisi est suivi s'il est un lien, mais les liens et jonctions à l'intérieur sont
  ignorés (pas de boucle) ; déplacés vers un autre disque, ils sont recréés.
- Un fichier refusé n'arrête pas les autres ; un déplacement qui ne passe pas en entier est défait à l'arrivée et
  reste entier au départ. Fermer la fenêtre pendant une opération pose la question (`App::fermeture`).
- Annulation (copie, déplacement, renommage, création, corbeille, zip, conversion). Renommages et annulations
  dans l'ordre qui libère les places (b→a, c→b), un nom temporaire pour les seuls échanges (a→b, b→a) ; rien n'est
  jamais écrasé. Une annulation arrêtée (fichier utilisé) reste possible.
- Zip / dézip, nouveau dossier/fichier, corbeille / suppression définitive, propriétés, ouvrir avec. Dézip
  entrée par entrée : chemins sûrs seulement, liens ignorés, 64 Go et l'espace libre au plus, chaque entrée
  limitée à sa taille annoncée, annulable. Dates gardées dans les deux sens, marque « venu d'internet » recopiée
  sur chaque fichier extrait.
- Menu Windows natif complet (sous-menus « Envoyer vers », « Ouvrir avec » câblés).
- Vue Dev : changements git (+/−), cases de commit, diff, commit, push, restauration, flux d'activité.
- **Rafales d'agent** (E1) : dans l'activité en direct, vue « Passes » : les changements faits d'affilée
  (20 s de silence ferment une passe) sont regroupés ; diff cumulé de la passe dans le volet de droite,
  « Annuler la passe » (état d'avant, fichiers créés à la corbeille) puis « Rétablir », Claude Code sur le
  dépôt. Instantanés git sans toucher à l'index, à la branche ni à l'historique : index temporaire
  (`GIT_INDEX_FILE`), contenus copiés **tels quels** (`hash-object --no-filters`) et remis octet pour octet
  (`cat-file --batch`) ; l'instantané de base prend aussi les fichiers suivis modifiés et les non suivis
  (5 000 fichiers / 256 Mo au plus) et note la fin de ligne réelle des fichiers suivis (`ls-files --eol`), remise
  après `git restore`. La corbeille ne prend que ce que la passe a créé (ou supprimé, quand on la rétablit) ;
  un dossier supprimé revient avec son contenu ; un fichier dont l'état d'avant est inconnu reste tel quel
  (signalé). Une passe qui démarre pendant un instantané attend son résultat pour son « avant ». Toutes les
  commandes git prennent les chemins à la lettre (`GIT_LITERAL_PATHSPECS`).
- **Récents partout** (E2) : onglet « Récents » (barre latérale, seulement avec la recherche globale) — les
  300 fichiers modifiés en dernier sur les disques fixes, en direct (rechargé au plus toutes les 2 s quand il est
  affiché). Ignorés (`fsx::is_noisy_dir`, `recents::noisy_file`) : AppData, ProgramData, Program Files, steamapps,
  temp, dossiers commençant par `.` ou `$`, builds ; fichiers `.log` `.lock` `.tmp` `.part` `.crdownload` `.etl`,
  `~$*`, `desktop.ini`… Se comporte comme un dossier (ouvrir, aperçu, glisser, menu).
- **Couleurs** : clic droit → Couleur (8 teintes ou Aucune), sur le nom et l'icône en liste et en grille
  (pastille sur une miniature), par chemin ; suit les renommages et déplacements faits par l'explorateur
  (`App::follow_moves`, qui met aussi à jour épingles et accès rapide).
- **Accès rapide personnalisable** : retirer une entrée (même par défaut), ajouter un dossier (clic droit, ou le
  glisser sur le titre « Accès rapide »), réordonner en glissant, « Rétablir les entrées par défaut » (clic droit
  sur le titre).
- **Groupes d'épingles** : en-têtes ▸/▾ repliables (état mémorisé), créer / renommer / supprimer / monter /
  descendre un groupe, « Épingler dans » → groupe ou « Nouveau groupe… », glisser une épingle d'un groupe à
  l'autre ou un dossier sur un en-tête.
- **Carte de l'espace disque** (E3) : 3ᵉ vue (Ctrl+3), rectangles proportionnels imbriqués sur 4 niveaux,
  couleurs par type ; clic = entrer, survol = taille et part, clic droit = ouvrir / afficher / corbeille.
- Explorateur par défaut (Win+E, dossiers), instance unique, thème clair/sombre, réglages persistants.
- Lecteur universel : ouvrir les médias, « Convertir en » ; « Ouvrir Claude Code ici » dans l'app Claude.
- Mise à jour automatique depuis GitHub, journal de plantage, icône et nom dans le Gestionnaire des tâches.
- **Envoi par lien** (façon SwissTransfer, clic droit « Envoyer par lien… », ⋯ « Mes liens d'envoi », Ctrl+K) : lien
  `https://….trycloudflare.com/t/<jeton 128 bits>`, 24 h par défaut (7 j, 30 j, sans limite), mot de passe facultatif
  (SHA-256 jeton|mot de passe ; témoin HttpOnly SameSite=Strict ; 1 s d'attente par essai raté), QR code. Serveur de
  fond `Explorateur.exe --partage` (sans fenêtre, 127.0.0.1 : **aucune demande du pare-feu**), lancé à la création d'un
  lien, inscrit dans « Exécuter » (`Explorateur partage`, jamais depuis `target\`) tant qu'il reste des liens, arrêté
  seul (avec son tunnel) quand il n'y en a plus. Tunnel : `cloudflared.exe` (v2026.12.0, 55,6 Mo) téléchargé depuis
  `github.com/cloudflare/cloudflared` (SHA-256), `tunnel --no-autoupdate --url`, adresse lue dans son journal, relancé
  s'il tombe. Fichiers servis par numéro (jamais un chemin venu de l'adresse), dossiers listés (10 000 fichiers au
  plus, liens et jonctions ignorés), en-têtes CSP / nosniff / no-referrer / no-store / noindex, page en français
  (thèmes clair et sombre), mauvais jeton : 300 ms d'attente. Compteurs dans `compteurs.json` (écrits par le serveur).
  Fichiers : `%LOCALAPPDATA%\Explorateur\partage\` (`liens.json`, `compteurs.json`, `etat.json`, `cloudflared.exe`).
- **Téléphone Android** : fenêtre Appareils → QR code du code de ce PC pour Syncthing-Fork, et demandes en attente
  acceptables par dossier.
- **Demandes de synchro** : un PC inconnu est une demande d'*appareil* (`Snapshot::pending`, montrée tant qu'une
  invitation est valable) ; un dossier de plus avec un PC déjà relié est une demande de *dossier*
  (`/rest/cluster/pending/folders`, `Snapshot::offers`), toujours montrée : il rejoint le nôtre (`share`) ou propose
  le sien (`join`, emplacement au choix ; refusé dans un dépôt Git, l'offre n'apportant pas les règles d'exclusion).
  Une à la fois, vues par appareil et dossier (`SyncState::dismissed`, session). « En attente de … » tant que personne
  n'a accepté : `remoteState` reste souvent `unknown`, c'est l'absence dans `remoteSequence` qui le dit.
- **Reste à envoyer** : une question `completion` par dossier et par appareil, relié ou non (`Folder::retards`) →
  « Envoi à PC-B · 29 Go restants », « PC-B hors ligne · 29 Go à envoyer » (forme courte si la barre est étroite). Les
  listes de fichiers (2 000 au plus) sont gardées par `synchro::Suivi` : relues si elles ont changé, un vingtième du
  temps au plus. Liste incomplète (`partiel`) : pas de pastille plutôt qu'une coche fausse. Mesuré pendant un envoi de
  20 000 fichiers : 134 à 146 ms par relecture de l'état avant, 28 à 33 ms après.
- **Synchro de dossiers entre PC** (« un OneDrive maison », menu ⋯) : Syncthing piloté (`synchro.rs`), toujours en
  marche (survit à la fermeture, redémarre seul, relancé à l'ouverture de session et par l'explorateur s'il est
  arrêté, se met à jour seul). Config créée avec statistiques d'usage refusées, rapports de plantage coupés,
  conflits jamais supprimés (`maxConflicts -1`), API sur 127.0.0.1 à un port libre. Débit : 256 Mo demandés d'avance par dossier
  (`pullerMaxPendingKiB`) et 4 connexions TCP par appareil (`numConnections`), rattrapés par `synchro::tune` au démarrage. Par dossier : versions
  échelonnées 1 an (`staggered`, `maxAge` 31 536 000 s). Barre latérale « Synchro » (état, reste à transférer, PC
  connectés, conflits) ; clic droit « Synchroniser ce dossier… » (refusé pour un disque entier, un dossier système
  ou un dossier qui en contient / est dans un autre) ; sous-menu Synchro : inviter (code `EXPLO1-…` base64url de
  `{appareil, nom, dossier, libellé, expiration}`, 24 h, copié), appareils et accès (retirer, annuler une
  invitation, ajouter un appareil par son code : NAS), remonter le temps (curseur logarithmique, plan
  `plan_restore` : pour chaque fichier, la version remplacée en premier après l'instant choisi si son contenu
  existait déjà ; les fichiers créés depuis restent), conflits côte à côte (taille, date, 3 Ko de texte ; garder
  l'une → l'autre à la corbeille, ou les deux → « nom (de PC).ext »), arrêter. Demande d'accès d'un invité :
  fenêtre « Accepter et partager » seulement tant qu'une invitation est ouverte. « Ne pas synchroniser » /
  « Synchroniser de nouveau » sur un élément d'un dossier synchronisé (`.stignore`, motif ancré échappé, mis en
  tête des règles : la 1re qui correspond gagne).
  **Mode dépôt (Git + synchro)** : sur un dossier qui contient `.git`, « Synchroniser » liste ce que Git ignore
  (`git --no-optional-locks status --ignored`, lecture seule, sans `.git`, `node_modules` ni builds), avec la taille ;
  cochés d'avance : noms de données (résultat, log, sortie, output, rapport, e2e, trace) ; secrets (`.env*`, `*.pem`,
  `*.key`, `*.pfx`, `id_rsa*`, `rclone.conf`, `*credentials*`) grisés. Liste noire en dur (`NEVER_SHARE`, demandée par la session Optiskan) :
  `tools/prospect/data` (contacts), `sauvegardes` (dumps), `exclusions`, `deploy/rclone.conf` — grisés et exclus par les
  règles ; jamais cochés d'avance : `.log` isolés, artefacts `e2e-*`, `worker-tmp*`. Règles `repo_ignores` : `/.git`, `node_modules`,
  secrets, puis `!/<choix>`, puis `*` (le code suivi par Git ne part jamais). Le dossier naît **en pause**, reçoit ses
  règles, puis repart (aucun parcours sans elles) ; l'invitation emporte les règles (`i`), appliquées de même chez
  l'invité. Pastilles seulement sur ce qui est partagé (`shared_in_repo`) ; ailleurs : « Pas synchronisé (suivi par Git) ».
  **Arrivées signalées** : `ItemFinished` (émis seulement pour ce qui vient d'un autre PC) groupés par réveil du suivi ;
  au-delà de 10 Mo, toast « Reçu de PC : nom (taille) » (historique du 1er appel ignoré). **Télécharger en priorité** :
  clic droit sur un fichier en attente → `/rest/db/prio`.
  **Déplacer dans la synchro** (clic droit sur un dossier hors synchro → un dossier synchronisé hors mode dépôt) :
  `move_into_sync` déplace (même disque seulement : renommage instantané) puis laisse une **jonction** (`mklink /J`,
  sans admin) à l'ancien emplacement ; si la destination existe (données reçues de l'autre PC), fusion récursive sans
  écrasement (« nom (de ce PC).ext ») ; jonction impossible → dossier remis à sa place (sans fusion). Une jonction est
  vue comme un dossier par Git (un motif `resultats/` l'ignore toujours, vérifié par un test).
  Pastilles en liste (Check `add`, Refresh `live`, Warning `del`, Block `muted`) et « Par » (dernier PC, date) dans
  l'aperçu. Fichiers glissés, dans Files ou depuis une autre appli : déplacés sur le même disque, copiés ailleurs
  (Maj : déplacer, Ctrl : copier), comme Windows (`app::drop_moves` ; Maj et Ctrl lus au moment du dépôt).

## 7. Intégrations

Les noms des apps et l'état de chaque intégration font foi dans `C:\Dev\DIRECTION.md` § 5 ; ci-dessous, seulement
ce qui concerne l'explorateur.

- **Lecteur universel** (existante) : Espace → `--apercu <fichier>` (aperçu rapide, repli sur l'aperçu intégré,
  réglage `quick_viewer`) ; double-clic / Entrée sur image, PDF, Word, audio, vidéo, code →
  `lecteur-universel.exe` (cherché à côté de l'explorateur, dans `C:\Dev\lecteur-universel\dist\` ou
  `target\release\`) ; « Convertir en » → `lecteur-universel --convert <fmt> <fichiers>` dans la file
  d'opérations ; la liste des formats vient du lecteur (`--formats <ext>`, JSON, une fois par extension et par
  session, sur un thread) s'il l'annonce dans sa ressource de version (`LecteurCli` contient « formats »), sinon
  la liste interne de `viewer::targets`. Les deux apps partagent la palette et le mécanisme de mise à jour.
- **Claude Code** (existante) : `claude://code/new?folder=<chemin>` (repli : `claude` dans Windows Terminal).
- **VS Code, terminal, Explorateur Windows** (existantes) : menus contextuels.
- **Launcher** (possible) : lancer l'explorateur sur un dossier (`Explorateur.exe <dossier>`, qui s'ouvre en
  onglet si déjà lancé) ; exposer l'index global (`index.bin`) pour une recherche de fichiers dans le launcher.
- **Client YouTube** (possible) : dossier de téléchargements épinglé, aperçu/plein écran des vidéos,
  « Convertir en MP3 » via le lecteur.
- **Vigie** (possible) : réutiliser le suivi `notify` et le flux d'activité ; ouvrir l'explorateur sur un
  fichier signalé (`ShowInFolder`).
- **Socle** (existante) : thème, icônes, composants et services communs aux apps (voir § 2).

## 8. Limites connues / dette technique

- Windows uniquement.
- Index global non live (relu en priorité basse quand il a 6 h, ou 10 min si « Aller à » ou « Récents » s'en
  servent ; date dans `index.lu` ; réécrit sur le disque seulement si la
  liste des noms a changé ou une fois par jour) ; les « Récents » en direct couvrent l'intervalle. ~160 Mo de RAM
  juste après le premier scan (désactivable). Pendant un rescan, l'ancien et le nouvel index coexistent.
- Moteur de rendu CPU issu d'une petite crate tierce (`hdrshot-egui-backend`) : risque de bugs d'affichage.
- Maj+clic pour étendre une sélection pas vérifié à la souris.
- Fonctions pas encore vérifiées à l'écran : Ctrl+P global, F6, zip depuis l'UI, sous-menus du menu natif,
  Claude Code dans l'app, explorateur par défaut, installation d'une mise à jour réelle.
- Pas de lecture vidéo intégrée ; pas de miniatures sans le codec Windows correspondant.
- `app.rs` (~2 650 lignes) et `ui.rs` (~1 830) sont gros : à découper (vue Dev, double volet, clavier).
- Limites fixes : recherche récursive 20 000 résultats ; annulation 100 étapes ; Entrée ouvre 16 éléments au
  plus ; flux d'activité 300 entrées (répétitions d'un même fichier fusionnées sur 4 s) ; 40 passes gardées, 500
  fichiers listés par passe dépliée ; diff coupé à 20 000 lignes ; « +N » des non suivis : 200 premiers fichiers
  de moins de 2 Mo ; historique des visites 2 000 dossiers (les 500 plus anciens oubliés) ; 128 Mo de
  miniatures en mémoire (les moins récentes partent) ; au-delà de 200 changements d'un coup, un dossier est relu en entier ; cache des tailles vidé au-delà de 300 000 dossiers ; carte de l'espace : éléments < 0,2 %
  regroupés, 150 enfants au plus par dossier ; icônes Windows par fichier : 1 500 au plus.
- Comportements : un dépôt de fichiers venant d'une autre app suit la règle de Windows (le disque compte, pas
  ce que l'appli source autorise : winit ne transmet pas l'effet demandé, et le curseur de l'appli source
  affiche toujours « Copier », même quand le fichier sera déplacé) ; Maj / Ctrl pendant un dépôt réel et le
  passage au premier plan d'une fenêtre appelée par une autre appli ne sont pas vérifiés en vrai (il faudrait
  simuler le clavier ou prendre le focus, règle n° 0) ; coller après un couper
  vide le presse-papiers ; pas de carte de l'espace pendant un filtre ni dans « Récents » ; « Récents » n'existe
  qu'avec la recherche globale (l'info-bulle de l'option le dit).
- Menu Windows natif (Maj+clic droit) : couleurs rouge / accent non appliquées (il faudrait le dessiner soi-même).
- Git passe par la commande `git` (pas de `gix`) ; sous-dossiers `.gitignore` imbriqués ignorés dans le flux
  d'activité (seul le `.gitignore` racine + `.git/info/exclude`).
- Exe non signé (SmartScreen au premier lancement).
- Pas de tests d'interface automatiques (tests unitaires + captures sans fenêtre à regarder).
- Rafales d'agent : seulement dans un dépôt git, **en vue Dev** (c'est là que le dépôt est surveillé en entier et
  que l'instantané de base est pris), et pas pendant « Pause » ; les instantanés écrivent des objets git non
  référencés dans `.git/objects` (jusqu'à 5 000 fichiers / 256 Mo pour la base ; retirés par `git gc --prune=now`, sinon par `git gc` au bout de
  2 semaines) ; les 40 dernières passes sont écrites dans `passes.json` (cache), communes aux fenêtres ; fichiers > 64 Mo ni copiés ni
  restaurés ; une passe ouverte avant le premier instantané du dépôt n'a pas de diff.
- Récents : sans la recherche globale, pas de récents ; dates de l'index rafraîchies toutes les 6 h, le
  direct ne voit que ce qui change depuis le lancement ; un dépassement du tampon de ReadDirectoryChangesW
  (rafale énorme) fait perdre quelques événements.
- Carte de l'espace : 400 dossiers lus au plus par carte ; tailles de dossier issues de `sizes.rs` (sans
  la MFT, donc plus lent que WizTree sur un disque entier).
- Glisser vers l'extérieur (`SHDoDragDrop`) : objet de données testé, geste réel pas encore vérifié à la souris.
- Événements disque ignorés par `.gitignore` : la taille des dossiers parents n'est pas invalidée (choix :
  pas d'accès disque pour les builds) ; elle se met à jour au prochain calcul.
- Mise à jour : l'empreinte SHA-256 prouve que le fichier est arrivé intact, pas qui l'a publié (elle vient de la
  même API GitHub que le fichier). La signature ed25519 des releases reste à faire (socle).
- Synchro : copie complète sur chaque PC (pas de fichiers à la demande), pas de téléphone ; pastilles en liste
  seulement (pas en grille) ; un dossier en cours de synchro liste au plus 2 000 fichiers en attente par appareil ;
  mode dépôt : un fichier forcé dans Git (`git add -f`) dans un dossier partagé serait aussi synchronisé (à éviter) ;
  conflits cherchés à la fin de chaque synchro (200 000 entrées au plus) ; la demande d'accès d'un invité n'apparaît
  que si l'explorateur est ouvert chez celui qui invite ; au 1er lancement réel, Windows demande d'autoriser
  `syncthing.exe` sur le réseau ; le NAS (Syncthing déjà installé) se règle une fois pour accepter seul les dossiers.
- Envoi par lien : l'adresse change si le PC redémarre (tunnel rapide sans compte) ; Cloudflare voit passer le
  fichier ; le serveur doit tourner (PC allumé) ; pas de zip « tout télécharger » ; service Cloudflare « pour
  essais », sans garantie.
- Couleurs : liées au chemin. Un renommage ou un déplacement fait par un autre programme les perd (elles restent
  enregistrées sans servir) ; une suppression définitive faite par l'explorateur les retire, la corbeille les garde
  (on peut restaurer).

## 9. Pistes QoL (à valider)

Deux types, marqués : **[Inédit]** (absent de l'Explorateur Windows, de Files, de Directory Opus, de Total
Commander et de OneCommander, à notre connaissance) et **[Existe ailleurs]** (classique ailleurs, absent ici).
Règle absolue : **tout doit être instantané** (seuils de `C:\Dev\DIRECTION.md` § 2.1 : réponse en moins d'une image,
recherche en moins de 5 ms). Pour chaque piste,
« ⚡ » dit comment elle le reste. Effort : S (≤ 1 jour), M (quelques jours), L (une à deux semaines).
Classées par utilité pour l'utilisateur (dev avec Claude, jeu, YouTube). **Déjà faites** (voir § 6) : 2 rafales
d'agent, 4 autocomplétion, 5 miniatures de presque tous les formats (sauf EXR / JXL), 6 récents partout, 9 carte
de l'espace. Les pistes 1, 8 et l'historique des passes devront partager **un seul** magasin d'instantanés.

1. **[Inédit] Rembobiner un dossier** (M) — dev. Un curseur de temps dans la vue Dev : « ce dossier il y a
   10 min ». Chaque fichier texte modifié par un agent est restauré au clic, même hors git ou sans commit.
   ⚡ Un événement `notify` arrive **après** l'écriture : l'ancienne version est déjà perdue. Donc, quand le
   dossier s'ouvre en vue Dev, on copie d'abord une base des fichiers texte de moins de 1 Mo (5 000 fichiers /
   256 Mo au plus, thread dédié), puis chaque nouvelle version à chaque événement, dans un magasin dédupliqué par
   hash ; taille du magasin bornée (les versions les plus anciennes partent) ; le curseur ne lit qu'un petit
   journal en mémoire.
3. **[Inédit] Glisser vers Claude** (S) — dev. Une zone « Claude » dans la barre latérale : y déposer des
   fichiers ouvre une session Claude Code sur le dossier avec un brouillon de demande qui les cite
   (`claude://code/new?folder=…&q=…` — paramètre `q` **à vérifier** ; repli : la demande va dans le presse-papiers
   avec un toast ; lien limité à 2 000 caractères). ⚡ Aucun calcul : on construit un lien et on le passe à Windows.
7. **[Inédit] Arrivées apprises** (M) — YouTube / jeu. Quand un fichier arrive dans Téléchargements ou dans
   le dossier d'OBS, l'explorateur propose en une touche la destination où tu ranges d'habitude ce type
   (« .mp4 → Vidéos\Shorts », « .zip de mod → dossier du jeu »), appris de tes déplacements.
   ⚡ Table en mémoire (extension + motif de nom → dossier, avec compteurs) mise à jour à chaque
   déplacement ; la suggestion est une simple recherche dans cette table.
8. **[Inédit] Avant / après d'une image** (S) — dev de jeu. Quand un sprite ou une texture est réécrit
   (par toi ou un agent), le volet d'aperçu affiche un curseur avant/après pendant quelques minutes.
   ⚡ On garde la miniature précédente au lieu de la jeter quand le fichier change (déjà en cache) ; aucun
   décodage en plus.
10. **[Inédit] Carte de chaleur de tes fichiers** (S) — tous. Une teinte discrète sur les lignes selon la
    fréquence à laquelle tu ouvres ou modifies chaque fichier ; un tri « ce qui compte pour moi ».
    ⚡ Compteurs par fichier dans un fichier à part (pas dans les réglages), bornés (les moins utilisés
    partent) ; lecture O(1) au dessin.
11. **[Existe ailleurs] Aperçu vidéo animé et écoute au survol** (M) — YouTube. Survol d'une vidéo : quelques
    images défilent ; survol d'un son : les premières secondes jouent. ⚡ Seulement après 300 ms d'arrêt du
    pointeur ; images et son demandés à l'instance d'aperçu du lecteur (`--apercu`), jamais Media Foundation
    dans l'explorateur (un codec qui plante ne doit pas le faire tomber) ; annulé dès que le pointeur bouge.
12. **[Existe ailleurs] Parcourir un zip comme un dossier** (M en lecture seule, L complet) — jeu (mods) / dev. Entrer dans un `.zip`
    (et `.7z`/`.rar` via 7-Zip s'il est installé), prévisualiser, extraire seulement ce qu'on glisse.
    Version M : liste en lecture seule + « extraire la sélection ». ⚡ On lit uniquement le répertoire central
    du zip (quelques Ko), sur un thread ; extraction à la demande dans la file d'opérations.
13. **[Inédit] Projets vivants** (S) — dev. Dans la barre latérale, tes dépôts avec leur branche, le nombre de
    changements et un point orange si un agent y écrit en ce moment ; un clic : Claude Code, VS Code ou
    terminal. ⚡ Événements de la surveillance des disques (`recents::Live`, déjà en place) regroupés par racine
    de dépôt ; statut git rafraîchi avec un délai de 300 ms et au plus un `git status` par dépôt à la fois.
14. **[Existe ailleurs] Index global en direct** (M) — tous. Ctrl+P toujours à jour : les événements de la
    surveillance des disques (`recents::Live`, déjà en place) modifient l'index en mémoire sur place, sans
    reconstruction. Un service admin qui lit le journal NTFS (USN) comme Everything serait plus rapide au
    premier parcours, mais il va contre `DIRECTION.md` (pas d'admin par défaut, pas de service imposé) : seulement
    en option, si l'utilisateur le demande.
15. **[Existe ailleurs] Étagère** (S) — tous. Un panier où déposer des fichiers pris dans plusieurs dossiers,
    puis tout déposer d'un coup ailleurs (ou dans Discord). ⚡ Ce n'est qu'une liste de chemins en mémoire.
