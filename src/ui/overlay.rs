//! Overlay: janela sempre por cima do jogo, aberta e fechada com Shift+F3.
//!
//! É uma janela comum do sistema (não injeta nada no processo do jogo, então não mexe
//! com anti-cheat). Aparece por cima de jogos em janela ou em tela cheia sem borda.

use super::state::State;
use crate::OverlayWindow;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use slint::{ComponentHandle, ModelRc, SharedString};
use std::cell::RefCell;
use std::rc::Rc;

/// Largura do overlay, encostado na borda direita da tela.
const WIDTH: u32 = 380;

pub struct Overlay {
    pub window: OverlayWindow,
    _hotkeys: Option<GlobalHotKeyManager>,
    hotkey_id: u32,
    pub visible: bool,
}

impl Overlay {
    pub fn create(state: &Rc<RefCell<State>>) -> Option<Self> {
        let window = OverlayWindow::new().ok()?;
        let hotkey = HotKey::new(Some(Modifiers::SHIFT), Code::F3);
        let manager = GlobalHotKeyManager::new().ok();
        if let Some(m) = &manager {
            let _ = m.register(hotkey);
        }
        {
            let st = state.borrow();
            let m = &st.social.models;
            window.set_friends(ModelRc::from(m.friends.clone()));
            window.set_groups(ModelRc::from(m.groups.clone()));
            window.set_requests(ModelRc::from(m.requests.clone()));
            window.set_chat_lines(ModelRc::from(m.chat.clone()));
        }
        let on = |f: fn(&mut State, &str)| {
            let st = state.clone();
            move |arg: SharedString| {
                let mut st = st.borrow_mut();
                st.dirty = true;
                f(&mut st, &arg);
            }
        };
        window.on_open_chat(on(|st, id| st.open_chat(id)));
        window.on_send_chat(on(|st, text| st.send_chat(text)));
        let st = state.clone();
        window.on_close_chat(move || {
            let mut st = st.borrow_mut();
            st.dirty = true;
            st.close_chat();
        });
        let st = state.clone();
        window.on_answer_request(move |id, accept| {
            let mut st = st.borrow_mut();
            st.dirty = true;
            st.answer_request(&id, accept);
        });
        window.on_join(on(|st, app| st.join_invite(app)));
        let st = state.clone();
        window.on_invite(move || {
            let mut st = st.borrow_mut();
            st.dirty = true;
            st.send_invite();
        });
        let st = state.clone();
        window.on_close_overlay(move || st.borrow_mut().overlay_toggle = true);
        Some(Self { window, _hotkeys: manager, hotkey_id: hotkey.id(), visible: false })
    }

    /// O atalho foi apertado desde o último ciclo?
    pub fn hotkey_pressed(&self) -> bool {
        let mut pressed = false;
        while let Ok(e) = GlobalHotKeyEvent::receiver().try_recv() {
            if e.id == self.hotkey_id && e.state == HotKeyState::Pressed {
                pressed = true;
            }
        }
        pressed
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        if self.visible {
            self.place();
            let _ = self.window.show();
            use slint::winit_030::WinitWindowAccessor;
            self.window.window().with_winit_window(|w| {
                w.set_window_level(slint::winit_030::winit::window::WindowLevel::AlwaysOnTop);
                w.focus_window();
            });
        } else {
            let _ = self.window.hide();
        }
    }

    /// Encosta na borda direita do monitor, com a altura toda.
    fn place(&self) {
        use slint::winit_030::WinitWindowAccessor;
        let area = self.window.window().with_winit_window(|w| w.current_monitor().or_else(|| w.primary_monitor()).map(|m| (m.position(), m.size()))).flatten();
        if let Some((pos, size)) = area {
            self.window.window().set_size(slint::PhysicalSize::new(WIDTH, size.height));
            self.window.window().set_position(slint::PhysicalPosition::new(pos.x + size.width as i32 - WIDTH as i32, pos.y));
        } else {
            self.window.window().set_size(slint::PhysicalSize::new(WIDTH, 900));
        }
    }

    /// Copia o estado do chat para o overlay (só quando está aberto).
    pub fn sync(&self, st: &State) {
        if !self.visible {
            return;
        }
        let s = &st.social;
        self.window.set_online_count(s.online_count());
        self.window.set_connected(s.connected);
        self.window.set_status(s.status.clone().into());
        let friend = s.open_friend();
        self.window.set_chat_open(friend.is_some());
        self.window.set_chat_friend(friend.unwrap_or_default());
    }
}
