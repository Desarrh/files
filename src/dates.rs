//! Date affichée d'un dossier : celle de l'élément le plus récemment modifié qu'il contient
//! (récursif), pas la sienne. Calcul en arrière-plan, jamais bloquant : tant que la date
//! n'est pas arrivée, le dossier montre sa propre date. Chaque visite recalcule (le dossier
//! n'est surveillé que sur un niveau), le cache sert la valeur précédente en attendant.
//! Très gros dossiers : on descend au plus `PROFONDEUR` niveaux et pendant `BUDGET` par
//! dossier ; au-delà, la date la plus récente vue jusque-là est gardée.
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub const PROFONDEUR: usize = 8;
pub const BUDGET: Duration = Duration::from_secs(2);
const MAX_CACHE: usize = 50_000;

pub struct Dates {
    tx: Sender<(u64, Vec<PathBuf>)>,
    rx: Receiver<(PathBuf, Option<SystemTime>)>,
    current: Arc<AtomicU64>,
    map: HashMap<PathBuf, SystemTime>,
}

impl Dates {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, req) = unbounded::<(u64, Vec<PathBuf>)>();
        let (res, rx) = unbounded();
        let current = Arc::new(AtomicU64::new(0));
        let cur = current.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            while let Ok((g, dirs)) = req.recv() {
                for d in dirs {
                    if g != cur.load(Ordering::Relaxed) {
                        break;
                    }
                    let fin = Instant::now() + BUDGET;
                    let t = plus_recent(&d, fin, &|| g != cur.load(Ordering::Relaxed));
                    if g != cur.load(Ordering::Relaxed) {
                        break; // annulé : résultat partiel jeté
                    }
                    let _ = res.send((d, t));
                    ctx.request_repaint();
                }
            }
        });
        Dates { tx, rx, current, map: HashMap::new() }
    }

    /// Recalcule les dossiers donnés (ceux du dossier affiché), en abandonnant les anciens.
    pub fn focus(&mut self, dirs: Vec<PathBuf>) {
        let g = self.current.fetch_add(1, Ordering::Relaxed) + 1;
        if !dirs.is_empty() {
            let _ = self.tx.send((g, dirs));
        }
    }

    /// Recalcule un dossier sans abandonner le calcul en cours (un élément y a changé).
    pub fn refresh(&self, dir: PathBuf) {
        let _ = self.tx.send((self.current.load(Ordering::Relaxed), vec![dir]));
    }

    /// `true` si de nouvelles dates sont arrivées.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((p, t)) = self.rx.try_recv() {
            any |= match t {
                Some(t) => self.map.insert(p, t) != Some(t),
                None => self.map.remove(&p).is_some(),
            };
        }
        if self.map.len() > MAX_CACHE {
            self.map.clear();
        }
        any
    }

    pub fn get(&self, dir: &Path) -> Option<SystemTime> {
        self.map.get(dir).copied()
    }
}

/// Date la plus récente des éléments contenus (fichiers et sous-dossiers, récursivement,
/// sans suivre liens ni jonctions). Parcours niveau par niveau : quand le temps manque, tous
/// les dossiers proches ont été lus avant les profonds. `None` : dossier vide, illisible ou
/// calcul annulé.
pub fn plus_recent(dir: &Path, fin: Instant, annule: &dyn Fn() -> bool) -> Option<SystemTime> {
    let mut max: Option<SystemTime> = None;
    let mut file = std::collections::VecDeque::from([(dir.to_path_buf(), 0usize)]);
    while let Some((d, depth)) = file.pop_front() {
        if annule() {
            return None;
        }
        lister(&d, |t, sous| {
            max = max.max(t);
            if let Some(s) = sous.filter(|_| depth < PROFONDEUR) {
                file.push_back((s, depth + 1));
            }
        });
        if Instant::now() > fin {
            break;
        }
    }
    max
}

/// Appelle `f(date, sous_dossier)` pour chaque élément de `dir`.
#[cfg(windows)]
fn lister(dir: &Path, mut f: impl FnMut(Option<SystemTime>, Option<PathBuf>)) {
    use std::os::windows::ffi::OsStringExt;
    crate::fsx::for_each_entry(dir, |e| {
        let t = crate::fsx::date_filetime(e.write_time);
        let sous = (e.is_dir && !e.is_link).then(|| dir.join(std::ffi::OsString::from_wide(e.name)));
        f(t, sous);
    });
}

#[cfg(not(windows))]
fn lister(dir: &Path, mut f: impl FnMut(Option<SystemTime>, Option<PathBuf>)) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        f(m.modified().ok(), m.is_dir().then(|| e.path()));
    }
}
