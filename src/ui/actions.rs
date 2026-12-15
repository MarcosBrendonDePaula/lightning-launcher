//! O que o usuário pode pedir: cada ação valida o estado e chama o backend.

use super::state::{Msg, State};
use super::store;
use crate::{epic, install};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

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

    /// Abre a aba LOJA; na primeira vez gera o código que loga o site na conta.
    pub fn open_store(&mut self) {
        self.store_open = true;
        if self.store.is_loaded() {
            return;
        }
        let Some(session) = self.session.clone() else { return };
        self.spawn(move || match epic::exchange_code(&session) {
            Ok(code) => Msg::StoreUrl(store::login_url(&code)),
            Err(e) => Msg::Error(e),
        });
    }

    pub fn logout(&mut self) {
        self.store_open = false;
        self.store.unload();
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
        self.spawn(move || match install::launch(&session, &game) {
            Ok(()) => Msg::Launched(game),
            Err(e) => Msg::Error(e),
        });
    }

    /// Instala o jogo aberto na pasta escolhida; só uma instalação por vez.
    pub fn install_selected(&mut self, dir: PathBuf) {
        let (Some(session), Some(game)) = (self.session.clone(), self.selected_game().cloned()) else { return };
        if self.job.is_some() {
            return;
        }
        let progress = Arc::new(install::Progress::default());
        self.job = Some((game.app_name.clone(), progress.clone()));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = install::install(&session, &game, &dir, &progress);
            let _ = tx.send(Msg::InstallDone(game.app_name.clone(), result));
        });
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
}
