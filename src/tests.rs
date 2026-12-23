//! Tests des fonctions sans interface : renommage en lot, zip, annulation, tailles.
use crate::app::BatchRename;
use crate::extras::batch_names;
use std::path::{Path, PathBuf};

pub fn tmpdir(name: &str) -> PathBuf {
    // Compteur : un même nom réutilisé (boucles) ne retombe jamais sur un dossier que Windows
    // n'a pas encore fini d'effacer (.git verrouillé un instant après git).
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("explorateur-test-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn batch(paths: Vec<PathBuf>, pattern: &str, find: &str, replace: &str, regex: bool) -> BatchRename {
    BatchRename {
        paths,
        pattern: pattern.into(),
        find: find.into(),
        replace: replace.into(),
        regex,
        start: 1,
        fresh: false,
        preview: vec![],
        conflicts: vec![],
        preview_for: None,
    }
}

#[test]
fn renommage_motif_et_numeros() {
    let d = tmpdir("batch");
    let files: Vec<PathBuf> = (1..=3).map(|i| d.join(format!("photo {i}.jpg"))).collect();
    for f in &files {
        std::fs::write(f, b"x").unwrap();
    }
    let names: Vec<String> = batch_names(&batch(files.clone(), "Voyage {n:2}", "", "", false)).into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(names, ["Voyage 01.jpg", "Voyage 02.jpg", "Voyage 03.jpg"]);
    let names: Vec<String> = batch_names(&batch(files.clone(), "{nom}", "photo", "img", false)).into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(names, ["img 1.jpg", "img 2.jpg", "img 3.jpg"]);
    let names: Vec<String> = batch_names(&batch(files.clone(), "{nom}", r"photo (\d)", "$1-photo", true)).into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(names, ["1-photo.jpg", "2-photo.jpg", "3-photo.jpg"]);
    let names: Vec<String> = batch_names(&batch(files, "{nom}_{n}.{ext}", "", "", false)).into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(names, ["photo 1_1.jpg", "photo 2_2.jpg", "photo 3_3.jpg"]);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn regex_invalide_signalee() {
    let r = batch_names(&batch(vec![PathBuf::from("a.txt")], "{nom}", "(", "", true));
    assert!(r[0].is_err());
}

fn run_op(op: crate::ops::Op) -> (Vec<String>, Option<crate::ops::Undo>) {
    let ctx = egui::Context::default();
    let ops = crate::ops::Ops::new(&ctx);
    ops.submit(op);
    loop {
        if let crate::ops::OpEvent::Finished(f) = ops.rx.recv_timeout(std::time::Duration::from_secs(20)).expect("opération trop longue") { return (f.errors, f.undo) }
    }
}

#[test]
fn zip_puis_extraction() {
    let d = tmpdir("zip");
    let src = d.join("projet");
    std::fs::create_dir_all(src.join("sous")).unwrap();
    std::fs::write(src.join("a.txt"), b"bonjour").unwrap();
    std::fs::write(src.join("sous").join("b.txt"), vec![7u8; 50_000]).unwrap();
    let zip = d.join("projet.zip");
    let (err, undo) = run_op(crate::ops::Op::Zip { srcs: vec![src.clone()], dst: zip.clone() });
    assert!(err.is_empty(), "{err:?}");
    assert!(matches!(undo, Some(crate::ops::Undo::Created(_))));
    assert!(std::fs::metadata(&zip).unwrap().len() > 0);
    let out = d.join("extrait");
    let (err, _) = run_op(crate::ops::Op::Unzip { zip, dst: out.clone() });
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(std::fs::read(out.join("projet").join("a.txt")).unwrap(), b"bonjour");
    assert_eq!(std::fs::read(out.join("projet").join("sous").join("b.txt")).unwrap().len(), 50_000);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn deplacement_puis_annulation() {
    let d = tmpdir("undo");
    std::fs::create_dir_all(d.join("dst")).unwrap();
    let f = d.join("fichier.txt");
    std::fs::write(&f, b"x").unwrap();
    let (err, undo) = run_op(crate::ops::Op::Move { srcs: vec![f.clone()], dst: d.join("dst") });
    assert!(err.is_empty(), "{err:?}");
    assert!(!f.exists() && d.join("dst").join("fichier.txt").exists());
    let Some(crate::ops::Undo::Moved(pairs)) = undo else { panic!("pas d'annulation") };
    let (err, _) = run_op(crate::ops::Op::Defaire { quoi: crate::ops::Undo::Moved(pairs), refaire: false });
    assert!(err.is_empty(), "{err:?}");
    assert!(f.exists() && !d.join("dst").join("fichier.txt").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn copie_puis_annulation_corbeille() {
    let d = tmpdir("copyundo");
    std::fs::create_dir_all(d.join("dst")).unwrap();
    let f = d.join("doc.txt");
    std::fs::write(&f, b"x").unwrap();
    let (err, undo) = run_op(crate::ops::Op::Copy { srcs: vec![f.clone()], dst: d.join("dst") });
    assert!(err.is_empty(), "{err:?}");
    let Some(crate::ops::Undo::Created(created)) = undo else { panic!("pas d'annulation") };
    assert!(created[0].exists());
    let (err, _) = run_op(crate::ops::Op::Defaire { quoi: crate::ops::Undo::Created(created.clone()), refaire: false });
    assert!(err.is_empty(), "{err:?}");
    assert!(!created[0].exists() && f.exists());
    let _ = std::fs::remove_dir_all(d);
}

/// Compare l'ancien calcul (un seul thread, read_dir + metadata) au nouveau.
/// `cargo test --release bench_taille -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_taille() {
    let dir = PathBuf::from(std::env::var("BENCH_DIR").unwrap_or_else(|_| r"C:\Program Files".into()));
    fn naive(d: &Path) -> u64 {
        let mut t = 0;
        let mut stack = vec![d.to_path_buf()];
        while let Some(p) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    stack.push(e.path());
                } else if let Ok(m) = e.metadata() {
                    t += m.len();
                }
            }
        }
        t
    }
    let _ = naive(&dir); // réchauffe le cache disque pour comparer à armes égales
    let t0 = std::time::Instant::now();
    let a = naive(&dir);
    let old = t0.elapsed();
    let (b, cached, new) = crate::sizes::bench(&dir);
    println!("{}: ancien {:?} ({a} o) | nouveau {:?} ({b} o, {cached} sous-dossiers mis en cache)", dir.display(), old, new);
}

#[test]
fn conversion_par_le_lecteur() {
    let Some(viewer) = crate::viewer::find() else {
        eprintln!("lecteur universel absent : test sauté");
        return;
    };
    let d = tmpdir("convert");
    let src = d.join("carre.png");
    image::RgbaImage::from_pixel(32, 32, image::Rgba([46, 94, 158, 255])).save(&src).unwrap();
    let (created, errors) = crate::viewer::convert(&viewer, "webp", &[src]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(created[0].extension().unwrap(), "webp");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn index_recherche_et_sauvegarde() {
    let d = tmpdir("index");
    std::fs::create_dir_all(d.join("Projets").join("MonProjet")).unwrap();
    std::fs::write(d.join("Projets").join("MonProjet").join("rapport_final.docx"), b"x").unwrap();
    std::fs::write(d.join("Projets").join("notes.txt"), b"x").unwrap();
    std::fs::write(d.join("final-cut.mp4"), b"x").unwrap();
    let ix = crate::index::scan_dir_for_test(&d);
    // insensible à la casse, sous-chaîne, chemin complet reconstruit
    let hits = ix.search("MONPROJ", 10);
    assert_eq!(hits.len(), 1);
    assert_eq!(crate::index::real_case(&hits[0].path), d.join("Projets").join("MonProjet"));
    assert!(hits[0].is_dir);
    let hits = ix.search("final", 10);
    let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.contains(&"rapport_final.docx") && names.contains(&"final-cut.mp4"));
    assert_eq!(names[0], "final-cut.mp4", "le préfixe passe devant");
    // sauvegarde / rechargement
    let f = d.join("index.bin");
    let back = crate::index::roundtrip(&ix, &f).expect("relecture");
    assert_eq!(back.len(), ix.len());
    assert_eq!(crate::index::real_case(&back.search("notes", 5)[0].path), d.join("Projets").join("notes.txt"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn index_filtres() {
    let d = tmpdir("index-filtres");
    let sous = d.join("Photos");
    std::fs::create_dir_all(&sous).unwrap();
    std::fs::write(sous.join("plage.png"), vec![0u8; 3000]).unwrap();
    std::fs::write(sous.join("plage.txt"), b"x").unwrap();
    std::fs::write(d.join("gros.bin"), vec![0u8; 100_000]).unwrap();
    std::fs::write(d.join("limite.bin"), vec![0u8; 99_000]).unwrap(); // même cran que 100 000
    set_age(&d.join("gros.bin"), 60 * 24 * 10);
    let f = d.join("index.bin");
    let ix = crate::index::roundtrip(&crate::index::scan_dir_for_test(&d), &f).expect("relecture");
    let noms = |q: &str| ix.search(q, 10).into_iter().map(|h| h.name).collect::<Vec<_>>();
    assert_eq!(noms("plage type:image"), ["plage.png"]);
    assert_eq!(noms("*.bin"), ["limite.bin", "gros.bin"], "plus récent d'abord");
    assert_eq!(noms("*.bin dm:7d"), ["limite.bin"]);
    assert_eq!(noms("size:>=100000"), ["gros.bin"], "la borne est vérifiée sur le disque");
    assert_eq!(noms("ext:bin size:<99001"), ["limite.bin"]);
    assert_eq!(noms("type:dossier pho"), ["photos"]);
    assert!(noms("size:abc").is_empty());
    let _ = std::fs::remove_dir_all(d);
}

/// `cargo test --release bench_index -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_index() {
    let (d, t) = crate::index::full_scan_for_test();
    println!("index de tous les disques fixes : {} éléments en {t:?}", d.len());
    for q in ["readme", "zz", ".rs", "read ext:md", "ext:rs", "*.psd", "rap*.p??", "type:image dm:7d", "size:>1gb", "type:code size:10kb..20kb", "dm:today"] {
        let mut temps: Vec<std::time::Duration> = (0..9)
            .map(|_| {
                let t0 = std::time::Instant::now();
                std::hint::black_box(d.search(q, 40));
                t0.elapsed()
            })
            .collect();
        temps.sort();
        println!("  recherche « {q} » : {} résultats, médiane {:?}, pire {:?}", d.search(q, 40).len(), temps[4], temps[8]);
    }
    println!("  mémoire de l'index ≈ {} Mo", d.mem_bytes() / 1_000_000);
}


#[test]
fn apercu_rapide_repli_silencieux() {
    let ctx = egui::Context::default();
    let f = PathBuf::from(r"C:\Windows\win.ini");
    // 1. lecteur introuvable → repli immédiat
    let (tx, rx) = crossbeam_channel::unbounded();
    let wait = std::time::Duration::from_secs(5); // large : le PC peut être chargé pendant les tests
    crate::viewer::quick_look_within(Path::new(r"C:\nexiste\pas\lecteur.exe"), &f, tx, ctx.clone(), wait);
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(2)).ok(), Some(f.clone()));
    // 2. « lecteur » qui sort en erreur tout de suite (where.exe refuse --apercu) → repli
    let (tx, rx) = crossbeam_channel::unbounded();
    crate::viewer::quick_look_within(Path::new(r"C:\Windows\System32\where.exe"), &f, tx, ctx, wait);
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(8)).ok(), Some(f));
}

/// Mesure sans fenêtre (règle n°0 : rien à l'écran, aucun focus pris) : l'app complète tourne
/// avec egui + le rendu CPU dans un tampon en mémoire, sur un dossier de 10 000 fichiers.
/// Mesure le temps jusqu'à la première image où la liste est affichée, et la mémoire du processus.
/// `cargo test --release bench_affichage -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_affichage() {
    // Mode test : nom d'app à part (journal de plantage, caches), jamais l'état de l'utilisateur.
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
    let d = tmpdir("bench10k");
    for i in 0..10_000 {
        std::fs::write(d.join(format!("fichier {i:05}.txt")), b"x").unwrap();
    }
    let (w, h) = (1280usize, 800usize);
    let mut buf = vec![[0u8; 4]; w * h];
    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
    let frame = |ctx: &egui::Context, app: &mut crate::app::App, renderer: &mut EguiSoftwareRender, buf: &mut Vec<[u8; 4]>| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            app.tick();
            app.draw(ui);
            app.apply_actions();
        });
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        renderer.render(&mut BufferMutRef::new(buf, w, h), &prims, &out.textures_delta, out.pixels_per_point);
        out.textures_delta.clear();
    };
    let t0 = std::time::Instant::now();
    let ctx = egui::Context::default();
    let s = crate::app::Settings {
        tabs: vec![d.clone()],
        global_index: false,
        folder_sizes: false,
        ..Default::default()
    };
    let mut app = crate::app::App::new(&ctx, s);
    let t_new = t0.elapsed();
    frame(&ctx, &mut app, &mut renderer, &mut buf);
    let t_first = t0.elapsed();
    // On attend que la liste soit chargée, triée et dessinée.
    let mut frames = 1;
    while (app.tab().loading || app.tab().view.len() < 10_000) && t0.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        frame(&ctx, &mut app, &mut renderer, &mut buf);
        frames += 1;
    }
    frame(&ctx, &mut app, &mut renderer, &mut buf);
    let t_list = t0.elapsed();
    // image suivante, sans changement : coût d'un rafraîchissement à l'état stable
    let t1 = std::time::Instant::now();
    frame(&ctx, &mut app, &mut renderer, &mut buf);
    let t_steady = t1.elapsed();
    let ram = mem_mb();
    println!(
        "10 000 fichiers : App::new {:.1} ms, 1re image {:.1} ms, liste affichée {:.1} ms ({frames} images), image stable {:.1} ms, RAM du processus {ram:.0} Mo (privé)",
        t_new.as_secs_f64() * 1e3,
        t_first.as_secs_f64() * 1e3,
        t_list.as_secs_f64() * 1e3,
        t_steady.as_secs_f64() * 1e3,
    );
    assert_eq!(app.tab().view.len(), 10_000);
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Mémoire privée du processus (Mo).
fn mem_mb() -> f64 {
    let out = crate::winx::hidden_cmd("powershell.exe")
        .args(["-NoProfile", "-Command", &format!("(Get-Process -Id {}).PrivateMemorySize64", std::process::id())])
        .output()
        .ok();
    out.and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().ok()).unwrap_or(0.0) / 1_048_576.0
}

#[test]
fn comparaison_de_versions() {
    use socle::update::is_newer;
    assert!(is_newer("v0.3.0", "0.2.0"));
    assert!(is_newer("v0.2.1", "0.2.0"));
    assert!(is_newer("1.0", "0.9.9"));
    assert!(!is_newer("v0.2.0", "0.2.0"));
    assert!(!is_newer("v0.1.9", "0.2.0"));
    assert!(!is_newer("nimporte", "0.2.0"));
}

#[test]
fn taille_de_dossier() {
    let d = tmpdir("sizes");
    std::fs::create_dir_all(d.join("a").join("b")).unwrap();
    std::fs::write(d.join("a").join("x.bin"), vec![0u8; 1000]).unwrap();
    std::fs::write(d.join("a").join("b").join("y.bin"), vec![0u8; 2345]).unwrap();
    let ctx = egui::Context::default();
    let mut s = crate::sizes::Sizes::new(&ctx);
    s.focus(vec![d.join("a")]);
    let t0 = std::time::Instant::now();
    while !s.map.contains_key(&d.join("a")) && t0.elapsed().as_secs() < 10 {
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(s.map.get(&d.join("a")).copied(), Some(3345));
    assert!(s.invalidate(&d.join("a").join("x.bin")));
    assert!(!s.map.contains_key(Path::new(&d.join("a"))));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn miniature_avec_cache_disque() {
    let d = tmpdir("miniature");
    let png = d.join("a.png");
    image::RgbaImage::from_pixel(600, 300, image::Rgba([200, 50, 50, 255])).save(&png).unwrap();
    let disk = socle::images::DiskCache { dir: d.join("cache") };
    let img = crate::thumbs::decode(&png, 128, &disk).expect("miniature");
    assert_eq!(img.size, [128, 64]);
    // 2ᵉ passage : servie par le cache disque
    assert!(std::fs::read_dir(&disk.dir).unwrap().count() >= 1);
    assert_eq!(crate::thumbs::decode(&png, 128, &disk).unwrap().size, [128, 64]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn glisser_objet_de_donnees_du_shell() {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    let d = tmpdir("glisser");
    let (a, b) = (d.join("a.txt"), d.join("sous").join("b.txt"));
    std::fs::create_dir_all(b.parent().unwrap()).unwrap();
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
    // Fichiers de deux dossiers différents : l'objet doit proposer CF_HDROP (ce que lisent Bureau, Discord…).
    let obj = crate::winx::shell_data_object(&[a, b]).expect("objet de données");
    let fmt = FORMATETC {
        cfFormat: windows::Win32::System::Ole::CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    assert!(unsafe { obj.QueryGetData(&fmt) }.is_ok());
    let _ = std::fs::remove_dir_all(&d);
}

/// git dans un dossier de test (identité locale à la commande, rien dans la config de l'utilisateur).
pub fn git_t(dir: &std::path::Path, args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW : sa propre console, comme dans l'app
        .output()
        .expect("git");
    assert!(o.status.success(), "git {args:?} ({:?}) : {} {}", o.status, String::from_utf8_lossy(&o.stderr), String::from_utf8_lossy(&o.stdout));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn rafale_instantanes_diff_restauration() {
    use crate::git::{burst_restore, snapshot};
    let mut raw = std::collections::HashSet::new();
    let mut eol = std::collections::HashMap::new();
    let d = tmpdir("rafale");
    git_t(&d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "v1\n").unwrap();
    std::fs::write(d.join("c.txt"), "garde\n").unwrap();
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    // Changement non commité AVANT la passe : il doit survivre à l'annulation de la passe.
    std::fs::write(d.join("a.txt"), "v2\n").unwrap();
    let s0 = snapshot(&d, None, &[]).expect("instantané de base");
    raw.extend(s0.raw);
    eol.extend(s0.eol);
    let base = s0.tree;
    let index_avant = git_t(&d, &["diff", "--cached", "--stat"]);

    // La passe : a modifié, b créé, c supprimé.
    std::fs::write(d.join("a.txt"), "v3\n").unwrap();
    std::fs::write(d.join("b.txt"), "nouveau\n").unwrap();
    std::fs::remove_file(d.join("c.txt")).unwrap();
    let files: Vec<String> = ["a.txt", "b.txt", "c.txt"].iter().map(|s| s.to_string()).collect();
    let s1 = snapshot(&d, Some(&base), &files).expect("instantané de fin");
    raw.extend(s1.raw);
    let (after, skipped) = (s1.tree, s1.skipped);
    assert!(skipped.is_empty());
    let diff = git_t(&d, &["diff", &base, &after]);
    assert!(diff.contains("-v2") && diff.contains("+v3"), "{diff}");
    assert!(diff.contains("+nouveau") && diff.contains("-garde"), "{diff}");
    let lines = crate::git::parse_diff(&diff);
    assert_eq!(lines.iter().filter(|l| l.kind == crate::git::LineKind::File).count(), 3);

    // Annuler la passe : retour à l'état d'avant la passe (v2, pas le commit v1).
    let r = burst_restore(&d, &base, &after, &files, &["b.txt".to_string()], &raw, &eol).expect("restauration");
    raw.extend(r.raw.clone());
    let (undo, post, kept) = (r.undo, r.post, r.kept);
    assert_eq!(kept, 0);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap().trim(), "v2");
    assert!(!d.join("b.txt").exists());
    assert_eq!(std::fs::read_to_string(d.join("c.txt")).unwrap().trim(), "garde");
    // Rétablir.
    burst_restore(&d, &undo, &post, &files, &["c.txt".to_string()], &raw, &eol).expect("rétablir");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap().trim(), "v3");
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap().trim(), "nouveau");
    assert!(!d.join("c.txt").exists());
    // L'index et l'historique du dépôt n'ont pas bougé.
    assert_eq!(git_t(&d, &["diff", "--cached", "--stat"]), index_avant);
    assert_eq!(git_t(&d, &["rev-list", "--count", "HEAD"]).trim(), "1");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn rafale_regroupement() {
    use crate::app::Act;
    let mut b = crate::bursts::Bursts::default();
    let root = std::path::Path::new("C:/depot");
    assert!(b.watch_repo(root).is_some());
    assert!(b.watch_repo(root).is_none(), "base demandée une seule fois");
    b.record(root, "a.rs".into(), Act::Modified);
    b.record(root, "tmp.rs".into(), Act::Created);
    b.record(root, "tmp.rs".into(), Act::Removed); // créé puis supprimé : rien de net
    b.record(root, "n.rs".into(), Act::Created);
    b.record(root, "n.rs".into(), Act::Modified); // reste « créé »
    assert_eq!(b.list.len(), 1, "une seule passe tant qu'il n'y a pas 20 s de silence");
    let p = &b.list[0];
    assert_eq!(p.files.len(), 2);
    assert!(matches!(p.files["n.rs"], Act::Created));
    assert!(b.tick().is_empty(), "pas encore close");
    b.mute(root, &["a.rs".to_string()]);
    b.record(root, "a.rs".into(), Act::Removed);
    assert!(matches!(b.list[0].files["a.rs"], Act::Modified), "événements d'une restauration ignorés");
}

/// Rendu sans fenêtre d'une image de l'app en PNG (règle n° 0 : rien à l'écran).
/// `prepare` règle l'app ; `ready` dit quand l'image est prête.
#[cfg(test)]
/// Événements egui à passer à la prochaine image d'une capture (clic droit pour un menu…).
static CAPTURE_EVENTS: std::sync::Mutex<Vec<egui::Event>> = std::sync::Mutex::new(Vec::new());

pub fn capture_png(
    out: &Path,
    s: crate::app::Settings,
    w: usize,
    h: usize,
    mut prepare: impl FnMut(&mut crate::app::App, u32),
    ready: impl Fn(&crate::app::App) -> bool,
) {
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
    // Mode test : nom d'app à part (journal de plantage, cache), jamais l'état de l'utilisateur.
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    // CAPTURE_LANG=en : capture en anglais (sinon français)
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], &std::env::var("CAPTURE_LANG").unwrap_or_else(|_| "fr".into()));
    // tampon 0x00RRGGBB comme la fenêtre : fond d'image et verre de l'habillage, puis egui (BGRA)
    let mut buf = vec![0u32; w * h];
    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
    let ctx = egui::Context::default();
    // CAPTURE_PPP=1.25 : même échelle que les maquettes (1600 × 1000 pixels = 1280 × 800 points)
    let ppp: f32 = std::env::var("CAPTURE_PPP").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    ctx.set_zoom_factor(ppp);
    let mut app = crate::app::App::new(&ctx, s);
    let t0 = std::time::Instant::now();
    let mut n = 0u32;
    loop {
        prepare(&mut app, n);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32) / ppp)),
            // événements egui préparés par le test (jamais d'entrée simulée au niveau du système)
            events: std::mem::take(&mut *CAPTURE_EVENTS.lock().unwrap()),
            ..Default::default()
        };
        let mut o = ctx.run_ui(raw, |ui| {
            app.tick();
            // disques fictifs : jamais ceux de la machine dans une capture
            let go = 1u64 << 30;
            app.drives = vec![
                crate::fsx::Drive { root: PathBuf::from(r"C:\"), fixed: true, label: "System".into(), total: 476 * go, free: 182 * go },
                crate::fsx::Drive { root: PathBuf::from(r"D:\"), fixed: true, label: "Data".into(), total: 931 * go, free: 604 * go },
            ];
            app.draw(ui);
            app.apply_actions();
        });
        let prims = ctx.tessellate(o.shapes, o.pixels_per_point);
        app.hab.composer(&ctx, &mut buf, w, h);
        let px: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut buf[..]);
        renderer.render(&mut BufferMutRef::new(px, w, h), &prims, &o.textures_delta, o.pixels_per_point);
        o.textures_delta.clear();
        n += 1;
        if (ready(&app) && n > 12) || t0.elapsed().as_secs() > 20 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let raw: Vec<u8> = buf.iter().flat_map(|&v| [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]).collect();
    image::RgbaImage::from_raw(w as u32, h as u32, raw).unwrap().save(out).unwrap();
}

/// Capture de la vue Dev avec des passes d'agent (E1).
/// `CAPTURE_DIR=<dossier> cargo test --release capture_passes -- --ignored`
#[test]
#[ignore]
fn capture_passes() {
    use crate::app::Act;
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-passes");
    git_t(&d, &["init", "-q"]);
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src").join("main.rs"), "fn main() {\n    println!(\"bonjour\");\n}\n").unwrap();
    std::fs::write(d.join("README.md"), "# Démo\n").unwrap();
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    let root = PathBuf::from(git_t(&d, &["rev-parse", "--show-toplevel"]).trim().replace('/', "\\"));
    for dark in [false, true] {
        let s = crate::app::Settings { tabs: vec![d.clone()], dev: true, dark: Some(dark), global_index: false, folder_sizes: false, ..Default::default() };
        let r2 = root.clone();
        let d2 = d.clone();
        let mut stage = 0;
        capture_png(
            &outdir.join(format!("passes-{}.png", if dark { "sombre" } else { "clair" })),
            s,
            1400,
            860,
            move |app, _| {
                // 1. attendre le dépôt et son instantané de base ; 2. simuler une passe ; 3. l'afficher.
                if stage == 0 && app.repo.is_some() && app.bursts.snapshot_of(&r2).is_some() {
                    std::fs::write(d2.join("src").join("main.rs"), "fn main() {\n    println!(\"bonjour, monde\");\n    let x = 42;\n}\n").unwrap();
                    std::fs::write(d2.join("src").join("lib.rs"), "pub fn aide() {}\n").unwrap();
                    app.bursts.record(&r2, "src/main.rs".into(), Act::Modified);
                    app.bursts.record(&r2, "src/lib.rs".into(), Act::Created);
                    app.bursts.record(&r2, "README.md".into(), Act::Modified);
                    let id = app.bursts.list[0].id;
                    app.burst_expanded.insert(id);
                    app.actions.push(crate::app::Action::BurstView(id));
                    stage = 1;
                }
            },
            |app| app.burst_diff.as_ref().map(|d| !d.1.is_empty()).unwrap_or(false),
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Fixe la date de modification d'un fichier (il y a `mins` minutes).
fn set_age(p: &Path, mins: u64) {
    vieillir(p, mins * 60);
}

#[test]
fn recents_index_dates_et_zones_bruyantes() {
    let d = tmpdir("recents-index");
    let w = |rel: &str, mins: u64| {
        let p = d.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        set_age(&p, mins);
    };
    w("Vidéos/export final.mp4", 3);
    w("Téléchargements/facture.pdf", 30);
    w("Projets/vieux.txt", 60 * 24 * 40);
    w("AppData/Local/cache.bin", 1); // zone bruyante
    w("Projets/.git/index", 1); // dossier caché
    w("Projets/build.log", 1); // fichier technique
    w("Projets/target/release/app.exe", 1); // build
    let ix = crate::index::scan_dir_for_test(&d);
    let r = ix.recent(10);
    let names: Vec<String> = r.iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["export final.mp4", "facture.pdf", "vieux.txt"], "du plus récent au plus ancien, sans le bruit");
    // Les dates survivent à la sauvegarde (format v2).
    let f = d.join("index.bin");
    let back = crate::index::roundtrip(&ix, &f).expect("relecture");
    assert_eq!(back.recent(10).len(), 3);
    assert_eq!(back.recent(1)[0].1, r[0].1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn recents_filtres() {
    use crate::recents::noisy_path;
    assert!(!noisy_path(Path::new(r"Users\moi\Vidéos\montage.mp4")));
    assert!(noisy_path(Path::new(r"Users\moi\AppData\Roaming\x.json")));
    assert!(noisy_path(Path::new(r"Program Files\App\data.bin")));
    assert!(noisy_path(Path::new(r"Dev\projet\node_modules\a.js")));
    assert!(noisy_path(Path::new(r"Users\moi\Documents\~$rapport.docx")));
    assert!(noisy_path(Path::new(r"Users\moi\Downloads\film.mkv.crdownload")));
    assert!(!noisy_path(Path::new(r"Users\moi\Downloads\film.mkv")));
    assert!(crate::recents::is_recents(&crate::recents::path()));
    assert!(!crate::recents::path().is_dir(), "chemin virtuel, jamais un vrai dossier");
}

#[test]
fn recents_surveillance_en_direct() {
    let d = tmpdir("recents-live");
    std::fs::create_dir_all(d.join("Captures")).unwrap();
    std::fs::create_dir_all(d.join(".cache")).unwrap();
    // Surveillance d'un dossier de test (jamais des vrais disques dans un test).
    let live = crate::recents::Live::start(std::slice::from_ref(&d));
    std::thread::sleep(std::time::Duration::from_millis(200));
    std::fs::write(d.join("Captures").join("partie 1.png"), b"x").unwrap();
    std::fs::write(d.join(".cache").join("bruit.bin"), b"x").unwrap();
    let t0 = std::time::Instant::now();
    while live.generation.load(std::sync::atomic::Ordering::Relaxed) == 0 && t0.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let v = crate::recents::collect(None, Some(&live.map()), 50);
    let names: Vec<&str> = v.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["partie 1.png"]);
    assert!(v[0].display.as_deref().unwrap().contains("Captures"));
    drop(live);
    let _ = std::fs::remove_dir_all(&d);
}

/// Capture de l'onglet « Récents » (E2), sans fenêtre.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_recents -- --ignored`
#[test]
#[ignore]
fn capture_recents() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-recents");
    for (rel, mins) in [
        ("Vidéos/Exports/montage v3 final.mp4", 2u64),
        ("Images/Captures/Capture 2026-11-20 191502.png", 5),
        ("Téléchargements/facture-novembre.pdf", 18),
        ("Documents/notes réunion.docx", 47),
        ("Dev/explorateur/src/recents.rs", 65),
        ("Musique/mix.flac", 300),
    ] {
        let p = d.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0u8; 1200 * (mins as usize + 1)]).unwrap();
        set_age(&p, mins);
    }
    let live = crate::recents::Live::start(std::slice::from_ref(&d));
    for f in ["Vidéos/Exports/montage v3 final.mp4", "Images/Captures/Capture 2026-11-20 191502.png"] {
        let p = d.join(f.replace('/', "\\"));
        std::fs::write(&p, b"maj").unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    // Les autres fichiers viennent d'un « index » de test.
    let ix = std::sync::Arc::new(std::sync::RwLock::new(crate::index::scan_dir_for_test(&d)));
    let s = crate::app::Settings { tabs: vec![crate::recents::path()], global_index: false, folder_sizes: false, ..Default::default() };
    let mut live = Some(live);
    capture_png(
        &outdir.join("recents.png"),
        s,
        1400,
        700,
        move |app, n| {
            if n == 0 {
                app.s.global_index = true; // sans lancer le vrai index
                app.recents_live = live.take().map(std::rc::Rc::new);
                app.index = Some(crate::index::Index { data: ix.clone(), scanning: Default::default(), reveil: crossbeam_channel::bounded(1).0 });
                app.actions.push(crate::app::Action::Refresh);
            }
        },
        |app| app.tab().view.len() >= 6,
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn carte_disposition_en_carres() {
    use crate::spacemap::squarify;
    let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 500.0));
    let vals = [500.0, 250.0, 120.0, 60.0, 40.0, 20.0, 6.0, 3.0, 1.0];
    let rs = squarify(&vals, area);
    let total: f64 = vals.iter().sum();
    let a_tot = (area.width() * area.height()) as f64;
    for (v, r) in vals.iter().zip(&rs) {
        // aire proportionnelle (à 1 % près) et dans la zone
        let a = (r.width() * r.height()) as f64;
        assert!((a - v / total * a_tot).abs() < a_tot * 0.01, "{v} → {r:?}");
        assert!(area.expand(0.01).contains_rect(*r), "{r:?} hors de {area:?}");
    }
    for i in 0..rs.len() {
        for j in i + 1..rs.len() {
            let inter = rs[i].intersect(rs[j]);
            assert!(inter.width() <= 0.01 || inter.height() <= 0.01, "chevauchement {i}/{j}");
        }
    }
    // « en carrés » : le plus gros rectangle n'est pas une bande fine
    let r0 = rs[0];
    assert!(r0.width().max(r0.height()) / r0.width().min(r0.height()) < 3.0, "{r0:?}");
}

#[test]
fn carte_arbre_et_regroupement() {
    let d = tmpdir("carte");
    std::fs::create_dir_all(d.join("Jeux").join("Gros")).unwrap();
    std::fs::write(d.join("Jeux").join("Gros").join("data.pak"), vec![0u8; 400_000]).unwrap();
    std::fs::write(d.join("Jeux").join("lanceur.exe"), vec![0u8; 50_000]).unwrap();
    std::fs::write(d.join("film.mkv"), vec![0u8; 300_000]).unwrap();
    for i in 0..30 {
        std::fs::write(d.join(format!("miette{i}.txt")), b"x").unwrap();
    }
    let mut sizes = std::collections::HashMap::new();
    sizes.insert(d.join("Jeux"), 450_000u64);
    sizes.insert(d.join("Jeux").join("Gros"), 400_000u64);
    let t = crate::spacemap::build(&d, &sizes);
    assert_eq!(t.size, 450_000 + 300_000 + 30);
    let names: Vec<&str> = t.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names[..2], ["Jeux", "film.mkv"], "du plus gros au plus petit");
    assert_eq!(t.children.last().unwrap().rest, Some(30), "les miettes sont regroupées : {names:?}");
    let jeux = &t.children[0];
    assert_eq!(jeux.children[0].name, "Gros", "un niveau de plus pour les gros dossiers");
    assert_eq!(jeux.children[0].children[0].name, "data.pak");
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
    let tiles = crate::spacemap::layout(&t, area);
    assert!(tiles.iter().any(|x| x.name == "data.pak" && x.depth == 2), "contenu imbriqué dessiné");
    let _ = std::fs::remove_dir_all(&d);
}

/// Capture de la carte de l'espace (E3), sans fenêtre.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_carte -- --ignored`
#[test]
#[ignore]
fn capture_carte() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-carte");
    let files: [(&str, usize); 14] = [
        ("SteamLibrary/Jeu A/data/textures.pak", 9_000_000),
        ("SteamLibrary/Jeu A/data/audio.pak", 3_500_000),
        ("SteamLibrary/Jeu A/jeu.exe", 900_000),
        ("SteamLibrary/Jeu B/contenu.pak", 6_000_000),
        ("SteamLibrary/Jeu B/films/intro.mp4", 2_500_000),
        ("Vidéos/rush 01.mp4", 5_000_000),
        ("Vidéos/rush 02.mp4", 3_200_000),
        ("Vidéos/export.mp4", 1_400_000),
        ("Musique/album.flac", 1_800_000),
        ("Images/photo 1.png", 700_000),
        ("Images/photo 2.jpg", 500_000),
        ("Archives/sauvegarde.zip", 2_200_000),
        ("notes.txt", 20_000),
        ("installeur.msi", 1_100_000),
    ];
    for (rel, n) in files {
        let p = d.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0u8; n]).unwrap();
    }
    for dark in [false, true] {
        let s = crate::app::Settings { tabs: vec![d.clone()], space_map: true, dark: Some(dark), preview: false, global_index: false, ..Default::default() };
        capture_png(
            &outdir.join(format!("carte-{}.png", if dark { "sombre" } else { "clair" })),
            s,
            1400,
            820,
            |_, _| {},
            |app| {
                app.sizes.pending_count() == 0
                    && app.space_maps.values().any(|m| m.tree.as_ref().map(|t| t.size > 30_000_000).unwrap_or(false))
            },
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// Affiche si le processus de test est dans un conteneur MSIX (diagnostic, toujours vert).
#[test]
fn diagnostic_conteneur() {
    println!("écritures virtualisées (conteneur MSIX) : {}", crate::winx::virtualized());
}

/// Audit n° 1 : un fichier non suivi qui existait avant la passe, modifié par l'agent, doit
/// revenir à son contenu d'avant à l'annulation (et surtout pas partir à la corbeille).
#[test]
fn rafale_non_suivi_existant_restaure() {
    use crate::git::{burst_restore, snapshot};
    let mut raw = std::collections::HashSet::new();
    let mut eol = std::collections::HashMap::new();
    let d = tmpdir("rafale-non-suivi");
    git_t(&d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "a\n").unwrap();
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    std::fs::write(d.join("notes.md"), "mes notes\n").unwrap(); // jamais commité
    let s0 = snapshot(&d, None, &[]).unwrap();
    raw.extend(s0.raw);
    eol.extend(s0.eol);
    let base = s0.tree;
    std::fs::write(d.join("notes.md"), "réécrit par l'agent\n").unwrap();
    let files = vec!["notes.md".to_string()];
    let s1 = snapshot(&d, Some(&base), &files).unwrap();
    raw.extend(s1.raw);
    let after = s1.tree;
    burst_restore(&d, &base, &after, &files, &[], &raw, &eol).expect("annulation");
    assert_eq!(std::fs::read_to_string(d.join("notes.md")).ok().as_deref(), Some("mes notes\n"));
    let _ = std::fs::remove_dir_all(&d);
}

/// Audit n° 2 : annuler une passe qui a supprimé un dossier le remet, sans le jeter ensuite.
#[test]
fn rafale_dossier_supprime_restaure() {
    use crate::git::{burst_restore, snapshot};
    let mut raw = std::collections::HashSet::new();
    let mut eol = std::collections::HashMap::new();
    for files in [vec!["dossier"], vec!["dossier", "dossier/a.txt", "dossier/b.txt"]] {
        let d = tmpdir("rafale-dossier");
        git_t(&d, &["init", "-q"]);
        std::fs::create_dir_all(d.join("dossier")).unwrap();
        std::fs::write(d.join("dossier").join("a.txt"), "a\n").unwrap();
        std::fs::write(d.join("dossier").join("b.txt"), "b\n").unwrap();
        git_t(&d, &["add", "-A"]);
        git_t(&d, &["commit", "-q", "-m", "init"]);
        let s0 = snapshot(&d, None, &[]).unwrap();
    raw.extend(s0.raw);
    eol.extend(s0.eol);
    let base = s0.tree;
        std::fs::remove_dir_all(d.join("dossier")).unwrap();
        let files: Vec<String> = files.iter().map(|s| s.to_string()).collect();
        let s1 = snapshot(&d, Some(&base), &files).unwrap();
    raw.extend(s1.raw);
    let after = s1.tree;
        let diff = git_t(&d, &["diff", "--stat", &base, &after]);
        assert!(diff.contains("dossier/a.txt"), "la suppression du dossier est dans le diff : {diff}");
        burst_restore(&d, &base, &after, &files, &[], &raw, &eol).expect("annulation");
        assert_eq!(std::fs::read_to_string(d.join("dossier").join("a.txt")).ok().as_deref(), Some("a\n"), "{files:?}");
        assert!(d.join("dossier").join("b.txt").exists(), "{files:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Audit n° 8 : un nom avec des caractères de motif ([ab].txt) ne touche que ce fichier.
#[test]
fn rafale_nom_avec_motif() {
    use crate::git::{burst_restore, snapshot};
    let mut raw = std::collections::HashSet::new();
    let mut eol = std::collections::HashMap::new();
    let d = tmpdir("rafale-motif");
    git_t(&d, &["init", "-q"]);
    for f in ["a.txt", "b.txt", "[ab].txt"] {
        std::fs::write(d.join(f), "v1\n").unwrap();
    }
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    let s0 = snapshot(&d, None, &[]).unwrap();
    raw.extend(s0.raw);
    eol.extend(s0.eol);
    let base = s0.tree;
    for f in ["a.txt", "b.txt", "[ab].txt"] {
        std::fs::write(d.join(f), "v2\n").unwrap();
    }
    let files = vec!["[ab].txt".to_string()];
    let s1 = snapshot(&d, Some(&base), &files).unwrap();
    raw.extend(s1.raw);
    let after = s1.tree;
    burst_restore(&d, &base, &after, &files, &[], &raw, &eol).expect("annulation");
    assert_eq!(std::fs::read_to_string(d.join("[ab].txt")).unwrap(), "v1\n");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "v2\n", "a.txt n'était pas dans la passe");
    let _ = std::fs::remove_dir_all(&d);
}

/// Audit n° 3 : une passe qui commence pendant la clôture de la précédente part de l'état
/// d'après cette clôture, pas de l'ancien instantané.
#[test]
fn rafale_passe_pendant_cloture() {
    use crate::app::Act;
    use crate::bursts::{Bursts, SnapWhy, QUIET};
    let snap = |t: &str| Ok(crate::git::Snap { tree: t.into(), skipped: vec![], raw: vec![], eol: vec![] });
    let root = Path::new("C:/depot");
    let mut b = Bursts::default();
    assert!(b.watch_repo(root).is_some());
    b.record(root, "tot.rs".into(), Act::Modified); // pendant l'instantané de base
    assert_eq!(b.list[0].before, None);
    assert!(b.on_snapshot(root, SnapWhy::Base, snap("T0")).is_none());
    assert_eq!(b.list[0].before.as_deref(), Some("T0"), "rempli à l'arrivée de la base");
    let first = b.list[0].id;
    b.list[0].last -= QUIET;
    let reqs = b.tick();
    assert_eq!(reqs.len(), 1, "clôture demandée");
    // Nouvelle écriture pendant que la clôture est calculée.
    b.record(root, "suite.rs".into(), Act::Modified);
    let second = b.list[0].id;
    assert_ne!(first, second);
    assert_eq!(b.get(second).unwrap().before, None, "attend l'état d'après la clôture");
    b.get_mut(second).unwrap().last -= QUIET;
    assert!(b.tick().is_empty(), "pas de clôture sans son « avant »");
    b.on_snapshot(root, SnapWhy::Close(first), snap("T1"));
    assert_eq!(b.get(first).unwrap().after.as_deref(), Some("T1"));
    assert_eq!(b.get(second).unwrap().before.as_deref(), Some("T1"));
    let reqs = b.tick();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].base.as_deref(), Some("T1"));
}

/// Audit n° 5 et 18 : renommage en lot « décalé » (b→a, c→b), puis son annulation, par la file.
#[test]
fn renommage_en_lot_decale_et_annulation() {
    let d = tmpdir("lot-decale");
    for (f, c) in [("b.txt", "B"), ("c.txt", "C")] {
        std::fs::write(d.join(f), c).unwrap();
    }
    let pairs = vec![(d.join("b.txt"), d.join("a.txt")), (d.join("c.txt"), d.join("b.txt"))];
    let (err, undo) = run_op(crate::ops::Op::Rename(pairs));
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "B");
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "C");
    assert!(!d.join("c.txt").exists());
    let Some(crate::ops::Undo::Moved(done)) = undo else { panic!("pas d'annulation") };
    let (err, _) = run_op(crate::ops::Op::Defaire { quoi: crate::ops::Undo::Moved(done), refaire: false });
    assert!(err.is_empty(), "annulation : {err:?}");
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "B");
    assert_eq!(std::fs::read_to_string(d.join("c.txt")).unwrap(), "C");
    assert!(!d.join("a.txt").exists());
    // Une destination qui existe hors du lot n'est jamais écrasée.
    std::fs::write(d.join("x.txt"), "X").unwrap();
    let (err, undo) = run_op(crate::ops::Op::Rename(vec![(d.join("b.txt"), d.join("x.txt"))]));
    assert_eq!(err.len(), 1);
    assert!(undo.is_none());
    assert_eq!(std::fs::read_to_string(d.join("x.txt")).unwrap(), "X");
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "B", "la source garde son nom");
    // Audit n° 6 : seule la casse d'une lettre accentuée change.
    std::fs::write(d.join("Été.txt"), "e").unwrap();
    let (err, _) = run_op(crate::ops::Op::Rename(vec![(d.join("Été.txt"), d.join("été.txt"))]));
    assert!(err.is_empty(), "{err:?}");
    let names: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.contains(&"été.txt".to_string()), "{names:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Audit n° 17 : suppression définitive (dossier compris), et corbeille puis restauration.
#[test]
fn suppression_et_restauration() {
    let d = tmpdir("suppr");
    std::fs::create_dir_all(d.join("dossier")).unwrap();
    std::fs::write(d.join("dossier").join("a.txt"), "a").unwrap();
    std::fs::write(d.join("seul.txt"), "s").unwrap();
    let (err, _) = run_op(crate::ops::Op::Delete(vec![d.join("dossier"), d.join("seul.txt")]));
    assert!(err.is_empty(), "{err:?}");
    assert!(!d.join("dossier").exists() && !d.join("seul.txt").exists());
    let f = d.join("corbeille.txt");
    std::fs::write(&f, "c").unwrap();
    let (err, undo) = run_op(crate::ops::Op::Trash(vec![f.clone()]));
    assert!(err.is_empty(), "{err:?}");
    assert!(!f.exists());
    let Some(crate::ops::Undo::Trashed { paths, at }) = undo else { panic!("pas d'annulation") };
    let (err, _) = run_op(crate::ops::Op::Defaire { quoi: crate::ops::Undo::Trashed { paths, at }, refaire: false });
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "c");
    let _ = std::fs::remove_dir_all(&d);
}

/// Audit n° 4, 9 et 17 : registre de l'explorateur par défaut, sous une racine de test
/// (`HKCU\Software\ExplorateurTest`, jamais les vraies associations).
#[test]
fn explorateur_par_defaut_registre() {
    use crate::winx::default_explorer::{disable_at, enable_at, is_enabled_at, registered_exe_at};
    let base = r"Software\ExplorateurTest\Classes";
    let reg = |sub: &str| -> Option<String> {
        let o = crate::winx::hidden_cmd("reg").args(["query", &format!(r"HKCU\{base}\{sub}"), "/ve"]).output().ok()?;
        let t = String::from_utf8_lossy(&o.stdout).into_owned();
        // « (value not set) », « (valeur non définie) »… selon la langue de Windows : valeur vide.
        let unset = |v: &str| if v.starts_with('(') && v.ends_with(')') { String::new() } else { v.to_string() };
        o.status.success().then(|| t.lines().find(|l| l.contains("REG_SZ")).map(|l| unset(l.split("REG_SZ").nth(1).unwrap_or("").trim())).unwrap_or_default())
    };
    let set = |sub: &str, v: &str| {
        let ok = crate::winx::hidden_cmd("reg").args(["add", &format!(r"HKCU\{base}\{sub}"), "/ve", "/d", v, "/f"]).output().unwrap().status.success();
        assert!(ok);
    };
    let _ = crate::winx::hidden_cmd("reg").args(["delete", r"HKCU\Software\ExplorateurTest", "/f"]).output();
    set(r"Directory\shell", "autre-explorateur"); // valeur d'avant, à garder
    set(r"Drive\shell\open\command", "autre.exe"); // verbe « open » d'une autre appli, à garder
    let exe = r"C:\Apps\Explorateur\Explorateur.exe";
    enable_at(base, exe).unwrap();
    assert!(is_enabled_at(base));
    assert_eq!(registered_exe_at(base).as_deref(), Some(exe));
    assert_eq!(reg(r"Drive\shell\explorateur\command").as_deref(), Some(format!("\"{exe}\" %1").as_str()), "disque : %1 sans guillemets");
    assert_eq!(reg(r"Directory\shell\explorateur\command").as_deref(), Some(format!("\"{exe}\" \"%1\"").as_str()));
    assert_eq!(reg(r"Directory\shell").as_deref(), Some("explorateur"));
    assert_eq!(reg(r"Directory\shell\open\command").as_deref(), Some(format!("\"{exe}\" \"%1\"").as_str()), "verbe open explicite");
    assert_eq!(reg(r"Drive\shell\explore\command").as_deref(), Some(format!("\"{exe}\" %1").as_str()));
    // Un verbe « open » déjà défini par une autre appli n'est pas touché, même réinscrit.
    enable_at(base, exe).unwrap();
    assert_eq!(reg(r"Drive\shell\open\command").as_deref(), Some("autre.exe"));
    disable_at(base);
    assert!(reg(r"Directory\shell\open\command").is_none(), "nos verbes retirés");
    assert_eq!(reg(r"Drive\shell\open\command").as_deref(), Some("autre.exe"), "celui d'un autre gardé");
    assert!(!is_enabled_at(base));
    assert_eq!(reg(r"Directory\shell").as_deref(), Some("autre-explorateur"), "ancienne valeur remise");
    assert_eq!(reg(r"Drive\shell").as_deref(), Some(""), "sans valeur d'avant : retirée");
    let _ = crate::winx::hidden_cmd("reg").args(["delete", r"HKCU\Software\ExplorateurTest", "/f"]).output();
}

/// Audit n° 19 : une entrée « ../ » d'une archive ne sort jamais du dossier d'extraction.
#[test]
fn dezip_chemin_evade_ignore() {
    use std::io::Write;
    let d = tmpdir("zip-evade");
    let z = d.join("piege.zip");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&z).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("../evadé.txt", o).unwrap();
        w.write_all(b"dehors").unwrap();
        w.start_file("dedans/ok.txt", o).unwrap();
        w.write_all(b"ok").unwrap();
        w.finish().unwrap();
    }
    let out = d.join("sortie");
    let (err, _) = run_op(crate::ops::Op::Unzip { zip: z, dst: out.clone() });
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(std::fs::read_to_string(out.join("dedans").join("ok.txt")).unwrap(), "ok");
    assert!(!d.join("evadé.txt").exists(), "rien hors du dossier d'extraction");
    let _ = std::fs::remove_dir_all(&d);
}

/// Audit n° 19 : copier un dossier qui contient une jonction vers son parent ne boucle pas.
#[test]
fn copie_ignore_les_jonctions() {
    let d = tmpdir("copie-jonction");
    let src = d.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), "a").unwrap();
    let ok = crate::winx::hidden_cmd("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(src.join("boucle"))
        .arg(&d)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(ok, "jonction de test");
    std::fs::create_dir_all(d.join("dst")).unwrap();
    let (err, _) = run_op(crate::ops::Op::Copy { srcs: vec![src.clone()], dst: d.join("dst") });
    assert!(err.is_empty(), "{err:?}");
    assert_eq!(std::fs::read_to_string(d.join("dst").join("src").join("a.txt")).unwrap(), "a");
    assert!(!d.join("dst").join("src").join("boucle").exists(), "jonction non copiée");
    let _ = std::fs::remove_dir(src.join("boucle")); // retire la jonction, pas sa cible
    let _ = std::fs::remove_dir_all(&d);
}

/// Couleurs : les 8 teintes restent lisibles sur les deux fonds (contraste ≥ 3:1).
#[test]
fn couleurs_lisibles_clair_et_sombre() {
    fn lum(c: egui::Color32) -> f64 {
        let f = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    let ratio = |a: egui::Color32, b: egui::Color32| {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    };
    for dark in [false, true] {
        let bg = socle::theme::palette(dark).surface;
        for i in 1..=8u8 {
            let c = crate::places::file_color(dark, i).unwrap();
            assert!(ratio(c, bg) >= 3.0, "teinte {i} ({}) : contraste {:.2}", if dark { "sombre" } else { "clair" }, ratio(c, bg));
        }
        assert!(crate::places::file_color(dark, 0).is_none() && crate::places::file_color(dark, 9).is_none());
    }
}

/// Accès rapide, groupes d'épingles, couleurs : actions, migration, suivi des renommages.
#[test]
fn barre_laterale_groupes_et_couleurs() {
    use crate::places::PlaceAction as P;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("places");
    for n in ["Dev", "Godot", "Jeux", "Jeux/Sous"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
    }
    let s = crate::app::Settings {
        tabs: vec![d.clone()],
        pinned: vec![d.join("Dev"), d.join("Godot")], // anciennes épingles
        global_index: false,
        folder_sizes: false,
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut app = crate::app::App::new(&ctx, s);
    // Migration : un groupe « Épinglés » avec les deux dossiers.
    assert_eq!(app.s.pin_groups.len(), 1);
    assert_eq!(app.s.pin_groups[0].name, "Épinglés");
    assert_eq!(app.s.pin_groups[0].paths, vec![d.join("Dev"), d.join("Godot")]);
    assert!(app.s.pinned.is_empty());
    // Nouveau groupe, épingle dedans, déplacement entre groupes.
    app.s.pin_groups.push(crate::places::PinGroup { name: "Game design".into(), paths: vec![], collapsed: true });
    app.apply_place(P::PinInto(d.join("Jeux"), 1));
    assert_eq!(app.s.pin_groups[1].paths, vec![d.join("Jeux")]);
    assert!(!app.s.pin_groups[1].collapsed, "le groupe s'ouvre pour montrer l'épingle");
    app.apply_place(P::MovePin { from: (0, 1), to: (1, 0) });
    assert_eq!(app.s.pin_groups[0].paths, vec![d.join("Dev")]);
    assert_eq!(app.s.pin_groups[1].paths, vec![d.join("Godot"), d.join("Jeux")]);
    app.apply_place(P::PinInto(d.join("Dev"), 1)); // une épingle n'est que dans un groupe
    assert!(app.s.pin_groups[0].paths.is_empty());
    assert!(app.is_pinned(&d.join("Dev")));
    app.apply_place(P::Unpin(d.join("Dev")));
    assert!(!app.is_pinned(&d.join("Dev")));
    // Accès rapide : retirer, ajouter, réordonner, rétablir.
    let defaults = app.quick_items();
    assert!(!defaults.is_empty());
    app.apply_place(P::QuickRemove(0));
    assert_eq!(app.quick_items().len(), defaults.len() - 1);
    app.apply_place(P::QuickAdd(vec![d.join("Jeux")]));
    app.apply_place(P::QuickAdd(vec![d.join("Jeux")])); // pas de doublon
    let q = app.quick_items();
    assert_eq!(q.last().unwrap().path, d.join("Jeux"));
    assert_eq!(q.len(), defaults.len());
    app.apply_place(P::QuickMove(q.len() - 1, 0));
    assert_eq!(app.quick_items()[0].path, d.join("Jeux"));
    app.apply_place(P::QuickReset);
    assert_eq!(app.quick_items(), defaults);
    // Couleurs : posées, retirées, et elles suivent un renommage (contenu compris).
    app.apply_place(P::SetColor(vec![d.join("Jeux"), d.join("Jeux").join("Sous")], 3));
    assert!(app.color_of(&d.join("JEUX")).is_some(), "insensible à la casse");
    app.follow_moves(&[(d.join("Jeux"), d.join("Jeux vidéo"))]);
    assert!(app.color_of(&d.join("Jeux")).is_none());
    assert!(app.color_of(&d.join("Jeux vidéo")).is_some());
    assert!(app.color_of(&d.join("Jeux vidéo").join("Sous")).is_some());
    assert_eq!(app.s.pin_groups[1].paths[1], d.join("Jeux vidéo"), "l'épingle suit aussi");
    app.apply_place(P::SetColor(vec![d.join("Jeux vidéo")], 0));
    assert!(app.color_of(&d.join("Jeux vidéo")).is_none());
    drop(app);
    let _ = std::fs::remove_dir_all(&d);
}

/// Icônes Windows : le Shell donne une vraie icône (48 px) pour un type de fichier.
#[test]
fn icone_windows_lue() {
    let d = tmpdir("icone");
    let f = d.join("note.txt");
    std::fs::write(&f, "x").unwrap();
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let img = crate::thumbs::shell_icon(&f, 48).expect("icône");
    assert!(img.size[0] >= 16 && img.size[1] >= 16, "{:?}", img.size);
    assert!(img.pixels.iter().any(|p| p.a() > 0), "pas vide");
    let _ = std::fs::remove_dir_all(&d);
}

/// Captures de la barre latérale (groupes, accès rapide), des couleurs, des icônes Windows et
/// du menu clic droit, en clair et en sombre, sans fenêtre.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_places -- --ignored`
#[test]
#[ignore]
fn capture_places() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-places");
    for n in ["Dev", "Godot", "Game design", "Jeux", "Rendus"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
    }
    for f in ["notes.txt", "budget.xlsx", "rapport.pdf", "photo.png", "musique.mp3", "outil.exe"] {
        std::fs::write(d.join(f), b"x").unwrap();
    }
    for (dark, icons) in [(false, false), (true, false), (false, true)] {
        let mut colors = std::collections::HashMap::new();
        colors.insert(crate::places::color_key(&d.join("Dev")), 6u8);
        colors.insert(crate::places::color_key(&d.join("Jeux")), 1u8);
        colors.insert(crate::places::color_key(&d.join("rapport.pdf")), 4u8);
        colors.insert(crate::places::color_key(&d.join("budget.xlsx")), 3u8);
        let s = crate::app::Settings {
            tabs: vec![d.clone()],
            dark: Some(dark),
            windows_icons: icons,
            preview: false,
            colors,
            pin_groups: vec![
                crate::places::PinGroup { name: "Dev".into(), paths: vec![d.join("Dev"), d.join("Godot")], collapsed: false },
                crate::places::PinGroup { name: "Game design".into(), paths: vec![d.join("Game design"), d.join("Jeux")], collapsed: false },
                crate::places::PinGroup { name: "Rendus".into(), paths: vec![d.join("Rendus")], collapsed: true },
            ],
            global_index: false,
            folder_sizes: false,
            ..Default::default()
        };
        let name = format!("places-{}{}.png", if dark { "sombre" } else { "clair" }, if icons { "-icones-windows" } else { "" });
        capture_png(
            &outdir.join(name),
            s,
            1300,
            760,
            move |app, n| {
                // Clic droit sur la 1re ligne de fichier, pour montrer le menu (événements egui).
                if n == 8 && !icons {
                    let at = egui::pos2(420.0, 150.0 + 34.0 * 5.0);
                    let mut ev = CAPTURE_EVENTS.lock().unwrap();
                    ev.push(egui::Event::PointerMoved(at));
                    ev.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() });
                    ev.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: false, modifiers: Default::default() });
                }
                let _ = app;
            },
            |app| app.tab().view.len() >= 11,
        );
    }
    let _ = std::fs::remove_dir_all(&d);
}

// ---------- Synchro (Syncthing piloté) ----------

#[test]
fn synchro_invitation_aller_retour() {
    use crate::synchro::{Invite, now};
    let i = Invite { d: "AAAAAAA-BBBBBBB".into(), n: "PC de Cesar".into(), f: "abcde-fghij".into(), l: "Données é".into(), e: now() + 3600, i: vec![] };
    let code = i.encode();
    assert!(code.starts_with("EXPLO1-"));
    assert_eq!(Invite::decode(&code).unwrap(), i);
    // collé au milieu d'un message
    assert_eq!(Invite::decode(&format!("Salut, voici le code : {code}. À plus")).unwrap(), i);
    let old = Invite { e: now() - 1, ..i.clone() }.encode();
    assert!(Invite::decode(&old).unwrap_err().contains("expiré"));
    assert!(Invite::decode(&code[..code.len() - 6]).is_err(), "code tronqué refusé");
    assert!(Invite::decode("bonjour").is_err());
}

#[test]
fn synchro_config_et_api() {
    use crate::synchro::{Net, api_from_config, patch_config};
    let xml = "<configuration>\n<device id=\"X\"><address>dynamic</address></device>\n<gui enabled=\"true\" tls=\"false\">\n<address>127.0.0.1:8384</address>\n<apikey>CLE123</apikey>\n</gui>\n<options><listenAddress>default</listenAddress><globalAnnounceEnabled>true</globalAnnounceEnabled><localAnnounceEnabled>true</localAnnounceEnabled><relaysEnabled>true</relaysEnabled><startBrowser>true</startBrowser><natEnabled>true</natEnabled><urAccepted>0</urAccepted><autoUpgradeIntervalH>12</autoUpgradeIntervalH><crashReportingEnabled>true</crashReportingEnabled></options>\n<defaults><folder><maxConflicts>10</maxConflicts></folder></defaults></configuration>";
    let internet = patch_config(xml, 41234, Net::Internet);
    let api = api_from_config(&internet).unwrap();
    assert_eq!((api.port, api.key.as_str()), (41234, "CLE123"));
    assert!(internet.contains("<address>dynamic</address>"), "adresse d'appareil intacte");
    for want in ["<urAccepted>-1<", "<startBrowser>false<", "<crashReportingEnabled>false<", "<maxConflicts>-1<", "<listenAddress>default<", "<relaysEnabled>true<"] {
        assert!(internet.contains(want), "{want}");
    }
    let lo = patch_config(xml, 41234, Net::Loopback(42000));
    for want in ["tcp://127.0.0.1:42000", "<relaysEnabled>false<", "<globalAnnounceEnabled>false<", "<localAnnounceEnabled>false<", "<natEnabled>false<", "<autoUpgradeIntervalH>0<"] {
        assert!(lo.contains(want), "{want}");
    }
}

#[test]
fn synchro_http_et_motifs() {
    use crate::synchro::{enc, ignore_pattern, parse_response};
    let (code, body) = parse_response(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"a\":1}").unwrap();
    assert_eq!((code, body), (200, &b"{\"a\":1}"[..]));
    assert_eq!(parse_response(b"HTTP/1.1 403 Forbidden\r\n\r\n").unwrap().0, 403);
    assert!(parse_response(b"HTTP/1.0 200").is_err());
    assert_eq!(enc("a b/é&c"), "a%20b%2F%C3%A9%26c");
    assert_eq!(ignore_pattern("bases/gros*.db"), "/bases/gros\\*.db");
    assert_eq!(ignore_pattern("/tmp/"), "/tmp");
}

#[test]
fn synchro_release_github() {
    let json = br#"{"tag_name":"v2.1.7","assets":[
        {"name":"syncthing-linux-amd64-v2.1.7.tar.gz","browser_download_url":"https://github.com/syncthing/syncthing/releases/download/v2.1.7/l.tgz","digest":"sha256:00"},
        {"name":"syncthing-windows-amd64-v2.1.7.zip","browser_download_url":"https://github.com/syncthing/syncthing/releases/download/v2.1.7/syncthing-windows-amd64-v2.1.7.zip","digest":"sha256:3CE7DA770F546A8D02B65B2E7EE31F2A3B8B7C3F990EDE045590CCA4172ECFE1"}]}"#;
    let (tag, url, sha) = crate::synchro::parse_release(json).unwrap();
    assert_eq!(tag, "v2.1.7");
    assert!(url.ends_with("windows-amd64-v2.1.7.zip"));
    assert_eq!(sha, "3ce7da770f546a8d02b65b2e7ee31f2a3b8b7c3f990ede045590cca4172ecfe1");
    let evil = String::from_utf8_lossy(json).replace("https://github.com/syncthing/syncthing/releases/download/v2.1.7/syncthing-windows", "https://exemple.com/syncthing-windows");
    assert!(crate::synchro::parse_release(evil.as_bytes()).is_err(), "adresse hors GitHub refusée");
    let nosha = String::from_utf8_lossy(json).replace("sha256:3CE7", "md5:3CE7");
    assert!(crate::synchro::parse_release(nosha.as_bytes()).is_err(), "sans SHA-256 : refusé");
}

#[test]
fn synchro_conflits() {
    use crate::synchro::{Resolve, parse_conflict, resolve};
    let c = parse_conflict(Path::new(r"C:\S\base.sync-conflict-20261203-141520-JISE2LH.sqlite")).unwrap();
    assert_eq!(c.original, Path::new(r"C:\S\base.sqlite"));
    assert_eq!((c.device.as_str(), c.when.as_str()), ("JISE2LH", "2026-12-03 14:15"));
    let c2 = parse_conflict(Path::new(r"C:\S\Makefile.sync-conflict-20261203-141520-ABCDEFG")).unwrap();
    assert_eq!(c2.original, Path::new(r"C:\S\Makefile"));
    assert!(parse_conflict(Path::new(r"C:\S\notes.txt")).is_none());
    assert!(parse_conflict(Path::new(r"C:\S\a.sync-conflict-2026xx03-141520-X.txt")).is_none());
    // « Garder les deux » : rien n'est perdu, la copie prend le nom de l'appareil.
    let d = tmpdir("sync-conflit");
    std::fs::write(d.join("a.txt"), "moi").unwrap();
    std::fs::write(d.join("a.sync-conflict-20261203-141520-ABCDEFG.txt"), "lui").unwrap();
    let list = crate::synchro::conflict_infos(&d);
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].mine.text.as_deref(), list[0].theirs.text.as_deref()), (Some("moi"), Some("lui")));
    resolve(&list[0].c, Resolve::KeepBoth, "PC: Bob").unwrap();
    assert_eq!(std::fs::read_to_string(d.join("a (de PC Bob).txt")).unwrap(), "lui");
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "moi");
    assert!(crate::synchro::find_conflicts(&d).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn synchro_remonter_le_temps() {
    use crate::synchro::{Version, Versions, plan_restore, ts};
    let v = |vt: &str, mt: &str| Version { version_time: vt.into(), mod_time: mt.into(), size: 1 };
    let mut vs = Versions::new();
    // modifié à 10 h puis 12 h (remplacé à 12 h, puis à 14 h)
    vs.insert("a.db".into(), vec![v("2026-12-03T12:00:00Z", "2026-12-03T10:00:00Z"), v("2026-12-03T14:00:00Z", "2026-12-03T12:00:00Z")]);
    // créé à 13 h puis remplacé à 15 h : n'existait pas à 11 h
    vs.insert("nouveau.txt".into(), vec![v("2026-12-03T15:00:00Z", "2026-12-03T13:00:00Z")]);
    let at = |h: &str| ts(&format!("2026-12-03T{h}:00:00Z")).unwrap();
    let p = plan_restore(&vs, at("11"));
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].0.as_str(), p[0].1.mod_time.as_str()), ("a.db", "2026-12-03T10:00:00Z"));
    let p = plan_restore(&vs, at("13"));
    assert_eq!(p.iter().map(|x| (x.0.as_str(), x.1.mod_time.as_str())).collect::<Vec<_>>(), vec![("a.db", "2026-12-03T12:00:00Z"), ("nouveau.txt", "2026-12-03T13:00:00Z")]);
    assert!(plan_restore(&vs, at("16")).is_empty(), "rien n'a changé depuis");
}

#[test]
fn synchro_dossier_d_un_chemin() {
    use crate::synchro::{Folder, Snapshot};
    let s = Snapshot { folders: vec![Folder { id: "f".into(), path: PathBuf::from(r"C:\Projets\Optiskan-donnees"), ..Default::default() }], ..Default::default() };
    assert_eq!(s.folder_of(Path::new(r"c:\projets\optiskan-donnees\Bases\A.db")).map(|(f, r)| (f.id.as_str(), r)), Some(("f", "bases/a.db".to_string())));
    assert_eq!(s.folder_of(Path::new(r"C:\Projets\Optiskan-donnees")).map(|(_, r)| r), Some(String::new()));
    assert!(s.folder_of(Path::new(r"C:\Projets\Optiskan-donnees2\x")).is_none(), "préfixe sans séparateur");
}

#[test]
fn synchro_demarrage_avec_windows() {
    use crate::synchro::{autostart_at, set_autostart_at};
    let key = r"Software\ExplorateurTest\Run";
    let _ = crate::winx::hidden_cmd("reg").args(["delete", r"HKCU\Software\ExplorateurTest\Run", "/f"]).output();
    assert!(set_autostart_at(key, r"C:\Apps\Explorateur.exe", true));
    assert_eq!(autostart_at(key).as_deref(), Some(r#""C:\Apps\Explorateur.exe" --synchro"#));
    set_autostart_at(key, "", false);
    assert!(autostart_at(key).is_none());
    let _ = crate::winx::hidden_cmd("reg").args(["delete", r"HKCU\Software\ExplorateurTest\Run", "/f"]).output();
}

/// Bout en bout avec le vrai Syncthing, en boucle locale seulement (127.0.0.1, sans découverte,
/// relais ni mise à jour : aucun port ouvert vers l'extérieur). Exe pris dans `SYNCTHING_EXE`.
/// `SYNCTHING_EXE=… cargo test --release synchro_bout_en_bout -- --ignored`
#[test]
#[ignore]
fn synchro_bout_en_bout() {
    use crate::synchro::*;
    use std::time::{Duration, Instant};
    let src = PathBuf::from(std::env::var("SYNCTHING_EXE").expect("SYNCTHING_EXE"));
    let root = tmpdir("sync-e2e");
    let (da, db) = (root.join("a"), root.join("b"));
    let (pa, pb) = (free_port(), free_port());
    for d in [&da, &db] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::copy(&src, exe_in(d)).unwrap();
    }
    let a = ensure_running(&da, Net::Loopback(pa)).unwrap();
    let b = ensure_running(&db, Net::Loopback(pb)).unwrap();
    let _arret = crate::tests_synchro::Arret([a.clone(), b.clone()]);
    let wait = |what: &str, secs: u64, f: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(secs), "délai dépassé : {what}");
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let ida = snapshot(&a).unwrap().my_id;
    let idb = snapshot(&b).unwrap().my_id;
    // A partage un dossier et invite ; B rejoint avec le code.
    let fa = root.join("dossier-a");
    std::fs::create_dir_all(&fa).unwrap();
    std::fs::write(fa.join("base.db"), b"v1").unwrap();
    let fid = add_folder(&a, &fa, &[]).unwrap();
    let inv = Invite::decode(&Invite { d: ida.clone(), n: "A".into(), f: fid.clone(), l: "Données".into(), e: now() + 600, i: vec![] }.encode()).unwrap();
    let fb = root.join("dossier-b");
    join(&b, &inv, &fb, &[format!("tcp://127.0.0.1:{pa}")]).unwrap();
    // A voit la demande de B et l'accepte.
    wait("demande de B", 60, &|| snapshot(&a).map(|s| s.pending.iter().any(|p| p.id == idb)).unwrap_or(false));
    share(&a, &fid, &idb, "B").unwrap();
    // Réglages de débit : posés à la création, et rattrapés par `tune` pour l'existant.
    let cfg_b = b.get("/rest/config").unwrap();
    assert_eq!(cfg_b["folders"][0]["pullerMaxPendingKiB"].as_u64(), Some(PULL_PENDING_KIB));
    let _ = a.send("PATCH", &format!("/rest/config/devices/{}", enc(&idb)), &serde_json::json!({ "numConnections": 0 }));
    tune(&a).unwrap();
    assert_eq!(a.get(&format!("/rest/config/devices/{}", enc(&idb))).unwrap()["numConnections"].as_u64(), Some(CONNECTIONS));
    wait("fichier arrivé chez B", 90, &|| std::fs::read(fb.join("base.db")).ok().as_deref() == Some(b"v1"));
    // B modifie : A reçoit la nouvelle version et garde l'ancienne.
    std::fs::write(fb.join("base.db"), b"v2 plus longue").unwrap();
    let _ = b.call("POST", &format!("/rest/db/scan?folder={}", enc(&fid)), None, Duration::from_secs(10));
    wait("v2 arrivée chez A", 90, &|| std::fs::read(fa.join("base.db")).ok().as_deref() == Some(b"v2 plus longue"));
    wait("version gardée chez A", 30, &|| versions(&a, &fid).map(|v| v.contains_key("base.db")).unwrap_or(false));
    let vs = versions(&a, &fid).unwrap();
    let plan = plan_restore(&vs, now());
    assert!(plan.is_empty(), "rien à remettre pour l'instant présent");
    // Restaurer la version d'avant chez A (Syncthing nomme les versions à la seconde : on attend
    // que la version actuelle, archivée pendant la restauration, ne prenne pas le même nom).
    std::thread::sleep(Duration::from_secs(2));
    let errs = restore(&a, &fid, &[("base.db".into(), vs["base.db"][0].clone())]).unwrap();
    assert!(errs.is_empty(), "{errs:?}");
    wait("v1 restaurée chez A", 30, &|| std::fs::read(fa.join("base.db")).ok().as_deref() == Some(b"v1"));
    // Mode dépôt : seules les données choisies passent (ni le code, ni le .env), règles reprises par l'invité.
    let ra = root.join("depot-a");
    std::fs::create_dir_all(ra.join("resultats")).unwrap();
    std::fs::write(ra.join("code.rs"), "fn main() {}").unwrap();
    std::fs::write(ra.join(".env"), "SECRET=1").unwrap();
    std::fs::write(ra.join("resultats").join("run.log"), "ok").unwrap();
    let rid = add_folder(&a, &ra, &repo_ignores(&["resultats".into()])).unwrap();
    let rules = a.get(&format!("/rest/db/ignores?folder={}", enc(&rid))).unwrap()["ignore"].as_array().unwrap().len();
    assert!(rules > 3, "règles posées avant le parcours");
    let inv2 = Invite { d: ida.clone(), n: "A".into(), f: rid.clone(), l: "depot".into(), e: now() + 600, i: repo_ignores(&["resultats".into()]) };
    let rb = root.join("depot-b");
    join(&b, &Invite::decode(&inv2.encode()).unwrap(), &rb, &[]).unwrap();
    share(&a, &rid, &idb, "B").unwrap();
    wait("résultats arrivés chez B", 90, &|| rb.join("resultats").join("run.log").exists());
    std::thread::sleep(Duration::from_secs(3));
    assert!(!rb.join("code.rs").exists() && !rb.join(".env").exists(), "ni code ni secret transmis");
    // Arrivée signalée : le suivi de B voit 12 Mo arriver de A.
    let hub = Hub::start(db.clone(), Net::Loopback(pb), egui::Context::default());
    std::thread::sleep(Duration::from_secs(3));
    std::fs::write(ra.join("resultats").join("gros.bin"), vec![7u8; 12 * 1024 * 1024]).unwrap();
    let _ = a.call("POST", &format!("/rest/db/scan?folder={}", enc(&rid)), None, Duration::from_secs(10));
    let t = Instant::now();
    let mut seen = None;
    while t.elapsed() < Duration::from_secs(90) && seen.is_none() {
        if let Ok(Msg::Arrived(n, bytes, by, name)) = hub.rx.recv_timeout(Duration::from_secs(1)) {
            seen = Some((n, bytes, by, name));
        }
    }
    let (n, bytes, by, name) = seen.expect("arrivée signalée");
    assert_eq!((n, bytes, name.as_str()), (1, 12 * 1024 * 1024, "gros.bin"));
    assert!(ida.starts_with(&by), "auteur : A");
    drop(hub);
    // Dossiers suivants, entre deux PC qui se connaissent déjà.
    crate::tests_synchro::entre_pc_relies(&a, &b, (&da, pa), (&db, pb), &fid, &root);
    // « Ne pas synchroniser » et retrait d'accès.
    set_ignored(&a, &fid, "tmp", true).unwrap();
    assert!(snapshot(&a).unwrap().folders.iter().find(|f| f.id == fid).unwrap().ignores.contains(&"/tmp".to_string()));
    revoke(&a, &fid, &idb).unwrap();
    revoke(&a, &rid, &idb).unwrap();
    assert!(snapshot(&a).unwrap().devices.is_empty(), "B oublié");
    shutdown(&a);
    shutdown(&b);
    wait("Syncthing arrêtés", 20, &|| !a.is_up() && !b.is_up());
    std::thread::sleep(Duration::from_secs(3));
    let _ = std::fs::remove_dir_all(&root);
}

/// Capture sans fenêtre de la synchro : barre latérale, pastilles, aperçu et fenêtre des conflits.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_synchro -- --ignored`
#[test]
#[ignore]
fn capture_synchro() {
    use crate::synchro::{Device, Folder, Snapshot};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-synchro").join("Optiskan-donnees");
    std::fs::create_dir_all(d.join("bases")).unwrap();
    for f in ["audit-mairie.sqlite", "audit-region.sqlite", "notes.txt"] {
        std::fs::write(d.join(f), "ligne 1\nligne 2 de ce PC\n").unwrap();
    }
    std::fs::write(d.join("notes.sync-conflict-20261203-141520-BOBBBBB.txt"), "ligne 1\nligne 2 du PC de Bob\n").unwrap();
    for (win, name) in [(false, "synchro-barre"), (true, "synchro-conflits")] {
        let s = crate::app::Settings { tabs: vec![d.clone()], sync: true, global_index: false, folder_sizes: false, ..Default::default() };
        let d2 = d.clone();
        capture_png(
            &outdir.join(format!("{name}.png")),
            s,
            1300,
            800,
            move |app, n| {
                if n == 0 {
                    let busy = ["audit-region.sqlite".to_string()].into_iter().collect();
                    app.sync.snap = Some(Snapshot {
                        my_id: "AAAAAAA".into(),
                        my_name: "PC-Cesar".into(),
                        devices: vec![Device { id: "BOBBBBB-X".into(), name: "PC-Bob".into(), connected: true }],
                        folders: vec![Folder {
                            id: "f".into(),
                            label: "Optiskan-donnees".into(),
                            path: d2.clone(),
                            devices: vec!["BOBBBBB-X".into()],
                            state: "syncing".into(),
                            need_files: 1,
                            need_bytes: 48_000_000,
                            busy,
                            ignores: vec!["/bases".into()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                    app.sync.conflicts.insert("f".into(), crate::synchro::conflict_infos(&d2));
                    if win {
                        app.sync.win = Some(crate::synchro_ui::SyncWin::Conflicts { folder: "f".into() });
                    }
                }
            },
            |_| true,
        );
    }
}

#[test]
fn synchro_mode_depot() {
    use crate::synchro::{git_ignored, repo_ignores, shared_in_repo};
    let rules = repo_ignores(&["experiences/ia-audit/resultats".into(), "worker-e2e.log".into()]);
    assert_eq!(rules.last().map(|s| s.as_str()), Some("*"), "tout le reste ignoré");
    let pos = |p: &str| rules.iter().position(|r| r == p).unwrap();
    assert!(pos(".env*") < pos("!/experiences/ia-audit/resultats"), "secrets exclus avant les inclusions");
    assert!(shared_in_repo(&rules, "experiences/ia-audit/resultats/run.json"));
    assert!(shared_in_repo(&rules, "experiences"), "parent d'une inclusion : parcouru");
    assert!(!shared_in_repo(&rules, "apps/web/src/main.ts"), "le code reste à Git");
    assert!(shared_in_repo(&["/tmp".into()], "src/a.rs"), "dossier normal : tout est partagé");
    // Ce que Git ignore, avec suggestions et secrets.
    let d = tmpdir("sync-depot");
    git_t(&d, &["init", "-q"]);
    std::fs::write(d.join(".gitignore"), "resultats/
node_modules/
target/
.env
*.log
donnees/
sauvegardes/
tools/prospect/data/
").unwrap();
    for (f, n) in [("resultats/run.json", 3000), ("node_modules/x.js", 10), ("target/a.exe", 10), (".env", 10), ("app.log", 500), ("donnees/b.db", 100), ("src/main.rs", 10), ("sauvegardes/dump.sql", 10), ("tools/prospect/data/contacts.csv", 10)] {
        let p = d.join(f.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![b'x'; n]).unwrap();
    }
    std::fs::write(d.join("tools").join("prospect").join("lire.md"), "suivi").unwrap();
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    let items = git_ignored(&d).unwrap();
    let get = |r: &str| items.iter().find(|i| i.rel == r).cloned();
    assert!(get("node_modules").is_none() && get("target").is_none(), "dépendances et builds écartés");
    let res = get("resultats").unwrap();
    assert!(res.is_dir && res.suggested && res.size == 3000);
    assert!(!get("app.log").unwrap().suggested, "un .log isolé : régénérable");
    assert!(get("sauvegardes").unwrap().secret && get("tools/prospect/data").unwrap().secret, "liste noire");
    assert!(rules.contains(&"/tools/prospect/data".to_string()) && rules.contains(&"sauvegardes".to_string()));
    assert!(!get("donnees").unwrap().suggested, "« données » : à cocher soi-même (peut contenir des données perso)");
    assert!(get(".env").unwrap().secret);
    assert!(get("src").is_none() && get("src/main.rs").is_none(), "le code suivi n'est pas proposé");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn synchro_deplacer_avec_raccourci() {
    use crate::synchro::{is_link, move_into_sync};
    let d = tmpdir("sync-deplacer");
    // Dépôt : resultats/ ignoré par Git ; données synchronisées à part.
    let repo = d.join("depot");
    let src = repo.join("experiences").join("resultats");
    std::fs::create_dir_all(src.join("passe-1")).unwrap();
    std::fs::write(src.join("passe-1").join("a.json"), "ici").unwrap();
    std::fs::write(src.join("commun.txt"), "version d'ici").unwrap();
    git_t(&repo, &["init", "-q"]);
    std::fs::write(repo.join(".gitignore"), "resultats/\n").unwrap();
    git_t(&repo, &["add", ".gitignore"]);
    git_t(&repo, &["commit", "-q", "-m", "init"]);
    // L'autre PC a déjà envoyé des données au même endroit.
    let dest = d.join("Optiskan-donnees").join("resultats");
    std::fs::create_dir_all(dest.join("passe-1")).unwrap();
    std::fs::write(dest.join("passe-1").join("b.json"), "la-bas").unwrap();
    std::fs::write(dest.join("commun.txt"), "version de l'autre").unwrap();
    let n = move_into_sync(&src, &dest).unwrap();
    assert_eq!(n, 1, "un seul nom en double");
    assert!(is_link(&src), "raccourci laissé");
    // Tout est là, rien d'écrasé, et lisible par l'ancien chemin.
    assert_eq!(std::fs::read_to_string(src.join("passe-1").join("a.json")).unwrap(), "ici");
    assert_eq!(std::fs::read_to_string(dest.join("passe-1").join("b.json")).unwrap(), "la-bas");
    assert_eq!(std::fs::read_to_string(dest.join("commun.txt")).unwrap(), "version de l'autre");
    assert_eq!(std::fs::read_to_string(dest.join("commun (de ce PC).txt")).unwrap(), "version d'ici");
    // Un programme qui écrit à l'ancien chemin écrit dans la synchro.
    std::fs::write(src.join("nouveau.log"), "x").unwrap();
    assert!(dest.join("nouveau.log").exists());
    // Git ne voit rien de nouveau : la jonction reste ignorée.
    assert_eq!(git_t(&repo, &["status", "--porcelain"]).trim(), "", "jonction invisible pour Git");
    // Déjà un raccourci : refusé.
    assert!(move_into_sync(&src, &dest).is_err());
    let _ = std::fs::remove_dir(&src); // la jonction seule
    let _ = std::fs::remove_dir_all(&d);
}

// ---------- Envoi par lien ----------

fn http(port: u16, req: &str) -> (String, String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let status = head.lines().next().unwrap_or("").to_string();
    (status, head, buf[end + 4..].to_vec())
}

#[test]
fn partage_petits_outils() {
    use crate::partage::{disposition, find_tunnel_url, parse_cloudflared_release, parse_range, token};
    assert_eq!(parse_range("bytes=0-", 10), Some((0, 9)));
    assert_eq!(parse_range("bytes=4-6", 10), Some((4, 6)));
    assert_eq!(parse_range("bytes=4-99", 10), Some((4, 9)));
    assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
    assert_eq!(parse_range("bytes=10-", 10), None);
    assert_eq!(parse_range("octets=1-2", 10), None);
    assert_eq!(disposition("résultat \"final\".csv"), "attachment; filename=\"r_sultat _final_.csv\"; filename*=UTF-8''r%C3%A9sultat%20%22final%22.csv");
    assert_eq!(find_tunnel_url("2026 INF |  https://calm-river-12ab.trycloudflare.com   |").as_deref(), Some("https://calm-river-12ab.trycloudflare.com"));
    assert!(find_tunnel_url("Requesting new quick Tunnel on trycloudflare.com... https://api.trycloudflare.com").is_none());
    let (a, b) = (token(), token());
    assert!(a.len() == 32 && a != b && a.bytes().all(|c| c.is_ascii_hexdigit()));
    let v: serde_json::Value = serde_json::from_str(r#"{"assets":[{"name":"cloudflared-windows-amd64.exe","browser_download_url":"https://github.com/cloudflare/cloudflared/releases/download/2026.12.0/cloudflared-windows-amd64.exe","digest":"sha256:D0E5"}]}"#).unwrap();
    assert!(parse_cloudflared_release(&v).is_err(), "empreinte invalide refusée");
    let ok = v.to_string().replace("sha256:D0E5", &format!("sha256:{}", "a".repeat(64)));
    assert_eq!(parse_cloudflared_release(&serde_json::from_str(&ok).unwrap()).unwrap().1, "a".repeat(64));
    let evil = ok.replace("https://github.com/cloudflare/", "https://exemple.com/");
    assert!(parse_cloudflared_release(&serde_json::from_str(&evil).unwrap()).is_err());
}

#[test]
fn partage_serveur() {
    use crate::partage::{Share, counts, files, save, serve};
    let d = tmpdir("partage");
    let data = d.join("donnees");
    std::fs::create_dir_all(data.join("sous")).unwrap();
    std::fs::write(data.join("a & b.txt"), "0123456789").unwrap();
    std::fs::write(data.join("sous").join("c.bin"), "cc").unwrap();
    let ailleurs = d.join("ailleurs");
    std::fs::create_dir_all(&ailleurs).unwrap();
    std::fs::write(ailleurs.join("secret.txt"), "non").unwrap();
    crate::synchro::junction(&data.join("raccourci"), &ailleurs).unwrap();
    let store = d.join("store");
    let now = chrono::Utc::now().timestamp();
    let open = Share { token: "a".repeat(32), name: "Données".into(), paths: vec![data.clone()], created: now, expires: Some(now + 3600), password: None };
    let mut locked = Share { token: "b".repeat(32), name: "Privé".into(), paths: vec![data.join("a & b.txt")], created: now, expires: None, password: None };
    locked.set_password("bon mot");
    let old = Share { token: "c".repeat(32), name: "Vieux".into(), paths: vec![data.clone()], created: now, expires: Some(now + 1), password: None };
    save(&store, &[open.clone(), locked.clone(), old.clone()]).unwrap();
    assert_eq!(files(&open).iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), vec!["donnees/a & b.txt", "donnees/sous/c.bin"], "jonction ignorée");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let s2 = store.clone();
    std::thread::spawn(move || serve(l, s2));
    let get = |p: &str, extra: &str| http(port, &format!("GET {p} HTTP/1.1\r\nHost: x\r\n{extra}\r\n"));
    assert_eq!(get("/sante", "").2, b"explorateur-partage");
    let (st, head, body) = get(&format!("/t/{}", open.token), "");
    let page = String::from_utf8_lossy(&body);
    assert!(st.contains("200") && page.contains("a &amp; b.txt") && page.contains("2 fichier(s)"), "{page}");
    assert!(head.contains("Content-Security-Policy") && head.contains("no-referrer"));
    let (st, head, body) = get(&format!("/t/{}/f/0", open.token), "");
    assert!(st.contains("200") && body == b"0123456789" && head.contains("filename*=UTF-8''a%20%26%20b.txt"));
    // Reprise
    let (st, head, body) = get(&format!("/t/{}/f/0", open.token), "Range: bytes=6-\r\n");
    assert!(st.contains("206") && body == b"6789" && head.contains("Content-Range: bytes 6-9/10"));
    assert!(get(&format!("/t/{}/f/0", open.token), "Range: bytes=50-\r\n").0.contains("416"));
    // Hors du partage : rien.
    for bad in [format!("/t/{}/f/9", open.token), format!("/t/{}/f/../../ailleurs/secret.txt", open.token), "/t/inconnu".into(), format!("/t/{}", old.token), "/".into()] {
        std::thread::sleep(std::time::Duration::from_millis(1100 * (bad.contains(&old.token) as u64)));
        assert!(get(&bad, "").0.contains("404"), "{bad}");
    }
    // Mot de passe
    let (st, _, body) = get(&format!("/t/{}/f/0", locked.token), "");
    assert!(st.contains("200") && String::from_utf8_lossy(&body).contains("mot de passe"), "formulaire, pas le fichier");
    let post = |pw: &str| http(port, &format!("POST /t/{} HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\nmdp={pw}", locked.token, 4 + pw.len()));
    assert!(post("faux").0.contains("403"));
    let (st, head, _) = post("bon+mot");
    assert!(st.contains("303"), "{st}");
    let cookie = head.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap().to_string();
    let (st, _, body) = get(&format!("/t/{}/f/0", locked.token), &format!("Cookie: {cookie}\r\n"));
    assert!(st.contains("200") && body == b"0123456789");
    assert_eq!(counts(&store).get(&open.token), Some(&1), "un téléchargement complet compté (la reprise non)");
    let _ = std::fs::remove_dir(data.join("raccourci"));
    let _ = std::fs::remove_dir_all(&d);
}

/// `CAPTURE_DIR=<dossier> cargo test --release capture_partage -- --ignored`
#[test]
#[ignore]
fn capture_partage() {
    use crate::partage_ui::{ShareWin, Step};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-partage");
    for (name, step) in [("partage-formulaire", 0), ("partage-lien", 1)] {
        let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, ..Default::default() };
        capture_png(&outdir.join(format!("{name}.png")), s, 1100, 700, move |app, n| {
            if n == 0 {
                app.share.win = Some(ShareWin::New {
                    paths: vec![],
                    name: "audit-mairie.sqlite".into(),
                    hours: 24,
                    password: String::new(),
                    step: if step == 0 { Step::Form } else { Step::Link("https://machinery-blake-algorithms-tower.trycloudflare.com/t/e2e0e2e0e2e0e2e0e2e0e2e0e2e0e2e0".into()) },
                });
            }
        }, |_| true);
    }
}

/// Fenêtre « Téléphone » (envoi et réception). Mode test : le lien écoute sur 127.0.0.1.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_telephone -- --ignored`
#[test]
#[ignore]
fn capture_telephone() {
    use crate::telephone::Mode;
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-telephone");
    std::fs::write(d.join("photo-vacances.jpg"), b"x").unwrap();
    for (name, envoi) in [("telephone-envoi", true), ("telephone-reception", false)] {
        let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, ..Default::default() };
        let d2 = d.clone();
        capture_png(&outdir.join(format!("{name}.png")), s, 1100, 760, move |app, n| {
            if n == 0 {
                app.telephone_ouvrir(if envoi { Mode::Envoi(vec![d2.join("photo-vacances.jpg"), d2.clone()]) } else { Mode::Reception(d2.clone()) });
            }
        }, |_| true);
    }
}

/// Issue #1 : dépôt depuis une autre appli (la décision ; le dépôt OLE réel est dans
/// `shellwin::banc_depot`, les touches réelles ne peuvent pas être simulées).
#[test]
fn depot_deplacer_ou_copier() {
    use crate::app::drop_moves;
    let p = |s: &str| PathBuf::from(s);
    let meme = [p(r"C:\Users\x\Downloads\a.zip"), p(r"c:\Temp\b.txt")];
    let autre = [p(r"D:\Jeux\c.txt")];
    let mixte = [p(r"C:\a.txt"), p(r"D:\b.txt")];
    let unc = [p(r"\nas\partage\d.txt")];
    let dst = p(r"C:\Projets");
    // sans touche : même disque (casse ignorée) → déplacer, autre disque → copier
    assert!(drop_moves(&meme, &dst, false, false));
    assert!(!drop_moves(&autre, &dst, false, false));
    assert!(!drop_moves(&mixte, &dst, false, false));
    assert!(!drop_moves(&unc, &dst, false, false));
    assert!(drop_moves(&unc, &p(r"\nas\partage\x"), false, false));
    // Maj → toujours déplacer ; Ctrl → toujours copier
    assert!(drop_moves(&autre, &dst, true, false));
    assert!(!drop_moves(&meme, &dst, false, true));
}

/// Tous les textes de l'interface ont leur anglais (`lang/en.txt`), au bon format.
#[test]
fn anglais_complet() {
    let en = include_str!("../lang/en.txt");
    socle::i18n::check(en).unwrap_or_else(|e| panic!("{e:#?}"));
    // (le socle s'arrête au premier `#[cfg(test)]` d'un fichier : copie où seuls les modules de
    // tests le gardent, sinon la fin de `ui.rs` ou de `app.rs` ne serait pas vérifiée)
    let d = tmpdir("anglais");
    for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten().filter(|f| !f.file_name().to_string_lossy().starts_with("tests")) {
        let s = std::fs::read_to_string(f.path()).unwrap().replace("\r\n", "\n");
        std::fs::write(d.join(f.file_name()), s.replace("#[cfg(test)]\nmod ", "@@").replace("#[cfg(test)]", "").replace("@@", "#[cfg(test)]\nmod ")).unwrap();
    }
    let manque = socle::i18n::missing(&d, en);
    let _ = std::fs::remove_dir_all(d);
    assert!(manque.is_empty(), "textes sans anglais : {manque:#?}");
}

/// « Remonter le temps » : jour de la semaine dans la langue de l'interface (français par défaut).
#[test]
fn date_remonter_le_temps_en_francais() {
    let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(14, 15, 0).unwrap().and_local_timezone(chrono::Local).unwrap().timestamp();
    assert_eq!(crate::synchro_ui::rewind_date(t), "lundi 07/12 à 14:15");
}

/// Langue choisie sans réglage (socle v0.1.8 : formats régionaux de Windows d'abord). Diagnostic.
#[test]
#[ignore]
fn diagnostic_langue_sans_reglage() {
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], "");
    println!("langues Windows : {:?} → langue sans réglage : {}", socle::i18n::system(), socle::i18n::current());
}

/// Coffre : « Copier la valeur » seulement sur une vraie ligne « libellé : valeur ».
#[test]
fn coffre_valeur_d_une_ligne() {
    use crate::coffre_ui::valeur;
    assert_eq!(valeur("mot de passe : ab: cd!"), Some("ab: cd!"));
    assert_eq!(valeur("Identifiant: jean.dupont"), Some("jean.dupont"));
    assert_eq!(valeur("https://exemple.fr"), None);
    assert_eq!(valeur("x9: secret"), None, "libellé avec chiffre : pas un libellé");
    assert_eq!(valeur("pas de deux-points"), None);
    assert_eq!(valeur("code PIN :"), None);
    assert_eq!(valeur("code PIN : 1234"), Some("1234"));
}

/// Capture de l'habillage (fond d'image, verre) : grille d'images, aperçu, un fichier modifié en direct.
/// `CAPTURE_DIR=<dossier> cargo test --release capture_habillage -- --ignored`
/// (`CAPTURE_VARIANTE=sombre` / `clair` / `transparent` : final-sombre.png / final-clair.png /
/// final-transparent.png (clair, opacité 0 %) ; `sombre-liste` : vue liste ; `dev` : vue Dev)
#[test]
#[ignore]
fn capture_habillage() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let variante = std::env::var("CAPTURE_VARIANTE").unwrap_or_default();
    let walls = PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into())).join(r"Web\Wallpaper");
    // même cadrage que la maquette A : dossier « Fonds d'écran » de 12 images triées par date
    let racine = tmpdir("capture-habillage");
    let d = racine.join("Fonds d'écran");
    std::fs::create_dir_all(&d).unwrap();
    let noms = ["lac-matin", "lac-foret", "couchant", "dunes", "ruban-nuit", "ruban-feu", "vague-cuivre", "bulles", "fleur-bleue", "fleur-jade", "aurore", "eclipse"];
    let images = ["ThemeC\\img28.jpg", "ThemeC\\img29.jpg", "ThemeC\\img30.jpg", "ThemeC\\img31.jpg", "ThemeA\\img20.jpg", "ThemeA\\img21.jpg", "ThemeA\\img22.jpg", "ThemeA\\img23.jpg", "ThemeD\\img32.jpg", "ThemeD\\img33.jpg", "ThemeB\\img24.jpg", "ThemeB\\img25.jpg"];
    let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for (i, (n, f)) in noms.iter().zip(images).enumerate() {
        let dst = d.join(format!("{n}.jpg"));
        let _ = std::fs::copy(walls.join(f), &dst);
        if let Ok(fh) = std::fs::File::options().write(true).open(&dst) {
            let _ = fh.set_modified(t0 - std::time::Duration::from_secs(60 * i as u64));
        }
    }
    let fond = socle::theme::fond::Fond {
        source: socle::theme::fond::Source::Image { chemin: walls.join(r"ThemeC\img29.jpg") },
        flou: 0.12,
        voile: 0.08,
        verre: if variante == "transparent" { 0.0 } else { 0.4 },
        // « transparent » : opacité 0 % choisie par l'utilisateur
        exact: variante == "transparent",
        ..Default::default()
    };
    // « invisible » (sombre) : ce que fait la commande « Verre : invisible » (teinte, flou du verre et
    // flou du fond à 0)
    let fond = if variante.starts_with("invisible") {
        socle::theme::fond::Fond { verre: 0.0, exact: true, flou_verre: 0.0, flou: 0.0, ..fond }
    } else {
        fond
    };
    let mut apparence = socle::theme::Apparence::default();
    apparence.fond = Some(fond);
    apparence.accent = socle::theme::ModeAccent::Appli;
    // personnalisation (socle 0.3.0) : `perso-compacte`, `perso-aeree`, `perso-nuit` (jour clair,
    // nuit suivie depuis le niveau d'écran du Centre, fichier de test `CAPTURE_CENTRE`),
    // `apparence` / `apparence-130` (fenêtre Apparence ouverte ; 130 % : bas de la colonne)
    use socle::theme::perso::{Densite, ModeNuit};
    match variante.as_str() {
        "perso-compacte" => (apparence.densite, apparence.arrondi, apparence.taille_texte) = (Densite::Compacte, Some(4), 0.9),
        "perso-aeree" => (apparence.densite, apparence.arrondi, apparence.taille_texte) = (Densite::Aeree, Some(20), 1.2),
        "perso-nuit" => {
            apparence.theme = Some(socle::theme::ModeTheme::Clair);
            (apparence.nuit.mode, apparence.nuit.suivre_centre, apparence.nuit.voile) = (ModeNuit::Auto, true, 0.4);
        }
        "apparence-130" | "sombre-liste-130" => apparence.taille_texte = 1.3,
        _ => {}
    }
    let apparence_ouverte = variante.starts_with("apparence");
    let dark = variante.contains("sombre") || variante.starts_with("invisible") || variante.starts_with("perso-c") || variante.starts_with("perso-a") || apparence_ouverte;
    let s = crate::app::Settings {
        tabs: vec![d.clone(), dirs::download_dir().unwrap_or_default(), PathBuf::from(r"C:\Dev\socle")],
        sort: crate::app::Sort::Modified,
        asc: false,
        dark: Some(dark),
        dev: variante.contains("dev"),
        grid: !variante.contains("liste"),
        preview: true,
        pin_groups: vec![crate::places::PinGroup { name: "Projets".into(), paths: vec![PathBuf::from(r"C:\Dev\socle"), PathBuf::from(r"C:\Dev\explorateur")], collapsed: false }],
        global_index: false,
        folder_sizes: false,
        apparence,
        ..Default::default()
    };
    let recherche = variante.contains("recherche");
    let palette = variante.contains("palette");
    let sel = d.join("couchant.jpg");
    let modifie = d.join("lac-matin.jpg");
    let name = match variante.as_str() {
        "" => "final.png".to_string(),
        "sombre" | "clair" | "transparent" | "invisible" => format!("final-{variante}.png"),
        v if v.starts_with("perso-") => format!("{v}.png"),
        v => format!("habillage-{v}.png"),
    };
    capture_png(
        &outdir.join(name),
        s,
        1600,
        1000,
        move |app, n| {
            if n == 6 {
                app.actions.push(crate::app::Action::SelectOnly(sel.clone()));
            }
            if apparence_ouverte {
                app.apparence_ouverte = true;
            }
            if recherche && n >= 10 {
                // champ de recherche avec le focus et un début de nom : contour et liste d'autocomplétion
                app.ctx.memory_mut(|m| m.request_focus(egui::Id::new("search")));
                if app.tabs[0].filter.is_empty() {
                    app.tabs[0].filter = "r".into();
                    app.tabs[0].view_dirty = true;
                }
            }
            // disques fictifs : jamais ceux de la machine dans une capture
            let go = 1u64 << 30;
            app.drives = vec![
                crate::fsx::Drive { root: PathBuf::from(r"C:\"), fixed: true, label: "C:".into(), total: 476 * go, free: 182 * go },
                crate::fsx::Drive { root: PathBuf::from(r"D:\"), fixed: true, label: "D:".into(), total: 931 * go, free: 604 * go },
            ];
            if palette && n >= 10 && !app.palette.is_open() {
                // palette Ctrl+K ouverte sur les commandes du verre
                app.palette.open_with("verre");
            }
            if n == 8 {
                // un fichier réécrit par un autre programme : surlignage « modifié »
                let b = std::fs::read(&modifie).unwrap_or_default();
                let _ = std::fs::write(&modifie, b);
            }
        },
        |app| app.hab.avec_image() && !app.tab().marks.is_empty() && app.tab().view.len() >= 12,
    );
    let _ = std::fs::remove_dir_all(racine);
}

/// Ancien réglage soleil / lune : relu une fois (converti en `apparence.theme` par `App::new`),
/// puis plus jamais écrit.
#[test]
fn ancien_theme_relu_puis_oublie() {
    let s: crate::app::Settings = serde_json::from_str(r#"{"dark":true}"#).unwrap();
    assert_eq!(s.dark, Some(true));
    assert!(s.apparence.theme.is_none());
    let neuf = crate::app::Settings::default();
    assert!(!serde_json::to_string(&neuf).unwrap().contains("\"dark\""));
}

/// Date d'un fichier ou d'un dossier fixée dans le passé (il y a `secs` secondes).
fn vieillir(p: &Path, secs: u64) {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_WRITE_ATTRIBUTES ; FILE_FLAG_BACKUP_SEMANTICS pour ouvrir un dossier
    let f = std::fs::OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs)).unwrap();
}

const JOUR: u64 = 86_400;

/// Arborescence : A (5 j) contient old.txt (10 j) et sub/ (5 j) avec recent.txt (30 s) ;
/// B vide (6 j) ; deep : 10 niveaux vieux de 5 j, un fichier neuf tout au fond ; f.txt (2 j).
fn arbre_dates(d: &Path) {
    let a = d.join("A");
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::write(a.join("old.txt"), b"x").unwrap();
    std::fs::write(a.join("sub").join("recent.txt"), b"x").unwrap();
    std::fs::create_dir(d.join("B")).unwrap();
    let mut fond = d.join("deep");
    for i in 1..=10 {
        fond = fond.join(format!("l{i}"));
    }
    std::fs::create_dir_all(&fond).unwrap();
    std::fs::write(fond.join("neuf.txt"), b"x").unwrap();
    std::fs::write(d.join("f.txt"), b"x").unwrap();
    vieillir(&a.join("old.txt"), 10 * JOUR);
    vieillir(&a.join("sub").join("recent.txt"), 30);
    vieillir(&a.join("sub"), 5 * JOUR);
    vieillir(&a, 5 * JOUR);
    vieillir(&d.join("B"), 6 * JOUR);
    let mut p = fond.clone();
    while p != *d {
        vieillir(&p, 5 * JOUR);
        p = p.parent().unwrap().to_path_buf();
    }
    vieillir(&d.join("f.txt"), 2 * JOUR);
}

#[test]
fn date_des_dossiers_recursive() {
    use crate::dates::{plus_recent, BUDGET};
    use std::time::{Duration, Instant, SystemTime};
    let d = tmpdir("dates");
    arbre_dates(&d);
    let age = |p: &Path| plus_recent(p, Instant::now() + BUDGET, &|| false).map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
    // le fichier de 30 s, deux niveaux plus bas, l'emporte sur la date du dossier (5 j)
    let a = age(&d.join("A")).unwrap();
    assert!(a >= Duration::from_secs(25) && a < Duration::from_secs(120), "A : {a:?}");
    // dossier vide : pas de date de contenu (la sienne sera affichée)
    assert_eq!(age(&d.join("B")), None);
    // au-delà de la profondeur limite, le fichier neuf n'est pas vu
    let p = age(&d.join("deep")).unwrap();
    assert!(p > Duration::from_secs(4 * JOUR), "deep : {p:?}");
    // calcul annulé : rien
    assert_eq!(plus_recent(&d.join("A"), Instant::now() + BUDGET, &|| true), None);
    // budget épuisé : le premier niveau est lu quand même (date partielle, jamais bloquant)
    let partiel = plus_recent(&d.join("A"), Instant::now(), &|| false).unwrap();
    assert!(SystemTime::now().duration_since(partiel).unwrap() > Duration::from_secs(4 * JOUR));
    let _ = std::fs::remove_dir_all(d);
}

/// Fait tourner l'appli complète sans fenêtre (règle n° 0) jusqu'à `fini`, au plus 10 s.
pub fn tourner(ctx: &egui::Context, app: &mut crate::app::App, fini: impl Fn(&crate::app::App) -> bool) {
    let t0 = std::time::Instant::now();
    loop {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            app.tick();
            app.draw(ui);
            app.apply_actions();
        });
        out.textures_delta.clear();
        if fini(app) || t0.elapsed().as_secs() > 10 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn noms_affiches(app: &crate::app::App) -> Vec<String> {
    let t = app.tab();
    (0..t.view.len()).filter_map(|i| t.entry(i).map(|e| e.name.clone())).collect()
}

#[test]
fn tri_par_date_melange_et_retenu_par_dossier() {
    use crate::app::{Action, Sort};
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("tri-date");
    arbre_dates(&d);
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    // date de A = celle de recent.txt, arrivée en arrière-plan
    tourner(&ctx, &mut app, |a| a.tab().entries.iter().any(|e| e.name == "A" && a.date_of(e).is_some_and(|t| t.elapsed().unwrap_or_default().as_secs() < 3600)));
    assert_eq!(noms_affiches(&app), ["A", "B", "deep", "f.txt"], "par nom : dossiers d'abord");
    app.actions.push(Action::Sort(Sort::Modified));
    tourner(&ctx, &mut app, |a| a.sort_for(&d).0 == Sort::Modified && !a.tab().view_dirty);
    tourner(&ctx, &mut app, |_| true);
    // par date : mélangés, le plus récent en haut (A 30 s, f.txt 2 j, deep 5 j, B 6 j)
    assert_eq!(noms_affiches(&app), ["A", "f.txt", "deep", "B"]);
    // tri retenu pour ce dossier seulement
    assert_eq!(app.sort_for(&d), (Sort::Modified, false));
    assert_eq!(app.sort_for(&d.join("A")), (Sort::Name, true));
    assert_eq!(app.sort_for(Path::new(&d.to_string_lossy().to_uppercase())), (Sort::Modified, false), "insensible à la casse");
    // Téléchargements : date décroissante par défaut
    if let Some(t) = dirs::download_dir() {
        assert_eq!(app.sort_for(&t), (Sort::Modified, false));
    }
    // 2e clic : date croissante, toujours mélangés
    app.actions.push(Action::Sort(Sort::Modified));
    tourner(&ctx, &mut app, |a| a.sort_for(&d).1);
    tourner(&ctx, &mut app, |_| true);
    assert_eq!(noms_affiches(&app), ["B", "deep", "f.txt", "A"]);
    // les réglages gardent le choix (relu au prochain lancement)
    let json = serde_json::to_string(&app.s).unwrap();
    let relu: crate::app::Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(relu.sorts.values().next(), Some(&(Sort::Modified, true)));
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn afficher_dans_le_dossier_selectionne_et_defile() {
    use crate::app::Action;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("reveal");
    let many = d.join("many");
    std::fs::create_dir(&many).unwrap();
    for i in 0..300 {
        std::fs::write(many.join(format!("f{i:03}.txt")), b"x").unwrap();
    }
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, preview: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    tourner(&ctx, &mut app, |a| !a.tab().loading && !a.tab().entries.is_empty());
    let row = |app: &crate::app::App| {
        let t = app.tab();
        let i = t.view_index_of(t.cursor.as_ref().unwrap()).unwrap() as f32;
        let h = t.view.len() as f32;
        (i, h, t.scroll_offset, t.view_h)
    };
    let visible_au_milieu = |app: &crate::app::App, cible: &Path| {
        let t = app.tab();
        assert_eq!(t.selected.iter().collect::<Vec<_>>(), [cible], "sélectionné");
        assert_eq!(t.revealed.as_ref().map(|r| r.0.as_path()), Some(cible), "surligné");
        let (i, _, off, vh) = row(app);
        // la ligne est dans la zone visible, près du milieu
        let rf = (off + vh / 2.0) / (i + 0.5);
        assert!(off > 0.0, "la liste a défilé (offset {off})");
        assert!(rf > 15.0 && rf < 60.0, "ligne {i} au milieu : offset {off}, hauteur {vh}, {rf} pt par ligne");
    };
    // 1. dossier pas encore affiché (comme la ligne de commande /select) : chargé puis montré
    let cible = many.join("f250.txt");
    app.actions.push(Action::ShowInFolder(cible.clone()));
    tourner(&ctx, &mut app, |a| a.tab().scroll_offset > 0.0);
    tourner(&ctx, &mut app, |_| true);
    visible_au_milieu(&app, &cible);
    // 2. dossier déjà affiché (chemin du Shell, SHOpenFolderAndSelectItems) : défile aussi
    let cible = many.join("f120.txt");
    let avant = app.tab().scroll_offset;
    app.actions.push(Action::ShowInFolder(cible.clone()));
    tourner(&ctx, &mut app, |a| a.tab().scroll_offset != avant);
    tourner(&ctx, &mut app, |_| true);
    visible_au_milieu(&app, &cible);
    // 3. message d'une 2ᵉ instance ou du Shell (boîte de réception), casse différente
    let cible = many.join("f010.txt");
    app.inbox_tx.send(cible.to_string_lossy().to_uppercase()).unwrap();
    tourner(&ctx, &mut app, |a| a.tab().cursor.as_ref().is_some_and(|c| c.to_string_lossy().to_lowercase().ends_with("f010.txt")));
    tourner(&ctx, &mut app, |_| true);
    let t = app.tab();
    let (i, _, off, vh) = row(&app);
    assert!(t.revealed.is_some() && i * 20.0 >= off - 40.0 && i * 20.0 <= off + vh, "f010 visible : ligne {i}, offset {off}");
    assert_eq!(app.tabs.len(), 1, "même dossier : pas de nouvel onglet");
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn ligne_de_commande_select() {
    use crate::app::arg_path;
    let a = |v: &[&str]| arg_path(v.iter().map(|s| s.to_string()));
    assert_eq!(a(&[r"C:\Users\x\a b.txt"]).as_deref(), Some(r"C:\Users\x\a b.txt"));
    assert_eq!(a(&[r"/select,C:\Users\x\a b.txt"]).as_deref(), Some(r"C:\Users\x\a b.txt"));
    assert_eq!(a(&[r#"/SELECT,"C:\x\f.txt""#]).as_deref(), Some(r"C:\x\f.txt"));
    assert_eq!(a(&["/select", r"C:\x\f.txt"]).as_deref(), Some(r"C:\x\f.txt"));
    assert_eq!(a(&["--apres-maj", r#"C:""#]).as_deref(), Some("C:"));
    assert_eq!(a(&["/select,"]), None);
    assert_eq!(a(&[r"C:\Été\ü"]).as_deref(), Some(r"C:\Été\ü"), "pas de coupure au milieu d'un caractère");
    assert_eq!(a(&[]), None);
}

/// Capture : tri par date mélangé, date récursive des dossiers, ligne montrée par « Afficher
/// dans le dossier », roue dentée de la barre. `cargo test capture_afficher -- --ignored`
#[test]
#[ignore]
fn capture_afficher() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("capture-afficher");
    arbre_dates(&d);
    for i in 0..60 {
        let p = d.join(format!("document {i:02}.pdf"));
        std::fs::write(&p, b"x").unwrap();
        set_age(&p, 60 * (i + 3));
    }
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, preview: false, ..Default::default() };
    let cible = d.join("document 40.pdf");
    let d2 = d.clone();
    capture_png(&outdir.join("afficher-dans-le-dossier.png"), s, 1200, 700, move |app, n| {
        if n == 0 {
            app.s.sorts.insert(d2.to_string_lossy().to_lowercase(), (crate::app::Sort::Modified, false));
        }
        if n == 6 {
            app.actions.push(crate::app::Action::ShowInFolder(cible.clone()));
        }
    }, |app| app.tab().revealed.is_some() && app.tab().scroll_offset > 0.0);
    let _ = std::fs::remove_dir_all(&d);
}

/// Captures de la documentation du dépôt central (anglais, données inventées) :
/// `CAPTURE_LANG=en CAPTURE_PPP=1.25 CAPTURE_ROOT=<dossier vide> CAPTURE_DIR=<sortie> cargo test --release capture_doc -- --ignored`
#[test]
#[ignore]
fn capture_doc() {
    use image::{Rgb, RgbImage};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let root = match std::env::var("CAPTURE_ROOT") {
        Ok(r) => {
            let r = PathBuf::from(r);
            let _ = std::fs::remove_dir_all(&r);
            std::fs::create_dir_all(&r).unwrap();
            r
        }
        Err(_) => tmpdir("capture-doc"),
    };
    let w = |rel: &str, body: &[u8], mins: u64| {
        let p = root.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        set_age(&p, mins);
    };
    let junk = |n: usize| vec![7u8; n];
    // photos synthétiques (dégradés + soleil), jamais de vraies images
    for (i, name) in ["trip-lisbon-01", "trip-lisbon-02", "beach-day", "market", "sunset-view", "old-town", "harbour", "family-lunch"].iter().enumerate() {
        let mut im = RgbImage::new(480, 320);
        let t = i as f32 / 8.0;
        for (x, y, px) in im.enumerate_pixels_mut() {
            let v = y as f32 / 320.0;
            let (cx, cy) = (120.0 + 40.0 * i as f32, 90.0 + 10.0 * (i % 3) as f32);
            let d = (((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / 40.0).min(1.0);
            let sky = [(40.0 + 160.0 * t + 60.0 * v) as u8, (60.0 + 80.0 * v) as u8, (150.0 - 70.0 * v + 60.0 * t) as u8];
            let hill = (y as f32) > 200.0 + 25.0 * ((x as f32 / 60.0 + i as f32).sin());
            *px = if hill { Rgb([30 + 10 * i as u8, 60, 50]) } else if d < 1.0 { Rgb([250, 220, 140]) } else { Rgb(sky) };
        }
        let p = root.join("Photos").join(format!("{name}.jpg"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        im.save(&p).unwrap();
        set_age(&p, 60 * (i as u64 * 7 + 5));
    }
    w("Documents/Budget 2026.xlsx", &junk(48_000), 60 * 3);
    w("Documents/Q3 report.docx", &junk(210_000), 60 * 26);
    w("Documents/Meeting notes.pdf", &junk(380_000), 60 * 50);
    w("Documents/notes.md", b"# Notes\n\n- Call the bank about the new card\n- Book flights to Lisbon (May)\n- Send Q3 report to Sam\n\n## Ideas\n\n1. Weekend hike near the lake\n2. Learn to bake sourdough\n", 60 * 2);
    w("Documents/Resume - Alex.docx", &junk(64_000), 60 * 24 * 12);
    w("Documents/Invoice 0412.pdf", &junk(120_000), 60 * 24 * 3);
    w("Documents/Contracts/Lease agreement.pdf", &junk(900_000), 60 * 24 * 40);
    w("Documents/Taxes/2025 return.pdf", &junk(700_000), 60 * 24 * 90);
    w("Downloads/setup-installer.exe", &junk(25_000_000), 60 * 5);
    w("Downloads/holiday-photos.zip", &junk(120_000_000), 60 * 30);
    w("Downloads/Conference slides.pptx", &junk(8_000_000), 60 * 24 * 2);
    w("Music/Playlists/Focus.m3u", &junk(900), 60 * 24 * 7);
    w("Music/Albums/Night Drive/01 Intro.flac", &junk(30_000_000), 60 * 24 * 20);
    w("Music/Albums/Night Drive/02 Highway.flac", &junk(34_000_000), 60 * 24 * 20);
    w("Videos/Holiday 2025.mp4", &junk(240_000_000), 60 * 24 * 60);
    w("Videos/Screen recording.mp4", &junk(80_000_000), 60 * 24 * 5);
    w("Projects/budget-tracker/app.py", b"print('budget')\n", 60 * 24 * 9);
    w("Projects/recipe-box/index.html", b"<h1>Recipes</h1>\n", 60 * 24 * 14);
    for d in ["Desktop", "Pictures"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    // dépôt git inventé pour la vue Dev
    let repo = root.join("Projects").join("weather-app");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    git_t(&repo, &["init", "-q"]);
    std::fs::write(repo.join("src").join("forecast.py"), "def forecast(city):\n    return {\"city\": city, \"temp\": 18}\n").unwrap();
    std::fs::write(repo.join("README.md"), "# weather-app\n\nA tiny forecast CLI.\n").unwrap();
    git_t(&repo, &["add", "-A"]);
    git_t(&repo, &["commit", "-q", "-m", "Initial commit"]);
    let repo_root = PathBuf::from(git_t(&repo, &["rev-parse", "--show-toplevel"]).trim().replace('/', "\\"));
    let quick = vec![
        crate::places::QuickItem { name: "Bureau".into(), path: root.join("Desktop") },
        crate::places::QuickItem { name: "Documents".into(), path: root.join("Documents") },
        crate::places::QuickItem { name: "Téléchargements".into(), path: root.join("Downloads") },
        crate::places::QuickItem { name: "Images".into(), path: root.join("Photos") },
        crate::places::QuickItem { name: "Musique".into(), path: root.join("Music") },
        crate::places::QuickItem { name: "Vidéos".into(), path: root.join("Videos") },
    ];
    let fond = socle::theme::fond::Fond {
        source: socle::theme::fond::Source::Image { chemin: PathBuf::from(r"C:\Dev\suite\demo\fond.jpg") },
        flou: 0.12,
        voile: 0.08,
        verre: 0.4,
        ..Default::default()
    };
    let mk = |tab: PathBuf, f: &dyn Fn(&mut crate::app::Settings)| {
        let mut apparence = socle::theme::Apparence::default();
        apparence.fond = Some(fond.clone());
        apparence.accent = socle::theme::ModeAccent::Appli;
        apparence.taille_texte = 1.0;
        let mut s = crate::app::Settings {
            langue: "en".into(),
            tabs: vec![tab],
            dark: Some(true),
            preview: true,
            quick_custom: Some(quick.clone()),
            pin_groups: vec![crate::places::PinGroup {
                name: "Projects".into(),
                paths: vec![root.join("Projects").join("weather-app"), root.join("Projects").join("budget-tracker"), root.join("Projects").join("recipe-box")],
                collapsed: false,
            }],
            global_index: false,
            folder_sizes: false,
            apparence,
            ..Default::default()
        };
        f(&mut s);
        s
    };
    let (w_, h_) = (1600, 1000);
    // 1. liste + aperçu
    let notes = root.join("Documents").join("notes.md");
    capture_png(&outdir.join("explorateur-main.png"), mk(root.join("Documents"), &|s| s.sort = crate::app::Sort::Modified), w_, h_, move |app, n| {
        if n == 6 {
            app.actions.push(crate::app::Action::SelectOnly(notes.clone()));
        }
    }, |app| app.hab.avec_image() && app.tab().view.len() >= 7);
    // 2. grille de miniatures
    let pic = root.join("Photos").join("beach-day.jpg");
    capture_png(&outdir.join("explorateur-grid.png"), mk(root.join("Photos"), &|s| s.grid = true), w_, h_, move |app, n| {
        if n == 6 {
            app.actions.push(crate::app::Action::SelectOnly(pic.clone()));
        }
    }, |app| app.hab.avec_image() && app.tab().view.len() >= 8);
    std::thread::sleep(std::time::Duration::from_millis(10));
    // 3. carte de l'espace disque
    capture_png(&outdir.join("explorateur-map.png"), mk(root.clone(), &|s| {
        s.space_map = true;
        s.preview = false;
    }), w_, h_, |_, _| {}, |app| {
        app.hab.avec_image() && app.sizes.pending_count() == 0 && app.space_maps.values().any(|m| m.tree.as_ref().map(|t| t.size > 30_000_000).unwrap_or(false))
    });
    // 4. vue Dev : une passe d'agent avec son diff
    let (r2, d2) = (repo_root.clone(), repo.clone());
    let mut stage = 0;
    capture_png(&outdir.join("explorateur-dev.png"), mk(repo.clone(), &|s| s.dev = true), w_, h_, move |app, _| {
        use crate::app::Act;
        if stage == 0 && app.repo.is_some() && app.bursts.snapshot_of(&r2).is_some() {
            std::fs::write(d2.join("src").join("forecast.py"), "def forecast(city, days=3):\n    return [{\"city\": city, \"day\": d, \"temp\": 18 + d} for d in range(days)]\n").unwrap();
            std::fs::write(d2.join("src").join("cli.py"), "import sys\nfrom forecast import forecast\n\nprint(forecast(sys.argv[1]))\n").unwrap();
            std::fs::write(d2.join("README.md"), "# weather-app\n\nA tiny forecast CLI.\n\nUsage: python src/cli.py Lisbon\n").unwrap();
            app.bursts.record(&r2, "src/forecast.py".into(), Act::Modified);
            app.bursts.record(&r2, "src/cli.py".into(), Act::Created);
            app.bursts.record(&r2, "README.md".into(), Act::Modified);
            let id = app.bursts.list[0].id;
            app.burst_expanded.insert(id);
            app.actions.push(crate::app::Action::BurstView(id));
            stage = 1;
        }
    }, |app| app.hab.avec_image() && app.burst_diff.as_ref().map(|d| !d.1.is_empty()).unwrap_or(false) && app.repo.as_ref().is_some_and(|r| !r.changes.is_empty()));
    // 5. palette de commandes
    capture_png(&outdir.join("explorateur-palette.png"), mk(root.join("Documents"), &|_| {}), w_, h_, |app, n| {
        if n >= 10 && !app.palette.is_open() {
            app.palette.open_with("");
        }
    }, |app| app.hab.avec_image() && app.palette.is_open() && app.tab().view.len() >= 7);
    // 6. apparence
    capture_png(&outdir.join("explorateur-appearance.png"), mk(root.join("Documents"), &|_| {}), w_, h_, |app, _| {
        app.apparence_ouverte = true;
    }, |app| app.hab.avec_image() && app.tab().view.len() >= 7);
    let _ = std::fs::remove_dir_all(&root);
}

/// Captures pour la vidéo de Copper : un dossier de 10 000 fichiers inventés, puis le filtre lettre par lettre.
/// `CAPTURE_LANG=en CAPTURE_PPP=1.25 CAPTURE_ROOT=<dossier vide> CAPTURE_DIR=<sortie> cargo test --release capture_media -- --ignored --nocapture`
#[test]
#[ignore]
fn capture_media() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    let root = PathBuf::from(std::env::var("CAPTURE_ROOT").unwrap());
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Archive");
    std::fs::create_dir_all(&dir).unwrap();
    let kinds = [("invoice", "pdf"), ("receipt", "pdf"), ("report", "docx"), ("photo", "jpg"), ("scan", "png"), ("notes", "md"), ("backup", "zip"), ("export", "csv"), ("draft", "txt"), ("contract", "pdf")];
    for i in 0..10_000usize {
        let (k, e) = kinds[(i * 7 + i / 13) % kinds.len()];
        let p = dir.join(format!("{k}-{}-{:04}.{e}", 2017 + (i * 3 + i / 31) % 10, i));
        std::fs::write(&p, vec![7u8; 300 + (i * 7919) % 90_000]).unwrap();
        set_age(&p, 30 + (i as u64 * 97) % (60 * 24 * 900));
    }
    for d in ["Desktop", "Documents", "Downloads", "Photos", "Music", "Videos"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let quick: Vec<_> = ["Desktop", "Documents", "Downloads", "Photos", "Music", "Videos"].iter().map(|n| crate::places::QuickItem { name: (*n).into(), path: root.join(n) }).collect();
    let fond = socle::theme::fond::Fond {
        source: socle::theme::fond::Source::Image { chemin: PathBuf::from(r"C:\Dev\suite\demo\fond.jpg") },
        flou: 0.12,
        voile: 0.08,
        verre: 0.4,
        ..Default::default()
    };
    let mk = || {
        let mut apparence = socle::theme::Apparence::default();
        apparence.fond = Some(fond.clone());
        apparence.accent = socle::theme::ModeAccent::Appli;
        apparence.taille_texte = 1.0;
        crate::app::Settings { langue: "en".into(), tabs: vec![dir.clone()], dark: Some(true), preview: false, quick_custom: Some(quick.clone()), global_index: false, folder_sizes: false, apparence, ..Default::default() }
    };
    for (i, q) in ["", "i", "in", "inv", "invo", "invoi", "invoic", "invoice", "invoice 2", "invoice 20", "invoice 202", "invoice 2024"].iter().enumerate() {
        let q = q.to_string();
        let q2 = q.clone();
        capture_png(&outdir.join(format!("files-{i:02}.png")), mk(), 1600, 1000, move |app, n| {
            if n >= 10 && !q.is_empty() && app.tabs[0].entries.len() >= 10_000 {
                app.ctx.memory_mut(|m| m.request_focus(egui::Id::new("search")));
                if app.tabs[0].filter != q {
                    app.tabs[0].filter = q.clone();
                    app.tabs[0].view_dirty = true;
                    let t = std::time::Instant::now();
                    app.recompute_view(0);
                    println!("MEDIA filter {q:?} -> {} items in {:?}", app.tabs[0].view.len(), t.elapsed());
                }
            }
        }, move |app| app.hab.avec_image() && app.tabs[0].entries.len() >= 10_000 && app.tabs[0].filter == q2 && !app.tabs[0].view_dirty);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Captures pour la vidéo de Copper : états d'interaction (palette, téléphone, lien, coffre, apparence).
/// Mêmes variables que `capture_media`.
#[test]
#[ignore]
fn capture_media2() {
    use crate::partage_ui::{ShareWin, Step};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    let root = PathBuf::from(std::env::var("CAPTURE_ROOT").unwrap());
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("Documents");
    let w = |rel: &str, n: usize, mins: u64| {
        let p = dir.join(rel.replace('/', "\\"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![7u8; n]).unwrap();
        set_age(&p, mins);
    };
    w("Budget 2026.xlsx", 48_000, 60 * 3);
    w("Q3 report.docx", 210_000, 60 * 26);
    w("Meeting notes.pdf", 380_000, 60 * 50);
    w("Resume - Alex.docx", 64_000, 60 * 24 * 12);
    w("Invoice 0412.pdf", 120_000, 60 * 24 * 3);
    w("Holiday plan.md", 900, 60 * 24 * 5);
    w("Contracts/Lease agreement.pdf", 900_000, 2);
    w("Contracts/Old lease.pdf", 900_000, 60 * 24 * 400);
    w("Taxes/2025 return.pdf", 700_000, 60 * 24 * 90);
    w("Taxes/2024 return.pdf", 700_000, 60 * 24 * 460);
    for d in ["Desktop", "Downloads", "Photos", "Music", "Videos"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let quick: Vec<_> = ["Desktop", "Documents", "Downloads", "Photos", "Music", "Videos"].iter().map(|n| crate::places::QuickItem { name: (*n).into(), path: root.join(n) }).collect();
    let fond = socle::theme::fond::Fond {
        source: socle::theme::fond::Source::Image { chemin: PathBuf::from(r"C:\Dev\suite\demo\fond.jpg") },
        flou: 0.12,
        voile: 0.08,
        verre: 0.4,
        ..Default::default()
    };
    let mk = || {
        let mut apparence = socle::theme::Apparence::default();
        apparence.fond = Some(fond.clone());
        apparence.accent = socle::theme::ModeAccent::Appli;
        apparence.taille_texte = 1.0;
        crate::app::Settings { langue: "en".into(), tabs: vec![dir.clone()], dark: Some(true), preview: false, sort: crate::app::Sort::Modified, quick_custom: Some(quick.clone()), global_index: false, folder_sizes: false, apparence, ..Default::default() }
    };
    let cible = dir.join("Q3 report.docx");
    for name in ["docs", "pal-phone", "phone", "pal-link", "share-form", "share-link", "vault", "appearance", "pal-empty"] {
        let c = cible.clone();
        static IMAGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let coffre = dir.join("Private.vault");
        capture_png(&outdir.join(format!("m-{name}.png")), mk(), 1600, 1000, move |app, n| {
            IMAGES.store(n, std::sync::atomic::Ordering::Relaxed);
            if n == 6 {
                app.actions.push(crate::app::Action::SelectOnly(c.clone()));
            }
            if n == 10 {
                match name {
                    "pal-phone" => app.palette.open_with("phone"),
                    "pal-link" => app.palette.open_with("link"),
                    "pal-empty" => app.palette.open_with(""),
                    "phone" => app.telephone_ouvrir(crate::telephone::Mode::Envoi(vec![c.clone()])),
                    "share-form" | "share-link" => {
                        app.share.win = Some(ShareWin::New {
                            paths: vec![c.clone()],
                            name: "Q3 report.docx".into(),
                            hours: 24,
                            password: String::new(),
                            step: if name == "share-form" { Step::Form } else { Step::Link("https://amber-quiet-river-lantern.trycloudflare.com/t/7c1e9a40b2d84f6e".into()) },
                        })
                    }
                    "vault" => app.coffre_montrer(Some(coffre.clone())),
                    "appearance" => app.apparence_ouverte = true,
                    _ => {}
                }
            }
        }, |app| app.hab.avec_image() && app.tab().view.len() >= 8 && IMAGES.load(std::sync::atomic::Ordering::Relaxed) >= 45);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Renommage Explorateur → Files : commandes reconnues comme les nôtres, valeurs « Exécuter » repointées.
#[test]
fn renommage_inscriptions() {
    use crate::winx::default_explorer::{notre_commande, run_renomme};
    let exe = r"C:\Dev\explorateur\dist\Files.exe";
    assert!(notre_commande(r#""C:\Dev\explorateur\dist\Explorateur.exe""#, exe));
    assert!(notre_commande(r#""C:\Dev\explorateur\dist\Files.exe" "%1""#, exe));
    assert!(!notre_commande(r#""C:\Program Files\Files\Files.exe""#, exe));
    assert!(!notre_commande(r#"C:\Windows\explorer.exe"#, exe));
    assert_eq!(run_renomme(r#""C:\Dev\explorateur\dist\Explorateur.exe" --synchro"#, exe).as_deref(), Some(r#""C:\Dev\explorateur\dist\Files.exe" --synchro"#));
    assert_eq!(run_renomme(r#""C:\Dev\explorateur\dist\Files.exe" --partage"#, exe), None);
    assert_eq!(run_renomme(r#""D:\Ailleurs\Explorateur.exe" --synchro"#, exe), None);
}

/// Renommage : profil factice aux anciens noms (réglages, index, synchro, partage) déplacé vers « Files ».
#[test]
fn migration_vers_files() {
    use socle::paths::{Migration, migrer_dans};
    let r = tmpdir("renommage");
    let (roaming, local) = (r.join("Roaming"), r.join("Local"));
    let fichiers = [
        (roaming.join("Explorateur").join("settings.json"), "{\"sync\":true}"),
        (local.join("Explorateur").join("index.bin"), "index"),
        (local.join("Explorateur").join("synchro").join("home").join("config.xml"), "<configuration/>"),
        (local.join("Explorateur").join("partage").join("partages.json"), "[]"),
    ];
    for (p, c) in &fichiers {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, c).unwrap();
    }
    assert_eq!(migrer_dans(&[roaming.clone(), local.clone()], "Explorateur", "Files"), Migration::Faite);
    for (p, c) in &fichiers {
        let neuf = PathBuf::from(p.to_string_lossy().replace(r"\Explorateur\", r"\Files\"));
        assert_eq!(std::fs::read_to_string(&neuf).unwrap(), *c, "{}", neuf.display());
    }
    assert!(roaming.join("Explorateur.migre").is_dir() && local.join("Explorateur.migre").is_dir());
    assert!(!roaming.join("Explorateur").exists() && !local.join("Explorateur").exists());
}

// ---------- Séquences pour la bande-annonce (contrat C:\Dev\copper-media\raw3\CONTRAT.md) ----------

/// Déroulé d'une séquence : l'heure de l'image, les textes peints à l'image d'avant (pour viser
/// un bouton par son libellé) et les entrées egui injectées (jamais d'entrée au niveau du système).
pub struct Seq {
    /// Millisecondes depuis le début de la séquence (horloge réelle, celle de l'app).
    pub t: u64,
    ppp: f32,
    textes: Vec<(String, egui::Rect)>,
    entrees: Vec<egui::Event>,
    relacher: Option<egui::Pos2>,
    faits: std::collections::HashMap<&'static str, u64>,
    journal: Vec<serde_json::Value>,
    /// Fichiers glissés au-dessus de la fenêtre (tant que la liste n'est pas vide), puis déposés.
    glisses: Vec<PathBuf>,
    deposes: Vec<PathBuf>,
    /// Tirage en cours (curseur de réglage) : début, de, à, durée en ms.
    tirage: Option<(u64, egui::Pos2, egui::Pos2, u64)>,
}

#[derive(Debug)]
struct Depose(PathBuf);
impl egui::DroppedFile for Depose {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Seq {
    /// Vrai une seule fois, à la première image où `quand` est atteint.
    pub fn une_fois(&mut self, nom: &'static str, quand: Option<u64>) -> bool {
        if self.faits.contains_key(nom) || !quand.is_some_and(|q| self.t >= q) {
            return false;
        }
        self.faits.insert(nom, self.t);
        true
    }
    /// `delai` ms après l'étape `nom` (rien tant qu'elle n'a pas eu lieu).
    pub fn apres(&self, nom: &str, delai: u64) -> Option<u64> {
        self.faits.get(nom).map(|t| t + delai)
    }
    /// Rectangles (en points) des textes exactement égaux à `libelle`, de gauche à droite.
    pub fn textes(&self, libelle: &str) -> Vec<egui::Rect> {
        let mut v: Vec<egui::Rect> = self.textes.iter().filter(|(t, _)| t == libelle).map(|(_, r)| *r).collect();
        v.sort_by(|a, b| a.left().total_cmp(&b.left()));
        v
    }
    pub fn centre(&self, libelle: &str) -> egui::Pos2 {
        // libellé exact d'abord (le plus à gauche), sinon un texte qui le contient
        let v = self.textes(libelle);
        let r = v.first().or_else(|| self.textes.iter().find(|(t, _)| t.contains(libelle)).map(|(_, r)| r));
        r.unwrap_or_else(|| panic!("texte absent : {libelle:?} parmi {:?}", self.textes.iter().map(|t| &t.0).collect::<Vec<_>>())).center()
    }
    fn px(&self, p: egui::Pos2) -> [i32; 2] {
        [(p.x * self.ppp).round() as i32, (p.y * self.ppp).round() as i32]
    }
    pub fn survol(&mut self, p: egui::Pos2) {
        self.entrees.push(egui::Event::PointerMoved(p));
        self.journal.push(serde_json::json!({"t": self.t, "type": "move", "to": self.px(p)}));
    }
    /// Appui à cette image, relâchement à la suivante.
    pub fn clic(&mut self, p: egui::Pos2, quoi: &str) {
        self.entrees.push(egui::Event::PointerMoved(p));
        self.entrees.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        self.relacher = Some(p);
        self.journal.push(serde_json::json!({"t": self.t, "type": "click", "at": self.px(p), "what": quoi}));
    }
    /// Un fichier venu d'une autre appli est glissé au-dessus de la fenêtre (ce que le système
    /// de fenêtres signale à egui : `hovered_files`).
    pub fn glisser(&mut self, p: egui::Pos2, chemin: &Path) {
        self.glisses = vec![chemin.to_path_buf()];
        self.entrees.push(egui::Event::PointerGone);
        self.journal.push(serde_json::json!({"t": self.t, "type": "drag", "to": self.px(p), "what": format!("{} dragged over the window", chemin.file_name().unwrap().to_string_lossy())}));
    }
    /// Le fichier glissé est lâché (`dropped_files`).
    pub fn deposer(&mut self, p: egui::Pos2) {
        self.deposes = std::mem::take(&mut self.glisses);
        self.journal.push(serde_json::json!({"t": self.t, "type": "drop", "at": self.px(p), "what": "file dropped on the window"}));
    }
    /// Bouton enfoncé en `de`, pointeur tiré jusqu'à `a` en `duree` ms (une position par image), relâché.
    pub fn tirer(&mut self, de: egui::Pos2, a: egui::Pos2, duree: u64, quoi: &str) {
        self.entrees.push(egui::Event::PointerMoved(de));
        self.entrees.push(egui::Event::PointerButton { pos: de, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        self.tirage = Some((self.t, de, a, duree));
        self.journal.push(serde_json::json!({"t": self.t, "type": "drag", "from": self.px(de), "to": self.px(a), "dur": duree, "what": quoi}));
    }
    fn suite_du_tirage(&mut self) {
        let Some((t0, de, a, duree)) = self.tirage else { return };
        let k = ((self.t.saturating_sub(t0)) as f32 / duree as f32).min(1.0);
        let k2 = k * k * (3.0 - 2.0 * k);
        let p = de + (a - de) * k2;
        self.entrees.push(egui::Event::PointerMoved(p));
        if k >= 1.0 {
            self.entrees.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
            self.tirage = None;
        }
    }
    /// Le pointeur quitte la fenêtre (plus de survol).
    pub fn sortir(&mut self) {
        self.entrees.push(egui::Event::PointerGone);
    }
    pub fn touche(&mut self, key: egui::Key, modifiers: egui::Modifiers, libelle: &str) {
        for pressed in [true, false] {
            self.entrees.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
        }
        self.journal.push(serde_json::json!({"t": self.t, "type": "key", "label": libelle}));
    }
    pub fn lettre(&mut self, c: char) {
        self.entrees.push(egui::Event::Text(c.to_string()));
        self.journal.push(serde_json::json!({"t": self.t, "type": "text", "char": c.to_string()}));
    }
    /// Tape `texte`, une lettre toutes les `pas` ms à partir de `debut` (à appeler à chaque image).
    pub fn taper(&mut self, nom: &'static str, debut: Option<u64>, pas: u64, texte: &str) -> bool {
        let Some(d) = debut else { return false };
        let n = *self.faits.get(nom).unwrap_or(&0) as usize;
        let total = texte.chars().count();
        if n < total && self.t >= d + n as u64 * pas {
            self.lettre(texte.chars().nth(n).unwrap());
            self.faits.insert(nom, n as u64 + 1);
        }
        n >= total
    }
}

pub fn textes_peints(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match s {
        egui::Shape::Vec(v) => v.iter().for_each(|s| textes_peints(s, out)),
        egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
        _ => {}
    }
}

/// Séquence d'images de l'app (rendu sans fenêtre, comme `capture_png`) dans `dossier` :
/// `NNNN.png` (les images identiques à la précédente sont sautées) et `meta.json` (`end` : fin de la séquence, la dernière image tient jusque-là).
/// `pret` : l'app est chargée (la séquence commence alors, t = 0) ; `etape` : appelée avant chaque
/// image, rend `true` quand la séquence est finie. Une image toutes les 33 ms, horloge réelle.
pub fn capture_seq(
    dossier: &Path,
    plan: &str,
    notes: &str,
    s: crate::app::Settings,
    (w, h): (usize, usize),
    pret: impl Fn(&crate::app::App) -> bool,
    mut etape: impl FnMut(&mut crate::app::App, &mut Seq) -> bool,
) {
    use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
    use std::io::{Read, Seek, Write};
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], &std::env::var("CAPTURE_LANG").unwrap_or_else(|_| "fr".into()));
    let _ = std::fs::remove_dir_all(dossier);
    std::fs::create_dir_all(dossier).unwrap();
    let mut buf = vec![0u32; w * h];
    let mut dernier: Vec<u32> = Vec::new();
    let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
    let ctx = egui::Context::default();
    let ppp: f32 = std::env::var("CAPTURE_PPP").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    ctx.set_zoom_factor(ppp);
    let mut app = crate::app::App::new(&ctx, s);
    let mut seq = Seq { t: 0, ppp, textes: Vec::new(), entrees: Vec::new(), relacher: None, faits: Default::default(), journal: Vec::new(), glisses: Vec::new(), deposes: Vec::new(), tirage: None };
    // images brutes d'abord (rapide), PNG après la séquence : l'encodage ne ralentit pas le rendu
    let brut_chemin = dossier.join("images.brut");
    let mut brut = std::fs::File::create(&brut_chemin).unwrap();
    let mut images: Vec<u64> = Vec::new();
    let lancement = std::time::Instant::now();
    let mut debut: Option<std::time::Instant> = None;
    let (mut n, mut pire, mut fini) = (0u32, 0u128, false);
    loop {
        let t_boucle = std::time::Instant::now();
        if debut.is_none() && n >= 45 && pret(&app) {
            debut = Some(std::time::Instant::now());
        }
        let mut events = Vec::new();
        if let Some(d) = debut {
            seq.t = d.elapsed().as_millis() as u64;
            if let Some(p) = seq.relacher.take() {
                seq.entrees.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
            }
            seq.suite_du_tirage();
            fini = etape(&mut app, &mut seq);
            events = std::mem::take(&mut seq.entrees);
        }
        let t_image = std::time::Instant::now();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32) / ppp)),
            time: Some(lancement.elapsed().as_secs_f64()),
            predicted_dt: 1.0 / 30.0,
            events,
            hovered_files: seq.glisses.iter().map(|p| egui::HoveredFile { path: Some(p.clone()), ..Default::default() }).collect(),
            dropped_files: std::mem::take(&mut seq.deposes).into_iter().map(|p| std::sync::Arc::new(Depose(p)) as egui::DroppedFileHandle).collect(),
            ..Default::default()
        };
        let mut o = ctx.run_ui(raw, |ui| {
            app.tick();
            let go = 1u64 << 30;
            app.drives = vec![
                crate::fsx::Drive { root: PathBuf::from(r"C:\"), fixed: true, label: "System".into(), total: 476 * go, free: 182 * go },
                crate::fsx::Drive { root: PathBuf::from(r"D:\"), fixed: true, label: "Data".into(), total: 931 * go, free: 604 * go },
            ];
            app.draw(ui);
            app.apply_actions();
        });
        seq.textes.clear();
        o.shapes.iter().for_each(|c| textes_peints(&c.shape, &mut seq.textes));
        let prims = ctx.tessellate(o.shapes, o.pixels_per_point);
        app.hab.composer(&ctx, &mut buf, w, h);
        let px: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut buf[..]);
        renderer.render(&mut BufferMutRef::new(px, w, h), &prims, &o.textures_delta, o.pixels_per_point);
        o.textures_delta.clear();
        n += 1;
        if debut.is_some() {
            if buf != dernier {
                brut.write_all(bytemuck::cast_slice(&buf[..])).unwrap();
                images.push(seq.t);
                dernier.clone_from(&buf);
            }
            pire = pire.max(t_image.elapsed().as_millis());
        }
        if fini || lancement.elapsed().as_secs() > 60 {
            break;
        }
        // cadence : une image toutes les 33 ms (au plus tôt)
        std::thread::sleep((t_boucle + std::time::Duration::from_millis(33)).saturating_duration_since(std::time::Instant::now()));
    }
    drop(brut);
    let mut brut = std::fs::File::open(&brut_chemin).unwrap();
    brut.rewind().unwrap();
    let mut octets = vec![0u8; w * h * 4];
    let mut liste = Vec::new();
    for (i, t) in images.iter().enumerate() {
        brut.read_exact(&mut octets).unwrap();
        let v: &[u32] = bytemuck::cast_slice(&octets[..]);
        let rgba: Vec<u8> = v.iter().flat_map(|&v| [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]).collect();
        let f = format!("{i:04}.png");
        image::RgbaImage::from_raw(w as u32, h as u32, rgba).unwrap().save(dossier.join(&f)).unwrap();
        liste.push(serde_json::json!({"t": t, "f": f}));
    }
    drop(brut);
    let _ = std::fs::remove_file(&brut_chemin);
    let meta = serde_json::json!({"shot": plan, "size": [w, h], "end": seq.t, "frames": liste, "events": seq.journal, "notes": notes});
    std::fs::write(dossier.join("meta.json"), serde_json::to_string_pretty(&meta).unwrap()).unwrap();
    println!("SEQ {plan} : {} images uniques sur {n} rendues, pire image {pire} ms, étapes {:?}", images.len(), seq.faits);
}

/// Réglages communs des séquences : anglais, thème sombre, fond inventé, accès rapide inventé.
fn reglages_seq(racine: &Path, onglet: &Path) -> crate::app::Settings {
    let quick: Vec<_> = ["Desktop", "Documents", "Downloads", "Photos", "Projects", "Shared"].iter().map(|n| crate::places::QuickItem { name: (*n).into(), path: racine.join(n) }).collect();
    for q in &quick {
        std::fs::create_dir_all(&q.path).unwrap();
    }
    let mut apparence = socle::theme::Apparence::default();
    apparence.fond = Some(socle::theme::fond::Fond {
        source: socle::theme::fond::Source::Image { chemin: PathBuf::from(r"C:\Dev\suite\demo\fond.jpg") },
        flou: 0.12,
        voile: 0.08,
        verre: 0.4,
        ..Default::default()
    });
    apparence.accent = socle::theme::ModeAccent::Appli;
    apparence.taille_texte = 1.0;
    crate::app::Settings { langue: "en".into(), tabs: vec![onglet.to_path_buf()], dark: Some(true), preview: false, quick_custom: Some(quick), global_index: false, folder_sizes: false, apparence, ..Default::default() }
}

fn dossier_seq(p: &Path, minutes: u64) {
    std::fs::create_dir_all(p).unwrap();
    set_age(p, minutes);
}

fn fichier_seq(p: &Path, taille: usize, minutes: u64) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, vec![7u8; taille]).unwrap();
    set_age(p, minutes);
}

/// (sortie, racine inventée) : `CAPTURE_DIR`, `CAPTURE_ROOT` (vidée).
fn dossiers_seq() -> (PathBuf, PathBuf) {
    let racine = PathBuf::from(std::env::var("CAPTURE_ROOT").unwrap());
    let _ = std::fs::remove_dir_all(&racine);
    (PathBuf::from(std::env::var("CAPTURE_DIR").unwrap()), racine)
}

/// s03 : trois fichiers changent sur le disque, les lignes s'allument (vrai chemin : `notify`).
/// `CAPTURE_LANG=en CAPTURE_PPP=1.25 CAPTURE_ROOT=<dossier vide> CAPTURE_DIR=<sortie> cargo test --release seq_live -- --ignored --nocapture`
#[test]
#[ignore]
fn seq_live() {
    let (out, racine) = dossiers_seq();
    let dir = racine.join("Projects").join("weather-app");
    for (i, (nom, taille)) in [("src", 0), ("assets", 0), ("Cargo.toml", 640), ("Cargo.lock", 18_200), ("README.md", 2_300), ("LICENSE", 1_070), ("main.rs", 4_100), ("config.rs", 1_900), ("cities.json", 48_000), ("icons.svg", 12_400), ("notes.txt", 820), ("build.rs", 540), ("CHANGELOG.md", 3_300)].iter().enumerate() {
        if *taille == 0 {
            dossier_seq(&dir.join(nom), 60 * 24 * (3 + i as u64));
        } else {
            fichier_seq(&dir.join(nom), *taille, 60 * (5 + 31 * i as u64));
        }
    }
    let d = dir.clone();
    capture_seq(
        &out.join("s03-files-live"),
        "s03-files-live",
        "Real path: the test writes forecast.rs (t~600) and api.rs (t~1100) and rewrites README.md (t~1600) on disk; the app's own folder watcher (notify) lights the rows. Nothing is clicked. Highlight fades linearly over 8 s per row (captured to its end). Times are the app's real clock.",
        reglages_seq(&racine, &dir),
        (1600, 1000),
        |app| app.hab.avec_image() && app.tab().view.len() >= 13,
        move |_, s| {
            if s.une_fois("forecast.rs", Some(600)) {
                std::fs::write(d.join("forecast.rs"), vec![7u8; 3_400]).unwrap();
            }
            if s.une_fois("api.rs", Some(1100)) {
                std::fs::write(d.join("api.rs"), vec![7u8; 2_750]).unwrap();
            }
            if s.une_fois("README.md", Some(1600)) {
                std::fs::write(d.join("README.md"), vec![7u8; 2_460]).unwrap();
            }
            s.t >= 10_000
        },
    );
}

/// s04 : coffre ouvert par mot de passe, sélection ajoutée, coffre refermé, écran verrouillé.
/// Mêmes variables que `seq_live`.
#[test]
#[ignore]
fn seq_vault() {
    use crate::coffre::{self, Coffre, Note};
    let (out, racine) = dossiers_seq();
    let dir = racine.join("Documents");
    for (i, (nom, taille)) in [("Budget 2026.xlsx", 48_000), ("Holiday plan.md", 900), ("Lease agreement.pdf", 910_000), ("Meeting notes.pdf", 380_000), ("passport-scan.pdf", 1_240_000), ("Q3 report.docx", 210_000), ("Resume - Alex.docx", 64_000), ("tax-2025.pdf", 702_000)].iter().enumerate() {
        fichier_seq(&dir.join(nom), *taille, 60 * (7 + 53 * i as u64));
    }
    dossier_seq(&dir.join("Contracts"), 60 * 24 * 19);
    let chemin = racine.join("Private.vault");
    let mdp = "maple-river-42"; // inventé, pour ce coffre de démonstration seulement
    {
        let mut c = Coffre::creer(&chemin, mdp).unwrap();
        c.contenu.notes.push(Note { titre: "Home insurance".into(), texte: "Policy: HX-204-118\nHelpline: 555 0142\nRenewal: March".into() });
        c.enregistrer().unwrap();
    }
    let choisis = [dir.join("passport-scan.pdf"), dir.join("tax-2025.pdf")];
    capture_seq(
        &out.join("s04-files-vault"),
        "s04-files-vault",
        "Real vault code on an invented vault file (created by the test with an invented password, one invented note). The vault is a centred dialog inside the main window. Unlock = real Argon2id + XChaCha20-Poly1305 (spinner while it runs). 'Add selection (2 files)' really copies the two selected invented files into the vault. 'Lock vault' closes the dialog and shows the toast 'Vault locked'; the 'Vault locked' screen with the password field appears when the sidebar entry is clicked again (4th click). The sidebar shield is accent-coloured when locked and amber when unlocked. Windows Hello is not enabled on this vault (no system prompt).",
        reglages_seq(&racine, &dir),
        (1600, 1000),
        |app| app.hab.avec_image() && app.tab().view.len() >= 9,
        move |app, s| {
            if s.une_fois("prepare", Some(0)) {
                coffre::fermer();
                app.coffre.chemin = chemin.clone();
                *app.tabs[0].selected = choisis.iter().cloned().collect();
                app.tabs[0].cursor = Some(choisis[1].clone());
            }
            if s.une_fois("survol-coffre", Some(350)) {
                s.survol(s.centre("Vault"));
            }
            if s.une_fois("clic-coffre", s.apres("survol-coffre", 150)) {
                s.clic(s.centre("Vault"), "Vault (sidebar)");
            }
            let tape = s.taper("mdp", s.apres("clic-coffre", 800), 90, mdp);
            if tape {
                s.une_fois("mdp-fini", Some(0));
            }
            // (Entrée ne valide pas ce champ quand Windows Hello n'est pas activé : il reprend le
            // focus avant le test `lost_focus` ; on clique donc « Ouvrir », comme un utilisateur)
            if s.une_fois("survol-ouvrir", s.apres("mdp-fini", 250)) {
                s.survol(s.centre("Open"));
            }
            if s.une_fois("clic-ouvrir", s.apres("survol-ouvrir", 150)) {
                s.clic(s.centre("Open"), "Open");
            }
            if coffre::est_ouvert() {
                s.une_fois("ouvert", Some(0));
            }
            if s.une_fois("survol-ajouter", s.apres("ouvert", 750)) {
                s.survol(s.centre("Add selection (2 files)"));
            }
            if s.une_fois("clic-ajouter", s.apres("survol-ajouter", 150)) {
                s.clic(s.centre("Add selection (2 files)"), "Add selection (2 files)");
            }
            if coffre::ouvert().as_ref().is_some_and(|o| o.coffre.contenu.fichiers.len() == 2) {
                s.une_fois("ajoutes", Some(0));
            }
            if s.une_fois("survol-fermer", s.apres("ajoutes", 1000)) {
                s.survol(s.centre("Lock vault"));
            }
            if s.une_fois("clic-fermer", s.apres("survol-fermer", 150)) {
                s.clic(s.centre("Lock vault"), "Lock vault");
            }
            if s.une_fois("survol-coffre-2", s.apres("clic-fermer", 750)) {
                s.survol(s.centre("Vault"));
            }
            if s.une_fois("clic-coffre-2", s.apres("survol-coffre-2", 150)) {
                s.clic(s.centre("Vault"), "Vault (sidebar)");
            }
            s.apres("clic-coffre-2", 1500).is_some_and(|f| s.t >= f)
        },
    );
    coffre::fermer();
}

/// s05 : dossier synchronisé, trois fichiers arrivent puis se terminent un par un. État de synchro
/// factice (comme `capture_synchro`) : Syncthing n'est jamais lancé, aucun réseau.
#[test]
#[ignore]
fn seq_sync() {
    use crate::synchro::{Device, Folder, Snapshot};
    let (out, racine) = dossiers_seq();
    let dir = racine.join("Shared").join("Studio-project");
    for (i, (nom, taille)) in [("brief.docx", 84_000), ("budget.xlsx", 52_000), ("contacts.csv", 6_400), ("logo.svg", 18_000), ("moodboard.png", 2_300_000), ("notes.md", 1_900), ("planning.pdf", 410_000), ("storyboard.pdf", 3_800_000)].iter().enumerate() {
        fichier_seq(&dir.join(nom), *taille, 60 * (9 + 47 * i as u64));
    }
    let neufs: [(&str, usize); 3] = [("shot-01.jpg", 4_200_000), ("shot-02.jpg", 2_600_000), ("voiceover.wav", 1_800_000)];
    let mut s = reglages_seq(&racine, &dir);
    s.sync = true;
    let d = dir.clone();
    let etat = move |restants: &[(&str, usize)]| Snapshot {
        my_id: "AAAAAAA".into(),
        my_name: "Desk-PC".into(),
        devices: vec![Device { id: "LAPTOP1-X".into(), name: "Laptop".into(), connected: true }, Device { id: "STUDIO1-X".into(), name: "Studio-PC".into(), connected: true }],
        folders: vec![Folder {
            id: "f".into(),
            label: "Studio-project".into(),
            path: d.clone(),
            devices: vec!["LAPTOP1-X".into(), "STUDIO1-X".into()],
            state: if restants.is_empty() { "idle".into() } else { "syncing".into() },
            need_files: restants.len() as u64,
            need_bytes: restants.iter().map(|r| r.1 as u64).sum(),
            busy: restants.iter().map(|r| r.0.to_string()).collect(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let d = dir.clone();
    capture_seq(
        &out.join("s05-files-sync"),
        "s05-files-sync",
        "Sync state is FAKED (no Syncthing, no network): the test sets the same Snapshot the Syncthing poller would produce. The three files are really written to the sandbox folder at t~500 (so the app's watcher also lights the rows 'created', fading over 8 s). The sidebar counter is a SIZE, not a file count (real wording): 'Syncing… · 8.2 MB left' style, then 'Up to date · 2 PCs connected'. Badges: amber refresh arrows = syncing, green check = synced. Nothing is clicked.",
        s,
        (1600, 1000),
        |app| app.hab.avec_image() && app.tab().view.len() >= 8,
        move |app, s| {
            if s.une_fois("prepare", Some(0)) {
                app.sync.snap = Some(etat(&[]));
            }
            if s.une_fois("arrivee", Some(500)) {
                for (nom, taille) in neufs {
                    std::fs::write(d.join(nom), vec![7u8; taille]).unwrap();
                }
                app.sync.snap = Some(etat(&neufs));
            }
            if s.une_fois("fini-1", Some(1300)) {
                app.sync.snap = Some(etat(&neufs[1..]));
            }
            if s.une_fois("fini-2", Some(1800)) {
                app.sync.snap = Some(etat(&neufs[2..]));
            }
            if s.une_fois("fini-3", Some(2300)) {
                app.sync.snap = Some(etat(&[]));
            }
            s.t >= 9400
        },
    );
}

/// s06 : Ctrl+K, « phone », Entrée → fenêtre « Recevoir depuis le téléphone » ; un fichier arrive.
/// Le lien écoute sur 127.0.0.1 seulement (mode test) ; l'adresse affichée est inventée.
/// La page servie au téléphone est enregistrée dans `phone-page.html` (pour la capture côté téléphone).
#[test]
#[ignore]
fn seq_phone() {
    use std::io::{Read, Write};
    let (out, racine) = dossiers_seq();
    let dir = racine.join("Photos");
    for (i, (nom, taille)) in [("beach-01.jpg", 3_100_000), ("beach-02.jpg", 2_800_000), ("birthday.jpg", 2_200_000), ("garden.png", 4_600_000), ("hike-panorama.jpg", 6_900_000), ("kitchen-plan.png", 880_000), ("sunset.jpg", 1_900_000)].iter().enumerate() {
        fichier_seq(&dir.join(nom), *taille, 60 * (11 + 71 * i as u64));
    }
    dossier_seq(&dir.join("Trip 2026"), 60 * 24 * 40);
    let sortie = out.join("s06-files-phone");
    let (sortie2, d) = (sortie.clone(), dir.clone());
    capture_seq(
        &sortie,
        "s06-files-phone",
        "Real palette and real phone window (receive mode). The link server is real but bound to 127.0.0.1 only (app test mode); the displayed address and the QR code use the invented 192.168.1.20 (same port and token). 'photo.jpg received' comes from a real upload to that loopback server made by the test (same request the phone page sends); the file lands in the open sandbox folder, so its row also lights up behind the dialog. phone-page.html is the page that server really served.",
        reglages_seq(&racine, &dir),
        (1600, 1000),
        |app| app.hab.avec_image() && app.tab().view.len() >= 8,
        move |app, s| {
            if s.une_fois("ctrl-k", Some(450)) {
                s.touche(egui::Key::K, egui::Modifiers { ctrl: true, command: true, ..Default::default() }, "Ctrl+K");
            }
            let tape = s.taper("saisie", s.apres("ctrl-k", 450), 95, "phone");
            if tape {
                s.une_fois("saisie-finie", Some(0));
            }
            if s.une_fois("entree", s.apres("saisie-finie", 450)) {
                s.touche(egui::Key::Enter, egui::Modifiers::NONE, "Enter");
            }
            if let Some(url) = app.telephone.as_mut().and_then(|t| t.url_mut()) {
                if s.une_fois("fenetre", Some(0)) {
                    let vraie = url.clone();
                    *url = vraie.replace("127.0.0.1", "192.168.1.20");
                    let page = sortie2.join("phone-page.html");
                    // « le téléphone » : la page, puis 1,7 s plus tard l'envoi d'une photo (boucle locale)
                    std::thread::spawn(move || {
                        let hote = vraie.trim_start_matches("http://").split('/').next().unwrap().to_string();
                        let jeton = vraie.trim_end_matches('/').rsplit('/').next().unwrap().to_string();
                        let requete = |tete: String, corps: &[u8]| {
                            let mut c = std::net::TcpStream::connect(&hote).unwrap();
                            c.write_all(tete.as_bytes()).unwrap();
                            c.write_all(corps).unwrap();
                            let mut tout = Vec::new();
                            let _ = c.read_to_end(&mut tout);
                            tout
                        };
                        let r = requete(format!("GET /{jeton}/ HTTP/1.1\r\nHost: {hote}\r\nConnection: close\r\n\r\n"), b"");
                        let i = r.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                        std::fs::write(page, &r[i + 4..]).unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(1700));
                        let photo = vec![7u8; 2_400_000];
                        requete(format!("POST /{jeton}/r?n=photo.jpg HTTP/1.1\r\nHost: {hote}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", photo.len()), &photo);
                    });
                }
            }
            if d.join("photo.jpg").exists() {
                s.une_fois("recu", Some(0));
            }
            s.apres("recu", 3000).is_some_and(|f| s.t >= f)
        },
    );
}

/// s15 : Apparence ouverte par la roue dentée, image déposée sur la fenêtre → nouveau fond.
/// `CAPTURE_FOND=<image>` (défaut : C:\Dev\copper-media\assets\night-forest.jpg).
#[test]
#[ignore]
fn seq_appearance() {
    let (out, racine) = dossiers_seq();
    let dir = racine.join("Documents");
    for (i, (nom, taille)) in [("Budget 2026.xlsx", 48_000), ("Holiday plan.md", 900), ("Lease agreement.pdf", 910_000), ("Meeting notes.pdf", 380_000), ("Q3 report.docx", 210_000), ("Resume - Alex.docx", 64_000), ("Trip photos.zip", 18_400_000), ("Workshop slides.pptx", 5_200_000)].iter().enumerate() {
        fichier_seq(&dir.join(nom), *taille, 60 * (7 + 53 * i as u64));
    }
    dossier_seq(&dir.join("Contracts"), 60 * 24 * 19);
    dossier_seq(&dir.join("Taxes"), 60 * 24 * 90);
    let image = PathBuf::from(std::env::var("CAPTURE_FOND").unwrap_or_else(|_| r"C:\Dev\copper-media\assets\night-forest.jpg".into()));
    assert!(image.is_file());
    let lire = |nom: &str, defaut: f32| std::env::var(nom).ok().and_then(|v| v.parse().ok()).unwrap_or(defaut);
    // réglages qu'un utilisateur fait dans ce panneau pour que l'image se voie sous le verre
    let (flou_verre, verre) = (lire("CAPTURE_FLOU_VERRE", 0.2), lire("CAPTURE_VERRE", 0.35));
    let roue = egui::pos2(1161.6, 82.4); // roue dentée « Apparence » de la barre d'outils (1600 × 1000 à 1,25)
    capture_seq(
        &out.join("s15-files-appearance"),
        "s15-files-appearance",
        "Real Appearance panel (gear button, tooltip 'Appearance'). The panel has NO 'choose an image' button and no file dialog: a user types/pastes a path in the field or drops an image on the window while the panel is open. The shot uses the drop: the test feeds egui the same hovered_files / dropped_files a real drag from another app produces ('drag' and 'drop' events; the overlay reads 'Drop to set as background'). The background then really loads and the whole window re-skins (no fade: the app switches in one frame). Then the 'Glass blur' and 'Glass tint' sliders are dragged with real pointer events ('drag' events: from, to, dur) so the picture reads through the panels, and the panel is closed with its X.",
        reglages_seq(&racine, &dir),
        (1600, 1000),
        |app| app.hab.avec_image() && app.tab().view.len() >= 10,
        move |app, s| {
            let milieu = egui::pos2(640.0, 430.0);
            if s.une_fois("survol-roue", Some(400)) {
                s.survol(roue);
            }
            if s.une_fois("clic-roue", s.apres("survol-roue", 150)) {
                s.clic(roue, "Appearance (gear)");
            }
            if s.une_fois("glisser", s.apres("clic-roue", 1100)) {
                assert!(app.apparence_ouverte, "la roue dentée n'est pas sous le clic");
                s.glisser(milieu, &image);
            }
            if s.une_fois("deposer", s.apres("glisser", 800)) {
                s.deposer(milieu);
            }
            // curseurs « Glass blur » puis « Glass tint » : tirés comme à la souris (poignée = valeur affichée)
            let curseur = |s: &Seq, libelle: &str, vers: f32| {
                let y = s.centre(libelle).y;
                let lu = s.textes.iter().find(|(t, r)| t.ends_with(" %") && (r.center().y - y).abs() < 8.0).and_then(|(t, _)| t.trim_end_matches(" %").parse::<f32>().ok()).unwrap();
                let x = |v: f32| 147.5 + v * 305.6;
                (egui::pos2(x(lu / 100.0), y), egui::pos2(x(vers), y))
            };
            if s.une_fois("flou-verre", s.apres("deposer", 1100)) {
                let (de, a) = curseur(s, "Glass blur", flou_verre);
                s.tirer(de, a, 700, "Glass blur slider");
            }
            if s.une_fois("teinte-verre", s.apres("flou-verre", 1200)) {
                let (de, a) = curseur(s, "Glass tint", verre);
                s.tirer(de, a, 700, "Glass tint slider");
            }
            if s.une_fois("survol-croix", s.apres("teinte-verre", 1500)) {
                let f = app.ctx.memory(|m| m.area_rect(egui::Id::new("apparence"))).unwrap();
                let titre = s.textes("Appearance").into_iter().find(|r| f.contains(r.center())).unwrap();
                let croix = egui::pos2(f.right() - 18.5, titre.center().y);
                s.survol(croix);
                s.faits.insert("croix-x", croix.x as u64);
                s.faits.insert("croix-y", croix.y as u64);
            }
            if s.une_fois("clic-croix", s.apres("survol-croix", 150)) {
                s.clic(egui::pos2(s.faits["croix-x"] as f32 + 0.5, s.faits["croix-y"] as f32 + 0.5), "Close (X of the Appearance panel)");
            }
            if s.une_fois("sortie", s.apres("clic-croix", 400)) {
                s.sortir();
            }
            s.apres("clic-croix", 2400).is_some_and(|f| s.t >= f)
        },
    );
}

/// Une image de l'appli sans fenêtre, avec des événements egui (jamais d'entrée simulée au
/// niveau du système, règle n° 0).
fn image_avec(ctx: &egui::Context, app: &mut crate::app::App, events: Vec<egui::Event>) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), focused: true, events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        app.tick();
        app.handle_keys();
        app.draw(ui);
        app.apply_actions();
    });
    out.textures_delta.clear();
}

fn touche(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// Entrée dans le champ du mot de passe ouvre le coffre (et crée un coffre neuf), sans clic.
#[test]
fn coffre_entree_valide_le_mot_de_passe() {
    use crate::coffre;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let _verrou = crate::coffre::TEST_OUVERT.lock().unwrap_or_else(|e| e.into_inner());
    let d = tmpdir("coffre-entree");
    let chemin = d.join("essai.coffre");
    let mdp = "cheval correct pile agrafe";
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    let attendre = |app: &mut crate::app::App, fini: &dyn Fn(&crate::app::App) -> bool| {
        let t0 = std::time::Instant::now();
        while !fini(app) && t0.elapsed().as_secs() < 30 {
            image_avec(&ctx, app, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    // 1. création : les deux champs, Entrée dans le second
    coffre::fermer();
    app.coffre_montrer(Some(chemin.clone()));
    attendre(&mut app, &|a| a.coffre.au_repos());
    for (i, id) in ["coffre.mdp", "coffre.mdp2"].iter().enumerate() {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new(*id)));
        image_avec(&ctx, &mut app, vec![]);
        let mut ev = vec![egui::Event::Text(mdp.into())];
        if i == 1 {
            ev.push(touche(egui::Key::Enter, true));
        }
        image_avec(&ctx, &mut app, ev);
        image_avec(&ctx, &mut app, vec![touche(egui::Key::Enter, false)]);
    }
    attendre(&mut app, &|_| coffre::est_ouvert());
    assert!(coffre::est_ouvert() && chemin.exists(), "Entrée crée le coffre");
    // 2. déverrouillage : le champ a le focus tout seul, on tape puis Entrée
    coffre::fermer();
    app.coffre_montrer(Some(chemin.clone()));
    attendre(&mut app, &|a| a.coffre.au_repos());
    image_avec(&ctx, &mut app, vec![]);
    image_avec(&ctx, &mut app, vec![egui::Event::Text(mdp.into()), touche(egui::Key::Enter, true)]);
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Enter, false)]);
    attendre(&mut app, &|_| coffre::est_ouvert());
    assert!(coffre::est_ouvert(), "Entrée ouvre le coffre");
    coffre::fermer();
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Place d'un élément dessiné dans cette image, pour les tests de mise en page.
pub fn noter(ui: &egui::Ui, nom: &'static str, r: egui::Rect) {
    ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")).push((nom, r)));
}

/// Règle d'ouverture : extension → appli, avec et sans le réglage « Viewer ».
#[test]
fn ouverture_tableau_des_extensions() {
    use crate::viewer::{Destination::*, destination};
    let table = [
        ("html htm xhtml xht shtml mht mhtml", Navigateur, Navigateur),
        ("png jpg jpeg jfif webp gif bmp ico tif tiff heic heif avif svg psd tga dds exr jxl dng cr2 nef arw", Viewer, Windows),
        ("pdf docx", Viewer, Windows),
        ("mp3 wav m4a aac flac wma ogg mp4 mov m4v mkv avi wmv webm", Viewer, Windows),
        ("txt md log csv json toml yaml yml ini cfg xml css js ts tsx jsx rs py c h cpp hpp cs java go sh ps1 bat sql lua gd kt swift php rb srt vtt", Viewer, Windows),
        // .url : c'est Windows qui suit l'adresse, dans le navigateur
        ("url website lnk exe msi zip rar 7z doc xls xlsx ppt pptx odt epub blend godot tscn torrent iso ttf dll inconnu", Windows, Windows),
        ("", Windows, Windows),
    ];
    for (exts, avec, sans) in table {
        for e in exts.split(' ') {
            assert_eq!(destination(e, true), avec, ".{e} avec Viewer");
            assert_eq!(destination(e, false), sans, ".{e} sans Viewer");
        }
    }
    // tout ce qui se convertit avec Viewer, il sait aussi l'ouvrir (sauf les types de Godot, à leur appli)
    for e in ["png", "pdf", "docx", "mp3", "mp4", "html", "md"] {
        assert!(!crate::viewer::targets(e).is_empty() && crate::viewer::handles(e), ".{e}");
    }
}

/// Navigateur par défaut lu dans Windows (lecture seule, rien n'est lancé) : jamais Files ni Viewer.
#[test]
fn ouverture_navigateur_par_defaut() {
    if let Some(exe) = crate::winx::default_browser() {
        println!("navigateur : {}", exe.display());
        let nom = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(nom.ends_with(".exe") && !["files.exe", "viewer.exe"].contains(&nom.as_str()), "{nom}");
    }
}

/// Chaque chemin d'ouverture suit la même règle. Rien n'est lancé : `App::lancer` enregistre.
#[test]
fn ouverture_par_tous_les_chemins() {
    use crate::app::Action;
    use crate::viewer::Lancement::*;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("ouverture");
    for n in ["page.HTML", "note.md", "photo.heic", "livre.xlsx", "site.url"] {
        std::fs::write(d.join(n), b"x").unwrap();
    }
    let p = |n: &str| d.join(n);
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, preview: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    app.viewer = Some(PathBuf::from(r"C:\faux\Viewer.exe"));
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 5);
    let faire = |app: &mut crate::app::App, a: Action| {
        app.actions.push(a);
        app.apply_actions();
        std::mem::take(&mut app.lances)
    };
    // « Ouvrir » : double-clic, menu, recherche, récents, carte, aperçu et vue Dev passent par là
    assert_eq!(faire(&mut app, Action::Open(p("page.HTML"))), [Navigateur(p("page.HTML"))]);
    assert_eq!(faire(&mut app, Action::Open(p("note.md"))), [Viewer(vec![p("note.md")])]);
    assert_eq!(faire(&mut app, Action::Open(p("photo.heic"))), [Viewer(vec![p("photo.heic")])]);
    assert_eq!(faire(&mut app, Action::Open(p("livre.xlsx"))), [Windows(p("livre.xlsx"))]);
    assert_eq!(faire(&mut app, Action::Open(p("site.url"))), [Windows(p("site.url"))]);
    // barre d'adresse : le chemin d'un fichier suit la même règle
    assert_eq!(faire(&mut app, Action::Navigate(p("page.HTML"))), [Navigateur(p("page.HTML"))]);
    // « Ouvrir avec… » : la boîte de Windows ; « Ouvrir avec Viewer » : Viewer, même pour une page web
    assert_eq!(faire(&mut app, Action::OpenWith(p("note.md"))), [OuvrirAvec(p("note.md"))]);
    assert_eq!(faire(&mut app, Action::OpenInViewer(vec![p("page.HTML"), p("livre.xlsx"), d.clone()])), [Viewer(vec![p("page.HTML")])]);
    // touche Entrée sur la sélection
    faire(&mut app, Action::SelectOnly(p("page.HTML")));
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Enter, true)]);
    assert_eq!(std::mem::take(&mut app.lances), [Navigateur(p("page.HTML"))]);
    // double-clic dans la liste (événements egui, pas la vraie souris)
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Enter, false)]);
    let rang = app.tab().view_index_of(&p("note.md")).unwrap();
    ctx.data_mut(|d| d.remove::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")));
    image_avec(&ctx, &mut app, vec![]);
    let lignes: Vec<egui::Rect> = places(&ctx, "ligne");
    let pos = lignes[rang].left_center() + egui::vec2(60.0, 0.0);
    let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    image_avec(&ctx, &mut app, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false, true, false] {
        image_avec(&ctx, &mut app, vec![clic(pressed)]);
    }
    assert_eq!(std::mem::take(&mut app.lances), [Viewer(vec![p("note.md")])], "double-clic");
    // réglage « Viewer » décoché : Windows, mais toujours le navigateur pour le web
    app.s.use_viewer = false;
    assert_eq!(faire(&mut app, Action::Open(p("note.md"))), [Windows(p("note.md"))]);
    assert_eq!(faire(&mut app, Action::Open(p("page.HTML"))), [Navigateur(p("page.HTML"))]);
    // pas de boucle : un fichier *reçu* (de Windows, de Viewer) est montré, jamais rouvert
    app.inbox_tx.send(p("page.HTML").to_string_lossy().into_owned()).unwrap();
    tourner(&ctx, &mut app, |a| a.tab().revealed.is_some());
    tourner(&ctx, &mut app, |_| true);
    assert!(app.lances.is_empty(), "un fichier reçu n'est jamais relancé : {:?}", app.lances);
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

fn places(ctx: &egui::Context, nom: &str) -> Vec<egui::Rect> {
    let v: Vec<(&'static str, egui::Rect)> = ctx.data(|d| d.get_temp(egui::Id::new("test.places"))).unwrap_or_default();
    v.into_iter().filter(|x| x.0 == nom).map(|x| x.1).collect()
}

/// Fil d'Ariane aligné, et rien ne se superpose dans la barre, de la plus petite fenêtre à une
/// grande, à 100 % et 130 %, avec un nom de dossier très long.
#[test]
fn barre_sans_superposition() {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let base = tmpdir("barre");
    let long = base.join("Un dossier au nom vraiment très long pour vérifier que la barre le coupe proprement");
    std::fs::create_dir_all(&long).unwrap();
    for texte in [1.0f32, 1.3] {
        for dossier in [PathBuf::from(r"C:\"), PathBuf::from(r"C:\Windows"), base.clone(), long.clone()] {
            for filtre in ["", "abc"] {
                let ctx = egui::Context::default();
                let mut s = crate::app::Settings { tabs: vec![dossier.clone()], global_index: false, folder_sizes: false, ..Default::default() };
                s.apparence.taille_texte = texte;
                let mut app = crate::app::App::new(&ctx, s);
                app.tabs[0].filter = filtre.into();
                for w in [crate::MIN_W, 700.0, 760.0, 860.0, 1000.0, 1280.0, 1900.0] {
                    for n in 0..3 {
                        ctx.data_mut(|d| d.remove::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")));
                        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 600.0))), time: Some(f64::from(w) + f64::from(n)), ..Default::default() };
                        let mut out = ctx.run_ui(raw, |ui| {
                            app.tick();
                            app.draw(ui);
                        });
                        out.textures_delta.clear();
                    }
                    let cas = format!("{} à {w} px, texte {texte}, filtre « {filtre} »", dossier.display());
                    let (adresse, courant) = (places(&ctx, "adresse"), places(&ctx, "courant"));
                    let boutons = places(&ctx, "filtre");
                    let (a, f) = (adresse[0], boutons[0]);
                    assert!(a.right() <= f.left() + 0.5, "adresse {a:?} sous le filtre {f:?} : {cas}");
                    assert!(f.right() <= w - 14.0 - 40.0 && f.left() > a.left(), "filtre hors de la barre {f:?} : {cas}");
                    let Some(c) = courant.first() else {
                        assert!(!filtre.is_empty(), "dossier courant absent : {cas}");
                        continue;
                    };
                    assert!(c.right() <= a.right() + 0.5 && c.left() >= a.left() && c.width() >= 24.0, "pastille {c:?} hors de {a:?} : {cas}");
                    for r in places(&ctx, "parent") {
                        assert!((r.center().y - c.center().y).abs() < 0.6, "alignement {r:?} / {c:?} : {cas}");
                        assert!(r.right() <= c.left(), "parent sur la pastille : {cas}");
                    }
                    let nav = places(&ctx, "nav")[0];
                    assert!((nav.center().y - c.center().y).abs() < 1.1, "boutons {nav:?} / pastille {c:?} : {cas}");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Captures à plusieurs largeurs, texte à 100 % et 130 % : liste, grille, double volet, Dev,
/// filtre ouvert, message long. `CAPTURE_DIR=… cargo test capture_largeurs -- --ignored`
#[test]
#[ignore]
fn capture_largeurs() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let base = tmpdir("largeurs");
    let d = base.join("Un dossier au nom vraiment très long pour vérifier la barre");
    std::fs::create_dir_all(d.join("Sous-dossier au nom lui aussi beaucoup trop long pour une colonne étroite")).unwrap();
    for n in ["page.html", "note.md", "Rapport annuel très détaillé de la société imaginaire, version finale corrigée.pdf", "photo.jpg"] {
        std::fs::write(d.join(n), vec![b'x'; 12_345]).unwrap();
    }
    git_t(&d, &["init", "-q"]);
    for texte in [1.0f32, 1.3] {
        for (vue, w, h) in [("liste", 640, 480), ("liste", 800, 600), ("liste", 1000, 650), ("liste", 1280, 700), ("grille", 640, 480), ("dev", 1280, 700), ("dev", 800, 800), ("adresse", 1000, 600), ("court", 1280, 700), ("double", 640, 480), ("double", 1000, 600), ("dev", 640, 480), ("dev", 1000, 600), ("filtre", 640, 480), ("menu", 640, 480), ("apparence", 640, 480)] {
            let mut s = crate::app::Settings { tabs: vec![d.clone(), base.clone()], dark: Some(true), grid: vue == "grille", dev: vue == "dev", global_index: false, folder_sizes: false, ..Default::default() };
            s.apparence.taille_texte = texte;
            s.apparence.fond = Some(socle::theme::fond::Fond { source: socle::theme::fond::Source::Uni, ..Default::default() });
            if vue == "court" {
                s.tabs = vec![PathBuf::from(r"C:\Windows\Fonts")];
            }
            let d2 = d.clone();
            capture_png(&outdir.join(format!("{vue}-{w}-{}.png", (texte * 100.0) as u32)), s, w, h, move |app, n| {
                if n == 3 {
                    app.actions.push(crate::app::Action::SelectOnly(d2.join("note.md")));
                    if vue == "double" {
                        app.split_other = Some(1);
                    }
                    if vue == "adresse" {
                        app.tabs[0].address = Some(d2.display().to_string());
                        app.toast(socle::tr!("{label} : {erreurs}", label = "Copie", erreurs = "un message vraiment très long ".repeat(12)), true);
                    }
                    if vue == "filtre" {
                        app.ctx.memory_mut(|m| m.request_focus(egui::Id::new("search")));
                    }
                    if vue == "apparence" {
                        app.apparence_ouverte = true;
                    }
                }
                if vue == "menu" && n >= 4 {
                    let b = places(&app.ctx, "plus").last().copied().unwrap().center();
                    let clic = |pressed| egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                    *CAPTURE_EVENTS.lock().unwrap() = match n { 4 => vec![egui::Event::PointerMoved(b), clic(true)], 5 => vec![clic(false)], _ => vec![] };
                }
            }, |a| !a.tab().loading);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Photos en double, une vidéo, un fichier à deux noms (lien physique) et un dossier de sauvegarde.
fn jeu_doublons(nom: &str) -> PathBuf {
    let d = tmpdir(nom);
    let photo = |g: u8| {
        let mut b = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(640, 420, |x, y| image::Rgb([(x / 3) as u8, (y / 2) as u8 ^ g, 120 + g])).write_to(&mut b, image::ImageFormat::Png).unwrap();
        b.into_inner()
    };
    let ecrire = |rel: &str, b: &[u8], minutes: u64| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b).unwrap();
        set_age(&p, minutes);
    };
    for (i, n) in ["plage", "montagne", "anniversaire"].iter().enumerate() {
        let b = photo(i as u8 * 40);
        ecrire(&format!(r"Photos\2026\{n}.png"), &b, 60 * 24 * (30 + i as u64));
        ecrire(&format!(r"Sauvegarde du vieux PC\Images\{n}.png"), &b, 60 * 24 * 400);
        if i == 0 {
            ecrire(r"Bureau\une photo de plage avec un nom vraiment très long pour vérifier la coupe (copie).png", &b, 90);
        }
    }
    let film: Vec<u8> = (0..9_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    ecrire(r"Vidéos\film de vacances.mp4", &film, 5000);
    ecrire(r"Téléchargements\film de vacances.mp4", &film, 200);
    ecrire(r"Documents\contrat.txt", &vec![b'c'; 40_000], 300);
    ecrire(r"Documents\contrat (1).txt", &vec![b'c'; 40_000], 200);
    std::fs::hard_link(d.join(r"Documents\contrat.txt"), d.join(r"Documents\contrat-lien.txt")).unwrap();
    d
}

#[test]
fn doublons_vue_complete() {
    use crate::app::{Action, Confirm};
    use crate::doublons::Garder;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = jeu_doublons("doublons-vue");
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 6);
    app.actions.push(Action::Doublons(d.clone()));
    tourner(&ctx, &mut app, |a| a.doublons.as_ref().is_some_and(|x| x.finie() && x.groupes.len() == 5));
    assert!(app.doublons_visibles());
    // Suppr et Ctrl+A ne touchent pas la liste cachée
    app.actions.push(Action::SelectOnly(d.join("Photos")));
    image_avec(&ctx, &mut app, vec![]);
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Delete, true)]);
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Delete, false)]);
    assert!(app.progress.is_none() && d.join("Photos").exists());
    // « ouvrir l'emplacement » : dossier ouvert, fichier montré, résultats gardés
    let film = d.join(r"Vidéos\film de vacances.mp4");
    app.actions.push(Action::ShowInFolder(film.clone()));
    tourner(&ctx, &mut app, |a| a.tab().selected.contains(&film) && !a.tab().loading);
    assert!(!app.doublons_visibles() && app.tab().path == d.join("Vidéos"));
    let v = app.doublons.as_mut().unwrap();
    assert_eq!(v.groupes.len(), 5);
    // fichiers partis à la Corbeille : leur groupe disparaît ; les autres restent
    v.visible = true;
    v.groupes.iter_mut().for_each(|g| g.garder(&Garder::Ancien));
    let partis: Vec<PathBuf> = v.groupes.iter().flat_map(|g| &g.fichiers).filter(|f| f.coche && f.nom().ends_with(".mp4")).map(|f| f.chemin()).collect();
    assert_eq!(partis.len(), 1);
    v.retirer(&partis.iter().collect());
    assert_eq!(v.groupes.len(), 4);
    image_avec(&ctx, &mut app, vec![]);
    // rien ne part sans confirmation, et Échap ferme la vue
    assert!(app.confirm.is_none());
    app.confirm = Some(Confirm::Doublons { lots: vec![], n: 1, octets: 5 });
    image_avec(&ctx, &mut app, vec![]);
    app.confirm = None;
    image_avec(&ctx, &mut app, vec![touche(egui::Key::Escape, true)]);
    assert!(!app.doublons_visibles());
    assert!(film.exists() && d.join(r"Téléchargements\film de vacances.mp4").exists());
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Captures de la vue « Doublons ». `CAPTURE_DIR=… CAPTURE_LANG=en cargo test capture_doublons -- --ignored`
#[test]
#[ignore]
fn capture_doublons() {
    use crate::app::{Action, Confirm};
    use crate::doublons::Garder;
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = jeu_doublons("Mes fichiers");
    for (vue, w, h, texte) in [("resultats", 1280, 720, 1.0f32), ("choisis", 1280, 720, 1.3), ("confirmer", 1000, 640, 1.0), ("etroit", 640, 480, 1.0), ("etroit", 640, 480, 1.3), ("carte", 1000, 640, 1.0), ("vide", 1000, 640, 1.0)] {
        let mut s = crate::app::Settings { tabs: vec![d.clone()], dark: Some(vue != "choisis"), space_map: vue == "carte", global_index: false, ..Default::default() };
        s.apparence.taille_texte = texte;
        s.apparence.fond = Some(socle::theme::fond::Fond { source: socle::theme::fond::Source::Uni, ..Default::default() });
        let cible = if vue == "vide" { d.join("Vidéos") } else { d.clone() };
        capture_png(&outdir.join(format!("doublons-{vue}-{w}-{}.png", (texte * 100.0) as u32)), s, w, h, move |app, n| {
            if n == 2 && vue != "carte" {
                app.actions.push(Action::Doublons(cible.clone()));
            }
            let Some(x) = app.doublons.as_mut().filter(|x| x.finie()) else { return };
            if vue != "resultats" && x.groupes.iter().all(|g| g.coches() == 0) {
                x.groupes.iter_mut().for_each(|g| g.garder(&Garder::Ancien));
                x.retirer(&Default::default());
            }
            if x.focus.is_none() {
                x.focus = x.groupes.iter().flat_map(|g| &g.fichiers).find(|f| f.nom().starts_with("plage")).and_then(|f| crate::fsx::Entry::stat(&f.chemin()));
            }
            if vue == "confirmer" && app.confirm.is_none() {
                app.confirm = Some(Confirm::Doublons { lots: vec![], n: 6, octets: 9_400_000 });
            }
        }, |a| vue == "carte" || a.doublons.as_ref().is_some_and(|x| x.finie()));
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Centre du premier texte affiché égal à `t`.
fn centre_texte(formes: &[egui::epaint::ClippedShape], t: &str) -> Option<egui::Pos2> {
    fn chercher(s: &egui::Shape, t: &str) -> Option<egui::Pos2> {
        match s {
            egui::Shape::Text(x) if x.galley.text() == t => Some(x.visual_bounding_rect().center()),
            egui::Shape::Vec(v) => v.iter().find_map(|s| chercher(s, t)),
            _ => None,
        }
    }
    formes.iter().find_map(|f| chercher(&f.shape, t))
}

/// Menus (fichier, dossier, fond, barre latérale, « … ») : aucune zone de défilement, en entier
/// dans une fenêtre normale, et même taille dans une petite fenêtre, sous-menu ouvert ou non.
#[test]
fn menus_taille_fixe_sans_defilement() {
    use egui::containers::scroll_area::State;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("menus");
    std::fs::create_dir(d.join("dossier")).unwrap();
    std::fs::write(d.join("note.md"), b"x").unwrap();
    for texte in [1.0f32, 1.3] {
        // (nom du menu, sous-menu à ouvrir) → taille vue dans la première fenêtre
        let mut tailles: std::collections::HashMap<&str, egui::Vec2> = Default::default();
        for h in [1000.0f32, crate::MIN_H] {
            for (menu, sous) in [("fichier", "Couleur"), ("dossier", "Couleur"), ("plus", ""), ("fond", ""), ("cote", "Couleur")] {
                let ctx = egui::Context::default();
                let mut s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, preview: false, ..Default::default() };
                s.apparence.taille_texte = texte;
                let mut app = crate::app::App::new(&ctx, s);
                app.viewer = Some(PathBuf::from(r"C:\faux\Viewer.exe"));
                tourner(&ctx, &mut app, |a| a.tab().view.len() == 2);
                let ecran = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, h));
                let t = std::cell::Cell::new(100.0);
                let mut image = |ev: Vec<egui::Event>| {
                    t.set(t.get() + 0.2);
                    ctx.data_mut(|d| d.remove::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")));
                    let mut o = ctx.run_ui(egui::RawInput { screen_rect: Some(ecran), focused: true, time: Some(t.get()), events: ev, ..Default::default() }, |ui| {
                        app.tick();
                        app.draw(ui);
                        app.apply_actions();
                    });
                    o.textures_delta.clear();
                    (o.shapes, ctx.data(|d| d.count::<State>()))
                };
                for _ in 0..4 {
                    image(vec![]);
                }
                let (formes, defilements) = image(vec![]);
                let cible = match menu {
                    "fichier" => centre_texte(&formes, "note.md").unwrap(),
                    "dossier" => centre_texte(&formes, "dossier").unwrap(),
                    "plus" => places(&ctx, "plus")[0].center(),
                    "fond" => egui::pos2(700.0, h - 80.0),
                    _ => centre_texte(&formes, "Téléchargements").unwrap(),
                };
                let button = if menu == "plus" { egui::PointerButton::Primary } else { egui::PointerButton::Secondary };
                let clic = |pressed| egui::Event::PointerButton { pos: cible, button, pressed, modifiers: egui::Modifiers::NONE };
                image(vec![egui::Event::PointerMoved(cible)]);
                image(vec![clic(true)]);
                image(vec![clic(false)]);
                for _ in 0..3 {
                    image(vec![]);
                }
                let (formes, n) = image(vec![]);
                let cas = format!("menu {menu}, fenêtre de {h}, texte {texte}");
                assert!(egui::Popup::is_any_open(&ctx), "{cas} : pas ouvert");
                assert_eq!(n, defilements, "{cas} : zone de défilement");
                let rect = |ctx: &egui::Context| places(ctx, "menu").first().copied();
                if let Some(avant) = rect(&ctx) {
                    let vu = *tailles.entry(menu).or_insert(avant.size());
                    assert!((vu - avant.size()).length() < 0.6, "{cas} : {vu:?} puis {:?}", avant.size());
                    assert!(avant.top() >= 0.0, "{cas} : le haut sort de la fenêtre");
                    assert!(h < 900.0 || avant.bottom() <= h, "{cas} : {avant:?} ne tient pas");
                }
                // sous-menu : rien ne bouge
                if let Some(c) = centre_texte(&formes, sous).filter(|c| ecran.contains(*c)) {
                    let avant = rect(&ctx);
                    image(vec![egui::Event::PointerMoved(c)]);
                    for _ in 0..6 {
                        image(vec![]);
                    }
                    let (formes, n) = image(vec![]);
                    assert_eq!(n, defilements, "{cas} : défilement dans le sous-menu");
                    assert_eq!(rect(&ctx), avant, "{cas} : le menu a bougé");
                    assert!(centre_texte(&formes, "Aucune").is_some() || h < 900.0, "{cas} : sous-menu pas ouvert");
                } else {
                    assert!(sous.is_empty() || h < 900.0, "{cas} : « {sous} » introuvable");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

fn fausse_version() -> socle::update::Release {
    socle::update::Release { version: "9.9.9".into(), tag: "v9.9.9".into(), url: String::new(), page: "https://github.com/Desarrh/files/releases/tag/v9.9.9".into(), notes: String::new(), sha256: String::new() }
}

fn raison() -> socle::update::Erreur {
    socle::update::Erreur::DossierProtege(r"C:\Program Files\Un dossier\Files".into())
}

/// Mise à jour : le bouton est toujours visible, l'avancement aussi ; un échec reste affiché en
/// entier, avec sa raison et deux sorties.
#[test]
fn maj_jamais_silencieuse() {
    use crate::app::Action;
    use socle::update::{Etape, Etat};
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("maj");
    std::fs::write(d.join("a.txt"), b"x").unwrap();
    for texte in [1.0f32, 1.3] {
        for dev in [false, true] {
            let ctx = egui::Context::default();
            let mut s = crate::app::Settings { tabs: vec![d.clone()], dev, global_index: false, folder_sizes: false, ..Default::default() };
            s.apparence.taille_texte = texte;
            let mut app = crate::app::App::new(&ctx, s);
            tourner(&ctx, &mut app, |a| a.tab().view.len() == 1);
            app.maj.montrer(Some(fausse_version()), Etat::Repos, false);
            // le pire cas : sélection et long message dans la barre du bas
            app.actions.push(Action::SelectOnly(d.join("a.txt")));
            app.toast("un très long message ".repeat(20), true);
            let image = |app: &mut crate::app::App| {
                let mut formes = Vec::new();
                for _ in 0..3 {
                    ctx.data_mut(|d| d.remove::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")));
                    let mut o = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::MIN_W, crate::MIN_H))), ..Default::default() }, |ui| {
                        app.tick();
                        app.draw(ui);
                        app.apply_actions();
                    });
                    o.textures_delta.clear();
                    formes = o.shapes;
                }
                formes
            };
            let dedans = |r: egui::Rect| r.left() >= 200.0 && r.right() <= crate::MIN_W && r.bottom() <= crate::MIN_H && r.top() > 100.0;
            image(&mut app);
            let b = places(&ctx, "installer")[0];
            assert!(dedans(b) && b.width() > 40.0 && b.height() > 16.0, "pastille {b:?}, texte {texte}");
            assert!(places(&ctx, "maj").is_empty(), "au repos, le bandeau ne prend aucune place");
            // clic : l'avancement apparaît
            // (en mode test, le socle ne télécharge rien)
            app.maj.montrer(Some(fausse_version()), Etat::EnCours { etape: Etape::Telechargement, part: 0.42 }, false);
            let formes = image(&mut app);
            assert!(dedans(places(&ctx, "maj")[0]) && centre_texte(&formes, "42 %").is_some(), "avancement dans le bandeau et la pastille");
            // échec : le message reste, bien après les 5 s d'un message passager
            app.maj.montrer(Some(fausse_version()), Etat::Echec(raison()), false);
            let raison = raison().to_string();
            for _ in 0..3 {
                let formes = image(&mut app);
                let r = places(&ctx, "maj")[0];
                assert!(dedans(r), "bandeau {r:?}, texte {texte}");
                for t in [raison.as_str(), "Réessayer", "Télécharger à la main"] {
                    assert!(centre_texte(&formes, t).is_some_and(|c| r.contains(c)), "« {t} » absent, texte {texte}");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Captures des menus et du bandeau de mise à jour. `CAPTURE_DIR=… cargo test capture_menus -- --ignored`
#[test]
#[ignore]
fn capture_menus() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = tmpdir("captures");
    std::fs::create_dir(d.join("Photos")).unwrap();
    std::fs::write(d.join("note.md"), b"x").unwrap();
    for (vue, w, h, texte) in [("fichier", 1280usize, 800usize, 1.0f32), ("fichier", 640, 480, 1.0), ("plus", 1280, 800, 1.0), ("plus", 640, 480, 1.0), ("fichier", 1280, 800, 1.3), ("encours", 640, 480, 1.0), ("echec", 640, 480, 1.0), ("echec", 640, 480, 1.3), ("echec", 1280, 800, 1.0), ("dispo", 640, 480, 1.3)] {
        let mut s = crate::app::Settings { tabs: vec![d.clone()], dark: Some(true), global_index: false, ..Default::default() };
        s.apparence.taille_texte = texte;
        s.apparence.fond = Some(socle::theme::fond::Fond { source: socle::theme::fond::Source::Uni, ..Default::default() });
        capture_png(&outdir.join(format!("{vue}-{w}-{}.png", (texte * 100.0) as u32)), s, w, h, move |app, n| {
            if n == 3 && ["encours", "echec", "dispo"].contains(&vue) {
                use socle::update::{Etape, Etat};
                let etat = match vue {
                    "encours" => Etat::EnCours { etape: Etape::Telechargement, part: 0.42 },
                    "echec" => Etat::Echec(raison()),
                    _ => Etat::Repos,
                };
                app.maj.montrer(Some(fausse_version()), etat, false);
            }
            let c = match vue {
                "fichier" => places(&app.ctx, "ligne").last().map(|r| r.left_center() + egui::vec2(70.0, 0.0)),
                "plus" => places(&app.ctx, "plus").last().map(|r| r.center()),
                _ => None,
            };
            let Some(pos) = c.filter(|_| n >= 4) else { return };
            let button = if vue == "plus" { egui::PointerButton::Primary } else { egui::PointerButton::Secondary };
            let clic = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
            *CAPTURE_EVENTS.lock().unwrap() = match n { 4 => vec![egui::Event::PointerMoved(pos)], 5 => vec![clic(true)], 6 => vec![clic(false)], _ => vec![] };
        }, |a| !a.tab().loading);
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Fond « Windows » net (le vrai fond d'écran, lecture seule) dans toutes les vues, clair et sombre,
/// et les autres fonds. `CAPTURE_DIR=… cargo test capture_fond_net -- --ignored`
#[test]
#[ignore]
fn capture_fond_net() {
    use crate::app::Action;
    use socle::theme::fond::{Fond, Source};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned()));
    let d = jeu_doublons("Mes fichiers");
    let vues = [("liste", 60), ("grille", 60), ("carte", 60), ("doublons", 60), ("dev", 60), ("double", 60), ("menu", 60), ("liste2", 1700)];
    for sombre in [true, false] {
        for (vue, x) in vues {
            if vue == "dev" {
                git_t(&d, &["init", "-q"]);
            }
            for (nom, source) in [("windows", Source::FondWindows), ("uni", Source::Uni), ("image", Source::Image { chemin: r"C:\Dev\suite\demo\fond.jpg".into() }), ("dossier", Source::Dossier { chemin: r"C:\Dev\suite\demo".into(), minutes: 30 })] {
                if nom != "windows" && vue != "liste" {
                    continue;
                }
                let mut s = crate::app::Settings { tabs: vec![d.join("Photos").join("2026"), d.clone(), d.join("Documents")], dark: Some(sombre), grid: vue == "grille", space_map: vue == "carte", dev: vue == "dev", global_index: false, ..Default::default() };
                if vue != "grille" && vue != "liste" && vue != "liste2" {
                    s.active = 1;
                }
                s.apparence.fond = Some(Fond { source, ..Default::default() });
                let (d, debut) = (d.clone(), std::time::Instant::now());
                capture_png(&outdir.join(format!("{vue}-{nom}-{}.png", if sombre { "sombre" } else { "clair" })), s, 1280, 760, move |app, n| {
                    app.hab.set_origine(Some((x, 120)));
                    if n == 2 {
                        match vue {
                            "doublons" => app.actions.push(Action::Doublons(d.clone())),
                            "double" => app.split_other = Some(0),
                            "liste" | "liste2" | "grille" => app.actions.push(Action::SelectOnly(d.join(r"Photos\2026\plage.png"))),
                            _ => {}
                        }
                    }
                    if vue == "menu" && (5..8).contains(&n) {
                        let pos = places(&app.ctx, "ligne")[2].left_center() + egui::vec2(80.0, 0.0);
                        let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
                        *CAPTURE_EVENTS.lock().unwrap() = match n { 5 => vec![egui::Event::PointerMoved(pos)], 6 => vec![clic(true)], _ => vec![clic(false)] };
                    }
                }, move |a| debut.elapsed().as_secs_f32() > 2.5 && (nom == "uni" || a.hab.avec_image()) && a.sizes.pending_count() == 0 && a.doublons.as_ref().is_none_or(|x| x.finie()) && (vue != "dev" || a.repo.as_ref().is_some_and(|r| !r.changes.is_empty())));
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Ancien choix « Mises à jour automatiques » repris une fois, puis plus jamais écrit.
#[test]
fn maj_ancien_reglage_repris() {
    let mut s: crate::app::Settings = serde_json::from_str(r#"{"auto_update": false, "last_update_check": 12}"#).unwrap();
    assert_eq!(s.auto_update, Some(false));
    s.maj.auto = s.auto_update.take().unwrap();
    let j = serde_json::to_string(&s).unwrap();
    assert!(!j.contains("auto_update"));
    assert!(!serde_json::from_str::<crate::app::Settings>(&j).unwrap().maj.auto);
}

/// Une copie demandée retient la fermeture jusqu'à sa fin ; ensuite Files se ferme.
#[test]
fn maj_attend_la_copie_en_cours() {
    use socle::update::Etat;
    let d = tmpdir("maj-copie");
    std::fs::write(d.join("a.txt"), b"x").unwrap();
    let ctx = egui::Context::default();
    let mut app = crate::app::App::new(&ctx, crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..Default::default() });
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 1);
    let o = crate::occupe::Occupe::nouveau();
    app.maj.montrer(Some(fausse_version()), Etat::Terminee, false);
    app.tick();
    assert!(!app.quitter, "copie en cours");
    drop(o);
    // (d'autres tests copient en même temps : on attend qu'ils aient fini)
    let t = std::time::Instant::now();
    while !app.quitter && t.elapsed().as_secs() < 60 {
        app.tick();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(app.quitter);
    let _ = std::fs::remove_dir_all(d);
}

/// Vraie mise à jour, dans un dossier à part : cet exe de test, copié sous le nom de Files, se
/// remplace par la version publiée. `ESSAI_MAJ=<dossier vide> cargo test maj_reelle -- --ignored`
#[test]
#[ignore]
fn maj_reelle() {
    let d = PathBuf::from(std::env::var("ESSAI_MAJ").expect("ESSAI_MAJ"));
    std::fs::create_dir_all(&d).unwrap();
    let exe = d.join("Files.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let o = crate::winx::hidden_cmd(&exe).args(["tests::maj_reelle_dans_la_copie", "--exact", "--ignored", "--nocapture"]).env("ESSAI_MAJ_COPIE", "1").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    println!("{}", String::from_utf8_lossy(&o.stdout));
}

#[test]
#[ignore]
fn maj_reelle_dans_la_copie() {
    if std::env::var_os("ESSAI_MAJ_COPIE").is_none() {
        return; // (seulement depuis `maj_reelle` : il remplace l'exe qui tourne)
    }
    let u = socle::update::Updater { current: "0.0.1", ..crate::app::UPDATER };
    let r = u.check().unwrap().expect("une version publiée");
    let exe = u.install(&r, &|_| {}).unwrap();
    println!("installée : {} dans {}", r.tag, exe.display());
}

/// Toutes les vues au réglage d'apparence par défaut, clair et sombre, sur un fond clair et un fond
/// chargé (bureau imposé, jamais le vrai), puis teinte à 0, mode fixe, bloc et pastille.
/// `CAPTURE_DIR=… FOND_CLAIR=… FOND_CHARGE=… cargo test capture_070 -- --ignored`
#[test]
#[ignore]
fn capture_070() {
    use crate::app::Action;
    use socle::theme::bureau::{Ajustement, Bureau, EcranBureau, RectI, imposer};
    use socle::theme::fond::{Fond, Source};
    use socle::update::Etat;
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    let d = jeu_doublons("Mes fichiers");
    git_t(&d, &["init", "-q"]);
    std::fs::write(d.join("notes.md"), "# Vacances\n\nRéserver le gîte\n").unwrap();
    for (nom_fond, image) in [("clair", std::env::var("FOND_CLAIR").unwrap()), ("charge", std::env::var("FOND_CHARGE").unwrap())] {
        imposer(Some(Bureau { ecrans: vec![EcranBureau { rect: RectI::new(0, 0, 2560, 1440), image: Some(image.into()) }], mode: Ajustement::Remplir, couleur: 0 }));
        for sombre in [true, false] {
            for vue in ["liste", "grille", "carte", "doublons", "dev", "double", "menu", "coffre", "teinte0", "fixe", "dispo", "ajour"] {
                let mut s = crate::app::Settings { tabs: vec![d.join("Photos").join("2026"), d.clone(), d.join("Documents")], dark: Some(sombre), grid: vue == "grille", space_map: vue == "carte", dev: vue == "dev", global_index: false, ..Default::default() };
                s.active = usize::from(!["liste", "grille"].contains(&vue));
                s.apparence.fond = Some(Fond { source: Source::FondWindows, exact: vue == "teinte0", verre: if vue == "teinte0" { 0.0 } else { Fond::default().verre }, ..Default::default() });
                s.apparence.vitre.fixe = vue == "fixe";
                let (d, debut) = (d.clone(), std::time::Instant::now());
                capture_png(&outdir.join(format!("{vue}-fond-{nom_fond}-{}.png", if sombre { "sombre" } else { "clair" })), s, 1280, 760, move |app, n| {
                    app.hab.set_dossier_cache("FilesTest");
                    app.hab.set_origine(Some((500, 260)));
                    if n == 2 {
                        match vue {
                            "doublons" => app.actions.push(Action::Doublons(d.clone())),
                            "double" => app.split_other = Some(0),
                            "coffre" => {
                                let p = d.join("Essai.coffre");
                                let _ = std::fs::remove_file(&p);
                                let mut c = crate::coffre::Coffre::creer(&p, "factice").unwrap();
                                c.contenu.notes.push(crate::coffre::Note { titre: "Box Internet".into(), texte: "identifiant : exemple\nmot de passe : Factice-1234!".into() });
                                app.coffre_montrer(Some(p));
                                crate::coffre::installer(c);
                            }
                            "liste" | "grille" => app.actions.push(Action::SelectOnly(d.join(r"Photos\2026\plage.png"))),
                            "dispo" | "ajour" => {
                                app.maj.montrer((vue == "dispo").then(fausse_version), Etat::Repos, vue == "dispo");
                                app.maj.reglages.derniere = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 7200;
                                app.apparence_ouverte = true;
                            }
                            _ => {}
                        }
                    }
                    if vue == "menu" && (5..8).contains(&n) {
                        let pos = places(&app.ctx, "ligne")[2].left_center() + egui::vec2(80.0, 0.0);
                        let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
                        *CAPTURE_EVENTS.lock().unwrap() = match n { 5 => vec![egui::Event::PointerMoved(pos)], 6 => vec![clic(true)], _ => vec![clic(false)] };
                    }
                }, move |a| debut.elapsed().as_secs_f32() > 2.5 && a.hab.avec_image() && a.sizes.pending_count() == 0 && a.doublons.as_ref().is_none_or(|x| x.finie()) && (vue != "dev" || a.repo.as_ref().is_some_and(|r| !r.changes.is_empty())));
                crate::coffre::fermer();
            }
        }
    }
    imposer(None);
    let _ = std::fs::remove_dir_all(d);
}

/// Un lien d'envoi qui marche fait refuser la fermeture demandée par Copper ; fini, elle est acceptée.
#[test]
fn lien_actif_retient_copper() {
    // (processus à part : les copies des autres tests compteraient aussi comme du travail en cours)
    let o = crate::winx::hidden_cmd(std::env::current_exe().unwrap()).args(["tests::lien_actif_retient_copper_seul", "--exact", "--ignored"]).output().unwrap();
    let sortie = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success() && sortie.contains("1 passed"), "{sortie}");
}

#[test]
#[ignore]
fn lien_actif_retient_copper_seul() {
    use crate::partage::{Share, demander_arret, retenir, save};
    let d = tmpdir("lien-copper");
    let fichier = d.join("photo.png");
    std::fs::write(&fichier, b"x").unwrap();
    let (maintenant, jour) = (chrono::Utc::now().timestamp(), 24 * 3600);
    let lien = |cree: i64, fin: Option<i64>, p: &Path| Share { token: "a".repeat(64), paths: vec![p.to_path_buf()], created: cree, expires: fin, ..Default::default() };
    let mut occupe = None;
    let mut essai = |liens: &[Share], tunnel: bool| {
        save(&d, liens).unwrap();
        retenir(&d, tunnel, &mut occupe);
        occupe.is_some()
    };
    let actif = lien(maintenant - jour, Some(maintenant + jour), &fichier);
    assert!(essai(std::slice::from_ref(&actif), true));
    assert!(!demander_arret(), "lien actif : fermeture refusée");
    assert!(essai(&[lien(maintenant - jour, None, &fichier)], true), "sans limite, récent");
    // ce qui ne marche plus, ou est oublié, ne retient rien
    assert!(!essai(&[lien(maintenant - 31 * jour, None, &fichier)], true), "sans limite, oublié");
    assert!(!essai(&[lien(maintenant, Some(maintenant + jour), &d.join("parti.png"))], true), "fichier disparu");
    assert!(!essai(std::slice::from_ref(&actif), false), "pas d'adresse publique");
    assert!(essai(&[actif], true) && !demander_arret());
    // expiré sans que personne n'ait rien enregistré, puis arrêté à la main
    assert!(!lien(maintenant - jour, Some(maintenant - 1), &fichier).retient());
    assert!(!essai(&[], true));
    assert!(demander_arret(), "lien fini : fermeture acceptée");
    let _ = std::fs::remove_dir_all(d);
}

const ESSAI_072: &str = r"C:\Dev\maquettes\socle-072";

/// Réglages éloignés du thème d'essai : fonds de vue, accent, coins, taille du texte et densité à soi.
fn apparence_autre() -> socle::theme::Apparence {
    use socle::theme::fond::{Fond, Source};
    let mut a = socle::theme::Apparence { theme: Some(socle::theme::ModeTheme::Clair), accent: socle::theme::ModeAccent::Perso(0xB03060), arrondi: Some(4), taille_texte: 1.15, densite: socle::theme::perso::Densite::Compacte, ..Default::default() };
    a.vues.insert("bureau".into(), Fond { source: Source::Uni, ..Default::default() });
    a.vues.insert("dev".into(), Fond { source: Source::Uni, verre: 0.9, ..Default::default() });
    a
}

/// Trajet complet du thème : image mise en fond dans la vue Bureau, partagée et exportée, puis
/// importée ou adoptée par un Files réglé autrement, dans les deux vues et après redémarrage.
#[test]
fn theme_partage_exporte_importe() {
    use crate::app::{Action, App, Settings};
    use socle::theme::fond::{Fond, Source};
    let d = tmpdir("theme");
    let image = d.join("mon fond.png");
    image::RgbImage::from_fn(320, 200, |x, y| image::Rgb([20 + (x / 8) as u8, 150 + (y / 4) as u8, 190])).save(&image).unwrap();
    let ouvrir = |ctx: &egui::Context, socle: &str, s: Settings| {
        let mut app = App::new(ctx, Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..s });
        std::fs::create_dir_all(d.join(socle)).unwrap();
        app.hab.set_dossier_socle(d.join(socle));
        app
    };
    // ce que l'on voit : couleurs, coins, fond, police, taille du texte et densité
    let aspect = |a: &App| (*a.hab.palette(), a.pal, a.hab.arrondi(), a.hab.fond_affiche(), a.hab.apparence.police.clone(), a.hab.apparence.taille_texte, a.hab.densite());
    let pret = |a: &App| a.hab.calques().is_some_and(|c| c.chemin.is_some());

    // (le fond n'est préparé, et l'accent tiré de l'image, qu'au rendu)
    let tourner = |ctx: &egui::Context, app: &mut App, fini: &dyn Fn(&App) -> bool| {
        let (mut buf, t0) = (vec![0u32; 640 * 480], std::time::Instant::now());
        loop {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                app.tick();
                app.draw(ui);
                app.apply_actions();
            });
            out.textures_delta.clear();
            app.hab.composer(ctx, &mut buf, 640, 480);
            if fini(app) {
                return;
            }
            assert!(t0.elapsed().as_secs() < 30, "trop long");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    // l'utilisateur : un fond propre à la vue Bureau, un autre à la vue Dev
    let ctx = egui::Context::default();
    let mut envoi = socle::theme::Apparence { theme: Some(socle::theme::ModeTheme::Sombre), police: Some("Arial".into()), ..Default::default() };
    for (vue, verre) in [("bureau", 0.5), ("dev", 0.9)] {
        envoi.vues.insert(vue.into(), Fond { source: Source::Uni, verre, exact: true, ..Default::default() });
    }
    let mut a = ouvrir(&ctx, "Socle", Settings { apparence: envoi, ..Default::default() });
    tourner(&ctx, &mut a, &|a| !a.tab().loading);
    a.actions.push(Action::SetBackground(image.clone()));
    tourner(&ctx, &mut a, &pret);
    tourner(&ctx, &mut a, &|_| true);
    assert_eq!(a.hab.apparence.vues["bureau"].source, Source::Image { chemin: image.clone() }, "le fond est bien celui de la vue");
    let vu = aspect(&a);
    a.hab.partager_theme().unwrap();
    let exporte = a.hab.exporter_theme("Le mien").unwrap();

    // relecture des deux fichiers
    let json = |p: &Path| serde_json::from_slice::<serde_json::Value>(&std::fs::read(p).unwrap()).unwrap();
    let accent = { let c = vu.0.accent; (u64::from(c.r()) << 16) | (u64::from(c.g()) << 8) | u64::from(c.b()) };
    let (partage, fichier) = (json(&d.join(r"Socle\theme-partage.json")), json(&exporte));
    for t in [&partage["theme"], &fichier] {
        assert_eq!(t["fond"]["source"]["type"], "image", "{t}");
        assert_eq!(t["fond"]["verre"], 0.5);
        assert_eq!(t["aspect"]["accent_image"][1], accent, "accent tiré de l'image");
        assert_eq!(t["police"], "Arial");
    }
    assert_eq!(partage["theme"]["fond"]["source"]["chemin"], image.to_string_lossy().as_ref());
    assert!(fichier["image"]["base64"].as_str().unwrap().len() > 100, "image jointe au fichier");

    // un autre Files, réglé autrement : import du fichier, puis adoption du thème partagé
    std::fs::rename(&image, d.join("déplacée.png")).unwrap(); // (le fichier exporté se suffit)
    for import in [true, false] {
        if !import {
            std::fs::rename(d.join("déplacée.png"), &image).unwrap();
        }
        let ctx = egui::Context::default();
        let mut b = ouvrir(&ctx, if import { "Socle ailleurs" } else { "Socle" }, Settings { apparence: apparence_autre(), dev: !import, ..Default::default() });
        if import {
            tourner(&ctx, &mut b, &|a| !a.tab().loading);
            assert_ne!(aspect(&b).0, vu.0);
            b.hab.importer_theme(&ctx, &exporte).unwrap();
        }
        // adopté dès la 1re image
        tourner(&ctx, &mut b, &|_| true);
        assert!(b.hab.sombre() && b.hab.apparence.vues.is_empty(), "thème et fonds de vue remplacés");
        let reglages = serde_json::to_string(b.settings_for_save()).unwrap();
        // les deux vues, puis après un redémarrage
        for redemarre in [false, true] {
            let ctx = if redemarre { egui::Context::default() } else { ctx.clone() };
            if redemarre {
                b = ouvrir(&ctx, "Socle vide", serde_json::from_str(&reglages).unwrap());
            }
            for dev in [false, true] {
                b.s.dev = dev;
                tourner(&ctx, &mut b, &pret);
                tourner(&ctx, &mut b, &|_| true);
                let mut r = aspect(&b);
                let Source::Image { chemin } = &r.3.source else { panic!("pas d'image : {:?}", r.3) };
                assert!(chemin.is_file() && (!import || chemin.starts_with(d.join("Socle ailleurs"))), "{}", chemin.display());
                r.3.source = vu.3.source.clone();
                assert_eq!(r, vu, "import {import}, redémarré {redemarre}, dev {dev}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Avant et après réception du thème d'essai commun, 1280 × 760.
/// `CAPTURE_DIR=… cargo test capture_072 -- --ignored`
#[test]
#[ignore]
fn capture_072() {
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    let d = jeu_doublons("Vacances");
    std::fs::write(d.join("liste de courses.txt"), "pain, lait").unwrap();
    for (etape, dev) in [("avant", false), ("apres", false), ("apres-import", false), ("apres-dev", true)] {
        let socle = tmpdir(&format!("socle-{etape}"));
        std::fs::create_dir_all(socle.join("themes")).unwrap();
        if etape != "avant" && etape != "apres-import" {
            std::fs::copy(Path::new(ESSAI_072).join(r"Socle\theme-partage.json"), socle.join("theme-partage.json")).unwrap();
        }
        std::fs::copy(Path::new(ESSAI_072).join(r"Socle\themes\Essai.json"), socle.join(r"themes\Essai.json")).unwrap();
        let s = crate::app::Settings { tabs: vec![d.join(r"Photos\2026"), d.clone()], apparence: apparence_autre(), dev, global_index: false, ..Default::default() };
        let (s2, d2, debut) = (socle.clone(), d.clone(), std::time::Instant::now());
        capture_png(&outdir.join(format!("files-{etape}.png")), s, 1280, 760, move |app, n| {
            match n {
                0 => app.hab.set_dossier_socle(s2.clone()),
                1 => app.hab.set_origine(Some((0, 0))),
                2 => app.actions.push(crate::app::Action::SelectOnly(d2.join(r"Photos\2026\plage.png"))),
                3 if etape == "apres-import" => println!("{}", app.hab.importer_theme(&app.ctx, &s2.join(r"themes\Essai.json")).unwrap()),
                _ => {}
            }
            if n == 20 && etape != "avant" {
                println!("{etape} : accent {:?}, coins {}, fond {:?}", app.hab.palette().accent, app.hab.arrondi(), app.hab.fond_affiche().source);
            }
        }, move |a| debut.elapsed().as_secs_f32() > 3.0 && (etape == "avant" || a.hab.avec_image()) && a.sizes.pending_count() == 0);
        let _ = std::fs::remove_dir_all(socle);
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Les tests n'écrivent rien dans les vrais dossiers de l'utilisateur.
#[test]
fn dossiers_de_test_temporaires() {
    let t = std::env::temp_dir();
    let nom = crate::app::app_name();
    for d in [socle::paths::config_dir(nom), socle::paths::cache_dir(nom), crate::partage::dir(), crate::synchro::dir(), socle::theme::perso::dossier_socle(), socle::crash::log_path(nom)] {
        assert!(d.starts_with(&t), "{}", d.display());
    }
}

/// Limite de l'API GitHub atteinte : ni sa réponse brute ni l'adresse IP n'arrivent à l'écran.
#[test]
fn limite_github_sans_adresse_ip() {
    let brut = r#"{"message":"API rate limit exceeded for 203.0.113.7. (But here's the good news: Authenticated requests get a higher rate limit.)","documentation_url":"https://docs.github.com/rest"}"#;
    for e in [crate::synchro::parse_release(brut.as_bytes()).unwrap_err(), crate::partage::parse_cloudflared_release(&serde_json::from_str(brut).unwrap()).unwrap_err()] {
        assert!(!e.contains("203.0.113.7") && !e.contains("rate limit"), "{e}");
    }
}

// ---------------------------------------------------------------------------------------------
// Dossiers dépliés, remarques sur un diff, arbres de travail (vague 3)
// ---------------------------------------------------------------------------------------------

/// Image suivante, zones notées remises à zéro.
fn image_neuve(ctx: &egui::Context, app: &mut crate::app::App, events: Vec<egui::Event>) {
    ctx.data_mut(|d| d.remove::<Vec<(&'static str, egui::Rect)>>(egui::Id::new("test.places")));
    image_avec(ctx, app, events);
}

fn clic_en(ctx: &egui::Context, app: &mut crate::app::App, pos: egui::Pos2, modifiers: egui::Modifiers) {
    let b = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    image_neuve(ctx, app, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(pos)]);
    image_neuve(ctx, app, vec![b(true)]);
    image_neuve(ctx, app, vec![b(false)]);
    image_neuve(ctx, app, vec![egui::Event::ModifiersChanged(Default::default())]);
}

#[test]
fn dossiers_deplies() {
    use egui::Key;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("deplier");
    for f in [r"a\a1\fond.txt", r"a\z.txt", r"b\b.txt", "c.txt"] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), b"x").unwrap();
    }
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    let vus = |app: &crate::app::App| {
        let t = app.tab();
        t.view.iter().map(|&i| format!("{}{}", ">".repeat(t.entries[i].niveau as usize), t.entries[i].name)).collect::<Vec<_>>()
    };
    let attendre = |app: &mut crate::app::App, v: &[&str]| {
        for _ in 0..300 {
            image_neuve(&ctx, app, vec![]);
            if vus(app) == v {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{:?} au lieu de {v:?}", vus(app));
    };
    attendre(&mut app, &["a", "b", "c.txt"]);
    // clic sur la flèche : déplie sans sélectionner
    let f = places(&ctx, "fleche");
    assert_eq!(f.len(), 2, "une flèche par dossier");
    clic_en(&ctx, &mut app, f[0].center(), Default::default());
    attendre(&mut app, &["a", ">a1", ">z.txt", "b", "c.txt"]);
    assert!(app.tab().selected.is_empty());
    assert_eq!(app.tab().propres().count(), 3, "l'en-tête ne compte que le dossier");
    // clavier : → déplie, → entre, ← remonte, ← replie
    app.apply(crate::app::Action::Select { path: d.join(r"a\a1"), ctrl: false, shift: false });
    let touche_ = |app: &mut crate::app::App, k| image_neuve(&ctx, app, vec![touche(k, true), touche(k, false)]);
    touche_(&mut app, Key::ArrowRight);
    attendre(&mut app, &["a", ">a1", ">>fond.txt", ">z.txt", "b", "c.txt"]);
    touche_(&mut app, Key::ArrowRight);
    assert_eq!(app.tab().cursor, Some(d.join(r"a\a1\fond.txt")));
    touche_(&mut app, Key::ArrowLeft);
    assert_eq!(app.tab().cursor, Some(d.join(r"a\a1")));
    // en direct, y compris en profondeur ; ce qui n'est pas déplié ne change rien
    std::fs::write(d.join(r"a\a1\neuf.txt"), b"x").unwrap();
    std::fs::write(d.join(r"b\cache.txt"), b"x").unwrap();
    attendre(&mut app, &["a", ">a1", ">>fond.txt", ">>neuf.txt", ">z.txt", "b", "c.txt"]);
    // notre surveillance n'empêche pas de renommer un dossier déplié
    std::fs::rename(d.join("a"), d.join("aa")).unwrap();
    attendre(&mut app, &["aa", "b", "c.txt"]);
    assert!(app.tab().deplies.is_empty());
    // filtre : liste plate, puis l'arborescence revient ; grille : pas d'arborescence
    app.apply(crate::app::Action::Deplier(d.join("b"), true));
    attendre(&mut app, &["aa", "b", ">b.txt", ">cache.txt", "c.txt"]);
    app.tab_mut().filter = "type:dossier".into();
    app.tab_mut().view_dirty = true;
    attendre(&mut app, &["aa", "b"]);
    app.tab_mut().filter.clear();
    app.tab_mut().view_dirty = true;
    attendre(&mut app, &["aa", "b", ">b.txt", ">cache.txt", "c.txt"]);
    app.s.grid = true;
    attendre(&mut app, &["aa", "b", "c.txt"]);
    app.s.grid = false;
    // actualiser garde les dossiers dépliés ; replier rend la sélection au dossier
    app.apply(crate::app::Action::Refresh);
    attendre(&mut app, &["aa", "b", ">b.txt", ">cache.txt", "c.txt"]);
    app.apply(crate::app::Action::Select { path: d.join(r"b\b.txt"), ctrl: false, shift: false });
    app.apply(crate::app::Action::Deplier(d.join("b"), false));
    assert_eq!(app.tab().selection(), [d.join("b")]);
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Dépôt inventé avec deux arbres de travail et des changements en cours.
fn depot_arbres(nom: &str) -> (PathBuf, PathBuf) {
    let base = tmpdir(nom).join("Dev").join("Projets");
    let d = base.join("boutique");
    std::fs::create_dir_all(d.join("src")).unwrap();
    git_t(&d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("src").join("panier.rs"), "pub struct Panier {\n    articles: Vec<Article>,\n}\n\nimpl Panier {\n    pub fn total(&self) -> f64 {\n        let mut t = 0.0;\n        for a in &self.articles {\n            t = t + a.prix;\n        }\n        t\n    }\n}\n").unwrap();
    std::fs::write(d.join("README.md"), "# Boutique\n").unwrap();
    git_t(&d, &["add", "-A"]);
    git_t(&d, &["commit", "-q", "-m", "init"]);
    git_t(&d, &["worktree", "add", "-q", "-b", "paiement", "../boutique-paiement"]);
    git_t(&d, &["worktree", "add", "-q", "-b", "recherche-rapide", "../boutique-recherche"]);
    for n in 0..3 {
        std::fs::write(base.join("boutique-paiement").join(format!("carte{n}.rs")), "x\n").unwrap();
    }
    (base, d)
}

#[test]
fn arbres_de_travail() {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let (base, d) = depot_arbres("arbres");
    let l = crate::git::arbres(&d);
    let v: Vec<(&str, Option<usize>)> = l.iter().map(|a| (a.branche.as_str(), a.changements)).collect();
    assert_eq!(v, [("main", Some(0)), ("paiement", Some(3)), ("recherche-rapide", Some(0))]);
    assert_eq!(l[1].path.file_name().unwrap(), "boutique-paiement");
    // dans l'appli : compte à jour quand un fichier change dans un autre arbre, sans sondage
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], dev: true, global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    let compte = |app: &crate::app::App| app.repo.as_ref().and_then(|r| r.arbres.as_ref()?.get(2)?.changements);
    let attendre = |app: &mut crate::app::App, n: usize| {
        let t = std::time::Instant::now();
        while compte(app) != Some(n) {
            assert!(t.elapsed().as_secs() < 20, "{:?}", app.repo.as_ref().map(|r| r.arbres.clone()));
            image_neuve(&ctx, app, vec![]);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    };
    attendre(&mut app, 0);
    for _ in 0..5 {
        image_neuve(&ctx, &mut app, vec![]);
    }
    std::fs::write(base.join("boutique-recherche").join("index.rs"), "x\n").unwrap();
    attendre(&mut app, 1);
    drop(app);
    let _ = std::fs::remove_dir_all(base);
}

/// Clic, glisser et Maj+clic sur un diff, puis la demande.
#[test]
fn remarques_a_la_souris() {
    use crate::app::Action;
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let (base, d) = depot_arbres("remarques");
    let f = d.join("src").join("panier.rs");
    let t = std::fs::read_to_string(&f).unwrap().replace("t = t + a.prix;", "t += a.prix;");
    std::fs::write(&f, t).unwrap();
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], dev: true, global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    let debut = std::time::Instant::now();
    while places(&ctx, "diff").len() < 8 {
        assert!(debut.elapsed().as_secs() < 20, "diff jamais affiché");
        image_neuve(&ctx, &mut app, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // @@, 6, 7, 8, -9, +9, 10, 11, 12
    let l = places(&ctx, "diff");
    let en = |i: usize| egui::pos2(l[i].left() + 120.0, l[i].center().y);
    clic_en(&ctx, &mut app, en(5), Default::default());
    assert_eq!(app.remarques.saisie.as_ref().unwrap().lieu(), "src/panier.rs:9");
    clic_en(&ctx, &mut app, en(6), egui::Modifiers::SHIFT);
    assert_eq!(app.remarques.saisie.as_ref().unwrap().lieu(), "src/panier.rs:9-10");
    // le texte déjà tapé survit à un changement de lignes
    app.remarques.saisie.as_mut().unwrap().texte = "Utilise sum()".into();
    let b = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let en = |app: &crate::app::App, i: usize| { let _ = app; let l = places(&ctx, "diff"); egui::pos2(l[i].left() + 120.0, l[i].center().y) };
    let (de, a) = (en(&app, 1), en(&app, 3));
    image_neuve(&ctx, &mut app, vec![egui::Event::PointerMoved(de)]);
    image_neuve(&ctx, &mut app, vec![b(de, true)]);
    for k in 1..=4 {
        let p = de + (a - de) * (k as f32 / 4.0);
        image_neuve(&ctx, &mut app, vec![egui::Event::PointerMoved(p)]);
    }
    image_neuve(&ctx, &mut app, vec![b(a, false)]);
    let s = app.remarques.saisie.clone().unwrap();
    assert_eq!((s.lieu().as_str(), s.texte.as_str()), ("src/panier.rs:6-8", "Utilise sum()"));
    app.remarques.valider();
    let demande = crate::commentaires::demande(&app.repo.as_ref().unwrap().root, &app.remarques.liste);
    assert!(demande.contains("« boutique »") && demande.contains("1. src/panier.rs:6-8\n```diff"), "{demande}");
    app.apply(Action::CopierDemande(demande.clone()));
    // la demande tient dans le lien ; une trop longue n'y va pas
    assert!(crate::winx::claude_url(&d, Some(&demande)).contains("&q=Voici%20mes"));
    assert!(!crate::winx::claude_url(&d, Some(&"x".repeat(3000))).contains("&q="));
    drop(app);
    let _ = std::fs::remove_dir_all(base);
}

/// Deux fenêtres : réglages communs fusionnés clé par clé, le reste propre à chacune ; succession
/// quand la première se ferme ; onglets et fenêtres au choix.
#[test]
fn plusieurs_fenetres() {
    use crate::app::{Action, App, AutreFenetre, Settings};
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let d = tmpdir("fenetres");
    for n in ["a", "b"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
    }
    let (c1, c2) = (egui::Context::default(), egui::Context::default());
    let mut un = App::new(&c1, Settings { tabs: vec![d.join("a")], global_index: false, folder_sizes: false, ..Default::default() });
    let mut deux = App::seconde(&c2, &un, AutreFenetre { tabs: vec![d.join("b")], grid: true, ..Default::default() });
    assert!(un.principale && !deux.principale && un.id != deux.id);
    assert!(deux.s.grid && !un.s.grid && !deux.s.folder_sizes, "vue propre, réglages communs");
    let serde_json::Value::Object(mut base) = serde_json::to_value(un.settings_for_save()).unwrap() else { unreachable!() };
    // laisse passer la seconde entre deux relevés des réglages
    let relever = |ctx: &egui::Context, a: &mut App| {
        std::thread::sleep(std::time::Duration::from_millis(1050));
        image_avec(ctx, a, vec![]);
    };
    relever(&c1, &mut un);
    let _ = un.changements(&mut base);
    // chacune change un réglage au même moment : les deux restent, des deux côtés
    un.s.show_hidden = true;
    deux.s.use_viewer = false;
    deux.s.dev = true;
    deux.s.apparence.theme = Some(socle::theme::ModeTheme::Clair);
    deux.hab.apparence = deux.s.apparence.clone();
    relever(&c1, &mut un);
    image_avec(&c2, &mut deux, vec![]);
    let n = un.changements(&mut base);
    deux.recevoir_reglages(&n, &un);
    // (la 2ᵉ avait déjà son propre changement en attente)
    deux.s.use_viewer = false;
    relever(&c2, &mut deux);
    let n = deux.changements(&mut base);
    assert!(n.iter().any(|k| k.0 == "use_viewer") && !n.iter().any(|k| k.0 == "dev" || k.0 == "tabs"), "{n:?}");
    un.recevoir_reglages(&n, &deux);
    assert!(un.s.show_hidden && deux.s.show_hidden && !un.s.use_viewer && !deux.s.use_viewer);
    assert!(!un.s.dev && deux.s.dev && un.tab().path == d.join("a"), "la vue et le dossier restent à chacune");
    assert_eq!(un.hab.apparence.theme, Some(socle::theme::ModeTheme::Clair), "thème suivi");
    // plus rien à dire : pas d'aller-retour sans fin
    relever(&c1, &mut un);
    assert!(un.changements(&mut base).is_empty());

    // deux actifs : Ctrl+N et « nouvelle fenêtre » ; un onglet sort de la fenêtre
    un.apply(Action::NewWindow(PathBuf::new()));
    un.apply(Action::NewTab(d.join("b")));
    un.apply(Action::DetacherOnglet(1));
    let v: Vec<PathBuf> = un.demandes_fenetres.drain(..).map(|f| f.dossier).collect();
    assert_eq!((v, un.tabs.len()), (vec![d.join("a"), d.join("b")], 1));
    image_neuve(&c1, &mut un, vec![]);
    assert_eq!(places(&c1, "onglet").len(), 1);
    // sans onglets : plus de barre, un « nouvel onglet » devient une fenêtre
    un.s.onglets = false;
    un.apply(Action::NewTab(d.join("b")));
    assert_eq!((un.tabs.len(), un.demandes_fenetres.len()), (1, 1));
    image_neuve(&c1, &mut un, vec![]);
    assert!(places(&c1, "onglet").is_empty());
    un.apply(Action::CloseTab(usize::MAX));
    assert!(un.fermer);
    // la première se ferme : la seconde enregistre à sa place
    deux.succeder(un);
    assert!(deux.principale);
    let _ = std::fs::remove_dir_all(d);
}

/// Captures de la vague 3. `CAPTURE_DIR=… FOND=<image> cargo test capture_vague3 -- --ignored`
#[test]
#[ignore]
fn capture_vague3() {
    use crate::app::{Action, Settings};
    use socle::theme::bureau::{Ajustement, Bureau, EcranBureau, RectI, imposer};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    if let Ok(image) = std::env::var("FOND") {
        imposer(Some(Bureau { ecrans: vec![EcranBureau { rect: RectI::new(0, 0, 2560, 1440), image: Some(image.into()) }], mode: Ajustement::Remplir, couleur: 0 }));
    }
    let voulu = std::env::var("CAPTURE_VUE").unwrap_or_default();
    let base = tmpdir("vague3");
    let d = base.join("Mes projets");
    for (f, n, age) in [
        (r"Boutique\src\panier.rs", 4_200, 12u64),
        (r"Boutique\src\paiement.rs", 9_800, 60),
        (r"Boutique\src\vues\accueil.rs", 3_100, 90),
        (r"Boutique\Maquette accueil.png", 820_000, 300),
        (r"Boutique\README.md", 1_900, 2000),
        (r"Jeu\niveaux.json", 64_000, 4000),
        (r"Photos\plage.jpg", 2_400_000, 9000),
        ("Budget 2026.xlsx", 48_000, 700),
        ("Rapport annuel.pdf", 12_600_000, 1500),
        ("Rapport de stage.docx", 310_000, 2500),
        ("Présentation.pptx", 15_200_000, 5000),
        ("notes.txt", 640, 30),
    ] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), vec![b'x'; n]).unwrap();
        set_age(&d.join(f), age);
    }
    for sombre in [true, false] {
        let nom = |v: &str| outdir.join(format!("files-{v}-{}.png", if sombre { "sombre" } else { "clair" }));
        let base_s = || Settings {
            dark: Some(sombre),
            global_index: false,
            quick_custom: Some(["Documents", "Images", "Téléchargements"].iter().map(|n| crate::places::QuickItem { name: n.to_string(), path: d.join(n) }).collect()),
            ..Default::default()
        };
        if voulu.is_empty() || voulu == "dossiers-deplies" {
            capture_png(&nom("dossiers-deplies"), Settings { tabs: vec![d.clone()], ..base_s() }, 1280, 800, |app, n| match n {
                5 => app.apply(Action::Deplier(d.join("Boutique"), true)),
                8 => app.apply(Action::Deplier(d.join(r"Boutique\src"), true)),
                14 => app.apply(Action::Select { path: d.join(r"Boutique\src\panier.rs"), ctrl: false, shift: false }),
                _ => {}
            }, |app| app.tab().view.len() > 10 && app.sizes.map.len() > 3 && app.tab().cursor.is_some());
        }
        for (v, filtre) in [("recherche-filtres", "rapport size:>100kb dm:30d"), ("recherche-jokers", "*.p*")] {
            if voulu.is_empty() || voulu == v {
                capture_png(&nom(v), Settings { tabs: vec![d.clone()], ..base_s() }, 1280, 800, |app, n| if n == 3 {
                    app.tab_mut().filter = filtre.into();
                    app.tab_mut().view_dirty = true;
                }, |app| !app.tab().loading);
            }
        }
        for (v, onglets) in [("fenetres-menu", true), ("fenetres-sans-onglets", false)] {
            if voulu.is_empty() || voulu == v {
                // clic sur « … » : le menu et ses deux cases
                capture_png(&nom(v), Settings { tabs: vec![d.clone()], onglets, ..base_s() }, 1280, 860, |app, n| {
                    let place = places(&app.ctx, "plus").last().map(|r| r.center());
                    if let (true, Some(pos)) = (onglets, place) {
                        let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                        *CAPTURE_EVENTS.lock().unwrap() = match n { 4 => vec![egui::Event::PointerMoved(pos)], 5 => vec![clic(true)], 6 => vec![clic(false)], _ => vec![] };
                    }
                }, |app| !app.tab().loading && app.sizes.map.len() > 3);
            }
        }
        if voulu.is_empty() || voulu == "fichier-utilise" {
            capture_png(&nom("fichier-utilise"), Settings { tabs: vec![d.clone()], ..base_s() }, 1280, 800, |app, n| if n == 3 {
                app.blocage = Some(Box::new(crate::bloque::Blocage { fichiers: vec![d.join("Budget 2026.xlsx")], programmes: vec!["Microsoft Excel".into()], reprise: crate::ops::Op::Trash(vec![]), annuler: None }));
            }, |app| !app.tab().loading);
        }
        if voulu.is_empty() || voulu == "dev-remarques" {
            let (b2, depot) = depot_arbres("vague3-dev");
            let f = depot.join("src").join("panier.rs");
            let ancien = std::fs::read_to_string(&f).unwrap();
            let neuf = ancien.replace("        let mut t = 0.0;\n        for a in &self.articles {\n            t = t + a.prix;\n        }\n        t\n", "        self.articles.iter().map(|a| a.prix * a.quantite as f64).sum()\n    }\n\n    pub fn vider(&mut self) {\n        self.articles = Vec::new();\n");
            let mut etape = 0;
            let fini = std::cell::Cell::new(false);
            capture_png(&nom("dev-remarques"), Settings { tabs: vec![depot.clone()], dev: true, ..base_s() }, 1440, 900, |app, _| {
                let Some(root) = app.repo.as_ref().map(|r| r.root.clone()) else { return };
                fini.set(etape > 12);
                if etape == 0 && app.bursts.snapshot_of(&root).is_some() {
                    std::fs::write(&f, &neuf).unwrap();
                    app.bursts.record(&root, "src/panier.rs".into(), crate::app::Act::Modified);
                    let id = app.bursts.list[0].id;
                    app.apply(Action::BurstView(id));
                    etape = 1;
                } else if etape == 1 && app.burst_diff.as_ref().is_some_and(|b| b.1.len() > 8) {
                    let l = app.burst_diff.as_ref().unwrap().1.clone();
                    let ou = |t: &str| l.iter().position(|x| x.kind == crate::git::LineKind::Add && x.text.contains(t)).unwrap();
                    let mut r = crate::commentaires::viser(&root, &l, None, ou("sum()"), ou("sum()")).unwrap();
                    r.texte = "Arrondis au centime : on affiche ce total au client.".into();
                    app.remarques.liste.push(r);
                    let mut r = crate::commentaires::viser(&root, &l, None, ou("vider"), ou("Vec::new")).unwrap();
                    r.texte = "clear() suffit, et garde la mémoire déjà réservée".into();
                    app.remarques.commencer(r);
                    etape = 2;
                } else if etape >= 2 {
                    etape += 1; // (le panneau prend sa taille)
                }
            }, |app| fini.get() && app.repo.as_ref().is_some_and(|r| r.arbres.as_ref().is_some_and(|a| a.len() == 3)));
            let _ = std::fs::remove_dir_all(b2);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

// ---------------------------------------------------------------------------------------------
// Vague 4 : icônes colorées, textes courts, onglet rouvert, coller
// ---------------------------------------------------------------------------------------------

#[test]
fn icone_teintee() {
    let jaune = egui::Color32::from_rgb(0xFF, 0xD0, 0x60);
    let img = egui::ColorImage::new([3, 1], vec![jaune, egui::Color32::from_rgb(0x80, 0x60, 0x20), egui::Color32::TRANSPARENT]);
    let vert = egui::Color32::from_rgb(0x2F, 0x7D, 0x3B);
    let t = crate::sysicons::teinter(img, vert);
    let (a, b) = (t.pixels[0], t.pixels[1]);
    assert!(a.g() > a.r() && a.g() > a.b() && b.g() > b.r(), "vert partout : {a:?} {b:?}");
    assert!(a.g() > b.g(), "le relief reste");
    assert_eq!(t.pixels[2], egui::Color32::TRANSPARENT);
}

#[test]
fn coller_image_et_texte() {
    use crate::ops::{Colle, enregistrer_colle};
    let d = tmpdir("coller");
    let a = enregistrer_colle(&d, Colle::Texte("été\r\n".into())).unwrap();
    let b = enregistrer_colle(&d, Colle::Texte("deux".into())).unwrap();
    assert!(a != b && std::fs::read_to_string(&a).unwrap() == "été\r\n", "jamais d'écrasement");
    let i = enregistrer_colle(&d, Colle::Image(image::RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 255])))).unwrap();
    assert_eq!(image::open(&i).unwrap().to_rgba8().dimensions(), (4, 3));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn onglet_ferme_rouvert_a_sa_place() {
    use crate::app::Action;
    let d = tmpdir("rouvrir");
    for n in ["a", "b", "c"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
    }
    let s = crate::app::Settings { tabs: ["a", "b", "c"].iter().map(|n| d.join(n)).collect(), global_index: false, folder_sizes: false, ..Default::default() };
    let ctx = egui::Context::default();
    let mut app = crate::app::App::new(&ctx, s);
    let noms = |a: &crate::app::App| a.tabs.iter().map(|t| t.title()).collect::<Vec<_>>();
    app.apply(Action::CloseTab(1));
    app.apply(Action::CloseTab(0));
    assert_eq!(noms(&app), ["c"]);
    // au clavier : Ctrl+Maj+T, et non Ctrl+T
    let m = egui::Modifiers::COMMAND | egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    image_avec(&ctx, &mut app, vec![egui::Event::ModifiersChanged(m), egui::Event::Key { key: egui::Key::T, physical_key: None, pressed: true, repeat: false, modifiers: m }]);
    assert_eq!((noms(&app), app.active), (vec!["a".to_string(), "c".into()], 0));
    app.apply(Action::ReopenTab);
    assert_eq!((noms(&app), app.active), (vec!["a".to_string(), "b".into(), "c".into()], 1));
    app.apply(Action::ReopenTab); // plus rien : sans effet
    assert_eq!(app.tabs.len(), 3);
    // dossier disparu : passé
    app.apply(Action::CloseTab(2));
    app.apply(Action::CloseTab(1));
    std::fs::remove_dir(d.join("b")).unwrap();
    app.apply(Action::ReopenTab);
    assert_eq!(noms(&app), ["a", "c"]);
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Ctrl+molette : vignettes plus grandes, moins de colonnes ; borné.
#[test]
fn vignettes_a_la_molette() {
    let d = tmpdir("vignettes");
    for i in 0..30 {
        std::fs::write(d.join(format!("{i}.txt")), b"x").unwrap();
    }
    let ctx = egui::Context::default();
    let s = crate::app::Settings { tabs: vec![d.clone()], grid: true, global_index: false, folder_sizes: false, ..Default::default() };
    let mut app = crate::app::App::new(&ctx, s);
    tourner(&ctx, &mut app, |a| a.tab().view.len() == 30);
    let colonnes = || ctx.data(|d| d.get_temp::<usize>(egui::Id::new("grid_cols"))).unwrap();
    image_avec(&ctx, &mut app, vec![egui::Event::PointerMoved(egui::pos2(600.0, 400.0))]);
    let avant = colonnes();
    image_avec(&ctx, &mut app, vec![egui::Event::Zoom(1.6)]);
    image_avec(&ctx, &mut app, vec![]);
    assert!(colonnes() < avant && app.s.vignettes > 1.5, "{avant} → {}", colonnes());
    for _ in 0..20 {
        image_avec(&ctx, &mut app, vec![egui::Event::Zoom(0.5)]);
    }
    assert!((app.s.vignettes - 0.6).abs() < 0.01);
    drop(app);
    let _ = std::fs::remove_dir_all(d);
}

/// Fenêtre la plus étroite et fenêtre moyenne, français et anglais : aucun texte n'en recouvre un autre.
#[test]
fn rien_ne_se_chevauche() {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let (base, depot) = depot_arbres("chevauche");
    std::fs::write(depot.join("src").join("un fichier au nom vraiment très long pour voir.rs"), "x\n").unwrap();
    let mut fautes = Vec::new();
    for (w, texte) in [(crate::MIN_W, 1.0f32), (crate::MIN_W, 1.3), (800.0, 1.0), (1000.0, 1.0)] {
        for vue in ["liste", "grille", "carte", "dev", "double", "filtre"] {
            let ctx = egui::Context::default();
            let mut s = crate::app::Settings { tabs: vec![depot.clone(), base.clone()], grid: vue == "grille", space_map: vue == "carte", dev: vue == "dev", global_index: false, ..Default::default() };
            s.apparence.taille_texte = texte;
            let mut app = crate::app::App::new(&ctx, s);
            if vue == "double" {
                app.apply(crate::app::Action::ToggleSplit);
            }
            if vue == "filtre" {
                app.tabs[0].filter = "type:code size:>1".into();
            }
            let mut formes = Vec::new();
            let debut = std::time::Instant::now();
            let mut n = 0;
            while n < 12 || (debut.elapsed().as_millis() < 900 && vue == "dev") {
                n += 1;
                let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(raw, |ui| {
                    app.tick();
                    app.draw(ui);
                    app.apply_actions();
                });
                out.textures_delta.clear();
                formes = out.shapes;
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let mut v: Vec<(String, egui::Rect)> = Vec::new();
            for c in &formes {
                let mut t = Vec::new();
                textes_peints(&c.shape, &mut t);
                v.extend(t.into_iter().filter(|x| !x.0.trim().is_empty()).map(|(t, r)| (t, r.intersect(c.clip_rect))).filter(|x| x.1.width() > 1.0 && x.1.height() > 1.0));
            }
            for (i, a) in v.iter().enumerate() {
                for b in &v[i + 1..] {
                    let r = a.1.intersect(b.1);
                    // (deux lignes serrées se touchent de quelques points : leurs lettres, non)
                    if r.width() > 2.0 && r.height() > 6.0 {
                        fautes.push(format!("{vue} {w} ×{texte} : « {} » sur « {} » ({:.0}×{:.0})", a.0, b.0, r.width(), r.height()));
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(base);
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
}

/// Captures de la vague 4. `CAPTURE_DIR=… [CAPTURE_LANG=en] [CAPTURE_VUE=…] cargo test capture_vague4 -- --ignored`
#[test]
#[ignore]
fn capture_vague4() {
    use crate::app::{Action, Settings};
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    if let Ok(image) = std::env::var("FOND") {
        use socle::theme::bureau::{Ajustement, Bureau, EcranBureau, RectI, imposer};
        imposer(Some(Bureau { ecrans: vec![EcranBureau { rect: RectI::new(0, 0, 2560, 1440), image: Some(image.into()) }], mode: Ajustement::Remplir, couleur: 0 }));
    }
    let voulu = std::env::var("CAPTURE_VUE").unwrap_or_default();
    let langue = std::env::var("CAPTURE_LANG").unwrap_or_default();
    let base = tmpdir("vague4").join("Dev").join("Projets");
    let d = base.join("Mes projets");
    for n in ["Boutique", "Jeu", "Factures", "Photos", "Musique", "Archives"] {
        std::fs::create_dir_all(d.join(n)).unwrap();
        std::fs::write(d.join(n).join("a.txt"), vec![b'x'; 9000]).unwrap();
    }
    for n in ["Budget 2026.xlsx", "Rapport annuel.pdf", "notes.txt", "maquette.html", "Présentation.pptx"] {
        std::fs::write(d.join(n), vec![b'x'; 42_000]).unwrap();
        set_age(&d.join(n), 400);
    }
    let couleurs = [("Boutique", 2u8), ("Jeu", 6), ("Factures", 4), ("Photos", 8), ("Budget 2026.xlsx", 4), ("notes.txt", 1), ("Rapport annuel.pdf", 7)];
    for sombre in [true, false] {
        let nom = |v: &str| outdir.join(format!("files-{v}-{}{}.png", if sombre { "sombre" } else { "clair" }, if langue == "en" { "-en" } else { "" }));
        let base_s = || Settings {
            dark: Some(sombre),
            global_index: false,
            tabs: vec![d.clone()],
            quick_custom: Some(["Boutique", "Jeu", "Factures", "Musique"].iter().map(|n| crate::places::QuickItem { name: n.to_string(), path: d.join(n) }).collect()),
            colors: couleurs.iter().map(|(n, c)| (crate::places::color_key(&d.join(n)), *c)).collect(),
            ..Default::default()
        };
        let pret = |app: &crate::app::App| !app.tab().loading && app.sizes.map.len() > 4;
        let fait = |v: &str| voulu.is_empty() || voulu == v;
        // (icônes Windows : lues par le Shell sur un fil, quelques images de plus)
        let lent = std::cell::Cell::new(0);
        for (v, windows_icons, grid) in [("couleurs-liste", false, false), ("couleurs-grille", false, true), ("couleurs-windows-liste", true, false), ("couleurs-windows-grille", true, true)] {
            if fait(v) {
                lent.set(0);
                capture_png(&nom(v), Settings { windows_icons, grid, ..base_s() }, 1280, 760, |_, n| lent.set(n), |app| pret(app) && lent.get() > 60);
            }
        }
        if fait("etroit") {
            capture_png(&nom("etroit"), base_s(), 640, 600, |_, _| {}, pret);
        }
        if fait("menu") {
            capture_png(&nom("menu"), base_s(), 1280, 860, |app, n| {
                if let Some(pos) = places(&app.ctx, "plus").last().map(|r| r.center()) {
                    let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                    *CAPTURE_EVENTS.lock().unwrap() = match n { 4 => vec![egui::Event::PointerMoved(pos)], 5 => vec![clic(true)], 6 => vec![clic(false)], _ => vec![] };
                }
            }, pret);
        }
        if fait("clic-droit") {
            capture_png(&nom("clic-droit"), base_s(), 1280, 860, |app, n| {
                if let Some(r) = places(&app.ctx, "ligne").first().copied() {
                    let pos = r.min + egui::vec2(140.0, 12.0);
                    let clic = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
                    *CAPTURE_EVENTS.lock().unwrap() = match n { 4 => vec![egui::Event::PointerMoved(pos)], 5 => vec![clic(true)], 6 => vec![clic(false)], _ => vec![] };
                }
            }, pret);
        }
        if fait("envoi") {
            capture_png(&nom("envoi"), base_s(), 1000, 640, |app, n| if n == 3 { app.apply(Action::Share(crate::partage_ui::ShareAct::New(vec![d.join("Rapport annuel.pdf")]))) }, pret);
        }
        if fait("supprimer") {
            capture_png(&nom("supprimer"), base_s(), 1000, 640, |app, n| if n == 3 { app.confirm = Some(crate::app::Confirm::Delete(vec![d.join("notes.txt"), d.join("Jeu")])) }, pret);
        }
        if fait("aller-a") {
            capture_png(&nom("aller-a"), base_s(), 1000, 640, |app, n| if n == 3 { app.apply(Action::OpenGoto) }, pret);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

/// Règle n° 0 : aucun programme ne se lance sans `CREATE_NO_WINDOW`, ni dans l'appli ni dans les
/// tests, sauf ceux dont l'utilisateur demande la fenêtre (marqués « fenêtre voulue »).
#[test]
fn lancements_sans_console() {
    let mut fautes = Vec::new();
    for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten() {
        let texte = std::fs::read_to_string(f.path()).unwrap();
        let lignes: Vec<&str> = texte.lines().collect();
        for (i, l) in lignes.iter().enumerate() {
            let lance = l.contains(concat!("process::", "Command::new(")) || (f.file_name() == "git.rs" && l.contains(concat!("= ", "Command::new(")));
            let suite = &lignes[i..(i + 14).min(lignes.len())];
            if lance && !l.contains("fenêtre voulue") && !suite.iter().any(|s| s.contains("creation_flags(") || s.contains("no_window(&mut")) {
                fautes.push(format!("{}:{} {}", f.path().display(), i + 1, l.trim()));
            }
        }
    }
    assert!(fautes.is_empty(), "{}", fautes.join("\n"));
}
