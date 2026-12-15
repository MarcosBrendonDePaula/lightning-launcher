//! Camada de interface: liga a janela Slint ao backend.

mod actions;
mod callbacks;
mod format;
mod images;
mod messages;
mod recent;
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
    let (tx, rx) = channel();
    let state = Rc::new(RefCell::new(State::new(tx)));

    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    sync::attach_models(&ui, &state.borrow().models);
    state.borrow_mut().start();
    sync::sync(&ui, &mut state.borrow_mut());

    callbacks::wire(&ui, &state);
    let _pump = messages::start_pump(&ui, state, rx, started);
    ui.run()
}
