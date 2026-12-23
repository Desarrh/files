//! Mesures avant / après, dans des dossiers créés pour l'occasion. Ignorées par défaut :
//! `CARGO_PROFILE_DEV_OPT_LEVEL=2 cargo test bancs:: -- --ignored --nocapture --test-threads 1`
use crate::app::{Action, App, Settings, Sort};
use crate::ops::{Op, OpEvent, Ops};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Bac(PathBuf);

impl Bac {
    fn neuf(nom: &str) -> Bac {
        let d = std::env::temp_dir().join(format!("files-banc-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Bac(d)
    }
}

impl Drop for Bac {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remplir(d: &Path, n: usize, octets: usize) {
    std::fs::create_dir_all(d).unwrap();
    let b = vec![7u8; octets];
    (0..n).for_each(|i| std::fs::write(d.join(format!("fichier {i:06}.txt")), &b).unwrap());
}

fn appli(ctx: &egui::Context, d: &Path) -> App {
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    App::new(ctx, Settings { tabs: vec![d.to_path_buf()], global_index: false, folder_sizes: false, preview: false, ..Default::default() })
}

/// Une image ; sa durée.
fn image(ctx: &egui::Context, app: &mut App) -> f32 {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
    let t = Instant::now();
    let mut out = ctx.run_ui(raw, |ui| {
        app.tick();
        app.draw(ui);
        app.apply_actions();
    });
    out.textures_delta.clear();
    t.elapsed().as_secs_f32() * 1000.0
}

/// Images jusqu'à `fini` ; la plus longue.
fn pire(ctx: &egui::Context, app: &mut App, fini: impl Fn(&App) -> bool) -> f32 {
    let (t, mut max) = (Instant::now(), 0f32);
    while !fini(app) && t.elapsed().as_secs() < 90 {
        max = max.max(image(ctx, app));
        std::thread::sleep(Duration::from_millis(4));
    }
    max
}

fn mediane(ctx: &egui::Context, app: &mut App) -> f32 {
    let mut v: Vec<f32> = (0..9).map(|_| image(ctx, app)).collect();
    v.sort_by(f32::total_cmp);
    v[4]
}

fn faire(op: Op) -> f32 {
    let ops = Ops::new(&egui::Context::default());
    let t = Instant::now();
    ops.submit(op);
    loop {
        if let OpEvent::Finished(f) = ops.rx.recv_timeout(Duration::from_secs(300)).unwrap() {
            assert!(f.errors.is_empty(), "{:?}", f.errors);
            return t.elapsed().as_secs_f32();
        }
    }
}

#[test]
#[ignore]
fn banc_copie_et_renommage() {
    let b = Bac::neuf("copie");
    remplir(&b.0.join("src"), 10_000, 2048);
    let mut v: Vec<f32> = (0..3).map(|i| {
        let dst = b.0.join(format!("dst{i}"));
        std::fs::create_dir_all(&dst).unwrap();
        faire(Op::Copy { srcs: vec![b.0.join("src")], dst })
    }).collect();
    v.sort_by(f32::total_cmp);
    println!("O1 copie 10 000 x 2 Ko : {:.2} s (3 tours : {v:.2?})", v[1]);
    let noms = |a: &str| (0..4000).map(|i| b.0.join("dst0/src").join(format!("{a} {i:06}.txt"))).collect::<Vec<_>>();
    let mut v = vec![];
    for (de, vers) in [("fichier", "photo"), ("photo", "voyage"), ("voyage", "image")] {
        v.push(faire(Op::Rename(noms(de).into_iter().zip(noms(vers)).collect())));
    }
    v.sort_by(f32::total_cmp);
    println!("O9 renommage de 4 000 : {:.2} s (3 tours : {v:.2?})", v[1]);
}

#[test]
#[ignore]
fn banc_rafale() {
    for n in [500, 2000, 5000, 12_000] {
        let b = Bac::neuf("rafale");
        let ctx = egui::Context::default();
        let mut app = appli(&ctx, &b.0);
        pire(&ctx, &mut app, |a| !a.tab().loading);
        (0..5).for_each(|_| { image(&ctx, &mut app); });
        // tout arrive pendant que la fenêtre ne dessine pas (réduite, ou derrière)
        remplir(&b.0, n, 10);
        std::thread::sleep(Duration::from_millis(300));
        let t = Instant::now();
        let max = pire(&ctx, &mut app, |a| a.tab().view.len() == n);
        println!("O2 {n} fichiers d'un coup : image la plus longue {max:.0} ms, liste juste en {} ms ({} affichés)", t.elapsed().as_millis(), app.tab().view.len());
    }
}

#[test]
#[ignore]
fn banc_images() {
    for n in [3000, 100_000] {
        let b = Bac::neuf("images");
        remplir(&b.0, n, 0);
        let ctx = egui::Context::default();
        let mut app = appli(&ctx, &b.0);
        pire(&ctx, &mut app, |a| a.tab().view.len() == n);
        println!("O4 {n} fichiers, rien de choisi : {:.1} ms par image", mediane(&ctx, &mut app));
        let p = app.tab().entry(3).unwrap().path.clone();
        app.apply(Action::Select { path: p, ctrl: false, shift: false });
        image(&ctx, &mut app);
        println!("O3 {n} fichiers, un choisi : {:.1} ms par image", mediane(&ctx, &mut app));
        app.apply(Action::SelectAll);
        let premiere = image(&ctx, &mut app);
        println!("O3 {n} fichiers, tous choisis : {:.1} ms par image (la première : {premiere:.0} ms)", mediane(&ctx, &mut app));
        app.apply(Action::ClearSel);
        image(&ctx, &mut app);
        for tri in [Sort::Name, Sort::Modified] {
            app.apply(Action::Sort(tri));
            image(&ctx, &mut app);
            let mut v = vec![];
            for i in 0..5 {
                let nom = format!("fichier 0015{i:02}b {}.txt", tri as u8);
                std::fs::write(b.0.join(&nom), b"x").unwrap();
                v.push(pire(&ctx, &mut app, |a| a.tab().entries.iter().any(|e| e.name == nom)));
                (0..3).for_each(|_| v.push(image(&ctx, &mut app)));
            }
            println!("O5 {n} fichiers, un créé (tri {}) : image la plus longue {:.0} ms", tri as u8, v.iter().fold(0f32, |a, b| a.max(*b)));
        }
        (0..1000).for_each(|i| std::fs::write(b.0.join(format!("fichier {i:06}.txt")), b"xx").unwrap());
        std::thread::sleep(Duration::from_millis(300));
        let t = Instant::now();
        let max = pire(&ctx, &mut app, |a| t.elapsed().as_millis() > 1500 && a.tab().entries.iter().filter(|e| e.size == 2).count() == 1000);
        println!("O5 {n} fichiers, 1 000 modifiés : image la plus longue {max:.0} ms");
    }
}

fn memoire() -> u64 {
    use std::os::windows::process::CommandExt;
    let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-Process -Id {}).PrivateMemorySize64", std::process::id())]).creation_flags(0x0800_0000).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0)
}

#[test]
#[ignore]
fn banc_vignettes() {
    let b = Bac::neuf("vignettes");
    for i in 0..900u32 {
        let img = image::RgbImage::from_fn(640, 480, |x, y| image::Rgb([(x + i) as u8, (y * 2) as u8, i as u8]));
        img.save(b.0.join(format!("photo {i:04}.jpg"))).unwrap();
    }
    unsafe { std::env::set_var("SOCLE_TEST", "1") };
    crate::app::app_name();
    let ctx = egui::Context::default();
    let mut t = crate::thumbs::Thumbs::new(&ctx);
    // (les pixels des textures vivent dans le moteur de rendu, comme dans l'appli)
    let mut rendu = egui_software_backend::EguiSoftwareRender::new(egui_software_backend::ColorFieldOrder::Bgra);
    let mut px = vec![[0u8; 4]; 64 * 64];
    let (avant, mut max, mut redemandees) = (memoire(), 0, 0);
    let mut vues = std::collections::HashSet::new();
    for tour in 0..2 {
        // 40 photos à l'écran, de page en page, puis retour en arrière
        let pages: Vec<u32> = if tour == 0 { (0..22).collect() } else { (12..22).rev().collect() };
        for page in pages {
            let ids: Vec<PathBuf> = (page * 40..page * 40 + 40).map(|i| b.0.join(format!("photo {i:04}.jpg"))).collect();
            let debut = Instant::now();
            loop {
                let mut out = ctx.run_ui(Default::default(), |_| {
                    t.poll(&ctx);
                });
                rendu.render(&mut egui_software_backend::BufferMutRef::new(&mut px[..], 64, 64), &[], &out.textures_delta, 1.0);
                out.textures_delta.clear();
                let pretes = ids.iter().filter(|p| t.get(p, 320).is_some()).count();
                if debut.elapsed().as_millis() < 2 {
                    redemandees += ids.iter().filter(|p| vues.contains(*p)).count() - if tour == 1 { pretes } else { 0 };
                }
                if pretes == 40 || debut.elapsed().as_secs() > 20 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
            vues.extend(ids);
            if page % 4 == 1 {
                max = max.max(memoire());
            }
        }
    }
    println!("O6 900 photos parcourues puis 400 revues : +{} Mo au plus, {redemandees} redemandées", (max.saturating_sub(avant)) >> 20);
}
