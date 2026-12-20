//! Opérations sur les fichiers, exécutées en file d'attente hors de l'interface.
//! Chaque opération réussie renvoie de quoi l'annuler (Ctrl+Z).
use crate::fsx::unique_name;
use crossbeam_channel::{unbounded, Receiver, Sender};
use socle::tr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

pub enum Op {
    Copy { srcs: Vec<PathBuf>, dst: PathBuf },
    Move { srcs: Vec<PathBuf>, dst: PathBuf },
    /// Image ou texte du presse-papiers, enregistré dans ce dossier.
    Coller(PathBuf),
    /// Reprise d'une copie : ces fichiers-là, à ces places-là (source, destination).
    CopyTo(Vec<(PathBuf, PathBuf)>),
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Doublons choisis : revérifiés, puis Corbeille seulement.
    Doublons(Vec<crate::doublons::Lot>),
    Zip { srcs: Vec<PathBuf>, dst: PathBuf },
    Unzip { zip: PathBuf, dst: PathBuf },
    /// Conversion par le lecteur universel.
    Convert { viewer: PathBuf, fmt: String, files: Vec<PathBuf> },
    /// Annulation d'une création : corbeille, sans nouvelle entrée d'annulation.
    TrashForUndo(Vec<PathBuf>),
    /// Annulation : remettre des fichiers déplacés/renommés à leur place (to → from).
    MoveBack(Vec<(PathBuf, PathBuf)>),
    /// Renommage en lot (ancien → nouveau).
    Rename(Vec<(PathBuf, PathBuf)>),
    /// Annulation : restaurer depuis la corbeille.
    Restore { paths: Vec<PathBuf>, since: SystemTime },
}

/// Ce qu'il faut pour défaire une opération.
#[derive(Clone)]
pub enum Undo {
    /// Fichiers créés (copie, nouveau dossier, zip…) → corbeille.
    Created(Vec<PathBuf>),
    /// Fichiers déplacés ou renommés (avant, après) → les remettre.
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Fichiers mis à la corbeille → les restaurer.
    Trashed { paths: Vec<PathBuf>, at: SystemTime },
}

impl Undo {
    pub fn label(&self) -> String {
        match self {
            Undo::Created(v) => tr!("création de {n} élément|création de {n} éléments", n = v.len()),
            Undo::Moved(v) => tr!("déplacement/renommage de {n} élément|déplacement/renommage de {n} éléments", n = v.len()),
            Undo::Trashed { paths, .. } => tr!("mise à la corbeille de {n} élément|mise à la corbeille de {n} éléments", n = paths.len()),
        }
    }
}

impl Op {
    /// Nom de l'opération (barre de progression, toast de fin), dans la langue du moment.
    fn label(&self) -> &'static str {
        match self {
            Op::Copy { .. } | Op::CopyTo(_) => tr!("Copie"),
            Op::Coller(_) => tr!("Collage"),
            Op::Move { .. } => tr!("Déplacement"),
            Op::Trash(_) | Op::Doublons(_) => tr!("Mise à la corbeille"),
            Op::Delete(_) => tr!("Suppression"),
            Op::Zip { .. } => tr!("Compression"),
            Op::Unzip { .. } => tr!("Extraction"),
            Op::Convert { .. } => tr!("Conversion"),
            Op::MoveBack(_) | Op::Restore { .. } | Op::TrashForUndo(_) => tr!("Annulation"),
            Op::Rename(_) => tr!("Renommage"),
        }
    }
}

pub enum OpEvent {
    Progress { label: &'static str, done: usize, total: usize, current: String },
    /// `moved` : (avant, après) des éléments renommés ou déplacés (couleurs et épingles les suivent).
    Finished { label: &'static str, errors: Vec<String>, touched: Vec<PathBuf>, undo: Option<Undo>, moved: Vec<(PathBuf, PathBuf)>, blocage: Option<Box<crate::bloque::Blocage>> },
}

pub struct Ops {
    /// (chaque demande, même en attente, retient une mise à jour)
    tx: Sender<(Op, crate::occupe::Occupe)>,
    pub rx: Receiver<OpEvent>,
    pub cancel: Arc<AtomicBool>,
    /// Fenêtre dont le bouton de la barre des tâches montre l'avancement (0 : aucune).
    pub hwnd: Arc<std::sync::atomic::AtomicIsize>,
}

impl Ops {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, op_rx) = unbounded::<(Op, crate::occupe::Occupe)>();
        let (ev_tx, rx) = unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let hwnd: Arc<std::sync::atomic::AtomicIsize> = Default::default();
        let h2 = hwnd.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // (depuis ce fil : la barre avance aussi quand la fenêtre est réduite)
            let mut barre = crate::winx::BarreTaches::default();
            while let Ok((op, _occupe)) = op_rx.recv() {
                c2.store(false, Ordering::Relaxed);
                let barre = std::cell::RefCell::new(&mut barre);
                run(op, &ev_tx, &c2, &ctx, &|done, total| barre.borrow_mut().avancer(h2.load(Ordering::Relaxed), done, total));
                barre.borrow_mut().finir(h2.load(Ordering::Relaxed));
                ctx.request_repaint();
            }
        });
        Ops { tx, rx, cancel, hwnd }
    }

    pub fn submit(&self, op: Op) {
        let _ = self.tx.send((op, crate::occupe::Occupe::nouveau()));
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Contenu du presse-papiers qui n'est pas un fichier.
pub enum Colle {
    Image(image::RgbaImage),
    Texte(String),
}

/// Enregistre dans `dst`, sous un nom libre.
pub fn enregistrer_colle(dst: &Path, c: Colle) -> Result<PathBuf, String> {
    let nom = match &c {
        Colle::Image(_) => tr!("Image collée.png"),
        Colle::Texte(_) => tr!("Texte collé.txt"),
    };
    let p = unique_name(dst, nom);
    match c {
        Colle::Image(i) => i.save(&p).map_err(|e| e.to_string())?,
        Colle::Texte(t) => std::fs::write(&p, t).map_err(|e| e.to_string())?,
    }
    Ok(p)
}

fn run(op: Op, ev: &Sender<OpEvent>, cancel: &AtomicBool, ctx: &egui::Context, barre: &dyn Fn(usize, usize)) {
    let label = op.label();
    let mut errors = Vec::new();
    let mut touched = Vec::new();
    let mut undo = None;
    let mut moved_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    // Éléments arrêtés par un autre programme, et ce qu'il faudra refaire une fois libérés.
    let mut bloques: Vec<PathBuf> = Vec::new();
    let mut sur = false; // (Windows l'a dit ; sinon, seulement si un programme est trouvé)
    let mut reprise: Option<Op> = None;
    let progress = |done: usize, total: usize, cur: &Path| {
        barre(done, total);
        let _ = ev.send(OpEvent::Progress { label, done, total, current: name_of(cur) });
        ctx.request_repaint();
    };
    match op {
        Op::Copy { srcs, dst } | Op::Move { srcs, dst } if srcs.is_empty() || !dst.is_dir() => {
            let _ = dst;
            errors.push(tr!("Destination invalide").into());
        }
        Op::Copy { srcs, dst } => {
            let total = srcs.len();
            let mut created = Vec::new();
            let mut rates = Vec::new();
            for (i, s) in srcs.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    errors.push(tr!("Annulé").into());
                    break;
                }
                progress(i, total, s);
                let name = name_of(s);
                if dst.starts_with(s) {
                    errors.push(tr!("{name} : impossible de copier un dossier dans lui-même", name = name));
                    continue;
                }
                let target = unique_name(&dst, &name);
                let avant = rates.len();
                match copy_any(s, &target, cancel, &mut rates) {
                    Ok(()) => {
                        for (f, _) in &rates[avant..] {
                            errors.push(tr!("{name} : utilisé par un autre programme", name = name_of(f)));
                        }
                        if target.exists() {
                            touched.push(target.clone());
                            created.push(target);
                        }
                    }
                    Err(e) => errors.push(tr!("{name} : {e}", name = name, e = e)),
                }
            }
            if !created.is_empty() {
                undo = Some(Undo::Created(created));
            }
            if !rates.is_empty() {
                (bloques, sur) = (rates.iter().map(|r| r.0.clone()).collect(), true);
                reprise = Some(Op::CopyTo(rates));
            }
        }
        Op::Coller(dst) => match crate::winx::lire_colle().and_then(|c| enregistrer_colle(&dst, c)) {
            Ok(p) => {
                touched.push(p.clone());
                undo = Some(Undo::Created(vec![p]));
            }
            Err(e) => errors.push(e),
        },
        Op::CopyTo(paires) => {
            let total = paires.len();
            let (mut created, mut rates) = (Vec::new(), Vec::new());
            for (i, (s, target)) in paires.iter().enumerate() {
                progress(i, total, s);
                let name = name_of(s);
                if target.exists() {
                    errors.push(tr!("{name} existe déjà", name = name));
                    continue;
                }
                match std::fs::copy(s, target) {
                    Ok(_) => {
                        touched.push(target.clone());
                        created.push(target.clone());
                    }
                    Err(e) => {
                        if crate::bloque::est_occupe(&e) {
                            rates.push((s.clone(), target.clone()));
                        }
                        errors.push(tr!("{name} : {e}", name = name, e = e));
                    }
                }
            }
            if !created.is_empty() {
                undo = Some(Undo::Created(created));
            }
            if !rates.is_empty() {
                (bloques, sur) = (rates.iter().map(|r| r.0.clone()).collect(), true);
                reprise = Some(Op::CopyTo(rates));
            }
        }
        Op::Move { srcs, dst } => {
            let total = srcs.len();
            let mut moved = Vec::new();
            for (i, s) in srcs.iter().enumerate() {
                progress(i, total, s);
                let name = name_of(s);
                if s.parent() == Some(dst.as_path()) {
                    continue;
                }
                if dst.starts_with(s) {
                    errors.push(tr!("{name} : impossible de déplacer un dossier dans lui-même", name = name));
                    continue;
                }
                let target = unique_name(&dst, &name);
                match move_any(s, &target, cancel) {
                    Ok(()) => {
                        touched.push(target.clone());
                        touched.push(s.clone());
                        moved.push((s.clone(), target));
                    }
                    Err(e) => {
                        // (copié ailleurs mais original impossible à retirer : rien à reprendre)
                        if s.exists() && !target.exists() {
                            sur |= crate::bloque::est_occupe(&e);
                            bloques.push(s.clone());
                        }
                        errors.push(tr!("{name} : {e}", name = name, e = e));
                    }
                }
            }
            if !moved.is_empty() {
                moved_pairs.extend(moved.iter().cloned());
                undo = Some(Undo::Moved(moved));
            }
            reprise = Some(Op::Move { srcs: bloques.clone(), dst });
        }
        Op::MoveBack(pairs) => {
            // (to → from), en deux temps : l'annulation d'un renommage « décalé » (b→a, c→b) marche.
            let back: Vec<(PathBuf, PathBuf)> = pairs.into_iter().map(|(from, to)| (to, from)).collect();
            let (done, errs) = move_batch(&back, cancel, &progress);
            errors.extend(errs);
            moved_pairs.extend(done.iter().cloned());
            touched.extend(done.into_iter().flat_map(|(a, b)| [a, b]));
        }
        Op::Rename(pairs) => {
            let (done, errs) = move_batch(&pairs, cancel, &progress);
            if !errs.is_empty() {
                let faits: std::collections::HashSet<&PathBuf> = done.iter().map(|d| &d.0).collect();
                let reste: Vec<(PathBuf, PathBuf)> = pairs.iter().filter(|p| !faits.contains(&p.0) && p.0.exists()).cloned().collect();
                bloques = reste.iter().map(|p| p.0.clone()).collect();
                reprise = Some(Op::Rename(reste));
            }
            errors.extend(errs);
            touched.extend(done.iter().flat_map(|(a, b)| [a.clone(), b.clone()]));
            moved_pairs.extend(done.iter().cloned());
            if !done.is_empty() {
                undo = Some(Undo::Moved(done));
            }
        }
        Op::Trash(paths) => {
            progress(0, paths.len(), paths.first().map(|p| p.as_path()).unwrap_or(Path::new("")));
            let at = SystemTime::now();
            match trash::delete_all(&paths) {
                Ok(()) => undo = Some(Undo::Trashed { paths: paths.clone(), at }),
                Err(e) => {
                    errors.push(e.to_string());
                    // ce qui est parti reste annulable ; le reste pourra être repris
                    let (reste, partis): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|p| p.symlink_metadata().is_ok());
                    if !partis.is_empty() {
                        undo = Some(Undo::Trashed { paths: partis, at });
                    }
                    bloques = reste.clone();
                    reprise = Some(Op::Trash(reste));
                }
            }
            touched = paths;
        }
        Op::Doublons(lots) => match crate::doublons::corbeille_possible(&lots) {
            Err(e) => errors.push(e),
            Ok(()) => {
                let at = SystemTime::now();
                let b = crate::doublons::supprimer(&lots, cancel, &progress, &|v| trash::delete_all(v).map_err(|e| e.to_string()));
                errors = b.erreurs;
                if b.gardes > 0 {
                    errors.push(tr!("{n} fichier laissé en place (modifié, occupé ou introuvable depuis la recherche)|{n} fichiers laissés en place (modifiés, occupés ou introuvables depuis la recherche)", n = b.gardes));
                }
                if cancel.load(Ordering::Relaxed) {
                    errors.push(tr!("Annulé").into());
                }
                if !b.jetes.is_empty() {
                    undo = Some(Undo::Trashed { paths: b.jetes.clone(), at });
                }
                touched = b.jetes;
            }
        },
        Op::Convert { viewer, fmt, files } => {
            progress(0, files.len(), files.first().map(|p| p.as_path()).unwrap_or(Path::new("")));
            let (created, errs) = crate::viewer::convert(&viewer, &fmt, &files);
            errors.extend(errs);
            touched = created.clone();
            if !created.is_empty() {
                undo = Some(Undo::Created(created));
            }
        }
        Op::TrashForUndo(paths) => {
            let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
            if !existing.is_empty() {
                if let Err(e) = trash::delete_all(&existing) {
                    errors.push(e.to_string());
                }
            }
            touched = existing;
        }
        Op::Restore { paths, since } => {
            #[cfg(any(windows, target_os = "linux"))]
            {
                use trash::os_limited;
                let since_s = since.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) - 5;
                match os_limited::list() {
                    Ok(items) => {
                        let wanted: Vec<_> = items
                            .into_iter()
                            .filter(|it| it.time_deleted >= since_s && paths.contains(&it.original_parent.join(&it.name)))
                            .collect();
                        if wanted.is_empty() {
                            errors.push(tr!("introuvable dans la corbeille").into());
                        } else if let Err(e) = os_limited::restore_all(wanted) {
                            errors.push(e.to_string());
                        }
                    }
                    Err(e) => errors.push(e.to_string()),
                }
            }
            touched = paths;
        }
        Op::Delete(paths) => {
            let total = paths.len();
            for (i, p) in paths.iter().enumerate() {
                progress(i, total, p);
                let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                if let Err(e) = r {
                    sur |= crate::bloque::est_occupe(&e);
                    bloques.push(p.clone());
                    errors.push(tr!("{name} : {e}", name = p.display(), e = e));
                }
            }
            reprise = Some(Op::Delete(bloques.clone()));
            touched = paths;
        }
        Op::Zip { srcs, dst } => {
            match zip_files(&srcs, &dst, cancel, &progress) {
                Ok(()) => {
                    touched.push(dst.clone());
                    undo = Some(Undo::Created(vec![dst]));
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&dst);
                    errors.push(e.to_string());
                    if crate::bloque::est_occupe(&e) {
                        (bloques, sur) = (srcs.clone(), true);
                        reprise = Some(Op::Zip { srcs, dst });
                    }
                }
            }
        }
        Op::Unzip { zip, dst } => {
            progress(0, 1, &zip);
            let existed = dst.exists();
            let r = unzip(&zip, &dst, cancel, &progress);
            if !existed && dst.exists() {
                // Même interrompue, l'extraction s'annule d'un Ctrl+Z (dossier créé → corbeille).
                touched.push(dst.clone());
                undo = Some(Undo::Created(vec![dst]));
            }
            if let Err(e) = r {
                errors.push(e);
            }
        }
    }
    let blocage = reprise.filter(|_| !errors.is_empty() && !bloques.is_empty()).and_then(|reprise| {
        let programmes = crate::bloque::programmes(&bloques);
        (sur || !programmes.is_empty()).then(|| Box::new(crate::bloque::Blocage { fichiers: bloques, programmes, reprise }))
    });
    let _ = ev.send(OpEvent::Finished { label, errors, touched, undo, moved: moved_pairs, blocage });
}

/// Déplace ou renomme plusieurs chemins (source → destination) en deux temps : chaque source
/// prend d'abord un nom temporaire à côté d'elle, puis va à sa destination. Permet a→b, b→c dans
/// un même lot (et leur annulation). Une destination qui existe (hors celles libérées par le lot)
/// n'est jamais écrasée : la source reprend son nom. Renvoie les paires faites et les erreurs.
pub fn move_batch(
    pairs: &[(PathBuf, PathBuf)],
    cancel: &AtomicBool,
    progress: &dyn Fn(usize, usize, &Path),
) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    let total = pairs.len();
    let mut errors = Vec::new();
    let mut temps = Vec::with_capacity(total);
    for (i, (src, _)) in pairs.iter().enumerate() {
        let tmp = src.with_file_name(format!(".explorateur-{}-{i}.tmp", std::process::id()));
        match std::fs::rename(src, &tmp) {
            Ok(()) => temps.push(Some(tmp)),
            Err(e) => {
                errors.push(tr!("{name} : {e}", name = name_of(src), e = e));
                temps.push(None);
            }
        }
    }
    let mut done = Vec::new();
    for (i, ((src, dst), tmp)) in pairs.iter().zip(temps).enumerate() {
        let Some(tmp) = tmp else { continue };
        progress(i, total, dst);
        let res = if cancel.load(Ordering::Relaxed) {
            Err(tr!("annulé").to_string())
        } else if std::fs::symlink_metadata(dst).is_ok() {
            Err(tr!("{name} existe déjà", name = name_of(dst)))
        } else {
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            move_any(&tmp, dst, cancel).map_err(|e| tr!("{name} : {e}", name = name_of(dst), e = e))
        };
        match res {
            Ok(()) => done.push((src.clone(), dst.clone())),
            Err(e) => {
                let _ = std::fs::rename(&tmp, src);
                errors.push(e);
            }
        }
    }
    (done, errors)
}

fn move_any(src: &Path, dst: &Path, cancel: &AtomicBool) -> std::io::Result<()> {
    // Même disque : renommage instantané. Autre disque : copie puis suppression. Toute autre erreur
    // (fichier utilisé…) s'arrête là : copier laisserait l'élément en double.
    match std::fs::rename(src, dst) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {}
        r => return r,
    }
    let dossier = src.is_dir();
    let retirer = |p: &Path| if dossier { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
    let mut rates = Vec::new();
    let copie = copy_any(src, dst, cancel, &mut rates);
    if !rates.is_empty() {
        let _ = retirer(dst); // (copie incomplète, faite ici ; l'original est intact)
        return Err(std::io::Error::from_raw_os_error(32));
    }
    copie?;
    let r = retirer(src);
    if r.is_err() && !dossier {
        let _ = std::fs::remove_file(dst); // original toujours là : pas de double
    }
    r
}

/// Taille décompressée maximale acceptée pour une archive (au-delà : bombe de décompression ou
/// erreur), en plus de la vérification de l'espace libre.
const UNZIP_MAX: u64 = 64 << 30;

/// Extraction entrée par entrée : chemins sûrs seulement (`enclosed_name`), liens ignorés, taille
/// totale annoncée bornée et comparée à l'espace libre, chaque entrée limitée à sa taille
/// annoncée (une archive qui ment ne remplit pas le disque), annulable entre les entrées et
/// pendant la copie.
fn unzip(zip: &Path, dst: &Path, cancel: &AtomicBool, progress: &dyn Fn(usize, usize, &Path)) -> Result<(), String> {
    use std::io::Read;
    let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut a = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    let mut total: u64 = 0;
    for i in 0..a.len() {
        total = total.saturating_add(a.by_index_raw(i).map_err(|e| e.to_string())?.size());
    }
    if total > UNZIP_MAX {
        return Err(tr!("archive trop grosse une fois décompressée ({taille})", taille = crate::fsx::human_size(total)));
    }
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    if let Some(free) = free_space(dst) {
        if total > free {
            return Err(tr!("pas assez de place : {besoin} nécessaires, {libre} libres", besoin = crate::fsx::human_size(total), libre = crate::fsx::human_size(free)));
        }
    }
    let n = a.len();
    let mut buf = vec![0u8; 256 * 1024];
    for i in 0..n {
        if cancel.load(Ordering::Relaxed) {
            return Err(tr!("annulé").into());
        }
        let mut e = a.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = e.enclosed_name() else { continue }; // « ../ » ou chemin absolu : ignoré
        if e.is_symlink() {
            continue;
        }
        let out = dst.join(rel);
        progress(i, n, &out);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let size = e.size();
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        let mut left = size;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(tr!("annulé").into());
            }
            let k = e.read(&mut buf).map_err(|e| e.to_string())?;
            if k == 0 {
                break;
            }
            if k as u64 > left {
                return Err(tr!("{name} : plus gros qu'annoncé dans l'archive", name = out.display()));
            }
            left -= k as u64;
            std::io::Write::write_all(&mut w, &buf[..k]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Espace libre du disque qui contient `p`.
fn free_space(p: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let (mut free, mut total, mut tfree) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, &mut tfree) };
        if ok != 0 { Some(free) } else { None }
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        None
    }
}

/// Copie un fichier ou un dossier. L'élément choisi est suivi s'il s'agit d'un lien, mais à
/// l'intérieur d'un dossier les liens et jonctions sont ignorés (sinon boucles, comme
/// « Application Data » dans un profil, ou copie d'une cible énorme).
/// Un fichier utilisé par un autre programme n'arrête pas la copie : il va dans `rates`.
fn copy_any(src: &Path, dst: &Path, cancel: &AtomicBool, rates: &mut Vec<(PathBuf, PathBuf)>) -> std::io::Result<()> {
    let meta = std::fs::metadata(src)?;
    if meta.is_dir() { copy_dir(src, dst, cancel, rates) } else { copy_file(src, dst, rates) }
}

fn copy_file(src: &Path, dst: &Path, rates: &mut Vec<(PathBuf, PathBuf)>) -> std::io::Result<()> {
    // Sous Windows, std::fs::copy utilise CopyFileExW (rapide, garde les attributs).
    match std::fs::copy(src, dst) {
        Err(e) if crate::bloque::est_occupe(&e) => rates.push((src.to_path_buf(), dst.to_path_buf())),
        r => return r.map(|_| ()),
    }
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path, cancel: &AtomicBool, rates: &mut Vec<(PathBuf, PathBuf)>) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(tr!("annulé")));
        }
        let e = e?;
        let ft = e.file_type()?; // sans suivre les liens
        let to = dst.join(e.file_name());
        if ft.is_symlink() {
            continue;
        } else if ft.is_dir() {
            copy_dir(&e.path(), &to, cancel, rates)?;
        } else {
            copy_file(&e.path(), &to, rates)?;
        }
    }
    Ok(())
}

fn zip_files(srcs: &[PathBuf], dst: &Path, cancel: &AtomicBool, progress: &dyn Fn(usize, usize, &Path)) -> std::io::Result<()> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let file = std::fs::File::create(dst)?;
    let mut w = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // Liste à plat de (chemin disque, nom dans l'archive)
    let mut items: Vec<(PathBuf, String)> = Vec::new();
    for s in srcs {
        let base = s.parent().unwrap_or(Path::new(""));
        let mut stack = vec![s.clone()];
        while let Some(p) = stack.pop() {
            let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            // Liens et jonctions à l'intérieur : ignorés (l'élément choisi, lui, est suivi).
            let top = &p == s;
            let is_link = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(true);
            if is_link && !top {
                continue;
            }
            if p.is_dir() {
                items.push((p.clone(), format!("{rel}/")));
                if let Ok(rd) = std::fs::read_dir(&p) {
                    stack.extend(rd.flatten().map(|e| e.path()));
                }
            } else {
                items.push((p.clone(), rel));
            }
        }
    }
    let total = items.len();
    for (i, (p, name)) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(tr!("annulé")));
        }
        if i % 16 == 0 {
            progress(i, total, p);
        }
        if name.ends_with('/') {
            w.add_directory(name.trim_end_matches('/'), opts).map_err(std::io::Error::other)?;
        } else {
            w.start_file(name, opts).map_err(std::io::Error::other)?;
            let mut f = std::fs::File::open(p)?;
            std::io::copy(&mut f, &mut w)?;
        }
    }
    w.finish().map_err(std::io::Error::other)?.flush()?;
    Ok(())
}
