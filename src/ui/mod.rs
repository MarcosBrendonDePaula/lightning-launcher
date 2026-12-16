//! Camada de interface: liga a janela Slint ao backend.

mod actions;
mod callbacks;
mod downloads;
mod format;
mod images;
mod libraries;
mod login_web;
mod messages;
mod notices;
mod overlay;
mod recent;
mod social;
mod storefront;
mod state;
mod tray;
mod store;
mod sync;

use crate::AppWindow;
use slint::ComponentHandle;
use state::State;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::time::Instant;

pub fn run() -> Result<(), slint::PlatformError> {
    let started = Instant::now();
    crate::self_update::cleanup();
    let ui = AppWindow::new()?;
    crate::notify::register();
    let (tx, rx) = channel();
    let state = Rc::new(RefCell::new(State::new(tx)));

    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    sync::attach_models(&ui, &state.borrow().models);
    sync::attach_social(&ui, &state.borrow().social.models);
    sync::attach_store(&ui, &state.borrow().storefront.models);
    ui.set_notices(slint::ModelRc::from(state.borrow().notices.model.clone()));
    ui.set_library_folders(slint::ModelRc::from(state.borrow().libraries.model.clone()));
    ui.set_library_choices(slint::ModelRc::from(state.borrow().libraries.choices.clone()));
    ui.set_library_games(slint::ModelRc::from(state.borrow().libraries.games.clone()));
    ui.set_download_queue(slint::ModelRc::from(state.borrow().downloads.queue_model.clone()));
    ui.set_download_done(slint::ModelRc::from(state.borrow().downloads.done_model.clone()));
    ui.set_download_graph(slint::ModelRc::from(state.borrow().downloads.graph_model.clone()));
    ui.set_download_disk_graph(slint::ModelRc::from(state.borrow().downloads.disk_graph_model.clone()));
    ui.set_linked_accounts(slint::ModelRc::from(state.borrow().linked_model.clone()));
    ui.set_collections(slint::ModelRc::from(state.borrow().collections_model.clone()));
    ui.set_achievements(slint::ModelRc::from(state.borrow().achievements_model.clone()));
    ui.set_parental_rules(slint::ModelRc::from(state.borrow().parental_model.clone()));
    ui.set_collection_member(slint::ModelRc::from(state.borrow().collection_member_model.clone()));
    state.borrow_mut().reset_install_target();
    state.borrow().rebuild_libraries();
    state.borrow_mut().start();
    // Desenvolvimento: abre direto numa tela ("settings", "downloads", "store", "friends").
    if let Ok(page) = std::env::var("FL_PAGE") {
        let mut st = state.borrow_mut();
        match page.as_str() {
            "settings" => st.open_libraries(),
            "downloads" => st.open_downloads(),
            "store" => st.open_store(),
            "friends" => st.toggle_friends(),
            _ => {}
        }
    }
    // Desenvolvimento: põe na fila a instalação de um jogo (pelo começo do título) numa
    // pasta temporária e abre a tela de Downloads, para ver o fluxo real.
    if let Ok(title) = std::env::var("FL_TEST_INSTALL") {
        let mut st = state.borrow_mut();
        if let Some(app) = st.games.iter().find(|g| g.title.starts_with(&title)).map(|g| g.app_name.clone()) {
            let dir = std::env::temp_dir().join("lightning-ui-install");
            st.enqueue_install(app, dir);
            st.open_downloads();
        }
    }
    sync::sync(&ui, &mut state.borrow_mut());

    state.borrow_mut().tray = tray::Tray::create();
    callbacks::wire(&ui, &state);
    let has_tray = state.borrow().tray.is_some();
    let overlay = overlay::Overlay::create(&state);
    let _pump = messages::start_pump(&ui, state, rx, started, overlay);
    // "--minimized" (iniciar com o Windows): só o ícone na bandeja, sem abrir a janela.
    if !std::env::args().any(|a| a == "--minimized") || !has_tray {
        ui.show()?;
    }
    // O app continua vivo com a janela escondida na bandeja; só termina pelo "Sair".
    slint::run_event_loop_until_quit()
}
