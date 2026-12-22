//! Opérations sur les fichiers, exécutées en file d'attente hors de l'interface.
//! Chaque opération réussie renvoie de quoi l'annuler (Ctrl+Z).
use crate::copie::{self, Avance, Element, Mode, Refus, raison, renommer};
use crate::fsx::{dedans, nom_libre, unique_name};
use crossbeam_channel::{unbounded, Receiver, Sender};
use socle::tr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// Annulation d'une opération précédente (Ctrl+Z).
    pub fn annulation(&self) -> bool {
        matches!(self, Op::MoveBack(_) | Op::TrashForUndo(_) | Op::Restore { .. })
    }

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
    Progress { label: &'static str, avance: Avance },
    /// `moved` : (avant, après) des éléments renommés ou déplacés (couleurs et épingles les suivent).
    Finished { label: &'static str, errors: Vec<String>, touched: Vec<PathBuf>, undo: Option<Undo>, moved: Vec<(PathBuf, PathBuf)>, blocage: Option<Box<crate::bloque::Blocage>> },
}

pub struct Ops {
    /// (chaque demande, même en attente, retient une mise à jour)
    tx: Sender<(Op, crate::occupe::Occupe)>,
    pub rx: Receiver<OpEvent>,
    pub cancel: Arc<AtomicBool>,
    /// Demandes pas encore finies, et nombre de demandes depuis le début.
    en_attente: Arc<AtomicUsize>,
    soumises: std::cell::Cell<u64>,
    /// Fermeture demandée tout de suite : les demandes suivantes sont ignorées.
    arret: Arc<AtomicBool>,
    /// Une opération a fini avec une erreur depuis que la fermeture attend.
    pub rate: Arc<AtomicBool>,
    /// Fenêtre dont le bouton de la barre des tâches montre l'avancement (0 : aucune).
    pub hwnd: Arc<std::sync::atomic::AtomicIsize>,
}

impl Ops {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, op_rx) = unbounded::<(Op, crate::occupe::Occupe)>();
        let (ev_tx, rx) = unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let (en_attente, arret, rate): (Arc<AtomicUsize>, Arc<AtomicBool>, Arc<AtomicBool>) = Default::default();
        let (attente2, arret2, rate2) = (en_attente.clone(), arret.clone(), rate.clone());
        let hwnd: Arc<std::sync::atomic::AtomicIsize> = Default::default();
        let h2 = hwnd.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // (depuis ce fil : la barre avance aussi quand la fenêtre est réduite)
            let mut barre = crate::winx::BarreTaches::default();
            while let Ok((op, _occupe)) = op_rx.recv() {
                c2.store(false, Ordering::SeqCst);
                if !arret2.load(Ordering::SeqCst) {
                    let barre = std::cell::RefCell::new(&mut barre);
                    if !run(op, &ev_tx, &c2, &ctx, &|done, total| barre.borrow_mut().avancer(h2.load(Ordering::Relaxed), done, total)) {
                        rate2.store(true, Ordering::SeqCst);
                    }
                    barre.borrow_mut().finir(h2.load(Ordering::Relaxed));
                }
                drop(_occupe);
                attente2.fetch_sub(1, Ordering::SeqCst);
                ctx.request_repaint();
            }
        });
        Ops { tx, rx, cancel, en_attente, soumises: Default::default(), arret, rate, hwnd }
    }

    /// Met en file. Chaque demande finit par un `Finished`.
    pub fn submit(&self, op: Op) {
        self.en_attente.fetch_add(1, Ordering::SeqCst);
        self.soumises.set(self.soumises.get() + 1);
        let _ = self.tx.send((op, crate::occupe::Occupe::nouveau()));
    }

    /// Numéro de la dernière demande (1, 2, 3…).
    pub fn derniere(&self) -> u64 {
        self.soumises.get()
    }

    pub fn occupe(&self) -> bool {
        self.en_attente.load(Ordering::SeqCst) > 0
    }

    /// Arrête l'opération en cours et oublie les suivantes (la fenêtre se ferme).
    pub fn arreter(&self) {
        self.arret.store(true, Ordering::SeqCst);
        self.cancel.store(true, Ordering::SeqCst);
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

/// Vrai si tout s'est bien passé.
fn run(op: Op, ev: &Sender<OpEvent>, cancel: &AtomicBool, ctx: &egui::Context, barre: &dyn Fn(usize, usize)) -> bool {
    let label = op.label();
    let mut errors = Vec::new();
    let mut touched = Vec::new();
    let mut undo = None;
    let mut moved_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    // Éléments arrêtés par un autre programme, et ce qu'il faudra refaire une fois libérés.
    let mut bloques: Vec<PathBuf> = Vec::new();
    let mut sur = false; // (Windows l'a dit ; sinon, seulement si un programme est trouvé)
    let mut reprise: Option<Op> = None;
    let avancer = |a: &Avance| {
        // (en octets quand ils sont connus : un seul gros fichier avance aussi)
        if a.octets_total > 0 { barre((a.octets * 1000 / a.octets_total) as usize, 1000) } else { barre(a.fait, a.total) }
        let _ = ev.send(OpEvent::Progress { label, avance: a.clone() });
        ctx.request_repaint();
    };
    let progress = |fait: usize, total: usize, cur: &Path| avancer(&Avance { fait, total, nom: name_of(cur), ..Default::default() });
    // Fin d'une copie : ce qui est arrivé s'annule (même arrêté en route), ce qui est pris se reprend.
    let mut copier = |elems: Vec<Element>, errors: &mut Vec<String>, touched: &mut Vec<PathBuf>| {
        let b = copie::lancer(&elems, Mode::Copier, cancel, &avancer);
        let crees: Vec<PathBuf> = b.faits.iter().map(|&i| elems[i].dst.clone()).collect();
        touched.extend(crees.iter().cloned());
        if b.annule {
            errors.push(tr!("Annulé").into());
        }
        dire(&b, errors);
        let pris: Vec<(PathBuf, PathBuf)> = b.refus.iter().filter(|r| crate::bloque::est_occupe(&r.err)).map(|r| (r.src.clone(), r.dst.clone())).collect();
        if !pris.is_empty() {
            (bloques, sur) = (pris.iter().map(|r| r.0.clone()).collect(), true);
            reprise = Some(Op::CopyTo(pris));
        }
        (!crees.is_empty()).then_some(Undo::Created(crees))
    };
    match op {
        Op::Copy { srcs, dst } | Op::Move { srcs, dst } if srcs.is_empty() || !dst.is_dir() => {
            let _ = dst;
            errors.push(tr!("Destination invalide").into());
        }
        Op::Copy { srcs, dst } => {
            let mut promis = std::collections::HashSet::new();
            let mut elems = Vec::new();
            for s in srcs {
                if dedans(&dst, &s) {
                    errors.push(tr!("{name} : impossible de copier un dossier dans lui-même", name = name_of(&s)));
                    continue;
                }
                let cible = place(&s, &dst, &mut promis);
                elems.push(Element { src: s, dst: cible });
            }
            undo = copier(elems, &mut errors, &mut touched);
        }
        Op::Coller(dst) => match crate::winx::lire_colle().and_then(|c| enregistrer_colle(&dst, c)) {
            Ok(p) => {
                touched.push(p.clone());
                undo = Some(Undo::Created(vec![p]));
            }
            Err(e) => errors.push(e),
        },
        Op::CopyTo(paires) => {
            let (libres, prises): (Vec<_>, Vec<_>) = paires.into_iter().partition(|p| p.1.symlink_metadata().is_err());
            errors.extend(prises.iter().map(|p| tr!("{name} existe déjà", name = name_of(&p.0))));
            undo = copier(libres.into_iter().map(|(src, dst)| Element { src, dst }).collect(), &mut errors, &mut touched);
        }
        Op::Move { srcs, dst } => {
            let mut promis = std::collections::HashSet::new();
            let mut paires = Vec::new();
            for s in srcs {
                if s.parent().is_some_and(|p| crate::app::same_path(p, &dst)) {
                    continue;
                }
                if dedans(&dst, &s) {
                    errors.push(tr!("{name} : impossible de déplacer un dossier dans lui-même", name = name_of(&s)));
                    continue;
                }
                let cible = place(&s, &dst, &mut promis);
                paires.push((s, cible));
            }
            let lot = deplacer(&paires, cancel, &avancer);
            errors.extend(lot.erreurs);
            touched.extend(lot.faits.iter().flat_map(|(a, b)| [b.clone(), a.clone()]));
            moved_pairs.extend(lot.faits.iter().cloned());
            if !lot.faits.is_empty() {
                undo = Some(Undo::Moved(lot.faits));
            }
            sur |= lot.occupe;
            bloques = lot.restes.iter().map(|p| p.0.clone()).collect();
            reprise = Some(Op::Move { srcs: bloques.clone(), dst });
        }
        Op::MoveBack(pairs) => {
            // (to → from ; déjà revenus : rien à faire)
            let retour: Vec<(PathBuf, PathBuf)> = pairs.into_iter().map(|(de, vers)| (vers, de)).filter(|(a, b)| a.symlink_metadata().is_ok() || b.symlink_metadata().is_err()).collect();
            let lot = deplacer(&retour, cancel, &avancer);
            errors.extend(lot.erreurs);
            moved_pairs.extend(lot.faits.iter().cloned());
            touched.extend(lot.faits.into_iter().flat_map(|(a, b)| [a, b]));
            // Ce qui n'est pas revenu reste annulable : Ctrl+Z ou « Réessayer » recommence.
            if !lot.restes.is_empty() {
                sur |= lot.occupe;
                bloques = lot.restes.iter().map(|p| p.0.clone()).collect();
                let reste: Vec<_> = lot.restes.into_iter().map(|(a, b)| (b, a)).collect();
                undo = Some(Undo::Moved(reste.clone()));
                reprise = Some(Op::MoveBack(reste));
            }
        }
        Op::Rename(pairs) => {
            let lot = deplacer(&pairs, cancel, &avancer);
            errors.extend(lot.erreurs);
            sur |= lot.occupe;
            bloques = lot.restes.iter().map(|p| p.0.clone()).collect();
            reprise = Some(Op::Rename(lot.restes));
            touched.extend(lot.faits.iter().flat_map(|(a, b)| [a.clone(), b.clone()]));
            moved_pairs.extend(lot.faits.iter().cloned());
            if !lot.faits.is_empty() {
                undo = Some(Undo::Moved(lot.faits));
            }
        }
        Op::Trash(paths) => {
            progress(0, paths.len(), paths.first().map(|p| p.as_path()).unwrap_or(Path::new("")));
            let at = SystemTime::now();
            match crate::corbeille::jeter(&paths) {
                Ok(()) => undo = Some(Undo::Trashed { paths: paths.clone(), at }),
                Err(e) => {
                    errors.push(e);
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
                let b = crate::doublons::supprimer(&lots, cancel, &progress, &crate::corbeille::jeter);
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
                if let Err(e) = crate::corbeille::jeter(&existing) {
                    errors.push(e);
                    // (pas partis : encore annulables)
                    let reste: Vec<PathBuf> = existing.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect();
                    if !reste.is_empty() {
                        undo = Some(Undo::Created(reste.clone()));
                        bloques = reste.clone();
                        reprise = Some(Op::TrashForUndo(reste));
                    }
                }
            }
            touched = existing;
        }
        Op::Restore { paths, since } => {
            if let Err(e) = crate::corbeille::restaurer(&paths, since) {
                errors.push(e);
                // (encore dans la Corbeille : la place est prise, ou le fichier retenu)
                let reste: Vec<PathBuf> = paths.iter().filter(|p| p.symlink_metadata().is_err()).cloned().collect();
                if !reste.is_empty() && errors[0] != tr!("introuvable dans la corbeille") {
                    undo = Some(Undo::Trashed { paths: reste, at: since });
                }
            }
            touched = paths;
        }
        Op::Delete(paths) => {
            let total = paths.len();
            for (i, p) in paths.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    errors.push(tr!("Annulé").into());
                    break;
                }
                progress(i, total, p);
                let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                if let Err(e) = r {
                    sur |= crate::bloque::est_occupe(&e);
                    bloques.push(p.clone());
                    errors.push(tr!("{name} : {e}", name = name_of(p), e = raison(&e)));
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
                    errors.push(raison(&e));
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
        (sur || !programmes.is_empty()).then(|| Box::new(crate::bloque::Blocage { fichiers: bloques, programmes, reprise, annuler: None }))
    });
    let bien = errors.is_empty();
    let _ = ev.send(OpEvent::Finished { label, errors, touched, undo, moved: moved_pairs, blocage });
    bien
}

/// Erreurs d'une copie, une ligne par fichier refusé.
fn dire(b: &copie::Bilan, errors: &mut Vec<String>) {
    if let Some((besoin, libre)) = b.place {
        errors.push(tr!("pas assez de place : {besoin} nécessaires, {libre} libres", besoin = crate::fsx::human_size(besoin), libre = crate::fsx::human_size(libre)));
    }
    errors.extend(b.refus.iter().map(|r: &Refus| tr!("{name} : {e}", name = name_of(&r.src), e = raison(&r.err))));
}

/// Place libre de `s` dans `dst`, différente de celles déjà promises aux autres du lot.
fn place(s: &Path, dst: &Path, promis: &mut std::collections::HashSet<String>) -> PathBuf {
    let mut nom = name_of(s);
    if nom.is_empty() {
        nom = s.to_string_lossy().chars().filter(|c| c.is_alphanumeric()).collect(); // (« D:\ »)
    }
    let p = nom_libre(dst, &nom, s.is_dir(), &|c| promis.contains(&clef(c)));
    promis.insert(clef(&p));
    p
}

fn clef(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// Ce qu'un déplacement (ou un renommage) a donné.
#[derive(Default)]
pub struct Lot {
    pub faits: Vec<(PathBuf, PathBuf)>,
    pub erreurs: Vec<String>,
    /// Pas faits, mais encore possibles : la source est là, la place est libre.
    pub restes: Vec<(PathBuf, PathBuf)>,
    /// Un programme retient l'un d'eux (Windows l'a dit).
    pub occupe: bool,
}

/// Déplace ou renomme plusieurs chemins (source → destination). Un renommage par fichier, dans
/// l'ordre qui libère les places (a→b, b→c : b d'abord). Seul un échange (a→b, b→a) passe par un
/// nom provisoire, qui garde le nom d'origine : arrêté en route, rien ne perd son nom. Une
/// destination qui existe (hors celles libérées par le lot) n'est jamais écrasée. Vers un autre
/// disque : copie puis suppression, voir `copie`.
pub fn deplacer(paires: &[(PathBuf, PathBuf)], cancel: &AtomicBool, avancer: &dyn Fn(&Avance)) -> Lot {
    let mut lot = Lot::default();
    let par_source: std::collections::HashMap<String, usize> = paires.iter().enumerate().map(|(i, p)| (clef(&p.0), i)).collect();
    let mut vus = vec![false; paires.len()];
    let mut ailleurs: Vec<usize> = Vec::new(); // (vers un autre disque : tous ensemble, à la fin)
    let mut fait = 0;
    'lot: for debut in 0..paires.len() {
        if vus[debut] {
            continue;
        }
        // Chaîne : chacun attend que le suivant libère sa place.
        let mut chaine = vec![debut];
        vus[debut] = true;
        let mut boucle = None;
        while let Some(&j) = par_source.get(&clef(&paires[*chaine.last().unwrap()].1)) {
            if vus[j] {
                boucle = (j != *chaine.last().unwrap() && chaine.contains(&j)).then_some(j);
                break;
            }
            vus[j] = true;
            chaine.push(j);
        }
        let mut provisoire = None;
        if let Some(j) = boucle {
            let src = &paires[j].0;
            let tmp = nom_libre(src.parent().unwrap_or(src), &format!("{}.échange", name_of(src)), true, &|_| false);
            if renommer(src, &tmp).is_ok() {
                provisoire = Some((j, tmp));
            }
        }
        for &i in chaine.iter().rev() {
            let (src, dst) = &paires[i];
            if cancel.load(Ordering::Relaxed) {
                if let Some((j, tmp)) = &provisoire {
                    let _ = renommer(tmp, &paires[*j].0);
                }
                lot.erreurs.push(tr!("Annulé").into());
                break 'lot;
            }
            avancer(&Avance { fait, total: paires.len(), nom: name_of(dst), ..Default::default() });
            fait += 1;
            let de = provisoire.as_ref().filter(|p| p.0 == i).map_or(src, |p| &p.1);
            let r = if clef(src) != clef(dst) && dst.symlink_metadata().is_ok() {
                Err(std::io::Error::from_raw_os_error(183))
            } else {
                if let Some(parent) = dst.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                renommer(de, dst)
            };
            match r {
                Ok(()) => lot.faits.push((src.clone(), dst.clone())),
                Err(e) if copie::autre_disque(&e) => ailleurs.push(i),
                Err(e) => {
                    if de != src {
                        let _ = renommer(de, src);
                    }
                    if e.raw_os_error() == Some(183) {
                        lot.erreurs.push(tr!("{name} existe déjà", name = name_of(dst)));
                    } else {
                        lot.erreurs.push(tr!("{name} : {e}", name = name_of(src), e = raison(&e)));
                        lot.occupe |= crate::bloque::est_occupe(&e);
                        if src.symlink_metadata().is_ok() {
                            lot.restes.push((src.clone(), dst.clone()));
                        }
                    }
                }
            }
        }
    }
    if !ailleurs.is_empty() && !cancel.load(Ordering::Relaxed) {
        let elems: Vec<Element> = ailleurs.iter().map(|&i| Element { src: paires[i].0.clone(), dst: paires[i].1.clone() }).collect();
        let b = copie::lancer(&elems, Mode::Deplacer, cancel, avancer);
        if b.annule {
            lot.erreurs.push(tr!("Annulé").into());
        }
        dire(&b, &mut lot.erreurs);
        for &(i, n) in &b.restes {
            lot.erreurs.push(tr!("{name} : {n} fichier écrit entre-temps, laissé à sa place|{name} : {n} fichiers écrits entre-temps, laissés à leur place", name = name_of(&elems[i].src), n = n));
        }
        lot.occupe |= b.refus.iter().any(|r| crate::bloque::est_occupe(&r.err));
        let faits: std::collections::HashSet<usize> = b.faits.iter().copied().collect();
        for (k, e) in elems.into_iter().enumerate() {
            if faits.contains(&k) {
                lot.faits.push((e.src, e.dst));
            } else if !b.annule {
                lot.restes.push((e.src, e.dst));
            }
        }
    }
    lot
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
    // Archive venue d'internet : la marque de Windows suit chaque fichier extrait, sinon un
    // programme qui en sort se lancerait sans avertissement.
    let marque = std::fs::read(flux_internet(zip)).ok().filter(|m| !m.is_empty() && m.len() < 64 * 1024);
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
        if let Some(m) = &marque {
            let _ = std::fs::write(flux_internet(&out), m); // (disque sans flux, exFAT : rien)
        }
        if let Some(t) = date_zip(e.last_modified()) {
            let _ = w.set_modified(t);
        }
    }
    Ok(())
}

/// Flux où Windows note qu'un fichier vient d'internet.
fn flux_internet(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    s.into()
}

/// Espace libre du disque qui contient `p`.
pub fn free_space(p: &Path) -> Option<u64> {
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

fn zip_files(srcs: &[PathBuf], dst: &Path, cancel: &AtomicBool, progress: &dyn Fn(usize, usize, &Path)) -> std::io::Result<()> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    // (« .partiel » jusqu'au bout : arrêté en route, il ne passe pas pour une archive entière)
    let provisoire = nom_libre(dst.parent().unwrap_or(dst), &format!("{}.partiel", name_of(dst)), true, &|_| false);
    let _menage = Menage(&provisoire);
    let mut w = zip::ZipWriter::new(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&provisoire)?));
    let base_opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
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
    let mut buf = vec![0u8; 256 * 1024];
    for (i, (p, name)) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(tr!("annulé")));
        }
        if i % 16 == 0 {
            progress(i, total, p);
        }
        if name.ends_with('/') {
            let opts = dater(base_opts, std::fs::metadata(p).ok().as_ref());
            w.add_directory(name.trim_end_matches('/'), opts).map_err(std::io::Error::other)?;
        } else {
            use std::io::Read;
            let mut f = std::fs::File::open(p)?;
            let m = f.metadata()?;
            // (plus de 4 Go : format « zip64 », à annoncer d'avance ; un peu de marge, la
            // compression peut faire grossir un fichier déjà compressé)
            let opts = dater(base_opts, Some(&m)).large_file(m.len() > 0xF000_0000);
            w.start_file(name, opts).map_err(std::io::Error::other)?;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(std::io::Error::other(tr!("annulé")));
                }
                let k = f.read(&mut buf)?;
                if k == 0 {
                    break;
                }
                w.write_all(&buf[..k])?;
            }
        }
    }
    w.finish().map_err(std::io::Error::other)?.flush()?;
    renommer(&provisoire, dst)
}

/// Efface un fichier provisoire en partant, s'il est encore là.
struct Menage<'a>(&'a Path);
impl Drop for Menage<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

/// Date de modification d'un fichier, à l'heure locale (c'est ainsi que les zips la gardent).
fn dater(o: zip::write::SimpleFileOptions, m: Option<&std::fs::Metadata>) -> zip::write::SimpleFileOptions {
    use chrono::{Datelike, Timelike};
    let d = m.and_then(|m| m.modified().ok()).map(chrono::DateTime::<chrono::Local>::from);
    let z = d.and_then(|d| zip::DateTime::from_date_and_time(d.year().try_into().ok()?, d.month() as u8, d.day() as u8, d.hour() as u8, d.minute() as u8, d.second() as u8).ok());
    z.map_or(o, |z| o.last_modified_time(z))
}

/// Date d'une entrée de zip ; rien si l'archive n'en a pas (1er janvier 1980).
fn date_zip(d: Option<zip::DateTime>) -> Option<SystemTime> {
    use chrono::TimeZone;
    let d = d.filter(|d| (d.year(), d.month(), d.day()) != (1980, 1, 1))?;
    chrono::Local.with_ymd_and_hms(d.year().into(), d.month().into(), d.day().into(), d.hour().into(), d.minute().into(), d.second().min(59).into()).earliest().map(Into::into)
}

