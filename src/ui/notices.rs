//! Central de notificações: o sino da barra do topo e os avisos do Windows.

use super::state::{Msg, State};
use crate::NoticeItem;
use slint::{Model, VecModel};
use std::rc::Rc;

/// Quantos avisos a central guarda.
const LIMIT: usize = 50;

/// O que fazer quando o aviso é clicado.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Chat(String),
    FriendRequests,
    StoreOffer(String),
    Game(String),
}

#[derive(Clone)]
pub struct Notice {
    pub id: u64,
    pub icon: &'static str,
    pub title: String,
    pub body: String,
    pub target: Target,
    pub read: bool,
}

#[derive(Default)]
pub struct Notices {
    pub list: Vec<Notice>,
    pub next_id: u64,
    pub model: Rc<VecModel<NoticeItem>>,
}

impl Notices {
    pub fn unread(&self) -> i32 {
        self.list.iter().filter(|n| !n.read).count() as i32
    }

    pub fn rebuild(&self) {
        let rows: Vec<NoticeItem> = self
            .list
            .iter()
            .map(|n| NoticeItem { id: n.id as i32, icon: n.icon.into(), title: n.title.clone().into(), body: n.body.clone().into(), read: n.read })
            .collect();
        if self.model.iter().ne(rows.iter().cloned()) {
            self.model.set_vec(rows);
        }
    }
}

impl State {
    /// Guarda o aviso na central e, com a janela fora de foco, mostra também no Windows.
    pub fn notify(&mut self, icon: &'static str, title: String, body: String, target: Target) {
        let n = &mut self.notices;
        n.next_id += 1;
        let id = n.next_id;
        n.list.insert(0, Notice { id, icon, title: title.clone(), body: body.clone(), target, read: false });
        n.list.truncate(LIMIT);
        n.rebuild();
        if !self.window_focused {
            let tx = self.tx.clone();
            crate::notify::show(title, body, move || {
                let _ = tx.send(Msg::NoticeClicked(id));
            });
        }
    }

    /// O sino foi aberto: tudo vira lido.
    pub fn notices_opened(&mut self) {
        for n in &mut self.notices.list {
            n.read = true;
        }
        self.notices.rebuild();
    }

    /// Clique num aviso (na central ou no Windows): leva até o que ele fala.
    pub fn notice_activated(&mut self, id: u64) {
        let Some(n) = self.notices.list.iter_mut().find(|n| n.id == id) else { return };
        n.read = true;
        let target = n.target.clone();
        self.notices.rebuild();
        self.raise_window = true;
        match target {
            Target::Chat(friend) => {
                self.social.panel_open = true;
                self.open_chat(&friend);
            }
            Target::FriendRequests => {
                self.social.panel_open = true;
                self.close_chat();
            }
            Target::StoreOffer(offer) => {
                self.open_store();
                self.store_open_item(&offer);
            }
            Target::Game(app) => self.open_game(&app),
        }
    }

    pub fn toggle_notify_online(&mut self) {
        self.settings.notify_friend_online = !self.settings.notify_friend_online;
        self.settings.save();
    }
}
