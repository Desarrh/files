#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

/// Plus petite fenêtre où tout tient encore (texte à 130 % compris).
pub const MIN_W: f32 = 640.0;
pub const MIN_H: f32 = 480.0;

mod api;
mod app;
#[cfg(test)]
mod bancs;
mod bloque;
mod bursts;
mod coffre;
mod coffre_ui;
mod commands;
mod commentaires;
mod copie;
mod corbeille;
mod extras;
mod filtre;
mod fsx;
mod git;
mod index;
mod mesure;
mod occupe;
mod ops;
mod partage;
mod partage_ui;
mod places;
mod recents;
#[cfg(windows)]
mod shellwin;
mod sizes;
mod sysicons;
mod spacemap;
mod synchro;
mod synchro_ui;
mod dates;
mod doublons;
mod doublons_ui;
mod telephone;
mod telephone_ui;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fichiers;
#[cfg(test)]
mod tests_synchro;
mod thumbs;
mod ui;
mod viewer;
mod winx;

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::num::NonZeroU32;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

/// Rendu sans GPU, comme les explorateurs Linux légers (PCManFM, Thunar) :
/// egui dessine sur le processeur, softbuffer copie l'image dans la fenêtre (GDI).
/// Pas de contexte OpenGL/DirectX ⇒ pas des ~150 Mo que réserve le pilote graphique.
struct Gfx {
    window: Rc<Window>,
    egui: egui_winit::State,
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    /// Partagé avec le socle, qui repose l'interface sur le fond quand la fenêtre bouge.
    renderer: Rc<RefCell<EguiSoftwareRender>>,
}

enum UserEvent {
    /// Redessiner la fenêtre de ce contexte (numéro de la fenêtre ; 0 : la première).
    RepaintAt(u64, Instant),
    /// Copper demande la fermeture, pour mettre Files à jour.
    Quitter,
    /// Demande d'un agent (`--api`) : tube de réponse, JSON.
    Api(String, String),
    /// Files relancé : dossier ou fichier à ouvrir (vide : au premier plan).
    Ouvrir(String),
}

/// Une fenêtre : son contexte egui, son état, son rendu. Toutes vivent dans le même processus et
/// sur le même fil : un seul index, une seule synchro, un seul enregistrement des réglages.
struct Fenetre {
    ctx: egui::Context,
    gfx: Gfx,
    app: app::App,
    next_repaint: Option<Instant>,
    /// Fenêtre inscrite auprès du Shell (« Afficher dans le dossier »), si explorateur par défaut.
    shellwin: Option<shellwin::ShellWin>,
}

impl Fenetre {
    fn paint(&mut self, started: &mut bool, mesure: &mut Option<mesure::Mesure>) {
        let (gfx, app) = (&mut self.gfx, &mut self.app);
        let size = gfx.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let debut = Instant::now();
        if let Some(m) = mesure.as_mut() {
            let centre = egui::pos2(size.width as f32 / 2.0, size.height as f32 / 2.0) / gfx.window.scale_factor() as f32;
            m.avant(gfx.egui.egui_input_mut(), centre);
        }

        let mut raw = gfx.egui.take_egui_input(&gfx.window);
        // Mode test : la fenêtre invisible n'a jamais le focus, le socle le simule pour egui.
        socle::testmode::prepare_input(&mut raw);
        let mut out = self.ctx.run_ui(raw, |ui| {
            app.tick();
            app.handle_keys();
            app.draw(ui);
            app.apply_actions();
        });
        gfx.egui.handle_platform_output(&gfx.window, out.platform_output);
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);

        if gfx.surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buf) = gfx.surface.buffer_mut() else { return };
        // Fond d'image et panneaux de verre (ou couleur unie), puis egui dessine par-dessus.
        app.hab.composer(&self.ctx, &mut buf, w.get() as usize, h.get() as usize);
        {
            let px: &mut [[u8; 4]] = bytemuck::cast_slice_mut(&mut buf[..]);
            let mut target = BufferMutRef::new(px, w.get() as usize, h.get() as usize);
            gfx.renderer.borrow_mut().render(&mut target, &prims, &out.textures_delta, out.pixels_per_point);
            out.textures_delta.clear(); // appliquées (egui 0.37 le vérifie en débogage)
        }
        let _ = buf.present();
        if let Some(m) = mesure.as_mut() {
            if m.apres(debut, app) {
                gfx.window.request_redraw();
            }
        }
        // 1re image affichée : la version (peut-être à l'essai après une mise à jour) est validée.
        if !*started {
            *started = true;
            // Banc du glisser-déposer (mode test seulement, voir shellwin::banc_drop).
            if let (Some(_), Some(f)) = (shellwin::banc_journal(), std::env::var_os("EXPLORATEUR_BANC_DEPOT")) {
                let r = shellwin::banc_drop(app.hwnd, std::path::Path::new(&f));
                shellwin::banc_log(&format!("dépôt OLE {:?} : {r:?}", f));
            }
            if socle::update::confirm_started() {
                // l'autre nom livré à côté (`Explorateur.exe`) suit la nouvelle version
                std::thread::spawn(|| socle::update::accorder_copies(&["Files.exe", "Explorateur.exe"]));
            }
        }

        // Explorateur par défaut : la fenêtre s'annonce au Shell avec le dossier de l'onglet actif,
        // pour que « Afficher dans le dossier » (SHOpenFolderAndSelectItems) la trouve (issue #2).
        // Jamais en mode test (sauf banc, voir shellwin::banc_journal) ; l'inscription tourne sur un thread.
        if (app.is_default && !socle::testmode::enabled()) || shellwin::banc_journal().is_some() {
            let sw = self.shellwin.get_or_insert_with(|| {
                let (tx, ctx) = (app.inbox_tx.clone(), self.ctx.clone());
                shellwin::ShellWin::start(
                    app.hwnd,
                    std::sync::Arc::new(move |p: std::path::PathBuf| {
                        shellwin::banc_log(&format!("SelectItem {}", p.display()));
                        let _ = tx.send(p.to_string_lossy().into_owned());
                        ctx.request_repaint();
                    }),
                )
            });
            sw.set_folder(&app.tab().path);
        } else {
            self.shellwin = None; // (retire l'inscription si le réglage vient d'être désactivé)
        }

        // Glisser des fichiers vers le Bureau, Discord, une autre fenêtre de Files… (glisser-déposer
        // OLE de Windows ; nos autres fenêtres reçoivent le dépôt comme celui de n'importe quelle appli)
        if let Some(paths) = app.drag_out.take() {
            if let Err(e) = winx::drag_files(app.hwnd, &paths) {
                app.toast(socle::tr!("Glisser impossible : {e}", e = e), true);
            }
            // Le bouton a été relâché pendant le glisser Windows : on prévient egui.
            let input = gfx.egui.egui_input_mut();
            if let Some(pos) = self.ctx.input(|i| i.pointer.latest_pos()) {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                });
            }
            input.events.push(egui::Event::PointerGone);
            gfx.window.request_redraw();
        }

        // Menu clic droit natif de Windows (bloquant tant qu'il est ouvert, comme dans l'Explorateur).
        if let Some(paths) = app.native_menu.take() {
            if let Err(e) = winx::native_context_menu(app.hwnd, &paths) {
                app.toast(socle::tr!("Menu Windows indisponible : {e}", e = e), true);
            }
            gfx.window.request_redraw();
        }

        // Un dossier ouvert depuis ailleurs (Win+E, Bureau…) : on passe au premier plan.
        if std::mem::take(&mut app.bring_front) && !socle::testmode::enabled() {
            gfx.window.set_minimized(false);
            gfx.window.focus_window();
            // Windows refuse souvent le premier plan à une appli qui n'a pas reçu le dernier clic
            // (issue #1) : on s'accroche un instant au fil de la fenêtre au premier plan.
            winx::force_foreground(app.hwnd);
        }
    }

    fn taille(&self) -> (f32, f32) {
        let s = self.gfx.window.inner_size().to_logical::<f32>(self.gfx.window.scale_factor());
        (s.width, s.height)
    }
}

struct Runner {
    proxy: EventLoopProxy<UserEvent>,
    /// La première enregistre les réglages, suit la synchro et cherche les mises à jour ; si on la
    /// ferme, la suivante prend sa place.
    fenetres: Vec<Fenetre>,
    /// Dernière fenêtre utilisée (numéro) : reçoit ce qui vient d'ailleurs.
    active: u64,
    /// Réglages communs tels que toutes les fenêtres les connaissent.
    communs: serde_json::Map<String, serde_json::Value>,
    /// Réglages mal lus : à dire dans la première fenêtre.
    souci: Option<String>,
    settings: Option<app::Settings>,
    /// Instance principale : écoute les instances suivantes une fois l'app créée.
    instance: Option<socle::instance::Instance>,
    /// 1re image affichée (voir `socle::update::confirm_started`).
    started: bool,
    /// Banc de mesure (mode test + `EXPLORATEUR_MESURE`).
    mesure: Option<mesure::Mesure>,
}

impl Runner {
    /// Crée une fenêtre ; `faire` construit son état une fois le contexte prêt.
    fn ouvrir(&mut self, el: &ActiveEventLoop, taille: Option<(f32, f32)>, devant: bool, faire: impl FnOnce(&egui::Context, &[Fenetre]) -> app::App) {
        let (w, h) = taille.unwrap_or((1280.0, 800.0));
        let attrs = Window::default_attributes()
            .with_title("Files")
            .with_inner_size(LogicalSize::new(w.max(MIN_W), h.max(MIN_H)))
            .with_min_inner_size(LogicalSize::new(MIN_W, MIN_H))
            .with_window_icon(window_icon());
        // Mode test (règle n° 0) : fenêtre créée invisible et sans focus, puis rendue transparente.
        let test = socle::testmode::enabled();
        let attrs = if test { attrs.with_visible(false).with_active(false) } else { attrs.with_active(devant) };
        let window = match el.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(_) if !self.fenetres.is_empty() => return, // (la première est indispensable, pas les autres)
            Err(e) => panic!("création de la fenêtre : {e}"),
        };
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let hwnd = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(w)) => w.hwnd.get(),
            _ => 0,
        };
        if test && hwnd != 0 {
            socle::testmode::hide(hwnd);
        }
        let context = softbuffer::Context::new(window.clone()).expect("softbuffer");
        let surface = softbuffer::Surface::new(&context, window.clone()).expect("surface");
        let ctx = egui::Context::default();
        let egui = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &*window, Some(window.scale_factor() as f32), None, Some(8192));
        let renderer = Rc::new(RefCell::new(EguiSoftwareRender::new(ColorFieldOrder::Bgra)));
        let mut app = faire(&ctx, &self.fenetres);
        let (proxy, id) = (self.proxy.clone(), app.id);
        ctx.set_request_repaint_callback(move |info| {
            let _ = proxy.send_event(UserEvent::RepaintAt(id, Instant::now() + info.delay));
        });
        // Coffre : Windows Hello se rattache à la fenêtre ; fermeture au verrouillage et à la veille.
        app.hwnd = hwnd;
        app.ops.hwnd.store(hwnd, std::sync::atomic::Ordering::Relaxed);
        app.hab.set_fenetre(hwnd);
        let r = renderer.clone();
        app.hab.suivre(move |px, w, h| {
            if let Ok(mut r) = r.try_borrow_mut() {
                r.blit_canvas_to_buffer(&mut BufferMutRef::new(bytemuck::cast_slice_mut(px), w, h));
            }
        });
        coffre::veille::surveiller(hwnd);
        window.request_redraw();
        if devant {
            self.active = id;
        }
        self.fenetres.push(Fenetre { ctx, gfx: Gfx { window, egui, _context: context, surface, renderer }, app, next_repaint: None, shellwin: None });
    }

    fn rang(&self, id: WindowId) -> Option<usize> {
        self.fenetres.iter().position(|f| f.gfx.window.id() == id)
    }

    /// Rang de la dernière fenêtre utilisée.
    fn rang_actif(&self) -> usize {
        self.fenetres.iter().position(|f| f.app.id == self.active).unwrap_or(0)
    }

    /// Après une image (ou une demande extérieure) : réglages partagés, fenêtres demandées ou
    /// fermées.
    fn apres(&mut self, el: &ActiveEventLoop, i: usize) {
        if self.fenetres[i].app.quitter {
            el.exit(); // (`exiting` ferme le coffre et enregistre)
            return;
        }
        let neufs = self.fenetres[i].app.changements(&mut self.communs);
        if !neufs.is_empty() {
            let (avant, reste) = self.fenetres.split_at_mut(i);
            let (source, apres) = reste.split_first_mut().expect("fenêtre i");
            avant.iter_mut().chain(apres).for_each(|f| f.app.recevoir_reglages(&neufs, &source.app));
        }
        if let Some(on) = self.fenetres[i].app.sync_demandee.take() {
            self.fenetres[0].app.set_sync(on);
            self.fenetres[0].gfx.window.request_redraw();
        }
        if i == 0 {
            let (premiere, autres) = self.fenetres.split_at_mut(1);
            for f in autres {
                f.app.suivre_synchro(&premiere[0].app);
            }
        }
        if self.fenetres.len() > 1 || !self.fenetres[0].app.s.fenetres.is_empty() {
            self.noter_fenetres();
        }
        for d in std::mem::take(&mut self.fenetres[i].app.demandes_fenetres) {
            let taille = Some(self.fenetres[i].taille());
            self.ouvrir(el, taille, d.devant, |ctx, autres| {
                let s = &autres[i].app.s;
                let f = app::AutreFenetre { tabs: vec![d.dossier], grid: s.grid, space_map: false, dev: false, ..Default::default() };
                let mut app = app::App::seconde(ctx, &autres[0].app, f);
                app.id = d.id;
                if let Some(p) = d.montrer {
                    app.apply(app::Action::ShowInFolder(p));
                }
                app
            });
        }
        if std::mem::take(&mut self.fenetres[i].app.fermer) && self.fenetres.len() > 1 {
            self.fermer(i);
        }
    }

    /// Retient les autres fenêtres dans les réglages de la première, pour les rouvrir.
    fn noter_fenetres(&mut self) {
        let autres: Vec<_> = self.fenetres[1..].iter().map(|f| f.app.etat_fenetre(Some(f.taille()))).collect();
        let premiere = &mut self.fenetres[0];
        if premiere.app.s.fenetres != autres {
            premiere.app.s.fenetres = autres;
            premiere.ctx.request_repaint(); // (enregistré à sa prochaine image)
        }
    }

    /// La croix. Une opération en cours : la fenêtre demande quoi en faire.
    fn demander_fermeture(&mut self, el: &ActiveEventLoop, i: usize) {
        let seule = self.fenetres.len() == 1;
        let f = &mut self.fenetres[i];
        if !f.app.travaille(seule) {
            return self.fermer_vraiment(el, i);
        }
        if f.app.fermeture != app::Fermeture::Arret {
            f.app.ops.rate.store(false, std::sync::atomic::Ordering::SeqCst);
            f.app.fermeture = app::Fermeture::Question;
            winx::restore_no_activate(f.app.hwnd);
            f.gfx.window.request_redraw();
        }
    }

    fn fermer_vraiment(&mut self, el: &ActiveEventLoop, i: usize) {
        if self.fenetres.len() > 1 {
            self.fenetres[i].app.bursts.fermer();
            return self.fermer(i);
        }
        self.save();
        el.exit();
    }

    /// Fermeture en attente : l'opération est-elle finie ? (ici et non au dessin : une fenêtre
    /// réduite ne se dessine pas)
    fn suivre_fermeture(&mut self, el: &ActiveEventLoop, i: usize) {
        let seule = self.fenetres.len() == 1;
        let f = &mut self.fenetres[i];
        let etat = f.app.fermeture;
        if etat == app::Fermeture::Attend && f.gfx.window.is_minimized() == Some(false) && !socle::testmode::enabled() {
            f.gfx.window.set_minimized(true);
        }
        if etat == app::Fermeture::Non || f.app.travaille(seule) {
            return;
        }
        // Échec : la fenêtre reste, avec son message.
        if etat != app::Fermeture::Arret && f.app.ops.rate.swap(false, std::sync::atomic::Ordering::SeqCst) {
            f.app.fermeture = app::Fermeture::Non;
            if etat == app::Fermeture::Attend {
                winx::BarreTaches::erreur(f.app.hwnd);
                f.app.barre_rouge = true;
            }
            f.gfx.window.request_redraw();
            return;
        }
        self.fermer_vraiment(el, i);
    }

    /// Ferme une fenêtre (pas la dernière : c'est l'appli qui se ferme alors).
    fn fermer(&mut self, i: usize) {
        let f = self.fenetres.remove(i);
        if i == 0 {
            let suivante = &mut self.fenetres[0];
            suivante.app.succeder(f.app);
            suivante.gfx.window.request_redraw();
        }
        if !self.fenetres.iter().any(|f| f.app.id == self.active) {
            self.active = self.fenetres[0].app.id;
        }
        self.noter_fenetres();
    }

    fn save(&mut self) {
        if self.fenetres.is_empty() {
            return;
        }
        self.noter_fenetres();
        let taille = self.fenetres[0].taille();
        self.fenetres[0].app.flush_settings(Some(taille));
    }
}

impl ApplicationHandler<UserEvent> for Runner {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.fenetres.is_empty() {
            return;
        }
        let s = self.settings.take().unwrap_or_default();
        // (lancé sur un dossier précis : lui seul, comme pour les onglets)
        let seul = !s.plusieurs_fenetres || app::arg_path(socle::update::arguments()).is_some();
        let autres = if seul { vec![] } else { s.fenetres.clone() };
        self.ouvrir(el, s.window, true, |ctx, _| app::App::new(ctx, s));
        let premiere = &mut self.fenetres[0].app;
        if let Some(m) = self.souci.take() {
            premiere.toast(m, true);
        }
        if let Ok(serde_json::Value::Object(m)) = serde_json::to_value(premiere.settings_for_save()) {
            self.communs = m;
        }
        for f in autres {
            self.ouvrir(el, f.window, false, |ctx, deja| app::App::seconde(ctx, &deja[0].app, f));
        }
        // Une 2ᵉ instance transmet son dossier par le tube du socle (< 1 ms, 0 % CPU au repos).
        if let Some(inst) = self.instance.take() {
            let proxy = self.proxy.clone();
            inst.listen(move |args| {
                let _ = proxy.send_event(match api::recue(&args) {
                    Some((tube, json)) => UserEvent::Api(tube, json),
                    None => UserEvent::Ouvrir(args.into_iter().next().unwrap_or_default()),
                });
            });
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(i) = self.rang(id) else { return };
        let f = &mut self.fenetres[i];
        let resp = f.gfx.egui.on_window_event(&f.gfx.window, &event);
        let mut relire = false;
        match event {
            WindowEvent::CloseRequested => self.demander_fermeture(el, i),
            WindowEvent::RedrawRequested => {
                let mesure = if i == 0 { &mut self.mesure } else { &mut None };
                f.paint(&mut self.started, mesure);
                self.apres(el, i);
            }
            // fond « Windows » : le fond d'écran reste à sa place quand la fenêtre bouge
            WindowEvent::Moved(_) if f.app.hab.suit_le_bureau() => f.gfx.window.request_redraw(),
            _ => {
                if matches!(event, WindowEvent::Focused(true)) {
                    self.active = f.app.id;
                    relire = true;
                    // (fenêtre rouverte avant la fin : la question revient)
                    if f.app.fermeture == app::Fermeture::Attend {
                        f.app.fermeture = app::Fermeture::Question;
                    }
                }
                if resp.repaint {
                    f.gfx.window.request_redraw();
                }
            }
        }
        if relire {
            self.fenetres[0].app.relire_reglages();
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::RepaintAt(id, t) => {
                // (fenêtre fermée entre-temps : un travail commun a fini, la première en profite)
                let i = self.fenetres.iter().position(|f| f.app.id == id).unwrap_or(0);
                let Some(f) = self.fenetres.get_mut(i) else { return };
                if t <= Instant::now() {
                    f.gfx.window.request_redraw();
                } else {
                    f.next_repaint = Some(f.next_repaint.map_or(t, |n| n.min(t)));
                }
            }
            UserEvent::Quitter => {
                if socle::arret::en_cours() {
                    // Windows s'éteint (il attend 4,5 s) : la copie s'arrête proprement, sans question.
                    self.fenetres.iter().for_each(|f| f.app.ops.arreter());
                    let fin = Instant::now() + Duration::from_secs(3);
                    while self.fenetres.iter().any(|f| f.app.ops.occupe()) && Instant::now() < fin {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    el.exit();
                } else if !occupe::en_cours() {
                    // (une copie vient de commencer : on reste, Copper remet sa mise à jour à plus tard)
                    el.exit();
                }
            }
            UserEvent::Api(tube, json) if !self.fenetres.is_empty() => {
                let actif = self.rang_actif();
                let mut apps: Vec<&mut app::App> = self.fenetres.iter_mut().map(|f| &mut f.app).collect();
                api::repondre(tube, api::repondre_a(&mut apps, actif, &json));
                for f in &self.fenetres {
                    if f.app.bring_front {
                        winx::restore_no_activate(f.app.hwnd);
                    }
                    f.gfx.window.request_redraw();
                }
                // (une fenêtre réduite ne se dessine pas : sa demande n'attend pas son retour)
                self.apres(el, actif);
            }
            UserEvent::Ouvrir(quoi) if !self.fenetres.is_empty() => {
                let i = self.rang_actif();
                let f = &mut self.fenetres[i];
                let p = fsx::chemin_saisi(&quoi);
                f.app.fermeture = app::Fermeture::Non; // (on s'en sert de nouveau)
                // Sans onglets, chaque ouverture a sa fenêtre (« au premier plan » seul : rien à ouvrir)
                if !f.app.s.onglets && p.exists() {
                    let (dossier, montrer) = if p.is_file() { (p.parent().map(Into::into).unwrap_or_default(), Some(p)) } else { (p, None) };
                    f.app.fenetre_pour(dossier, montrer, true);
                    self.apres(el, i);
                    return;
                }
                let _ = f.app.inbox_tx.send(quoi);
                // Réduite, la fenêtre ne se dessine plus, donc ne traite rien : « Afficher dans
                // le dossier » attendrait 20 s qu'elle s'inscrive pour ce dossier (issue #2).
                // On la rouvre sans l'activer ; le premier plan suit (sauf en mode test).
                winx::restore_no_activate(f.app.hwnd);
                f.gfx.window.request_redraw();
            }
            UserEvent::Api(..) | UserEvent::Ouvrir(_) => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        for i in (0..self.fenetres.len()).rev() {
            self.suivre_fermeture(el, i);
        }
        let now = Instant::now();
        for f in &mut self.fenetres {
            if f.next_repaint.is_some_and(|t| t <= now) {
                f.next_repaint = None;
                f.gfx.window.request_redraw();
            }
        }
        // (envoi au téléphone, commit… : ils ne préviennent pas tous en finissant)
        let ferme = self.fenetres.iter().any(|f| f.app.fermeture != app::Fermeture::Non).then(|| now + std::time::Duration::from_secs(1));
        el.set_control_flow(match self.fenetres.iter().filter_map(|f| f.next_repaint).chain(ferme).min() {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        coffre::fermer();
        self.save();
        for f in &mut self.fenetres {
            f.app.bursts.fermer();
            f.shellwin = None;
        }
    }
}

fn window_icon() -> Option<winit::window::Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/icon64.png")).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    winit::window::Icon::from_rgba(img.into_raw(), w, h).ok()
}

fn main() {
    // Interface pour agents : répond puis s'arrête, sans toucher à rien d'autre.
    let args = socle::update::arguments();
    if let Some(i) = args.iter().position(|a| a == "--api") {
        let app = if socle::testmode::enabled() { "FilesTest" } else { app::APP };
        std::process::exit(api::client(app, args.get(i + 1).map(String::as_str)));
    }
    // Journal de plantage (%APPDATA%\Files\crash.log) et nettoyage d'une mise à jour.
    if socle::testmode::enabled() {
        socle::testmode::low_priority();
    }
    #[cfg(windows)]
    shellwin::banc_log(&format!("main pid={} {:?}", std::process::id(), std::env::args().skip(1).collect::<Vec<_>>()));
    socle::crash::install(app::app_name(), env!("CARGO_PKG_VERSION"));
    // Mise à jour à l'essai : si cette version plante, ou démarre 2 fois sans afficher sa 1re
    // image, l'ancienne est remise en place et relancée (et la version ratée n'est plus proposée).
    // Ouverture de session (clé « Exécuter ») : relance la synchro si elle est activée, sans
    // fenêtre, puis s'arrête. Avant la mise à jour à l'essai : ce lancement n'est pas un démarrage.
    // Serveur des liens d'envoi, sans fenêtre (lancé par l'explorateur ou à l'ouverture de session).
    let args = socle::update::arguments();
    if args.iter().any(|a| a == "--partage") {
        partage::run_background();
        return;
    }
    if args.iter().any(|a| a == "--synchro") {
        // (Syncthing est un processus à part ; tout ce qui est écrit ici l'est d'un bloc)
        socle::copper::ecouter(|| std::process::exit(0));
        if app::Settings::load().sync {
            let _ = synchro::ensure_running(&synchro::dir(), synchro::Net::Internet);
        }
        return;
    }
    socle::update::rollback_on_panic();
    if socle::update::startup() == socle::update::Startup::RolledBack {
        return;
    }
    socle::update::cleanup_old(); // (ne supprime rien pendant l'essai)
    // Relancé par une mise à jour : l'ancienne instance est en train de se fermer.
    // Relancé par une mise à jour : le socle ≥ 0.1.4 gère l'ancienne instance qui se ferme.
    let after_update = socle::update::is_after_update();
    // Déjà ouvert ? Le dossier (ou un fichier, montré dans son dossier) part à la fenêtre existante
    // (nouvel onglet) et on s'arrête.
    // Secours : remettre l'Explorateur Windows par défaut, sans ouvrir de fenêtre.
    if args.iter().any(|a| a == "--retablir-explorateur") {
        winx::default_explorer::disable();
        return;
    }
    let dir_arg: Vec<String> = app::arg_path(args).filter(|a| std::path::Path::new(a).exists()).into_iter().collect();
    // (après une mise à jour, la nouvelle fenêtre démarre même si l'ancienne tient encore le mutex)
    let mut instance = None;
    match socle::instance::start(app::app_name(), &dir_arg) {
        socle::instance::Start::Forwarded if !after_update => {
            #[cfg(windows)]
            shellwin::banc_log(&format!("2e instance : {dir_arg:?} transmis"));
            return;
        }
        socle::instance::Start::Primary(i) => instance = Some(i),
        _ => {}
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("boucle d’événements");
    let proxy = event_loop.create_proxy();
    let p3 = proxy.clone();
    socle::copper::ecouter(move || {
        let _ = p3.send_event(UserEvent::Quitter);
    });
    // Index et synchro survivent à la fenêtre qui les a lancés : ils réveillent la première.
    let commun = egui::Context::default();
    let p2 = proxy.clone();
    commun.set_request_repaint_callback(move |info| {
        let _ = p2.send_event(UserEvent::RepaintAt(0, Instant::now() + info.delay));
    });
    let _ = app::CTX_COMMUN.set(commun);
    let (mut settings, souci) = app::Settings::lire();
    let mesure = mesure::Mesure::depuis_env();
    if let Some(m) = &mesure {
        m.regler(&mut settings);
    }
    // Langue de l'interface (avant la 1re image) : celle des réglages, sinon celle de Windows.
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], &settings.langue);
    let mut runner = Runner { proxy, fenetres: vec![], active: 0, communs: Default::default(), settings: Some(settings), souci, instance, started: false, mesure };
    let _ = event_loop.run_app(&mut runner);
}
