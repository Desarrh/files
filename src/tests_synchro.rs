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
pub struct Ecran {
    ctx: egui::Context,
    pub app: App,
}

impl Ecran {
    pub fn neuf(onglet: &Path) -> Ecran {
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

    pub fn voit(&mut self, t: &str) -> bool {
        self.textes().iter().any(|x| x.contains(t))
    }

    fn clic(&mut self, t: &str) {
        self.textes();
        std::thread::sleep(Duration::from_millis(450)); // (une demande neuve n'entend pas encore les clics)
        self.clic_vite(t);
    }

    /// Clic juste après l'apparition de la demande.
    fn clic_trop_tot(&mut self, t: &str) {
        self.app.sync.montree.as_mut().unwrap().1 = Instant::now() + Duration::from_secs(9);
        self.clic_vite(t);
        self.app.sync.montree.as_mut().unwrap().1 = Instant::now();
    }

    fn clic_vite(&mut self, t: &str) {
        let v = self.image(vec![]);
        let pos = v.iter().find(|x| x.0 == t).unwrap_or_else(|| panic!("« {t} » absent : {:?}", v.iter().map(|x| &x.0).collect::<Vec<_>>())).1.center();
        let b = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.image(vec![egui::Event::PointerMoved(pos)]);
        self.image(vec![b(true)]);
        self.image(vec![b(false)]);
        self.image(vec![egui::Event::PointerGone]);
    }

    /// Laisse l'appli tourner jusqu'à `fini` ; en cas d'échec, dit ce qu'elle a affiché.
    fn jusqu_a(&mut self, quoi: &str, fini: impl Fn() -> bool) {
        let (t0, mut dits) = (Instant::now(), Vec::new());
        while !fini() {
            self.image(vec![]);
            if let Some((m, _, err)) = &self.app.toast {
                let m = format!("{:.1} s {}{m}", t0.elapsed().as_secs_f32(), if *err { "ERREUR " } else { "" });
                if dits.last().is_none_or(|d: &String| d.split_once(" s ").unwrap().1 != m.split_once(" s ").unwrap().1) {
                    dits.push(m);
                }
            }
            assert!(t0.elapsed().as_secs() < 90, "délai dépassé : {quoi} ; affiché : {dits:?} ; demandes : {:?}", self.app.sync.snap.as_ref().map(|s| &s.offers));
            std::thread::sleep(Duration::from_millis(50));
        }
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
    // écriture de config.xml refusée par Windows : à refaire, elle seule
    let e = r"Syncthing a refusé (500) : rename \\?\C:\s\home\.syncthing.tmp.44 \\?\C:\s\home\config.xml: Access is denied.";
    assert!(config_pas_enregistree("/rest/config/folders/x", e) && !config_pas_enregistree("/rest/db/scan", e));
    assert!(!config_pas_enregistree("/rest/config/folders/x", "Syncthing a refusé (404) : No folder with given ID"));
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
    // rattrapage : celle qu'on choisit, même si une autre est à montrer
    e.app.sync.win = Some(SyncWin::Devices { folder: "photos".into(), add: String::new() });
    assert!(e.voit(rejoindre) && e.voit(partage));
    e.app.sync.dismissed.remove(&(LINA.to_string(), "musique".to_string()));
    e.clic("Répondre");
    assert!(e.app.sync.win.is_none() && e.voit(rejoindre) && e.voit("Refuser"));
    // acceptée mais toujours là (échec) : elle revient
    e.clic("Accepter");
    e.clic("Plus tard"); // (l'autre)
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

/// Une demande qui arrive ne prend pas la place de celle qu'on lit, et un double-clic ne répond
/// qu'à une seule.
#[test]
fn synchro_demande_stable_sous_la_souris() {
    let d = tmpdir("stable");
    let mut e = Ecran::neuf(&d);
    let deux = vec![offre("musique", "Musique"), offre("vacances", "Vacances")];
    e.app.sync.snap = Some(Snapshot { offers: deux[1..].to_vec(), ..etat(&d) });
    assert!(e.voit("veut rejoindre « Vacances »"));
    e.app.sync.snap.as_mut().unwrap().offers = deux;
    assert!(e.voit("veut rejoindre « Vacances »") && !e.voit("partage «"), "l'autre attend son tour");
    e.app.s.sync_invites.push(OpenInvite { folder: "photos".into(), label: "Photos".into(), expires: now() + 600 });
    e.app.sync.snap.as_mut().unwrap().pending = vec![Pending { id: "INCONNU".into(), name: "PC-Inconnu".into() }];
    assert!(e.voit("veut rejoindre « Vacances »") && !e.voit("PC-Inconnu"));
    e.clic("Accepter");
    assert!(e.voit("PC-Inconnu"));
    e.clic_trop_tot("Refuser");
    e.clic_trop_tot("Plus tard");
    assert_eq!(e.app.sync.dismissed.len(), 1, "le second clic est arrivé trop tôt pour être une réponse");
    e.clic("Plus tard");
    assert!(e.voit("partage « Musique »"));
    e.clic_trop_tot("Accepter");
    assert!(e.voit("partage « Musique »") && e.app.sync.dismissed.len() == 2);
    // elle disparaît d'elle-même (retirée par l'autre) : plus rien
    e.app.sync.snap.as_mut().unwrap().offers.clear();
    assert!(!e.voit("partage «") && e.app.sync.montree.is_none());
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

/// Ce qu'il reste à envoyer se voit, relié ou non ; jamais de coche sur ce qui n'est pas parti.
#[test]
fn synchro_reste_a_envoyer() {
    let d = tmpdir("envoi");
    let mut e = Ecran::neuf(&d);
    let mut s = etat(&d);
    s.folders.truncate(1);
    s.devices.push(Device { id: "MAXMAXM-A".into(), name: "PC-Max".into(), connected: true });
    s.folders[0].devices.push("MAXMAXM-A".into());
    let retard = |qui: &str, relie: bool, octets: u64| Retard { device: qui.into(), connected: relie, bytes: octets };
    let (go, max) = (1u64 << 30, "MAXMAXM-A");
    let mut dit = |retards: Vec<Retard>, busy: &[&str], partiel: bool| {
        let f = &mut s.folders[0];
        (f.retards, f.partiel) = (retards, partiel);
        f.busy = busy.iter().map(|b| b.to_string()).collect();
        f.busy_dossiers = dossiers_de(&f.busy);
        e.app.sync.snap = Some(s.clone());
        // en entier dans l'état ; à l'écran, la forme la plus complète qui tient
        let etats = crate::synchro_ui::label_state(&s.folders[0], 2, &s).0;
        let v = e.textes();
        let i = v.iter().position(|t| t == "Photos").unwrap();
        assert!(etats.contains(&v[i + 1]), "{} : {etats:?}", v[i + 1]);
        let icone = |f: &str| e.app.sync_badge(&d.join("Photos").join(f)).map(|b| b.0);
        (etats[0].clone(), icone("a.jpg"), icone("b.jpg"), icone("ete"))
    };
    use socle::icons::Icon::*;
    assert_eq!(dit(vec![], &[], false), ("À jour · 2 PC connectés".into(), Some(Check), Some(Check), Some(Check)));
    assert_eq!(dit(vec![retard(LINA, true, 29 * go)], &["a.jpg", "ete/c.jpg"], false), ("Envoi à PC-Lina · 29 Go restants".into(), Some(Refresh), Some(Check), Some(Refresh)));
    assert_eq!(dit(vec![retard(LINA, true, 9 * go), retard(max, true, 20 * go)], &["a.jpg"], true), ("Envoi à 2 PC · 29 Go restants".into(), Some(Refresh), None, None), "liste incomplète : pas de coche");
    assert_eq!(dit(vec![retard(LINA, true, 0)], &["a.jpg"], false).0, "Envoi à PC-Lina", "seulement des noms ou des suppressions");
    // hors ligne : dit, sans faire croire que ça avance
    assert_eq!(dit(vec![retard(max, false, 29 * go)], &["a.jpg"], false), ("PC-Max hors ligne · 29 Go à envoyer".into(), Some(Clock), Some(Check), Some(Check)));
    assert_eq!(dit(vec![retard(LINA, false, go), retard(max, false, go)], &[], false).0, "2 PC hors ligne · 2,0 Go à envoyer");
    assert_eq!(dit(vec![retard(max, false, 0)], &[], false).0, "PC-Max hors ligne · pas à jour");
    assert_eq!(dit(vec![retard(max, false, go), retard(LINA, true, 2 * go)], &[], false).0, "Envoi à PC-Lina · 2,0 Go restants", "ce qui avance d'abord");
    // pas la place (nom long) : le chiffre reste, le nom est au survol
    s.devices[1].name = "PC-DU-SALON-DE-MAX-ET-LINA".into();
    for (relie, court) in [(true, "Envoi · 29 Go restants"), (false, "29 Go à envoyer")] {
        s.folders[0].retards = vec![Retard { device: max.into(), connected: relie, bytes: 29 * go }];
        e.app.sync.snap = Some(s.clone());
        assert!(e.textes().iter().any(|t| t == court), "{court}");
    }
    let _ = std::fs::remove_dir_all(d);
}

/// Deux Syncthing sur 127.0.0.1, reliés ; `d` partagé par A, et chez B dans `chez-b`.
struct Paire {
    root: PathBuf,
    a: Api,
    b: Api,
    dirs: [(PathBuf, u16); 2],
    dossier: String,
    _arret: Arret,
}

fn jusque(quoi: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed().as_secs() < secs, "délai dépassé : {quoi}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl Paire {
    /// `fichiers` : créés avant le partage. `plein` : B n'a pas de place, tout reste à envoyer.
    fn neuve(nom: &str, fichiers: usize, octets: usize, plein: bool) -> Paire {
        let src = PathBuf::from(std::env::var("SYNCTHING_EXE").expect("SYNCTHING_EXE"));
        let root = tmpdir(nom);
        let dirs = ["a", "b"].map(|n| (root.join(n), free_port()));
        let [a, b] = dirs.clone().map(|(d, p)| {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::copy(&src, exe_in(&d)).unwrap();
            ensure_running(&d, Net::Loopback(p)).unwrap()
        });
        let _arret = Arret([a.clone(), b.clone()]);
        let (ida, idb) = (snapshot(&a).unwrap().my_id, snapshot(&b).unwrap().my_id);
        let d = root.join("d");
        for i in 0..fichiers {
            let s = d.join(format!("s{:03}", i / 500));
            if i % 500 == 0 {
                std::fs::create_dir_all(&s).unwrap();
            }
            std::fs::write(s.join(format!("f{i:06}.bin")), vec![(i % 251) as u8; octets + i % 7]).unwrap();
        }
        let dossier = add_folder(&a, &d, &[]).unwrap();
        let inv = Invite { d: ida, n: "A".into(), f: dossier.clone(), l: "d".into(), e: now() + 600, i: vec![] };
        join(&b, &inv, &root.join("chez-b"), &[format!("tcp://127.0.0.1:{}", dirs[0].1)]).unwrap();
        let p = Paire { root, a, b, dirs, dossier, _arret };
        p.place(!plein);
        share(&p.a, &p.dossier, &idb, "B").unwrap();
        p
    }

    /// B a de la place, ou non.
    fn place(&self, oui: bool) {
        let v = serde_json::json!({ "minDiskFree": { "value": if oui { 0 } else { 100 }, "unit": "%" } });
        self.b.send("PATCH", &format!("/rest/config/folders/{}", enc(&self.dossier)), &v).unwrap();
    }

    fn relire(&self, api: &Api) {
        api.call("POST", &format!("/rest/db/scan?folder={}", enc(&self.dossier)), None, Duration::from_secs(60)).unwrap();
    }

    fn vu_de_a(&self) -> Folder {
        snapshot(&self.a).unwrap().folders.remove(0)
    }
}

/// « Envoi à… » avec de vrais Syncthing : plus de 2 000 fichiers, B hors ligne, fichier ignoré chez B.
/// `SYNCTHING_EXE=… cargo test synchro_envoi_bout_en_bout -- --ignored`
#[test]
#[ignore]
fn synchro_envoi_bout_en_bout() {
    use socle::icons::Icon::*;
    let p = Paire::neuve("envoi-reel", 2600, 4000, true);
    jusque("B sait ce qui lui manque", 120, || p.vu_de_a().retards.first().is_some_and(|r| r.bytes > 10_000_000));
    let mut ea = Ecran::relie(&p.root.join("ecran"), &p.dirs[0].0, p.dirs[0].1);
    println!("A dit : {}", ea.attendre("Envoi à B · "));
    let icone = |e: &Ecran, i: usize| e.app.sync_badge(&p.root.join("d").join(format!("s{:03}", i / 500)).join(format!("f{i:06}.bin"))).map(|b| b.0);
    let compte = |e: &Ecran, x| (0..2600).filter(|i| icone(e, *i) == x).count();
    println!("pastilles : {} en cours, {} sans, {} coches", compte(&ea, Some(Refresh)), compte(&ea, None), compte(&ea, Some(Check)));
    assert_eq!((compte(&ea, Some(Check)), compte(&ea, Some(Refresh)) >= 1900, compte(&ea, None) > 0), (0, true, true), "rien n'est parti : aucune coche");
    p.place(true);
    println!("puis : {}", ea.attendre("À jour · 1 PC connecté"));
    assert_eq!(compte(&ea, Some(Check)), 2600);
    // B ignore un fichier : ce n'est pas un retard, à jour quand même
    set_ignored(&p.b, &p.dossier, "ignore", true).unwrap();
    std::fs::create_dir_all(p.root.join("d").join("ignore")).unwrap();
    std::fs::write(p.root.join("d").join("ignore").join("x.bin"), vec![1u8; 300_000]).unwrap();
    std::fs::write(p.root.join("d").join("suivi.txt"), "x").unwrap();
    p.relire(&p.a);
    jusque("fichier suivi chez B", 60, || p.root.join("chez-b").join("suivi.txt").exists());
    std::thread::sleep(Duration::from_secs(5));
    println!("B ignore un fichier : {:?}", p.vu_de_a().retards);
    assert!(!p.root.join("chez-b").join("ignore").exists());
    assert_eq!(p.vu_de_a().retards, []);
    ea.attendre("À jour · 1 PC connecté");
    // B hors ligne
    shutdown(&p.b);
    println!("puis : {}", ea.attendre("À jour · aucun PC connecté"));
    std::fs::write(p.root.join("d").join("neuf.bin"), vec![3u8; 3 << 20]).unwrap();
    p.relire(&p.a);
    println!("puis : {}", ea.attendre("B hors ligne · 3,0 Mo à envoyer"));
    assert_eq!(ea.app.sync_badge(&p.root.join("d").join("neuf.bin")).unwrap().0, Clock);
    assert_eq!(icone(&ea, 0), Some(Check));
    ensure_running(&p.dirs[1].0, Net::Loopback(p.dirs[1].1)).unwrap();
    println!("puis : {}", ea.attendre("À jour · 1 PC connecté"));
    assert!(p.root.join("chez-b").join("neuf.bin").exists());
    drop(ea);
    shutdown(&p.a);
    shutdown(&p.b);
    jusque("arrêtés", 20, || !p.a.is_up() && !p.b.is_up());
    std::thread::sleep(Duration::from_secs(2));
    let _ = std::fs::remove_dir_all(&p.root);
}

/// Coût du suivi pendant un gros envoi, relu à neuf à chaque fois (avant) ou non (après).
/// `SYNCTHING_EXE=… [FICHIERS=20000] cargo test synchro_gros_envoi -- --ignored --nocapture`
#[test]
#[ignore]
fn synchro_gros_envoi() {
    let n: usize = std::env::var("FICHIERS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let p = Paire::neuve("gros-envoi", n, 2000, true);
    let t = Instant::now();
    jusque("B sait ce qui lui manque", 1500, || p.a.get(&format!("/rest/db/completion?folder={}&device={}", p.dossier, snapshot(&p.b).unwrap().my_id)).unwrap()["needItems"].as_u64().unwrap() >= n as u64);
    println!("{n} fichiers prêts en {:.0} s", t.elapsed().as_secs_f32());
    // envoi lent : le reste change sans arrêt
    p.b.send("PATCH", "/rest/config/options", &serde_json::json!({ "maxRecvKbps": 600, "limitBandwidthInLan": true })).unwrap();
    p.place(true);
    jusque("l'envoi avance", 120, || p.vu_de_a().retards.first().is_some_and(|r| r.bytes < (n as u64 - 100) * 2000));
    for tour in 0..2 {
        for (nom, garde) in [("avant", false), ("après", true)] {
            let (mut suivi, debut, lus) = (Suivi::default(), Instant::now(), LUS.load(std::sync::atomic::Ordering::Relaxed));
            let (mut temps, mut pires) = (Duration::ZERO, vec![]);
            while debut.elapsed().as_secs() < 12 {
                if !garde {
                    suivi = Suivi::default();
                }
                let t = Instant::now();
                let f = snapshot_suivi(&p.a, &mut suivi).unwrap().folders.remove(0);
                assert!(f.retards.len() == 1 && f.partiel, "l'envoi doit durer");
                temps += t.elapsed();
                pires.push(t.elapsed());
                std::thread::sleep(if garde { (t.elapsed() * 4).clamp(Duration::from_millis(300), Duration::from_secs(3)) } else { Duration::from_millis(300) });
            }
            pires.sort();
            let mo = (LUS.load(std::sync::atomic::Ordering::Relaxed) - lus) as f32 / 1048576.0;
            println!("{nom} {tour} : {} lectures en 12 s, médiane {} ms, pire {} ms, {:.0} % du temps, {mo:.1} Mo", pires.len(), pires[pires.len() / 2].as_millis(), pires.last().unwrap().as_millis(), temps.as_secs_f32() / 12.0 * 100.0);
        }
    }
    let root = p.root.clone();
    shutdown(&p.a);
    shutdown(&p.b);
    jusque("arrêtés", 30, || !p.a.is_up() && !p.b.is_up());
    std::thread::sleep(Duration::from_secs(2));
    let _ = std::fs::remove_dir_all(root);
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
        ea.jusqu_a(&format!("fichier de « {n} » chez B"), || std::fs::read_to_string(root.join(format!("{n}-chez-b")).join("commun.txt")).ok() == Some(format!("{n} de A")));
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
    eb.jusqu_a("fichier de B chez A", || root.join("quatre").join("seulement-b.txt").exists());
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
    for (vue, sombre) in ["rejoindre", "recevoir", "attente", "envoi"].into_iter().flat_map(|v| [(v, false), (v, true)]) {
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
                        "envoi" => {
                            e.devices.push(Device { id: "MAX".into(), name: "PC-Max".into(), connected: false });
                            let retard = |qui: &str, relie, bytes| vec![Retard { device: qui.into(), connected: relie, bytes }];
                            (e.folders[0].devices, e.folders[0].retards) = (vec!["MAX".into()], retard("MAX", false, 1_300_000_000));
                            (e.folders[1].devices, e.folders[1].retards) = (vec![LINA.into()], retard(LINA, true, 31_000_000_000));
                            e.folders[1].busy = ["budget.xlsx".to_string(), "itineraire.md".to_string()].into();
                        }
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
