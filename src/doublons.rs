//! Recherche de fichiers identiques dans un dossier ou un disque.
//! 1. parcours : taille de chaque fichier (aucun contenu lu) ;
//! 2. même taille : empreinte du début et de la fin ;
//! 3. même empreinte : SHA-256 du fichier entier.
//!
//! Un seul fil, en mode « arrière-plan » de Windows (processeur, disque et mémoire en priorité
//! basse), annulable à chaque bloc. Les plus gros fichiers d'abord : les groupes qui rendent le
//! plus de place arrivent en premier. Les noms tiennent dans un seul tableau (≈ 75 octets par
//! fichier) et le parcours s'arrête à `LIMITE` fichiers.
//!
//! Jamais touchés : liens symboliques et jonctions, fichiers OneDrive « en ligne seulement » (les
//! lire les téléchargerait), coffres, fichiers vides, dossiers système. Un fichier à plusieurs noms
//! (lien physique) est montré une fois, et jamais proposé : le supprimer ne rendrait aucune place.
//!
//! `supprimer` compare encore chaque fichier, octet par octet, à la copie gardée juste avant la
//! Corbeille, et bloque toute écriture dans les deux pendant ce temps.
use crossbeam_channel::{Receiver, Sender, unbounded};
use sha2::{Digest, Sha256};
use socle::tr;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Au-delà, le parcours s'arrête et l'interface le dit (≈ 150 Mo de mémoire).
const LIMITE: usize = 2_000_000;
/// Début et fin lus à l'étape 2 ; un fichier qui tient dans les deux est lu en entier.
const BOUT: usize = 32 * 1024;
const BLOC: usize = 1 << 20;

/// Identité d'un fichier sur le disque, pour voir s'il a changé.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sig {
    pub taille: u64,
    /// FILETIME : centaines de nanosecondes depuis 1601.
    pub modifie: u64,
    volume: u32,
    id: u64,
}

pub struct Fichier {
    dossier: Arc<Path>,
    nom: Box<OsStr>,
    pub sig: Sig,
    cree: u64,
    /// Plusieurs noms pour ce même fichier : le supprimer ne libère rien.
    pub liens: bool,
    /// À mettre à la Corbeille.
    pub coche: bool,
}

impl Fichier {
    pub fn chemin(&self) -> PathBuf {
        self.dossier.join(&*self.nom)
    }
    pub fn nom(&self) -> std::borrow::Cow<'_, str> {
        self.nom.to_string_lossy()
    }
    pub fn dossier(&self) -> &Path {
        &self.dossier
    }
}

/// Fichiers au contenu identique.
pub struct Groupe {
    pub taille: u64,
    pub fichiers: Vec<Fichier>,
}

/// Quelle copie garder.
pub enum Garder<'a> {
    Ancien,
    Recent,
    /// Les copies rangées sous ce dossier ; les groupes qui n'y ont rien ne sont pas touchés.
    Dossier(&'a Path),
}

impl Groupe {
    /// Place rendue en ne gardant qu'une copie.
    pub fn gain(&self) -> u64 {
        let libres = self.fichiers.iter().filter(|f| !f.liens).count();
        self.taille * (libres - usize::from(libres == self.fichiers.len())) as u64
    }

    pub fn coches(&self) -> usize {
        self.fichiers.iter().filter(|f| f.coche).count()
    }

    /// Coche ou décoche. Refusé (`false`) s'il ne resterait aucune copie.
    pub fn cocher(&mut self, i: usize, oui: bool) -> bool {
        if oui && (self.fichiers[i].liens || self.fichiers.iter().enumerate().all(|(k, f)| k == i || f.coche)) {
            return false;
        }
        self.fichiers[i].coche = oui;
        true
    }

    pub fn garder(&mut self, regle: &Garder) {
        // (une copie Windows garde la date de modification : la date de création départage)
        let age = |i: &usize| (self.fichiers[*i].sig.modifie, self.fichiers[*i].cree);
        let n = self.fichiers.len();
        let un = |k: Option<usize>| (0..n).map(|i| Some(i) == k).collect::<Vec<bool>>();
        let garde = match regle {
            Garder::Ancien => un((0..n).min_by_key(age)),
            Garder::Recent => un((0..n).max_by_key(age)),
            Garder::Dossier(d) => {
                let v: Vec<bool> = self.fichiers.iter().map(|f| f.dossier().starts_with(d)).collect();
                if v.contains(&true) { v } else { return }
            }
        };
        for (f, g) in self.fichiers.iter_mut().zip(garde) {
            f.coche = !g && !f.liens;
        }
    }

    /// Ce qu'il faut mettre à la Corbeille, avec les copies gardées pour la dernière vérification.
    pub fn lot(&self) -> Option<Lot> {
        let pris = |c: bool| self.fichiers.iter().filter(|f| f.coche == c).map(|f| (f.chemin(), f.sig)).collect::<Vec<_>>();
        let l = Lot { garder: pris(false), retirer: pris(true) };
        (!l.retirer.is_empty() && !l.garder.is_empty()).then_some(l)
    }
}

pub struct Lot {
    pub garder: Vec<(PathBuf, Sig)>,
    pub retirer: Vec<(PathBuf, Sig)>,
}

impl Lot {
    /// (chemin, taille) des copies à jeter.
    pub fn a_jeter(&self) -> impl Iterator<Item = (&Path, u64)> {
        self.retirer.iter().map(|(p, s)| (p.as_path(), s.taille))
    }
}

/// Avancement, lu par l'interface.
#[derive(Default)]
pub struct Progres {
    pub fichiers: AtomicUsize,
    /// Octets des fichiers de même taille (0 pendant le parcours), et déjà jugés.
    pub total: AtomicU64,
    pub faits: AtomicU64,
    pub en_ligne: AtomicUsize,
    pub illisibles: AtomicUsize,
    pub limite: AtomicBool,
    pub fini: AtomicBool,
}

/// Recherche en cours ; l'abandonner l'arrête.
pub struct Recherche {
    pub progres: Arc<Progres>,
    pub rx: Receiver<Groupe>,
    pub stop: Arc<AtomicBool>,
}

impl Drop for Recherche {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// `tout` : entre aussi dans les dossiers de programmes et de code exclus par défaut.
pub fn demarrer(racine: PathBuf, tout: bool, ctx: egui::Context) -> Recherche {
    let (tx, rx) = unbounded();
    let (progres, stop) = (Arc::new(Progres::default()), Arc::new(AtomicBool::new(false)));
    let (p, s) = (progres.clone(), stop.clone());
    std::thread::spawn(move || {
        // (tests : sur un PC saturé, ce fil n'avance presque plus)
        if !cfg!(test) {
            arriere_plan();
        }
        chercher(&racine, tout, &p, &s, &tx);
        p.fini.store(true, Relaxed);
        ctx.request_repaint();
    });
    Recherche { progres, rx, stop }
}

/// Priorité basse du fil pour le processeur, le disque et la mémoire.
fn arriere_plan() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// Dossier où l'on n'entre pas. Système : jamais. Programmes, builds et dépôts : sauf si demandé.
fn exclu(parent: &Path, nom: &str, tout: bool) -> bool {
    let bas = nom.to_lowercase();
    // « windows » seulement à la racine d'un disque : ailleurs, c'est un dossier comme un autre
    let racine = parent.parent().is_none();
    if matches!(bas.as_str(), "$recycle.bin" | "system volume information" | "$windows.~bt" | "$winreagent") || (racine && bas == "windows") {
        return true;
    }
    let programmes = racine && matches!(bas.as_str(), "program files" | "program files (x86)" | "programdata" | "recovery");
    !tout && (programmes || bas == ".git" || bas == "appdata" || crate::fsx::is_build_dir(&bas))
}

/// Fichier ou dossier dont le contenu n'est pas sur ce PC : le lire le ferait télécharger.
fn en_ligne(attributs: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    attributs & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

fn est_coffre(nom: &[u16]) -> bool {
    let fin = b".coffre";
    nom.len() >= fin.len() && nom[nom.len() - fin.len()..].iter().zip(fin).all(|(&c, &f)| u8::try_from(c).is_ok_and(|c| c.eq_ignore_ascii_case(&f)))
}

/// Un fichier vu au parcours (24 octets ; son nom est dans `Parcours::noms`).
struct Vu {
    taille: u64,
    dossier: u32,
    nom: u32,
    long: u16,
}

#[derive(Default)]
struct Parcours {
    dossiers: Vec<Arc<Path>>,
    noms: Vec<u16>,
    fichiers: Vec<Vu>,
}

fn parcourir(racine: &Path, tout: bool, p: &Progres, stop: &AtomicBool) -> Parcours {
    use std::os::windows::ffi::OsStringExt;
    let mut r = Parcours::default();
    let mut pile = vec![racine.to_path_buf()];
    while let Some(d) = pile.pop() {
        if stop.load(Relaxed) {
            break;
        }
        if r.fichiers.len() >= LIMITE {
            p.limite.store(true, Relaxed);
            break;
        }
        let n = r.dossiers.len() as u32;
        let avant = r.fichiers.len();
        crate::fsx::for_each_entry(&d, |e| {
            if e.is_link || e.lien_fichier {
                return;
            }
            if en_ligne(e.attributs) {
                p.en_ligne.fetch_add(1, Relaxed);
                return;
            }
            if e.is_dir {
                let nom = std::ffi::OsString::from_wide(e.name);
                if !exclu(&d, &nom.to_string_lossy(), tout) {
                    pile.push(d.join(nom));
                }
                return;
            }
            if e.size == 0 || est_coffre(e.name) {
                return;
            }
            r.fichiers.push(Vu { taille: e.size, dossier: n, nom: r.noms.len() as u32, long: e.name.len() as u16 });
            r.noms.extend_from_slice(e.name);
        });
        if r.fichiers.len() > avant {
            r.dossiers.push(Arc::from(d));
            p.fichiers.store(r.fichiers.len(), Relaxed);
        }
    }
    r
}

fn chercher(racine: &Path, tout: bool, p: &Progres, stop: &AtomicBool, tx: &Sender<Groupe>) {
    use std::os::windows::ffi::OsStringExt;
    let Parcours { dossiers, noms, mut fichiers } = parcourir(racine, tout, p, stop);
    // tailles décroissantes, dans l'ordre du parcours ; les tailles uniques sont oubliées tout de suite
    fichiers.sort_unstable_by(|a, b| b.taille.cmp(&a.taille).then(a.nom.cmp(&b.nom)));
    let pareil = |a: Option<&Vu>, t: u64| a.is_some_and(|v| v.taille == t);
    let utile: Vec<bool> = fichiers.iter().enumerate().map(|(i, v)| pareil(i.checked_sub(1).and_then(|k| fichiers.get(k)), v.taille) || pareil(fichiers.get(i + 1), v.taille)).collect();
    let mut u = utile.into_iter();
    fichiers.retain(|_| u.next().unwrap_or_default());
    fichiers.shrink_to_fit();
    p.total.store(fichiers.iter().map(|f| f.taille).sum(), Relaxed);
    let mut tampon = vec![0u8; BLOC];
    for serie in fichiers.chunk_by(|a, b| a.taille == b.taille) {
        let taille = serie[0].taille;
        let mut ids = HashSet::new();
        let mut debuts: HashMap<[u8; 32], Vec<Fichier>> = HashMap::new();
        for v in serie {
            if stop.load(Relaxed) {
                return;
            }
            let nom = &noms[v.nom as usize..v.nom as usize + v.long as usize];
            let mut f = Fichier {
                dossier: dossiers[v.dossier as usize].clone(),
                nom: std::ffi::OsString::from_wide(nom).into_boxed_os_str(),
                sig: Sig { taille, modifie: 0, volume: 0, id: 0 },
                cree: 0,
                liens: false,
                coche: false,
            };
            let lu = ouvrir(&f.chemin(), TOUS).and_then(|mut h| {
                let i = infos(&h)?;
                (f.sig, f.cree, f.liens) = (i.sig, i.cree, i.liens);
                if i.en_ligne || i.sig.taille != taille {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                bouts(&mut h, taille, &mut tampon)
            });
            match lu {
                Ok(h) if ids.insert((f.sig.volume, f.sig.id)) => {
                    debuts.entry(h).or_default().push(f);
                    continue;
                }
                Ok(_) => {} // même fichier sous un autre nom : déjà compté
                Err(_) => {
                    p.illisibles.fetch_add(1, Relaxed);
                }
            }
            p.faits.fetch_add(taille, Relaxed);
        }
        for memes in debuts.into_values() {
            if memes.len() < 2 || taille <= 2 * BOUT as u64 {
                p.faits.fetch_add(taille * memes.len() as u64, Relaxed);
                envoyer(taille, memes, tx);
                continue;
            }
            let mut entiers: HashMap<[u8; 32], Vec<Fichier>> = HashMap::new();
            for f in memes {
                match entier(&f, &mut tampon, p, stop) {
                    Ok(h) => entiers.entry(h).or_default().push(f),
                    Err(_) if stop.load(Relaxed) => return,
                    Err(_) => {
                        p.illisibles.fetch_add(1, Relaxed);
                    }
                }
            }
            for g in entiers.into_values() {
                envoyer(taille, g, tx);
            }
        }
    }
}

fn envoyer(taille: u64, fichiers: Vec<Fichier>, tx: &Sender<Groupe>) {
    let g = Groupe { taille, fichiers };
    if g.fichiers.len() > 1 && g.gain() > 0 {
        let _ = tx.send(g);
    }
}

/// Partage avec les autres programmes : lecture 1, écriture 2, suppression 4.
const TOUS: u32 = 7;

fn ouvrir(p: &Path, partage: u32) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_OPEN_NO_RECALL (ne jamais télécharger)
    std::fs::OpenOptions::new().read(true).share_mode(partage).custom_flags(0x0800_0000 | 0x0010_0000).open(p)
}

struct Infos {
    sig: Sig,
    cree: u64,
    liens: bool,
    en_ligne: bool,
}

fn infos(f: &File) -> std::io::Result<Infos> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let u = |h: u32, b: u32| (u64::from(h) << 32) | u64::from(b);
    Ok(Infos {
        sig: Sig {
            taille: u(i.nFileSizeHigh, i.nFileSizeLow),
            modifie: u(i.ftLastWriteTime.dwHighDateTime, i.ftLastWriteTime.dwLowDateTime),
            volume: i.dwVolumeSerialNumber,
            id: u(i.nFileIndexHigh, i.nFileIndexLow),
        },
        cree: u(i.ftCreationTime.dwHighDateTime, i.ftCreationTime.dwLowDateTime),
        liens: i.nNumberOfLinks > 1,
        en_ligne: en_ligne(i.dwFileAttributes),
    })
}

/// Empreinte du début et de la fin (du fichier entier s'il tient dans les deux).
fn bouts(f: &mut File, taille: u64, tampon: &mut [u8]) -> std::io::Result<[u8; 32]> {
    let b = &mut tampon[..taille.min(2 * BOUT as u64) as usize];
    if taille <= 2 * BOUT as u64 {
        f.read_exact(b)?;
    } else {
        f.read_exact(&mut b[..BOUT])?;
        f.seek(SeekFrom::End(-(BOUT as i64)))?;
        f.read_exact(&mut b[BOUT..])?;
    }
    Ok(Sha256::digest(b).into())
}

fn entier(f: &Fichier, tampon: &mut [u8], p: &Progres, stop: &AtomicBool) -> std::io::Result<[u8; 32]> {
    let mut lu = 0u64;
    let mut lire = || {
        let mut h = ouvrir(&f.chemin(), TOUS)?;
        let mut s = Sha256::new();
        loop {
            if stop.load(Relaxed) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = h.read(tampon)?;
            if n == 0 {
                break;
            }
            s.update(&tampon[..n]);
            lu += n as u64;
            p.faits.fetch_add(n as u64, Relaxed);
        }
        // modifié pendant la lecture : l'empreinte ne vaut rien
        if infos(&h)?.sig != f.sig { Err(std::io::ErrorKind::InvalidData.into()) } else { Ok(s.finalize().into()) }
    };
    let r = lire();
    if r.is_err() {
        p.faits.fetch_add(f.sig.taille.saturating_sub(lu), Relaxed);
    }
    r
}

/// Bilan d'une suppression.
#[derive(Default)]
pub struct Bilan {
    pub jetes: Vec<PathBuf>,
    /// Changés, occupés ou introuvables depuis la recherche : laissés en place.
    pub gardes: usize,
    pub erreurs: Vec<String>,
}

/// Met à la Corbeille (`jeter`) les fichiers de chaque lot, après une dernière comparaison octet
/// par octet avec une copie gardée. Les deux fichiers restent ouverts, écriture interdite aux
/// autres programmes, jusqu'à la fin de la mise à la Corbeille.
pub fn supprimer(lots: &[Lot], cancel: &AtomicBool, progres: &dyn Fn(usize, usize, &Path), jeter: &dyn Fn(&[PathBuf]) -> Result<(), String>) -> Bilan {
    const ENSEMBLE: usize = 100;
    let total = lots.iter().map(|l| l.retirer.len()).sum();
    let mut b = Bilan::default();
    let mut fait = 0;
    let mut prets: Vec<PathBuf> = Vec::new();
    let mut tenus: Vec<File> = Vec::new();
    let vider = |prets: &mut Vec<PathBuf>, tenus: &mut Vec<File>, b: &mut Bilan| {
        if !prets.is_empty() {
            if let Err(e) = jeter(prets) {
                b.erreurs.push(e);
            }
        }
        tenus.clear();
        // (une erreur ne dit pas lesquels sont partis : le disque, si)
        for p in prets.drain(..) {
            if std::fs::symlink_metadata(&p).is_err() { b.jetes.push(p) } else { b.gardes += 1 }
        }
    };
    'lots: for lot in lots {
        // partage « lecture » seul : personne ne peut modifier ni supprimer la copie gardée
        let garde = lot.garder.iter().find_map(|(p, sig)| ouvrir(p, 1).ok().filter(|h| infos(h).is_ok_and(|i| i.sig == *sig && !i.en_ligne)).map(|h| (h, *sig)));
        let Some((mut garde, sig)) = garde else {
            b.gardes += lot.retirer.len();
            fait += lot.retirer.len();
            continue;
        };
        for (p, s) in &lot.retirer {
            if cancel.load(Relaxed) {
                break 'lots;
            }
            progres(fait, total, p);
            fait += 1;
            // (partage « suppression » : la Corbeille déplace le fichier pendant qu'on le tient)
            let pareil = ouvrir(p, 1 | 4).and_then(|mut h| {
                let i = infos(&h)?;
                let ok = i.sig == *s && !i.en_ligne && !i.liens && (s.volume, s.id) != (sig.volume, sig.id) && s.taille == sig.taille;
                Ok((ok && identiques(&mut h, &mut garde, cancel)?).then_some(h))
            });
            if let Ok(Some(h)) = pareil {
                prets.push(p.clone());
                tenus.push(h);
            } else {
                b.gardes += 1;
            }
        }
        tenus.push(garde);
        if prets.len() >= ENSEMBLE || tenus.len() >= 4 * ENSEMBLE {
            vider(&mut prets, &mut tenus, &mut b);
        }
    }
    // annulé : ce qui est vérifié mais pas encore parti reste en place
    if cancel.load(Relaxed) {
        prets.clear();
    }
    vider(&mut prets, &mut tenus, &mut b);
    b
}

fn identiques(a: &mut File, b: &mut File, stop: &AtomicBool) -> std::io::Result<bool> {
    let (mut x, mut y) = (vec![0u8; BLOC], vec![0u8; BLOC]);
    b.seek(SeekFrom::Start(0))?;
    loop {
        if stop.load(Relaxed) {
            return Ok(false);
        }
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y[..1])? == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// La Corbeille peut-elle recevoir ces fichiers ? Sinon Windows effacerait pour de bon : disque
/// réseau ou amovible, Corbeille coupée, trop petite (il viderait aussi d'anciens fichiers pour
/// faire de la place), chemin trop long. Lecture seule.
pub fn corbeille_possible<'a>(elements: impl Iterator<Item = (&'a Path, u64)>) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    const FIXE: u32 = 3;
    const CLE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";
    const REGLES: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    let nombre = crate::winx::reg_nombre;
    if nombre(REGLES, "NoRecycleFiles") == Some(1) {
        return Err(tr!("La Corbeille est désactivée sur ce PC : rien n’a été supprimé.").into());
    }
    let mut par_disque: HashMap<Vec<u16>, u64> = HashMap::new();
    for (p, taille) in elements {
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        if w.len() > 250 {
            return Err(tr!("Chemin trop long pour la Corbeille : {chemin}", chemin = p.display()));
        }
        let mut v = vec![0u16; 261];
        if unsafe { GetVolumePathNameW(w.as_ptr(), v.as_mut_ptr(), v.len() as u32) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        *par_disque.entry(v).or_default() += taille;
    }
    for (v, octets) in par_disque {
        let texte = |w: &[u16]| String::from_utf16_lossy(w.split(|&c| c == 0).next().unwrap_or_default());
        let disque = texte(&v);
        let mut g = [0u16; 64];
        let mut q: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
        q.cbSize = size_of::<SHQUERYRBINFO>() as u32;
        let fixe = unsafe {
            GetVolumeNameForVolumeMountPointW(v.as_ptr(), g.as_mut_ptr(), g.len() as u32) != 0 && SHQueryRecycleBinW(v.as_ptr(), &mut q) >= 0 && GetDriveTypeW(v.as_ptr()) == FIXE
        };
        // « \\?\Volume{…}\ » → « {…} »
        let cle = format!(r"{CLE}\{}", texte(&g).trim_start_matches(r"\\?\Volume").trim_end_matches('\\'));
        let max = nombre(&cle, "MaxCapacity").filter(|_| fixe && nombre(&cle, "NukeOnDelete") != Some(1));
        let Some(max) = max else {
            return Err(tr!("Pas de Corbeille sur {disque} : rien n’a été supprimé.", disque = disque));
        };
        let pris = q.i64Size; // (structure compacte : copie avant usage)
        let reste = (u64::from(max) << 20).saturating_sub(pris.max(0) as u64);
        if octets > reste {
            return Err(tr!(
                "La Corbeille de {disque} n’a plus que {reste} de libre, il en faut {besoin} : vide-la ou choisis moins de fichiers. Rien n’a été supprimé.",
                disque = disque,
                reste = crate::fsx::human_size(reste),
                besoin = crate::fsx::human_size(octets)
            ));
        }
    }
    Ok(())
}

/// Dossiers qui contiennent le plus de copies (« garder ceux d'un dossier »).
pub fn dossiers_frequents(groupes: &[Groupe], n: usize) -> Vec<PathBuf> {
    let mut v: HashMap<&Path, usize> = HashMap::new();
    for f in groupes.iter().flat_map(|g| &g.fichiers) {
        *v.entry(f.dossier()).or_default() += 1;
    }
    let mut v: Vec<(&Path, usize)> = v.into_iter().collect();
    v.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v.into_iter().take(n).map(|x| x.0.to_path_buf()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dossier(nom: &str) -> PathBuf {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-doublons-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn ecrire(p: &Path, b: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
    fn lancer(d: &Path, tout: bool) -> (Vec<Groupe>, Progres) {
        let (tx, rx) = unbounded();
        let p = Progres::default();
        chercher(d, tout, &p, &AtomicBool::new(false), &tx);
        drop(tx);
        (rx.iter().collect(), p)
    }
    fn noms(g: &Groupe) -> Vec<String> {
        let mut v: Vec<String> = g.fichiers.iter().map(|f| f.nom().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn doublons_trouves_et_pieges() {
        let d = dossier("pieges");
        let gros: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        // même taille, même début, même fin, milieu différent : pas identique
        let mut presque = gros.clone();
        presque[150_000] ^= 1;
        ecrire(&d.join("a.bin"), &gros);
        ecrire(&d.join("sous/b.bin"), &gros);
        ecrire(&d.join("presque.bin"), &presque);
        ecrire(&d.join("petit1.txt"), b"bonjour");
        ecrire(&d.join("petit2.txt"), b"bonjour");
        ecrire(&d.join("petit3.txt"), b"bonsoir");
        ecrire(&d.join("vide1"), b"");
        ecrire(&d.join("vide2"), b"");
        ecrire(&d.join("prive.coffre"), b"bonjour");
        ecrire(&d.join("PRIVE2.COFFRE"), b"bonjour");
        for x in [".git", "node_modules", "target", "$Recycle.Bin"] {
            ecrire(&d.join(x).join("copie.txt"), b"bonjour");
        }
        // lien physique vers un fichier seul : aucun gain
        ecrire(&d.join("unique.dat"), b"un contenu seul");
        std::fs::hard_link(d.join("unique.dat"), d.join("unique-lien.dat")).unwrap();
        // fichier à deux noms + une vraie copie
        ecrire(&d.join("double-nom.dat"), b"contenu a deux noms");
        std::fs::hard_link(d.join("double-nom.dat"), d.join("double-nom-2.dat")).unwrap();
        ecrire(&d.join("vraie-copie.dat"), b"contenu a deux noms");
        // jonction : le même dossier vu deux fois (mklink /J : sans droits administrateur)
        let ok = crate::winx::hidden_cmd("cmd").args(["/c", "mklink", "/J"]).arg(d.join("jonction")).arg(d.join("sous")).output().unwrap();
        assert!(ok.status.success());
        // lien symbolique vers un fichier, si ce compte a le droit d'en créer
        let symbolique = std::os::windows::fs::symlink_file(d.join("petit1.txt"), d.join("symbolique.txt")).is_ok();
        println!("lien symbolique testé : {symbolique}");
        let (mut g, p) = lancer(&d, false);
        assert_eq!(g.len(), 3, "{:?}", g.iter().map(noms).collect::<Vec<_>>());
        assert_eq!(noms(&g[0]), ["a.bin", "b.bin"], "le plus gros d'abord");
        assert_eq!(g[0].gain(), 300_000);
        assert_eq!(noms(&g[2]), ["petit1.txt", "petit2.txt"]);
        assert_eq!(p.faits.load(Relaxed), p.total.load(Relaxed), "progression complète");
        // le fichier à deux noms n'est montré qu'une fois, et jamais proposé
        let lien = &mut g[1];
        assert_eq!((lien.fichiers.len(), lien.gain()), (2, 19));
        let i = lien.fichiers.iter().position(|f| f.liens).unwrap();
        assert!(!lien.cocher(i, true), "un lien physique ne libère rien");
        assert!(lien.cocher(1 - i, true));
        // dossiers de code sur demande ; la corbeille, jamais
        let (g, _) = lancer(&d, true);
        assert_eq!(noms(g.last().unwrap()), ["copie.txt", "copie.txt", "copie.txt", "petit1.txt", "petit2.txt"]);
        std::fs::remove_dir(d.join("jonction")).unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn doublons_exclusions_et_en_ligne() {
        let c = Path::new(r"C:\");
        let u = Path::new(r"C:\Users\x");
        for n in ["Windows", "$RECYCLE.BIN", "System Volume Information"] {
            assert!(exclu(c, n, true), "{n}");
        }
        for (p, n) in [(c, "Program Files"), (c, "ProgramData"), (u, "AppData"), (u, ".git"), (u, "node_modules"), (u, "Target")] {
            assert!(exclu(p, n, false) && !exclu(p, n, true), "{n}");
        }
        assert!(!exclu(u, "Windows", false) && !exclu(u, "Photos", false));
        // OneDrive : « en ligne seulement » (0x400000 et 0x1000), dossier non rempli (0x40000)
        assert!(en_ligne(0x40_0000 | 0x20) && en_ligne(0x1000) && en_ligne(0x4_0000 | 0x10));
        assert!(!en_ligne(0x20) && !en_ligne(0x8_0020), "fichier présent sur le PC (« toujours garder »)");
        // un fichier marqué hors ligne n'est jamais ouvert
        let d = dossier("enligne");
        for n in ["a", "b"] {
            ecrire(&d.join(n), b"pareil");
        }
        let nom: Vec<u16> = d.join("a").to_string_lossy().encode_utf16().chain([0]).collect();
        assert_ne!(unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(nom.as_ptr(), 0x1000) }, 0);
        let (g, p) = lancer(&d, false);
        assert_eq!((g.len(), p.en_ligne.load(Relaxed)), (0, 1));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn doublons_selection_garde_toujours_une_copie() {
        let faux = |nom: &str, dossier: &str, modifie: u64, cree: u64| Fichier {
            dossier: Arc::from(Path::new(dossier)),
            nom: OsStr::new(nom).into(),
            sig: Sig { taille: 10, modifie, volume: 1, id: cree },
            cree,
            liens: false,
            coche: false,
        };
        let mut g = Groupe { taille: 10, fichiers: vec![faux("b", r"C:\x", 5, 9), faux("a", r"C:\y", 5, 2), faux("c", r"C:\y\z", 8, 1)] };
        let coches = |g: &Groupe| g.fichiers.iter().map(|f| f.coche).collect::<Vec<_>>();
        g.garder(&Garder::Ancien);
        assert_eq!(coches(&g), [true, false, true], "même date : la création départage");
        g.garder(&Garder::Recent);
        assert_eq!(coches(&g), [true, true, false]);
        assert!(!g.cocher(2, true), "la dernière copie est refusée");
        g.garder(&Garder::Dossier(Path::new(r"C:\y")));
        assert_eq!(coches(&g), [true, false, false]);
        g.garder(&Garder::Dossier(Path::new(r"C:\ailleurs")));
        assert_eq!(coches(&g), [true, false, false], "groupe absent du dossier : intact");
        assert_eq!(g.lot().map(|l| (l.garder.len(), l.retirer.len())), Some((2, 1)));
        assert!(g.cocher(0, false) && g.lot().is_none());
        assert_eq!(dossiers_frequents(&[g], 1), [PathBuf::from(r"C:\x")]);
    }

    #[test]
    fn doublons_suppression_reverifie_tout() {
        let d = dossier("suppr");
        let corbeille = d.join("corbeille");
        std::fs::create_dir_all(&corbeille).unwrap();
        // « Corbeille » d'essai : un simple déplacement dans le dossier du test
        let jeter = |v: &[PathBuf]| v.iter().try_for_each(|p| std::fs::rename(p, corbeille.join(p.file_name().unwrap())).map_err(|e| e.to_string()));
        let jeu = |n: usize, octet: u8| {
            for i in 0..n {
                ecrire(&d.join("jeu").join(format!("{octet}-{i}")), &vec![octet; 70_000 + octet as usize]);
            }
        };
        jeu(3, 1); // tout va bien
        jeu(2, 2); // le fichier à jeter change, même taille et même date
        jeu(2, 3); // la copie gardée disparaît
        jeu(2, 4); // la copie gardée est en cours d'écriture
        jeu(2, 5); // le fichier à jeter est devenu un lien physique de la copie gardée
        let (mut g, _) = lancer(&d.join("jeu"), false);
        assert_eq!(g.len(), 5);
        g.iter_mut().for_each(|g| g.garder(&Garder::Ancien));
        let lots: Vec<Lot> = g.iter().filter_map(Groupe::lot).collect();
        let lot = |o: u64| lots.iter().find(|l| l.garder[0].1.taille == 70_000 + o).unwrap();
        let cible = &lot(2).retirer[0].0;
        let date = std::fs::metadata(cible).unwrap().modified().unwrap();
        let mut b = vec![2u8; 70_002];
        b[35_000] = 9;
        std::fs::write(cible, b).unwrap();
        File::options().write(true).open(cible).unwrap().set_modified(date).unwrap();
        std::fs::remove_file(&lot(3).garder[0].0).unwrap();
        let ecriture = File::options().write(true).open(&lot(4).garder[0].0).unwrap();
        std::fs::remove_file(&lot(5).retirer[0].0).unwrap();
        std::fs::hard_link(&lot(5).garder[0].0, &lot(5).retirer[0].0).unwrap();
        // annulé : rien ne bouge
        let b = supprimer(&lots, &AtomicBool::new(true), &|_, _, _| {}, &jeter);
        assert!(b.jetes.is_empty() && std::fs::read_dir(&corbeille).unwrap().count() == 0);
        let b = supprimer(&lots, &AtomicBool::new(false), &|_, _, _| {}, &jeter);
        assert!(b.erreurs.is_empty(), "{:?}", b.erreurs);
        assert_eq!((b.jetes.len(), b.gardes), (2, 4));
        assert_eq!(std::fs::read_dir(&corbeille).unwrap().count(), 2);
        assert!(lot(1).garder[0].0.exists() && [2, 3, 4, 5].iter().all(|&o| lot(o).retirer[0].0.exists()));
        drop(ecriture);
        // Corbeille en panne : rien n'est compté comme jeté
        jeu(2, 6);
        let (mut g, _) = lancer(&d.join("jeu"), false);
        g.retain(|g| g.taille == 70_006);
        g[0].garder(&Garder::Recent);
        let b = supprimer(&[g[0].lot().unwrap()], &AtomicBool::new(false), &|_, _, _| {}, &|_| Err("panne".into()));
        assert_eq!((b.jetes.len(), b.gardes, b.erreurs.len()), (0, 1, 1));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn doublons_corbeille_trop_petite_refusee() {
        let d = dossier("capacite");
        let lot = |nom: &str, taille| [Lot { garder: vec![], retirer: vec![(d.join(nom), Sig { taille, modifie: 0, volume: 0, id: 0 })] }];
        // (lecture seule : réglages de la Corbeille du disque du projet)
        corbeille_possible(lot("x", 1).iter().flat_map(Lot::a_jeter)).unwrap();
        assert!(corbeille_possible(lot("x", 1 << 50).iter().flat_map(Lot::a_jeter)).is_err());
        assert!(corbeille_possible(lot(&"x".repeat(240), 1).iter().flat_map(Lot::a_jeter)).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn doublons_vers_la_corbeille() {
        let d = dossier("corbeille");
        for n in ["garde.txt", "jete.txt"] {
            ecrire(&d.join(n), b"fichier d'essai de Files");
        }
        let (mut g, _) = lancer(&d, false);
        g[0].garder(&Garder::Ancien);
        let lots = [g[0].lot().unwrap()];
        let jete = lots[0].retirer[0].0.clone();
        corbeille_possible(lots.iter().flat_map(Lot::a_jeter)).unwrap();
        let b = supprimer(&lots, &AtomicBool::new(false), &|_, _, _| {}, &crate::corbeille::jeter);
        assert_eq!((b.jetes.clone(), b.gardes, b.erreurs), (vec![jete.clone()], 0, vec![]));
        crate::corbeille::restaurer(std::slice::from_ref(&jete), std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
        assert!(jete.exists(), "bien dans la Corbeille, pas effacé");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Vitesse et mémoire sur un gros jeu inventé (≈ 300 000 fichiers, ≈ 4 Go ; effacé à la fin).
    /// `cargo test --release doublons_mesure -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn doublons_mesure() {
        use std::time::{Duration, Instant};
        let d = dossier("mesure");
        let t0 = Instant::now();
        let mut alea = 0x9E37_79B9_7F4A_7C15u64;
        let mut remplir = |b: &mut [u8]| {
            b.chunks_mut(8).for_each(|c| {
                alea ^= alea << 13;
                alea ^= alea >> 7;
                alea ^= alea << 17;
                c.copy_from_slice(&alea.to_le_bytes()[..c.len()]);
            })
        };
        // 300 000 petits : un sur dix est la copie du précédent
        let mut b = vec![0u8; 4000];
        for i in 0..300_000usize {
            let t = 500 + (i / 10 * 7) % 3500;
            if i % 10 != 9 {
                remplir(&mut b[..t]);
            }
            let p = d.join(format!("d{:03}", i / 500));
            if i % 500 == 0 {
                std::fs::create_dir_all(&p).unwrap();
            }
            std::fs::write(p.join(format!("un document au nom ordinaire {i}.txt")), &b[..t]).unwrap();
        }
        // 60 gros de 50 Mo : 20 paires identiques, 20 de même taille mais différents
        let mut gros = vec![0u8; 50_000_000];
        for i in 0..60 {
            if i % 2 == 0 || i >= 40 {
                remplir(&mut gros);
            }
            std::fs::write(d.join(format!("video {i}.mp4")), &gros).unwrap();
        }
        drop(gros);
        println!("jeu créé en {:.0} s", t0.elapsed().as_secs_f32());
        let memoire = || {
            let script = format!("$p=Get-Process -Id {}; '{{0:N0}} / {{1:N0}}' -f ($p.PrivateMemorySize64/1MB),($p.PeakPagedMemorySize64/1MB)", std::process::id());
            let o = crate::winx::hidden_cmd("powershell.exe").args(["-NoProfile", "-Command", &script]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        println!("mémoire avant (privée / pic) : {} Mo", memoire());
        for passe in 1..=2 {
            let t = Instant::now();
            let r = demarrer(d.clone(), false, egui::Context::default());
            let (mut parcours, mut premier, mut groupes) = (None, None, Vec::new());
            while !r.progres.fini.load(Relaxed) || !r.rx.is_empty() {
                if parcours.is_none() && r.progres.total.load(Relaxed) > 0 {
                    parcours = Some(t.elapsed());
                }
                if let Ok(g) = r.rx.recv_timeout(Duration::from_millis(5)) {
                    premier.get_or_insert(t.elapsed());
                    groupes.push(g);
                }
            }
            let total = t.elapsed();
            println!(
                "passe {passe} : {} fichiers, {} groupes, {} récupérables ; parcours {:.2} s, 1er groupe {:.2} s, total {:.1} s ; mémoire (privée / pic) {} Mo",
                r.progres.fichiers.load(Relaxed),
                groupes.len(),
                crate::fsx::human_size(groupes.iter().map(Groupe::gain).sum()),
                parcours.unwrap_or_default().as_secs_f32(),
                premier.unwrap_or_default().as_secs_f32(),
                total.as_secs_f32(),
                memoire()
            );
            assert_eq!(groupes.len(), 30_000 + 20);
        }
        // annulation pendant la lecture des gros fichiers
        let r = demarrer(d.clone(), false, egui::Context::default());
        while r.progres.faits.load(Relaxed) == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let t = Instant::now();
        r.stop.store(true, Relaxed);
        while !r.progres.fini.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        println!("annulation en {} ms", t.elapsed().as_millis());
        std::fs::remove_dir_all(d).unwrap();
    }
}
