//! Recherche globale instantanée, à la manière d'Everything (sans droits admin) :
//! - un index compact de tous les noms de fichiers des disques fixes, construit en tâche de fond
//!   avec FindFirstFileExW (lecture par gros blocs) ;
//! - stocké en deux « arènes » de texte (noms tels quels + noms en minuscules) et un tableau de
//!   nœuds (parent, type) : ~40 octets par fichier ;
//! - chercher = une passe `memmem` sur l'arène des minuscules : quelques millisecondes pour
//!   des centaines de milliers de fichiers ;
//! - sauvegardé sur disque : disponible dès le lancement, puis rafraîchi en arrière-plan.
//! Everything lit le journal NTFS en direct, mais il faut un service administrateur ; ici l'index
//! est relu en priorité basse quand il a 6 heures, ou 10 minutes si « Aller à » ou « Récents » s'en
//! servent (les « Récents » en direct couvrent le reste).
use crate::filtre::Filtre;
use crossbeam_channel::{RecvTimeoutError, TryRecvError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

const NONE: u32 = u32::MAX;
/// Reconstruction complète : rare, les « Récents » en direct couvrent ce qui change entre-temps.
const RESCAN: Duration = Duration::from_secs(6 * 3600);
/// L'index n'est réécrit sur le disque que si la liste des noms a changé, ou au plus une fois par
/// jour pour rafraîchir les dates.
/// L'index sert et il est plus vieux que ça : relu sans attendre.
const UTILE: Duration = Duration::from_secs(10 * 60);
const REWRITE_DATES: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy)]
struct Node {
    off: u32,
    len: u16,
    /// `DIR` | `NOISY`
    flags: u8,
    /// Taille approchée (voir `code_taille`) : un octet pris sur le remplissage, 16 octets par nœud.
    taille: u8,
    parent: u32,
    /// Dernière modification, en minutes depuis 1970 (0 = inconnue). Sert aux « Récents partout ».
    mtime: u32,
}

const DIR: u8 = 1;
/// Dans une zone « bruyante » (AppData, Program Files, dossiers cachés…) : exclu des récents.
const NOISY: u8 = 2;

/// Taille non lue (index d'une version précédente, dossier).
const INCONNUE: u8 = 255;

/// Taille sur une échelle logarithmique : 5 crans par doublement (0 = fichier vide).
fn code_taille(t: u64) -> u8 {
    if t == 0 { 0 } else { ((t as f64).log2() * 5.0).min(252.0) as u8 + 1 }
}

impl Node {
    fn is_dir(&self) -> bool {
        self.flags & DIR != 0
    }
}

/// Noms en minuscules seulement (Windows ne distingue pas la casse) : la vraie casse
/// n'est relue sur le disque que pour les quelques résultats affichés.
#[derive(Default)]
pub struct Data {
    lower: String,
    nodes: Vec<Node>,
    pub built: Option<SystemTime>,
}

pub struct Hit {
    pub path: PathBuf,
    pub is_dir: bool,
    pub name: String,
}

impl Data {
    fn push(&mut self, name: &str, is_dir: bool, parent: u32, mtime: u32, taille: u8) -> u32 {
        let off = self.lower.len() as u32;
        let low = name.to_lowercase();
        let len = low.len().min(u16::MAX as usize);
        let noisy = (parent != NONE && self.nodes[parent as usize].flags & NOISY != 0)
            || (is_dir && crate::recents::noisy_dir(&low))
            || (!is_dir && crate::recents::noisy_file(&low));
        self.lower.push_str(&low[..len]);
        self.lower.push('\u{0}'); // séparateur : une recherche ne déborde pas sur le nom suivant
        let flags = if is_dir { DIR } else { 0 } | if noisy { NOISY } else { 0 };
        self.nodes.push(Node { off, len: len as u16, flags, taille, parent, mtime });
        (self.nodes.len() - 1) as u32
    }

    /// Les `limit` fichiers modifiés le plus récemment (hors zones bruyantes), du plus récent au
    /// plus ancien : une passe sur les nœuds avec un tas de taille `limit`.
    pub fn recent(&self, limit: usize) -> Vec<(PathBuf, u32)> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let mut heap: BinaryHeap<Reverse<(u32, u32)>> = BinaryHeap::with_capacity(limit + 1);
        for (i, n) in self.nodes.iter().enumerate() {
            if n.flags != 0 || n.mtime == 0 {
                continue;
            }
            if heap.len() < limit {
                heap.push(Reverse((n.mtime, i as u32)));
            } else if heap.peek().map(|r| r.0.0 < n.mtime).unwrap_or(false) {
                heap.pop();
                heap.push(Reverse((n.mtime, i as u32)));
            }
        }
        let mut v: Vec<(u32, u32)> = heap.into_iter().map(|r| r.0).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.into_iter().map(|(m, i)| (self.path(i), m)).collect()
    }

    fn shrink(&mut self) {
        self.lower.shrink_to_fit();
        self.nodes.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Empreinte de la liste des noms (sans les dates) : l'index a-t-il changé ?
    fn names_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.lower.hash(&mut h);
        for n in &self.nodes {
            (n.parent, n.flags).hash(&mut h);
        }
        h.finish()
    }

    fn name(&self, i: u32) -> &str {
        let n = self.nodes[i as usize];
        &self.lower[n.off as usize..n.off as usize + n.len as usize]
    }

    fn path(&self, mut i: u32) -> PathBuf {
        let mut parts = Vec::new();
        while i != NONE {
            parts.push(self.name(i));
            i = self.nodes[i as usize].parent;
        }
        let mut p = PathBuf::new();
        for (k, part) in parts.iter().rev().enumerate() {
            if k == 0 {
                p.push(format!("{part}\\")); // racine « C: »
            } else {
                p.push(part);
            }
        }
        p
    }

    /// Les meilleurs résultats pour `query` (sous-chaîne, insensible à la casse ; filtres et
    /// jokers : voir `filtre.rs`).
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        if query.trim().len() < 2 || self.nodes.is_empty() {
            return vec![];
        }
        let f = Filtre::lire(query);
        if !f.simple() {
            return self.filtrer(&f, limit);
        }
        let q = f.texte;
        let finder = memchr::memmem::Finder::new(q.as_bytes());
        let hay = self.lower.as_bytes();
        let mut cands: Vec<(i32, u32)> = Vec::new();
        let mut last = NONE;
        for pos in finder.find_iter(hay) {
            // nœud qui contient cette position
            let idx = match self.nodes.binary_search_by_key(&(pos as u32), |n| n.off) {
                Ok(i) => i,
                Err(i) => i - 1,
            } as u32;
            if idx == last {
                continue;
            }
            last = idx;
            let start = self.nodes[idx as usize].off as usize;
            let nlen = self.nodes[idx as usize].len as i32;
            // préfixe > début de mot > ailleurs ; noms courts d'abord ; dossiers un peu avant
            let mut score = -nlen;
            if pos == start {
                score += 1000;
            } else if hay.get(pos - 1).map(|b| matches!(b, b' ' | b'_' | b'-' | b'.')).unwrap_or(false) {
                score += 400;
            }
            if nlen as usize == q.len() {
                score += 500;
            }
            if self.nodes[idx as usize].is_dir() {
                score += 50;
            }
            cands.push((score, idx));
            if cands.len() > 200_000 {
                break;
            }
        }
        cands.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        // Les meilleurs candidats : on pénalise ce qui est profond ou caché dans AppData / dossiers « . »
        cands.truncate(600);
        for (score, i) in cands.iter_mut() {
            let mut depth = 0;
            let mut j = self.nodes[*i as usize].parent;
            while j != NONE {
                depth += 1;
                j = self.nodes[j as usize].parent;
            }
            *score -= depth * 8;
            // Zone bruyante (AppData, Program Files, dossiers cachés…) : calculée à l'indexation.
            if self.nodes[*i as usize].flags & NOISY != 0 {
                *score -= 600;
            }
        }
        cands.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        cands
            .into_iter()
            .take(limit)
            .map(|(_, i)| Hit { path: self.path(i), is_dir: self.nodes[i as usize].is_dir(), name: self.name(i).to_string() })
            .collect()
    }

    /// Ce que l'index sait dire d'un nœud face au filtre : non, oui, ou à vérifier sur le disque
    /// (taille dans le même cran que la borne).
    fn passe(&self, i: usize, f: &Filtre) -> Option<bool> {
        let n = &self.nodes[i];
        let mut sur = true;
        if let Some((a, b)) = f.par_date() {
            // (minutes ; 0 = inconnue)
            if n.mtime == 0 || u64::from(n.mtime) < a / 60 || u64::from(n.mtime) > b / 60 {
                return None;
            }
        }
        if let Some((a, b)) = f.par_taille() {
            let (ca, cb) = (code_taille(a), code_taille(b));
            if n.is_dir() || n.taille != INCONNUE && (n.taille < ca || n.taille > cb) {
                return None;
            }
            sur = n.taille != INCONNUE && n.taille > ca && n.taille < cb;
        }
        f.nom_convient(self.name(i as u32), n.is_dir()).then_some(sur)
    }

    /// Recherche avec filtres. Avec du texte, même classement que d'habitude ; sans texte, le plus
    /// gros d'abord si on filtre par taille, sinon le plus récent (zones bruyantes à la fin).
    fn filtrer(&self, f: &Filtre, limit: usize) -> Vec<Hit> {
        use rayon::prelude::*;
        let texte = f.texte.as_bytes();
        let cle = |i: usize| {
            let n = &self.nodes[i];
            let rang = if texte.is_empty() {
                if f.par_taille().is_some() && n.taille != INCONNUE { i64::from(n.taille) } else { i64::from(n.mtime) }
            } else {
                // (préfixe, début de mot, ailleurs ; noms courts d'abord)
                let nom = self.name(i as u32).as_bytes();
                let pos = memchr::memmem::find(nom, texte).unwrap_or(0);
                let debut = pos > 0 && matches!(nom[pos - 1], b' ' | b'_' | b'-' | b'.');
                (if pos == 0 { 1000 } else if debut { 400 } else { 0 }) - nom.len() as i64
            };
            (n.flags & NOISY == 0, rang, i as u32)
        };
        // Un morceau de nom à chercher : une passe sur le texte, puis les filtres sur ce qu'elle
        // trouve. Sinon tous les nœuds, répartis sur les cœurs.
        let cherche = if texte.is_empty() { f.morceau().as_bytes() } else { texte };
        let mut cands: Vec<((bool, i64, u32), bool)> = if cherche.is_empty() {
            (0..self.nodes.len()).into_par_iter().with_min_len(50_000).filter_map(|i| Some((cle(i), self.passe(i, f)?))).collect()
        } else {
            let mut v = Vec::new();
            let mut dernier = usize::MAX;
            for pos in memchr::memmem::find_iter(self.lower.as_bytes(), cherche) {
                let i = self.nodes.partition_point(|n| n.off as usize <= pos) - 1;
                if i != dernier {
                    dernier = i;
                    if let Some(sur) = self.passe(i, f) {
                        v.push((cle(i), sur));
                    }
                }
            }
            v
        };
        const GARDES: usize = 600;
        if cands.len() > GARDES {
            cands.select_nth_unstable_by(GARDES, |a, b| b.0.cmp(&a.0));
            cands.truncate(GARDES);
        }
        cands.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let exact = |c: &((bool, i64, u32), bool)| {
            c.1 || std::fs::metadata(self.path(c.0.2)).is_ok_and(|m| f.par_taille().is_none_or(|(a, b)| m.len() >= a && m.len() <= b))
        };
        cands
            .into_iter()
            .filter(exact)
            .take(limit)
            .map(|((_, _, i), _)| Hit { path: self.path(i), is_dir: self.nodes[i as usize].is_dir(), name: self.name(i).to_string() })
            .collect()
    }

    // ---- sauvegarde ----
    fn save(&self, file: &Path) -> std::io::Result<()> {
        use std::io::Write;
        let tmp = file.with_extension("tmp");
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        w.write_all(b"EXPLIDX3")?;
        w.write_all(&(self.nodes.len() as u32).to_le_bytes())?;
        for (i, n) in self.nodes.iter().enumerate() {
            w.write_all(&n.parent.to_le_bytes())?;
            w.write_all(&[n.is_dir() as u8])?;
            w.write_all(&n.mtime.to_le_bytes())?;
            w.write_all(&[n.taille])?;
            let name = self.name(i as u32).as_bytes();
            w.write_all(&(name.len() as u16).to_le_bytes())?;
            w.write_all(name)?;
        }
        w.flush()?;
        drop(w);
        std::fs::rename(tmp, file)
    }

    fn load(file: &Path) -> Option<Data> {
        let b = std::fs::read(file).ok()?;
        // v1 : sans date, v2 : sans taille (lus quand même, complétés au prochain parcours).
        let version = match b.get(..8)? {
            b"EXPLIDX3" => 3,
            b"EXPLIDX2" => 2,
            b"EXPLIDX1" => 1,
            _ => return None,
        };
        let n = u32::from_le_bytes(b.get(8..12)?.try_into().ok()?) as usize;
        let mut d = Data::default();
        d.nodes.reserve(n);
        let mut k = 12;
        for _ in 0..n {
            let parent = u32::from_le_bytes(b.get(k..k + 4)?.try_into().ok()?);
            let is_dir = *b.get(k + 4)? != 0;
            k += 5;
            let mtime = if version >= 2 {
                k += 4;
                u32::from_le_bytes(b.get(k - 4..k)?.try_into().ok()?)
            } else {
                0
            };
            let taille = if version >= 3 {
                k += 1;
                *b.get(k - 1)?
            } else {
                INCONNUE
            };
            let len = u16::from_le_bytes(b.get(k..k + 2)?.try_into().ok()?) as usize;
            let name = std::str::from_utf8(b.get(k + 2..k + 2 + len)?).ok()?;
            if parent != NONE && parent as usize >= d.nodes.len() {
                return None; // fichier abîmé
            }
            d.push(name, is_dir, parent, mtime, taille);
            k += 2 + len;
        }
        d.built = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        d.shrink();
        Some(d)
    }
}

#[derive(Clone)]
pub struct Index {
    pub data: Arc<RwLock<Data>>,
    pub scanning: Arc<std::sync::atomic::AtomicBool>,
    /// Réveille le fil ; quand la dernière copie de `Index` disparaît (réglage coupé), il s'arrête et
    /// rend la mémoire.
    pub reveil: crossbeam_channel::Sender<()>,
}

fn index_file() -> Option<PathBuf> {
    // (en mode test : dossier « FilesTest », jamais l'index de l'utilisateur)
    Some(socle::paths::cache_dir(crate::app::app_name()).join("index.bin"))
}

impl Index {
    /// On va s'en servir (« Aller à », Récents) : relu s'il date un peu.
    pub fn demander(&self) {
        let _ = self.reveil.try_send(());
    }

    /// Charge l'index sauvegardé ; relit les disques quand il a 6 h (ou `UTILE` si on s'en sert), en
    /// priorité basse : un jeu ou une copie passent devant.
    pub fn start(ctx: &egui::Context) -> Index {
        let data = Arc::new(RwLock::new(Data::default()));
        let scanning = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d2, s2, ctx) = (data.clone(), scanning.clone(), ctx.clone());
        let (reveil, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("index".into())
            .spawn(move || {
                if let Some(f) = index_file() {
                    if let Some(mut d) = Data::load(&f) {
                        d.built = std::fs::metadata(f.with_extension("lu")).and_then(|m| m.modified()).ok().max(d.built);
                        if let Ok(mut w) = d2.write() {
                            *w = d;
                        }
                        ctx.request_repaint();
                    }
                }
                loop {
                    // Attendre son heure (ou qu'on en ait besoin).
                    loop {
                        let age = d2.read().ok().and_then(|d| d.built).and_then(|t| t.elapsed().ok()).unwrap_or(RESCAN);
                        match rx.recv_timeout(RESCAN.saturating_sub(age)) {
                            Err(RecvTimeoutError::Disconnected) => return,
                            Err(RecvTimeoutError::Timeout) => break,
                            Ok(()) if age >= UTILE => break,
                            Ok(()) => {}
                        }
                    }
                    s2.store(true, std::sync::atomic::Ordering::Relaxed);
                    // Réserve à la taille de l'index précédent : pas de réallocations en cours de route.
                    let (hint_nodes, hint_text, old_sig) =
                        d2.read().map(|d| (d.nodes.len(), d.lower.len(), d.names_signature())).unwrap_or((0, 0, 0));
                    priorite(true);
                    let fresh = scan_all(hint_nodes, hint_text, &|| matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
                    priorite(false);
                    let Some(fresh) = fresh else { return }; // (coupé entre-temps)
                    if let Some(f) = index_file() {
                        if let Some(dir) = f.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let age = std::fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                        if fresh.names_signature() != old_sig || age.map(|a| a > REWRITE_DATES).unwrap_or(true) {
                            let _ = fresh.save(&f);
                        }
                        // (date de la lecture, même quand rien n'a changé et que l'index n'est pas réécrit)
                        let _ = std::fs::write(f.with_extension("lu"), b"");
                    }
                    if let Ok(mut w) = d2.write() {
                        *w = fresh;
                    }
                    s2.store(false, std::sync::atomic::Ordering::Relaxed);
                    ctx.request_repaint();
                }
            })
            .ok();
        Index { data, scanning, reveil }
    }
}

/// Racines des disques fixes (`C:\`, `D:\`…).
pub fn fixed_roots() -> Vec<PathBuf> {
    crate::fsx::drives().into_iter().map(|d| d.root).filter(|r| is_fixed(r)).collect()
}

/// Parcourt tous les disques fixes.
fn scan_all(hint_nodes: usize, hint_text: usize, arret: &dyn Fn() -> bool) -> Option<Data> {
    let mut d = Data::default();
    d.nodes.reserve(hint_nodes + hint_nodes / 50);
    d.lower.reserve(hint_text + hint_text / 50);
    for drive in crate::fsx::drives() {
        if !is_fixed(&drive.root) {
            continue;
        }
        let label = drive.label.clone(); // « C: »
        let root = d.push(&label, true, NONE, 0, INCONNUE);
        let mut stack: Vec<(PathBuf, u32)> = vec![(drive.root.clone(), root)];
        while let Some((dir, id)) = stack.pop() {
            if arret() {
                return None;
            }
            for (name, is_dir, mtime, taille) in list_names(&dir) {
                // Système, corbeilles, git et builds : pas indexés (voir fsx::is_system_dir / is_build_dir).
                if is_dir && { let low = name.to_lowercase(); crate::fsx::is_system_dir(&low) || crate::fsx::is_build_dir(&low) } {
                    continue;
                }
                let child = d.push(&name, is_dir, id, mtime, taille);
                if is_dir {
                    stack.push((dir.join(&name), child));
                }
            }
            // Ne pas monopoliser le disque : petite pause de temps en temps.
            if d.nodes.len() % 50_000 < 64 {
                std::thread::yield_now();
            }
        }
    }
    d.built = Some(SystemTime::now());
    d.shrink();
    Some(d)
}

/// Processeur et disque en arrière-plan pour ce fil, le temps de lire les disques.
fn priorite(basse: bool) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END};
    unsafe { SetThreadPriority(GetCurrentThread(), if basse { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_MODE_BACKGROUND_END }) };
}

/// Chemin avec sa vraie casse (lue sur le disque) ; sinon tel quel.
pub fn real_case(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => {
            let s = c.to_string_lossy();
            PathBuf::from(s.strip_prefix(r"\\?\").map(|x| x.to_string()).unwrap_or_else(|| s.into_owned()))
        }
        Err(_) => p.to_path_buf(),
    }
}

#[cfg(windows)]
fn is_fixed(root: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let w: Vec<u16> = root.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetDriveTypeW(w.as_ptr()) == 3 } // DRIVE_FIXED
}
#[cfg(not(windows))]
fn is_fixed(_root: &Path) -> bool {
    true
}

/// Noms d'un dossier (sans suivre les liens/jonctions), avec leur date en minutes et leur taille.
#[cfg(windows)]
fn list_names(dir: &Path) -> Vec<(String, bool, u32, u8)> {
    let mut out = Vec::new();
    crate::fsx::for_each_entry(dir, |e| {
        if !e.is_link {
            let name = String::from_utf16_lossy(e.name);
            // les coffres ne sont jamais indexés (recherche globale, « Aller à »)
            if e.is_dir || !crate::coffre::est_coffre(Path::new(&name)) {
                out.push((name, e.is_dir, filetime_minutes(e.write_time), if e.is_dir { INCONNUE } else { code_taille(e.size) }));
            }
        }
    });
    out
}

#[cfg(not(windows))]
fn list_names(dir: &Path) -> Vec<(String, bool, u32, u8)> {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir(), 0, INCONNUE)).collect())
        .unwrap_or_default()
}

/// FILETIME (100 ns depuis 1601) → minutes depuis 1970.
fn filetime_minutes(ft: u64) -> u32 {
    const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
    (ft / 10_000_000).saturating_sub(EPOCH_DIFF_SECS).checked_div(60).unwrap_or(0).min(u32::MAX as u64) as u32
}

#[cfg(test)]
pub fn scan_dir_for_test(root: &Path) -> Data {
    let mut d = Data::default();
    let r = d.push(root.to_string_lossy().trim_end_matches('\\'), true, NONE, 0, INCONNUE);
    let mut stack = vec![(root.to_path_buf(), r)];
    while let Some((dir, id)) = stack.pop() {
        for (name, is_dir, mtime, taille) in list_names(&dir) {
            let c = d.push(&name, is_dir, id, mtime, taille);
            if is_dir {
                stack.push((dir.join(&name), c));
            }
        }
    }
    d
}

#[cfg(test)]
pub fn roundtrip(d: &Data, file: &Path) -> Option<Data> {
    d.save(file).ok()?;
    Data::load(file)
}

#[cfg(test)]
pub fn full_scan_for_test() -> (Data, Duration) {
    let t0 = Instant::now();
    let d = scan_all(0, 0, &|| false).unwrap();
    let t = t0.elapsed();
    (d, t)
}

#[cfg(test)]
impl Data {
    /// Mémoire occupée (approximative).
    pub fn mem_bytes(&self) -> usize {
        self.lower.capacity() + self.nodes.capacity() * std::mem::size_of::<Node>()
    }
}
