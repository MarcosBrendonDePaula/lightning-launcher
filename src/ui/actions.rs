//! O que o usuário pode pedir: cada ação valida o estado e chama o backend.

use super::state::{Msg, State};
use crate::{epic, install};
use std::sync::atomic::Ordering;

pub fn open_login_page() {
    let _ = open::that(epic::login_url());
}

impl State {
    pub fn login(&mut self, code: String) {
        self.status = "Entrando…".into();
        self.spawn(move || match epic::login_with_code(&code) {
            Ok(session) => Msg::LoggedIn(session),
            Err(e) => Msg::Error(e),
        });
    }

    pub fn logout(&mut self) {
        self.store_open = false;
        self.store.unload();
        self.stop_social();
        epic::logout();
        self.session = None;
        self.games.clear();
        self.search.clear();
        self.installed_only = false;
        self.rebuild_lists();
    }

    pub fn play(&mut self, app: &str) {
        let (Some(session), Some(game)) = (self.session.clone(), self.game(app).cloned()) else { return };
        if !self.installed.contains_key(app) {
            return;
        }
        self.status = format!("Abrindo {}…", game.title);
        let extra = self.settings.launch_args.get(app).cloned().unwrap_or_default();
        let offline = self.offline;
        self.spawn(move || match install::launch(&session, &game, &extra, offline) {
            Ok(false) => Msg::Launched(game),
            Ok(true) => Msg::LaunchedOffline(game),
            Err(e) => Msg::Error(e),
        });
    }

    pub fn set_launch_args(&mut self, app: &str, args: &str) {
        let args = args.trim();
        if args.is_empty() {
            self.settings.launch_args.remove(app);
        } else {
            self.settings.launch_args.insert(app.to_string(), args.to_string());
        }
        self.settings.save();
        self.status = "Argumentos de inicialização salvos".into();
    }

    /// Instala o jogo aberto na pasta escolhida; só uma instalação por vez.
    /// Instala o jogo aberto na pasta de biblioteca escolhida no seletor.
    pub fn install_selected(&mut self) {
        let (Some(game), Some(dir)) = (self.selected_game().cloned(), self.install_target()) else { return };
        self.enqueue_install(game.app_name, dir);
    }

    pub fn cancel_install(&self) {
        if let Some((_, progress)) = &self.job {
            progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn uninstall(&mut self, app: &str) {
        let Some(title) = self.game(app).map(|g| g.title.clone()) else { return };
        self.status = match install::uninstall(app) {
            Ok(()) => format!("{title} desinstalado"),
            Err(e) => e,
        };
        self.installed = install::installed();
        self.rebuild_lists();
    }

    pub fn open_folder(&self, app: &str) {
        if let Some(installed) = self.installed.get(app) {
            let _ = open::that(&installed.path);
        }
    }

    /// "Resgatar código": a página oficial de resgate, já logada, na aba LOJA.
    pub fn open_redeem(&mut self) {
        let Some(session) = self.session.clone() else { return };
        self.store_open = true;
        self.storefront.web = true;
        self.spawn(move || match epic::exchange_code(&session) {
            Ok(code) => Msg::StoreUrl(super::store::login_url(&code, Some("https://store.epicgames.com/pt-BR/redeem"))),
            Err(e) => Msg::Error(e),
        });
    }

    pub fn load_linked_accounts(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Linked(epic::linked_accounts(&session)));
        });
    }
}
