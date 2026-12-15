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
mod recent;
mod social;
mod storefront;
mod state;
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
    state.borrow_mut().reset_install_target();
    state.borrow().rebuild_libraries();
    state.borrow_mut().start();
    sync::sync(&ui, &mut state.borrow_mut());

    callbacks::wire(&ui, &state);
    let _pump = messages::start_pump(&ui, state, rx, started);
    ui.run()
}
