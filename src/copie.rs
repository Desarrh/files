//! Copie de fichiers et de dossiers, et déplacement d'un disque à l'autre.
//! - tout est listé d'abord (avancement en octets, place vérifiée), puis copié par plusieurs fils :
//!   les petits fichiers à huit, les gros un par un ;
//! - un fichier refusé n'arrête pas les autres ;
//! - un gros fichier s'appelle « nom.partiel » jusqu'à son dernier octet : coupé en route (Files
//!   fermé, courant coupé), il n'a jamais l'air complet ;
//! - déplacer n'efface que ce qui a été copié et n'a pas changé depuis. Un élément qui ne passe pas
//!   en entier reste entier à sa place, sans copie à moitié faite de l'autre côté.
use std::collections::HashSet;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::{AcqRel, Relaxed}};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const FILS: usize = 8;
/// À partir de cette taille, un seul fichier à la fois (un disque dur s'essoufflerait à plusieurs).
const GROS: u64 = 16 << 20;
/// À partir de cette taille, « .partiel » jusqu'à la fin.
const PARTIEL: u64 = 1 << 20;

/// À copier ou à déplacer ; `dst` est la place exacte (libre), pas le dossier d'arrivée.
pub struct Element {
    pub src: PathBuf,
    pub dst: PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Copier,
    Deplacer,
}

#[derive(Clone, Default, Debug)]
pub struct Avance {
    pub fait: usize,
    /// 0 : pas encore compté.
    pub total: usize,
    pub octets: u64,
    pub octets_total: u64,
    pub nom: String,
}

impl Avance {
    /// Où on en est, de 0 à 1 : en octets s'ils sont connus.
    pub fn part(&self) -> f32 {
        if self.octets_total > 0 {
            (self.octets as f64 / self.octets_total as f64) as f32
        } else {
            self.fait as f32 / self.total.max(1) as f32
        }
    }
}

pub struct Refus {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub elem: usize,
    pub err: io::Error,
}

#[derive(Default)]
pub struct Bilan {
    /// Éléments arrivés (copie : même en partie ; déplacement : en entier).
    pub faits: Vec<usize>,
    pub refus: Vec<Refus>,
    /// Déplacement : (élément, nombre de fichiers laissés à l'origine, écrits entre-temps).
    pub restes: Vec<(usize, usize)>,
    pub annule: bool,
    /// Place manquante : (nécessaire, libre). Rien n'a été fait.
    pub place: Option<(u64, u64)>,
}

struct Fichier {
    de: PathBuf,
    vers: PathBuf,
    taille: u64,
    elem: usize,
    fait: AtomicBool,
    /// (taille, date) juste avant la copie : a-t-il changé depuis ?
    etat: OnceLock<(u64, u64)>,
}

struct Dossier {
    de: PathBuf,
    vers: PathBuf,
    attributs: u32,
    modifie: Option<std::time::SystemTime>,
}

struct Lien {
    de: PathBuf,
    vers: PathBuf,
}

#[derive(Default)]
struct Suivi {
    dossiers: Vec<Dossier>,
    liens: Vec<Lien>,
    fichiers: std::ops::Range<usize>,
    restants: AtomicUsize,
    rate: AtomicBool,
}

// ---------- Outils ----------

/// Chemin pour les fonctions de Windows : `\\?\` (plus de 260 caractères), barres redressées
/// (« J:/Projets » n'existe pas derrière ce préfixe), zéro final.
pub fn large(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    crate::fsx::verbatim(p).as_os_str().encode_wide().chain([0]).collect()
}

/// Renomme sans jamais écraser, et sans jamais copier d'un disque à l'autre.
pub fn renommer(de: &Path, vers: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    if unsafe { MoveFileExW(large(de).as_ptr(), large(vers).as_ptr(), 0) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn autre_disque(e: &io::Error) -> bool {
    e.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
}

/// Le disque ne suit plus (plein, débranché, protégé) : inutile d'essayer les fichiers suivants.
fn fatal(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(19 | 21 | 39 | 53 | 55 | 59 | 64 | 67 | 112 | 121 | 433 | 1006 | 1110 | 1167))
}

/// Ce qui n'a pas marché, en peu de mots.
pub fn raison(e: &io::Error) -> String {
    use socle::tr;
    match e.raw_os_error() {
        Some(2 | 3) => tr!("introuvable").into(),
        Some(5) => tr!("accès refusé").into(),
        Some(19) => tr!("disque protégé en écriture").into(),
        Some(32 | 33 | 1224) => tr!("utilisé par un autre programme").into(),
        Some(39 | 112) => tr!("disque plein").into(),
        Some(80 | 183) => tr!("existe déjà").into(),
        Some(206) => tr!("chemin trop long").into(),
        Some(21 | 53 | 55 | 59 | 64 | 67 | 121 | 433 | 1006 | 1110 | 1167) => tr!("disque introuvable").into(),
        _ => e.to_string(),
    }
}

fn effacer(p: &Path) -> io::Result<()> {
    std::fs::remove_file(p).or_else(|e| {
        lecture_seule_retiree(p, e)?;
        std::fs::remove_file(p)
    })
}

fn retirer_dossier(p: &Path) -> io::Result<()> {
    std::fs::remove_dir(p).or_else(|e| {
        lecture_seule_retiree(p, e)?;
        std::fs::remove_dir(p)
    })
}

/// Élément en lecture seule : Windows refuse de l'effacer. Attribut retiré, sinon `e` ressort.
fn lecture_seule_retiree(p: &Path, e: io::Error) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    match std::fs::symlink_metadata(p) {
        Ok(m) if e.raw_os_error() == Some(5) && m.file_attributes() & 1 != 0 => {
            unsafe { SetFileAttributesW(large(p).as_ptr(), (m.file_attributes() & !1).max(0x80)) };
            Ok(())
        }
        _ => Err(e),
    }
}

/// Taille et date, lues avec le droit d'effacer : un fichier retenu par un programme est refusé ici,
/// avant d'avoir copié quoi que ce soit.
fn etat_effacable(p: &Path) -> io::Result<(u64, u64)> {
    const DELETE: u32 = 0x0001_0000;
    const LIRE_ATTRIBUTS: u32 = 0x80;
    let m = std::fs::OpenOptions::new().access_mode(DELETE | LIRE_ATTRIBUTS).share_mode(7).open(p)?.metadata()?;
    Ok((m.file_size(), m.last_write_time()))
}

fn partiel(p: &Path) -> PathBuf {
    let nom = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if nom.encode_utf16().count() > 240 {
        return p.to_path_buf(); // (pas la place d'allonger le nom)
    }
    (1..).map(|i| p.with_file_name(if i == 1 { format!("{nom}.partiel") } else { format!("{nom} ({i}).partiel") })).find(|c| c.symlink_metadata().is_err()).unwrap()
}

struct Avancer<'a> {
    octets: &'a AtomicU64,
    arret: &'a dyn Fn() -> bool,
    vu: AtomicU64,
}

unsafe extern "system" fn a_chaque_bloc(_: i64, fait: i64, _: i64, _: i64, _: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void, data: *const core::ffi::c_void) -> u32 {
    let a = unsafe { &*(data as *const Avancer) };
    let fait = fait.max(0) as u64;
    a.octets.fetch_add(fait.saturating_sub(a.vu.swap(fait, Relaxed)), Relaxed);
    if (a.arret)() { 1 } else { 0 } // PROGRESS_CANCEL (Windows efface le morceau écrit)
}

/// Copie un fichier (attributs, dates, flux) sans jamais écraser `vers`.
fn copier(de: &Path, vers: &Path, taille: u64, octets: &AtomicU64, arret: &dyn Fn() -> bool) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{COPY_FILE_FAIL_IF_EXISTS, CopyFileExW};
    let cible = if taille >= PARTIEL { partiel(vers) } else { vers.to_path_buf() };
    let a = Avancer { octets, arret, vu: AtomicU64::new(0) };
    let ok = unsafe { CopyFileExW(large(de).as_ptr(), large(&cible).as_ptr(), Some(a_chaque_bloc), &a as *const Avancer as *const _, std::ptr::null_mut(), COPY_FILE_FAIL_IF_EXISTS) };
    let r = if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
    // (compte juste, même refusé ou coupé)
    let vu = a.vu.load(Relaxed);
    octets.fetch_add(taille.saturating_sub(vu), Relaxed);
    if let Err(e) = r {
        if !matches!(e.raw_os_error(), Some(80 | 183)) {
            let _ = effacer(&cible);
        }
        return Err(e);
    }
    if cible != vers {
        renommer(&cible, vers).inspect_err(|_| {
            let _ = effacer(&cible);
        })?;
    }
    Ok(())
}

/// Recrée un lien ou une jonction de l'autre côté (même cible).
fn recreer_lien(de: &Path, vers: &Path) -> io::Result<()> {
    use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
    let cible = std::fs::read_link(de)?;
    if !std::fs::symlink_metadata(de)?.file_type().is_symlink_dir() {
        return symlink_file(&cible, vers);
    }
    // Lien symbolique : droit réservé (mode développeur). Une jonction, elle, est permise à tous.
    symlink_dir(&cible, vers).or_else(|e| {
        if !cible.is_absolute() {
            return Err(e);
        }
        crate::synchro::junction(vers, &cible).map_err(io::Error::other)
    })
}

fn retirer_lien(p: &Path) -> io::Result<()> {
    use std::os::windows::fs::FileTypeExt;
    if std::fs::symlink_metadata(p)?.file_type().is_symlink_dir() { std::fs::remove_dir(p) } else { std::fs::remove_file(p) }
}

// ---------- Travail ----------

pub fn lancer(elems: &[Element], mode: Mode, cancel: &AtomicBool, avancer: &dyn Fn(&Avance)) -> Bilan {
    let mut bilan = Bilan::default();
    let mut suivis: Vec<Suivi> = Vec::with_capacity(elems.len());
    let mut fichiers: Vec<Fichier> = Vec::new();
    let mut quand = std::time::Instant::now();
    for (i, e) in elems.iter().enumerate() {
        let mut s = Suivi { fichiers: fichiers.len()..fichiers.len(), ..Default::default() };
        lister(e, i, mode, cancel, &mut s, &mut fichiers, &mut bilan.refus, &mut || {
            if quand.elapsed() > Duration::from_millis(100) {
                quand = std::time::Instant::now();
                avancer(&Avance { nom: nom_de(&e.src), ..Default::default() });
            }
        });
        s.fichiers.end = fichiers.len();
        suivis.push(s);
    }
    if cancel.load(Relaxed) {
        bilan.annule = true;
        return bilan;
    }
    let octets_total: u64 = fichiers.iter().map(|f| f.taille).sum();
    if let Some(libre) = elems.first().and_then(|e| e.dst.parent()).and_then(crate::ops::free_space) {
        if octets_total > libre {
            bilan.place = Some((octets_total, libre));
            return bilan;
        }
    }

    // Dossiers d'abord (chaque parent avant ses enfants).
    let mut sans: HashSet<PathBuf> = HashSet::new();
    for (i, s) in suivis.iter().enumerate() {
        for d in &s.dossiers {
            if d.vers.parent().is_some_and(|p| sans.contains(p)) {
                sans.insert(d.vers.clone());
            } else if let Err(err) = std::fs::create_dir(&d.vers) {
                bilan.refus.push(Refus { src: d.de.clone(), dst: d.vers.clone(), elem: i, err });
                sans.insert(d.vers.clone());
            }
        }
    }
    if mode == Mode::Deplacer {
        for (i, s) in suivis.iter().enumerate() {
            for l in s.liens.iter().filter(|l| !l.vers.parent().is_some_and(|p| sans.contains(p))) {
                if let Err(err) = recreer_lien(&l.de, &l.vers) {
                    bilan.refus.push(Refus { src: l.de.clone(), dst: l.vers.clone(), elem: i, err });
                }
            }
        }
    }
    for r in &bilan.refus {
        suivis[r.elem].rate.store(true, Relaxed);
    }

    let (mut petits, mut gros) = (Vec::new(), Vec::new());
    for (i, f) in fichiers.iter().enumerate() {
        if !sans.is_empty() && f.vers.parent().is_some_and(|p| sans.contains(p)) {
            continue; // (dossier déjà signalé)
        }
        suivis[f.elem].restants.fetch_add(1, Relaxed);
        if f.taille >= GROS { gros.push(i) } else { petits.push(i) }
    }
    let total = petits.len() + gros.len();
    let (fait, octets, courant) = (AtomicUsize::new(0), AtomicU64::new(0), AtomicUsize::new(usize::MAX));
    let (rang_petit, rang_gros) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let arret = AtomicBool::new(false);
    let refus = Mutex::new(std::mem::take(&mut bilan.refus));
    let finis: Mutex<(Vec<usize>, Vec<(usize, usize)>)> = Default::default();
    let stop = || cancel.load(Relaxed) || arret.load(Relaxed);

    let terminer = |i: usize| {
        if mode == Mode::Copier {
            return;
        }
        let (s, r) = (&suivis[i], &mut Vec::new());
        if s.rate.load(Relaxed) {
            defaire(s, &fichiers);
            return;
        }
        habiller(s, mode);
        let laisses = retirer_source(i, s, &fichiers, &elems[i].src, r);
        let mut f = finis.lock().unwrap_or_else(|e| e.into_inner());
        f.0.push(i);
        if laisses > 0 {
            f.1.push((i, laisses));
        }
        refus.lock().unwrap_or_else(|e| e.into_inner()).append(r);
    };
    let un = |i: usize| {
        let f = &fichiers[i];
        courant.store(i, Relaxed);
        let r = match mode {
            // (son dossier ne passera pas en entier : rien à copier pour rien)
            Mode::Deplacer if suivis[f.elem].rate.load(Relaxed) => {
                octets.fetch_add(f.taille, Relaxed);
                fait.fetch_add(1, Relaxed);
                if suivis[f.elem].restants.fetch_sub(1, AcqRel) == 1 && !stop() {
                    terminer(f.elem);
                }
                return;
            }
            Mode::Deplacer => etat_effacable(&f.de).map(|e| {
                let _ = f.etat.set(e);
            }),
            Mode::Copier => Ok(()),
        };
        match r.and_then(|()| copier(&f.de, &f.vers, f.taille, &octets, &stop)) {
            Ok(()) => f.fait.store(true, Relaxed),
            Err(_) if stop() => suivis[f.elem].rate.store(true, Relaxed),
            Err(err) => {
                // Chemin introuvable : le fichier, ou tout le disque ?
                let e = &elems[f.elem];
                let perdu = matches!(err.raw_os_error(), Some(2 | 3)) && (!e.src.exists() || !e.dst.parent().is_some_and(Path::exists));
                if fatal(&err) || perdu {
                    arret.store(true, Relaxed);
                }
                suivis[f.elem].rate.store(true, Relaxed);
                refus.lock().unwrap_or_else(|e| e.into_inner()).push(Refus { src: f.de.clone(), dst: f.vers.clone(), elem: f.elem, err });
            }
        }
        fait.fetch_add(1, Relaxed);
        if suivis[f.elem].restants.fetch_sub(1, AcqRel) == 1 && !stop() {
            terminer(f.elem);
        }
    };
    let travailler = |premier: bool| {
        while premier && !stop() {
            let Some(&i) = gros.get(rang_gros.fetch_add(1, Relaxed)) else { break };
            un(i);
        }
        while !stop() {
            let Some(&i) = petits.get(rang_petit.fetch_add(1, Relaxed)) else { break };
            un(i);
        }
    };
    let point = || {
        let i = courant.load(Relaxed);
        let nom = fichiers.get(i).map(|f| nom_de(&f.de)).unwrap_or_default();
        avancer(&Avance { fait: fait.load(Relaxed), total, octets: octets.load(Relaxed).min(octets_total), octets_total, nom });
    };
    // (dossiers vides et liens seuls : rien à attendre)
    for (i, s) in suivis.iter().enumerate() {
        if s.restants.load(Relaxed) == 0 && !stop() {
            terminer(i);
        }
    }
    if total > 0 {
        point();
        std::thread::scope(|sc| {
            let (tx, rx) = crossbeam_channel::bounded::<()>(0);
            for k in 0..FILS.min(total) {
                let (tx, travailler) = (tx.clone(), &travailler);
                sc.spawn(move || {
                    travailler(k == 0);
                    drop(tx);
                });
            }
            drop(tx);
            while let Err(crossbeam_channel::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(60)) {
                point();
            }
        });
    }

    bilan.annule = cancel.load(Relaxed);
    let (mut faits, restes) = finis.into_inner().unwrap_or_else(|e| e.into_inner());
    match mode {
        Mode::Copier => {
            for (i, s) in suivis.iter().enumerate() {
                habiller(s, mode);
                if elems[i].dst.symlink_metadata().is_ok() {
                    faits.push(i);
                }
            }
        }
        // Arrêté en route : ce qui n'est pas passé en entier est retiré de l'arrivée.
        Mode::Deplacer if stop() => {
            let passes: HashSet<usize> = faits.iter().copied().collect();
            for (i, s) in suivis.iter().enumerate() {
                if !passes.contains(&i) {
                    defaire(s, &fichiers);
                }
            }
        }
        Mode::Deplacer => {}
    }
    faits.sort_unstable();
    bilan.faits = faits;
    bilan.restes = restes;
    bilan.refus = refus.into_inner().unwrap_or_else(|e| e.into_inner());
    bilan
}

fn nom_de(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn lister(e: &Element, elem: usize, mode: Mode, cancel: &AtomicBool, s: &mut Suivi, fichiers: &mut Vec<Fichier>, refus: &mut Vec<Refus>, vivre: &mut dyn FnMut()) {
    let non = |src: &Path, dst: &Path, err| Refus { src: src.to_path_buf(), dst: dst.to_path_buf(), elem, err };
    // L'élément choisi est suivi s'il s'agit d'un lien qu'on copie ; déplacé, le lien reste un lien.
    let m = match mode {
        Mode::Copier => std::fs::metadata(&e.src),
        Mode::Deplacer => std::fs::symlink_metadata(&e.src),
    };
    let m = match m {
        Ok(m) => m,
        Err(err) => return refus.push(non(&e.src, &e.dst, err)),
    };
    let fichier = |de: PathBuf, vers: PathBuf, taille| Fichier { de, vers, taille, elem, fait: AtomicBool::new(false), etat: OnceLock::new() };
    if m.file_type().is_symlink() {
        return s.liens.push(Lien { de: e.src.clone(), vers: e.dst.clone() });
    }
    if !m.is_dir() {
        return fichiers.push(fichier(e.src.clone(), e.dst.clone(), m.len()));
    }
    let mut pile = vec![(e.src.clone(), e.dst.clone(), m)];
    while let Some((de, vers, m)) = pile.pop() {
        if cancel.load(Relaxed) {
            return;
        }
        vivre();
        match std::fs::read_dir(&de) {
            Err(err) => refus.push(non(&de, &vers, err)),
            Ok(rd) => {
                for x in rd {
                    let (x, m) = match x.and_then(|x| x.metadata().map(|m| (x, m))) {
                        Ok(v) => v,
                        Err(err) => {
                            refus.push(non(&de, &vers, err));
                            continue;
                        }
                    };
                    let (a, b) = (x.path(), vers.join(x.file_name()));
                    // Liens et jonctions à l'intérieur : jamais suivis (sinon boucles, comme
                    // « Application Data » dans un profil, ou copie d'une cible énorme).
                    if m.file_type().is_symlink() {
                        if mode == Mode::Deplacer {
                            s.liens.push(Lien { de: a, vers: b });
                        }
                    } else if m.is_dir() {
                        pile.push((a, b, m));
                    } else {
                        fichiers.push(fichier(a, b, m.len()));
                    }
                }
            }
        }
        s.dossiers.push(Dossier { de, vers, attributs: m.file_attributes(), modifie: m.modified().ok() });
    }
}

/// Dossiers arrivés : mêmes attributs (caché, système, lecture seule) ; déplacés, même date aussi.
fn habiller(s: &Suivi, mode: Mode) {
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    const GARDES: u32 = 0x1 | 0x2 | 0x4 | 0x2000; // lecture seule, caché, système, non indexé
    for d in s.dossiers.iter().rev() {
        if let (Mode::Deplacer, Some(t)) = (mode, d.modifie) {
            const ECRIRE_ATTRIBUTS: u32 = 0x100;
            const DOSSIER: u32 = 0x0200_0000; // FILE_FLAG_BACKUP_SEMANTICS
            if let Ok(f) = std::fs::OpenOptions::new().access_mode(ECRIRE_ATTRIBUTS).custom_flags(DOSSIER).open(&d.vers) {
                let _ = f.set_times(std::fs::FileTimes::new().set_modified(t));
            }
        }
        if d.attributs & GARDES != 0 {
            unsafe { SetFileAttributesW(large(&d.vers).as_ptr(), d.attributs & GARDES) };
        }
    }
}

/// Retire de l'arrivée ce que ce déplacement y a mis, et rien d'autre.
fn defaire(s: &Suivi, fichiers: &[Fichier]) {
    for f in &fichiers[s.fichiers.clone()] {
        if f.fait.load(Relaxed) && f.de.symlink_metadata().is_ok() {
            let _ = effacer(&f.vers);
        }
    }
    for l in &s.liens {
        if l.de.symlink_metadata().is_ok() && l.vers.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = retirer_lien(&l.vers);
        }
    }
    for d in s.dossiers.iter().rev() {
        let _ = retirer_dossier(&d.vers);
    }
}

/// Efface l'original, fichier par fichier : seulement ceux qui sont arrivés et n'ont pas bougé
/// depuis. Renvoie le nombre de fichiers laissés (écrits entre-temps).
fn retirer_source(elem: usize, s: &Suivi, fichiers: &[Fichier], src: &Path, refus: &mut Vec<Refus>) -> usize {
    for f in &fichiers[s.fichiers.clone()] {
        match etat_effacable(&f.de) {
            Ok(e) if f.etat.get() == Some(&e) => {}
            Err(e) if matches!(e.raw_os_error(), Some(2 | 3)) => continue, // (effacé par un autre)
            _ => continue,
        }
        if let Err(err) = effacer(&f.de) {
            refus.push(Refus { src: f.de.clone(), dst: f.vers.clone(), elem, err });
        }
    }
    for l in &s.liens {
        let _ = retirer_lien(&l.de);
    }
    for d in s.dossiers.iter().rev() {
        let _ = retirer_dossier(&d.de);
    }
    // Ce qui reste : compté (au plus mille, c'est pour un message).
    let (mut n, mut pile) = (0usize, vec![src.to_path_buf()]);
    while let Some(p) = pile.pop() {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => pile.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path())),
            Ok(_) if n < 1000 => n += 1,
            _ => {}
        }
    }
    n.saturating_sub(refus.len())
}
