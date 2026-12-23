//! Palette de commandes **Ctrl+K** (T5) et aide **F1** : une seule liste de commandes, tirée des
//! actions de l'app. Ctrl+P reste « Aller à » (dossiers et fichiers).
use crate::app::{Action, App};
use socle::icons::Icon;
use socle::tr;
use socle::ui::Command;
use std::path::PathBuf;

impl App {
    /// Toutes les commandes (palette Ctrl+K ; celles qui ont un raccourci apparaissent dans F1).
    pub fn commands(&self) -> Vec<Command> {
        let sel = !self.tab().selected.is_empty();
        let split = self.split_other.is_some();
        let c = |id: &str, label: &str, group: &str, keys: &str, icon: Icon| Command::new(id, label).group(group).keys(keys).icon(icon);
        vec![
            // Fichier
            c("nouveau-dossier", tr!("Nouveau dossier"), tr!("Fichier"), "Ctrl+Maj+N", Icon::Folder),
            c("nouveau-fichier", tr!("Nouveau fichier texte"), tr!("Fichier"), "", Icon::File),
            c("renommer", tr!("Renommer"), tr!("Fichier"), "F2", Icon::Edit).enabled(sel),
            c("copier", tr!("Copier"), tr!("Fichier"), "Ctrl+C", Icon::Copy).enabled(sel),
            c("couper", tr!("Couper"), tr!("Fichier"), "Ctrl+X", Icon::Scissors).enabled(sel),
            c("coller", tr!("Coller"), tr!("Fichier"), "Ctrl+V", Icon::Download),
            c("copier-chemin", tr!("Copier le chemin"), tr!("Fichier"), "Ctrl+Maj+C", Icon::Link),
            c("corbeille", tr!("Mettre à la corbeille"), tr!("Fichier"), "Suppr", Icon::Trash).enabled(sel),
            c("supprimer", tr!("Supprimer définitivement"), tr!("Fichier"), "Maj+Suppr", Icon::Trash).enabled(sel),
            c("annuler", tr!("Annuler la dernière opération"), tr!("Fichier"), "Ctrl+Z", Icon::Undo).enabled(!self.undo.is_empty()),
            c("retablir", tr!("Rétablir"), tr!("Fichier"), "Ctrl+Y", Icon::Refresh).enabled(!self.refaire.is_empty()),
            c("inverser", tr!("Inverser la sélection"), tr!("Fichier"), "Ctrl+Maj+A", Icon::Check),
            c("tout", tr!("Tout sélectionner"), tr!("Fichier"), "Ctrl+A", Icon::Check),
            c("zip", tr!("Compresser la sélection en .zip"), tr!("Fichier"), "", Icon::Archive).enabled(sel),
            c("proprietes", tr!("Propriétés Windows"), tr!("Fichier"), "", Icon::Info),
            c("menu-windows", tr!("Menu Windows complet"), tr!("Fichier"), "Maj+Clic droit", Icon::More),
            c("vers-autre", tr!("Copier vers l’autre volet"), tr!("Fichier"), "F6", Icon::ArrowRight).enabled(split && sel),
            c("deplacer-autre", tr!("Déplacer vers l’autre volet"), tr!("Fichier"), "Maj+F6", Icon::ArrowRight).enabled(split && sel),
            // Navigation
            c("aller-a", tr!("Aller à un dossier ou un fichier"), tr!("Navigation"), "Ctrl+P", Icon::Search),
            c("filtrer", tr!("Filtrer le dossier"), tr!("Navigation"), "Ctrl+F", Icon::Filter),
            c("adresse", tr!("Modifier le chemin"), tr!("Navigation"), "Ctrl+L", Icon::Edit),
            c("precedent", tr!("Précédent"), tr!("Navigation"), "Alt+←", Icon::ArrowLeft),
            c("suivant", tr!("Suivant"), tr!("Navigation"), "Alt+→", Icon::ArrowRight),
            c("parent", tr!("Dossier parent"), tr!("Navigation"), "Retour arrière", Icon::ArrowUp),
            c("actualiser", tr!("Actualiser"), tr!("Navigation"), "F5", Icon::Refresh),
            c("nouvel-onglet", tr!("Nouvel onglet"), tr!("Navigation"), "Ctrl+T", Icon::Plus),
            c("nouvelle-fenetre", tr!("Nouvelle fenêtre"), tr!("Navigation"), "Ctrl+N", Icon::Open).enabled(self.s.plusieurs_fenetres),
            c("fermer-onglet", tr!("Fermer l’onglet"), tr!("Navigation"), "Ctrl+W", Icon::Close),
            c("rouvrir-onglet", tr!("Rouvrir l’onglet fermé"), tr!("Navigation"), "Ctrl+Maj+T", Icon::Undo),
            c("onglet-suivant", tr!("Onglet suivant"), tr!("Navigation"), "Ctrl+Tab", Icon::ChevronRight),
            // Vue
            c("liste", tr!("Liste détaillée"), tr!("Vue"), "Ctrl+1", Icon::ListView),
            c("grille", tr!("Grille / miniatures"), tr!("Vue"), "Ctrl+2", Icon::Grid),
            c("vue-partout", tr!("Cette vue pour tous les dossiers"), tr!("Vue"), "", Icon::Grid).enabled(self.s.vue_par_dossier),
            c("carte", tr!("Carte de l’espace"), tr!("Vue"), "Ctrl+3", Icon::Chart),
            c("doublons", tr!("Doublons…"), tr!("Outils"), "", Icon::Copy).enabled(!crate::recents::is_recents(&self.tab().path)),
            c("double-volet", tr!("Double volet"), tr!("Vue"), "F3", Icon::Panel),
            c("apercu", tr!("Aperçu plein écran"), tr!("Vue"), "Espace", Icon::Eye),
            c("volet-apercu", tr!("Volet d’aperçu"), tr!("Vue"), "", Icon::Panel),
            c("caches", tr!("Fichiers cachés"), tr!("Vue"), "Ctrl+H", Icon::Eye),
            c("tailles", tr!("Taille des dossiers"), tr!("Vue"), "", Icon::Chart),
            c("theme", if self.hab.sombre() { tr!("Thème clair") } else { tr!("Thème sombre") }, tr!("Vue"), "", if self.hab.sombre() { Icon::Sun } else { Icon::Moon }),
            c("mode", if self.s.dev { tr!("Vue Bureau") } else { tr!("Vue Dev (git)") }, tr!("Vue"), "Ctrl+Maj+D", Icon::Code),
            // Outils
            c("terminal", tr!("Terminal ici"), tr!("Outils"), "", Icon::Terminal),
            c("vscode", tr!("VS Code"), tr!("Outils"), "", Icon::Code),
            c("claude", tr!("Claude Code ici"), tr!("Outils"), "", Icon::Command),
            c("explorer-windows", tr!("Explorateur Windows"), tr!("Outils"), "", Icon::Folder),
            c("coffre", tr!("Coffre"), tr!("Outils"), &self.s.coffre_raccourci, Icon::Shield),
            c("epingler", tr!("Épingler / retirer ce dossier"), tr!("Outils"), "", Icon::Pin),
            c("synchro", if self.s.sync { tr!("Couper la synchro") } else { tr!("Activer la synchro") }, tr!("Synchro"), "", Icon::Refresh),
            c("synchro-dossier", tr!("Synchroniser ce dossier"), tr!("Synchro"), "", Icon::Refresh).enabled(self.s.sync),
            c("synchro-rejoindre", tr!("Rejoindre un dossier"), tr!("Synchro"), "", Icon::Download).enabled(self.s.sync),
            c("envoyer-lien", tr!("Envoyer la sélection par lien"), tr!("Partage"), "", Icon::Link).enabled(sel),
            c("mes-liens", tr!("Mes liens d’envoi"), tr!("Partage"), "", Icon::Link),
            c("tel-envoyer", tr!("Envoyer la sélection vers le téléphone"), tr!("Partage"), "", Icon::Upload).enabled(sel),
            c("tel-recevoir", tr!("Recevoir des fichiers du téléphone ici"), tr!("Partage"), "", Icon::Download).enabled(!crate::recents::is_recents(&self.tab().path)),
            c("maj", tr!("Vérifier les mises à jour"), tr!("Outils"), "", Icon::Download),
            c("aide", tr!("Raccourcis clavier"), tr!("Outils"), "F1", Icon::Keyboard),
            c("palette", tr!("Palette de commandes"), tr!("Outils"), "Ctrl+K", Icon::Command),
            c("fond-ici", tr!("Mettre en fond ici"), tr!("Apparence"), "", Icon::Image).enabled(self.selected_image().is_some()),
        ]
        .into_iter()
        .chain(self.hab.commandes())
        .chain(socle::i18n::commands())
        .collect()
    }

    /// Exécute une commande choisie dans la palette.
    pub fn run_command(&mut self, id: &str) {
        if let Some(code) = socle::i18n::run_command(id) {
            self.s.langue = code.into();
            return;
        }
        match self.hab.executer(&self.ctx, id) {
            Some(socle::theme::Retour::OuvrirApparence) => {
                self.apparence_ouverte = true;
                return;
            }
            Some(socle::theme::Retour::Fait) => return, // (enregistré par `draw` via hab.modifie)
            None => {}
        }
        let cur: PathBuf = self.tab().path.clone();
        let sel = self.tab().selection();
        let a = match id {
            "coffre" => Action::Coffre(None),
            "nouveau-dossier" => Action::NewFolder,
            "nouveau-fichier" => Action::NewFile,
            "renommer" => {
                if sel.len() > 1 {
                    Action::OpenBatchRename
                } else if let Some(p) = sel.into_iter().next() {
                    Action::StartRename(p)
                } else {
                    return;
                }
            }
            "copier" => Action::Copy(false),
            "couper" => Action::Copy(true),
            "coller" => Action::Paste(cur),
            "copier-chemin" => Action::CopyPath,
            "corbeille" => Action::Trash,
            "supprimer" => Action::AskDelete,
            "annuler" => Action::Undo,
            "retablir" => Action::Redo,
            "inverser" => Action::InvertSel,
            "vue-partout" => {
                self.vue_partout();
                return;
            }
            "tout" => Action::SelectAll,
            "zip" => Action::Zip(sel),
            "proprietes" => Action::Properties(sel.into_iter().next().unwrap_or(cur)),
            "menu-windows" => Action::NativeMenu(if sel.is_empty() { vec![cur] } else { sel }),
            "vers-autre" => Action::ToOtherPane(false),
            "deplacer-autre" => Action::ToOtherPane(true),
            "aller-a" => Action::OpenGoto,
            "filtrer" => {
                self.ctx.memory_mut(|m| m.request_focus(egui::Id::new("search")));
                return;
            }
            "adresse" => {
                let p = cur.to_string_lossy().into_owned();
                self.tab_mut().address = Some(p);
                return;
            }
            "precedent" => Action::Back,
            "suivant" => Action::Forward,
            "parent" => Action::Up,
            "actualiser" => Action::Refresh,
            "nouvel-onglet" => Action::NewTab(PathBuf::new()),
            "nouvelle-fenetre" => Action::NewWindow(PathBuf::new()),
            "fermer-onglet" => Action::CloseTab(usize::MAX),
            "rouvrir-onglet" => Action::ReopenTab,
            "onglet-suivant" => Action::ActivateTab((self.active + 1) % self.tabs.len()),
            "liste" => {
                self.choisir_vue(false);
                return;
            }
            "grille" => {
                self.choisir_vue(true);
                return;
            }
            "carte" => {
                self.s.space_map = true;
                return;
            }
            "doublons" => Action::Doublons(cur),
            "double-volet" => Action::ToggleSplit,
            "apercu" => match self.tab().cursor.clone() {
                Some(c) => Action::FullView(c),
                None => return,
            },
            "volet-apercu" => {
                self.s.preview = !self.s.preview;
                return;
            }
            "caches" => {
                self.s.show_hidden = !self.s.show_hidden;
                for t in &mut self.tabs {
                    t.view_dirty = true;
                }
                return;
            }
            "tailles" => {
                self.s.folder_sizes = !self.s.folder_sizes;
                return;
            }
            "theme" => {
                self.toggle_theme();
                return;
            }
            "mode" => {
                self.s.dev = !self.s.dev;
                return;
            }
            "terminal" => Action::Terminal(cur),
            "vscode" => Action::Code(cur),
            "claude" => Action::ClaudeHere(cur),
            "explorer-windows" => Action::Reveal(cur),
            "epingler" => {
                if self.is_pinned(&cur) { Action::Unpin(cur) } else { Action::Pin(cur) }
            }
            "synchro" => {
                self.set_sync(!self.s.sync);
                return;
            }
            "synchro-dossier" => Action::Sync(crate::synchro_ui::SyncAct::AddFolder(cur)),
            "synchro-rejoindre" => Action::Sync(crate::synchro_ui::SyncAct::Join),
            "envoyer-lien" => Action::Share(crate::partage_ui::ShareAct::New(sel)),
            "mes-liens" => Action::Share(crate::partage_ui::ShareAct::List),
            "tel-envoyer" => Action::Telephone(crate::telephone::Mode::Envoi(sel)),
            "tel-recevoir" => Action::Telephone(crate::telephone::Mode::Reception(cur)),
            "maj" => Action::CheckUpdate,
            "aide" => {
                self.show_help = true;
                return;
            }
            "fond-ici" => match self.selected_image() {
                Some(p) => Action::SetBackground(p),
                None => return,
            },
            "palette" => return,
            _ => return,
        };
        self.actions.push(a);
    }
}
