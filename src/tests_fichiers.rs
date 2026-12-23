//! Copier, déplacer, renommer, annuler, zipper : ce qui ne doit jamais perdre un fichier.
//! Tout se passe dans des dossiers créés pour l'essai, effacés à la fin même s'il échoue ; ni la
//! vraie Corbeille, ni le vrai presse-papiers.
use crate::app::{Action, App, Confirm, Fermeture, Settings, Sort};
use crate::ops::{Op, OpEvent, Ops, Undo};
use crate::tests::{git_t, tourner};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// Dossier d'essai, effacé en sortant.
struct Bac(PathBuf);

impl Bac {
    fn sous(racine: PathBuf, nom: &str) -> Bac {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = racine.join(format!("files-essai-{nom}-{}-{}", std::process::id(), N.fetch_add(1, SeqCst)));
        std::fs::create_dir_all(&d).unwrap();
        Bac(d)
    }

    fn neuf(nom: &str) -> Bac {
        Bac::sous(std::env::temp_dir(), nom)
    }

    /// Le même, sur un autre disque que `neuf`, s'il y en a un.
    fn ailleurs(nom: &str) -> Option<Bac> {
        let b = Bac::sous(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"), nom);
        let autre = b.0.components().next() != std::env::temp_dir().components().next();
        if !autre {
            eprintln!("un seul disque : essai entre disques passé");
        }
        autre.then_some(b)
    }

    fn dir(&self, nom: &str) -> PathBuf {
        let d = self.join(nom);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ecrire(&self, nom: &str, contenu: &[u8]) -> PathBuf {
        let f = self.join(nom);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, contenu).unwrap();
        f
    }
}

impl std::ops::Deref for Bac {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Bac {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fin {
    erreurs: Vec<String>,
    undo: Option<Undo>,
    question: Option<crate::ops::Transfert>,
}

/// Opération menée à son terme ; `pendant` est appelé à chaque avancement.
fn faire_en(op: Op, mut pendant: impl FnMut(&Ops, &crate::copie::Avance)) -> Fin {
    let ops = Ops::new(&egui::Context::default());
    ops.submit(op);
    loop {
        match ops.rx.recv_timeout(Duration::from_secs(60)).expect("opération trop longue") {
            OpEvent::Progress { avance, .. } => pendant(&ops, &avance),
            OpEvent::Finished(f) => return Fin { erreurs: f.errors, undo: f.undo, question: f.question },
        }
    }
}

fn faire(op: Op) -> Fin {
    faire_en(op, |_, _| {})
}

fn defaire(quoi: Undo) -> Op {
    Op::Defaire { quoi, refaire: false }
}

/// Fichier tenu par le test, partage interdit.
fn tenir(p: &Path) -> std::fs::File {
    std::fs::OpenOptions::new().read(true).share_mode(0).open(p).unwrap()
}

fn noms(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(d).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn cacher(p: &Path) {
    unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(crate::copie::large(p).as_ptr(), 2) };
}

fn appli(ctx: &egui::Context, tabs: Vec<PathBuf>) -> App {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    App::new(ctx, Settings { tabs, global_index: false, ..Default::default() })
}

fn attendre_ops(ctx: &egui::Context, app: &mut App) {
    let t = Instant::now();
    while app.ops.occupe() && t.elapsed().as_secs() < 30 {
        std::thread::sleep(Duration::from_millis(5));
    }
    tourner(ctx, app, |_| true);
}

// ---------- Entre deux disques ----------

/// Des fichiers arrivent dans le dossier pendant qu'il change de disque : aucun ne se perd.
#[test]
fn deplacement_autre_disque_ne_perd_rien() {
    let (Some(a), b) = (Bac::ailleurs("part"), Bac::neuf("arrive")) else { return };
    let src = a.dir("Dossier");
    for i in 0..400 {
        a.ecrire(&format!("Dossier/s{}/f{i}.txt", i % 7), format!("contenu {i}").as_bytes());
    }
    let cible = a.dir("cible");
    a.ecrire("cible/a-moi.txt", b"x");
    crate::synchro::junction(&src.join("lien"), &cible).unwrap();
    cacher(&src.join("s3"));
    let (fini, ecrits) = (AtomicBool::new(false), AtomicU32::new(0));
    let fin = std::thread::scope(|s| {
        s.spawn(|| {
            while !fini.load(SeqCst) {
                let n = ecrits.load(SeqCst);
                if std::fs::write(src.join("s1").join(format!("neuf{n}.txt")), b"neuf").is_ok() {
                    ecrits.fetch_add(1, SeqCst);
                }
            }
        });
        let f = faire(Op::Move { srcs: vec![src.clone()], dst: b.0.clone() });
        fini.store(true, SeqCst);
        f
    });
    let arrivee = b.join("Dossier");
    for i in 0..400 {
        assert_eq!(std::fs::read(arrivee.join(format!("s{}/f{i}.txt", i % 7))).unwrap(), format!("contenu {i}").as_bytes());
    }
    let n = ecrits.load(SeqCst);
    assert!(n > 0);
    let perdus = (0..n).filter(|i| { let f = format!("s1/neuf{i}.txt"); !src.join(&f).exists() && !arrivee.join(&f).exists() }).count();
    assert_eq!(perdus, 0, "sur {n} fichiers écrits pendant le déplacement ({:?})", fin.erreurs);
    assert!(cible.join("a-moi.txt").exists(), "cible de la jonction intacte");
    assert!(arrivee.join("lien").join("a-moi.txt").exists(), "jonction recréée");
    assert!(std::fs::metadata(arrivee.join("s3")).unwrap().file_attributes() & 2 != 0, "dossier toujours caché");
    let _ = std::fs::remove_dir(arrivee.join("lien"));
    let _ = std::fs::remove_dir(src.join("lien"));
}

/// « Annuler » arrête vraiment : le reste ne bouge pas, rien à moitié copié.
#[test]
fn deplacement_autre_disque_annule() {
    let (Some(a), b) = (Bac::ailleurs("part"), Bac::neuf("arrive")) else { return };
    let gros = vec![1u8; 300_000];
    let srcs: Vec<PathBuf> = (0..6).map(|k| { (0..150).for_each(|i| { a.ecrire(&format!("D{k}/f{i}.bin"), &gros); }); a.join(format!("D{k}")) }).collect();
    let fin = faire_en(Op::Move { srcs, dst: b.0.clone() }, |ops, v| if v.fait > 20 { ops.cancel.store(true, SeqCst) });
    assert!(fin.erreurs.contains(&"Annulé".to_string()), "{:?}", fin.erreurs);
    let mut restes = 0;
    for k in 0..6 {
        let (ici, la) = (noms(&a.join(format!("D{k}"))).len(), noms(&b.join(format!("D{k}"))).len());
        assert!(matches!((ici, la), (150, 0) | (0, 150)), "D{k} : {ici} ici, {la} là-bas");
        assert_eq!(b.join(format!("D{k}")).exists(), la > 0, "pas de dossier vide laissé");
        restes += (ici == 150) as usize;
    }
    assert!(restes > 0, "annulé trop tard pour l'essai");
}

/// Un gros fichier coupé en route n'a jamais l'air complet.
#[test]
fn gros_fichier_partiel_jusqu_au_bout() {
    let (Some(a), b) = (Bac::ailleurs("part"), Bac::neuf("arrive")) else { return };
    let f = a.ecrire("film.bin", &vec![7u8; 200 << 20]);
    let mut vus = 0;
    let fin = faire_en(Op::Copy { srcs: vec![f], dst: b.0.clone() }, |ops, v| if v.octets > 0 && v.octets < v.octets_total {
        // (message lu en retard : la copie peut être finie, et alors entière)
        assert!(std::fs::read(b.join("film.bin")).map_or(true, |c| c.len() == 200 << 20 && c.iter().all(|&o| o == 7)), "nom final avant la fin");
        vus += 1;
        ops.cancel.store(true, SeqCst);
    });
    assert!(vus > 0 || fin.erreurs.is_empty());
    assert_eq!(noms(&b), if fin.erreurs.is_empty() { vec!["film.bin"] } else { vec![] });
}

// ---------- Copie ----------

/// Un fichier refusé : les autres sont copiés, il est nommé, et Ctrl+Z reste possible.
#[test]
fn copie_continue_malgre_un_refus() {
    let b = Bac::neuf("refus");
    (0..20).for_each(|i| { b.ecrire(&format!("src/s/f{i:02}.txt"), b"x"); });
    cacher(&b.join("src/s"));
    let _pris = tenir(&b.join("src/s/f07.txt"));
    let fin = faire(Op::Copy { srcs: vec![b.join("src")], dst: b.dir("dst") });
    assert_eq!(noms(&b.join("dst/src/s")).len(), 19);
    assert_eq!(fin.erreurs, ["f07.txt : utilisé par un autre programme"]);
    assert!(matches!(fin.undo, Some(Undo::Created(ref v)) if *v == [b.join("dst/src")]));
    assert!(std::fs::metadata(b.join("dst/src/s")).unwrap().file_attributes() & 2 != 0, "toujours caché");
}

#[test]
fn copie_annulee_se_defait() {
    let b = Bac::neuf("annulee");
    (0..3000).for_each(|i| { b.ecrire(&format!("src/f{i}.txt"), b"x"); });
    let fin = faire_en(Op::Copy { srcs: vec![b.join("src")], dst: b.dir("dst") }, |ops, _| ops.cancel.store(true, SeqCst));
    assert!(noms(&b.join("dst/src")).len() < 3000);
    let Some(Undo::Created(v)) = fin.undo else { panic!("rien à annuler : {:?}", fin.erreurs) };
    assert!(faire(defaire(Undo::Created(v))).erreurs.is_empty());
    assert_eq!(noms(&b.join("dst")).len(), 0);
}

/// Deux éléments du même nom, un dossier avec un point, une archive à double extension.
#[test]
fn copie_noms_libres() {
    let b = Bac::neuf("noms");
    b.ecrire("a/Projet 2.0/x.txt", b"1");
    b.ecrire("b/Projet 2.0/x.txt", b"2");
    b.ecrire("a/sauvegarde.tar.gz", b"1");
    b.ecrire("dst/sauvegarde.tar.gz", b"0");
    let srcs = vec![b.join("a/Projet 2.0"), b.join("b/Projet 2.0"), b.join("a/sauvegarde.tar.gz")];
    let fin = faire(Op::Copy { srcs, dst: b.join("dst") });
    assert!(fin.erreurs.is_empty(), "{:?}", fin.erreurs);
    assert_eq!(noms(&b.join("dst")), ["Projet 2.0", "Projet 2.0 (2)", "sauvegarde (2).tar.gz", "sauvegarde.tar.gz"]);
    assert_eq!(std::fs::read(b.join("dst/Projet 2.0 (2)/x.txt")).unwrap(), b"2");
    // dans lui-même, même écrit autrement
    let dedans = PathBuf::from(b.join("a").to_string_lossy().to_uppercase()).join("projet 2.0");
    assert_eq!(faire(Op::Copy { srcs: vec![b.join("a")], dst: dedans }).erreurs.len(), 1);
}

// ---------- Renommage en lot ----------

/// Arrêté n'importe où, chaque fichier porte son ancien nom ou le nouveau, jamais un autre.
#[test]
fn renommage_en_lot_garde_les_noms() {
    let b = Bac::neuf("lot");
    let paires: Vec<_> = (0..300).map(|i| (b.ecrire(&format!("photo {i}.jpg"), i.to_string().as_bytes()), b.join(format!("Voyage {i}.jpg")))).collect();
    let cancel = AtomicBool::new(false);
    let lot = crate::ops::deplacer(&paires, &cancel, &|a| if a.fait == 120 { cancel.store(true, SeqCst) });
    assert!(lot.faits.len() < 300 && !lot.faits.is_empty());
    for (i, (de, vers)) in paires.iter().enumerate() {
        let f = if vers.exists() { vers } else { de };
        assert_eq!(std::fs::read(f).unwrap(), i.to_string().as_bytes());
    }
}

#[test]
fn renommage_en_lot_echange_et_chaine() {
    let b = Bac::neuf("echange");
    let f = |n: &str| b.join(n);
    for n in ["a", "b", "c", "d", "e", "Casse", "pris", "occupe"] {
        b.ecrire(n, n.as_bytes());
    }
    // a ↔ b ; c → d → e → f ; casse seule ; destination prise par un fichier hors du lot
    let paires = [("a", "b"), ("b", "a"), ("c", "d"), ("d", "e"), ("e", "f"), ("Casse", "casse"), ("pris", "occupe")].map(|(x, y)| (f(x), f(y)));
    let fin = faire(Op::Rename(paires.to_vec()));
    assert_eq!(fin.erreurs, ["occupe existe déjà"]);
    let lire = |n: &str| std::fs::read_to_string(f(n)).unwrap();
    assert_eq!([lire("a"), lire("b"), lire("d"), lire("e"), lire("f"), lire("pris"), lire("occupe")], ["b", "a", "c", "d", "e", "pris", "occupe"]);
    assert_eq!(noms(&b), ["a", "b", "casse", "d", "e", "f", "occupe", "pris"]);
    let Some(Undo::Moved(v)) = fin.undo else { panic!() };
    assert!(faire(defaire(Undo::Moved(v))).erreurs.is_empty());
    assert_eq!([lire("a"), lire("b"), lire("c"), lire("d"), lire("e")], ["a", "b", "c", "d", "e"]);
    assert!(noms(&b).contains(&"Casse".to_string()));
}

// ---------- Ctrl+Z ----------

/// Annulation arrêtée par un fichier pris : elle reste possible, au clavier comme par la fenêtre.
#[test]
fn annulation_ratee_reste_possible() {
    let b = Bac::neuf("undo");
    let f = b.ecrire("src/doc.txt", b"x");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.dir("dst")]);
    app.ops.submit(Op::Move { srcs: vec![f.clone()], dst: b.join("dst") });
    attendre_ops(&ctx, &mut app);
    let pris = tenir(&b.join("dst/doc.txt"));
    for _ in 0..2 {
        app.apply(Action::Undo);
        attendre_ops(&ctx, &mut app);
        assert!(app.blocage.is_some(), "la fenêtre « Réessayer »");
        app.laisser_blocage(); // refermée : l'annulation revient dans la pile
    }
    app.apply(Action::Undo);
    attendre_ops(&ctx, &mut app);
    drop(pris);
    let r = app.blocage.take().unwrap().reprise;
    app.ops.submit(r);
    attendre_ops(&ctx, &mut app);
    assert!(f.exists() && !b.join("dst/doc.txt").exists());
}

#[test]
fn corbeille_message_clair() {
    let b = Bac::neuf("corbeille");
    let f = b.ecrire("Rapport.txt", b"x");
    let _pris = tenir(&f);
    assert_eq!(faire(Op::Trash(vec![f])).erreurs, ["Rapport.txt : utilisé par un autre programme"]);
}

/// Restaurer quand la place a été reprise : message clair, et on peut recommencer.
#[test]
fn restauration_place_prise() {
    let b = Bac::neuf("place");
    let f = b.ecrire("a.txt", b"ancien");
    let Some(Undo::Trashed { paths, at }) = faire(Op::Trash(vec![f.clone()])).undo else { panic!() };
    std::fs::write(&f, b"nouveau").unwrap();
    let fin = faire(defaire(Undo::Trashed { paths: paths.clone(), at }));
    assert_eq!(fin.erreurs, ["a.txt existe déjà"]);
    std::fs::remove_file(&f).unwrap();
    assert!(faire(defaire(Undo::Trashed { paths, at })).erreurs.is_empty());
    assert_eq!(std::fs::read(&f).unwrap(), b"ancien");
}

// ---------- Zip ----------

#[test]
fn zip_garde_les_dates_et_la_marque_du_web() {
    let b = Bac::neuf("zip");
    let vieux = std::time::SystemTime::now() - Duration::from_secs(400 * 86_400);
    let f = b.ecrire("Projet/lisezmoi.txt", b"bonjour");
    std::fs::File::options().write(true).open(&f).unwrap().set_modified(vieux).unwrap();
    let zip = b.join("Projet.zip");
    assert!(faire(Op::Zip { srcs: vec![b.join("Projet")], dst: zip.clone() }).erreurs.is_empty());
    let marque = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    std::fs::write(b.join("Projet.zip:Zone.Identifier"), marque).unwrap();
    assert!(faire(Op::Unzip { zip, dst: b.join("sorti") }).erreurs.is_empty());
    let s = b.join("sorti/Projet/lisezmoi.txt");
    let ecart = std::fs::metadata(&s).unwrap().modified().unwrap().duration_since(vieux).map_or_else(|e| e.duration(), |d| d);
    assert!(ecart < Duration::from_secs(3), "{ecart:?}");
    assert_eq!(std::fs::read(b.join("sorti/Projet/lisezmoi.txt:Zone.Identifier")).unwrap(), marque);
    assert_eq!(noms(&b), ["Projet", "Projet.zip", "sorti"], "aucun .partiel laissé");
}

/// Fichier de plus de 4 Go (creux : presque rien sur le disque, mais une minute de compression).
/// `cargo test zip_plus_de_4_go -- --ignored`
#[test]
#[ignore]
fn zip_plus_de_4_go() {
    let b = Bac::neuf("zip4");
    let f = b.ecrire("gros.bin", b"");
    let taille = (4u64 << 30) + 12_345;
    {
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        use std::os::windows::io::AsRawHandle;
        let h = std::fs::File::options().write(true).open(&f).unwrap();
        let mut n = 0;
        unsafe { DeviceIoControl(h.as_raw_handle(), FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut()) };
        h.set_len(taille).unwrap();
    }
    let zip = b.join("gros.zip");
    let ops = Ops::new(&egui::Context::default());
    ops.submit(Op::Zip { srcs: vec![f], dst: zip.clone() });
    loop {
        if let OpEvent::Finished(f) = ops.rx.recv_timeout(Duration::from_secs(600)).unwrap() {
            assert!(f.errors.is_empty(), "{:?}", f.errors);
            break;
        }
    }
    let mut a = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    assert_eq!(a.by_index(0).unwrap().size(), taille);
}

// ---------- Git ----------

fn depot(b: &Bac) {
    git_t(b, &["init", "-q"]);
    git_t(b, &["config", "user.name", "test"]);
    git_t(b, &["config", "user.email", "test@example.invalid"]);
    b.ecrire("suivi.txt", b"v1\n");
    b.ecrire("ancien.txt", b"un texte assez long pour que git voie un renommage\n");
    git_t(b, &["add", "-A"]);
    git_t(b, &["commit", "-q", "-m", "init"]);
}

fn git_demande(req: crate::git::Req) -> crate::git::Resp {
    let g = crate::git::Git::new(&egui::Context::default());
    g.send(req);
    g.rx.recv_timeout(Duration::from_secs(60)).unwrap()
}

fn statut(b: &Bac) -> Vec<crate::git::Change> {
    match git_demande(crate::git::Req::Status(b.0.clone())) {
        crate::git::Resp::Status { changes, .. } => changes,
        _ => panic!(),
    }
}

fn reussi(r: crate::git::Resp) {
    let crate::git::Resp::Done { ok, msg, .. } = r else { panic!() };
    assert!(ok, "{msg}");
}

/// « Restaurer » un fichier ajouté le met à la Corbeille ; un renommé reprend son ancien nom.
#[test]
fn git_restaurer_ne_perd_rien() {
    let b = Bac::neuf("restaurer");
    depot(&b);
    let ajoute = b.ecrire("ajoute.txt", b"jamais commite");
    std::fs::rename(b.join("ancien.txt"), b.join("nouveau.txt")).unwrap();
    git_t(&b, &["add", "-A"]);
    let c = statut(&b);
    let r = c.iter().find(|c| c.rel == "nouveau.txt").unwrap();
    assert_eq!((r.kind, r.avant.as_deref()), (crate::git::Kind::Renamed, Some("ancien.txt")));
    for c in c {
        reussi(git_demande(crate::git::Req::Restore { root: b.0.clone(), rel: c.rel, avant: c.avant }));
    }
    assert!(statut(&b).is_empty());
    assert!(!ajoute.exists() && b.join("ancien.txt").exists() && !b.join("nouveau.txt").exists());
    crate::corbeille::restaurer(std::slice::from_ref(&ajoute), std::time::SystemTime::now() - Duration::from_secs(60)).expect("dans la Corbeille");
    assert_eq!(std::fs::read(&ajoute).unwrap(), b"jamais commite");
}

/// Commit d'un renommage (l'ancien nom part avec), et de 900 fichiers d'un coup.
#[test]
fn git_commit_renommage_et_gros_lot() {
    let b = Bac::neuf("commit");
    depot(&b);
    std::fs::rename(b.join("ancien.txt"), b.join("nouveau.txt")).unwrap();
    git_t(&b, &["add", "-A"]);
    std::fs::write(b.join("suivi.txt"), b"v2\n").unwrap(); // (pas choisi : reste à commiter)
    let files = vec!["nouveau.txt".to_string()];
    reussi(git_demande(crate::git::Req::Commit { root: b.0.clone(), files, anciens: vec!["ancien.txt".into()], msg: "renomme".into() }));
    assert_eq!(git_t(&b, &["ls-tree", "--name-only", "HEAD"]).lines().collect::<Vec<_>>(), ["nouveau.txt", "suivi.txt"]);
    assert_eq!(statut(&b).iter().map(|c| c.rel.as_str()).collect::<Vec<_>>(), ["suivi.txt"]);
    let files: Vec<String> = (0..900).map(|i| format!("lot/un-nom-de-fichier-de-longueur-ordinaire-{i:04}.txt")).collect();
    files.iter().for_each(|f| { b.ecrire(f, b"x"); });
    reussi(git_demande(crate::git::Req::Commit { root: b.0.clone(), files, anciens: vec![], msg: "lot".into() }));
    assert_eq!(statut(&b).len(), 1);
}

// ---------- Fenêtre ----------

/// Une image avec ces touches, comme le fait la boucle principale.
fn touches(ctx: &egui::Context, app: &mut App, t: &[egui::Key]) {
    let ev = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let events = t.iter().flat_map(|&k| [ev(k, true), ev(k, false)]).collect();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        app.tick();
        app.handle_keys();
        app.draw(ui);
        app.apply_actions();
    });
    out.textures_delta.clear();
}

/// Question ouverte : les touches ne font plus rien derrière, Entrée confirme, Échap renonce.
#[test]
fn question_garde_le_clavier() {
    use egui::Key;
    let b = Bac::neuf("question");
    let (f, g) = (b.ecrire("a.txt", b"x"), b.ecrire("b.txt", b"x"));
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 2);
    app.apply(Action::Select { path: f.clone(), ctrl: false, shift: false });
    app.confirm = Some(Confirm::Delete(vec![f.clone()]));
    touches(&ctx, &mut app, &[]);
    touches(&ctx, &mut app, &[Key::ArrowDown, Key::F2]);
    assert_eq!((app.tab().selection(), app.tab().renaming.is_none()), (vec![f.clone()], true));
    touches(&ctx, &mut app, &[Key::Escape]);
    assert!(app.confirm.is_none() && f.exists());
    app.confirm = Some(Confirm::Delete(vec![f.clone()]));
    touches(&ctx, &mut app, &[]);
    touches(&ctx, &mut app, &[Key::Enter]);
    assert!(app.confirm.is_none());
    attendre_ops(&ctx, &mut app);
    assert!(!f.exists() && g.exists() && app.lances.is_empty(), "supprimé, rien d'ouvert derrière");
}

/// La croix pendant une copie : la question, puis « Finir puis fermer » ou « Arrêter ».
#[test]
fn fermeture_pendant_une_copie() {
    let b = Bac::neuf("fermer");
    (0..2000).for_each(|i| { b.ecrire(&format!("src/f{i}.txt"), &[1; 3000]); });
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.dir("dst")]);
    assert!(!app.travaille(false));
    app.ops.submit(Op::Copy { srcs: vec![b.join("src")], dst: b.join("dst") });
    assert!(app.travaille(false) && app.travaille(true));
    app.fermeture = Fermeture::Question;
    touches(&ctx, &mut app, &[]);
    touches(&ctx, &mut app, &[egui::Key::Escape]);
    assert_eq!(app.fermeture, Fermeture::Non, "Échap : on reste");
    app.fermeture = Fermeture::Question;
    touches(&ctx, &mut app, &[]);
    touches(&ctx, &mut app, &[egui::Key::Enter]);
    assert_eq!(app.fermeture, Fermeture::Attend, "Entrée : finir puis fermer");
    attendre_ops(&ctx, &mut app);
    assert!(!app.travaille(false) && !app.ops.rate.load(SeqCst));
    assert_eq!(noms(&b.join("dst/src")).len(), 2000);
    // « Arrêter » : l'opération en cours s'arrête, la suivante n'a pas lieu
    app.ops.submit(Op::Copy { srcs: vec![b.join("src")], dst: b.join("dst") });
    app.ops.submit(Op::Delete(vec![b.join("src")]));
    app.ops.arreter();
    attendre_ops(&ctx, &mut app);
    assert_eq!(noms(&b.join("src")).len(), 2000);
}

/// Disque absent : l'onglet reste, le dit, et n'est pas oublié des réglages.
#[test]
fn onglet_d_un_disque_absent_garde() {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    let b = Bac::neuf("absent");
    let libre = (b'D'..=b'Z').rev().find(|l| unsafe { GetLogicalDrives() } & (1 << (l - b'A')) == 0).unwrap() as char;
    let absent = PathBuf::from(format!(r"{libre}:\Photos"));
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![absent.clone(), b.0.clone(), b.join("supprimé")]);
    assert_eq!(app.tabs.iter().map(|t| t.path.clone()).collect::<Vec<_>>(), [absent.clone(), b.0.clone()]);
    tourner(&ctx, &mut app, |a| a.tabs[0].error.is_some());
    assert_eq!(app.tabs[0].error.as_deref(), Some("introuvable"));
    assert!(app.settings_for_save().tabs.contains(&absent));
}

/// Dossier supprimé ailleurs : l'onglet dit qu'il est introuvable, pas « Vide ».
#[test]
fn onglet_d_un_dossier_supprime() {
    let b = Bac::neuf("supprime");
    let d = b.dir("ouvert");
    b.ecrire("ouvert/a.txt", b"x");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![d.clone()]);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 1);
    std::fs::remove_dir_all(&d).unwrap();
    tourner(&ctx, &mut app, |a| a.tab().error.is_some());
    assert_eq!(app.tab().error.as_deref(), Some("introuvable"));
}

/// Deux recherches coup sur coup : la seconde ne reçoit rien de la première.
#[test]
fn recherche_ne_melange_pas_deux_saisies() {
    let b = Bac::neuf("recherche");
    for i in 0..1500 {
        b.ecrire(&format!("d{}/pomme {i}.txt", i % 30), b"");
        b.ecrire(&format!("d{}/poire {i}.txt", i % 30), b"");
    }
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    tourner(&ctx, &mut app, |a| !a.tab().loading);
    for _ in 0..4 {
        for mot in ["pomme", "poire"] {
            app.tab_mut().recursive = true;
            app.tab_mut().filter = mot.into();
            app.apply(Action::StartSearch);
            std::thread::sleep(Duration::from_millis(15));
        }
        tourner(&ctx, &mut app, |a| a.tab().search.as_ref().is_some_and(|s| !s.running));
        let r = &app.tab().search.as_ref().unwrap().results;
        assert_eq!((r.len(), r.iter().filter(|e| e.name.starts_with("pomme")).count()), (1500, 0));
    }
}

/// Couper-coller : le presse-papiers n'est vidé que si les fichiers sont partis.
#[test]
fn coller_apres_couper_vide_au_bon_moment() {
    let b = Bac::neuf("couper");
    let (f, g) = (b.ecrire("src/a.txt", b"x"), b.ecrire("src/b.txt", b"x"));
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.dir("dst")]);
    crate::winx::set_files(&[f.clone(), g.clone()], true);
    let pris = tenir(&g);
    app.apply(Action::Paste(b.join("dst")));
    app.apply(Action::Paste(b.join("dst"))); // (Ctrl+V deux fois : une seule demande)
    attendre_ops(&ctx, &mut app);
    assert!(!f.exists() && g.exists());
    assert_eq!(crate::winx::get_files(), Some((vec![g.clone()], true)), "celui qui reste peut être recollé");
    drop(pris);
    app.laisser_blocage();
    app.apply(Action::Paste(b.join("dst")));
    attendre_ops(&ctx, &mut app);
    assert_eq!((crate::winx::get_files(), noms(&b.join("dst")).len()), (None, 2));
}

/// Glisser dans Files vers un autre disque copie, comme dans Windows.
#[test]
fn glisser_vers_un_autre_disque_copie() {
    let (Some(a), b) = (Bac::ailleurs("part"), Bac::neuf("arrive")) else { return };
    let (f, g) = (a.ecrire("a.txt", b"x"), b.ecrire("b.txt", b"x"));
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    app.apply(Action::DropInto { paths: vec![f.clone()], dst: b.dir("dst"), copy: false });
    app.apply(Action::DropInto { paths: vec![g.clone()], dst: b.join("dst"), copy: false });
    attendre_ops(&ctx, &mut app);
    assert!(f.exists() && !g.exists() && noms(&b.join("dst")) == ["a.txt", "b.txt"]);
}

/// Chemin tapé avec des « / » : mêmes tailles qu'avec des « \ », et total du dossier choisi.
#[test]
fn chemin_a_barres_et_total_des_dossiers() {
    let b = Bac::neuf("barres");
    b.ecrire("Projets/a/x.bin", &[0; 6000]);
    b.ecrire("Projets/y.bin", &[0; 3000]);
    let tape = b.to_string_lossy().replace('\\', "/");
    assert_eq!(crate::fsx::chemin_saisi(&format!("\"{tape}\"")), b.0);
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![PathBuf::from(tape)]);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 1 && a.sizes.map.values().any(|&t| t > 0));
    let e = app.tab().entries.clone();
    assert_eq!(app.sizes.map.get(&e[0].path), Some(&9000));
    assert_eq!(app.tab().entete(&app.sizes).1.texte(true), Some(crate::fsx::human_size(9000)));
    app.apply(Action::SelectAll);
    assert_eq!(app.tab().choix(&app.sizes).1.octets, 9000);
}

/// Tri par taille choisi pour un seul dossier : refait quand les tailles arrivent.
#[test]
fn tri_par_taille_d_un_seul_dossier() {
    let b = Bac::neuf("tri");
    b.ecrire("a-petit/x", &[0; 10]);
    b.ecrire("b-gros/x", &[0; 90_000]);
    b.ecrire("c-moyen/x", &[0; 5000]);
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    assert_ne!(app.s.sort, Sort::Size);
    app.apply(Action::Sort(Sort::Size));
    let ordre = |a: &App| (0..a.tab().view.len()).map(|i| a.tab().entry(i).unwrap().name.clone()).collect::<Vec<_>>();
    let croissant = app.sort_for(&b).1;
    let mut attendu = ["b-gros", "c-moyen", "a-petit"];
    if croissant {
        attendu.reverse();
    }
    tourner(&ctx, &mut app, |a| ordre(a) == attendu);
    assert_eq!(ordre(&app), attendu);
    // un dossier grossit, F5 : la nouvelle taille arrive après la liste, l'ordre suit
    b.ecrire("c-moyen/y", &[0; 900_000]);
    app.apply(Action::Refresh);
    let mut attendu = ["c-moyen", "b-gros", "a-petit"];
    if croissant {
        attendu.reverse();
    }
    tourner(&ctx, &mut app, |a| ordre(a) == attendu);
    assert_eq!(ordre(&app), attendu);
}

#[test]
fn dedans_et_chemins_deplaces() {
    let p = Path::new;
    assert!(crate::fsx::dedans(p(r"C:\Projets\a"), p(r"c:\projets")));
    assert!(!crate::fsx::dedans(p(r"C:\Projets2"), p(r"C:\Projets")), "voisin, pas dedans");
    // « İ » s'allonge en minuscules : la fin du chemin était coupée au mauvais endroit
    let m = |a: &str, b: &str, c: &str| crate::places::moved(p(a), p(b), p(c));
    assert_eq!(m(r"C:\İİİ\Été\x.txt", r"C:\İİİ", r"D:\n"), Some(PathBuf::from(r"D:\n\Été\x.txt")));
    assert_eq!(m(r"c:\a\B", r"C:\A", r"D:\n"), Some(PathBuf::from(r"D:\n\B")));
    assert_eq!(m(r"C:\ab", r"C:\a", r"D:\n"), None);
}

// ---------- Étape 2 : rapidité et confort ----------

/// Même nom : remplacer fusionne les dossiers, ignorer ne touche à rien, et tout s'annule.
#[test]
fn meme_nom_remplacer_ignorer_annuler() {
    use crate::ops::Transfert;
    // (« sans-corbeille » : comme sur une clé USB, l'ancien attend sous un autre nom)
    for (nom, corbeille) in [("fusion", true), ("sans-corbeille", false)] {
        let b = Bac::neuf(nom);
        let remplir = || {
            for d in ["src", "dst"] {
                let _ = std::fs::remove_dir_all(b.join(d));
            }
            b.ecrire("src/Projet/commun.txt", b"neuf");
            b.ecrire("src/Projet/sous/seul.txt", b"seul");
            b.ecrire("src/a.txt", b"neuf");
            b.ecrire("dst/Projet/commun.txt", b"vieux");
            b.ecrire("dst/Projet/garde.txt", b"garde");
            b.ecrire("dst/a.txt/dossier.txt", b"un dossier du nom d'un fichier");
        };
        let t = |deplacer| Transfert { srcs: vec![b.join("src/Projet"), b.join("src/a.txt")], dst: b.join("dst"), deplacer };
        let lire = |f: &str| std::fs::read_to_string(b.join(f)).unwrap_or_default();
        remplir();
        let fin = faire(Op::Verifier(t(false)));
        assert_eq!(fin.question.map(|q| q.pris().len()), Some(2), "rien n'est fait sans réponse");
        assert_eq!(lire("dst/Projet/commun.txt"), "vieux");
        for deplacer in [false, true] {
            remplir();
            let fin = faire(t(deplacer).fusion(false));
            assert!(fin.erreurs.is_empty(), "{:?}", fin.erreurs);
            assert_eq!([lire("dst/Projet/commun.txt"), lire("dst/Projet/sous/seul.txt"), lire("dst/Projet/garde.txt")], ["neuf", "seul", "garde"]);
            assert_eq!((lire("dst/a (2).txt"), lire("dst/a.txt/dossier.txt").is_empty()), ("neuf".into(), false), "un fichier ne remplace pas un dossier");
            assert_eq!(b.join("src/Projet").exists(), !deplacer);
            assert_eq!(noms(&b.join("dst/Projet")), ["commun.txt", "garde.txt", "sous"], "rien ne traîne");
            let retour = faire(defaire(fin.undo.unwrap()));
            assert!(retour.erreurs.is_empty(), "{:?}", retour.erreurs);
            assert_eq!([lire("src/Projet/commun.txt"), lire("src/Projet/sous/seul.txt")], ["neuf", "seul"]);
            assert_eq!(lire("dst/Projet/commun.txt"), if corbeille { "vieux" } else { "" });
            // Ctrl+Y puis Ctrl+Z encore
            let refait = faire(Op::Defaire { quoi: retour.undo.unwrap(), refaire: true });
            assert!(refait.erreurs.is_empty() && lire("dst/Projet/commun.txt") == "neuf", "{:?}", refait.erreurs);
            assert!(faire(defaire(refait.undo.unwrap())).erreurs.is_empty());
            assert_eq!(lire("dst/Projet/commun.txt"), if corbeille { "vieux" } else { "" });
        }
        remplir();
        let fin = faire(t(true).fusion(true));
        assert!(fin.erreurs.is_empty(), "{:?}", fin.erreurs);
        assert_eq!([lire("dst/Projet/commun.txt"), lire("src/Projet/commun.txt"), lire("dst/Projet/sous/seul.txt"), lire("src/a.txt")], ["vieux", "neuf", "seul", "neuf"]);
    }
}

/// Un remplacement qui échoue (source tenue) laisse l'ancien fichier en place.
#[test]
fn remplacement_refuse_garde_l_ancien() {
    for nom in ["refus", "refus-sans-corbeille"] {
        let b = Bac::neuf(nom);
        let (s, d) = (b.ecrire("src/a.txt", b"neuf"), b.ecrire("dst/a.txt", b"vieux"));
        let pris = tenir(&s);
        let fin = faire(crate::ops::Transfert { srcs: vec![s.clone()], dst: b.join("dst"), deplacer: false }.fusion(false));
        assert!(!fin.erreurs.is_empty());
        drop(pris);
        assert_eq!((std::fs::read(&d).unwrap(), noms(&b.join("dst"))), (b"vieux".to_vec(), vec!["a.txt".to_string()]));
    }
}

/// La question à l'écran : Entrée garde les deux, Échap ne fait rien, et le presse-papiers suit.
#[test]
fn question_des_noms_deja_pris() {
    use crate::app::Conflit;
    use egui::Key;
    let b = Bac::neuf("question");
    let f = b.ecrire("src/a.txt", b"neuf");
    b.ecrire("dst/a.txt", b"vieux");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.join("dst")]);
    let coller = |app: &mut App, coupe: bool| {
        crate::winx::set_files(std::slice::from_ref(&f), coupe);
        app.apply(Action::Paste(b.join("dst")));
        attendre_ops(&ctx, app);
        assert_eq!(app.conflits.len(), 1);
        touches(&ctx, app, &[]);
    };
    coller(&mut app, false);
    touches(&ctx, &mut app, &[Key::Escape]);
    attendre_ops(&ctx, &mut app);
    assert_eq!((app.conflits.len(), noms(&b.join("dst")).len()), (0, 1));
    coller(&mut app, false);
    touches(&ctx, &mut app, &[Key::Enter]);
    attendre_ops(&ctx, &mut app);
    assert_eq!(noms(&b.join("dst")), ["a (2).txt", "a.txt"]);
    coller(&mut app, true);
    app.repondre_conflit(Some(Conflit::Remplacer));
    attendre_ops(&ctx, &mut app);
    assert_eq!((std::fs::read(b.join("dst/a.txt")).unwrap(), f.exists(), crate::winx::get_files()), (b"neuf".to_vec(), false, None));
}

/// Ctrl+Z puis Ctrl+Y, plusieurs fois ; un travail neuf fait oublier ce qu'on pouvait rétablir.
#[test]
fn annuler_puis_retablir() {
    let b = Bac::neuf("retablir");
    let f = b.ecrire("a.txt", b"x");
    b.dir("dst");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    app.ops.submit(Op::Move { srcs: vec![f.clone()], dst: b.join("dst") });
    app.ops.submit(Op::Trash(vec![b.join("dst/a.txt")]));
    attendre_ops(&ctx, &mut app);
    let etat = |app: &App| (f.exists(), b.join("dst/a.txt").exists(), app.undo.len(), app.refaire.len());
    assert_eq!(etat(&app), (false, false, 2, 0));
    let attendu = [(Action::Undo, (false, true, 1, 1)), (Action::Undo, (true, false, 0, 2)), (Action::Redo, (false, true, 1, 1)), (Action::Redo, (false, false, 2, 0)), (Action::Redo, (false, false, 2, 0)), (Action::Undo, (false, true, 1, 1))];
    for (a, e) in attendu {
        app.apply(a);
        attendre_ops(&ctx, &mut app);
        assert_eq!(etat(&app), e);
    }
    app.ops.submit(Op::Copy { srcs: vec![b.join("dst/a.txt")], dst: b.0.clone() });
    attendre_ops(&ctx, &mut app);
    assert_eq!(app.refaire.len(), 0);
}

/// Un fichier créé, changé ou supprimé prend sa place exacte, sans retrier la liste.
#[test]
fn mise_a_jour_sur_place_egale_au_tri_complet() {
    let b = Bac::neuf("place");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    let mut graine = 7u64;
    let mut au_sort = |n: u64| { graine = graine.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (graine >> 33) % n };
    tourner(&ctx, &mut app, |a| !a.tab().loading);
    for (sort, asc) in [Sort::Name, Sort::Modified, Sort::Kind, Sort::Size].into_iter().flat_map(|s| [(s, true), (s, false)]) {
        app.s.sorts.clear();
        (app.s.sort, app.s.asc) = (sort, asc);
        app.recompute_view(0);
        for tour in 0..120 {
            let p = b.join(format!("{} {}{}", ["été", "Zoo", "fichier"][au_sort(3) as usize], au_sort(25), [".txt", ".png", ""][au_sort(3) as usize]));
            match au_sort(4) {
                0 if p.is_file() => std::fs::remove_file(&p).unwrap(),
                0 if p.is_dir() => std::fs::remove_dir(&p).unwrap(),
                1 if !p.exists() => std::fs::create_dir(&p).unwrap(),
                _ if !p.is_dir() => std::fs::write(&p, vec![1; au_sort(5000) as usize]).unwrap(),
                _ => {}
            }
            app.apply_path(&p, None);
            assert!(!app.tab().view_dirty);
            let voir = |a: &App| a.tab().view.iter().map(|&i| a.tab().entries[i].path.clone()).collect::<Vec<_>>();
            let vite = voir(&app);
            app.recompute_view(0);
            // (deux éléments égaux pour ce tri peuvent s'échanger)
            let cle = |v: &[PathBuf]| v.iter().map(|p| match sort { Sort::Size => p.metadata().map(|m| if m.is_dir() { "dossier".into() } else { m.len().to_string() }).unwrap(), _ => p.display().to_string() }).collect::<Vec<_>>();
            assert_eq!(cle(&vite), cle(&voir(&app)), "tour {tour}, tri {} {asc}", sort as u8);
        }
    }
}

/// Des milliers de fichiers d'un coup, y compris pendant la lecture du dossier : la liste est juste.
#[test]
fn rafale_de_fichiers() {
    let b = Bac::neuf("rafale");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    tourner(&ctx, &mut app, |a| !a.tab().loading && a.watch_ok);
    let ecrire = |lot: usize| (0..1500).for_each(|i| std::fs::write(b.join(format!("{lot}-{i}.txt")), b"x").unwrap());
    ecrire(0);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 1500);
    assert_eq!(app.tab().view.len(), 1500);
    // relecture en cours (F5) pendant que d'autres arrivent et que des anciens partent
    app.apply(Action::Refresh);
    ecrire(1);
    (0..700).for_each(|i| std::fs::remove_file(b.join(format!("0-{i}.txt"))).unwrap());
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 2300);
    assert_eq!(app.tab().view.len(), 2300);
}

/// Vue retenue pour un dossier, les autres gardent la leur ; « partout » et le réglage coupé.
#[test]
fn vue_par_dossier() {
    let b = Bac::neuf("vues");
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.dir("Photos"), b.dir("Textes")]);
    app.choisir_vue(true);
    assert!(app.grille());
    app.apply(Action::ActivateTab(1));
    assert!(!app.grille(), "l'autre dossier reste en liste");
    app.apply(Action::ActivateTab(0));
    assert!(app.grille());
    app.vue_partout();
    app.apply(Action::ActivateTab(1));
    assert!(app.grille() && app.s.vues.is_empty());
    app.s.vue_par_dossier = false;
    app.choisir_vue(false);
    app.apply(Action::ActivateTab(0));
    assert!(!app.grille(), "réglage coupé : une seule vue, comme avant");
}

#[test]
fn inverser_la_selection() {
    let b = Bac::neuf("inverser");
    ["a", "b", "c"].iter().for_each(|n| { b.ecrire(n, b""); });
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 3);
    app.apply(Action::Select { path: b.join("b"), ctrl: false, shift: false });
    app.apply(Action::InvertSel);
    assert_eq!(app.tab().selection(), [b.join("a"), b.join("c")]);
    app.apply(Action::InvertSel);
    assert_eq!(app.tab().selection(), [b.join("b")]);
}

/// « Éjecter » : Files lâche d'abord le disque, sinon Windows le dirait utilisé.
#[test]
fn ejecter_lache_le_disque() {
    use crate::viewer::Lancement;
    let b = Bac::neuf("ejecter");
    let racine = b.ancestors().last().unwrap().to_path_buf();
    let ctx = egui::Context::default();
    let mut app = appli(&ctx, vec![b.0.clone()]);
    tourner(&ctx, &mut app, |a| !a.watched.is_empty());
    assert!(!app.watched.is_empty());
    app.apply(Action::Ejecter(racine.clone()));
    assert!(app.watched.is_empty() && matches!(&app.lances[..], [Lancement::Ejecter(p)] if *p == racine));
    tourner(&ctx, &mut app, |_| true);
    assert!(app.watched.is_empty(), "pas repris à l'image suivante");
}

#[test]
fn vitesse_et_temps_restant() {
    let il_y_a = |s| Instant::now() - Duration::from_secs(s);
    let d = crate::app::Debit { points: [(il_y_a(4), 0)].into(), depuis: Some(il_y_a(4)) };
    let a = crate::copie::Avance { octets: 400 << 20, octets_total: 1000 << 20, ..Default::default() };
    assert_eq!(d.texte(&a).as_deref(), Some("100 Mo/s · 6 s"));
    let jeune = crate::app::Debit { points: [(il_y_a(1), 0)].into(), depuis: Some(il_y_a(1)) };
    assert_eq!(jeune.texte(&a), None, "une copie courte ne dit rien");
    assert_eq!([59, 60, 61, 3600, 3900].map(crate::fsx::human_duree), ["59 s", "1 min", "2 min", "1 h 00", "1 h 05"]);
}

/// Index coupé : le fil s'arrête et rend la mémoire.
#[test]
fn index_coupe_rend_la_memoire() {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let ix = crate::index::Index::start(&egui::Context::default());
    let reste = std::sync::Arc::downgrade(&ix.data);
    let autre = ix.clone();
    drop(ix);
    assert!(reste.upgrade().is_some(), "une fenêtre s'en sert encore");
    drop(autre);
    let t = Instant::now();
    while reste.strong_count() > 0 && t.elapsed().as_secs() < 20 {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(reste.strong_count(), 0);
}
