//! Demandes de dossier entre PC déjà reliés (`synchro.rs`, `synchro_ui.rs`).

use crate::app::{App, Settings};
use crate::synchro::*;
use crate::synchro_ui::SyncWin;
use crate::tests::{capture_png, textes_peints, tmpdir};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Arrête les Syncthing d'essai, même si le test échoue.
pub struct Arret(pub [Api; 2]);

impl Drop for Arret {
    fn drop(&mut self) {
        self.0.iter().for_each(shutdown);
    }
}

/// Appli sans fenêtre : on lit ses textes et on clique ses boutons.
struct Ecran {
    ctx: egui::Context,
    app: App,
}

impl Ecran {
    fn neuf(onglet: &Path) -> Ecran {
        unsafe { std::env::set_var("SOCLE_TEST", "1") };
        std::fs::create_dir_all(onglet).unwrap();
        let ctx = egui::Context::default();
        let s = Settings { tabs: vec![onglet.to_path_buf()], global_index: false, folder_sizes: false, ..Default::default() };
        let mut app = App::new(&ctx, s);
        app.s.sync = true; // (après : rien ne se lance tout seul)
        Ecran { ctx, app }
    }

    /// Relié à un vrai Syncthing, déjà lancé dans `dir`.
    fn relie(onglet: &Path, dir: &Path, port: u16) -> Ecran {
        let mut e = Ecran::neuf(onglet);
        e.app.sync.hub = Some(Hub::start(dir.to_path_buf(), Net::Loopback(port), e.ctx.clone()));
        e
    }

    fn image(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), focused: true, events, ..Default::default() };
        let mut o = self.ctx.run_ui(raw, |ui| {
            self.app.tick();
            self.app.handle_keys();
            self.app.draw(ui);
            self.app.apply_actions();
        });
        o.textures_delta.clear();
        let mut v = Vec::new();
        o.shapes.iter().for_each(|s| textes_peints(&s.shape, &mut v));
        v
    }

    /// Textes à l'écran, une fois les fenêtres posées.
    fn textes(&mut self) -> Vec<String> {
        for _ in 0..3 {
            self.image(vec![]);
        }
        self.image(vec![]).into_iter().map(|t| t.0).collect()
    }

    fn voit(&mut self, t: &str) -> bool {
        self.textes().iter().any(|x| x.contains(t))
    }

    fn clic(&mut self, t: &str) {
        self.textes();
        let v = self.image(vec![]);
        let pos = v.iter().find(|x| x.0 == t).unwrap_or_else(|| panic!("« {t} » absent : {:?}", v.iter().map(|x| &x.0).collect::<Vec<_>>())).1.center();
        let b = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.image(vec![egui::Event::PointerMoved(pos)]);
        self.image(vec![b(true)]);
        self.image(vec![b(false)]);
        self.image(vec![egui::Event::PointerGone]);
    }

    /// Attend un texte à l'écran, et le rend en entier.
    fn attendre(&mut self, t: &str) -> String {
        let t0 = Instant::now();
        loop {
            let v = self.textes();
            if let Some(x) = v.iter().find(|x| x.contains(t)) {
                return x.clone();
            }
            assert!(t0.elapsed().as_secs() < 90, "« {t} » jamais affiché : {v:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

const LINA: &str = "LINALIN-A";

fn etat(racine: &Path) -> Snapshot {
    let dossier = |id: &str, nom: &str| Folder { id: id.into(), label: nom.into(), path: racine.join(nom), devices: vec![LINA.into()], state: "idle".into(), ..Default::default() };
    Snapshot {
        my_id: "MOIMOIM-O".into(),
        my_name: "PC-Bureau".into(),
        devices: vec![Device { id: LINA.into(), name: "PC-Lina".into(), connected: true }],
        folders: vec![dossier("photos", "Photos"), Folder { devices: vec![], ..dossier("vacances", "Vacances") }],
        ..Default::default()
    }
}

fn offre(dossier: &str, nom: &str) -> Offer {
    Offer { folder: dossier.into(), label: nom.into(), device: LINA.into() }
}

/// Ce que répond Syncthing (relevé sur 2.2.0).
#[test]
fn synchro_lire_les_demandes_de_dossier() {
    let v = serde_json::json!({
        "b": { "offeredBy": { "D2": { "time": "2026-12-23T16:44:08Z", "label": "Deux", "receiveEncrypted": false } } },
        "a": { "offeredBy": { "D1": { "time": "2026-12-23T16:44:09Z", "label": "" }, "D2": { "time": "2026-12-23T16:44:06Z", "label": "Un" } } }
    });
    let o = |f: &str, l: &str, d: &str| Offer { folder: f.into(), label: l.into(), device: d.into() };
    assert_eq!(parse_offers(&v), [o("a", "Un", "D2"), o("b", "Deux", "D2"), o("a", "a", "D1")], "la plus ancienne d'abord");
    assert!(parse_offers(&serde_json::json!({})).is_empty() && parse_offers(&serde_json::Value::Null).is_empty());
    // accepté : dit par l'autre, ou déjà une suite de fichiers (même vide, même hors ligne)
    let db = serde_json::json!({ "remoteSequence": { "D1": 0 } });
    assert!(a_accepte("valid", &db, "D2") && a_accepte("unknown", &db, "D1") && a_accepte("", &db, "D1"));
    assert!(!a_accepte("notSharing", &db, "D1") && !a_accepte("unknown", &db, "D2") && !a_accepte("", &db, "D2"));
    assert!(a_accepte("", &serde_json::Value::Null, "D1"), "état illisible : on n'invente pas d'attente");
}

/// Une demande à la fois, sans invitation ouverte ; « Plus tard » se rattrape dans « Appareils et accès ».
#[test]
fn synchro_demandes_l_une_apres_l_autre() {
    let d = tmpdir("demandes");
    let mut e = Ecran::neuf(&d);
    let (rejoindre, partage) = ("« PC-Lina » veut rejoindre « Vacances »", "« PC-Lina » partage « Musique »");
    e.app.sync.snap = Some(Snapshot { offers: vec![offre("vacances", "nom de l'autre"), offre("musique", "Musique")], ..etat(&d) });
    assert!(e.app.s.sync_invites.is_empty());
    assert!(e.voit(rejoindre) && !e.voit(partage) && !e.voit("Emplacement"));
    e.clic("Plus tard");
    assert!(!e.voit(rejoindre) && e.voit(partage));
    assert!(e.voit(&d.join("Musique").display().to_string()), "emplacement proposé");
    e.clic("Plus tard");
    assert!(!e.voit("veut rejoindre") && !e.voit("partage «"));
    // rattrapage
    e.app.sync.win = Some(SyncWin::Devices { folder: "photos".into(), add: String::new() });
    assert!(e.voit(rejoindre) && e.voit(partage));
    e.clic("Répondre");
    assert!(e.app.sync.win.is_none() && e.voit(rejoindre) && e.voit("Refuser"));
    // acceptée mais toujours là (échec) : elle revient
    e.clic("Accepter");
    assert!(!e.voit("veut rejoindre"));
    let cle = (LINA.to_string(), "vacances".to_string());
    let t = e.app.sync.dismissed[&cle].expect("cachée un moment seulement");
    assert!(t > Instant::now());
    e.app.sync.dismissed.insert(cle, Some(Instant::now()));
    assert!(e.voit(rejoindre));
    e.clic("Refuser");
    assert!(!e.voit("veut rejoindre"));
    let _ = std::fs::remove_dir_all(d);
}

/// Laissée ouverte, « Inviter quelqu'un » ne cache pas la demande, et revient après.
#[test]
fn synchro_demande_devant_l_invitation() {
    let d = tmpdir("devant");
    let mut e = Ecran::neuf(&d);
    e.app.sync.win = Some(SyncWin::Invite { label: "Vacances".into(), code: "EXPLO1-essai".into() });
    e.app.sync.snap = Some(etat(&d));
    assert!(e.voit("Inviter quelqu’un"));
    e.app.sync.snap.as_mut().unwrap().offers = vec![offre("vacances", "Vacances")];
    assert!(e.voit("veut rejoindre") && !e.voit("Inviter quelqu’un"));
    e.clic("Plus tard");
    assert!(!e.voit("veut rejoindre") && e.voit("Inviter quelqu’un"));
    let _ = std::fs::remove_dir_all(d);
}

/// Emplacement d'un dossier proposé : rien d'écrasé sans le dire, jamais un dépôt ni un dossier déjà synchronisé.
#[test]
fn synchro_emplacement_d_un_dossier_propose() {
    let d = tmpdir("emplacement");
    std::fs::create_dir_all(d.join("Plein")).unwrap();
    std::fs::write(d.join("Plein").join("a.txt"), b"x").unwrap();
    std::fs::create_dir_all(d.join("Depot").join(".git")).unwrap();
    std::fs::create_dir_all(d.join("Photos").join("Ete")).unwrap();
    let ouvrir = |onglet: &Path, nom: &str| {
        let mut e = Ecran::neuf(onglet);
        e.app.sync.snap = Some(Snapshot { offers: vec![offre("neuf", nom)], ..etat(&d) });
        e
    };
    let mut e = ouvrir(&d, "Plein");
    assert!(e.voit("Dossier déjà présent"));
    e.clic("Accepter");
    assert!(!e.voit("partage «"), "permis, une fois prévenu");
    let mut e = ouvrir(&d, "Depot");
    assert!(e.voit("Dépôt Git"));
    e.clic("Accepter");
    assert!(e.voit("partage «") && e.app.sync.dismissed.is_empty(), "un dépôt enverrait code et secrets : bouton éteint");
    // nom envoyé par l'autre PC : jamais un chemin
    let mut e = ouvrir(&d, r"..\..\C:\Windows");
    assert!(e.voit(&d.join("Windows").display().to_string()));
    // affiché : un dossier synchronisé ; on propose à côté, pas dedans
    let mut e = ouvrir(&d.join("Photos").join("Ete"), "Musique");
    assert!(e.voit(&d.join("Musique").display().to_string()));
    let _ = std::fs::remove_dir_all(d);
}

/// Pas encore accepté : ni « À jour », ni « Prêt », ni coche.
#[test]
fn synchro_en_attente_de_l_autre() {
    let d = tmpdir("attente");
    let mut e = Ecran::neuf(&d);
    let mut s = etat(&d);
    s.folders.truncate(1);
    e.app.sync.snap = Some(s.clone());
    assert!(e.voit("À jour · 1 PC connecté"));
    for connecte in [true, false] {
        s.folders[0].waiting = vec![LINA.into()];
        s.devices[0].connected = connecte;
        e.app.sync.snap = Some(s.clone());
        assert!(e.voit("En attente de PC-Lina") && !e.voit("À jour") && !e.voit("Prêt"));
        assert_eq!(e.app.sync_badge(&d.join("Photos").join("a.jpg")).unwrap().0, socle::icons::Icon::Clock);
    }
    // un autre a déjà accepté : le dossier vit
    s.folders[0].devices.push("AUTRE".into());
    e.app.sync.snap = Some(s);
    assert!(!e.voit("En attente"));
    let _ = std::fs::remove_dir_all(d);
}

/// Suite de `synchro_bout_en_bout` : A et B partagent déjà `premier`. Tout passe par l'interface de
/// chacun, comme en vrai ; rien n'est accepté sans un clic.
pub fn entre_pc_relies(a: &Api, b: &Api, (da, pa): (&Path, u16), (db, pb): (&Path, u16), premier: &str, root: &Path) {
    let attendre = |quoi: &str, f: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed().as_secs() < 90, "délai dépassé : {quoi}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let (ida, idb) = (snapshot(a).unwrap().my_id, snapshot(b).unwrap().my_id);
    let dossier = |n: &str| {
        let d = root.join(n);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("commun.txt"), format!("{n} de A")).unwrap();
        add_folder(a, &d, &[]).unwrap()
    };
    let rejoint = |n: &str, id: &str| {
        let inv = Invite { d: ida.clone(), n: "A".into(), f: id.into(), l: n.into(), e: now() + 600, i: vec![] };
        join(b, &inv, &root.join(format!("{n}-chez-b")), &[]).unwrap();
    };
    let en_attente = |api: &Api, id: &str| snapshot(api).unwrap().folders.iter().find(|f| f.id == id).unwrap().attend();
    let (mut ea, mut eb) = (Ecran::relie(&root.join("ecran-a"), da, pa), Ecran::relie(&root.join("ecran-b"), db, pb));
    ea.attendre("SYNCHRO");
    // 2e et 3e dossiers, rejoints par code en même temps.
    let ids = ["deux", "trois"].map(|n| (n, dossier(n)));
    ids.iter().for_each(|(n, id)| rejoint(n, id));
    eb.attendre("En attente de A");
    assert!(ids.iter().all(|(_, id)| en_attente(b, id)) && !en_attente(b, premier));
    let mut faits: Vec<&str> = vec![];
    for tour in 0..2 {
        let vu = ea.attendre("veut rejoindre");
        let n = ids.iter().find(|(n, _)| vu.contains(&format!("« {n} »"))).unwrap_or_else(|| panic!("{vu}")).0;
        assert!(vu.contains("« B »") && !faits.contains(&n), "{vu}");
        std::thread::sleep(Duration::from_secs(2));
        assert!(!root.join(format!("{n}-chez-b")).join("commun.txt").exists(), "rien sans accord");
        ea.clic("Accepter");
        attendre(&format!("fichier de « {n} » chez B"), &|| std::fs::read_to_string(root.join(format!("{n}-chez-b")).join("commun.txt")).ok() == Some(format!("{n} de A")));
        faits.push(n);
        println!("dossier « {n} » accepté et arrivé ({} sur 2)", tour + 1);
    }
    let t = Instant::now();
    while eb.voit("En attente") {
        assert!(t.elapsed().as_secs() < 30, "B croit toujours attendre");
    }
    println!("état de B à jour {} ms après", t.elapsed().as_millis());
    // Sens inverse : A ajoute B par code ; B a déjà un dossier de ce nom.
    let quatre = dossier("quatre");
    let chez_b = root.join("ecran-b").join("quatre");
    std::fs::create_dir_all(&chez_b).unwrap();
    std::fs::write(chez_b.join("commun.txt"), "quatre de B").unwrap();
    std::fs::write(chez_b.join("seulement-b.txt"), "b").unwrap();
    share(a, &quatre, &idb, "").unwrap();
    assert_eq!(eb.attendre("partage «"), "« A » partage « quatre »");
    assert!(eb.voit("Dossier déjà présent"));
    ea.attendre("En attente de B");
    eb.clic("Accepter");
    attendre("fichier de B chez A", &|| root.join("quatre").join("seulement-b.txt").exists());
    let contenus = || -> Vec<String> { std::fs::read_dir(&chez_b).unwrap().flatten().filter_map(|f| std::fs::read_to_string(f.path()).ok()).collect() };
    attendre("les deux versions gardées chez B", &|| ["quatre de A", "quatre de B"].iter().all(|v| contenus().iter().any(|c| c == v)));
    // Refus : rien n'est créé.
    let cinq = dossier("cinq");
    share(a, &cinq, &idb, "").unwrap();
    assert_eq!(eb.attendre("partage «"), "« A » partage « cinq »");
    eb.clic("Refuser");
    attendre("refus pris en compte", &|| snapshot(b).unwrap().offers.is_empty());
    assert!(!eb.voit("partage «") && !root.join("ecran-b").join("cinq").exists());
    assert!(snapshot(b).unwrap().folders.iter().all(|f| f.id != cinq) && en_attente(a, &cinq));
    // Hors ligne, et après un redémarrage : ce qui est accepté le reste, le reste attend toujours.
    let six = dossier("six");
    rejoint("six", &six);
    attendre("demande de « six »", &|| snapshot(a).unwrap().offers.iter().any(|o| o.folder == six && o.device == idb));
    drop((ea, eb));
    shutdown(a);
    attendre("A arrêté", &|| !a.is_up());
    attendre("B seul", &|| !snapshot(b).unwrap().devices[0].connected);
    let verifier = |quand: &str| assert!(!en_attente(b, premier) && !en_attente(b, &quatre) && en_attente(b, &six), "{quand}");
    verifier("A éteint");
    shutdown(b);
    attendre("B arrêté", &|| !b.is_up());
    std::thread::sleep(Duration::from_secs(2));
    ensure_running(db, Net::Loopback(pb)).unwrap();
    verifier("B redémarré seul");
    ensure_running(da, Net::Loopback(pa)).unwrap();
    attendre("A et B reliés", &|| snapshot(b).unwrap().devices[0].connected && snapshot(a).unwrap().devices[0].connected);
    attendre("« six » redemandé", &|| snapshot(a).unwrap().offers.iter().any(|o| o.folder == six));
    for (_, id) in &ids {
        remove_folder(a, id).unwrap();
    }
    for id in [quatre, cinq, six] {
        remove_folder(a, &id).unwrap();
    }
}

/// Les deux demandes et l'attente. `CAPTURE_DIR=… FOND=image cargo test capture_synchro_demandes -- --ignored`
#[test]
#[ignore]
fn capture_synchro_demandes() {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    let outdir = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
    {
        use socle::theme::bureau::{Ajustement, Bureau, EcranBureau, RectI, imposer};
        imposer(Some(Bureau { ecrans: vec![EcranBureau { rect: RectI::new(0, 0, 2560, 1440), image: Some(std::env::var("FOND").unwrap().into()) }], mode: Ajustement::Remplir, couleur: 0 }));
    }
    let base = std::env::var_os("PLANCHE_BASE").map_or_else(std::env::temp_dir, PathBuf::from).join("files-synchro-demo");
    let _ = std::fs::remove_dir_all(&base);
    for f in ["Photos/plage.jpg", "Vacances/itineraire.md", "Vacances/budget.xlsx", "Vacances/reservations.pdf"] {
        std::fs::create_dir_all(base.join(f).parent().unwrap()).unwrap();
        std::fs::write(base.join(f), vec![b'x'; 24_000]).unwrap();
    }
    for (vue, sombre) in ["rejoindre", "recevoir", "attente"].into_iter().flat_map(|v| [(v, false), (v, true)]) {
        for (nom, w, h) in [("", 1000usize, 640usize), ("-etroit", crate::MIN_W as usize, 560)] {
            let mut s = Settings { tabs: vec![base.join("Vacances")], dark: Some(sombre), sync: true, global_index: false, quick_custom: Some(vec![]), ..Default::default() };
            if sombre {
                s.apparence.fond = Some(socle::theme::fond::Fond { source: socle::theme::fond::Source::Uni, ..Default::default() });
            }
            let b2 = base.clone();
            let vu = std::cell::Cell::new(0);
            let out = outdir.join(format!("Files-synchro-{vue}-{}{nom}.png", if sombre { "sombre" } else { "clair" }));
            capture_png(&out, s, w, h, |app, n| {
                vu.set(n);
                if n == 0 {
                    let mut e = etat(&b2);
                    match vue {
                        "rejoindre" => e.offers = vec![offre("vacances", "Vacances")],
                        "recevoir" => e.offers = vec![offre("recettes", "Recettes")],
                        _ => (e.folders[1].devices, e.folders[1].waiting) = (vec![LINA.into()], vec![LINA.into()]),
                    }
                    app.sync.snap = Some(e);
                }
                if let Some(l) = app.sync.place.as_mut().filter(|_| n == 4) {
                    l.chemin = r"D:\Documents\Recettes".into();
                }
            }, |app| !app.tab().loading && vu.get() > 40);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}
