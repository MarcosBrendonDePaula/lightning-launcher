//! Recebe os resultados das threads de trabalho e os aplica ao estado.

use super::state::{Msg, State};
use super::sync::sync;
use crate::{epic, install, AppWindow};
use slint::{ComponentHandle, Image, Timer, TimerMode};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn handle(st: &mut State, msg: Msg) {
    match msg {
        Msg::LoggedIn(session) => {
            st.finish_task();
            st.session = Some(session);
            // A aba LOJA pode ter sido aberta antes do login terminar de ser retomado.
            if st.store_open {
                st.open_store();
            }
            st.status.clear();
            st.refresh_library();
        }
        Msg::Library(games) => {
            st.finish_task();
            st.status = format!("{} jogos", games.len());
            st.games = games.clone();
            st.rebuild_lists();
            st.load_covers();
            st.load_selected_hero();
            if let Some(app) = st.open_after_refresh.take() {
                st.open_game(&app);
            }
            let tx = st.tx.clone();
            std::thread::spawn(move || {
                epic::download_covers(&games);
                let _ = tx.send(Msg::CoversReady);
            });
        }
        Msg::CoversReady => {
            st.load_covers();
            st.load_selected_hero();
        }
        Msg::Cover(app, pixels) => {
            st.icons.insert(app.clone(), Image::from_rgba8(pixels.icon));
            st.covers.insert(app.clone(), Image::from_rgba8(pixels.cover));
            st.refresh_item(&app);
        }
        Msg::Hero(app, pixels) => {
            st.heroes.insert(app, Image::from_rgba8(pixels));
        }
        Msg::Sizes(app, sizes) => {
            st.sizes.insert(app, sizes);
        }
        Msg::InstallDone(app, result) => {
            st.job = None;
            st.installed = install::installed();
            st.rebuild_lists();
            let title = st.game(&app).map_or(app.clone(), |g| g.title.clone());
            st.status = match result {
                Ok(()) => format!("{title} instalado"),
                Err(e) => format!("Falha ao instalar: {e}"),
            };
        }
        Msg::Launched(game) => {
            st.finish_task();
            st.last_played.record(&game.app_name);
            st.rebuild_lists();
            st.status = format!("{} aberto", game.title);
        }
        Msg::LauncherLink(url) => {
            // Jogo recém-resgatado ainda não está na biblioteca em cache: atualiza e depois abre.
            st.open_after_refresh = super::store::app_from_launcher_link(&url);
            st.status = "Jogo adicionado à conta, atualizando biblioteca…".into();
            st.refresh_library();
        }
        Msg::StoreUrl(url) => {
            st.finish_task();
            st.store.load(url);
        }
        Msg::Error(e) => {
            st.finish_task();
            st.status = e;
        }
    }
}

/// Laço leve: a cada intervalo aplica as mensagens pendentes e atualiza a tela.
/// O timer devolvido precisa continuar vivo enquanto a janela existir.
pub fn start_pump(ui: &AppWindow, st: Rc<RefCell<State>>, rx: Receiver<Msg>, started: Instant) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    let mut first_tick = true;
    timer.start(TimerMode::Repeated, POLL_INTERVAL, move || {
        let Some(ui) = weak.upgrade() else { return };
        if std::mem::take(&mut first_tick) {
            ui.set_startup(format!("abriu em {} ms", started.elapsed().as_millis()).into());
        }
        let mut st = st.borrow_mut();
        let mut changed = false;
        while let Ok(msg) = rx.try_recv() {
            handle(&mut st, msg);
            changed = true;
        }
        let store_visible = st.store_open && st.session.is_some();
        if let Err(e) = st.store.tick(&ui, store_visible) {
            st.store_open = false;
            st.status = e;
            changed = true;
        }
        // Só mexe na tela quando algo mudou (ou durante instalação, para o progresso).
        if changed || st.job.is_some() || std::mem::take(&mut st.dirty) {
            sync(&ui, &mut st);
        }
    });
    timer
}
