//! Estado da interface: biblioteca, filtros, navegação e imagens em memória.

use super::images::{self, CoverPixels, Pixels};
use super::recent::LastPlayed;
use super::store::Store;
use crate::epic::{self, Game, Session};
use crate::install::{self, Installed, Progress};
use crate::{GameItem, InfoItem};
use slint::{Image, Model, VecModel};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// Quantos jogos a prateleira de recentes guarda.
const RECENT_LIMIT: usize = 8;

pub type SizeInfo = Result<(u64, u64), String>;

/// Resultados que as threads de trabalho devolvem para a interface.
pub enum Msg {
    LoggedIn(Session),
    Library(Vec<Game>),
    CoversReady,
    Cover(String, CoverPixels),
    Hero(String, Pixels),
    Sizes(String, SizeInfo),
    InstallDone(String, Result<(), String>),
    Launched(Game),
    /// Abriu sem o código de login (sem internet ou modo offline).
    LaunchedOffline(Game),
    /// A sessão salva não pôde ser renovada por falta de rede: entra offline com ela.
    Offline(Session),
    /// URL de login da loja, com o código de troca já gerado.
    StoreUrl(String),
    /// O site da loja pediu ao launcher para instalar ou abrir um jogo.
    LauncherLink(String),
    Friends(Result<crate::social::FriendList, String>),
    /// Resultado de aceitar, recusar ou enviar um pedido; `Ok` traz o aviso a mostrar.
    FriendAnswered(Result<String, String>),
    Social(crate::social::Event),
    /// Resposta de uma consulta GraphQL da loja (id da consulta, JSON).
    StoreGraphql(u64, Result<String, String>),
    StoreFree(Result<Vec<crate::storefront::Offer>, String>),
    /// Resultado da checagem automática dos grátis (resgate automático ligado).
    AutoClaimFree(Result<Vec<crate::storefront::Offer>, String>),
    /// Uma notificação do Windows foi clicada (id do aviso).
    NoticeClicked(u64),
    /// O login embutido terminou e a página devolveu o código de autorização.
    WebLoginCode(String),
    /// Versões atuais dos jogos na Epic (para achar atualizações).
    Updates(Result<std::collections::HashMap<String, String>, String>),
    StoreProduct(String, Result<crate::storefront::Product, String>),
    StoreImage(String, super::storefront::Shape, super::images::Pixels),
    ChatHistory(String, Result<Vec<(bool, String)>, String>),
    /// Texto para a barra de status, sem mexer no indicador de ocupado.
    Status(String),
    Linked(Result<Vec<(String, String)>, String>),
    Groups(Result<Vec<crate::social::Group>, String>),
    Achievements(String, Result<Option<crate::achievements::Progress>, String>),
    CloudInfo(String, Result<Option<crate::cloud::Info>, String>),
    Parental(Result<Vec<crate::epic::ParentalRule>, String>),
    GroupCreated(Result<String, String>),
    /// Versão nova do Lightning publicada no GitHub (tag, link do executável).
    SelfUpdate(Result<Option<crate::self_update::Update>, String>),
    SelfUpdateInstalled(Result<String, String>),
    Error(String),
}

/// Listas que a janela observa; alterá-las já atualiza a tela.
#[derive(Default)]
pub struct Models {
    pub games: Rc<VecModel<GameItem>>,
    pub recent: Rc<VecModel<GameItem>>,
    pub stats: Rc<VecModel<InfoItem>>,
    pub details: Rc<VecModel<InfoItem>>,
    pub dlcs: Rc<VecModel<crate::DlcItem>>,
}

pub struct State {
    pub tx: Sender<Msg>,
    pub session: Option<Session>,
    pub games: Vec<Game>,
    pub search: String,
    pub installed_only: bool,
    /// Visão extra da biblioteca: "favorites", "hidden" ou vazio.
    pub library_view: String,
    pub selected: Option<String>,
    pub installed: HashMap<String, Installed>,
    pub job: Option<(String, Arc<Progress>)>,
    pub sizes: HashMap<String, SizeInfo>,
    pub icons: HashMap<String, Image>,
    pub covers: HashMap<String, Image>,
    pub heroes: HashMap<String, Image>,
    pub last_played: LastPlayed,
    pub busy: u32,
    pub status: String,
    pub models: Models,
    pub dirty: bool,
    pub store: Store,
    pub store_open: bool,
    /// Jogo a abrir assim que a biblioteca terminar de atualizar.
    pub open_after_refresh: Option<String>,
    pub social: super::social::Social,
    pub storefront: super::storefront::Storefront,
    pub settings: crate::settings::Settings,
    /// Última checagem automática dos jogos grátis.
    pub free_checked: Option<std::time::Instant>,
    pub notices: super::notices::Notices,
    /// A janela está em foco; fora de foco, os avisos também vão para o Windows.
    pub window_focused: bool,
    /// Um aviso foi clicado: trazer a janela para a frente no próximo ciclo.
    pub raise_window: bool,
    pub libraries: super::libraries::Libraries,
    pub downloads: super::downloads::Downloads,
    /// Jogos instalados com versão nova na Epic.
    pub updates: std::collections::HashSet<String>,
    pub updates_checked: Option<std::time::Instant>,
    pub login_web: super::login_web::LoginWeb,
    /// Sem internet: biblioteca do cache e jogos abertos sem login.
    pub offline: bool,
    pub tray: Option<super::tray::Tray>,
    /// Mostrar a janela de novo (veio da bandeja) no próximo ciclo.
    pub show_window: bool,
    /// Versão nova do Lightning já baixada, esperando reiniciar (tag).
    pub app_update_ready: Option<String>,
    pub app_update_checked: Option<std::time::Instant>,
    /// A checagem foi pedida pelo menu: responder mesmo quando não há versão nova.
    pub app_update_manual: bool,
    /// Notas da versão nova (do latest.json), para o aviso.
    pub app_update_notes: String,
    /// Pedido para abrir/fechar o overlay (botão fechar dele ou atalho).
    pub overlay_toggle: bool,
    /// Contas vinculadas (plataforma, nome), carregadas ao abrir a página Conta.
    pub linked: Vec<(String, String)>,
    pub linked_model: Rc<VecModel<slint::SharedString>>,
    pub collections_model: Rc<VecModel<slint::SharedString>>,
    pub collection_member_model: Rc<VecModel<bool>>,
    /// Jogo cuja janela de coleções está aberta.
    pub collection_target: String,
    /// Conquistas por jogo (appName); `None` = o jogo não tem conquistas da Epic.
    pub achievements: HashMap<String, Result<Option<crate::achievements::Progress>, String>>,
    pub achievements_model: Rc<VecModel<crate::AchievementItem>>,
    /// Save na nuvem por jogo (appName).
    pub cloud: HashMap<String, Result<Option<crate::cloud::Info>, String>>,
    /// Regras do controle parental da conta.
    pub parental: Vec<crate::epic::ParentalRule>,
    pub parental_model: Rc<VecModel<crate::InfoItem>>,
}

impl State {
    pub fn new(tx: Sender<Msg>) -> Self {
        Self {
            tx: tx.clone(),
            session: None,
            games: epic::cached_library(), // aparece na hora, sem esperar rede
            search: String::new(),
            installed_only: false,
            library_view: String::new(),
            selected: None,
            installed: install::installed(),
            job: None,
            sizes: HashMap::new(),
            icons: HashMap::new(),
            covers: HashMap::new(),
            heroes: HashMap::new(),
            last_played: LastPlayed::load(),
            busy: 0,
            status: String::new(),
            models: Models::default(),
            dirty: true,
            store: Store::new(tx.clone()),
            open_after_refresh: None,
            store_open: false,
            social: Default::default(),
            storefront: Default::default(),
            settings: crate::settings::Settings::load(),
            free_checked: None,
            notices: Default::default(),
            window_focused: true,
            raise_window: false,
            libraries: Default::default(),
            downloads: Default::default(),
            updates: Default::default(),
            updates_checked: None,
            login_web: super::login_web::LoginWeb::new(tx.clone()),
            offline: false,
            tray: None,
            show_window: false,
            app_update_ready: None,
            app_update_checked: None,
            app_update_manual: false,
            app_update_notes: String::new(),
            overlay_toggle: false,
            linked: Vec::new(),
            linked_model: Default::default(),
            collections_model: Default::default(),
            collection_member_model: Default::default(),
            collection_target: String::new(),
            achievements: HashMap::new(),
            achievements_model: Default::default(),
            cloud: HashMap::new(),
            parental: Vec::new(),
            parental_model: Default::default(),
        }
    }

    /// Mostra o que há em cache e tenta retomar a sessão salva.
    pub fn start(&mut self) {
        self.check_app_update(false);
        self.rebuild_lists();
        self.load_covers();
        if epic::has_saved_session() {
            self.spawn(|| match epic::resume() {
                Some(Ok(session)) => Msg::LoggedIn(session),
                // Falha de rede (não de credencial): entra offline com a sessão salva.
                Some(Err(e)) if e.contains("error sending request") || e.contains("dns") || e.contains("connect") => {
                    match epic::saved_session() {
                        Some(s) => Msg::Offline(s),
                        None => Msg::Error(format!("Sem conexão ({e})")),
                    }
                }
                Some(Err(e)) => Msg::Error(format!("Sessão expirada, entre de novo ({e})")),
                None => Msg::Error(String::new()),
            });
        }
    }

    /// Roda `work` em outra thread, mantendo o indicador de ocupado até a resposta chegar.
    pub fn spawn(&mut self, work: impl FnOnce() -> Msg + Send + 'static) {
        self.busy += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    pub fn finish_task(&mut self) {
        self.busy = self.busy.saturating_sub(1);
    }

    pub fn game(&self, app: &str) -> Option<&Game> {
        self.games.iter().find(|g| g.app_name == app)
    }

    pub fn selected_game(&self) -> Option<&Game> {
        self.selected.as_deref().and_then(|app| self.game(app))
    }

    // ---------- Navegação e filtros ----------

    pub fn open_game(&mut self, app: &str) {
        self.store_open = false;
        self.storefront.web = false;
        self.downloads.page_open = false;
        if self.selected.as_deref() == Some(app) {
            return;
        }
        if self.game(app).is_none() {
            return;
        }
        self.reset_install_target();
        self.selected = Some(app.to_string());
        self.request_achievements(app);
        self.request_cloud(app);
        self.load_selected_hero();
    }

    pub fn go_home(&mut self) {
        self.downloads.page_open = false;
        self.store_open = false;
        self.storefront.web = false;
        self.selected = None;
    }

    pub fn set_search(&mut self, query: &str) {
        self.search = query.to_string();
        self.rebuild_lists();
    }

    pub fn set_installed_only(&mut self, installed_only: bool) {
        self.installed_only = installed_only;
        self.rebuild_lists();
    }

    // ---------- Listas mostradas ----------

    fn matches_filters(&self, game: &Game, query: &str) -> bool {
        let app = &game.app_name;
        let hidden = self.settings.hidden.contains(app);
        let view_ok = match self.library_view.as_str() {
            "favorites" => self.settings.favorites.contains(app) && !hidden,
            v if v.starts_with("col:") => self.settings.collections.get(&v[4..]).is_some_and(|c| c.contains(app)) && !hidden,
            // Ocultos só aparecem na própria visão.
            "hidden" => hidden,
            _ => !hidden,
        };
        // DLCs aparecem na página do jogo principal, não na grade.
        game.main_game.is_none() && view_ok && (!self.installed_only || self.installed.contains_key(app)) && game.title.to_lowercase().contains(query)
    }

    /// Ordem da grade conforme a escolha: alfabética, jogados recentemente ou tamanho.
    fn sort_games<'a>(&'a self, games: &mut Vec<&'a Game>) {
        match self.settings.library_sort.as_str() {
            "recent" => games.sort_by_key(|g| self.last_played.seconds_since(&g.app_name).unwrap_or(u64::MAX)),
            "size" => games.sort_by_key(|g| std::cmp::Reverse(self.installed.get(&g.app_name).map_or(0, |i| i.size))),
            _ => games.sort_by_key(|g| g.title.to_lowercase()),
        }
    }

    pub fn set_library_view(&mut self, view: &str) {
        self.library_view = view.to_string();
        self.installed_only = view == "installed";
        if view == "installed" {
            self.library_view.clear();
        }
        self.rebuild_lists();
    }

    pub fn cycle_library_sort(&mut self) {
        self.settings.library_sort = match self.settings.library_sort.as_str() {
            "" | "az" => "recent",
            "recent" => "size",
            _ => "az",
        }
        .into();
        self.settings.save();
        self.rebuild_lists();
    }

    /// DLCs do jogo (itens da biblioteca cujo jogo principal é ele).
    pub fn dlcs_of(&self, game: &Game) -> Vec<&Game> {
        self.games.iter().filter(|g| g.main_game.as_deref() == Some(game.catalog_item_id.as_str())).collect()
    }

    /// Instala a DLC na pasta do jogo principal (precisa dele instalado).
    pub fn install_dlc(&mut self, dlc_app: &str) {
        let Some(dlc) = self.game(dlc_app).cloned() else { return };
        let main = self.games.iter().find(|g| Some(g.catalog_item_id.as_str()) == dlc.main_game.as_deref()).cloned();
        let Some(dir) = main.and_then(|m| self.installed.get(&m.app_name).map(|i| i.path.clone())) else {
            self.status = "Instale o jogo principal antes da DLC.".into();
            return;
        };
        self.enqueue_install(dlc.app_name.clone(), dir);
    }

    /// Põe ou tira o jogo de uma coleção (criando a coleção se for nova).
    pub fn toggle_collection(&mut self, app: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let set = self.settings.collections.entry(name.to_string()).or_default();
        if !set.remove(app) {
            set.insert(app.to_string());
        }
        self.settings.save();
        self.rebuild_lists();
    }

    pub fn delete_collection(&mut self, name: &str) {
        self.settings.collections.remove(name);
        if self.library_view == format!("col:{name}") {
            self.library_view.clear();
        }
        self.settings.save();
        self.rebuild_lists();
    }

    /// Busca as conquistas do jogo uma vez (ao abrir a página dele).
    pub fn request_achievements(&mut self, app: &str) {
        if self.achievements.contains_key(app) {
            return;
        }
        let (Some(session), Some(game)) = (self.session.clone(), self.game(app).cloned()) else { return };
        self.achievements.insert(app.to_string(), Ok(None));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Achievements(game.app_name.clone(), crate::achievements::fetch(&session, &game.namespace)));
        });
    }

    pub fn request_cloud(&mut self, app: &str) {
        if self.cloud.contains_key(app) {
            return;
        }
        let (Some(session), Some(game)) = (self.session.clone(), self.game(app).cloned()) else { return };
        let dir = self.installed.get(app).map(|i| i.path.clone());
        self.cloud.insert(app.to_string(), Ok(None));
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::CloudInfo(game.app_name.clone(), crate::cloud::info(&session, &game, dir.as_deref())));
        });
    }

    /// Envia os saves locais para a nuvem como um save novo.
    pub fn upload_cloud(&mut self, app: &str) {
        let (Some(session), Some(game)) = (self.session.clone(), self.game(app).cloned()) else { return };
        let dir = self.installed.get(app).map(|i| i.path.clone());
        self.status = format!("Enviando os saves de {}…", game.title);
        // Depois do envio, a página mostra o save novo.
        self.cloud.remove(app);
        self.spawn(move || match crate::cloud::upload(&session, &game, dir.as_deref()) {
            Ok(text) => Msg::Status(text),
            Err(e) => Msg::Status(format!("Falha ao enviar os saves: {e}")),
        });
    }

    /// Restaura o save mais novo da nuvem (com cópia de segurança dos saves locais).
    pub fn restore_cloud(&mut self, app: &str) {
        let (Some(session), Some(game)) = (self.session.clone(), self.game(app).cloned()) else { return };
        let dir = self.installed.get(app).map(|i| i.path.clone());
        self.status = format!("Restaurando o save de {}…", game.title);
        self.spawn(move || match crate::cloud::restore_latest(&session, &game, dir.as_deref()) {
            Ok(text) => Msg::Status(text),
            Err(e) => Msg::Status(format!("Falha ao restaurar o save: {e}")),
        });
    }

    pub fn load_parental(&mut self) {
        let Some(session) = self.session.clone() else { return };
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Parental(crate::epic::parental_rules(&session)));
        });
    }

    /// O controle parental bloqueia o chat de texto ("ninguém")?
    pub fn text_chat_blocked(&self) -> bool {
        self.parental.iter().any(|r| r.namespace == "chat" && r.name == "text" && matches!(r.value.as_str(), Some("nobody" | "none")))
    }

    /// Procura versão nova do Lightning no GitHub (ao abrir, a cada 6 h ou pelo menu).
    pub fn check_app_update(&mut self, manual: bool) {
        if (!manual && self.settings.no_self_update) || self.app_update_ready.is_some() {
            if manual && self.app_update_ready.is_some() {
                self.status = "A versão nova já foi baixada: use \"Reiniciar\" no topo.".into();
            }
            return;
        }
        self.app_update_checked = Some(std::time::Instant::now());
        self.app_update_manual = manual;
        if manual {
            self.status = "Procurando atualizações do Lightning…".into();
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::SelfUpdate(crate::self_update::check()));
        });
    }

    /// Chamado pelo laço da janela: com o app aberto o dia todo, checa a cada 6 horas.
    pub fn tick_app_update(&mut self) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
        if self.app_update_checked.is_some_and(|t| t.elapsed() >= EVERY) {
            self.check_app_update(false);
        }
    }

    /// Fecha e reabre o Lightning já na versão nova (o executável foi trocado no disco).
    pub fn restart_app(&mut self) {
        if let Ok(exe) = std::env::current_exe() {
            if std::process::Command::new(exe).spawn().is_ok() {
                let _ = slint::quit_event_loop();
                return;
            }
        }
        self.status = "Não consegui reabrir sozinho; feche e abra o Lightning.".into();
    }

    pub fn toggle_favorite(&mut self, app: &str) {
        if !self.settings.favorites.remove(app) {
            self.settings.favorites.insert(app.to_string());
        }
        self.settings.save();
        self.rebuild_lists();
    }

    pub fn toggle_hidden(&mut self, app: &str) {
        if !self.settings.hidden.remove(app) {
            self.settings.hidden.insert(app.to_string());
        }
        self.settings.save();
        self.rebuild_lists();
    }

    fn item(&self, game: &Game) -> GameItem {
        GameItem {
            id: game.app_name.clone().into(),
            title: game.title.clone().into(),
            icon: self.icons.get(&game.app_name).cloned().unwrap_or_default(),
            cover: self.covers.get(&game.app_name).cloned().unwrap_or_default(),
            installed: self.installed.contains_key(&game.app_name),
            favorite: self.settings.favorites.contains(&game.app_name),
            hidden: self.settings.hidden.contains(&game.app_name),
        }
    }

    /// Refaz a lista filtrada e a prateleira de recentes.
    pub fn rebuild_lists(&mut self) {
        let query = self.search.to_lowercase();
        let mut visible: Vec<&Game> = self.games.iter().filter(|g| self.matches_filters(g, &query)).collect();
        self.sort_games(&mut visible);
        self.models.games.set_vec(visible.into_iter().map(|g| self.item(g)).collect::<Vec<_>>());

        let recent = self.last_played.most_recent(RECENT_LIMIT).into_iter().filter_map(|app| self.game(app));
        self.models.recent.set_vec(recent.map(|g| self.item(g)).collect::<Vec<_>>());

        if self.selected_game().is_none() {
            self.selected = None;
        }
    }

    /// Atualiza um único jogo nas listas, sem refazer tudo (ex.: chegou a capa).
    pub fn refresh_item(&self, app: &str) {
        let Some(game) = self.game(app) else { return };
        for model in [&self.models.games, &self.models.recent] {
            if let Some(row) = model.iter().position(|item| item.id == app) {
                model.set_row_data(row, self.item(game));
            }
        }
    }

    // ---------- Trabalho em segundo plano ----------

    pub fn refresh_library(&mut self) {
        let Some(session) = self.session.clone() else { return };
        self.status = "Atualizando biblioteca…".into();
        self.spawn(move || match epic::fetch_library(&session) {
            Ok(games) => Msg::Library(games),
            Err(e) => Msg::Error(e),
        });
    }

    /// Decodifica as capas que ainda não estão em memória.
    pub fn load_covers(&self) {
        let missing: Vec<_> = self
            .games
            .iter()
            .filter(|g| !self.covers.contains_key(&g.app_name))
            .filter_map(|g| Some((g.app_name.clone(), g.cover_path()?)))
            .collect();
        if missing.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for (app, path) in missing {
                if let Some(pixels) = images::decode_cover(&path) {
                    let _ = tx.send(Msg::Cover(app, pixels));
                }
            }
        });
    }

    pub fn load_selected_hero(&self) {
        let Some(game) = self.selected_game() else { return };
        if self.heroes.contains_key(&game.app_name) {
            return;
        }
        let Some(path) = game.hero_path() else { return };
        let (tx, app) = (self.tx.clone(), game.app_name.clone());
        std::thread::spawn(move || {
            if let Some(pixels) = images::decode_hero(&path) {
                let _ = tx.send(Msg::Hero(app, pixels));
            }
        });
    }

    /// Pede o tamanho de download do jogo, uma vez só e apenas com sessão ativa.
    pub fn request_sizes(&mut self, game: &Game) {
        if self.sizes.contains_key(&game.app_name) {
            return;
        }
        let Some(session) = self.session.clone() else { return };
        self.sizes.insert(game.app_name.clone(), Err("Calculando tamanho…".into()));
        let (game, tx) = (game.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Sizes(game.app_name.clone(), install::size_info(&session, &game)));
        });
    }
}
