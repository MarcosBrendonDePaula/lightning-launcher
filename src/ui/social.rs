//! Painel de amigos e chat: guarda presença e conversas e alimenta as listas da janela.

use super::state::{Msg, State};
use crate::social::{self, Cmd, Event, FriendList, Presence, Show};
use crate::{ChatLine, FriendItem};
use slint::{Model, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;

/// Quantas mensagens de cada conversa ficam em memória.
const HISTORY_LIMIT: usize = 200;
/// Marca de convite dentro da mensagem; quem não usa o Lightning vê só o texto.
const INVITE_TAG: &str = "lightning-invite:";

/// Separa o convite (se houver) do texto da mensagem: (texto visível, appName).
fn split_invite(text: &str) -> (String, Option<String>) {
    let Some(start) = text.find(&format!("({INVITE_TAG}")) else { return (text.to_string(), None) };
    let rest = &text[start + 1 + INVITE_TAG.len()..];
    let Some(end) = rest.find(')') else { return (text.to_string(), None) };
    let app = rest[..end].to_string();
    let visible = format!("{}{}", &text[..start], &rest[end + 1..]).trim().to_string();
    (visible, (!app.is_empty()).then_some(app))
}

#[derive(Default)]
pub struct SocialModels {
    pub friends: Rc<VecModel<FriendItem>>,
    pub requests: Rc<VecModel<FriendItem>>,
    pub sent: Rc<VecModel<FriendItem>>,
    pub chat: Rc<VecModel<ChatLine>>,
    pub groups: Rc<VecModel<FriendItem>>,
}

#[derive(Default)]
pub struct Social {
    pub list: FriendList,
    pub presence: HashMap<String, Presence>,
    pub chats: HashMap<String, Vec<ChatLine>>,
    pub unread: HashMap<String, i32>,
    pub open_chat: Option<String>,
    pub panel_open: bool,
    pub connected: bool,
    pub status: String,
    pub xmpp: Option<Sender<Cmd>>,
    pub models: SocialModels,
    pub last_refresh: Option<std::time::Instant>,
    pub connected_at: Option<std::time::Instant>,
    /// A primeira lista já chegou (pedidos dela não viram aviso).
    pub list_loaded: bool,
    /// Conversas em grupo; no chat, o id delas é `g:<id>`.
    pub groups: Vec<social::Group>,
    /// Amigos marcados para um grupo novo.
    pub group_picks: std::collections::HashSet<String>,
}

impl Social {
    fn presence_of(&self, id: &str) -> Presence {
        self.presence.get(id).cloned().unwrap_or(Presence { show: Show::Offline, activity: String::new() })
    }

    fn item(&self, friend: &social::Friend) -> FriendItem {
        let p = self.presence_of(&friend.id);
        let (status, label) = match p.show {
            Show::Playing => ("playing", "Jogando"),
            Show::Online => ("online", "Online"),
            Show::Away => ("away", "Ausente"),
            Show::Offline => ("offline", "Offline"),
        };
        FriendItem {
            id: friend.id.clone().into(),
            name: friend.name.clone().into(),
            status: status.into(),
            activity: if p.activity.is_empty() || p.show == Show::Offline { label.into() } else { p.activity.into() },
            unread: self.unread.get(&friend.id).copied().unwrap_or(0),
            picked: self.group_picks.contains(&friend.id),
        }
    }

    pub fn online_count(&self) -> i32 {
        self.list.friends.iter().filter(|f| self.presence_of(&f.id).show != Show::Offline).count() as i32
    }

    pub fn unread_total(&self) -> i32 {
        self.unread.values().sum()
    }

    fn group_item(&self, g: &social::Group) -> FriendItem {
        let key = format!("g:{}", g.id);
        FriendItem {
            id: key.clone().into(),
            name: g.title.clone().into(),
            status: "group".into(),
            activity: format!("Grupo · {} pessoas", g.members.len()).into(),
            unread: self.unread.get(&key).copied().unwrap_or(0),
            picked: false,
        }
    }

    /// Nome de quem escreveu (amigo, você ou o id, se não for amigo).
    pub fn name_of(&self, id: &str) -> String {
        self.list.friends.iter().find(|f| f.id == id).map_or_else(|| id.chars().take(8).collect(), |f| f.name.clone())
    }

    pub fn open_friend(&self) -> Option<FriendItem> {
        let id = self.open_chat.as_deref()?;
        if let Some(g) = id.strip_prefix("g:").and_then(|gid| self.groups.iter().find(|g| g.id == gid)) {
            return Some(self.group_item(g));
        }
        let friend = self.list.friends.iter().find(|f| f.id == id).cloned().unwrap_or(social::Friend { id: id.into(), name: id.into() });
        Some(self.item(&friend))
    }

    /// Refaz a lista ordenada: quem está jogando, online, ausente e por fim offline.
    pub fn rebuild(&self) {
        let mut friends: Vec<&social::Friend> = self.list.friends.iter().collect();
        friends.sort_by_cached_key(|f| (self.presence_of(&f.id).show, f.name.to_lowercase()));
        set_if_changed(&self.models.friends, friends.into_iter().map(|f| self.item(f)).collect());
        set_if_changed(&self.models.requests, self.list.incoming.iter().map(|f| self.item(f)).collect());
        set_if_changed(&self.models.sent, self.list.outgoing.iter().map(|f| self.item(f)).collect());
        set_if_changed(&self.models.groups, self.groups.iter().map(|g| self.group_item(g)).collect());
        let lines = self.open_chat.as_ref().and_then(|id| self.chats.get(id)).cloned().unwrap_or_default();
        set_if_changed(&self.models.chat, lines);
    }

    fn push_line(&mut self, id: &str, line: ChatLine) {
        let history = self.chats.entry(id.to_string()).or_default();
        history.push(line);
        if history.len() > HISTORY_LIMIT {
            history.remove(0);
        }
    }
}

fn set_if_changed<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.iter().ne(rows.iter().cloned()) {
        model.set_vec(rows);
    }
}

impl State {
    /// Linha do chat, já reconhecendo convites para jogar.
    fn chat_line(&self, mine: bool, text: &str) -> ChatLine {
        let (visible, app) = split_invite(text);
        let title = app.as_deref().and_then(|a| self.game(a)).map(|g| g.title.clone()).unwrap_or_default();
        ChatLine { mine, text: visible.into(), invite_app: app.unwrap_or_default().into(), invite_title: title.into() }
    }

    /// Convida quem está na conversa aberta para o jogo aberto (ou o último jogado).
    pub fn send_invite(&mut self) {
        let app = self.selected.clone().or_else(|| self.last_played.most_recent(1).first().map(|a| a.to_string()));
        let Some(game) = app.and_then(|a| self.game(&a).cloned()) else {
            self.social.status = "Abra a página de um jogo (ou jogue um) para convidar.".into();
            return;
        };
        let text = format!("🎮 Bora jogar {}? ({INVITE_TAG}{})", game.title, game.app_name);
        self.send_chat(&text);
    }

    /// "Jogar junto" num convite: abre o jogo se estiver instalado, senão a página dele.
    pub fn join_invite(&mut self, app: &str) {
        if self.installed.contains_key(app) {
            self.play(app);
        } else {
            self.open_game(app);
        }
    }

    /// Nova lista de amigos: avisa dos pedidos recebidos que ainda não estavam lá.
    pub fn friends_loaded(&mut self, list: social::FriendList) {
        if self.social.list_loaded {
            let new: Vec<social::Friend> =
                list.incoming.iter().filter(|f| !self.social.list.incoming.iter().any(|o| o.id == f.id)).cloned().collect();
            for f in new {
                self.notify("request", "Pedido de amizade".into(), format!("{} quer ser seu amigo", f.name), super::notices::Target::FriendRequests);
            }
        }
        self.social.list_loaded = true;
        self.social.list = list;
        self.social.rebuild();
    }

    /// Carrega a lista de amigos e abre a conexão de presença e chat.
    pub fn start_social(&mut self) {
        self.stop_social();
        let Some(session) = self.session.clone() else { return };
        self.social.status = "Conectando ao chat…".into();
        self.refresh_friends();
        self.refresh_groups();
        self.load_parental();
        let tx = self.tx.clone();
        self.social.xmpp = Some(social::start(session, move |event| {
            let _ = tx.send(Msg::Social(event));
        }));
    }

    pub fn stop_social(&mut self) {
        if let Some(xmpp) = self.social.xmpp.take() {
            let _ = xmpp.send(Cmd::Stop);
        }
        let models = std::mem::take(&mut self.social.models);
        let panel_open = self.social.panel_open;
        self.social = super::social::Social { models, panel_open, ..Default::default() };
        self.social.rebuild();
    }

    pub fn refresh_friends(&mut self) {
        let Some(session) = self.session.clone() else { return };
        self.social.last_refresh = Some(std::time::Instant::now());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Friends(social::fetch_friends(&session)));
        });
    }

    /// Chamado pelo laço da janela: recarrega a lista de tempos em tempos, por garantia.
    pub fn tick_social(&mut self) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);
        if self.social.xmpp.is_some() && self.social.last_refresh.is_some_and(|t| t.elapsed() >= EVERY) {
            self.refresh_friends();
        }
    }

    pub fn toggle_friends(&mut self) {
        self.social.panel_open = !self.social.panel_open;
        if let (true, Some(id)) = (self.social.panel_open, self.social.open_chat.clone()) {
            self.social.unread.remove(&id);
            self.social.rebuild();
        }
    }

    pub fn open_chat(&mut self, id: &str) {
        self.social.open_chat = Some(id.to_string());
        self.social.unread.remove(id);
        self.social.rebuild();
        // Traz a conversa salva no servidor, inclusive o que foi dito em outros aparelhos.
        let Some(session) = self.session.clone() else { return };
        let (id, tx) = (id.to_string(), self.tx.clone());
        let names: HashMap<String, String> = self.social.list.friends.iter().map(|f| (f.id.clone(), f.name.clone())).collect();
        std::thread::spawn(move || {
            let history = match id.strip_prefix("g:") {
                // Em grupo, cada mensagem dos outros mostra quem escreveu.
                Some(gid) => social::fetch_group_history(&session, gid).map(|list| {
                    list.into_iter()
                        .map(|(mine, who, text)| {
                            let name = names.get(&who).cloned().unwrap_or_else(|| who.chars().take(8).collect());
                            (mine, if mine { text } else { format!("{name}: {text}") })
                        })
                        .collect()
                }),
                None => social::fetch_history(&session, &id),
            };
            let _ = tx.send(Msg::ChatHistory(id, history));
        });
    }

    pub fn refresh_groups(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Groups(social::fetch_groups(&session)));
        });
    }

    /// Cria um grupo com os amigos marcados; eles recebem o convite.
    pub fn create_group(&mut self, title: &str, members: Vec<String>) {
        let Some(session) = self.session.clone() else { return };
        if members.is_empty() {
            self.social.status = "Escolha pelo menos um amigo para o grupo.".into();
            return;
        }
        let title = if title.trim().is_empty() { "Grupo".to_string() } else { title.trim().to_string() };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = social::create_group(&session, &title, &members).map(|()| format!("Grupo \"{title}\" criado."));
            let _ = tx.send(Msg::GroupCreated(result));
        });
    }

    pub fn apply_history(&mut self, id: String, history: Result<Vec<(bool, String)>, String>) {
        match history {
            Ok(lines) => {
                let mut lines: Vec<ChatLine> = lines.into_iter().map(|(mine, text)| self.chat_line(mine, &text)).collect();
                if lines.len() > HISTORY_LIMIT {
                    lines.drain(..lines.len() - HISTORY_LIMIT);
                }
                self.social.chats.insert(id, lines);
            }
            Err(e) => self.social.status = e,
        }
        self.social.rebuild();
    }

    pub fn close_chat(&mut self) {
        self.social.open_chat = None;
        self.social.rebuild();
    }

    pub fn send_chat(&mut self, text: &str) {
        let text = text.trim();
        let (Some(id), Some(xmpp)) = (self.social.open_chat.clone(), self.social.xmpp.as_ref()) else { return };
        if text.is_empty() {
            return;
        }
        if !self.social.connected {
            self.social.status = "Sem conexão com o chat; a mensagem não foi enviada.".into();
            return;
        }
        if self.text_chat_blocked() {
            self.social.status = "O chat de texto está bloqueado pelo controle parental da conta.".into();
            return;
        }
        let _ = xmpp.send(Cmd::Send { to: id.clone(), body: text.to_string() });
        let line = self.chat_line(true, text);
        self.social.push_line(&id, line);
        self.social.rebuild();
    }

    pub fn answer_request(&mut self, id: &str, accept: bool) {
        let Some(session) = self.session.clone() else { return };
        let (id, tx) = (id.to_string(), self.tx.clone());
        std::thread::spawn(move || {
            let result = if accept { social::accept_friend(&session, &id) } else { social::remove_friend(&session, &id) };
            let _ = tx.send(Msg::FriendAnswered(result.map(|()| String::new())));
        });
    }

    /// Procura pelo nome de exibição e manda o pedido de amizade.
    pub fn add_friend(&mut self, name: &str) {
        let name = name.trim().to_string();
        let Some(session) = self.session.clone() else { return };
        if name.is_empty() {
            return;
        }
        if name.eq_ignore_ascii_case(&session.display_name) {
            self.social.status = "Esse é o seu próprio nome.".into();
            return;
        }
        if let Some(f) = self.social.list.friends.iter().find(|f| f.name.eq_ignore_ascii_case(&name)) {
            self.social.status = format!("{} já é seu amigo.", f.name);
            return;
        }
        self.social.status = format!("Procurando \"{name}\"…");
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = social::find_account(&session, &name)
                .and_then(|f| social::accept_friend(&session, &f.id).map(|()| format!("Pedido enviado para {}.", f.name)));
            let _ = tx.send(Msg::FriendAnswered(result));
        });
    }

    pub fn handle_social(&mut self, event: Event) {
        match event {
            Event::Connected => {
                self.social.connected_at = Some(std::time::Instant::now());
                self.social.connected = true;
                self.social.status.clear();
            }
            Event::Disconnected(reason) => {
                self.social.connected = false;
                // Sem conexão não dá para saber quem segue online.
                self.social.presence.clear();
                self.social.status = format!("Chat desconectado, tentando de novo… ({reason})");
            }
            Event::AuthFailed => {
                self.social.connected = false;
                self.social.xmpp = None;
                self.social.status = "O chat recusou a sessão; entre de novo para reconectar.".into();
            }
            Event::Presence { from, presence } => {
                let was_offline = self.social.presence.get(&from).is_none_or(|p| p.show == Show::Offline);
                // Logo depois de conectar chega a presença de todo mundo: isso não é "ficou online".
                let settled = self.social.connected_at.is_some_and(|t| t.elapsed().as_secs() >= 15);
                if was_offline && presence.show != Show::Offline && settled && self.settings.notify_friend_online {
                    if let Some(f) = self.social.list.friends.iter().find(|f| f.id == from) {
                        let body = if presence.activity.is_empty() { "Ficou online".to_string() } else { presence.activity.clone() };
                        self.notify("online", f.name.clone(), body, super::notices::Target::Chat(from.clone()));
                    }
                }
                self.social.presence.insert(from, presence);
            }
            Event::SendFailed { to, error } => {
                let name = self.social.list.friends.iter().find(|f| f.id == to).map_or(to.clone(), |f| f.name.clone());
                self.social.status = format!("Para {name}: {error}");
            }
            Event::FriendsChanged => {
                self.refresh_friends();
            }
            Event::Message { from, sender, body } => {
                let group = from.strip_prefix("g:").map(str::to_string);
                // Em grupo, a linha mostra quem escreveu.
                let shown = split_invite(&body).0;
                let line = if group.is_some() { format!("{}: {shown}", self.social.name_of(&sender)) } else { shown };
                let viewing = self.social.panel_open && self.social.open_chat.as_deref() == Some(from.as_str());
                if !(viewing && self.window_focused) {
                    let title = match &group {
                        Some(gid) => self.social.groups.iter().find(|g| g.id == *gid).map_or("Grupo".into(), |g| g.title.clone()),
                        None => self.social.name_of(&from),
                    };
                    self.notify("message", title, line.clone(), super::notices::Target::Chat(from.clone()));
                }
                // Grupo novo (convite aceito ou criado em outro aparelho): recarrega a lista.
                if group.as_ref().is_some_and(|gid| !self.social.groups.iter().any(|g| g.id == *gid)) {
                    self.refresh_groups();
                }
                let line = self.chat_line(false, &line);
                self.social.push_line(&from, line);
                if self.social.open_chat.as_deref() != Some(from.as_str()) || !self.social.panel_open {
                    *self.social.unread.entry(from.clone()).or_default() += 1;
                }
                // Mensagem de quem não está na lista (ex.: pedido aceito agora): recarrega.
                if group.is_none() && !self.social.list.friends.iter().any(|f| f.id == from) {
                    self.refresh_friends();
                }
            }
        }
        self.social.rebuild();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_invite_from_text() {
        let (text, app) = split_invite("🎮 Bora jogar Fortnite? (lightning-invite:Fortnite)");
        assert_eq!((text.as_str(), app.as_deref()), ("🎮 Bora jogar Fortnite?", Some("Fortnite")));
        assert_eq!(split_invite("oi tudo bem"), ("oi tudo bem".to_string(), None));
    }
}
