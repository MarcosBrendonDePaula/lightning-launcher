//! Liga os callbacks da janela às ações do estado.

use super::actions;
use super::state::State;
use crate::AppWindow;
use slint::ComponentHandle;
use std::cell::RefCell;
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

/// Arrastar e redimensionar a janela sem moldura passam pelo winit.
fn with_winit(ui: &AppWindow, f: impl FnOnce(&slint::winit_030::winit::window::Window)) {
    use slint::winit_030::WinitWindowAccessor;
    ui.window().with_winit_window(f);
}

fn wire_window(ui: &AppWindow, st: &Shared) {
    use slint::winit_030::winit::window::ResizeDirection;
    let weak = ui.as_weak();
    let st_close = st.clone();
    ui.on_window_action(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        match id.as_str() {
            "win-drag" => with_winit(&ui, |w| {
                let _ = w.drag_window();
            }),
            "win-min" => ui.window().set_minimized(true),
            "win-max" => {
                let maximized = !ui.window().is_maximized();
                ui.window().set_maximized(maximized);
                ui.set_window_maximized(maximized);
            }
            "win-close" => close_window(&ui, &st_close),
            _ => {}
        }
    });
    let weak = ui.as_weak();
    ui.on_window_resize(move |edge| {
        let Some(ui) = weak.upgrade() else { return };
        let dir = match edge.as_str() {
            "n" => ResizeDirection::North,
            "s" => ResizeDirection::South,
            "e" => ResizeDirection::East,
            "w" => ResizeDirection::West,
            "ne" => ResizeDirection::NorthEast,
            "nw" => ResizeDirection::NorthWest,
            "se" => ResizeDirection::SouthEast,
            _ => ResizeDirection::SouthWest,
        };
        with_winit(&ui, |w| {
            let _ = w.drag_resize_window(dir);
        });
    });
}

/// Fechar: vai para a bandeja (padrão) ou encerra, conforme a configuração.
fn close_window(ui: &AppWindow, st: &Shared) {
    let quit = st.borrow().settings.quit_on_close || st.borrow().tray.is_none();
    if quit {
        let _ = slint::quit_event_loop();
    } else {
        let _ = ui.window().hide();
    }
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    wire_window(ui, st);
    // Alt+F4 e o fechar do sistema seguem a mesma regra do botão X.
    let (weak, st_req) = (ui.as_weak(), st.clone());
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            close_window(&ui, &st_req);
        }
        slint::CloseRequestResponse::HideWindow
    });
    ui.on_toggle_start_with_windows(on_state0(st, |st| {
        st.settings.start_with_windows = !st.settings.start_with_windows;
        super::tray::set_start_with_windows(st.settings.start_with_windows);
        st.settings.save();
    }));
    ui.on_open_redeem(on_state0(st, |st| {
        st.libraries.dialog_open = false;
        st.open_redeem();
    }));
    ui.on_manage_parental(|| {
        let _ = open::that("https://www.epicgames.com/account/parental-controls");
    });
    ui.on_manage_linked(|| {
        let _ = open::that("https://www.epicgames.com/account/connections");
    });
    ui.on_toggle_close_to_tray(on_state0(st, |st| {
        st.settings.quit_on_close = !st.settings.quit_on_close;
        st.settings.save();
    }));
    ui.on_restart_app(on_state0(st, State::restart_app));
    ui.on_check_app_update(on_state0(st, |st| st.check_app_update(true)));
    ui.on_toggle_self_update(on_state0(st, |st| {
        st.settings.no_self_update = !st.settings.no_self_update;
        st.settings.save();
    }));
    ui.on_open_login(actions::open_login_page);
    ui.on_start_web_login(on_state0(st, |st| st.login_web.open = true));
    ui.on_cancel_web_login(on_state0(st, |st| st.login_web.open = false));
    ui.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    ui.on_submit_code(on_state(st, |st, code: slint::SharedString| st.login(code.to_string())));
    ui.on_refresh(on_state0(st, State::refresh_library));
    ui.on_logout(on_state0(st, State::logout));

    ui.on_search(on_state(st, |st, query: slint::SharedString| st.set_search(&query)));
    ui.on_set_filter(on_state(st, State::set_installed_only));
    ui.on_set_library_filter(on_state(st, |st, v: slint::SharedString| st.set_library_view(&v)));
    ui.on_cycle_sort(on_state0(st, State::cycle_library_sort));
    ui.on_set_collection_target(on_state(st, |st, id: slint::SharedString| st.collection_target = id.to_string()));
    let mut toggle_col = on_state(st, |st, (id, name): (slint::SharedString, slint::SharedString)| st.toggle_collection(&id, &name));
    ui.on_toggle_collection(move |id, name| toggle_col((id, name)));
    ui.on_delete_collection(on_state(st, |st, name: slint::SharedString| st.delete_collection(&name)));
    ui.on_toggle_favorite(on_state(st, |st, id: slint::SharedString| st.toggle_favorite(&id)));
    ui.on_toggle_hidden(on_state(st, |st, id: slint::SharedString| st.toggle_hidden(&id)));
    ui.on_open_game(on_state(st, |st, id: slint::SharedString| st.open_game(&id)));
    ui.on_go_home(on_state0(st, State::go_home));
    ui.on_open_store(on_state0(st, State::open_store));

    ui.on_store_search(on_state(st, |st, text: slint::SharedString| st.store_search(&text)));
    ui.on_store_open_item(on_state(st, |st, id: slint::SharedString| st.store_open_item(&id)));
    ui.on_store_checkout(on_state(st, |st, id: slint::SharedString| st.store_checkout(&id)));
    ui.on_store_back(on_state0(st, State::store_back));
    ui.on_store_set_sort(on_state(st, |st, s: slint::SharedString| st.set_store_sort(&s)));
    ui.on_store_toggle_sale(on_state0(st, State::toggle_store_on_sale));
    ui.on_store_toggle_wish(on_state(st, |st, id: slint::SharedString| st.toggle_wish(&id)));
    ui.on_notices_opened(on_state0(st, State::notices_opened));
    ui.on_notice_activated(on_state(st, |st, id: i32| st.notice_activated(id as u64)));
    ui.on_toggle_notify_online(on_state0(st, State::toggle_notify_online));
    ui.on_toggle_auto_claim(on_state0(st, State::toggle_auto_claim));
    ui.on_store_refresh(on_state0(st, State::load_store_home));

    ui.on_toggle_friends(on_state0(st, State::toggle_friends));
    ui.on_refresh_friends(on_state0(st, State::refresh_friends));
    ui.on_open_chat(on_state(st, |st, id: slint::SharedString| st.open_chat(&id)));
    ui.on_close_chat(on_state0(st, State::close_chat));
    ui.on_send_chat(on_state(st, |st, text: slint::SharedString| st.send_chat(&text)));
    let mut answer = on_state(st, |st, (id, accept): (slint::SharedString, bool)| st.answer_request(&id, accept));
    ui.on_answer_request(move |id, accept| answer((id, accept)));
    // Novo grupo: os amigos marcados no painel (seleção guardada no Rust).
    ui.on_toggle_group_pick(on_state(st, |st, id: slint::SharedString| {
        let id = id.to_string();
        if !st.social.group_picks.remove(&id) {
            st.social.group_picks.insert(id);
        }
        st.social.rebuild();
    }));
    ui.on_send_invite(on_state0(st, State::send_invite));
    ui.on_join_invite(on_state(st, |st, app: slint::SharedString| st.join_invite(&app)));
    ui.on_create_group(on_state(st, |st, title: slint::SharedString| {
        let ids: Vec<String> = st.social.group_picks.drain().collect();
        st.create_group(&title, ids);
        st.social.rebuild();
    }));
    ui.on_add_friend(on_state(st, |st, name: slint::SharedString| st.add_friend(&name)));

    ui.on_play(on_state(st, |st, id: slint::SharedString| st.play(&id)));
    ui.on_cancel(on_state0(st, |st| st.cancel_install()));
    ui.on_uninstall(on_state(st, |st, id: slint::SharedString| st.uninstall(&id)));
    ui.on_open_folder(on_state(st, |st, id: slint::SharedString| st.open_folder(&id)));

    ui.on_install(on_state0(st, State::open_install_dialog));
    ui.on_confirm_install(on_state0(st, State::confirm_install));
    ui.on_open_downloads(on_state0(st, State::open_downloads));
    ui.on_pause_download(on_state0(st, State::pause_download));
    ui.on_resume_download(on_state(st, |st, id: slint::SharedString| st.resume_download(&id)));
    ui.on_move_game(on_state0(st, State::open_move_dialog));
    let mut set_args = on_state(st, |st, (id, args): (slint::SharedString, slint::SharedString)| st.set_launch_args(&id, &args));
    ui.on_set_launch_args(move |id, args| set_args((id, args)));
    ui.on_install_dlc(on_state(st, |st, id: slint::SharedString| st.install_dlc(&id)));
    ui.on_upload_cloud(on_state(st, |st, id: slint::SharedString| st.upload_cloud(&id)));
    ui.on_restore_cloud(on_state(st, |st, id: slint::SharedString| st.restore_cloud(&id)));
    ui.on_verify_game(on_state(st, |st, id: slint::SharedString| st.verify_game(&id)));
    ui.on_set_download_limit(on_state(st, |st, kb: i32| st.set_download_limit(kb.max(0) as u64)));
    ui.on_update_game(on_state(st, |st, id: slint::SharedString| st.update_game(&id)));
    ui.on_toggle_auto_update(on_state0(st, State::toggle_auto_update));
    ui.on_close_downloads(on_state0(st, State::close_downloads));
    ui.on_queue_remove(on_state(st, |st, id: slint::SharedString| st.remove_from_queue(&id)));
    ui.on_queue_first(on_state(st, |st, id: slint::SharedString| st.queue_first(&id)));
    ui.on_clear_finished(on_state0(st, State::clear_finished));
    ui.on_close_install_dialog(on_state0(st, State::close_install_dialog));
    ui.on_set_install_library(on_state(st, |st, i: i32| st.set_install_library(i as usize)));
    ui.on_open_libraries(on_state0(st, State::open_libraries));
    ui.on_close_libraries(on_state0(st, State::close_libraries));
    ui.on_add_library(on_state0(st, State::add_library));
    ui.on_import_games(on_state0(st, State::import_games));
    ui.on_remove_library(on_state(st, |st, i: i32| st.remove_library(i as usize)));
    ui.on_set_default_library(on_state(st, |st, i: i32| st.set_default_library(i as usize)));
    ui.on_view_library(on_state(st, |st, i: i32| st.view_library(i as usize)));
    ui.on_toggle_library_game(on_state(st, |st, id: slint::SharedString| st.toggle_library_game(&id)));
    ui.on_uninstall_checked(on_state0(st, State::uninstall_checked));
    ui.on_open_library_folder(on_state(st, |st, i: i32| st.open_library_folder(i as usize)));
}
