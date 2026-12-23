//! État de l'application et logique (sans dessin).
use crate::filtre::{Element, Filtre};
use crate::fsx::{self, Entry};
use crate::git::{self, DiffLine};
use crate::ops::{Op, OpEvent, Ops, Sens, Transfert, Undo};
use socle::theme::{self, Palette};
use crate::thumbs::Thumbs;
use crate::winx;
use socle::tr;
use crossbeam_channel::{unbounded, Receiver, Sender};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub const MARK_SECS: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Sort {
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    /// Langue de l'interface : "" = celle de Windows, sinon "fr" ou "en" (`socle::i18n`).
    pub langue: String,
    /// Coffre : fermeture après N minutes sans activité, raccourci ("" = aucun).
    pub coffre_minutes: u32,
    pub coffre_raccourci: String,
    /// Ancien réglage soleil / lune : lu une fois puis converti en `apparence.theme`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark: Option<bool>,
    pub dev: bool,
    pub grid: bool,
    /// Vue « Carte de l'espace » (E3) à la place de la liste / grille.
    pub space_map: bool,
    pub preview: bool,
    pub show_hidden: bool,
    /// Ancienne liste d'épingles : lue une fois puis migrée dans `pin_groups` (« Épinglés »).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<PathBuf>,
    /// Épingles rangées en groupes nommés repliables.
    pub pin_groups: Vec<crate::places::PinGroup>,
    /// Accès rapide personnalisé (`None` : entrées par défaut).
    pub quick_custom: Option<Vec<crate::places::QuickItem>>,
    /// Couleur choisie par chemin (en minuscules) : 1..=8.
    pub colors: HashMap<String, u8>,
    /// Icônes Windows (celles du système) au lieu des icônes vectorielles de l'app.
    pub windows_icons: bool,
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// Tri des dossiers sans tri retenu (Téléchargements : date décroissante).
    pub sort: Sort,
    pub asc: bool,
    /// Tri choisi pour chaque dossier (chemin en minuscules).
    pub sorts: HashMap<String, (Sort, bool)>,
    /// Dossiers affichés autrement que d'habitude (`grid`) : grille ou non.
    pub vues: HashMap<String, bool>,
    pub vue_par_dossier: bool,
    pub window: Option<(f32, f32)>,
    /// Taille des vignettes de la grille (1 = normale), réglée par Ctrl+molette.
    pub vignettes: f32,
    /// Ouvrir en onglets, en fenêtres, ou les deux au choix (jamais aucun des deux).
    pub onglets: bool,
    pub plusieurs_fenetres: bool,
    /// Fenêtres ouvertes en plus de la première, rouvertes au lancement.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fenetres: Vec<AutreFenetre>,
    /// Dossiers visités : nombre de visites et dernière visite (secondes Unix) → « Aller à ».
    pub visits: HashMap<String, (u32, i64)>,
    pub folder_sizes: bool,
    /// Historiques d'autocomplétion (T4) : filtre et barre d'adresse.
    pub filter_history: socle::autocomplete::History,
    pub addr_history: socle::autocomplete::History,
    /// Commandes récentes de la palette Ctrl+K (en tête de liste).
    pub palette_recent: Vec<String>,
    /// Ouvrir images, PDF, Word, audio, vidéo, code dans le lecteur universel (double-clic, Entrée).
    pub use_viewer: bool,
    /// Espace = aperçu rapide dans le lecteur universel (sinon aperçu plein écran intégré).
    pub quick_viewer: bool,
    /// Index global de tous les fichiers (recherche instantanée dans Ctrl+P).
    pub global_index: bool,
    /// Mises à jour : recherche quotidienne et date de la dernière (socle).
    pub maj: socle::ui::maj::Reglages,
    /// Ancien choix « Mises à jour automatiques » (≤ 0.16), repris une fois dans `maj`.
    #[serde(skip_serializing)]
    pub auto_update: Option<bool>,
    /// Synchro de dossiers active (Syncthing piloté, relancé à chaque ouverture de session).
    pub sync: bool,
    /// Invitations ouvertes (pour accepter qui les utilise).
    pub sync_invites: Vec<crate::synchro::OpenInvite>,
    /// Habillage (socle 0.2) : fond d'image, verre, accent, animations.
    pub apparence: socle::theme::Apparence,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            langue: String::new(),
            coffre_minutes: 5,
            coffre_raccourci: "Ctrl+Maj+L".into(),
            dark: None,
            dev: false,
            grid: false,
            space_map: false,
            preview: true,
            show_hidden: false,
            pinned: vec![],
            pin_groups: vec![],
            quick_custom: None,
            colors: HashMap::new(),
            windows_icons: false,
            tabs: vec![],
            active: 0,
            sort: Sort::Name,
            asc: true,
            sorts: HashMap::new(),
            vues: HashMap::new(),
            vue_par_dossier: true,
            window: None,
            vignettes: 1.0,
            onglets: true,
            plusieurs_fenetres: true,
            fenetres: vec![],
            visits: HashMap::new(),
            folder_sizes: true,
            filter_history: Default::default(),
            addr_history: Default::default(),
            palette_recent: Vec::new(),
            use_viewer: true,
            quick_viewer: true,
            global_index: true,
            maj: Default::default(),
            auto_update: None,
            sync: false,
            sync_invites: vec![],
            apparence: Default::default(),
        }
    }
}

/// Ce qui est propre à une fenêtre, pour la rouvrir telle quelle.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct AutreFenetre {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    pub dev: bool,
    pub grid: bool,
    pub space_map: bool,
    pub window: Option<(f32, f32)>,
}

/// Réglages propres à chaque fenêtre ; tous les autres sont communs (voir `App::changements`).
const PROPRES: [&str; 7] = ["tabs", "active", "dev", "grid", "space_map", "window", "fenetres"];

/// Fenêtre à ouvrir, demandée pendant le dessin ou par l'API (la boucle principale s'en charge).
pub struct DemandeFenetre {
    pub id: u64,
    pub dossier: PathBuf,
    pub montrer: Option<PathBuf>,
    /// Prendre le premier plan.
    pub devant: bool,
}

/// Numéro d'une fenêtre (stable, donné aussi par l'API).
pub fn nouvel_id() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Contexte egui commun aux travaux qui survivent à une fenêtre (index, synchro) : posé par la
/// boucle principale, il réveille la première fenêtre. Sans lui (tests) : celui de la fenêtre.
pub static CTX_COMMUN: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

pub fn ctx_commun(ctx: &egui::Context) -> egui::Context {
    CTX_COMMUN.get().unwrap_or(ctx).clone()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Act {
    Created,
    Modified,
    Removed,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::Created => tr!("créé"),
            Act::Modified => tr!("modifié"),
            Act::Removed => tr!("supprimé"),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Mark {
    pub at: Instant,
    pub kind: Act,
}

pub struct Activity {
    pub path: PathBuf,
    pub label: String,
    pub kind: Act,
    pub at: Instant,
    pub wall: SystemTime,
    pub count: u32,
}

pub struct Search {
    pub generation: u64,
    pub results: Vec<Entry>,
    pub running: bool,
    pub cancel: Arc<AtomicBool>,
}

/// Que faire des noms déjà pris ?
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Conflit {
    Deux,
    Remplacer,
    Ignorer,
}

/// Vitesse d'une copie, mesurée sur ses dernières secondes.
#[derive(Default)]
pub struct Debit {
    pub(crate) points: VecDeque<(Instant, u64)>,
    pub(crate) depuis: Option<Instant>,
}

impl Debit {
    fn noter(&mut self, a: &crate::copie::Avance) {
        let t = Instant::now();
        self.depuis.get_or_insert(t);
        if self.points.back().is_none_or(|p| t - p.0 > Duration::from_millis(200)) {
            self.points.push_back((t, a.octets));
            while self.points.len() > 25 {
                self.points.pop_front();
            }
        }
    }

    /// « 240 Mo/s · 2 min » ; rien pour une copie qui ne dure pas.
    pub fn texte(&self, a: &crate::copie::Avance) -> Option<String> {
        let (t0, o0) = *self.points.front()?;
        if a.octets_total == 0 || self.depuis?.elapsed() < Duration::from_secs(2) {
            return None;
        }
        let vitesse = a.octets.saturating_sub(o0) as f64 / t0.elapsed().as_secs_f64().max(0.1);
        if vitesse < 1.0 {
            return None;
        }
        let reste = a.octets_total.saturating_sub(a.octets) as f64 / vitesse;
        Some(format!("{}/s · {}", fsx::human_size(vitesse as u64), fsx::human_duree((reste.round() as u64).max(1))))
    }
}

/// Valeur qui compte ses modifications : un calcul gardé vaut tant que `version` n'a pas bougé.
#[derive(Default)]
pub struct Suivie<T> {
    v: T,
    pub version: u64,
}

impl<T> std::ops::Deref for Suivie<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.v
    }
}

impl<T> std::ops::DerefMut for Suivie<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.version += 1;
        &mut self.v
    }
}

/// Taille totale d'une suite d'éléments.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Total {
    pub octets: u64,
    /// Éléments de taille connue.
    pub connus: usize,
    /// Dossiers pas encore calculés.
    pub inconnus: usize,
}

/// Ce que l'écran répète à chaque image, gardé tant que ni la liste, ni la sélection, ni les
/// tailles ne changent (100 000 fichiers : des millisecondes par image, sinon).
#[derive(Default)]
struct Garde {
    entete: Option<([u64; 3], usize, Total)>,
    choix: Option<([u64; 4], std::rc::Rc<Vec<PathBuf>>, Total)>,
}

pub struct Tab {
    pub id: u64,
    pub path: PathBuf,
    pub back: Vec<PathBuf>,
    pub fwd: Vec<PathBuf>,
    pub entries: Suivie<Vec<Entry>>,
    pub view: Suivie<Vec<usize>>,
    pub view_dirty: bool,
    pub generation: u64,
    pub loading: bool,
    pub load_ms: f32,
    pub error: Option<String>,
    pub selected: Suivie<HashSet<PathBuf>>,
    pub cursor: Option<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub filter: String,
    pub recursive: bool,
    pub search: Option<Search>,
    /// Dossiers dépliés dans la liste ; leur contenu est dans `entries`, avec `niveau` > 0.
    pub deplies: HashSet<PathBuf>,
    /// La vue montre l'arborescence (liste, sans filtre ni recherche).
    pub arbre: bool,
    pub marks: HashMap<PathBuf, Mark>,
    pub renaming: Option<Rename>,
    pub address: Option<String>,
    pub scroll_to: Option<usize>,
    pub focus_after_load: Option<PathBuf>,
    /// Élément montré par « Afficher dans le dossier » : surligné quelques secondes, et la
    /// liste défile pour le mettre au milieu.
    pub revealed: Option<(PathBuf, Instant)>,
    pub scroll_center: bool,
    pub scroll_offset: f32,
    pub view_h: f32,
    garde: std::cell::RefCell<Garde>,
    /// Trop de changements d'un coup (ou arrivés pendant la lecture) : le dossier est relu.
    a_relire: bool,
    lu_a: Instant,
}

pub struct Rename {
    pub path: PathBuf,
    pub text: String,
    pub fresh: bool,
}

impl Total {
    pub fn de<'a>(elements: impl Iterator<Item = &'a Entry>, tailles: &crate::sizes::Sizes) -> Total {
        let mut t = Total::default();
        for e in elements {
            match if e.is_dir { tailles.map.get(&e.path).copied() } else { Some(e.size) } {
                Some(n) => (t.octets, t.connus) = (t.octets + n, t.connus + 1),
                None => t.inconnus += 1,
            }
        }
        t
    }

    /// « … » : des dossiers sont encore en calcul. Sans la taille des dossiers (réglage), celle des
    /// fichiers seuls ; rien à dire s'il n'y en a pas.
    pub fn texte(&self, dossiers: bool) -> Option<String> {
        match (self.inconnus, dossiers) {
            (0, _) | (_, false) => (self.connus > 0).then(|| fsx::human_size(self.octets)),
            _ if self.octets == 0 => Some("…".into()),
            _ => Some(format!("{}…", fsx::human_size(self.octets))),
        }
    }
}

/// Ordre d'affichage (hors recherche floue, triée par pertinence).
struct Ordre<'a> {
    sort: Sort,
    asc: bool,
    tailles: &'a HashMap<PathBuf, u64>,
    dates: &'a crate::dates::Dates,
}

impl Ordre<'_> {
    fn comparer(&self, a: &Entry, b: &Entry) -> std::cmp::Ordering {
        // Tri par date : dossiers et fichiers mélangés, comme Téléchargements sous Windows.
        let dossiers = if self.sort == Sort::Modified { std::cmp::Ordering::Equal } else { b.is_dir.cmp(&a.is_dir) };
        dossiers.then_with(|| {
            let o = match self.sort {
                Sort::Name => natural_cmp(&a.lower, &b.lower),
                Sort::Modified => date_of(self.dates, a).cmp(&date_of(self.dates, b)).then_with(|| natural_cmp(&b.lower, &a.lower)),
                Sort::Kind => a.ext.cmp(&b.ext).then_with(|| natural_cmp(&a.lower, &b.lower)),
                Sort::Size => {
                    let taille = |e: &Entry| if e.is_dir { self.tailles.get(&e.path).copied().unwrap_or(0) } else { e.size };
                    taille(a).cmp(&taille(b))
                }
            };
            if self.asc { o } else { o.reverse() }
        })
    }
}

impl Tab {
    fn new(id: u64, path: PathBuf) -> Tab {
        Tab {
            id,
            path,
            back: vec![],
            fwd: vec![],
            entries: Default::default(),
            view: Default::default(),
            view_dirty: true,
            generation: 0,
            loading: false,
            load_ms: 0.0,
            error: None,
            selected: Default::default(),
            cursor: None,
            anchor: None,
            filter: String::new(),
            recursive: false,
            search: None,
            deplies: HashSet::new(),
            arbre: false,
            marks: HashMap::new(),
            renaming: None,
            address: None,
            scroll_to: None,
            focus_after_load: None,
            revealed: None,
            scroll_center: false,
            scroll_offset: 0.0,
            view_h: 400.0,
            garde: Default::default(),
            a_relire: false,
            lu_a: Instant::now(),
        }
    }

    /// Profondeur d'un chemin sous le dossier de l'onglet.
    fn niveau(&self, p: &Path) -> u8 {
        (p.components().count().saturating_sub(self.path.components().count() + 1)).min(255) as u8
    }

    /// Ce dossier est-il montré par l'onglet (le sien, ou un dossier déplié) ?
    fn montre(&self, dossier: &Path) -> bool {
        self.path == dossier || self.deplies.contains(dossier)
    }

    /// Replie `p` et tout ce qu'il contient ; une sélection cachée revient sur lui.
    fn replier(&mut self, p: &Path) {
        if !self.deplies.remove(p) {
            return;
        }
        let dedans = |x: &Path| x != p && x.starts_with(p);
        self.deplies.retain(|d| !dedans(d));
        self.entries.retain(|e| e.niveau == 0 || !dedans(&e.path));
        self.selected.retain(|s| !dedans(s));
        if self.cursor.as_deref().is_some_and(dedans) {
            self.cursor = Some(p.to_path_buf());
            self.anchor = self.cursor.clone();
            self.selected.insert(p.to_path_buf());
        }
        self.view_dirty = true;
    }

    /// Éléments du dossier lui-même, sans le contenu des dossiers dépliés.
    pub fn propres(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.niveau == 0)
    }

    pub fn source(&self) -> &[Entry] {
        match &self.search {
            Some(s) => &s.results,
            None => &self.entries,
        }
    }

    pub fn entry(&self, view_idx: usize) -> Option<&Entry> {
        self.view.get(view_idx).and_then(|&i| self.source().get(i))
    }

    pub fn view_index_of(&self, p: &Path) -> Option<usize> {
        let src = self.source();
        self.view.iter().position(|&i| src.get(i).map(|e| e.path.as_path()) == Some(p))
    }

    pub fn title(&self) -> String {
        if crate::recents::is_recents(&self.path) {
            return tr!("Récents").into();
        }
        self.path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().trim_end_matches('\\').to_string())
    }

    pub fn has_live(&self) -> bool {
        self.marks.values().any(|m| m.at.elapsed().as_secs_f32() < MARK_SECS)
    }

    /// Chemins sélectionnés, dans l'ordre d'affichage.
    pub fn selection(&self) -> Vec<PathBuf> {
        self.choisis().map(|e| e.path.clone()).collect()
    }

    fn choisis(&self) -> impl Iterator<Item = &Entry> {
        let src = self.source();
        let vue: &[usize] = if self.selected.is_empty() { &[] } else { &self.view };
        vue.iter().filter_map(|&i| src.get(i)).filter(|e| self.selected.contains(&e.path))
    }

    /// La sélection et sa taille ; recalculées seulement quand quelque chose a changé.
    pub fn choix(&self, tailles: &crate::sizes::Sizes) -> (std::rc::Rc<Vec<PathBuf>>, Total) {
        let cle = [self.entries.version, self.view.version, tailles.version, self.selected.version];
        let mut g = self.garde.borrow_mut();
        if g.choix.as_ref().is_none_or(|c| c.0 != cle) {
            g.choix = Some((cle, std::rc::Rc::new(self.selection()), Total::de(self.choisis(), tailles)));
        }
        let c = g.choix.as_ref().unwrap();
        (c.1.clone(), c.2)
    }

    /// Éléments du dossier affiché, sans le contenu des dossiers dépliés : nombre et taille.
    pub fn entete(&self, tailles: &crate::sizes::Sizes) -> (usize, Total) {
        let cle = [self.entries.version, self.view.version, tailles.version];
        let mut g = self.garde.borrow_mut();
        if g.entete.as_ref().is_none_or(|c| c.0 != cle) {
            let src = self.source();
            let vus = || self.view.iter().filter_map(|&i| src.get(i)).filter(|e| e.niveau == 0);
            g.entete = Some((cle, vus().count(), Total::de(vus(), tailles)));
        }
        let c = g.entete.as_ref().unwrap();
        (c.1, c.2)
    }
}

pub struct Repo {
    pub root: PathBuf,
    pub branch: String,
    pub ahead: String,
    pub changes: Vec<git::Change>,
    pub excluded: HashSet<String>,
    pub selected: Option<String>,
    pub diff: Vec<DiffLine>,
    pub diff_for: Option<String>,
    pub msg: String,
    pub busy: Option<&'static str>,
    pub last: Option<(String, bool)>,
    pub by_path: HashMap<PathBuf, git::Kind>,
    pub loaded: bool,
    /// Arbres de travail du dépôt (vue Dev) ; `None` : pas encore demandés.
    pub arbres: Option<Vec<git::Arbre>>,
    /// Règles .gitignore du dépôt (racine + .git/info/exclude) : filtrent le flux d'activité.
    pub ignore: Option<Arc<ignore::gitignore::Gitignore>>,
}

impl Repo {
    fn new(root: PathBuf) -> Repo {
        let mut b = ignore::gitignore::GitignoreBuilder::new(&root);
        let _ = b.add(root.join(".gitignore"));
        let _ = b.add(root.join(".git").join("info").join("exclude"));
        let ignore = b.build().ok().map(Arc::new);
        Repo {
            ignore,
            root,
            branch: String::new(),
            ahead: String::new(),
            changes: vec![],
            excluded: HashSet::new(),
            selected: None,
            diff: vec![],
            diff_for: None,
            msg: String::new(),
            busy: None,
            last: None,
            by_path: HashMap::new(),
            loaded: false,
            arbres: None,
        }
    }
    /// Dossiers des autres arbres de travail, hors de celui-ci (surveillés à part).
    pub fn autres_arbres(&self) -> impl Iterator<Item = &PathBuf> {
        self.arbres.iter().flatten().map(|a| &a.path).filter(|p| !p.starts_with(&self.root)).take(8)
    }
    /// Anciens noms des fichiers renommés du prochain commit.
    pub fn anciens(&self) -> Vec<String> {
        self.changes.iter().filter(|c| !self.excluded.contains(&c.rel)).filter_map(|c| c.avant.clone()).collect()
    }

    pub fn included(&self) -> Vec<String> {
        self.changes.iter().filter(|c| !self.excluded.contains(&c.rel)).map(|c| c.rel.clone()).collect()
    }
}

pub enum Confirm {
    Delete(Vec<PathBuf>),
    Doublons { lots: Vec<crate::doublons::Lot>, n: usize, octets: u64 },
    /// `jete` : pas dans le dernier commit, donc à la Corbeille.
    Restore { rel: String, jete: bool },
    /// Restaurer toute une passe d'agent (E1).
    BurstRestore(u64),
}

pub struct DragPaths(pub Vec<PathBuf>);

/// Chemins dont les changements comptent (voir `App::utiles`).
#[derive(PartialEq)]
struct Utiles {
    /// Dossiers affichés : leur contenu direct.
    dossiers: HashSet<PathBuf>,
    /// Dépôts : tout ce qu'ils contiennent.
    racines: Vec<PathBuf>,
}

impl Utiles {
    fn voit(&self, p: &Path) -> bool {
        p.parent().is_some_and(|d| self.dossiers.contains(d)) || self.racines.iter().any(|r| p.starts_with(r))
    }
}

/// Actions collectées pendant le dessin puis appliquées.
pub enum Action {
    Navigate(PathBuf),
    NewTab(PathBuf),
    /// Nouvelle fenêtre sur ce dossier (vide : le dossier affiché).
    NewWindow(PathBuf),
    /// Rouvrir le dernier onglet fermé.
    ReopenTab,
    /// Sortir cet onglet dans sa propre fenêtre.
    DetacherOnglet(usize),
    CloseTab(usize),
    ActivateTab(usize),
    /// Déplier (true) ou replier un dossier dans la liste.
    Deplier(PathBuf, bool),
    Open(PathBuf),
    /// Ouvre la fenêtre du coffre (un fichier `.coffre` précis, sinon celui par défaut).
    Coffre(Option<PathBuf>),
    /// « Mettre en fond ici » : cette image devient le fond de la vue (ou de l'appli).
    SetBackground(PathBuf),
    Select { path: PathBuf, ctrl: bool, shift: bool },
    SelectOnly(PathBuf),
    ClearSel,
    Copy(bool),
    Paste(PathBuf),
    Trash,
    AskDelete,
    StartRename(PathBuf),
    CommitRename,
    CancelRename,
    NewFolder,
    NewFile,
    CopyPath,
    Pin(PathBuf),
    Unpin(PathBuf),
    /// Accès rapide, groupes d'épingles, couleurs (voir places.rs).
    Place(crate::places::PlaceAction),
    Terminal(PathBuf),
    Code(PathBuf),
    Reveal(PathBuf),
    Properties(PathBuf),
    OpenWith(PathBuf),
    Sort(Sort),
    DropInto { paths: Vec<PathBuf>, dst: PathBuf, copy: bool },
    Refresh,
    Up,
    Back,
    Forward,
    ShowInFolder(PathBuf),
    Sync(crate::synchro_ui::SyncAct),
    Share(crate::partage_ui::ShareAct),
    Telephone(crate::telephone::Mode),
    /// Chercher les fichiers identiques dans ce dossier.
    Doublons(PathBuf),
    /// Corbeille pour des chemins précis (carte de l'espace).
    TrashPaths(Vec<PathBuf>),
    SelectAll,
    InvertSel,
    Ejecter(PathBuf),
    GitSelect(String),
    /// (fichier, ira à la Corbeille ?)
    GitRestoreAsk(String, bool),
    /// Rafales d'agent : afficher le diff d'une passe, demander sa restauration, la rétablir.
    BurstView(u64),
    BurstRestoreAsk(u64),
    BurstRedo(u64),
    GitCommit,
    GitPush,
    GitInit(PathBuf),
    GitRefresh,
    StartSearch,
    Undo,
    Redo,
    Zip(Vec<PathBuf>),
    Unzip(PathBuf),
    ToggleSplit,
    /// Copier (false) ou déplacer (true) la sélection vers l'autre volet.
    ToOtherPane(bool),
    OpenGoto,
    FullView(PathBuf),
    OpenBatchRename,
    ClaudeHere(PathBuf),
    /// Claude Code sur ce dépôt, avec cette demande déjà écrite.
    ClaudeDemande(PathBuf, String),
    CopierDemande(String),
    NativeMenu(Vec<PathBuf>),
    OpenInViewer(Vec<PathBuf>),
    Convert(String, Vec<PathBuf>),
    CheckUpdate,
}

/// État de la palette « Aller à » (Ctrl+P).
pub struct Goto {
    pub query: String,
    pub sel: usize,
    pub fresh: bool,
    /// (chemin, dossier ?, nom affiché, vient de l'index ?) : vérifiés sur le disque par un fil.
    pub resultats: Vec<(PathBuf, bool, String, bool)>,
    /// Saisie demandée, et saisie à laquelle `resultats` répond.
    pub demandee: Option<String>,
    pub repondue: Option<String>,
    /// Entrée tapée avant la réponse (avec Ctrl ?) : appliquée à son arrivée.
    pub entree: Option<bool>,
    pub tx: Sender<(String, Vec<(PathBuf, bool, String, bool)>)>,
    pub rx: Receiver<(String, Vec<(PathBuf, bool, String, bool)>)>,
}

/// Renommage en lot.
pub struct BatchRename {
    pub paths: Vec<PathBuf>,
    /// Motif : {nom} = nom sans extension, {n} / {n:3} = numéro, {ext} = extension, {date} = date de modif.
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub start: u32,
    pub fresh: bool,
    /// Aperçu (nouveaux noms, conflits) pour les champs `preview_for` : recalculé seulement quand
    /// un champ change, pas à chaque image (regex, et un accès disque par fichier).
    pub preview: Vec<Result<String, String>>,
    pub conflicts: Vec<bool>,
    pub preview_for: Option<(String, String, String, bool, u32)>,
}

enum LoadMsg {
    Dir { tab: u64, generation: u64, res: std::io::Result<Vec<Entry>>, ms: f32 },
    Search { tab: u64, generation: u64, batch: Vec<Entry>, done: bool },
    /// Contenu d'un dossier déplié.
    Enfants { tab: u64, parent: PathBuf, res: Result<Vec<Entry>, String> },
}

/// Fermer la fenêtre pendant une opération : la croix pose la question.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Fermeture {
    #[default]
    Non,
    Question,
    /// Finir, puis fermer (fenêtre réduite) ; reste ouverte si l'opération échoue.
    Attend,
    /// Opération arrêtée : fermer dès qu'elle a rendu la main.
    Arret,
}

pub struct App {
    pub s: Settings,
    pub pal: Palette,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    pub thumbs: Thumbs,
    pub ops: Ops,
    git: Git2,
    watcher: Option<RecommendedWatcher>,
    watch_rx: Receiver<notify::Result<notify::Event>>,
    pub(crate) watched: HashMap<PathBuf, RecursiveMode>,
    /// Événements utiles quand une surveillance récursive sert à un dossier déplié (`None` : tous).
    utiles: Arc<std::sync::RwLock<Option<Utiles>>>,
    /// Un arbre de travail a changé : à relire.
    arbres_sales: Option<Instant>,
    pub remarques: crate::commentaires::Remarques,
    load_tx: Sender<LoadMsg>,
    load_rx: Receiver<LoadMsg>,
    pub activity: VecDeque<Activity>,
    pub activity_paused: bool,
    /// Rafales d'agent (E1) : passes, passe affichée dans le volet de diff, son diff.
    pub bursts: crate::bursts::Bursts,
    pub burst_view: Option<u64>,
    pub burst_diff: Option<(u64, Vec<DiffLine>, u32, u32)>,
    pub burst_dirty_at: Option<Instant>,
    pub burst_expanded: HashSet<u64>,
    /// Flux d'activité affiché par passes (sinon fichier par fichier).
    pub activity_by_burst: bool,
    pub repo: Option<Repo>,
    repo_for: Option<PathBuf>,
    git_dirty_at: Option<Instant>,
    diff_dirty: bool,
    pub progress: Option<(&'static str, crate::copie::Avance)>,
    pub toast: Option<(String, Instant, bool)>,
    pub drives: Vec<fsx::Drive>,
    drives_at: Instant,
    pub confirm: Option<Confirm>,
    /// Opération arrêtée par un fichier utilisé : qui l'utilise, et « Réessayer ».
    pub blocage: Option<Box<crate::bloque::Blocage>>,
    /// Fermeture demandée pendant une opération.
    pub fermeture: Fermeture,
    presence_at: Instant,
    /// Changements du disque pas encore traités, chacun une seule fois.
    evenements: VecDeque<(PathBuf, Act)>,
    evenements_vus: HashSet<PathBuf>,
    /// Surveillances refusées, et quand.
    refusees: HashMap<PathBuf, Instant>,
    /// Numéro de la dernière recherche lancée.
    recherches: u64,
    /// Bouton de la barre des tâches laissé rouge (échec, fenêtre réduite) : à remettre au retour.
    pub barre_rouge: bool,
    /// Fichiers coupés en train d'être collés (demande n°) : le presse-papiers n'est vidé qu'une
    /// fois qu'ils sont partis.
    coupe: Option<(Vec<PathBuf>, u64)>,
    /// Opérations finies depuis le début (même compte que `Ops::submit`).
    pub ops_finies: u64,
    pub actions: Vec<Action>,
    /// Début du fichier texte affiché en aperçu (chemin, date, texte), lu sur un thread.
    pub preview_cache: Option<(PathBuf, Option<SystemTime>, Option<Arc<str>>)>,
    preview_pending: Option<(PathBuf, Option<SystemTime>)>,
    /// Dimensions de l'image affichée dans l'aperçu (lues sur un thread, en-tête seulement).
    dims: Arc<std::sync::Mutex<(PathBuf, Option<SystemTime>, Option<(u32, u32)>)>>,
    /// Une seule lecture de dimensions à la fois (la dernière sélection passe ensuite).
    dims_en_cours: Arc<std::sync::atomic::AtomicBool>,
    preview_tx: Sender<(PathBuf, Option<SystemTime>, Option<Arc<str>>)>,
    preview_rx: Receiver<(PathBuf, Option<SystemTime>, Option<Arc<str>>)>,
    /// Disques relus sur un thread (un disque en veille peut mettre des secondes à répondre).
    drives_tx: Sender<Vec<fsx::Drive>>,
    drives_rx: Receiver<Vec<fsx::Drive>>,
    drives_busy: bool,
    pub show_help: bool,
    typeahead: (String, Instant),
    v_was_down: bool,
    pub quick: Vec<(String, PathBuf)>,
    /// Fenêtre de saisie d'un nom de groupe d'épingles.
    pub name_prompt: Option<crate::places::NamePrompt>,
    /// Icônes Windows (réglage « Icônes des fichiers »).
    pub sysicons: crate::sysicons::SysIcons,
    pub watch_ok: bool,
    pub ctx: egui::Context,
    /// Fichiers à glisser hors de la fenêtre (Bureau, Discord…) : traité par la boucle principale.
    pub drag_out: Option<Vec<PathBuf>>,
    /// Menu clic droit natif de Windows à ouvrir (traité par la boucle principale, qui a la fenêtre).
    pub native_menu: Option<Vec<PathBuf>>,
    /// Pile d'annulation (Ctrl+Z).
    pub undo: Vec<Undo>,
    /// Ctrl+Y : ce que Ctrl+Z vient de défaire.
    pub refaire: Vec<Undo>,
    /// Copies en attente d'une réponse (noms déjà pris), avec le rang de l'opération qui a demandé.
    pub conflits: VecDeque<(Transfert, u64)>,
    pub debit: Debit,
    ejecte: Option<(PathBuf, Instant)>,
    pub sizes: crate::sizes::Sizes,
    sizes_for: Option<(u64, PathBuf, usize)>,
    pub dates: crate::dates::Dates,
    dates_for: Option<(u64, PathBuf, u64)>,
    pub goto: Option<Goto>,
    /// Double volet : onglet affiché dans l'autre volet, et volet actif à droite ?
    pub split_other: Option<usize>,
    pub focus_right: bool,
    /// Aperçu plein écran (barre d'espace).
    pub fullview: Option<PathBuf>,
    pub batch: Option<BatchRename>,
    /// Exe du lecteur universel, s'il est installé.
    pub viewer: Option<PathBuf>,
    /// Applis qui auraient été lancées (rien ne s'ouvre pendant les tests).
    pub lances: Vec<crate::viewer::Lancement>,
    /// Le lecteur sait répondre à `--formats` (lu dans sa ressource de version, sur un thread).
    viewer_formats: Option<bool>,
    /// Conversions par extension, d'après le lecteur (`None` : demande en cours).
    formats: HashMap<String, Option<Vec<crate::viewer::Target>>>,
    formats_tx: Sender<(String, Option<Vec<crate::viewer::Target>>)>,
    formats_rx: Receiver<(String, Option<Vec<crate::viewer::Target>>)>,
    // --- autocomplétion (T4) ---
    pub filter_ac: socle::autocomplete::Autocomplete,
    pub filter_field: socle::ui::AutoField,
    filter_ac_for: Option<(u64, u64, usize)>,
    pub addr_ac: socle::autocomplete::Autocomplete,
    pub addr_field: socle::ui::AutoField,
    pub addr_focused: bool,
    addr_cand_for: String,
    addr_tx: Sender<(String, Vec<String>)>,
    addr_rx: Receiver<(String, Vec<String>)>,
    // --- palette Ctrl+K (T5) ---
    pub palette: socle::ui::Palette,
    /// Repli de l'aperçu rapide : le lecteur n'a pas pu s'ouvrir → aperçu intégré pour ce fichier.
    preview_fallback_tx: Sender<PathBuf>,
    preview_fallback_rx: Receiver<PathBuf>,
    pub index: Option<crate::index::Index>,
    /// Récents partout (E2) : surveillance en direct des disques fixes.
    pub recents_live: Option<std::rc::Rc<crate::recents::Live>>,
    saver: socle::settings::Saver,
    settings_hash: u64,
    settings_checked: Instant,
    /// Carte de l'espace de chaque onglet (par id d'onglet).
    pub space_maps: HashMap<u64, crate::spacemap::MapState>,
    recents_seen: u64,
    recents_loaded_at: Instant,
    /// Mises à jour : bloc d'Apparence, pastille de la barre du bas, bandeau (socle).
    pub maj: socle::ui::maj::MiseAJour,
    /// La boucle principale enregistre et ferme la fenêtre.
    pub quitter: bool,
    /// Dossiers demandés par une autre instance (boîte aux lettres).
    inbox_rx: Receiver<String>,
    /// Pour l'écoute de l'instance unique (main.rs) : chaque message = un dossier ("" = au premier plan).
    pub inbox_tx: Sender<String>,
    /// Pour l'écoute de l'instance unique (main.rs) : chaque message = un dossier (\
    pub bring_front: bool,
    /// Cette app est-elle l'explorateur par défaut (Win+E, dossiers) ?
    pub is_default: bool,
    /// Synchro de dossiers (Syncthing piloté).
    pub sync: crate::synchro_ui::SyncState,
    /// Envoi par lien.
    pub share: crate::partage_ui::ShareState,
    /// Coffre (notes et fichiers chiffrés) : fenêtre et saisies ; le contenu est dans `coffre::OUVERT`.
    pub coffre: crate::coffre_ui::CoffreUi,
    /// Transfert avec un téléphone (fenêtre et lien en cours ; fermer arrête le lien).
    pub doublons: Option<crate::doublons_ui::Doublons>,
    pub telephone: Option<crate::telephone_ui::TelWin>,
    /// Fenêtre principale (Windows Hello s'y rattache), 0 sans fenêtre.
    pub hwnd: isize,
    /// Numéro de la fenêtre, et est-ce la première ? Elle seule enregistre les réglages, cherche les
    /// mises à jour et suit la synchro.
    pub id: u64,
    pub principale: bool,
    pub demandes_fenetres: Vec<DemandeFenetre>,
    /// Ctrl+W sur le dernier onglet : fermer la fenêtre (si elle n'est pas la seule).
    pub fermer: bool,
    /// Onglets fermés (dossier, place), du plus ancien au plus récent.
    onglets_fermes: Vec<(PathBuf, usize)>,
    /// Synchro activée ou coupée depuis une autre fenêtre que la première.
    pub sync_demandee: Option<bool>,
    /// Les réglages ont changé depuis le dernier `changements`.
    reglages_touches: bool,
    /// Habillage : fond, verre, palette adaptée au fond (la palette `pal` en est tirée à chaque image).
    pub hab: socle::theme::Habillage,
    /// Fenêtre « Apparence » ouverte (le dépôt d'une image y règle le fond au lieu de copier).
    pub apparence_ouverte: bool,
}

/// Nom de l'app (marque) ; dossiers %APPDATA% / %LOCALAPPDATA%, tube, mutex : voir [`app_name`].
pub const APP: &str = "Files";
/// Nom d'avant le renommage (dossiers, instance).
const ANCIEN: &str = "Explorateur";
static NOM: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Au-delà de tant de changements d'un coup (et d'un sur cinquante), le dossier est relu plutôt que
/// suivi fichier par fichier.
const RAFALE: usize = 200;

/// Temps donné aux changements du disque à chaque image.
const PART: Duration = Duration::from_millis(8);

/// Après « Éjecter » : plus rien d'ouvert par Files sur ce disque, le temps que Windows le libère.
const EJECTION: Duration = Duration::from_secs(10);

/// Entre deux essais de surveillance d'un dossier qui la refuse (partage coupé).
const RESSAI: Duration = Duration::from_secs(5);

/// Entre deux vérifications que le dossier affiché existe toujours.
const PRESENCE: Duration = Duration::from_secs(2);

/// Onglet à rouvrir ? Un dossier supprimé, non. Un disque absent ou un partage réseau, oui et sans
/// attendre sa réponse : l'onglet dit lui-même s'il est introuvable, et revient avec le disque.
fn onglet_garde(p: &Path) -> bool {
    crate::recents::is_recents(p) || !fsx::disque_local(p) || p.is_dir()
}

/// Dépôt venant d'une autre appli : déplacer plutôt que copier ? Comme Windows : Maj = déplacer,
/// Ctrl = copier, sinon déplacer sur le même disque et copier ailleurs (issue #1). Les touches sont
/// lues au moment du dépôt (winit ne transmet pas l'état des touches de l'appli source).
pub fn drop_moves(srcs: &[PathBuf], dst: &Path, shift: bool, ctrl: bool) -> bool {
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    shift || (!ctrl && srcs.iter().all(|p| drive(p) == drive(dst)))
}

/// Nom pour le socle cette session : « Files » (données d'« Explorateur » déplacées au premier
/// démarrage), ou « Explorateur » tant que l'ancienne instance tourne ou que la copie a échoué.
/// En mode test (`--test-hors-ecran` / `SOCLE_TEST=1`) : « FilesTest », autre mutex, autre tube,
/// autre cache ; jamais l'instance ni les réglages de l'utilisateur (sauf essai de migration
/// `SOCLE_RENOMMAGE=1`, avec `APPDATA`/`LOCALAPPDATA` de bac à sable).
pub fn app_name() -> &'static str {
    NOM.get_or_init(|| {
        if cfg!(test) || (socle::testmode::enabled() && std::env::var_os("SOCLE_RENOMMAGE").is_none()) {
            // Tests : réglages, index, miniatures et liens vont dans un dossier temporaire, jamais chez
            // l'utilisateur. (Posé ici : tous ces dossiers sont demandés avec ce nom.)
            #[cfg(test)]
            for v in ["APPDATA", "LOCALAPPDATA"] {
                unsafe { std::env::set_var(v, std::env::temp_dir().join("FilesTest").join(v)) };
            }
            return "FilesTest";
        }
        renommer()
    })
}

/// `instance::renommage`, avec en plus l'arrêt de Syncthing lancé depuis l'ancien dossier
/// (`%LOCALAPPDATA%\Explorateur\synchro`) : ses fichiers ouverts empêcheraient la copie. La synchro
/// repart du nouveau dossier au lancement de l'appli (ou à l'ouverture de session).
fn renommer() -> &'static str {
    let fin = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while socle::instance::tourne(ANCIEN) {
        if std::time::Instant::now() >= fin {
            return ANCIEN;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let ancien = socle::paths::cache_dir(ANCIEN);
    if ancien.is_dir() {
        arreter_synchro(&ancien.join("synchro"));
    }
    match socle::paths::migrer(ANCIEN, APP) {
        socle::paths::Migration::Echec(_) => ANCIEN,
        _ => APP,
    }
}

fn arreter_synchro(dir: &Path) {
    let Some(api) = crate::synchro::api_in(&crate::synchro::home_in(dir)).filter(|a| a.is_up()) else { return };
    crate::synchro::shutdown(&api);
    let exe = crate::synchro::exe_in(dir);
    let t = std::time::Instant::now();
    // libéré quand l'exe s'ouvre en écriture (Syncthing et son processus de surveillance arrêtés)
    while t.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if !api.is_up() && std::fs::OpenOptions::new().append(true).open(&exe).is_ok() {
            break;
        }
    }
}

/// Mise à jour depuis les releases GitHub (socle::update).
pub const UPDATER: socle::update::Updater =
    socle::update::Updater { repo: "Desarrh/files", current: env!("CARGO_PKG_VERSION"), asset_suffix: "windows-x64.zip", exe_name: None };

impl Settings {
    /// `%APPDATA%\Files\settings.json` (socle : écriture atomique).
    /// (en mode test : réglages de « FilesTest » ; le socle n'y cherche aucune mise à jour)
    pub fn load() -> Settings {
        Self::lire().0
    }

    /// Les réglages, et ce qui n'a pas pu être lu (à dire).
    pub fn lire() -> (Settings, Option<String>) {
        let (mut s, lecture) = socle::settings::lire::<Settings>(app_name());
        if let Some(auto) = s.auto_update.take() {
            s.maj.auto = auto;
        }
        (s, lecture.message())
    }
}

/// Textes avec `\` ou `"` : hors de portée de `i18n::missing`, leur anglais est écrit à la main.
const NOM_INTERDIT: &str = "Un nom ne peut pas contenir \\ / : * ? \" < > |";
const LECTEUR_ABSENT: &str = "Viewer introuvable : installe-le avec Copper";

/// Petit alias pour garder le nom `git` libre pour le module.
type Git2 = git::Git;

impl App {
    pub fn new(ctx: &egui::Context, s: Settings) -> App {
        Self::creer(ctx, s, None, vec![])
    }

    /// Une fenêtre de plus : réglages, index et récents de la première.
    pub fn seconde(ctx: &egui::Context, premiere: &App, f: AutreFenetre) -> App {
        let s = Settings { active: f.active, dev: f.dev, grid: f.grid, space_map: f.space_map, window: f.window, fenetres: vec![], ..premiere.s.clone() };
        Self::creer(ctx, s, Some(premiere), f.tabs)
    }

    fn creer(ctx: &egui::Context, mut s: Settings, premiere: Option<&App>, dossiers: Vec<PathBuf>) -> App {
        // Anciennes épingles (liste unique) → groupe « Épinglés ».
        if !s.pinned.is_empty() && s.pin_groups.is_empty() {
            let paths = std::mem::take(&mut s.pinned);
            s.pin_groups.push(crate::places::PinGroup { name: tr!("Épinglés").into(), paths, collapsed: false });
        }
        s.pinned.clear();
        let ctx = ctx.clone();
        let (ptx, prx) = unbounded();
        let (ftx, frx) = unbounded();
        let (dtx, drx) = unbounded();
        // Socle ≥ 0.1.3 : ni gras ni emoji par défaut (−13 Mo), Segoe UI Symbol gardé.
        // Gras réel (Segoe UI Bold, ~1 Mo) : titres et élément actif. Pas d'emoji.
        theme::install_fonts_with(&ctx, theme::FontOptions { bold: true, ..Default::default() });
        // espacements de l'appli posés avant l'habillage : la densité choisie part d'eux
        ctx.all_styles_mut(|st| {
            st.spacing.item_spacing = egui::vec2(8.0, 6.0);
            st.spacing.button_padding = egui::vec2(10.0, 5.0);
            st.interaction.selectable_labels = false;
        });
        // Habillage : applique le thème ; rien n'est lu sur disque ici (le fond arrive sur un thread).
        // (thème décidé par l'habillage : Sombre / Clair / Comme Windows, suivi en direct)
        let mut hab = theme::Habillage::new(&ctx, theme::identite::EXPLORATEUR, s.apparence.clone(), false);
        if let Some(d) = s.dark.take() {
            if s.apparence.theme.is_none() {
                hab.set_mode_theme(&ctx, if d { theme::ModeTheme::Sombre } else { theme::ModeTheme::Clair });
                s.apparence = hab.apparence.clone();
            }
        }
        hab.set_dossier_cache(app_name()); // (mode test : cache de « FilesTest »)
        if socle::testmode::enabled() {
            // thèmes partagés et niveau du Centre : jamais ceux de l'utilisateur (règle n° 0)
            let t = std::env::temp_dir().join("FilesTest");
            hab.set_dossier_socle(t.join("Socle"));
            hab.set_fichier_centre(std::env::var_os("CAPTURE_CENTRE").map_or_else(|| t.join("niveau-ecran.txt"), Into::into));
        }
        let pal = *hab.palette();

        let (wtx, watch_rx) = unbounded();
        let c2 = ctx.clone();
        let utiles: Arc<std::sync::RwLock<Option<Utiles>>> = Default::default();
        let u2 = utiles.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            // (un disque entier peut être surveillé pour un dossier déplié à sa racine : ce qui ne
            // se voit pas ne réveille pas l'interface)
            if let (Ok(ev), Ok(g)) = (&res, u2.read()) {
                if g.as_ref().is_some_and(|u| !ev.paths.iter().any(|p| u.voit(p))) {
                    return;
                }
            }
            let _ = wtx.send(res);
            c2.request_repaint();
        })
        .ok();
        let (load_tx, load_rx) = unbounded();

        // (noms enregistrés en français ; `places::quick_name` les affiche dans la langue choisie)
        let mut quick = Vec::new();
        let mut add = |name: &str, p: Option<PathBuf>| {
            if let Some(p) = p {
                if p.is_dir() {
                    quick.push((name.to_string(), p));
                }
            }
        };
        add("Bureau", dirs::desktop_dir());
        add("Documents", dirs::document_dir());
        add("Téléchargements", dirs::download_dir());
        add("Images", dirs::picture_dir());
        add("Musique", dirs::audio_dir());
        add("Vidéos", dirs::video_dir());
        add("Dossier perso", dirs::home_dir());

        // Dossiers transmis par une 2ᵉ instance (socle::instance, branché dans main.rs) :
        // plus de sondage, le thread du socle dort dans le tube nommé (0 % CPU au repos).
        let (inbox_tx, inbox_rx) = unbounded();

        let (atx, arx) = unbounded();
        let (filter_hist, addr_hist, palette_recent) = (s.filter_history.clone(), s.addr_history.clone(), s.palette_recent.clone());
        let (pftx, pfrx) = unbounded();
        let mut app = App {
            drag_out: None,
            native_menu: None,
            undo: Vec::new(),
            refaire: Vec::new(),
            conflits: Default::default(),
            debit: Default::default(),
            ejecte: None,
            sizes: crate::sizes::Sizes::new(&ctx),
            sizes_for: None,
            dates: crate::dates::Dates::new(&ctx),
            dates_for: None,
            goto: None,
            split_other: None,
            focus_right: false,
            fullview: None,
            batch: None,
            viewer: crate::viewer::find(),
            lances: Vec::new(),
            filter_ac: socle::autocomplete::Autocomplete::new(filter_hist),
            filter_field: Default::default(),
            filter_ac_for: None,
            addr_ac: socle::autocomplete::Autocomplete::new(addr_hist),
            addr_field: Default::default(),
            addr_focused: false,
            addr_cand_for: String::new(),
            addr_tx: atx,
            addr_rx: arx,
            palette: { let mut pal = socle::ui::Palette::default(); pal.recent = palette_recent; pal },
            preview_fallback_tx: pftx,
            preview_fallback_rx: pfrx,
            index: None,
            recents_live: None,
            space_maps: HashMap::new(),
            // écrit 300 ms après le dernier changement, au plus tard 2 s après le premier
            saver: socle::settings::Saver::debounced(Duration::from_millis(300), Duration::from_secs(2)),
            settings_hash: 0,
            settings_checked: Instant::now(),
            recents_seen: 0,
            recents_loaded_at: Instant::now(),
            maj: socle::ui::maj::MiseAJour::new(UPDATER, s.maj.clone()),
            quitter: false,
            inbox_rx,
            inbox_tx,
            bring_front: false,
            #[cfg(windows)]
            is_default: winx::default_explorer::is_enabled(),
            #[cfg(not(windows))]
            is_default: false,
            sync: Default::default(),
            share: Default::default(),
            coffre: Default::default(),
            telephone: None,
            doublons: None,
            hwnd: 0,
            id: nouvel_id(),
            principale: premiere.is_none(),
            demandes_fenetres: vec![],
            fermer: false,
            onglets_fermes: vec![],
            sync_demandee: None,
            reglages_touches: false,
            hab,
            apparence_ouverte: false,
            watch_ok: watcher.is_some(),
            s,
            pal,
            tabs: vec![],
            active: 0,
            next_id: 1,
            thumbs: Thumbs::new(&ctx),
            ops: Ops::new(&ctx),
            git: git::Git::new(&ctx),
            watcher,
            watch_rx,
            watched: HashMap::new(),
            utiles,
            arbres_sales: None,
            remarques: Default::default(),
            load_tx,
            load_rx,
            activity: VecDeque::new(),
            activity_paused: false,
            // (les essais donnent leur propre fichier : aucun ne doit relire les passes d'un autre)
            bursts: crate::bursts::Bursts::nouveau((!cfg!(test)).then(|| socle::paths::cache_dir(app_name()).join("passes.json"))),
            burst_view: None,
            burst_diff: None,
            burst_dirty_at: None,
            burst_expanded: HashSet::new(),
            activity_by_burst: true,
            repo: None,
            repo_for: None,
            git_dirty_at: None,
            diff_dirty: false,
            progress: None,
            toast: None,
            drives: Vec::new(),
            drives_at: Instant::now(),
            confirm: None,
            blocage: None,
            fermeture: Default::default(),
            presence_at: Instant::now(),
            evenements: Default::default(),
            evenements_vus: Default::default(),
            refusees: Default::default(),
            recherches: 0,
            barre_rouge: false,
            coupe: None,
            ops_finies: 0,
            actions: vec![],
            preview_cache: None,
            preview_pending: None,
            dims: Default::default(),
            dims_en_cours: Default::default(),
            viewer_formats: None,
            formats: HashMap::new(),
            formats_tx: ftx,
            formats_rx: frx,
            preview_tx: ptx,
            preview_rx: prx,
            drives_tx: dtx,
            drives_rx: drx,
            drives_busy: false,
            show_help: false,
            typeahead: (String::new(), Instant::now()),
            v_was_down: false,
            quick,
            name_prompt: None,
            sysicons: crate::sysicons::SysIcons::new(&ctx),
            ctx: ctx.clone(),
        };

        if let Some(premiere) = premiere {
            let mut dossiers: Vec<PathBuf> = dossiers.into_iter().filter(|p| onglet_garde(p)).collect();
            if dossiers.is_empty() {
                dossiers.push(dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\")));
            }
            dossiers.into_iter().for_each(|p| {
                app.add_tab(p);
            });
            app.active = app.s.active.min(app.tabs.len() - 1);
            app.index = premiere.index.clone();
            app.recents_live = premiere.recents_live.clone();
            app.is_default = premiere.is_default;
            app.suivre_synchro(premiere);
            app.refresh_drives();
            app.settings_hash = settings_hash(app.settings_for_save());
            return app;
        }
        let arg = arg_path(socle::update::arguments()).map(PathBuf::from).filter(|p| p.exists());
        // Un fichier : ouvrir son dossier et le sélectionner.
        let show = arg.as_ref().filter(|p| p.is_file()).cloned();
        let arg = arg.and_then(|p| if p.is_file() { p.parent().map(PathBuf::from) } else { Some(p) });
        let mut start: Vec<PathBuf> = app.s.tabs.iter().filter(|p| onglet_garde(p)).cloned().collect();
        if let Some(a) = arg {
            start = vec![a];
            app.s.active = 0;
        }
        if start.is_empty() {
            start.push(dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\")));
        }
        for p in start {
            app.add_tab(p);
        }
        app.active = app.s.active.min(app.tabs.len() - 1);
        if let Some(f) = show {
            app.apply(Action::ShowInFolder(f));
        }
        if app.s.global_index {
            app.index = Some(crate::index::Index::start(&ctx_commun(&ctx)));
            app.start_recents();
        }
        app.refresh_drives();
        app.sync_boot();
        // Explorateur par défaut actif mais exe déplacé : on réinscrit le bon chemin (hors du fil
        // de l'interface : registre + sonde de conteneur).
        #[cfg(windows)]
        if app.is_default {
            std::thread::spawn(winx::default_explorer::refresh_if_moved);
        }
        // Renommage Explorateur → Files : valeurs « Exécuter » existantes repointées vers ce nouvel exe.
        #[cfg(windows)]
        if !socle::testmode::enabled() {
            std::thread::spawn(winx::default_explorer::renommer_run);
        }
        // Plantage depuis la dernière fois ? On le signale une fois (socle::crash).
        if let Some(msg) = socle::crash::pending_toast(app_name(), APP) {
            app.toast(msg, true);
        }
        app
    }

    /// Réglages enregistrés peu après chaque changement, sur un thread (socle::settings::Saver) :
    /// un plantage ne perd plus ce qui a changé depuis le lancement. Le changement est repéré par
    /// une empreinte des réglages, calculée au plus une fois par seconde et seulement quand l'interface
    /// se redessine (rien au repos).
    fn tick_settings(&mut self) {
        if self.settings_checked.elapsed() >= Duration::from_secs(1) {
            self.settings_checked = Instant::now();
            let h = settings_hash(self.settings_for_save());
            if h != self.settings_hash {
                self.settings_hash = h;
                self.reglages_touches = true;
                self.saver.touch();
            }
        }
        if !self.principale {
            return; // (la première fenêtre enregistre pour toutes)
        }
        if let Some(d) = self.saver.tick(app_name(), &self.s) {
            self.ctx.request_repaint_after(d);
        }
        if let Some(e) = self.saver.take_error() {
            self.toast(tr!(socle::i18n::txt::REGLAGES_ERREUR, e = e), true);
        }
    }

    /// Fermeture : écrit les réglages (taille de fenêtre comprise) et attend la fin de l'écriture.
    pub fn flush_settings(&mut self, window: Option<(f32, f32)>) {
        self.settings_for_save();
        if window.is_some() {
            self.s.window = window;
        }
        self.saver.touch();
        let _ = self.saver.flush(app_name(), &self.s);
    }

    /// Réglages communs changés dans cette fenêtre depuis l'état connu de toutes (`base`, mis à
    /// jour). Clé par clé : deux fenêtres qui changent chacune un réglage gardent les deux.
    pub fn changements(&mut self, base: &mut serde_json::Map<String, serde_json::Value>) -> Vec<(String, serde_json::Value)> {
        if !std::mem::take(&mut self.reglages_touches) {
            return vec![];
        }
        let Ok(serde_json::Value::Object(tout)) = serde_json::to_value(self.settings_for_save()) else { return vec![] };
        let neufs: Vec<_> = tout.into_iter().filter(|(k, v)| !PROPRES.contains(&k.as_str()) && base.get(k) != Some(v)).collect();
        base.extend(neufs.iter().cloned());
        neufs
    }

    /// Reçoit les réglages changés dans une autre fenêtre (`depuis`).
    pub fn recevoir_reglages(&mut self, neufs: &[(String, serde_json::Value)], depuis: &App) {
        let Ok(serde_json::Value::Object(mut tout)) = serde_json::to_value(self.settings_for_save()) else { return };
        tout.extend(neufs.iter().cloned());
        let Ok(s) = serde_json::from_value::<Settings>(tout.into()) else { return };
        if s.global_index != self.s.global_index {
            self.index = depuis.index.clone();
            self.recents_live = depuis.recents_live.clone();
        }
        self.is_default = depuis.is_default;
        self.adopter(s);
    }

    /// Fichier de réglages modifié par autre chose que Files : repris tel quel.
    pub fn relire_reglages(&mut self) {
        let mut s = self.settings_for_save().clone();
        if !socle::settings::relire(app_name(), &mut s) {
            return;
        }
        let index = s.global_index != self.s.global_index;
        self.adopter(s);
        if index {
            self.suivre_index();
        }
        self.reglages_touches = true; // (les autres fenêtres suivent)
    }

    /// Le réglage « Index des disques » a changé.
    pub fn suivre_index(&mut self) {
        self.index = self.s.global_index.then(|| crate::index::Index::start(&ctx_commun(&self.ctx)));
        if self.s.global_index {
            self.start_recents();
        } else {
            self.recents_live = None;
        }
    }

    fn adopter(&mut self, s: Settings) {
        if s.apparence != self.hab.apparence {
            self.hab.apparence = s.apparence.clone();
            let mode = self.hab.mode_theme();
            self.hab.set_mode_theme(&self.ctx, mode); // (recalcule la palette)
            self.hab.modifie(); // (déjà enregistré : ne repart pas dans l'autre sens)
        }
        self.filter_ac.history = s.filter_history.clone();
        self.addr_ac.history = s.addr_history.clone();
        self.palette.recent = s.palette_recent.clone();
        self.maj.reglages = s.maj.clone();
        self.s = s;
        for t in &mut self.tabs {
            t.view_dirty = true;
        }
        self.settings_hash = settings_hash(self.settings_for_save());
        if self.principale {
            self.saver.touch();
        }
        self.ctx.request_repaint();
    }

    /// De quoi rouvrir cette fenêtre.
    pub fn etat_fenetre(&self, window: Option<(f32, f32)>) -> AutreFenetre {
        let tabs = self.tabs.iter().map(|t| t.path.clone()).collect();
        AutreFenetre { tabs, active: self.active, dev: self.s.dev, grid: self.s.grid, space_map: self.s.space_map, window }
    }

    /// La première fenêtre vient d'être fermée : celle-ci prend sa suite.
    pub fn succeder(&mut self, mut ancienne: App) {
        self.principale = true;
        let win = self.sync.win.take();
        self.sync = std::mem::take(&mut ancienne.sync);
        self.sync.win = win;
        self.saver.touch();
    }

    /// Ouvrir un dossier : onglet, ou fenêtre si les onglets sont désactivés.
    fn ouvrir_a_part(&mut self, dossier: PathBuf, montrer: Option<PathBuf>, devant: bool) -> u64 {
        let id = nouvel_id();
        self.demandes_fenetres.push(DemandeFenetre { id, dossier, montrer, devant });
        id
    }

    /// Nouvelle fenêtre demandée par l'API (voir `ouvrir_a_part`).
    pub fn fenetre_pour(&mut self, dossier: PathBuf, montrer: Option<PathBuf>, devant: bool) -> u64 {
        self.ouvrir_a_part(dossier, montrer, devant)
    }

    pub fn settings_for_save(&mut self) -> &Settings {
        self.s.tabs = self.tabs.iter().map(|t| t.path.clone()).collect();
        self.s.active = self.active;
        self.s.palette_recent = self.palette.recent.clone();
        if self.hab.modifie() {
            self.s.apparence = self.hab.apparence.clone();
        }
        &self.s
    }

    /// Dossiers les plus visités (candidats de l'adresse et de « Aller à »).
    fn top_visits(&self, n: usize) -> Vec<String> {
        let mut v: Vec<(&String, &(u32, i64))> = self.s.visits.iter().collect();
        v.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)));
        v.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }

    /// Candidats de l'autocomplétion de la barre d'adresse : sous-dossiers du dossier parent de
    /// ce qui est tapé (lus sur un thread, jamais sur le fil de l'interface) + dossiers fréquents.
    pub fn refresh_address_candidates(&mut self, text: &str) {
        while let Ok((key, mut list)) = self.addr_rx.try_recv() {
            if key == self.addr_cand_for {
                list.extend(self.top_visits(300));
                self.addr_ac.set_candidates(list);
            }
        }
        let t = text.trim().trim_matches('"');
        let parent = match t.rfind('\\') {
            Some(i) => t[..=i].to_string(),
            None => String::new(),
        };
        if parent == self.addr_cand_for && !self.addr_ac.candidates().is_empty() {
            return;
        }
        self.addr_cand_for = parent.clone();
        // Tout de suite : les dossiers fréquents (jamais de liste vide pendant la lecture).
        let visits = self.top_visits(300);
        self.addr_ac.set_candidates(visits);
        if parent.is_empty() {
            return;
        }
        let (tx, ctx) = (self.addr_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&parent) {
                for e in rd.flatten().take(5000) {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        out.push(format!("{}{}", parent, e.file_name().to_string_lossy()));
                    }
                }
            }
            let _ = tx.send((parent, out));
            ctx.request_repaint();
        });
    }

    /// Candidats du filtre : les noms du dossier affiché (mis à jour quand il change).
    fn refresh_filter_candidates(&mut self) {
        let t = &self.tabs[self.active];
        if t.loading {
            return;
        }
        let key = (t.id, t.generation, t.entries.len());
        if self.filter_ac_for == Some(key) {
            return;
        }
        self.filter_ac_for = Some(key);
        let names: Vec<String> = t.entries.iter().take(20_000).map(|e| e.name.clone()).collect();
        self.filter_ac.set_candidates(names);
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// L'unique élément sélectionné, si c'est une image qui peut servir de fond.
    pub fn selected_image(&self) -> Option<PathBuf> {
        let sel = self.tab().choix(&self.sizes).0;
        match sel.as_slice() {
            // (aucun accès disque : appelé à chaque image quand Ctrl+K est ouvert)
            [p] if !crate::coffre::est_coffre(p) && socle::images::is_supported(p) && self.tab().source().iter().any(|e| &e.path == p && !e.is_dir) => Some(p.clone()),
            _ => None,
        }
    }

    /// Bouton soleil / lune et Ctrl+K « Thème clair / sombre » : raccourci vers Clair ↔ Sombre.
    pub fn toggle_theme(&mut self) {
        let m = if self.hab.sombre() { theme::ModeTheme::Clair } else { theme::ModeTheme::Sombre };
        self.hab.set_mode_theme(&self.ctx, m);
        self.pal = *self.hab.palette();
    }

    pub fn toast(&mut self, msg: impl Into<String>, err: bool) {
        self.toast = Some((msg.into(), Instant::now(), err));
    }

    fn add_tab(&mut self, path: PathBuf) -> usize {
        self.doublons_cacher();
        let id = self.next_id;
        self.next_id += 1;
        self.record_visit(&path);
        self.tabs.push(Tab::new(id, path));
        let i = self.tabs.len() - 1;
        self.start_load(i);
        i
    }

    pub fn start_load(&mut self, ti: usize) {
        let tab = &mut self.tabs[ti];
        tab.generation += 1;
        tab.loading = true;
        let (id, generation, path) = (tab.id, tab.generation, tab.path.clone());
        let tx = self.load_tx.clone();
        let ctx = self.ctx.clone();
        if crate::recents::is_recents(&path) {
            if let Some(i) = &self.index {
                i.demander();
            }
            // Onglet « Récents » : index global + surveillance en direct, relus sur le disque.
            let index = self.index.as_ref().map(|i| i.data.clone());
            let live = self.recents_live.as_ref().map(|l| l.map());
            self.recents_seen = self.recents_live.as_ref().map(|l| l.generation.load(Ordering::Relaxed)).unwrap_or(0);
            self.recents_loaded_at = Instant::now();
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let v = crate::recents::collect(index.as_deref(), live.as_deref(), crate::recents::LIMIT);
                let ms = t0.elapsed().as_secs_f32() * 1000.0;
                let _ = tx.send(LoadMsg::Dir { tab: id, generation, res: Ok(v), ms });
                ctx.request_repaint();
            });
            return;
        }
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let res = fsx::list_dir(&path);
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            let _ = tx.send(LoadMsg::Dir { tab: id, generation, res, ms });
            ctx.request_repaint();
        });
    }

    /// Démarre la surveillance des disques pour les « Récents partout ».
    pub fn start_recents(&mut self) {
        if self.recents_live.is_none() {
            self.recents_live = Some(std::rc::Rc::new(crate::recents::Live::start(&crate::index::fixed_roots())));
        }
    }

    /// Onglet « Récents » affiché et nouveaux fichiers vus : rechargement (au plus toutes les 2 s).
    fn tick_recents(&mut self) {
        let Some(g) = self.recents_live.as_ref().map(|l| l.generation.load(Ordering::Relaxed)) else { return };
        if g == self.recents_seen {
            return;
        }
        let showing: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| crate::recents::is_recents(&self.tabs[i].path) && (i == self.active || Some(i) == self.split_other))
            .collect();
        if showing.is_empty() {
            return;
        }
        let wait = Duration::from_secs(2).saturating_sub(self.recents_loaded_at.elapsed());
        if !wait.is_zero() {
            self.ctx.request_repaint_after(wait);
            return;
        }
        for i in showing {
            self.start_load(i);
        }
    }

    fn navigate(&mut self, path: PathBuf) {
        let tab = self.tab_mut();
        if tab.path == path {
            return;
        }
        let old = std::mem::replace(&mut tab.path, path);
        tab.back.push(old);
        tab.fwd.clear();
        self.reset_tab_view();
    }

    /// Mémorise la visite d'un dossier (pour « Aller à », classé par fréquence et récence).
    pub fn record_visit(&mut self, p: &Path) {
        if crate::recents::is_recents(p) {
            return;
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let e = self.s.visits.entry(p.to_string_lossy().into_owned()).or_insert((0, now));
        e.0 = e.0.saturating_add(1);
        e.1 = now;
        if self.s.visits.len() > 2000 {
            // on oublie les dossiers les plus anciens
            let mut v: Vec<(String, i64)> = self.s.visits.iter().map(|(k, v)| (k.clone(), v.1)).collect();
            v.sort_by_key(|x| x.1);
            for (k, _) in v.into_iter().take(500) {
                self.s.visits.remove(&k);
            }
        }
    }

    fn reset_tab_view(&mut self) {
        self.doublons_cacher();
        let p = self.tab().path.clone();
        self.record_visit(&p);
        let tab = self.tab_mut();
        tab.entries.clear();
        tab.view.clear();
        tab.selected.clear();
        tab.cursor = None;
        tab.anchor = None;
        tab.filter.clear();
        tab.recursive = false;
        if let Some(s) = tab.search.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
        tab.marks.clear();
        tab.deplies.clear();
        tab.renaming = None;
        tab.address = None;
        tab.scroll_offset = 0.0;
        tab.scroll_to = Some(0);
        let i = self.active;
        self.start_load(i);
    }

    pub fn recompute_view(&mut self, ti: usize) {
        let show_hidden = self.s.show_hidden;
        let (sort, asc) = self.sort_for(&self.tabs[ti].path);
        let dir_sizes = &self.sizes.map;
        let dates = &self.dates;
        let liste = !self.grille() && !self.s.space_map;
        let tab = &mut self.tabs[ti];
        let arbre = liste && tab.filter.trim().is_empty() && tab.search.is_none() && !crate::recents::is_recents(&tab.path);
        if arbre != tab.arbre {
            tab.arbre = arbre;
            tab.view_dirty |= !tab.deplies.is_empty();
        }
        if !tab.view_dirty {
            return;
        }
        tab.view_dirty = false;
        let searching = tab.search.is_some();
        let filtre = Filtre::lire(&tab.filter);
        let needle = filtre.texte.as_str();
        let src = tab.source();
        let mut scored: Vec<(usize, i32)> = src
            .iter()
            .enumerate()
            .filter(|(_, e)| (show_hidden || !e.hidden) && (arbre || e.niveau == 0))
            .filter_map(|(i, e)| {
                if searching {
                    return Some((i, 0));
                }
                if !filtre.simple() {
                    let taille = if e.is_dir { dir_sizes.get(&e.path).copied() } else { Some(e.size) };
                    let date = date_of(dates, e).map(crate::filtre::secondes);
                    if !filtre.convient(&Element { nom: &e.lower, dossier: e.is_dir, taille, date }) {
                        return None;
                    }
                }
                if needle.is_empty() { Some((i, 0)) } else { socle::fuzzy::score(&e.name, needle).map(|s| (i, s)) }
            })
            .collect();
        let by_score = !needle.is_empty() && !searching;
        let ordre = Ordre { sort, asc, tailles: dir_sizes, dates };
        scored.sort_by(|a, b| {
            let (ea, eb) = (&src[a.0], &src[b.0]);
            if by_score {
                return eb.is_dir.cmp(&ea.is_dir).then_with(|| b.1.cmp(&a.1)).then_with(|| natural_cmp(&ea.lower, &eb.lower));
            }
            ordre.comparer(ea, eb)
        });
        if !arbre || tab.deplies.is_empty() {
            *tab.view = scored.into_iter().map(|(i, _)| i).collect();
            return;
        }
        // Arborescence : chaque dossier déplié suivi de son contenu, trié de la même façon.
        let mut pile = Vec::new();
        let mut contenu: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (i, _) in scored {
            match src[i].path.parent() {
                Some(d) if src[i].niveau > 0 => contenu.entry(d).or_default().push(i),
                _ => pile.push(i),
            }
        }
        pile.reverse();
        let mut vue = Vec::with_capacity(src.len());
        while let Some(i) = pile.pop() {
            vue.push(i);
            if let Some(v) = contenu.get(src[i].path.as_path()) {
                pile.extend(v.iter().rev());
            }
        }
        *tab.view = vue;
    }

    /// Grille ou liste, pour le dossier affiché : celle choisie pour lui, sinon la vue habituelle.
    pub fn grille(&self) -> bool {
        let choisie = if self.s.vue_par_dossier { self.s.vues.get(&sort_key(&self.tab().path)).copied() } else { None };
        choisie.unwrap_or(self.s.grid)
    }

    /// Vue choisie : retenue pour ce dossier (ou partout, selon le réglage).
    pub fn choisir_vue(&mut self, grille: bool) {
        self.s.space_map = false;
        if !self.s.vue_par_dossier {
            self.s.grid = grille;
            return;
        }
        let clef = sort_key(&self.tab().path);
        if grille == self.s.grid {
            self.s.vues.remove(&clef);
        } else {
            self.s.vues.insert(clef, grille);
        }
    }

    /// La vue du dossier affiché devient celle de tous.
    pub fn vue_partout(&mut self) {
        self.s.grid = self.grille();
        self.s.vues.clear();
    }

    /// Tri du dossier : celui choisi pour lui, sinon date décroissante pour Téléchargements
    /// (et toujours pour « Récents »), sinon le tri par défaut.
    pub fn sort_for(&self, path: &Path) -> (Sort, bool) {
        if crate::recents::is_recents(path) {
            return (Sort::Modified, false);
        }
        if let Some(&s) = self.s.sorts.get(&sort_key(path)) {
            return s;
        }
        static TELECHARGEMENTS: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        if TELECHARGEMENTS.get_or_init(dirs::download_dir).as_ref().is_some_and(|d| same_path(d, path)) {
            return (Sort::Modified, false);
        }
        (self.s.sort, self.s.asc)
    }

    /// Date affichée (et triée) d'un élément : pour un dossier, celle de son contenu le plus récent.
    pub fn date_of(&self, e: &Entry) -> Option<SystemTime> {
        date_of(&self.dates, e)
    }

    /// Sélectionne l'élément, le surligne et fait défiler la liste jusqu'à lui (au milieu).
    /// Dossier en cours de chargement : fait à l'arrivée de la liste.
    pub fn reveal(&mut self, p: PathBuf) {
        let loading = self.tab().loading;
        if !loading {
            // fichier tout juste créé (téléchargement) dont l'événement n'est pas encore traité
            self.apply_path(&p, None);
        }
        let t = self.tab_mut();
        // chemin reçu dans une autre casse (Shell, ligne de commande) : celui de la liste
        let p = t.entries.iter().find(|e| same_path(&e.path, &p)).map_or(p, |e| e.path.clone());
        *t.selected = [p.clone()].into_iter().collect();
        t.cursor = Some(p.clone());
        t.anchor = Some(p.clone());
        t.revealed = Some((p.clone(), Instant::now()));
        t.scroll_center = true;
        t.scroll_to = None;
        // `PathBuf::new()` : marqueur « défiler vers le curseur une fois la vue triée »
        t.focus_after_load = Some(if loading { p } else { PathBuf::new() });
        t.view_dirty = true;
    }

    /// Met à jour un chemin dans les onglets concernés (événement live ou opération locale).
    pub(crate) fn apply_path(&mut self, p: &Path, mark: Option<Act>) -> Option<Act> {
        let concernes: Vec<usize> = (0..self.tabs.len()).filter(|&i| p.parent().is_some_and(|d| self.tabs[i].montre(d))).collect();
        if concernes.is_empty() {
            return None;
        }
        let exists = Entry::stat(p);
        let nom = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let cache = self.s.show_hidden;
        let mut result = None;
        for ti in concernes {
            let (sort, asc) = self.sort_for(&self.tabs[ti].path);
            let ordre = Ordre { sort, asc, tailles: &self.sizes.map, dates: &self.dates };
            let tab = &mut self.tabs[ti];
            let niveau = tab.niveau(p);
            let pos = tab.entries.iter().position(|e| e.name == nom && e.path == p);
            // Liste simple déjà triée : l'élément est mis à sa place, sans retrier les autres.
            let sur_place = !tab.view_dirty && tab.deplies.is_empty() && tab.search.is_none() && tab.filter.trim().is_empty();
            if let (Some(i), true) = (pos, sur_place) {
                if let Some(k) = tab.view.iter().position(|&x| x == i) {
                    tab.view.remove(k);
                }
            }
            let kind = match (pos, &exists) {
                (Some(i), Some(e)) => {
                    tab.entries[i] = Entry { niveau, ..e.clone() };
                    Act::Modified
                }
                (None, Some(e)) => {
                    tab.entries.push(Entry { niveau, ..e.clone() });
                    Act::Created
                }
                (Some(i), None) => {
                    // (le dernier prend sa place)
                    let dernier = tab.entries.len() - 1;
                    tab.entries.swap_remove(i);
                    if let (Some(k), true) = (tab.view.iter().position(|&x| x == dernier), sur_place && i != dernier) {
                        tab.view[k] = i;
                    }
                    tab.replier(p);
                    tab.selected.remove(p);
                    Act::Removed
                }
                (None, None) => continue,
            };
            if !sur_place {
                tab.view_dirty = true;
            } else if exists.as_ref().is_some_and(|e| cache || !e.hidden) {
                let i = pos.unwrap_or(tab.entries.len() - 1);
                let k = tab.view.partition_point(|&j| ordre.comparer(&tab.entries[j], &tab.entries[i]).is_le());
                tab.view.insert(k, i);
            }
            if let Some(m) = mark {
                let k = if m == Act::Created || kind == Act::Created { Act::Created } else { kind };
                tab.marks.insert(p.to_path_buf(), Mark { at: Instant::now(), kind: k });
                result = Some(k);
            }
        }
        result
    }

    fn sync_watches(&mut self) {
        let Some(w) = self.watcher.as_mut() else { return };
        let mut want: HashMap<PathBuf, RecursiveMode> = HashMap::new();
        // Dossier introuvable : rien à surveiller. Réseau : seulement une fois qu'il a répondu (la
        // surveillance d'un partage muet bloquerait la fenêtre).
        let watched = &self.watched;
        let pret = |t: &Tab| t.error.is_none() && (!t.loading || watched.contains_key(&t.path) || fsx::disque_local(&t.path));
        let ejecte = self.ejecte.as_ref().filter(|e| e.1.elapsed() < EJECTION).map(|e| &e.0);
        let part = |p: &Path| ejecte.is_some_and(|d| p.starts_with(d));
        for t in self.tabs.iter().filter(|t| !crate::recents::is_recents(&t.path) && pret(t) && !part(&t.path)) {
            // Dossiers dépliés : une seule surveillance, récursive. Une par dossier empêcherait de
            // renommer celui qui les contient (Windows refuse tant qu'un descendant est ouvert).
            let m = want.entry(t.path.clone()).or_insert(RecursiveMode::NonRecursive);
            if !t.deplies.is_empty() {
                *m = RecursiveMode::Recursive;
            }
        }
        if self.s.dev {
            if let Some(r) = self.repo.as_ref().filter(|r| !part(&r.root)) {
                want.insert(r.root.clone(), RecursiveMode::Recursive);
                for a in r.autres_arbres() {
                    want.insert(a.clone(), RecursiveMode::Recursive);
                }
            }
        }
        let utiles = self.tabs.iter().any(|t| !t.deplies.is_empty()).then(|| Utiles {
            dossiers: self.tabs.iter().flat_map(|t| t.deplies.iter().chain([&t.path])).cloned().collect(),
            racines: self.repo.iter().filter(|_| self.s.dev).flat_map(|r| r.autres_arbres().chain([&r.root])).cloned().collect(),
        });
        if let Ok(mut u) = self.utiles.write() {
            if *u != utiles {
                *u = utiles;
            }
        }
        if want == self.watched {
            return;
        }
        for (p, m) in &self.watched {
            if want.get(p) != Some(m) {
                let _ = w.unwatch(p);
            }
        }
        let mut ok = HashMap::new();
        for (p, m) in want {
            if self.watched.get(&p) == Some(&m) {
                ok.insert(p, m);
            } else if self.refusees.get(&p).is_none_or(|t| t.elapsed() > RESSAI) {
                // (sur le fil de l'affichage : pas à chaque image)
                if w.watch(&p, m).is_ok() {
                    self.refusees.remove(&p);
                    ok.insert(p, m);
                } else {
                    self.refusees.insert(p, Instant::now());
                }
            }
        }
        self.watched = ok;
    }

    fn process_watch(&mut self) {
        let mut evs: Vec<(PathBuf, Act)> = Vec::new();
        while let Ok(res) = self.watch_rx.try_recv() {
            let Ok(ev) = res else { continue };
            let kind = match ev.kind {
                EventKind::Create(_) => Act::Created,
                EventKind::Remove(_) => Act::Removed,
                EventKind::Access(_) => continue,
                _ => Act::Modified,
            };
            for p in ev.paths {
                if self.evenements_vus.insert(p.clone()) {
                    evs.push((p, kind));
                }
            }
        }
        self.reperer_rafales(&evs);
        let suppression = evs.iter().any(|e| e.1 == Act::Removed);
        self.evenements.extend(evs);
        if self.evenements.is_empty() {
            return;
        }
        // Une part à chaque image : des milliers de changements d'un coup ne figent pas la fenêtre.
        let debut = Instant::now();
        let tab_dirs: HashSet<PathBuf> = self.tabs.iter().flat_map(|t| t.deplies.iter().chain([&t.path])).cloned().collect();
        let root = self.repo.as_ref().map(|r| r.root.clone());
        let gi = self.repo.as_ref().and_then(|r| r.ignore.clone());
        let sel_abs = self.repo.as_ref().and_then(|r| r.selected.as_ref().map(|s| r.root.join(s)));
        let arbres: Vec<PathBuf> = self.repo.iter().flat_map(|r| r.arbres.iter().flatten()).map(|a| a.path.clone()).filter(|a| Some(a) != root.as_ref()).collect();
        if suppression {
            self.ctx.request_repaint_after(PRESENCE); // (et si c'était tout le dossier ?)
        }
        while debut.elapsed() < PART {
            let Some((p, first)) = self.evenements.pop_front() else { break };
            self.evenements_vus.remove(&p);
            let in_tab = p.parent().map(|d| tab_dirs.contains(d)).unwrap_or(false);
            let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect();
            if comps.iter().any(|c| c == ".git") {
                let tail = comps.iter().skip_while(|c| *c != ".git").skip(1).cloned().collect::<Vec<_>>();
                if tail.first().is_some_and(|s| s == "worktrees") {
                    self.arbres_sales.get_or_insert_with(Instant::now); // arbre ajouté, retiré, commit
                }
                if tail.first().map(|s| s == "head" || s == "refs" || s == "merge_head").unwrap_or(false) {
                    self.git_dirty_at = Some(Instant::now());
                }
                if !in_tab {
                    continue;
                }
            }
            let noisy = comps.iter().any(|c| fsx::is_build_dir(c));
            if noisy && !in_tab {
                continue;
            }
            if arbres.iter().any(|a| p.starts_with(a)) {
                self.arbres_sales.get_or_insert_with(Instant::now);
                if !in_tab && !root.as_ref().is_some_and(|r| p.starts_with(r)) {
                    continue;
                }
            }
            // Fichier ignoré par git (build, cache…) : écarté avant tout accès au disque, sauf s'il
            // est dans un dossier affiché. (Règles « dossier/ » : revérifiées plus bas pour un dossier.)
            let in_repo = root.as_ref().map(|r| p.starts_with(r)).unwrap_or(false);
            let ignored_path = in_repo && gi.as_ref().map(|g| g.matched_path_or_any_parents(&p, false).is_ignore()).unwrap_or(false);
            if ignored_path && !in_tab {
                continue;
            }
            // Rafale : le dossier sera relu, inutile d'interroger le disque pour chaque fichier.
            let relu = in_tab && !in_repo && p.parent().is_some_and(|d| self.tabs.iter().all(|t| !t.montre(d) || t.a_relire));
            let exists = if relu { first != Act::Removed } else { p.exists() };
            let fin = match (exists, first) {
                (false, Act::Created) => {
                    // fichier temporaire créé puis supprimé (écriture atomique) : on ignore
                    self.apply_path(&p, None);
                    continue;
                }
                (false, _) => Act::Removed,
                (true, Act::Created) => Act::Created,
                (true, _) => Act::Modified,
            };
            let applied = if self.tabs.iter().any(|t| !t.a_relire && p.parent().is_some_and(|d| t.montre(d))) {
                self.apply_path(&p, Some(fin)).unwrap_or(fin)
            } else {
                fin
            };
            for t in self.tabs.iter_mut().filter(|t| t.a_relire && p.parent().is_some_and(|d| t.montre(d))) {
                t.marks.insert(p.clone(), Mark { at: Instant::now(), kind: fin });
            }
            self.thumbs.invalidate(&p);
            self.sysicons.invalidate(&p);
            if self.sizes.invalidate(&p) {
                self.sizes_for = None;
            }
            if in_tab && !relu && exists && p.is_dir() {
                self.dates.refresh(p.clone());
            }
            if self.preview_cache.as_ref().map(|c| c.0 == p).unwrap_or(false) {
                self.preview_cache = None;
            }
            // Ignoré par git : ni dans le flux d'activité, ni dans le statut.
            let git_ignored = ignored_path
                || (in_repo
                    && exists
                    && p.is_dir()
                    && gi.as_ref().map(|g| g.matched_path_or_any_parents(&p, true).is_ignore()).unwrap_or(false));
            if git_ignored && !in_tab {
                continue;
            }
            if in_repo && !git_ignored {
                self.git_dirty_at = Some(Instant::now());
            }
            if sel_abs.as_ref() == Some(&p) {
                self.diff_dirty = true;
            }
            if exists && !relu && p.is_dir() && applied == Act::Modified {
                continue;
            }
            if in_repo && p.file_name().map(|n| n == ".gitignore").unwrap_or(false) {
                if let Some(r) = self.repo.as_mut() {
                    let fresh = Repo::new(r.root.clone());
                    r.ignore = fresh.ignore;
                }
            }
            if (in_repo || in_tab) && !git_ignored && !self.activity_paused {
                let label = match &root {
                    Some(r) if in_repo => p.strip_prefix(r).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_default(),
                    _ => p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                };
                if let (Some(r), true) = (&root, in_repo) {
                    self.bursts.record(r, label.clone(), applied);
                    let viewing_open = self.burst_view.and_then(|id| self.bursts.get(id)).map(|b| b.open()).unwrap_or(false);
                    if viewing_open {
                        self.burst_dirty_at.get_or_insert_with(Instant::now);
                    }
                }
                if let Some(front) = self.activity.front_mut() {
                    if front.path == p && front.at.elapsed() < Duration::from_secs(4) {
                        front.count += 1;
                        front.at = Instant::now();
                        front.wall = SystemTime::now();
                        if applied == Act::Removed || front.kind != Act::Created {
                            front.kind = applied;
                        }
                        continue;
                    }
                }
                self.activity.push_front(Activity {
                    path: p.clone(),
                    label,
                    kind: applied,
                    at: Instant::now(),
                    wall: SystemTime::now(),
                    count: 1,
                });
                self.activity.truncate(300);
            }
        }
        if !self.evenements.is_empty() {
            self.ctx.request_repaint();
        }
    }

    /// Dossiers où trop de choses changent d'un coup, ou pendant qu'on les lit : à relire en entier.
    fn reperer_rafales(&mut self, neufs: &[(PathBuf, Act)]) {
        for t in &mut self.tabs {
            let n = neufs.iter().filter(|(p, _)| p.parent().is_some_and(|d| t.montre(d))).count();
            t.a_relire |= n > RAFALE.max(t.entries.len() / 50) || n > 0 && t.loading;
        }
    }

    /// Relit les dossiers des rafales, une fois celles-ci passées (au plus toutes les 300 ms).
    fn relire_rafales(&mut self) {
        for i in 0..self.tabs.len() {
            let t = &self.tabs[i];
            if !t.a_relire || t.loading {
                continue;
            }
            let attente = Duration::from_millis(300).saturating_sub(t.lu_a.elapsed());
            if attente.is_zero() && self.evenements.is_empty() {
                self.tabs[i].a_relire = false;
                self.start_load(i);
            } else {
                self.ctx.request_repaint_after(attente.max(Duration::from_millis(16)));
            }
        }
    }

    /// Le dossier affiché a-t-il disparu ? La surveillance n'en dit rien : elle s'arrête avec lui.
    fn verifier_presence(&mut self) {
        if self.presence_at.elapsed() < PRESENCE {
            return;
        }
        self.presence_at = Instant::now();
        for i in [Some(self.active), self.split_other].into_iter().flatten() {
            let t = &self.tabs[i];
            if t.error.is_none() && !t.loading && !crate::recents::is_recents(&t.path) && fsx::disque_local(&t.path) && !t.path.exists() {
                self.start_load(i);
            }
        }
    }

    fn process_loads(&mut self) {
        let mut relire: Vec<(u64, PathBuf)> = Vec::new();
        while let Ok(msg) = self.load_rx.try_recv() {
            match msg {
                LoadMsg::Dir { tab, generation, res, ms } => {
                    let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab && t.generation == generation) else { continue };
                    t.loading = false;
                    t.lu_a = Instant::now();
                    t.load_ms = ms;
                    match res {
                        Ok(mut v) => {
                            // Actualiser : les dossiers dépliés restent en place, relus juste après
                            v.extend(t.entries.drain(..).filter(|e| e.niveau > 0));
                            *t.entries = v;
                            t.error = None;
                            relire.extend(t.deplies.iter().map(|d| (tab, d.clone())));
                        }
                        // (un fichier, pas un dossier : chemin réseau ouvert sans le vérifier)
                        Err(e) if e.raw_os_error() == Some(267) && t.path.is_file() => {
                            let p = t.path.clone();
                            t.error = Some(String::new());
                            self.actions.extend([Action::Back, Action::Open(p)]);
                        }
                        Err(e) => {
                            t.entries.clear();
                            t.deplies.clear();
                            t.error = Some(crate::copie::raison(&e));
                        }
                    }
                    let keep: HashSet<PathBuf> = t.entries.iter().map(|e| e.path.clone()).collect();
                    t.selected.retain(|p| keep.contains(p));
                    t.view_dirty = true;
                    if let Some(f) = t.focus_after_load.take() {
                        let f = t.entries.iter().find(|e| same_path(&e.path, &f)).map_or(f, |e| e.path.clone());
                        if t.revealed.as_ref().is_some_and(|r| same_path(&r.0, &f)) {
                            t.revealed = Some((f.clone(), Instant::now())); // surligné à l'affichage
                        }
                        *t.selected = [f.clone()].into_iter().collect();
                        t.cursor = Some(f.clone());
                        t.anchor = Some(f);
                        t.scroll_to = None; // recalculé après le tri
                        t.focus_after_load = Some(PathBuf::new()); // marqueur : défiler vers le curseur
                    }
                }
                LoadMsg::Search { tab, generation, batch, done } => {
                    let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) else { continue };
                    let Some(s) = t.search.as_mut().filter(|s| s.generation == generation) else { continue };
                    s.results.extend(batch);
                    if done {
                        s.running = false;
                    }
                    t.view_dirty = true;
                }
                LoadMsg::Enfants { tab, parent, res } => {
                    let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab && t.deplies.contains(&parent)) else { continue };
                    match res {
                        Ok(mut v) => {
                            for e in &mut v {
                                e.niveau = t.niveau(&e.path);
                            }
                            t.entries.retain(|e| e.path.parent() != Some(parent.as_path()));
                            v.iter().filter(|e| e.is_dir).for_each(|e| self.dates.refresh(e.path.clone()));
                            t.entries.extend(v);
                            t.view_dirty = true;
                        }
                        Err(e) => {
                            t.replier(&parent);
                            if parent.exists() {
                                self.toast(e, true);
                            }
                        }
                    }
                }
            }
        }
        for (tab, d) in relire {
            self.lire_enfants(tab, d);
        }
    }

    /// Lit le contenu d'un dossier déplié, sur un thread.
    fn lire_enfants(&self, tab: u64, parent: PathBuf) {
        let (tx, ctx) = (self.load_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let res = fsx::list_dir(&parent).map_err(|e| crate::copie::raison(&e));
            let _ = tx.send(LoadMsg::Enfants { tab, parent, res });
            ctx.request_repaint();
        });
    }

    /// Arbres de travail du dépôt : relus quand l'un d'eux change (au plus toutes les 2 s).
    fn tick_arbres(&mut self) {
        let Some(r) = self.repo.as_mut().filter(|_| self.s.dev) else { return };
        let attente = self.arbres_sales.map(|t| Duration::from_secs(2).saturating_sub(t.elapsed()));
        if r.arbres.is_none() || attente.is_some_and(|d| d.is_zero()) {
            self.arbres_sales = None;
            r.arbres.get_or_insert_default();
            self.git.send(git::Req::Arbres(r.root.clone()));
        } else if let Some(d) = attente {
            self.ctx.request_repaint_after(d);
        }
    }

    fn process_ops(&mut self) {
        while let Ok(ev) = self.ops.rx.try_recv() {
            match ev {
                OpEvent::Progress { label, avance } => {
                    self.debit.noter(&avance);
                    self.progress = Some((label, avance));
                }
                OpEvent::Finished(f) => {
                    let crate::ops::Fini { label, errors, touched, undo, reste, sens, moved, mut blocage, question } = *f;
                    self.progress = None;
                    self.debit = Default::default();
                    self.ops_finies += 1;
                    if let Some(t) = question {
                        self.conflits.push_back((t, self.ops_finies));
                        continue;
                    }
                    self.fin_du_couper();
                    self.follow_moves(&moved);
                    if let Some(d) = self.doublons.as_mut() {
                        d.retirer(&touched.iter().filter(|p| !p.exists()).collect());
                    }
                    for p in &touched {
                        self.apply_path(p, None);
                        self.sizes.invalidate(p);
                    }
                    // (un travail neuf : plus rien à rétablir)
                    if sens == Sens::Neuf && (undo.is_some() || !touched.is_empty()) {
                        self.refaire.clear();
                    }
                    if let Some(u) = undo {
                        self.empiler(u, if sens == Sens::Annule { Sens::Annule } else { Sens::Refait });
                    }
                    match (reste, &mut blocage) {
                        // (arrêtée en route : reprise par « Réessayer », sinon remise dans sa pile)
                        (Some(u), Some(b)) => b.annuler = Some((u, sens)),
                        (Some(u), None) => self.rendre(u, sens),
                        _ => {}
                    }
                    self.sizes_for = None; // recalculer les tailles affichées
                    if blocage.is_some() {
                        self.laisser_blocage();
                        self.blocage = blocage;
                    }
                    if errors.is_empty() {
                        self.toast(tr!("{label} : fait", label = label), false);
                    } else {
                        self.toast(tr!("{label} : {erreurs}", label = label, erreurs = errors.join(" · ")), true);
                    }
                    if self.repo.is_some() {
                        self.git_dirty_at = Some(Instant::now());
                    }
                }
            }
        }
    }

    /// Fichiers coupés puis collés : ceux qui sont partis quittent le presse-papiers, les autres y
    /// restent, prêts à être recollés.
    fn fin_du_couper(&mut self) {
        let Some((fichiers, _)) = self.coupe.take_if(|c| c.1 == self.ops_finies) else { return };
        if winx::get_files().is_none_or(|(f, cut)| !cut || f != fichiers) {
            return; // (remplacé entre-temps)
        }
        let restent: Vec<PathBuf> = fichiers.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect();
        if restent.is_empty() {
            winx::vider();
        } else if restent.len() < fichiers.len() {
            winx::set_files(&restent, true);
        }
    }

    /// De quoi revenir sur ce qui vient de finir : Ctrl+Y après une annulation, Ctrl+Z sinon (un
    /// travail neuf fait oublier ce qu'on pouvait rétablir).
    fn empiler(&mut self, u: Undo, sens: Sens) {
        if sens == Sens::Neuf {
            self.refaire.clear();
        }
        let pile = if sens == Sens::Annule { &mut self.refaire } else { &mut self.undo };
        pile.push(u);
        if pile.len() > 100 {
            pile.remove(0);
        }
    }

    /// Ctrl+Z ou Ctrl+Y qui n'est pas allé au bout : revient dans la pile d'où il sort.
    fn rendre(&mut self, u: Undo, sens: Sens) {
        self.empiler(u, if sens == Sens::Refait { Sens::Annule } else { Sens::Refait });
    }

    /// Question « Fichier utilisé » fermée sans réessayer.
    pub fn laisser_blocage(&mut self) {
        if let Some((u, sens)) = self.blocage.take().and_then(|b| b.annuler) {
            self.rendre(u, sens);
        }
    }

    /// Noms déjà pris : réponse à la première question en attente (`None` : ne rien faire).
    pub fn repondre_conflit(&mut self, choix: Option<Conflit>) {
        let Some((t, fin)) = self.conflits.pop_front() else { return };
        let coupe = self.coupe.as_ref().is_some_and(|c| c.1 == fin);
        let Some(choix) = choix else {
            if coupe {
                self.coupe = None; // (reste dans le presse-papiers)
            }
            return;
        };
        self.ops.submit(match choix {
            Conflit::Deux => t.op(),
            Conflit::Remplacer => t.fusion(false),
            Conflit::Ignorer => t.fusion(true),
        });
        if let (Some(c), true) = (&mut self.coupe, coupe) {
            c.1 = self.ops.derniere();
        }
    }

    /// Copie ou déplacement demandé à la main : une question si des noms sont déjà pris là-bas.
    fn transferer(&mut self, srcs: Vec<PathBuf>, dst: PathBuf, deplacer: bool) {
        self.ops.submit(Op::Verifier(Transfert { srcs, dst, deplacer }));
    }

    /// Fermer la fenêtre couperait-il quelque chose ? (`derniere` : Files s'arrête avec elle)
    pub fn travaille(&self, derniere: bool) -> bool {
        self.ops.occupe() || derniere && crate::occupe::a_finir()
    }

    fn process_git(&mut self) {
        // Détection du dépôt quand le dossier actif change
        let cur = self.tab().path.clone();
        if self.repo_for.as_ref() != Some(&cur) {
            self.repo_for = Some(cur.clone());
            let inside = self.repo.as_ref().map(|r| cur.starts_with(&r.root)).unwrap_or(false);
            if !inside {
                self.git.send(git::Req::Detect(cur));
            }
        }
        if let Some(t) = self.git_dirty_at {
            if t.elapsed() > Duration::from_millis(300) {
                self.git_dirty_at = None;
                if let Some(r) = &self.repo {
                    self.git.send(git::Req::Status(r.root.clone()));
                }
            }
        }
        if self.diff_dirty {
            self.diff_dirty = false;
            self.request_diff();
        }
        while let Ok(resp) = self.git.rx.try_recv() {
            match resp {
                git::Resp::Detected { path, root } => {
                    if Some(&path) != self.repo_for.as_ref() {
                        continue;
                    }
                    match root {
                        Some(root) => {
                            if self.repo.as_ref().map(|r| r.root != root).unwrap_or(true) {
                                self.repo = Some(Repo::new(root.clone()));
                                self.git.send(git::Req::Status(root));
                            }
                        }
                        None => self.repo = None,
                    }
                }
                git::Resp::Arbres { root, arbres } => {
                    if let Some(r) = self.repo.as_mut().filter(|r| r.root == root) {
                        r.arbres = Some(arbres);
                    }
                }
                git::Resp::Status { root, branch, ahead, changes } => {
                    let Some(r) = self.repo.as_mut().filter(|r| r.root == root) else { continue };
                    r.branch = branch;
                    r.ahead = ahead;
                    r.by_path = changes
                        .iter()
                        .map(|c| (root.join(c.rel.replace('/', "\\")), c.kind))
                        .collect();
                    let rels: HashSet<String> = changes.iter().map(|c| c.rel.clone()).collect();
                    r.excluded.retain(|e| rels.contains(e));
                    r.changes = changes;
                    r.loaded = true;
                    if r.selected.as_ref().map(|s| !rels.contains(s)).unwrap_or(false) {
                        r.selected = None;
                        r.diff.clear();
                        r.diff_for = None;
                    }
                    if r.selected.is_none() {
                        if let Some(first) = r.changes.first() {
                            r.selected = Some(first.rel.clone());
                        }
                    }
                    self.diff_dirty = true;
                }
                git::Resp::Diff { rel, lines } => {
                    if let Some(r) = self.repo.as_mut() {
                        if r.selected.as_ref() == Some(&rel) {
                            r.diff = lines;
                            r.diff_for = Some(rel);
                        }
                    }
                }
                git::Resp::Snapshot { root, why, res } => {
                    let w = if why == 0 { crate::bursts::SnapWhy::Base } else { crate::bursts::SnapWhy::Close(why) };
                    if let Some(q) = self.bursts.on_snapshot(&root, w, res) {
                        self.git.send(git::Req::Snapshot { root: q.root, base: q.base, files: q.files, why: 0 });
                    }
                    if why != 0 && self.burst_view == Some(why) {
                        self.request_burst_diff(why);
                    }
                }
                git::Resp::BurstDiff { id, lines, plus, minus } => {
                    if self.burst_view == Some(id) {
                        self.burst_diff = Some((id, lines, plus, minus));
                    }
                }
                git::Resp::BurstRestored { root, id, redo, res } => {
                    let n = self.bursts.get(id).map(|b| b.restorable().len()).unwrap_or(0);
                    if let Some(b) = self.bursts.get_mut(id) {
                        b.busy = false;
                    }
                    match res {
                        Ok(r) => {
                            let kept = r.kept;
                            if let Some(b) = self.bursts.get_mut(id) {
                                b.undo = if redo { None } else { Some(r.undo) };
                            }
                            self.bursts.add_raw(&root, r.raw);
                            self.bursts.set_snapshot(&root, r.post);
                            self.bursts.enregistrer();
                            let mut msg = if redo { tr!("Passe rétablie ({n} fichier)|Passe rétablie ({n} fichiers)", n = n) } else { tr!("Passe annulée : {n} fichier remis comme avant|Passe annulée : {n} fichiers remis comme avant", n = n) };
                            if kept > 0 {
                                msg = tr!("{debut} ; {n} laissé tel quel (état d’avant inconnu)|{debut} ; {n} laissés tels quels (état d’avant inconnu)", debut = msg, n = kept);
                            }
                            self.toast(msg, false);
                        }
                        Err(e) => {
                            // État du disque incertain : nouvel instantané de base.
                            self.toast(tr!("Restauration de la passe impossible : {e}", e = e), true);
                            self.git.send(git::Req::Snapshot { root: root.clone(), base: None, files: vec![], why: 0 });
                        }
                    }
                    self.git.send(git::Req::Status(root));
                }
                git::Resp::Done { what, ok, msg, root } => {
                    if let Some(r) = self.repo.as_mut() {
                        r.busy = None;
                        if what == "Commit" && ok {
                            r.msg.clear();
                        }
                        let text = if msg.is_empty() { tr!("{what} : OK", what = what) } else { tr!("{what} : {msg}", what = what, msg = msg) };
                        r.last = Some((text.clone(), ok));
                    }
                    if what == "git init" {
                        self.repo_for = None;
                        self.repo = None;
                    }
                    self.toast(if ok { tr!("{what} réussi", what = what) } else { tr!("{what} : {msg}", what = what, msg = msg) }, !ok);
                    self.git.send(git::Req::Status(root));
                }
            }
        }
    }

    /// Conversions proposées pour une extension : d'après le lecteur s'il sait répondre à
    /// `--formats` (une demande par extension et par session, sur un thread), sinon la liste
    /// interne. Pendant la demande, la liste interne s'affiche ; le menu se met à jour à l'arrivée.
    pub fn convert_targets(&mut self, ext: &str) -> Vec<crate::viewer::Target> {
        let Some(exe) = self.viewer.clone() else { return vec![] };
        let fallback = || crate::viewer::fallback_targets(ext);
        match self.viewer_formats {
            None => {
                // Capacité pas encore connue : on la lit (une fois) et on se sert du repli.
                self.viewer_formats = Some(false);
                let (tx, ctx) = (self.formats_tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    #[cfg(windows)]
                    let ok = crate::viewer::cli_caps(&exe).map(|c| c.split_whitespace().any(|w| w == "formats")).unwrap_or(false);
                    #[cfg(not(windows))]
                    let ok = false;
                    let _ = tx.send((String::new(), ok.then(Vec::new)));
                    ctx.request_repaint();
                });
                fallback()
            }
            Some(false) => fallback(),
            Some(true) => match self.formats.get(ext) {
                Some(Some(t)) if !t.is_empty() => t.clone(),
                Some(Some(_)) => vec![], // le lecteur ne convertit pas ce type
                Some(None) => fallback(),
                None => {
                    self.formats.insert(ext.to_string(), None);
                    let (tx, ctx, e) = (self.formats_tx.clone(), self.ctx.clone(), ext.to_string());
                    std::thread::spawn(move || {
                        let t = crate::viewer::query_formats(&exe, &e);
                        let _ = tx.send((e, t));
                        ctx.request_repaint();
                    });
                    fallback()
                }
            },
        }
    }

    /// Relit les disques (espace libre) sur un thread.
    pub fn refresh_drives(&mut self) {
        if self.drives_busy {
            return;
        }
        self.drives_busy = true;
        let (tx, ctx) = (self.drives_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(fsx::drives());
            ctx.request_repaint();
        });
    }

    /// Début d'un fichier texte pour l'aperçu : depuis le cache, sinon lu sur un thread (`None`
    /// en attendant ; l'interface se redessine à l'arrivée).
    pub fn text_preview(&mut self, path: &Path, modified: Option<SystemTime>) -> Option<Arc<str>> {
        if crate::coffre::est_coffre(path) {
            return None; // jamais d'aperçu d'un coffre
        }
        if let Some((p, m, t)) = &self.preview_cache {
            if p == path && *m == modified {
                return t.clone();
            }
        }
        let key = (path.to_path_buf(), modified);
        if self.preview_pending.as_ref() != Some(&key) {
            self.preview_pending = Some(key);
            let (tx, ctx, p) = (self.preview_tx.clone(), self.ctx.clone(), path.to_path_buf());
            std::thread::spawn(move || {
                let t = fsx::read_text_preview(&p, 64 * 1024).map(Arc::from);
                let _ = tx.send((p, modified, t));
                ctx.request_repaint();
            });
        }
        None
    }

    /// Largeur × hauteur d'une image (en-tête lu sur un thread ; `None` en attendant ou si le
    /// format n'est pas lisible).
    pub fn image_dims(&mut self, path: &Path, modified: Option<SystemTime>) -> Option<(u32, u32)> {
        let key = (path.to_path_buf(), modified);
        if let Ok(d) = self.dims.lock() {
            if d.0 == key.0 && d.1 == key.1 {
                return d.2;
            }
        }
        // une seule lecture en cours : à son retour, l'image suivante redemande la sélection
        // du moment (la dernière gagne, les sélections intermédiaires sont sautées)
        use std::sync::atomic::Ordering;
        if !self.dims_en_cours.swap(true, Ordering::AcqRel) {
            let (slot, busy, ctx) = (self.dims.clone(), self.dims_en_cours.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let d = image::image_dimensions(&key.0).ok();
                if let Ok(mut s) = slot.lock() {
                    *s = (key.0, key.1, d);
                }
                busy.store(false, Ordering::Release);
                ctx.request_repaint();
            });
        }
        None
    }

    /// Demande le diff cumulé d'une passe (avant → après, ou avant → disque si elle est en cours).
    pub fn request_burst_diff(&mut self, id: u64) {
        let Some(b) = self.bursts.get(id) else { return };
        let Some(before) = b.before.clone() else {
            self.burst_diff = Some((id, vec![], 0, 0));
            return;
        };
        let req = git::Req::BurstDiff { root: b.root.clone(), id, before, after: b.after.clone(), files: b.files.keys().cloned().collect() };
        self.git.send(req);
    }

    fn tick_bursts(&mut self) {
        // Instantané de base seulement en vue Dev (les passes n'y sont enregistrées que là) :
        // ouvrir un dépôt en vue Bureau n'écrit rien dans son .git.
        if self.s.dev {
            self.bursts.relire();
            if let Some(root) = self.repo.as_ref().map(|r| r.root.clone()) {
                if let Some(q) = self.bursts.watch_repo(&root) {
                    self.git.send(git::Req::Snapshot { root: q.root, base: q.base, files: q.files, why: 0 });
                }
            }
        }
        for q in self.bursts.tick() {
            let why = match q.why {
                crate::bursts::SnapWhy::Close(id) => id,
                crate::bursts::SnapWhy::Base => 0,
            };
            self.git.send(git::Req::Snapshot { root: q.root, base: q.base, files: q.files, why });
        }
        if let Some(d) = self.bursts.next_close_in() {
            self.ctx.request_repaint_after(d + Duration::from_millis(50));
        }
        if let Some(t) = self.burst_dirty_at {
            if t.elapsed() > Duration::from_millis(500) {
                self.burst_dirty_at = None;
                if let Some(id) = self.burst_view {
                    self.request_burst_diff(id);
                }
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(520));
            }
        }
    }

    fn request_diff(&mut self) {
        if let Some(r) = &self.repo {
            if let Some(sel) = &r.selected {
                let untracked = r.changes.iter().any(|c| &c.rel == sel && c.kind == git::Kind::Untracked);
                self.git.send(git::Req::Diff { root: r.root.clone(), rel: sel.clone(), untracked });
            }
        }
    }

    fn start_search(&mut self) {
        let tab = self.tab_mut();
        if let Some(s) = tab.search.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
        let filtre = Arc::new(Filtre::lire(&tab.filter));
        tab.view_dirty = true;
        if !tab.recursive || filtre.vide() {
            return;
        }
        // (un numéro par recherche : les derniers résultats de la précédente sont encore en route)
        self.recherches += 1;
        let generation = self.recherches;
        let tab = self.tab_mut();
        let cancel = Arc::new(AtomicBool::new(false));
        tab.search = Some(Search { generation, results: vec![], running: true, cancel: cancel.clone() });
        let (id, root) = (tab.id, tab.path.clone());
        let tx = self.load_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            // Parcours parallèle (celui de ripgrep) qui respecte .gitignore, .git/info/exclude
            // et .ignore dans les dépôts git ; ailleurs, seuls les dossiers « bruyants » sont sautés.
            let (etx, erx) = unbounded::<Entry>();
            let found = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let walker = ignore::WalkBuilder::new(&root)
                .hidden(false)
                .git_ignore(true)
                .git_exclude(true)
                .git_global(false)
                .require_git(true)
                .follow_links(false)
                .threads(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8).min(12))
                .filter_entry(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    !(e.depth() > 0 && e.file_type().map(|t| t.is_dir()).unwrap_or(false) && (n == ".git" || fsx::is_build_dir(&n)))
                })
                .build_parallel();
            let collector = {
                let (tx, ctx, root) = (tx.clone(), ctx.clone(), root.clone());
                std::thread::spawn(move || {
                    let mut batch = Vec::new();
                    let mut last = Instant::now();
                    loop {
                        match erx.recv_timeout(Duration::from_millis(100)) {
                            Ok(mut e) => {
                                e.display = e.path.strip_prefix(&root).ok().map(|r| r.to_string_lossy().into_owned());
                                batch.push(e);
                            }
                            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                            Err(_) => break,
                        }
                        if !batch.is_empty() && (batch.len() > 300 || last.elapsed() > Duration::from_millis(120)) {
                            let _ = tx.send(LoadMsg::Search { tab: id, generation, batch: std::mem::take(&mut batch), done: false });
                            ctx.request_repaint();
                            last = Instant::now();
                        }
                    }
                    let _ = tx.send(LoadMsg::Search { tab: id, generation, batch, done: true });
                    ctx.request_repaint();
                })
            };
            walker.run(|| {
                let (etx, cancel, found, filtre) = (etx.clone(), cancel.clone(), found.clone(), filtre.clone());
                Box::new(move |res| {
                    use ignore::WalkState;
                    if cancel.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) > 20_000 {
                        return WalkState::Quit;
                    }
                    let Ok(de) = res else { return WalkState::Continue };
                    if de.depth() == 0 {
                        return WalkState::Continue;
                    }
                    let nom = de.file_name().to_string_lossy().to_lowercase();
                    let dossier = de.file_type().is_some_and(|t| t.is_dir());
                    if nom.contains(&filtre.texte) && filtre.nom_convient(&nom, dossier) {
                        if let Ok(meta) = de.metadata() {
                            let el = Element { nom: &nom, dossier, taille: (!dossier).then(|| meta.len()), date: meta.modified().ok().map(crate::filtre::secondes) };
                            if filtre.convient(&el) {
                                found.fetch_add(1, Ordering::Relaxed);
                                let _ = etx.send(Entry::from_meta(de.path().to_path_buf(), &meta));
                            }
                        }
                    }
                    WalkState::Continue
                })
            });
            drop(etx);
            let _ = collector.join();
        });
    }

    /// Listes à jour même si rien n'a été dessiné depuis (fenêtre réduite) : pour l'API.
    pub fn rattraper(&mut self) {
        self.process_loads();
        for i in 0..self.tabs.len() {
            self.recompute_view(i);
        }
    }

    /// Appelé à chaque image, avant le dessin.
    pub fn tick(&mut self) {
        if std::mem::take(&mut self.barre_rouge) {
            winx::BarreTaches::effacer(self.hwnd);
        }
        // (recherche quotidienne : la première fenêtre ; les autres seulement dans Apparence)
        if (self.principale || self.apparence_ouverte) && self.maj.debut(&self.ctx) {
            self.s.maj = self.maj.reglages.clone();
            self.saver.touch();
        }
        if self.maj.terminee() {
            // La nouvelle version tourne : on se ferme, après la copie en cours s'il y en a une.
            if crate::occupe::en_cours() {
                self.ctx.request_repaint_after(Duration::from_secs(1));
            } else {
                self.quitter = true;
            }
        }
        self.refresh_filter_candidates();
        // Le lecteur n'a pas répondu à un aperçu rapide : aperçu intégré, sans message d'erreur.
        while let Ok(p) = self.preview_fallback_rx.try_recv() {
            self.fullview = Some(p);
        }
        while let Ok(req) = self.inbox_rx.try_recv() {
            // (un disque peut arriver en « C:" » depuis une ancienne inscription du registre)
            let p = fsx::chemin_saisi(&req);
            self.bring_front = true;
            // Un fichier (« Afficher dans le dossier » via le Shell, ou passé à une 2ᵉ instance) :
            // son dossier, dans l'onglet actif s'il le montre déjà, sinon dans un nouvel onglet.
            if p.is_file() {
                if let Some(parent) = p.parent().filter(|d| !same_path(d, &self.tab().path)) {
                    let i = self.add_tab(parent.to_path_buf());
                    self.active = i;
                }
                self.apply(Action::ShowInFolder(p));
                #[cfg(windows)]
                crate::shellwin::banc_log(&format!("sélection {} {:?}", self.tab().path.display(), *self.tab().selected));
                continue;
            }
            #[cfg(windows)]
            crate::shellwin::banc_log(&format!("dossier {}", p.display()));
            let p = if p.is_dir() { p } else { dirs::home_dir().unwrap_or_else(|| PathBuf::from("C:\\")) };
            let i = self.add_tab(p);
            self.active = i;
        }
        self.thumbs.poll(&self.ctx);
        self.sysicons.poll(&self.ctx);
        self.process_loads();
        self.verifier_presence();
        self.process_watch();
        self.relire_rafales();
        self.process_ops();
        self.process_git();
        self.tick_settings();
        self.tick_bursts();
        self.tick_arbres();
        self.tick_recents();
        self.tick_sync();
        self.tick_share();
        self.coffre_tick();
        self.sync_watches();
        while let Ok(d) = self.drives_rx.try_recv() {
            let nouveau = d.iter().any(|x| !self.drives.iter().any(|y| y.root == x.root));
            self.drives = d;
            // Disque revenu : ses onglets se rouvrent.
            for i in (0..self.tabs.len()).filter(|_| nouveau) {
                if self.tabs[i].error.is_some() && !self.tabs[i].loading {
                    self.start_load(i);
                }
            }
            self.drives_busy = false;
        }
        if self.drives_at.elapsed() > Duration::from_secs(10) {
            self.drives_at = Instant::now();
            self.refresh_drives();
        }
        while let Ok((ext, t)) = self.formats_rx.try_recv() {
            if ext.is_empty() {
                self.viewer_formats = Some(t.is_some()); // réponse sur la capacité
            } else {
                self.formats.insert(ext, Some(t.unwrap_or_default()));
            }
        }
        while let Ok((p, m, text)) = self.preview_rx.try_recv() {
            if self.preview_pending.as_ref() == Some(&(p.clone(), m)) {
                self.preview_pending = None;
            }
            self.preview_cache = Some((p, m, text));
        }
        // Taille des dossiers du dossier affiché (en arrière-plan) ; la carte de l'espace en a besoin aussi.
        if self.s.folder_sizes || (self.s.space_map && !self.s.dev) {
            if self.sizes.poll() {
                for i in 0..self.tabs.len() {
                    if self.sort_for(&self.tabs[i].path).0 == Sort::Size || self.tabs[i].filter.contains(':') {
                        self.tabs[i].view_dirty = true;
                    }
                }
            }
            let t = self.tab();
            let key = (t.id, t.path.clone(), t.entries.len());
            if !t.loading && self.sizes_for.as_ref() != Some(&key) {
                let dirs: Vec<PathBuf> = t.entries.iter().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
                self.sizes.focus(dirs);
                self.sizes_for = Some(key);
            }
        }
        // Date des dossiers = contenu le plus récent (en arrière-plan, à chaque visite).
        if self.dates.poll() {
            for i in 0..self.tabs.len() {
                if self.sort_for(&self.tabs[i].path).0 == Sort::Modified || self.tabs[i].filter.contains(':') {
                    self.tabs[i].view_dirty = true;
                }
            }
        }
        // (à chaque chargement ou F5 ; les changements d'un sous-dossier passent par `refresh`)
        let t = self.tab();
        let key = (t.id, t.path.clone(), t.generation);
        if !t.loading && self.dates_for.as_ref() != Some(&key) {
            let dirs: Vec<PathBuf> = t.entries.iter().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
            self.dates.focus(dirs);
            self.dates_for = Some(key);
        }
        for i in 0..self.tabs.len() {
            self.recompute_view(i);
            let t = &mut self.tabs[i];
            if t.focus_after_load.as_ref().map(|p| p.as_os_str().is_empty()).unwrap_or(false) {
                t.focus_after_load = None;
                if let Some(c) = t.cursor.clone() {
                    t.scroll_to = t.view_index_of(&c);
                }
            }
            t.marks.retain(|_, m| m.at.elapsed().as_secs_f32() < MARK_SECS + 1.0);
        }
        if let Some((_, at, _)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            }
        }
        // Rafraîchir les « il y a N s » et l'estompage des surlignages
        let live = self.tabs.iter().any(|t| !t.marks.is_empty() || t.revealed.as_ref().is_some_and(|r| r.1.elapsed().as_secs() < 5));
        if live || self.toast.is_some() || self.progress.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(120));
        } else if self.s.dev {
            // « il y a N s » : chaque seconde pendant la 1re minute, puis toutes les 30 s pendant une
            // heure, puis plus rien (pas de redessin sans fin au repos).
            match self.activity.front().map(|a| a.at.elapsed()) {
                Some(e) if e < Duration::from_secs(60) => self.ctx.request_repaint_after(Duration::from_secs(1)),
                Some(e) if e < Duration::from_secs(3600) => self.ctx.request_repaint_after(Duration::from_secs(30)),
                _ => {}
            }
        }
        // Fichiers déposés depuis une autre appli : comme Windows, Maj = déplacer, Ctrl = copier, sinon
        // déplacer sur le même disque et copier ailleurs (issue #1).
        // (fenêtre « Apparence » ouverte : le dépôt d'une image règle le fond, voir Habillage::reglages)
        let dropped: Vec<PathBuf> = if self.apparence_ouverte {
            Vec::new()
        } else {
            self.ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect())
        };
        // (on ignore ce qui vient du dossier courant : c'est un glisser-sortir revenu dans la fenêtre)
        let dst = self.tab().path.clone();
        let dropped: Vec<PathBuf> = dropped.into_iter().filter(|p| p.parent() != Some(dst.as_path())).collect();
        if !dropped.is_empty() {
            let mv = drop_moves(&dropped, &dst, winx::key_down(0x10), winx::key_down(0x11));
            #[cfg(windows)]
            crate::shellwin::banc_log(&format!("dépôt reçu {dropped:?} → {}", if mv { "déplacer" } else { "copier" }));
            self.transferer(dropped, dst, mv);
        }
        // Glisser hors de la fenêtre : on passe la main au glisser-déposer de Windows.
        if let Some(payload) = egui::DragAndDrop::payload::<DragPaths>(&self.ctx) {
            let outside = self.ctx.input(|i| {
                let r = i.viewport_rect().shrink(2.0);
                i.pointer.primary_down() && i.pointer.latest_pos().map(|p| !r.contains(p)).unwrap_or(false)
            });
            // au-dessus d'une autre fenêtre posée sur celle-ci (une 2ᵉ fenêtre de Files) : dehors aussi
            if outside || !socle::testmode::enabled() && self.ctx.input(|i| i.pointer.primary_down()) && winx::souris_ailleurs(self.hwnd) {
                self.drag_out = Some(payload.0.clone());
                egui::DragAndDrop::clear_payload(&self.ctx);
            }
        }
    }

    pub fn handle_keys(&mut self) {
        let ctx = self.ctx.clone();
        // Fenêtres modales : elles gèrent leurs propres touches.
        if self.goto.is_some() || self.batch.is_some() || self.palette.is_open() || self.show_help || self.saisie_raccourci() {
            return;
        }
        // Question posée : elle a le clavier (voir `ui::question`), rien n'agit derrière elle.
        if self.question_posee() {
            return;
        }
        // Vue « Doublons » : les raccourcis agiraient sur la liste qu'elle cache (Suppr…).
        if self.doublons_visibles() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.doublons_cacher();
            }
            return;
        }
        // Ctrl+1 / Ctrl+2 : liste / grille, par la touche physique (marche aussi en AZERTY).
        if !ctx.egui_wants_keyboard_input() {
            match socle::keys::consume_ctrl_digit(&ctx) {
                Some(1) => self.choisir_vue(false),
                Some(2) => self.choisir_vue(true),
                Some(3) => self.s.space_map = true,
                _ => {}
            }
        }
        if let Some(cur) = self.fullview.clone() {
            use egui::{Key, Modifiers as M};
            let (close, step) = ctx.input_mut(|i| {
                let close = i.consume_key(M::NONE, Key::Escape) || i.consume_key(M::NONE, Key::Space);
                let step = if i.consume_key(M::NONE, Key::ArrowRight) || i.consume_key(M::NONE, Key::ArrowDown) {
                    1
                } else if i.consume_key(M::NONE, Key::ArrowLeft) || i.consume_key(M::NONE, Key::ArrowUp) {
                    -1
                } else {
                    0
                };
                (close, step)
            });
            if close {
                self.fullview = None;
            } else if step != 0 {
                let t = self.tab();
                if let Some(idx) = t.view_index_of(&cur) {
                    let n = t.view.len() as isize;
                    let next = ((idx as isize + step).rem_euclid(n)) as usize;
                    if let Some(e) = t.entry(next) {
                        let p = e.path.clone();
                        self.fullview = Some(p.clone());
                        self.apply(Action::Select { path: p, ctrl: false, shift: false });
                    }
                }
            }
            return;
        }
        let typing = ctx.egui_wants_keyboard_input() || self.tab().renaming.is_some();
        let mut acts = Vec::new();
        let mut paste_now = false;
        // Ctrl+V même quand le presse-papiers ne contient pas de texte (fichiers copiés dans l'Explorateur)
        #[cfg(windows)]
        {
            let focused = ctx.input(|i| i.focused);
            let down = focused && winx::key_down(0x11) && winx::key_down(0x56);
            if down && !self.v_was_down && !typing {
                paste_now = true;
            }
            self.v_was_down = down;
        }
        let tab_count = self.tabs.len();
        let (grille, mut vue) = (self.grille(), None);
        let mut focus_search = false;
        let grid_cols = ctx.data(|d| d.get_temp::<usize>(egui::Id::new("grid_cols"))).unwrap_or(1).max(1);
        ctx.input_mut(|i| {
            use egui::{Key, Modifiers as M};
            // Événements sémantiques du presse-papiers
            let mut copy = None;
            for ev in &i.events {
                match ev {
                    egui::Event::Copy if !typing => copy = Some(false),
                    egui::Event::Cut if !typing => {
                        if i.modifiers.shift && !i.modifiers.command {
                            acts.push(Action::AskDelete); // Maj+Suppr
                        } else {
                            copy = Some(true)
                        }
                    }
                    egui::Event::Text(t) if !typing && !i.modifiers.command && !t.trim().is_empty() => {
                        let (buf, at) = &mut self.typeahead;
                        if at.elapsed() > Duration::from_millis(900) {
                            buf.clear();
                        }
                        buf.push_str(&t.to_lowercase());
                        *at = Instant::now();
                    }
                    _ => {}
                }
            }
            if let Some(cut) = copy {
                if i.modifiers.shift && !cut {
                    acts.push(Action::CopyPath);
                } else {
                    acts.push(Action::Copy(cut));
                }
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::T) {
                acts.push(Action::ReopenTab);
            }
            if i.consume_key(M::COMMAND, Key::T) {
                acts.push(Action::NewTab(PathBuf::new()));
            }
            if self.s.plusieurs_fenetres && i.consume_key(M::COMMAND, Key::N) {
                acts.push(Action::NewWindow(PathBuf::new()));
            }
            if i.consume_key(M::COMMAND, Key::W) {
                acts.push(Action::CloseTab(usize::MAX));
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::Tab) {
                acts.push(Action::ActivateTab((self.active + tab_count - 1) % tab_count));
            }
            if i.consume_key(M::COMMAND, Key::Tab) {
                acts.push(Action::ActivateTab((self.active + 1) % tab_count));
            }
            // Liste / grille : Ctrl+Maj+L / Ctrl+Maj+G (tous claviers), Ctrl+1 / Ctrl+2 (QWERTY).
            if i.consume_key(M::COMMAND | M::SHIFT, Key::L) {
                vue = Some(false);
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::G) {
                vue = Some(true);
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::M) {
                self.s.space_map = true;
            }
            if i.consume_key(M::COMMAND, Key::L) {
                let p = self.tabs[self.active].path.to_string_lossy().into_owned();
                self.tabs[self.active].address = Some(p);
            }
            // (Ctrl+K = palette de commandes, F1 = aide : gérés par le socle dans draw())
            if i.consume_key(M::COMMAND, Key::F) {
                focus_search = true;
            }
            if i.consume_key(M::NONE, Key::F5) {
                acts.push(Action::Refresh);
            }
            if i.consume_key(M::COMMAND, Key::P) {
                acts.push(Action::OpenGoto);
            }
            if i.consume_key(M::NONE, Key::F3) {
                acts.push(Action::ToggleSplit);
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::N) {
                acts.push(Action::NewFolder);
            }
            if i.consume_key(M::COMMAND, Key::H) {
                self.s.show_hidden = !self.s.show_hidden;
                for t in &mut self.tabs {
                    t.view_dirty = true;
                }
            }
            if i.consume_key(M::COMMAND | M::SHIFT, Key::D) {
                self.s.dev = !self.s.dev;
            }
            if i.consume_key(M::ALT, Key::ArrowLeft) || i.pointer.button_pressed(egui::PointerButton::Extra1) {
                acts.push(Action::Back);
            }
            if i.consume_key(M::ALT, Key::ArrowRight) || i.pointer.button_pressed(egui::PointerButton::Extra2) {
                acts.push(Action::Forward);
            }
            if i.consume_key(M::ALT, Key::ArrowUp) {
                acts.push(Action::Up);
            }
            if typing {
                return;
            }
            if i.consume_key(M::NONE, Key::Backspace) {
                acts.push(Action::Up);
            }
            // (Ctrl+Maj+A d'abord : `consume_key` sans Maj l'accepterait aussi)
            if i.consume_key(M::COMMAND | M::SHIFT, Key::A) {
                acts.push(Action::InvertSel);
            }
            if i.consume_key(M::COMMAND, Key::A) {
                acts.push(Action::SelectAll);
            }
            if i.consume_key(M::NONE, Key::F2) {
                if self.tabs[self.active].selected.len() > 1 {
                    acts.push(Action::OpenBatchRename);
                } else if let Some(c) = self.tabs[self.active].cursor.clone() {
                    acts.push(Action::StartRename(c));
                }
            }
            if i.consume_key(M::COMMAND, Key::Y) || i.consume_key(M::COMMAND | M::SHIFT, Key::Z) {
                acts.push(Action::Redo);
            }
            if i.consume_key(M::COMMAND, Key::Z) {
                acts.push(Action::Undo);
            }
            if i.consume_key(M::NONE, Key::F6) {
                acts.push(Action::ToOtherPane(false));
            }
            if i.consume_key(M::SHIFT, Key::F6) {
                acts.push(Action::ToOtherPane(true));
            }
            if i.consume_key(M::NONE, Key::Space) {
                if let Some(c) = self.tabs[self.active].cursor.clone() {
                    acts.push(Action::FullView(c));
                }
            }
            if i.consume_key(M::NONE, Key::Delete) {
                acts.push(Action::Trash);
            }
            if i.consume_key(M::NONE, Key::Enter) {
                for p in self.tabs[self.active].selection().into_iter().take(16) {
                    acts.push(Action::Open(p));
                }
            }
            if i.consume_key(M::NONE, Key::Escape) {
                let t = &mut self.tabs[self.active];
                if !t.filter.is_empty() {
                    t.filter.clear();
                    acts.push(Action::StartSearch);
                } else {
                    acts.push(Action::ClearSel);
                }
            }
            // Déplacement du curseur
            let step = if grille { grid_cols } else { 1 };
            let page = ((self.tabs[self.active].view_h / 28.0) as usize).max(1);
            let mut mv: Option<(isize, bool)> = None;
            for (key, d) in [
                (Key::ArrowDown, step as isize),
                (Key::ArrowUp, -(step as isize)),
                (Key::ArrowRight, 1),
                (Key::ArrowLeft, -1),
                (Key::PageDown, page as isize),
                (Key::PageUp, -(page as isize)),
                (Key::End, isize::MAX / 2),
                (Key::Home, isize::MIN / 2),
            ] {
                if !grille && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                    // liste : déplier puis entrer, replier puis remonter
                    let t = &self.tabs[self.active];
                    if t.arbre && i.consume_key(M::NONE, key) {
                        let ici = t.cursor.as_ref().and_then(|c| t.view_index_of(c));
                        if let Some((k, e)) = ici.and_then(|k| Some((k, t.entry(k)?))) {
                            let ouvert = t.deplies.contains(&e.path);
                            let aller = |p: &Path| Action::Select { path: p.to_path_buf(), ctrl: false, shift: false };
                            match (key, ouvert) {
                                (Key::ArrowRight, false) if e.is_dir => acts.push(Action::Deplier(e.path.clone(), true)),
                                (Key::ArrowRight, true) => acts.extend(t.entry(k + 1).filter(|s| s.niveau > e.niveau).map(|s| aller(&s.path))),
                                (Key::ArrowLeft, true) => acts.push(Action::Deplier(e.path.clone(), false)),
                                (Key::ArrowLeft, false) if e.niveau > 0 => acts.extend(e.path.parent().map(aller)),
                                _ => {}
                            }
                        }
                    }
                    continue;
                }
                if i.consume_key(M::NONE, key) {
                    mv = Some((d, false));
                }
                if i.consume_key(M::SHIFT, key) {
                    mv = Some((d, true));
                }
            }
            if let Some((d, shift)) = mv {
                let t = &self.tabs[self.active];
                let n = t.view.len();
                if n > 0 {
                    let cur = t.cursor.as_ref().and_then(|c| t.view_index_of(c));
                    let next = match cur {
                        None => 0,
                        Some(c) => (c as isize).saturating_add(d).clamp(0, n as isize - 1) as usize,
                    };
                    if let Some(e) = t.entry(next) {
                        acts.push(Action::Select { path: e.path.clone(), ctrl: false, shift });
                    }
                }
            }
        });
        if focus_search {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("search")));
        }
        // Recherche par frappe (« type-ahead »)
        if !self.typeahead.0.is_empty() && self.typeahead.1.elapsed() < Duration::from_millis(50) {
            let buf = self.typeahead.0.clone();
            let t = self.tab();
            let src = t.source();
            if let Some(e) = t.view.iter().filter_map(|&i| src.get(i)).find(|e| e.lower.starts_with(&buf)) {
                acts.push(Action::Select { path: e.path.clone(), ctrl: false, shift: false });
            }
        }
        let pasted_text = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        if (paste_now || pasted_text) && !typing {
            acts.push(Action::Paste(self.tab().path.clone()));
        }
        if let Some(g) = vue {
            self.choisir_vue(g);
        }
        self.actions.extend(acts);
    }

    pub fn apply_actions(&mut self) {
        let acts = std::mem::take(&mut self.actions);
        for a in acts {
            self.apply(a);
        }
    }

    /// Seul endroit qui lance une autre appli sur un fichier. Pas de boucle possible : Files ne
    /// lance rien quand il *reçoit* un fichier (il le montre dans son dossier).
    pub fn lancer(&mut self, l: crate::viewer::Lancement) {
        use crate::viewer::Lancement as L;
        if cfg!(test) {
            self.lances.push(l);
            return;
        }
        let r = match l {
            L::Navigateur(p) if winx::open_in_browser(&p) => Ok(()),
            L::Viewer(v) => match &self.viewer {
                Some(exe) if crate::viewer::open(exe, &v) => Ok(()),
                _ => v.iter().try_for_each(open::that_detached),
            },
            L::Navigateur(p) | L::Windows(p) => open::that_detached(&p),
            L::OuvrirAvec(p) => {
                winx::open_with(&p);
                Ok(())
            }
            L::Ejecter(p) => {
                winx::ejecter(&p);
                Ok(())
            }
        };
        if let Err(e) = r {
            self.toast(tr!("Impossible d’ouvrir : {e}", e = e), true);
        }
    }
    pub(crate) fn apply(&mut self, a: Action) {
        match a {
            Action::Navigate(p) => {
                // (réseau ou disque absent : l'onglet attend la réponse, pas la fenêtre)
                if crate::recents::is_recents(&p) || !fsx::disque_local(&p) && p.is_absolute() || p.is_dir() {
                    self.navigate(p);
                } else if p.exists() {
                    self.apply(Action::Open(p));
                } else {
                    self.toast(tr!("Introuvable : {chemin}", chemin = p.display()), true);
                }
            }
            Action::NewTab(p) | Action::NewWindow(p) if !self.s.onglets => {
                let p = if p.as_os_str().is_empty() { self.tab().path.clone() } else { p };
                self.ouvrir_a_part(p, None, true);
            }
            Action::NewWindow(p) => {
                let p = if p.as_os_str().is_empty() { self.tab().path.clone() } else { p };
                self.ouvrir_a_part(p, None, true);
            }
            Action::DetacherOnglet(i) => {
                if let Some(p) = self.tabs.get(i).map(|t| t.path.clone()).filter(|_| self.tabs.len() > 1) {
                    self.apply(Action::CloseTab(i));
                    self.onglets_fermes.pop(); // (pas fermé : il continue ailleurs)
                    self.ouvrir_a_part(p, None, true);
                }
            }
            Action::ReopenTab => {
                // (un dossier supprimé depuis est passé)
                while let Some((p, i)) = self.onglets_fermes.pop() {
                    if !p.is_dir() && !crate::recents::is_recents(&p) {
                        continue;
                    }
                    if !self.s.onglets {
                        self.ouvrir_a_part(p, None, true);
                        return;
                    }
                    let fin = self.add_tab(p);
                    // à sa place d'avant (double volet : à la fin, les volets gardent leurs onglets)
                    let i = if self.split_other.is_none() { i.min(fin) } else { fin };
                    let t = self.tabs.remove(fin);
                    self.tabs.insert(i, t);
                    self.active = i;
                    return;
                }
            }
            Action::NewTab(p) => {
                let p = if p.as_os_str().is_empty() { self.tab().path.clone() } else { p };
                let i = self.add_tab(p);
                self.active = i;
            }
            Action::CloseTab(i) => {
                let i = if i == usize::MAX { self.active } else { i };
                if self.tabs.len() == 1 {
                    self.fermer = true; // (sans effet si c'est la seule fenêtre)
                    return;
                }
                if let Some(t) = self.tabs.get(i) {
                    self.space_maps.remove(&t.id);
                }
                if self.tabs.len() > 1 && i < self.tabs.len() {
                    let t = self.tabs.remove(i);
                    self.onglets_fermes.push((t.path.clone(), i));
                    if self.onglets_fermes.len() > 20 {
                        self.onglets_fermes.remove(0);
                    }
                    if let Some(s) = t.search {
                        s.cancel.store(true, Ordering::Relaxed);
                    }
                    if self.active >= self.tabs.len() || self.active > i {
                        self.active = self.active.saturating_sub(1);
                    }
                    // Double volet : garder l'autre volet sur le bon onglet
                    self.split_other = match self.split_other {
                        Some(o) if o == i => None,
                        Some(o) if o > i => Some(o - 1),
                        o => o,
                    };
                    if self.split_other == Some(self.active) || self.split_other.map(|o| o >= self.tabs.len()).unwrap_or(false) {
                        self.split_other = None;
                    }
                }
            }
            Action::ActivateTab(i) => {
                self.doublons_cacher();
                if i < self.tabs.len() {
                    if self.split_other == Some(i) {
                        // onglet de l'autre volet : on passe simplement dans ce volet
                        self.split_other = Some(self.active);
                        self.focus_right = !self.focus_right;
                    }
                    self.active = i;
                }
            }
            Action::Deplier(p, ouvrir) => {
                let i = self.active;
                let t = &mut self.tabs[i];
                if !ouvrir {
                    t.replier(&p);
                } else if t.deplies.insert(p.clone()) {
                    let id = t.id;
                    self.lire_enfants(id, p);
                }
                self.recompute_view(i);
            }
            Action::Coffre(p) => self.coffre_montrer(p),
            Action::SetBackground(p) => {
                self.hab.utiliser(&self.ctx, p);
                self.toast(tr!("Fond changé"), false);
            }
            Action::Open(p) => {
                use crate::viewer::{Destination, Lancement};
                let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                if crate::coffre::est_coffre(&p) {
                    self.coffre_montrer(Some(p));
                } else if p.is_dir() {
                    self.navigate(p);
                } else {
                    self.lancer(match crate::viewer::destination(&ext, self.s.use_viewer && self.viewer.is_some()) {
                        Destination::Navigateur => Lancement::Navigateur(p),
                        Destination::Viewer => Lancement::Viewer(vec![p]),
                        Destination::Windows => Lancement::Windows(p),
                    });
                }
            }
            Action::Select { path, ctrl, shift } => {
                let t = self.tab_mut();
                let idx = t.view_index_of(&path);
                if shift {
                    let a = t.anchor.as_ref().and_then(|a| t.view_index_of(a)).or(idx);
                    if let (Some(a), Some(b)) = (a, idx) {
                        if !ctrl {
                            t.selected.clear();
                        }
                        let (lo, hi) = (a.min(b), a.max(b));
                        let paths: Vec<PathBuf> = (lo..=hi).filter_map(|k| t.entry(k).map(|e| e.path.clone())).collect();
                        t.selected.extend(paths);
                    }
                } else if ctrl {
                    if !t.selected.remove(&path) {
                        t.selected.insert(path.clone());
                    }
                    t.anchor = Some(path.clone());
                } else {
                    t.selected.clear();
                    t.selected.insert(path.clone());
                    t.anchor = Some(path.clone());
                }
                t.cursor = Some(path);
                t.scroll_to = idx;
                t.scroll_center = false;
            }
            Action::SelectOnly(p) => {
                let t = self.tab_mut();
                if !t.selected.contains(&p) {
                    t.selected.clear();
                    t.selected.insert(p.clone());
                    t.anchor = Some(p.clone());
                }
                t.cursor = Some(p);
            }
            Action::ClearSel => {
                let t = self.tab_mut();
                t.selected.clear();
                t.renaming = None;
            }
            Action::InvertSel => {
                let t = self.tab_mut();
                let src = t.source();
                let autres: HashSet<PathBuf> = t.view.iter().filter_map(|&i| src.get(i)).filter(|e| !t.selected.contains(&e.path)).map(|e| e.path.clone()).collect();
                *t.selected = autres;
            }
            Action::Ejecter(racine) => {
                // Files le premier : ses surveillances tiennent des dossiers ouverts sur ce disque.
                self.ejecte = Some((racine.clone(), Instant::now()));
                self.sync_watches();
                self.lancer(crate::viewer::Lancement::Ejecter(racine));
            }
            Action::SelectAll => {
                let t = self.tab_mut();
                let src = t.source();
                let all: HashSet<PathBuf> = t.view.iter().filter_map(|&i| src.get(i)).map(|e| e.path.clone()).collect();
                *t.selected = all;
            }
            Action::Copy(cut) => {
                let sel = self.tab().selection();
                if sel.is_empty() {
                    return;
                }
                #[cfg(windows)]
                winx::set_files(&sel, cut);
                let msg = if cut {
                    tr!("{n} élément coupé|{n} éléments coupés", n = sel.len())
                } else {
                    tr!("{n} élément copié|{n} éléments copiés", n = sel.len())
                };
                self.toast(msg, false);
            }
            Action::Paste(dst) => {
                if crate::recents::is_recents(&dst) {
                    self.toast(tr!("Impossible dans « Récents »"), true);
                    return;
                }
                // Pas de fichiers : une image ou du texte devient un fichier.
                let Some((files, cut)) = winx::get_files().filter(|f| !f.0.is_empty()) else {
                    self.ops.submit(Op::Coller(dst));
                    return;
                };
                {
                    if cut {
                        // (vidé quand ils sont partis, pas avant : voir `fin_du_couper`)
                        if self.coupe.as_ref().is_none_or(|c| c.0 != files) {
                            self.transferer(files.clone(), dst, true);
                            self.coupe = Some((files, self.ops.derniere()));
                        }
                    } else {
                        self.transferer(files, dst, false);
                    }
                }
            }
            Action::TrashPaths(paths) => {
                if !paths.is_empty() {
                    self.ops.submit(Op::Trash(paths));
                }
            }
            Action::Trash => {
                let sel = self.tab().selection();
                if !sel.is_empty() {
                    self.ops.submit(Op::Trash(sel));
                }
            }
            Action::AskDelete => {
                let sel = self.tab().selection();
                if !sel.is_empty() {
                    self.confirm = Some(Confirm::Delete(sel));
                }
            }
            Action::StartRename(p) => {
                let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                self.tab_mut().renaming = Some(Rename { path: p, text: name, fresh: true });
            }
            Action::CommitRename => {
                let Some(r) = self.tab_mut().renaming.take() else { return };
                let new_name = r.text.trim().to_string();
                let old_name = r.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if new_name.is_empty() || new_name == old_name {
                    return;
                }
                if new_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
                    self.toast(tr!(NOM_INTERDIT), true);
                    return;
                }
                let target = r.path.with_file_name(&new_name);
                // (même fichier à la casse près, accents compris : « Été » → « été »)
                let same = target.to_string_lossy().to_lowercase() == r.path.to_string_lossy().to_lowercase();
                if target.exists() && !same {
                    self.toast(tr!("« {nom} » existe déjà", nom = new_name), true);
                    return;
                }
                match crate::copie::renommer(&r.path, &target) {
                    Ok(()) => {
                        self.follow_moves(&[(r.path.clone(), target.clone())]);
                        self.empiler(Undo::Moved(vec![(r.path.clone(), target.clone())]), Sens::Neuf);
                        self.apply_path(&r.path, None);
                        self.apply_path(&target, None);
                        self.recompute_view(self.active);
                        self.apply(Action::Select { path: target, ctrl: false, shift: false });
                    }
                    // utilisé ailleurs : la file d'opérations réessaie, puis dit par qui
                    Err(e) if crate::bloque::est_occupe(&e) || e.raw_os_error() == Some(5) => self.ops.submit(Op::Rename(vec![(r.path, target)])),
                    Err(e) => self.toast(tr!("Renommage impossible : {e}", e = e), true),
                }
            }
            Action::CancelRename => self.tab_mut().renaming = None,
            Action::NewFolder | Action::NewFile => {
                let folder = matches!(a, Action::NewFolder);
                let dir = self.tab().path.clone();
                if crate::recents::is_recents(&dir) {
                    self.toast(tr!("Impossible dans « Récents »"), true);
                    return;
                }
                let p = fsx::nom_libre(&dir, if folder { tr!("Nouveau dossier") } else { tr!("Nouveau fichier.txt") }, folder, &|_| false);
                let r = if folder { std::fs::create_dir(&p) } else { std::fs::write(&p, b"") };
                match r {
                    Ok(()) => {
                        self.empiler(Undo::Created(vec![p.clone()]), Sens::Neuf);
                        self.apply_path(&p, None);
                        self.recompute_view(self.active);
                        self.apply(Action::Select { path: p.clone(), ctrl: false, shift: false });
                        self.apply(Action::StartRename(p));
                    }
                    Err(e) => self.toast(tr!("Création impossible : {e}", e = e), true),
                }
            }
            Action::CopyPath => {
                let sel = self.tab().selection();
                let text = if sel.is_empty() {
                    self.tab().path.to_string_lossy().into_owned()
                } else {
                    sel.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\r\n")
                };
                self.ctx.copy_text(text);
                self.toast(tr!("Chemin copié"), false);
            }
            Action::Pin(p) => self.apply_place(crate::places::PlaceAction::PinInto(p, 0)),
            Action::Unpin(p) => self.apply_place(crate::places::PlaceAction::Unpin(p)),
            Action::Place(a) => self.apply_place(a),
            Action::Terminal(p) => winx::open_terminal(&p),
            Action::Code(p) => {
                if !winx::open_in_code(&p) {
                    self.toast(tr!("VS Code introuvable (commande `code`)"), true);
                }
            }
            Action::Reveal(p) => winx::reveal_in_explorer(&p),
            Action::Properties(p) => {
                #[cfg(windows)]
                winx::properties(&p);
            }
            Action::OpenWith(p) => self.lancer(crate::viewer::Lancement::OuvrirAvec(p)),
            Action::Sort(k) => {
                let path = self.tab().path.clone();
                if crate::recents::is_recents(&path) {
                    return;
                }
                let (sort, asc) = self.sort_for(&path);
                let choix = if sort == k { (k, !asc) } else { (k, k == Sort::Name || k == Sort::Kind) };
                self.s.sorts.insert(sort_key(&path), choix);
                for t in &mut self.tabs {
                    t.view_dirty = true;
                }
            }
            Action::DropInto { paths, dst, copy } => {
                if crate::recents::is_recents(&dst) {
                    return;
                }
                let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p != &dst && p.parent() != Some(&dst)).collect();
                if paths.is_empty() {
                    return;
                }
                // (même règle que Windows et qu'un dépôt venu d'une autre appli)
                let maj = self.ctx.input(|i| i.modifiers.shift);
                let deplacer = drop_moves(&paths, &dst, maj, copy);
                self.transferer(paths, dst, deplacer);
            }
            Action::Refresh => {
                let i = self.active;
                self.start_load(i);
                self.refresh_drives();
                if let Some(r) = &self.repo {
                    self.git.send(git::Req::Status(r.root.clone()));
                }
            }
            Action::Up => {
                let cur = self.tab().path.clone();
                if crate::recents::is_recents(&cur) {
                    return;
                }
                if let Some(parent) = cur.parent() {
                    let parent = parent.to_path_buf();
                    self.navigate(parent);
                    self.tab_mut().focus_after_load = Some(cur);
                }
            }
            Action::Back => {
                let t = self.tab_mut();
                if let Some(p) = t.back.pop() {
                    let cur = std::mem::replace(&mut t.path, p);
                    t.fwd.push(cur.clone());
                    self.reset_tab_view();
                    self.tab_mut().focus_after_load = Some(cur);
                }
            }
            Action::Forward => {
                let t = self.tab_mut();
                if let Some(p) = t.fwd.pop() {
                    let cur = std::mem::replace(&mut t.path, p);
                    t.back.push(cur);
                    self.reset_tab_view();
                }
            }
            Action::Sync(a) => self.sync_apply(a),
            Action::Share(a) => self.share_apply(a),
            Action::Telephone(m) => self.telephone_ouvrir(m),
            Action::Doublons(p) => self.doublons_chercher(p, false),
            Action::ShowInFolder(p) => {
                self.doublons_cacher();
                if let Some(parent) = p.parent() {
                    let parent = parent.to_path_buf();
                    if !same_path(&self.tab().path, &parent) {
                        self.navigate(parent);
                    }
                    self.s.dev = false;
                    self.reveal(p);
                }
            }
            Action::GitSelect(rel) => {
                self.burst_view = None;
                if let Some(r) = self.repo.as_mut() {
                    r.selected = Some(rel);
                }
                self.request_diff();
            }
            Action::GitRestoreAsk(rel, jete) => self.confirm = Some(Confirm::Restore { rel, jete }),
            Action::BurstView(id) => {
                if self.burst_view == Some(id) {
                    self.burst_view = None;
                } else {
                    self.burst_view = Some(id);
                    self.burst_diff = None;
                    self.request_burst_diff(id);
                }
            }
            Action::BurstRestoreAsk(id) => self.confirm = Some(Confirm::BurstRestore(id)),
            Action::BurstRedo(id) => self.restore_burst(id, true),
            Action::GitCommit => {
                if let Some(r) = self.repo.as_mut() {
                    let files = r.included();
                    if files.is_empty() || r.msg.trim().is_empty() {
                        return;
                    }
                    r.busy = Some("Commit…");
                    self.git.send(git::Req::Commit { root: r.root.clone(), files, anciens: r.anciens(), msg: r.msg.trim().to_string() });
                }
            }
            Action::GitPush => {
                if let Some(r) = self.repo.as_mut() {
                    r.busy = Some("Push…");
                    self.git.send(git::Req::Push(r.root.clone()));
                }
            }
            Action::GitInit(p) => self.git.send(git::Req::Init(p)),
            Action::GitRefresh => {
                if let Some(r) = &self.repo {
                    self.git.send(git::Req::Status(r.root.clone()));
                }
            }
            Action::StartSearch => self.start_search(),
            Action::Undo | Action::Redo => {
                let refaire = matches!(a, Action::Redo);
                let quoi = if refaire { self.refaire.pop() } else { self.undo.pop() };
                let Some(quoi) = quoi else {
                    self.toast(if refaire { tr!("Rien à rétablir") } else { tr!("Rien à annuler") }, false);
                    return;
                };
                let label = quoi.label(refaire);
                self.toast(if refaire { tr!("Rétablissement : {label}", label = label) } else { tr!("Annulation : {label}", label = label) }, false);
                self.ops.submit(Op::Defaire { quoi, refaire });
            }
            Action::Zip(paths) => {
                if paths.is_empty() {
                    return;
                }
                let dir = paths[0].parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.tab().path.clone());
                let base = if paths.len() == 1 {
                    let p = &paths[0];
                    let stem = if p.is_dir() { p.file_name() } else { p.file_stem() };
                    stem.map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into())
                } else {
                    dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into())
                };
                let dst = fsx::unique_name(&dir, &format!("{base}.zip"));
                self.ops.submit(Op::Zip { srcs: paths, dst });
            }
            Action::Unzip(zip) => {
                let dir = zip.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let stem = zip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Archive".into());
                let dst = fsx::nom_libre(&dir, &stem, true, &|_| false);
                self.ops.submit(Op::Unzip { zip, dst });
            }
            Action::ToggleSplit => {
                if self.split_other.take().is_none() {
                    let other = if self.tabs.len() > 1 {
                        (self.active + 1) % self.tabs.len()
                    } else {
                        let p = self.tab().path.clone();
                        self.add_tab(p)
                    };
                    self.split_other = Some(other);
                    self.focus_right = false;
                }
            }
            Action::ToOtherPane(mv) => {
                let Some(o) = self.split_other else {
                    self.toast(tr!("Ouvre le double volet avec F3"), false);
                    return;
                };
                let dst = self.tabs[o].path.clone();
                let sel = self.tab().selection();
                if sel.is_empty() {
                    return;
                }
                self.transferer(sel, dst, mv);
            }
            Action::OpenGoto => {
                let (tx, rx) = unbounded();
                self.goto = Some(Goto { query: String::new(), sel: 0, fresh: true, resultats: vec![], demandee: None, repondue: None, entree: None, tx, rx });
                if let Some(i) = &self.index {
                    i.demander();
                }
            }
            Action::FullView(p) if crate::coffre::est_coffre(&p) => self.coffre_montrer(Some(p)),
            Action::FullView(p) => {
                let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                match self.viewer.clone() {
                    Some(v) if self.s.quick_viewer && p.is_file() && crate::viewer::handles(&ext) => {
                        crate::viewer::quick_look(&v, &p, self.preview_fallback_tx.clone(), self.ctx.clone());
                    }
                    _ => self.fullview = Some(p),
                }
            }
            Action::OpenBatchRename => {
                let paths = self.tab().selection();
                if !paths.is_empty() {
                    self.batch = Some(BatchRename {
                        paths,
                        pattern: "{nom}".into(),
                        find: String::new(),
                        replace: String::new(),
                        regex: false,
                        start: 1,
                        fresh: true,
                        preview: vec![],
                        conflicts: vec![],
                        preview_for: None,
                    });
                }
            }
            Action::ClaudeHere(p) => {
                let dir = if p.is_dir() { p } else { p.parent().map(|x| x.to_path_buf()).unwrap_or(p) };
                if winx::open_claude_code(&dir, None) {
                    self.toast(tr!("Claude Code ouvert"), false);
                } else {
                    self.toast(tr!("Claude Code ouvert dans un terminal"), false);
                }
            }
            Action::CopierDemande(t) => {
                self.ctx.copy_text(t);
                self.toast(tr!("Demande copiée"), false);
            }
            Action::ClaudeDemande(dir, t) => {
                // (toujours copiée aussi : une longue demande ne tient pas dans un lien)
                self.ctx.copy_text(t.clone());
                if cfg!(test) {
                    return; // rien ne s'ouvre pendant les tests
                }
                let dedans = winx::claude_url(&dir, Some(&t)).contains("&q=");
                let app = winx::open_claude_code(&dir, Some(&t));
                self.toast(if app && dedans { tr!("Demande prête dans Claude Code") } else { tr!("Demande copiée : Ctrl+V dans Claude Code") }, false);
            }
            Action::NativeMenu(v) => self.native_menu = Some(v),
            Action::CheckUpdate => {
                // (la réponse s'affiche dans le bloc, en haut d'Apparence)
                self.maj.chercher(&self.ctx);
                self.apparence_ouverte = true;
            }
            Action::OpenInViewer(mut v) => {
                // (sélection mêlée : seulement ce que Viewer sait lire)
                v.retain(|p| p.is_file() && p.extension().is_some_and(|e| crate::viewer::handles(&e.to_string_lossy().to_lowercase())));
                if self.viewer.is_none() {
                    self.toast(tr!(LECTEUR_ABSENT), true);
                } else if !v.is_empty() {
                    self.lancer(crate::viewer::Lancement::Viewer(v));
                }
            }
            Action::Convert(fmt, files) => match self.viewer.clone() {
                Some(viewer) => {
                    self.toast(tr!("Conversion en {format} de {n} fichier…|Conversion en {format} de {n} fichiers…", format = fmt.to_uppercase(), n = files.len()), false);
                    self.ops.submit(Op::Convert { viewer, fmt, files });
                }
                None => self.toast(tr!(LECTEUR_ABSENT), true),
            },
        }
    }

    pub fn confirm_yes(&mut self) {
        match self.confirm.take() {
            Some(Confirm::Delete(paths)) => {
                // Supprimés pour de bon : leurs couleurs aussi (la corbeille, elle, les garde).
                for p in &paths {
                    let k = crate::places::color_key(p);
                    let inside = format!("{k}\\");
                    self.s.colors.retain(|c, _| c != &k && !c.starts_with(&inside));
                }
                self.ops.submit(Op::Delete(paths));
            }
            Some(Confirm::Restore { rel, .. }) => {
                if let Some(r) = &self.repo {
                    let avant = r.changes.iter().find(|c| c.rel == rel).and_then(|c| c.avant.clone());
                    self.git.send(git::Req::Restore { root: r.root.clone(), rel, avant });
                }
            }
            Some(Confirm::Doublons { lots, .. }) => self.ops.submit(Op::Doublons(lots)),
            Some(Confirm::BurstRestore(id)) => self.restore_burst(id, false),
            None => {}
        }
    }

    /// Annule une passe (remet ses fichiers dans l'état d'avant) ou la rétablit (`redo`).
    fn restore_burst(&mut self, id: u64, redo: bool) {
        let Some(b) = self.bursts.get(id) else { return };
        let to = if redo { b.undo.clone() } else { b.before.clone() };
        let (Some(to), Some(base)) = (to, self.bursts.snapshot_of(&b.root)) else {
            self.toast(tr!("Pas d’instantané git pour cette passe : restauration impossible"), true);
            return;
        };
        let (root, files) = (b.root.clone(), b.restorable());
        // Seuls ces chemins peuvent partir à la corbeille : créés par la passe (on l'annule) ou
        // supprimés par elle (on la rétablit). Un fichier dont on ignore l'état d'avant reste.
        let gone = if redo { Act::Removed } else { Act::Created };
        let may_remove: Vec<String> = b.files.iter().filter(|(_, a)| **a == gone).map(|(f, _)| f.clone()).collect();
        let (raw, eol) = (self.bursts.raw_of(&root), self.bursts.eol_of(&root));
        self.bursts.mute(&root, &files);
        self.bursts.hold(&root);
        if let Some(b) = self.bursts.get_mut(id) {
            b.busy = true;
        }
        self.git.send(git::Req::BurstRestore { root, id, to, base, files, may_remove, raw, eol, redo });
    }

    #[cfg(windows)]
    pub fn set_default_explorer(&mut self, on: bool) {
        // Lancé depuis une app empaquetée : le registre écrit serait celui de son conteneur.
        if winx::virtualized() {
            self.toast(tr!("Relance Files depuis le menu Démarrer d’abord"), true);
            self.is_default = winx::default_explorer::is_enabled();
            return;
        }
        if on {
            match winx::default_explorer::enable() {
                Ok(()) => self.toast(tr!("Files est l’explorateur par défaut"), false),
                Err(e) => self.toast(tr!("Impossible d’en faire l’explorateur par défaut : {e}", e = e), true),
            }
        } else {
            winx::default_explorer::disable();
            self.toast(tr!("Explorateur Windows rétabli"), false);
        }
        self.is_default = winx::default_explorer::is_enabled();
    }

    pub fn question_posee(&self) -> bool {
        self.confirm.is_some() || self.blocage.is_some() || !self.conflits.is_empty() || self.fermeture == Fermeture::Question
    }

    pub fn cancel_ops(&self) {
        self.ops.cancel.store(true, Ordering::Relaxed);
    }

    pub fn git_kind(&self, p: &Path) -> Option<git::Kind> {
        self.repo.as_ref().and_then(|r| r.by_path.get(p).copied())
    }
}

/// Tri « naturel » : fichier2 avant fichier10.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    na.push(c);
                    ai.next();
                }
                let mut nb = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    nb.push(c);
                    bi.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                ai.next();
                bi.next();
            }
        }
    }
}

/// Empreinte des réglages (pour savoir s'il faut les réécrire).
fn settings_hash(s: &Settings) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_vec(s).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// Clé d'un dossier dans `Settings::sorts`.
fn sort_key(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches('\\').to_lowercase()
}

/// Même dossier, sans tenir compte de la casse ni d'une barre finale.
pub fn same_path(a: &Path, b: &Path) -> bool {
    sort_key(a) == sort_key(b)
}

fn date_of(dates: &crate::dates::Dates, e: &Entry) -> Option<SystemTime> {
    if e.is_dir { dates.get(&e.path).or(e.modified) } else { e.modified }
}

/// Chemin passé en ligne de commande : le premier argument qui n'est pas une option `--…`,
/// avec la forme d'explorer.exe `/select,<chemin>` (ou `/select` puis le chemin). (Guillemet
/// final retiré : « C:" » arrive d'une ancienne inscription du registre avec « "%1" ».)
pub fn arg_path(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut it = args.into_iter().filter(|a| !a.starts_with("--"));
    let mut a = it.next()?;
    if a.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("/select")) {
        a = a[7..].trim_start_matches(',').to_string();
        if a.is_empty() {
            a = it.next()?;
        }
    }
    let a = a.trim_matches('"').to_string();
    (!a.is_empty()).then_some(a)
}
