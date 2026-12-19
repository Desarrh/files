#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

/// Plus petite fenêtre où tout tient encore (texte à 130 % compris).
pub const MIN_W: f32 = 640.0;
pub const MIN_H: f32 = 480.0;

mod api;
mod app;
mod bloque;
mod bursts;
mod coffre;
mod coffre_ui;
mod commands;
mod commentaires;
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
mod thumbs;
mod ui;
mod viewer;
mod winx;

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::num::NonZeroU32;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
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
    RepaintAt(Instant),
    /// Copper demande la fermeture, pour mettre Files à jour.
    Quitter,
    /// Demande d'un agent (`--api`) : tube de réponse, JSON.
    Api(String, String),
}

struct Runner {
    ctx: egui::Context,
    proxy: EventLoopProxy<UserEvent>,
    gfx: Option<Gfx>,
    app: Option<app::App>,
    settings: Option<app::Settings>,
    next_repaint: Option<Instant>,
    /// Instance principale : écoute les instances suivantes une fois l'app créée.
    instance: Option<socle::instance::Instance>,
    /// 1re image affichée (voir `socle::update::confirm_started`).
    started: bool,
    /// Fenêtre inscrite auprès du Shell (« Afficher dans le dossier »), si explorateur par défaut.
    #[cfg(windows)]
    shellwin: Option<shellwin::ShellWin>,
    /// Banc de mesure (mode test + `EXPLORATEUR_MESURE`).
    mesure: Option<mesure::Mesure>,
}

impl Runner {
    fn paint(&mut self) {
        let (Some(gfx), Some(app)) = (self.gfx.as_mut(), self.app.as_mut()) else { return };
        let size = gfx.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let debut = Instant::now();
        if let Some(m) = self.mesure.as_mut() {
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
        if let Some(m) = self.mesure.as_mut() {
            if m.apres(debut, app) {
                gfx.window.request_redraw();
            }
        }
        // 1re image affichée : la version (peut-être à l'essai après une mise à jour) est validée.
        if !self.started {
            self.started = true;
            // Banc du glisser-déposer (mode test seulement, voir shellwin::banc_drop).
            #[cfg(windows)]
            if let (Some(_), Some(f)) = (shellwin::banc_journal(), std::env::var_os("EXPLORATEUR_BANC_DEPOT")) {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = gfx.window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        let r = shellwin::banc_drop(w.hwnd.get(), std::path::Path::new(&f));
                        shellwin::banc_log(&format!("dépôt OLE {:?} : {r:?}", f));
                    }
                }
            }
            if socle::update::confirm_started() {
                // l'autre nom livré à côté (`Explorateur.exe`) suit la nouvelle version
                std::thread::spawn(|| socle::update::accorder_copies(&["Files.exe", "Explorateur.exe"]));
            }
        }

        // Explorateur par défaut : la fenêtre s'annonce au Shell avec le dossier de l'onglet actif,
        // pour que « Afficher dans le dossier » (SHOpenFolderAndSelectItems) la trouve (issue #2).
        // Jamais en mode test (sauf banc, voir shellwin::banc_journal) ; l'inscription tourne sur un thread.
        #[cfg(windows)]
        if (app.is_default && !socle::testmode::enabled()) || shellwin::banc_journal().is_some() {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if self.shellwin.is_none() {
                if let Ok(h) = gfx.window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        let (tx, ctx) = (app.inbox_tx.clone(), self.ctx.clone());
                        self.shellwin = Some(shellwin::ShellWin::start(
                            w.hwnd.get(),
                            std::sync::Arc::new(move |p: std::path::PathBuf| {
                                shellwin::banc_log(&format!("SelectItem {}", p.display()));
                                let _ = tx.send(p.to_string_lossy().into_owned());
                                ctx.request_repaint();
                            }),
                        ));
                    }
                }
            }
            if let Some(sw) = self.shellwin.as_mut() {
                sw.set_folder(&app.tab().path);
            }
        } else {
            self.shellwin = None; // (retire l'inscription si le réglage vient d'être désactivé)
        }

        // Glisser des fichiers vers le Bureau, Discord, etc. (glisser-déposer OLE de Windows)
        if let Some(paths) = app.drag_out.take() {
            #[cfg(windows)]
            {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = gfx.window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        if let Err(e) = winx::drag_files(w.hwnd.get(), &paths) {
                            app.toast(socle::tr!("Glisser impossible : {e}", e = e), true);
                        }
                    }
                }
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
            #[cfg(windows)]
            {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = gfx.window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        if let Err(e) = winx::native_context_menu(w.hwnd.get(), &paths) {
                            app.toast(socle::tr!("Menu Windows indisponible : {e}", e = e), true);
                        }
                    }
                }
            }
            gfx.window.request_redraw();
        }

        // Un dossier ouvert depuis ailleurs (Win+E, Bureau…) : on passe au premier plan.
        if std::mem::take(&mut app.bring_front) && !socle::testmode::enabled() {
            gfx.window.set_minimized(false);
            gfx.window.focus_window();
            // Windows refuse souvent le premier plan à une appli qui n'a pas reçu le dernier clic
            // (issue #1) : on s'accroche un instant au fil de la fenêtre au premier plan.
            #[cfg(windows)]
            {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = gfx.window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        winx::force_foreground(w.hwnd.get());
                    }
                }
            }
        }
    }

    fn save(&mut self) {
        if let Some(app) = self.app.as_mut() {
            let size = self.gfx.as_ref().map(|g| {
                let sz = g.window.inner_size().to_logical::<f32>(g.window.scale_factor());
                (sz.width, sz.height)
            });
            app.flush_settings(size);
        }
    }
}

impl ApplicationHandler<UserEvent> for Runner {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let (w, h) = self.settings.as_ref().and_then(|s| s.window).unwrap_or((1280.0, 800.0));
        let attrs = Window::default_attributes()
            .with_title("Files")
            .with_inner_size(LogicalSize::new(w.max(MIN_W), h.max(MIN_H)))
            .with_min_inner_size(LogicalSize::new(MIN_W, MIN_H))
            .with_window_icon(window_icon());
        // Mode test (règle n° 0) : fenêtre créée invisible et sans focus, puis rendue transparente.
        let test = socle::testmode::enabled();
        let attrs = if test { attrs.with_visible(false).with_active(false) } else { attrs };
        let window = Rc::new(el.create_window(attrs).expect("création de la fenêtre"));
        #[cfg(windows)]
        if test {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = window.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    socle::testmode::hide(w.hwnd.get());
                }
            }
        }
        let context = softbuffer::Context::new(window.clone()).expect("softbuffer");
        let surface = softbuffer::Surface::new(&context, window.clone()).expect("surface");
        let egui = egui_winit::State::new(
            self.ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            Some(8192),
        );
        let renderer = Rc::new(RefCell::new(EguiSoftwareRender::new(ColorFieldOrder::Bgra)));
        if self.app.is_none() {
            let s = self.settings.take().unwrap_or_default();
            let mut app = app::App::new(&self.ctx, s);
            // Coffre : Windows Hello se rattache à la fenêtre ; fermeture au verrouillage et à la veille.
            #[cfg(windows)]
            {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(h) = window.window_handle() {
                    if let RawWindowHandle::Win32(w) = h.as_raw() {
                        app.hwnd = w.hwnd.get();
                        app.hab.set_fenetre(app.hwnd);
                        let r = renderer.clone();
                        app.hab.suivre(move |px, w, h| {
                            if let Ok(mut r) = r.try_borrow_mut() {
                                r.blit_canvas_to_buffer(&mut BufferMutRef::new(bytemuck::cast_slice_mut(px), w, h));
                            }
                        });
                        coffre::veille::surveiller(app.hwnd);
                    }
                }
            }
            // Une 2ᵉ instance transmet son dossier par le tube du socle (< 1 ms, 0 % CPU au repos).
            if let Some(inst) = self.instance.take() {
                let (tx, ctx, hwnd, proxy) = (app.inbox_tx.clone(), self.ctx.clone(), app.hwnd, self.proxy.clone());
                inst.listen(move |args| {
                    if let Some((tube, json)) = api::recue(&args) {
                        let _ = proxy.send_event(UserEvent::Api(tube, json));
                        return;
                    }
                    let _ = tx.send(args.into_iter().next().unwrap_or_default());
                    // Réduite, la fenêtre ne se dessine plus, donc ne traite rien : « Afficher dans
                    // le dossier » attendrait 20 s qu'elle s'inscrive pour ce dossier (issue #2).
                    // On la rouvre sans l'activer ; le premier plan suit (sauf en mode test).
                    #[cfg(windows)]
                    winx::restore_no_activate(hwnd);
                    ctx.request_repaint();
                });
            }
            self.app = Some(app);
        }
        window.request_redraw();
        self.gfx = Some(Gfx { window, egui, _context: context, surface, renderer });
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(gfx) = self.gfx.as_mut() else { return };
        let resp = gfx.egui.on_window_event(&gfx.window, &event);
        match event {
            WindowEvent::CloseRequested => {
                self.save();
                el.exit();
            }
            WindowEvent::RedrawRequested => {
                self.paint();
                if self.app.as_ref().is_some_and(|a| a.quitter) {
                    el.exit(); // (`exiting` ferme le coffre et enregistre)
                }
            }
            // fond « Windows » : le fond d'écran reste à sa place quand la fenêtre bouge
            WindowEvent::Moved(_) if self.app.as_ref().is_some_and(|a| a.hab.suit_le_bureau()) => gfx.window.request_redraw(),
            _ => {
                if resp.repaint {
                    gfx.window.request_redraw();
                }
            }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        let t = match ev {
            UserEvent::RepaintAt(t) => t,
            UserEvent::Quitter => {
                // (une copie vient de commencer : on reste, Copper remet sa mise à jour à plus tard)
                if !occupe::en_cours() {
                    el.exit();
                }
                return;
            }
            UserEvent::Api(tube, json) => {
                if let Some(app) = self.app.as_mut() {
                    api::repondre(tube, app.api(&json));
                    if app.bring_front {
                        winx::restore_no_activate(app.hwnd);
                    }
                }
                Instant::now()
            }
        };
        if t <= Instant::now() {
            if let Some(g) = &self.gfx {
                g.window.request_redraw();
            }
        } else {
            self.next_repaint = Some(self.next_repaint.map_or(t, |n| n.min(t)));
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_repaint {
            Some(t) if t <= Instant::now() => {
                self.next_repaint = None;
                if let Some(g) = &self.gfx {
                    g.window.request_redraw();
                }
                el.set_control_flow(ControlFlow::Wait);
            }
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        coffre::fermer();
        self.save();
        #[cfg(windows)]
        {
            self.shellwin = None;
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
    let ctx = egui::Context::default();
    let p2 = proxy.clone();
    ctx.set_request_repaint_callback(move |info| {
        let _ = p2.send_event(UserEvent::RepaintAt(Instant::now() + info.delay));
    });
    let mut settings = app::Settings::load();
    let mesure = mesure::Mesure::depuis_env();
    if let Some(m) = &mesure {
        m.regler(&mut settings);
    }
    // Langue de l'interface (avant la 1re image) : celle des réglages, sinon celle de Windows.
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], &settings.langue);
    let mut runner = Runner { ctx, proxy, gfx: None, app: None, settings: Some(settings), next_repaint: None, instance, started: false, #[cfg(windows)] shellwin: None, mesure };
    let _ = event_loop.run_app(&mut runner);
    let _ = &runner.proxy;
}
