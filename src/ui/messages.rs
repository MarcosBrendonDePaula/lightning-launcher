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
            st.offline = false;
            st.session = Some(session);
            // A aba LOJA pode ter sido aberta antes do login terminar de ser retomado.
            if st.store_open {
                st.open_store();
            }
            st.status.clear();
            st.refresh_library();
            st.start_social();
            // Downloads que entraram na fila antes do login começam agora.
            st.start_next_download();
        }
        Msg::Library(games) => {
            st.finish_task();
            st.status = format!("{} jogos", games.len());
            st.games = games.clone();
            st.rebuild_lists();
            st.rebuild_store();
            st.check_free_games();
            st.check_updates();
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
            st.rebuild_libraries();
        }
        // Cancelamento causado pela pausa: o item volta para a fila, sem aviso de falha.
        Msg::InstallDone(_, _) if st.downloads.pausing => {
            st.job = None;
            st.installed = install::installed();
            st.download_paused();
        }
        Msg::InstallDone(app, result) => {
            let phase = st.job.as_ref().map(|(_, p)| p.phase.lock().unwrap().clone()).unwrap_or_default();
            // O tipo é lido antes de `download_finished`, que já passa para o próximo da fila.
            let kind = st.current_kind();
            let was_update = kind == super::downloads::Kind::Update;
            st.job = None;
            st.installed = install::installed();
            st.rebuild_lists();
            st.rebuild_libraries();
            st.download_finished(&app, &result, phase.clone());
            let title = st.game(&app).map_or(app.clone(), |g| g.title.clone());
            st.status = match &result {
                Ok(()) if was_update => format!("{title} atualizado"),
                Ok(()) if kind == super::downloads::Kind::Repair => format!("{title}: {phase}"),
                Ok(()) if kind == super::downloads::Kind::Move => format!("{title} movido"),
                Ok(()) => format!("{title} instalado"),
                Err(e) => format!("Falha ao instalar: {e}"),
            };
            if result.is_ok() {
                st.updates.remove(&app);
                // Primeira instalação (ou versão nova): roda os pré-requisitos do jogo, se houver.
                if matches!(kind, super::downloads::Kind::Install | super::downloads::Kind::Update) {
                    let (tx, app2) = (st.tx.clone(), app.clone());
                    std::thread::spawn(move || {
                        let msg = match install::run_prereqs(&app2) {
                            Ok(true) => Msg::Status("Pré-requisitos do jogo instalados".into()),
                            Ok(false) => return,
                            Err(e) => Msg::Status(e),
                        };
                        let _ = tx.send(msg);
                    });
                }
            }
            match result {
                Ok(()) if kind == super::downloads::Kind::Move => st.notify("installed", "Jogo movido".into(), format!("{title} está na nova pasta"), super::notices::Target::Game(app.clone())),
                Ok(()) if kind == super::downloads::Kind::Repair => st.notify("installed", "Verificação concluída".into(), format!("{title}: {phase}"), super::notices::Target::Game(app.clone())),
                Ok(()) if was_update => st.notify("installed", "Atualização concluída".into(), format!("{title} foi atualizado"), super::notices::Target::Game(app.clone())),
                Ok(()) => st.notify("installed", "Instalação concluída".into(), format!("{title} está pronto para jogar"), super::notices::Target::Game(app.clone())),
                Err(e) => st.notify("error", format!("Falha ao instalar {title}"), e, super::notices::Target::Game(app.clone())),
            }
        }
        Msg::Offline(session) => {
            st.finish_task();
            st.offline = true;
            st.session = Some(session);
            st.status = "Sem internet: modo offline (biblioteca do cache, jogos abrem sem login)".into();
        }
        Msg::LaunchedOffline(game) => {
            st.finish_task();
            st.last_played.record(&game.app_name);
            st.rebuild_lists();
            st.status = format!("{} aberto offline", game.title);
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
        Msg::Friends(Ok(list)) => st.friends_loaded(list),
        Msg::Friends(Err(e)) => {
            st.social.status = e;
        }
        Msg::FriendAnswered(result) => {
            match result {
                Ok(message) => {
                    st.social.status = message;
                    st.refresh_friends();
                }
                Err(e) => st.social.status = e,
            }
        }
        Msg::Social(event) => st.handle_social(event),
        Msg::ChatHistory(id, history) => st.apply_history(id, history),
        Msg::StoreGraphql(id, result) => st.store_graphql_done(id, result),
        Msg::StoreFree(result) => st.store_free_done(result),
        Msg::AutoClaimFree(result) => st.auto_claim_done(result),
        Msg::NoticeClicked(id) => st.notice_activated(id),
        Msg::WebLoginCode(code) => {
            st.login_web.open = false;
            st.login(code);
        }
        Msg::Updates(result) => st.updates_done(result),
        Msg::StoreProduct(id, result) => st.store_product_done(id, result),
        Msg::StoreImage(url, shape, pixels) => st.store_image_done(url, shape, pixels),
        Msg::Status(text) => st.status = text,
        Msg::Linked(Ok(list)) => st.linked = list,
        Msg::Parental(Ok(rules)) => {
            let rows: Vec<crate::InfoItem> = rules
                .iter()
                .filter(|r| r.namespace != "communications")
                .map(|r| crate::InfoItem { label: r.label.clone().into(), value: crate::epic::parental_value_text(&r.value).into() })
                .collect();
            st.parental_model.set_vec(rows);
            st.parental = rules;
        }
        Msg::Parental(Err(e)) => st.libraries.status = e,
        Msg::CloudInfo(app, result) => {
            st.cloud.insert(app, result);
        }
        Msg::Achievements(app, result) => {
            st.achievements.insert(app, result);
        }
        Msg::Groups(Ok(groups)) => {
            st.social.groups = groups;
            st.social.rebuild();
        }
        Msg::Groups(Err(e)) => st.social.status = e,
        Msg::GroupCreated(result) => {
            match result {
                Ok(text) => st.social.status = text,
                Err(e) => st.social.status = e,
            }
            st.refresh_groups();
        }
        Msg::Linked(Err(e)) => st.libraries.status = e,
        Msg::SelfUpdate(Ok(Some(update))) => {
            st.app_update_manual = false;
            st.status = format!("Baixando o Lightning {}…", update.tag);
            st.app_update_notes = update.notes.clone();
            let tx = st.tx.clone();
            std::thread::spawn(move || {
                let tag = update.tag.clone();
                let _ = tx.send(Msg::SelfUpdateInstalled(crate::self_update::install(&update).map(|()| tag)));
            });
        }
        Msg::SelfUpdate(Ok(None)) => {
            if std::mem::take(&mut st.app_update_manual) {
                st.status = format!("Você já está na versão mais recente ({}).", env!("CARGO_PKG_VERSION"));
            }
        }
        Msg::SelfUpdate(Err(e)) => {
            if std::mem::take(&mut st.app_update_manual) {
                st.status = e;
            }
        }
        Msg::SelfUpdateInstalled(Ok(tag)) => {
            st.app_update_ready = Some(tag.clone());
            let notes = st.app_update_notes.lines().next().unwrap_or_default().to_string();
            let body = if notes.is_empty() { "Clique em Reiniciar no topo para usar a versão nova.".to_string() } else { format!("{notes} — clique em Reiniciar no topo.") };
            st.notify("installed", format!("Lightning {tag} pronto"), body, super::notices::Target::FriendRequests);
            st.status = format!("Lightning {tag} instalado: reabra para usar");
        }
        Msg::SelfUpdateInstalled(Err(e)) => st.status = e,
        Msg::Error(e) => {
            st.finish_task();
            st.status = e;
        }
    }
}

/// Laço leve: a cada intervalo aplica as mensagens pendentes e atualiza a tela.
/// O timer devolvido precisa continuar vivo enquanto a janela existir.
pub fn start_pump(ui: &AppWindow, st: Rc<RefCell<State>>, rx: Receiver<Msg>, started: Instant, mut overlay: Option<super::overlay::Overlay>) -> Timer {
    let timer = Timer::default();
    let weak = ui.as_weak();
    let mut first_tick = true;
    timer.start(TimerMode::Repeated, POLL_INTERVAL, move || {
        let Some(ui) = weak.upgrade() else { return };
        // Maximizar também pode vir do sistema (Win+↑, encaixe na borda da tela).
        let maximized = ui.window().is_maximized();
        if ui.get_window_maximized() != maximized {
            ui.set_window_maximized(maximized);
        }
        if std::mem::take(&mut first_tick) {
            ui.set_startup(format!("abriu em {} ms", started.elapsed().as_millis()).into());
        }
        let mut st = st.borrow_mut();
        let mut changed = false;
        // Overlay: Shift+F3 (ou o X dele) abre e fecha.
        if let Some(ov) = overlay.as_mut() {
            if ov.hotkey_pressed() || std::mem::take(&mut st.overlay_toggle) {
                ov.toggle();
                changed = true;
            }
            ov.sync(&st);
        }
        // Cliques no ícone da bandeja.
        let actions = st.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
        for action in actions {
            match action {
                super::tray::TrayAction::Quit => {
                    let _ = slint::quit_event_loop();
                }
                super::tray::TrayAction::Show => st.show_window = true,
                super::tray::TrayAction::Library => {
                    st.go_home();
                    st.show_window = true;
                }
                super::tray::TrayAction::Store => {
                    st.open_store();
                    st.show_window = true;
                }
                super::tray::TrayAction::Downloads => {
                    st.open_downloads();
                    st.show_window = true;
                }
            }
            changed = true;
        }
        if std::mem::take(&mut st.show_window) {
            let _ = ui.window().show();
            st.raise_window = true;
        }
        st.window_focused = {
            use slint::winit_030::WinitWindowAccessor;
            ui.window().with_winit_window(|w| w.has_focus()).unwrap_or(true)
        };
        if std::mem::take(&mut st.raise_window) {
            ui.window().set_minimized(false);
            use slint::winit_030::WinitWindowAccessor;
            ui.window().with_winit_window(|w| w.focus_window());
        }
        while let Ok(msg) = rx.try_recv() {
            handle(&mut st, msg);
            changed = true;
        }
        st.tick_social();
        st.sample_download();
        st.check_free_games();
        st.check_updates();
        st.tick_app_update();
        // Login embutido: só enquanto não há sessão.
        let login_visible = st.login_web.open && st.session.is_none();
        if let Err(e) = st.login_web.tick(&ui, login_visible) {
            st.login_web.open = false;
            st.status = e;
            changed = true;
        }
        // A página web só aparece no checkout; a vitrine é nativa.
        let store_visible = st.store_open && st.storefront.web && st.session.is_some();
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
