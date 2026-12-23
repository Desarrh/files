//! **Rafales d'agent** (E1) : les changements d'un dépôt sont regroupés en « passes » (une passe se
//! termine après 20 s sans écriture). Chaque passe garde un instantané git *avant* et *après*
//! (arbres écrits avec un index temporaire, sans toucher à l'index, à la branche ni à l'historique),
//! ce qui donne son diff cumulé exact et une restauration en bloc réversible.
//! Les passes finies sont écrites dans un fichier commun à toutes les fenêtres : elles s'annulent
//! encore après une fermeture (git garde leurs instantanés au moins deux semaines).
use crate::app::Act;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use serde::{Deserialize, Serialize};

/// Silence qui termine une passe.
pub const QUIET: Duration = Duration::from_secs(20);
/// Passes gardées en mémoire (toutes dépôts confondus).
const MAX_BURSTS: usize = 40;

#[derive(Serialize, Deserialize, Clone)]
pub struct Burst {
    /// (propre à cette fenêtre)
    #[serde(skip)]
    pub id: u64,
    pub root: PathBuf,
    pub start: SystemTime,
    pub end: SystemTime,
    #[serde(skip, default = "Instant::now")]
    pub last: Instant,
    /// Chemin relatif (séparateur `/`) → nature nette du changement sur la passe.
    pub files: BTreeMap<String, Act>,
    /// Arbre git avant la passe (instantané précédent du dépôt).
    pub before: Option<String>,
    /// Arbre git à la fin de la passe (calculé à la clôture).
    pub after: Option<String>,
    /// Fichiers trop gros pour l'instantané : jamais restaurés.
    pub skipped: Vec<String>,
    pub closed: bool,
    /// Après « Restaurer » : arbre pour « Rétablir ».
    pub undo: Option<String>,
    #[serde(skip)]
    pub busy: bool,
}

/// Ce qui est écrit sur le disque.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Garde {
    passes: Vec<Burst>,
    bruts: HashMap<PathBuf, HashSet<String>>,
}

impl Burst {
    pub fn open(&self) -> bool {
        !self.closed
    }
    /// Fichiers à restaurer (sans les trop gros).
    pub fn restorable(&self) -> Vec<String> {
        self.files.keys().filter(|f| !self.skipped.contains(f)).cloned().collect()
    }
}

/// Ce que le journal demande au thread git.
pub enum SnapWhy {
    /// Premier instantané d'un dépôt (état du disque au moment où on commence à le suivre).
    Base,
    /// Clôture de la passe `id`.
    Close(u64),
}

pub struct SnapRequest {
    pub root: PathBuf,
    pub base: Option<String>,
    pub files: Vec<String>,
    pub why: SnapWhy,
}

#[derive(Default)]
pub struct Bursts {
    pub list: VecDeque<Burst>,
    /// Dernier instantané connu de chaque dépôt (base de la passe suivante).
    snaps: HashMap<PathBuf, String>,
    /// Instantané de base déjà demandé.
    asked: HashSet<PathBuf>,
    /// Dépôts dont un instantané (base, clôture, restauration) est en cours : une passe qui démarre
    /// pendant ce temps attend le résultat pour connaître son « avant ».
    pending: HashSet<PathBuf>,
    /// Dépôts où l'instantané de base a échoué : passes sans diff ni annulation.
    failed: HashSet<PathBuf>,
    /// Chemins copiés tels quels dans les instantanés de chaque dépôt (restaurés tels quels).
    raw: HashMap<PathBuf, HashSet<String>>,
    /// Fin de ligne réelle des fichiers suivis à l'instantané de base (voir `git::Snap::eol`).
    eol: HashMap<PathBuf, HashMap<String, bool>>,
    /// Fichiers réécrits par une restauration : leurs événements ne forment pas une nouvelle passe.
    muted: HashMap<PathBuf, (HashSet<String>, Instant)>,
    next_id: u64,
    /// Passes gardées d'une fois sur l'autre (`None` : en mémoire seulement).
    fichier: Option<PathBuf>,
    relu: bool,
}

impl Bursts {
    pub fn nouveau(fichier: Option<PathBuf>) -> Self {
        Bursts { fichier, ..Default::default() }
    }

    /// Passes des fois précédentes, lues une seule fois (à la première vue Dev).
    pub fn relire(&mut self) {
        if std::mem::replace(&mut self.relu, true) {
            return;
        }
        let garde = self.lire();
        for mut b in garde.passes {
            self.next_id += 1;
            b.id = self.next_id;
            self.list.push_back(b);
        }
        for (r, v) in garde.bruts {
            self.raw.entry(r).or_default().extend(v);
        }
    }

    fn lire(&self) -> Garde {
        self.fichier.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default()
    }

    /// La fenêtre se ferme : une passe en cours reste annulable.
    pub fn fermer(&mut self) {
        if self.list.iter().any(|b| b.open()) {
            self.enregistrer();
        }
    }

    /// Écrit les passes finies. Celles d'une autre fenêtre restent, sauf si c'est la même vue deux
    /// fois (même dépôt, en même temps).
    pub fn enregistrer(&mut self) {
        let Some(f) = self.fichier.clone() else { return };
        static UN_SEUL: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _un = UN_SEUL.lock();
        self.relire();
        let mut passes: Vec<Burst> = self.list.iter().filter(|b| b.before.is_some() && !b.files.is_empty()).cloned().map(|b| Burst { closed: true, ..b }).collect();
        let garde = self.lire();
        for b in garde.passes {
            // (deux vraies passes d'un dépôt sont séparées d'au moins `QUIET`)
            if !passes.iter().any(|n| n.root == b.root && n.start < b.end + QUIET && b.start < n.end + QUIET) {
                passes.push(b);
            }
        }
        passes.sort_by_key(|b| std::cmp::Reverse(b.end));
        passes.truncate(MAX_BURSTS);
        let mut bruts = garde.bruts;
        for (r, v) in &self.raw {
            bruts.entry(r.clone()).or_default().extend(v.iter().cloned());
        }
        bruts.retain(|r, v| !v.is_empty() && passes.iter().any(|b| b.root == *r));
        if let Ok(v) = serde_json::to_vec(&Garde { passes, bruts }) {
            let _ = f.parent().map(std::fs::create_dir_all);
            // (d'abord à côté : une coupure ne laisse pas un fichier à moitié écrit)
            let neuf = f.with_extension("neuf");
            if std::fs::write(&neuf, v).is_ok() {
                let _ = std::fs::rename(&neuf, &f);
            }
        }
    }

    /// À appeler quand un dépôt devient actif : demande l'instantané de base une seule fois.
    pub fn watch_repo(&mut self, root: &Path) -> Option<SnapRequest> {
        if !self.asked.insert(root.to_path_buf()) {
            return None;
        }
        self.pending.insert(root.to_path_buf());
        Some(SnapRequest { root: root.to_path_buf(), base: None, files: vec![], why: SnapWhy::Base })
    }

    /// Un fichier du dépôt vient de changer.
    pub fn record(&mut self, root: &Path, rel: String, act: Act) {
        let now = Instant::now();
        if let Some((files, until)) = self.muted.get(root) {
            // (un dossier restauré : ses fichiers aussi)
            if now < *until && (files.contains(&rel) || files.iter().any(|f| rel.starts_with(&format!("{f}/")))) {
                return;
            }
        }
        let open = self.list.iter_mut().find(|b| b.open() && b.root == root);
        let b = match open {
            Some(b) => b,
            None => {
                self.next_id += 1;
                // Instantané en cours : l'« avant » sera le résultat attendu, pas l'ancien.
                let before = if self.pending.contains(root) { None } else { self.snaps.get(root).cloned() };
                self.list.push_front(Burst {
                    id: self.next_id,
                    root: root.to_path_buf(),
                    start: SystemTime::now(),
                    end: SystemTime::now(),
                    last: now,
                    files: BTreeMap::new(),
                    before,
                    after: None,
                    skipped: vec![],
                    closed: false,
                    undo: None,
                    busy: false,
                });
                // On ne jette que des passes terminées.
                while self.list.len() > MAX_BURSTS {
                    match self.list.iter().rposition(|b| b.closed) {
                        Some(i) => {
                            self.list.remove(i);
                        }
                        None => break,
                    }
                }
                self.list.front_mut().unwrap()
            }
        };
        b.last = now;
        b.end = SystemTime::now();
        match (b.files.get(&rel).copied(), act) {
            // Créé puis supprimé pendant la passe : rien de net.
            (Some(Act::Created), Act::Removed) => {
                b.files.remove(&rel);
            }
            // Un fichier créé reste « créé » même s'il est réécrit ensuite.
            (Some(Act::Created), _) => {}
            // Supprimé puis recréé : c'est une modification.
            (Some(Act::Removed), Act::Created) => {
                b.files.insert(rel, Act::Modified);
            }
            _ => {
                b.files.insert(rel, act);
            }
        }
    }

    /// Clôt les passes silencieuses depuis 20 s et renvoie les instantanés à calculer.
    pub fn tick(&mut self) -> Vec<SnapRequest> {
        let mut out = Vec::new();
        for b in self.list.iter_mut().filter(|b| b.open() && b.last.elapsed() >= QUIET) {
            if b.before.is_none() {
                if self.pending.contains(&b.root) && !self.failed.contains(&b.root) {
                    continue; // son « avant » arrive : on clôt au prochain tour
                }
                b.before = self.snaps.get(&b.root).cloned();
            }
            b.closed = true;
            if b.files.is_empty() {
                continue;
            }
            if let Some(base) = b.before.clone() {
                b.busy = true;
                self.pending.insert(b.root.clone());
                out.push(SnapRequest { root: b.root.clone(), base: Some(base), files: b.files.keys().cloned().collect(), why: SnapWhy::Close(b.id) });
            }
        }
        // Passes vidées (créé puis supprimé) : inutile de les montrer.
        self.list.retain(|b| b.open() || !b.files.is_empty());
        out
    }

    /// Délai avant la prochaine clôture (pour redessiner à temps).
    pub fn next_close_in(&self) -> Option<Duration> {
        self.list.iter().filter(|b| b.open()).map(|b| QUIET.saturating_sub(b.last.elapsed())).min()
    }

    /// Réponse du thread git à un instantané. Renvoie un nouvel instantané de base à demander si
    /// la chaîne est cassée (clôture en échec).
    pub fn on_snapshot(&mut self, root: &Path, why: SnapWhy, res: Result<crate::git::Snap, String>) -> Option<SnapRequest> {
        self.pending.remove(root);
        let snap = match res {
            Ok(s) => s,
            Err(_) => {
                return match why {
                    SnapWhy::Base => {
                        self.failed.insert(root.to_path_buf());
                        None
                    }
                    SnapWhy::Close(id) => {
                        if let Some(b) = self.get_mut(id) {
                            b.busy = false;
                        }
                        // On repart d'un état du disque frais pour les passes suivantes.
                        self.snaps.remove(root);
                        self.pending.insert(root.to_path_buf());
                        Some(SnapRequest { root: root.to_path_buf(), base: None, files: vec![], why: SnapWhy::Base })
                    }
                };
            }
        };
        self.failed.remove(root);
        self.raw.entry(root.to_path_buf()).or_default().extend(snap.raw);
        if matches!(why, SnapWhy::Base) {
            self.eol.insert(root.to_path_buf(), snap.eol.into_iter().collect());
        }
        if let SnapWhy::Close(id) = why {
            if let Some(b) = self.get_mut(id) {
                b.after = Some(snap.tree.clone());
                b.skipped = snap.skipped;
                b.busy = false;
            }
        }
        self.set_snapshot(root, snap.tree);
        if matches!(why, SnapWhy::Close(_)) {
            self.enregistrer();
        }
        None
    }

    pub fn get(&self, id: u64) -> Option<&Burst> {
        self.list.iter().find(|b| b.id == id)
    }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Burst> {
        self.list.iter_mut().find(|b| b.id == id)
    }

    /// Nouvel état connu du dépôt : base de la passe suivante, et « avant » des passes qui
    /// attendaient (commencées pendant l'instantané).
    pub fn set_snapshot(&mut self, root: &Path, tree: String) {
        for b in self.list.iter_mut().filter(|b| b.root == root && b.before.is_none()) {
            b.before = Some(tree.clone());
        }
        self.snaps.insert(root.to_path_buf(), tree);
        self.pending.remove(root);
    }

    /// Une restauration commence : les passes qui démarrent attendent son résultat.
    pub fn hold(&mut self, root: &Path) {
        self.pending.insert(root.to_path_buf());
    }

    /// Ajoute des chemins copiés tels quels (instantanés pris pendant une restauration).
    pub fn add_raw(&mut self, root: &Path, raw: Vec<String>) {
        self.raw.entry(root.to_path_buf()).or_default().extend(raw);
    }

    pub fn eol_of(&self, root: &Path) -> HashMap<String, bool> {
        self.eol.get(root).cloned().unwrap_or_default()
    }

    pub fn raw_of(&self, root: &Path) -> HashSet<String> {
        self.raw.get(root).cloned().unwrap_or_default()
    }

    /// Ignore les événements de ces fichiers pendant 3 s (réécrits par une restauration).
    pub fn mute(&mut self, root: &Path, files: &[String]) {
        self.muted.insert(root.to_path_buf(), (files.iter().cloned().collect(), Instant::now() + Duration::from_secs(3)));
    }

    /// Instantané courant d'un dépôt.
    pub fn snapshot_of(&self, root: &Path) -> Option<String> {
        self.snaps.get(root).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn une_passe(b: &mut Bursts, racine: &Path, fichier: &str) {
        b.set_snapshot(racine, "avant".into());
        b.record(racine, fichier.into(), Act::Modified);
        b.list[0].last -= QUIET;
        let q = b.tick();
        assert_eq!(q.len(), 1);
        let snap = crate::git::Snap { tree: "apres".into(), raw: vec!["brut.bin".into()], ..Default::default() };
        b.on_snapshot(racine, SnapWhy::Close(b.list[0].id), Ok(snap));
    }

    /// Files fermé puis rouvert : les passes sont là, une fois chacune, même vues par deux fenêtres.
    #[test]
    fn passes_gardees_apres_une_fermeture() {
        let d = std::env::temp_dir().join(format!("files-passes-{}", std::process::id()));
        let f = d.join("passes.json");
        let (r1, r2) = (Path::new(r"C:\depot 1"), Path::new(r"C:\depot 2"));
        let (mut a, mut b) = (Bursts::nouveau(Some(f.clone())), Bursts::nouveau(Some(f.clone())));
        une_passe(&mut a, r1, "a.txt");
        une_passe(&mut b, r1, "a.txt");
        une_passe(&mut b, r2, "b.txt");
        // une passe pas encore close quand la fenêtre se ferme
        a.set_snapshot(r2, "avant 2".into());
        a.record(r2, "c.txt".into(), Act::Created);
        let plus_tard = SystemTime::now() + 2 * QUIET;
        (a.list[0].start, a.list[0].end) = (plus_tard, plus_tard);
        a.fermer();
        let mut c = Bursts::nouveau(Some(f));
        c.relire();
        c.relire();
        let vues: Vec<_> = c.list.iter().map(|b| (b.root.as_path(), b.files.keys().next().unwrap().as_str(), b.closed, b.before.as_deref())).collect();
        assert_eq!(vues, [(r2, "c.txt", true, Some("avant 2")), (r2, "b.txt", true, Some("avant")), (r1, "a.txt", true, Some("avant"))]);
        assert!(c.raw_of(r1).contains("brut.bin") && c.list[0].id != c.list[1].id);
        let _ = std::fs::remove_dir_all(&d);
    }
}
