//! Liga os callbacks da janela às ações do estado.

use super::actions;
use super::state::State;
use crate::AppWindow;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

type Shared = Rc<RefCell<State>>;

/// Cria um manipulador que altera o estado e marca a tela para atualização.
fn on_state<A>(st: &Shared, action: impl Fn(&mut State, A) + 'static) -> impl FnMut(A) + 'static {
    let st = st.clone();
    move |arg| {
        let mut st = st.borrow_mut();
        st.dirty = true;
        action(&mut st, arg);
    }
}

/// O mesmo, para callbacks sem argumento.
fn on_state0(st: &Shared, action: impl Fn(&mut State) + 'static) -> impl FnMut() + 'static {
    let mut handler = on_state(st, move |st, ()| action(st));
    move || handler(())
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    ui.on_open_login(actions::open_login_page);
    ui.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    ui.on_submit_code(on_state(st, |st, code: slint::SharedString| st.login(code.to_string())));
    ui.on_refresh(on_state0(st, State::refresh_library));
    ui.on_logout(on_state0(st, State::logout));

    ui.on_search(on_state(st, |st, query: slint::SharedString| st.set_search(&query)));
    ui.on_set_filter(on_state(st, State::set_installed_only));
    ui.on_open_game(on_state(st, |st, id: slint::SharedString| st.open_game(&id)));
    ui.on_go_home(on_state0(st, State::go_home));
    ui.on_open_store(on_state0(st, State::open_store));

    ui.on_play(on_state(st, |st, id: slint::SharedString| st.play(&id)));
    ui.on_cancel(on_state0(st, |st| st.cancel_install()));
    ui.on_uninstall(on_state(st, |st, id: slint::SharedString| st.uninstall(&id)));
    ui.on_open_folder(on_state(st, |st, id: slint::SharedString| st.open_folder(&id)));

    // A pasta de instalação é editada na própria janela, então é lida de lá.
    let weak = ui.as_weak();
    ui.on_install(on_state0(st, move |st| {
        if let Some(ui) = weak.upgrade() {
            st.install_selected(PathBuf::from(ui.get_install_dir().as_str()));
        }
    }));
}
