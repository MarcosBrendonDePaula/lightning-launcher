//! Copia o estado para as propriedades da janela.

use super::format;
use super::state::{Models, State};
use crate::epic::{self, Game};
use crate::{AppWindow, DownloadJob, FriendItem, GameDetails, InfoItem};
use slint::SharedString;
use slint::{Model, ModelRc, VecModel};
use std::sync::atomic::Ordering;

/// Entrega à janela as listas que ela observa; feito uma vez, na abertura.
pub fn attach_models(ui: &AppWindow, models: &Models) {
    ui.set_games(ModelRc::from(models.games.clone()));
    ui.set_recent_games(ModelRc::from(models.recent.clone()));
    ui.set_current_stats(ModelRc::from(models.stats.clone()));
    ui.set_current_details(ModelRc::from(models.details.clone()));
    ui.set_current_dlcs(ModelRc::from(models.dlcs.clone()));
}

pub fn attach_store(ui: &AppWindow, models: &super::storefront::StoreModels) {
    ui.set_store_free(ModelRc::from(models.free.clone()));
    ui.set_store_deals(ModelRc::from(models.deals.clone()));
    ui.set_store_news(ModelRc::from(models.news.clone()));
    ui.set_store_results(ModelRc::from(models.results.clone()));
    ui.set_store_wishlist(ModelRc::from(models.wishlist.clone()));
}

pub fn attach_social(ui: &AppWindow, models: &super::social::SocialModels) {
    ui.set_friends(ModelRc::from(models.friends.clone()));
    ui.set_friend_requests(ModelRc::from(models.requests.clone()));
    ui.set_friend_requests_sent(ModelRc::from(models.sent.clone()));
    ui.set_chat_lines(ModelRc::from(models.chat.clone()));
    ui.set_friend_groups(ModelRc::from(models.groups.clone()));
}

pub fn sync(ui: &AppWindow, st: &mut State) {
    sync_session(ui, st);
    sync_library(ui, st);
    sync_job(ui, st);
    sync_current(ui, st);
    sync_social(ui, st);
    sync_store(ui, st);
}

fn sync_store(ui: &AppWindow, st: &State) {
    let sf = &st.storefront;
    ui.set_store_web(sf.web);
    ui.set_store_sort(SharedString::from(st.settings.store_sort.as_str()));
    ui.set_store_on_sale(st.settings.store_on_sale);
    ui.set_auto_claim(st.settings.auto_claim_free);
    ui.set_notify_online(st.settings.notify_friend_online);
    ui.set_notices_unread(st.notices.unread());
    ui.set_libraries_open(st.libraries.dialog_open);
    ui.set_libraries_status(SharedString::from(st.libraries.status.as_str()));
    ui.set_install_library(st.libraries.target as i32);
    ui.set_library_view(st.libraries.view as i32);
    ui.set_install_dialog_open(st.libraries.install_dialog);
    ui.set_install_moving(st.libraries.moving);
    ui.set_downloads_open(st.downloads.page_open);
    ui.set_auto_update(!st.settings.manual_updates);
    ui.set_download_limit_kb(st.settings.download_limit_kb as i32);
    ui.set_start_with_windows(st.settings.start_with_windows);
    ui.set_close_to_tray(!st.settings.quit_on_close);
    ui.set_self_update(!st.settings.no_self_update);
    ui.set_app_update_ready(st.app_update_ready.clone().unwrap_or_default().into());
    let linked: Vec<SharedString> = st.linked.iter().map(|(k, n)| SharedString::from(format!("{k} · {n}"))).collect();
    if st.linked_model.iter().ne(linked.iter().cloned()) {
        st.linked_model.set_vec(linked);
    }
    ui.set_queue_count(st.downloads.queue.len() as i32);
    ui.set_library_checked(st.libraries.checked.len() as i32);
    ui.set_install_path(SharedString::from(st.install_target().map(|p| p.display().to_string()).unwrap_or_default()));
    ui.set_store_loading(sf.loading > 0);
    ui.set_store_status(SharedString::from(sf.status.as_str()));
    ui.set_store_query(SharedString::from(sf.search.as_str()));
    ui.set_store_detail_open(sf.detail.is_some());
    ui.set_store_detail(st.store_detail());
}

fn sync_social(ui: &AppWindow, st: &State) {
    let social = &st.social;
    ui.set_friends_open(social.panel_open);
    ui.set_friends_online(social.online_count());
    ui.set_friends_unread(social.unread_total());
    ui.set_social_connected(social.connected);
    ui.set_social_status(social.status.clone().into());
    let friend = social.open_friend();
    ui.set_chat_open(friend.is_some());
    ui.set_chat_friend(friend.unwrap_or_else(FriendItem::default));
}

fn sync_session(ui: &AppWindow, st: &State) {
    // Com sessão salva, já mostra a biblioteca em cache enquanto o login é retomado.
    let resuming = st.busy > 0 && epic::has_saved_session();
    ui.set_logged_in(st.session.is_some() || resuming);
    ui.set_web_login(st.login_web.open && st.session.is_none());
    ui.set_busy(st.busy > 0);
    ui.set_store_open(st.store_open);
    ui.set_status(st.status.clone().into());
    ui.set_display_name(st.session.as_ref().map(|s| s.display_name.clone()).unwrap_or_default().into());
}

fn sync_library(ui: &AppWindow, st: &State) {
    ui.set_total_games(st.games.len() as i32);
    ui.set_installed_count(st.games.iter().filter(|g| st.installed.contains_key(&g.app_name)).count() as i32);
    ui.set_installed_only(st.installed_only);
    ui.set_library_filter(SharedString::from(if st.installed_only { "installed" } else { st.library_view.as_str() }));
    let names: Vec<SharedString> = st.settings.collections.keys().map(|k| SharedString::from(k.as_str())).collect();
    if st.collections_model.iter().ne(names.iter().cloned()) {
        st.collections_model.set_vec(names);
    }
    // Coleções do jogo do menu de contexto (marcadas na janela de coleções).
    let member: Vec<bool> = st.settings.collections.values().map(|c| c.contains(st.collection_target.as_str())).collect();
    if st.collection_member_model.iter().ne(member.iter().cloned()) {
        st.collection_member_model.set_vec(member);
    }
    ui.set_library_sort_label(SharedString::from(match st.settings.library_sort.as_str() {
        "recent" => "Jogados recentemente",
        "size" => "Tamanho instalado",
        _ => "Alfabética (A-Z)",
    }));
    ui.set_searching(!st.search.is_empty());
}

fn sync_job(ui: &AppWindow, st: &State) {
    // Com fila, só não dá para pedir de novo o jogo que já está baixando ou esperando.
    let busy_app = |app: &str| st.job.as_ref().is_some_and(|(a, _)| a == app) || st.downloads.queue.iter().any(|p| p.app == app);
    ui.set_can_install(st.selected.as_deref().is_none_or(|app| !busy_app(app)));
    let Some((app, progress)) = &st.job else {
        ui.set_job(DownloadJob::default());
        return;
    };
    let title = st.game(app).map_or(app.clone(), |g| g.title.clone());
    ui.set_job(DownloadJob { active: true, id: app.into(), title: title.into() });

    let done = progress.done.load(Ordering::Relaxed);
    let total = progress.total.load(Ordering::Relaxed).max(1);
    ui.set_job_progress(done as f32 / total as f32);
    ui.set_job_text(format!("{} / {}", format::size(done), format::size(total)).into());
    ui.set_job_phase(progress.phase.lock().unwrap().clone().into());
    let (speed, peak, eta) = st.download_stats();
    ui.set_job_speed(speed.into());
    ui.set_job_peak(peak.into());
    ui.set_job_eta(eta.into());
    let (disk, storage) = st.disk_stats();
    ui.set_job_disk(disk.into());
    ui.set_job_storage(storage.into());
    ui.set_job_image(st.heroes.get(app).or_else(|| st.covers.get(app)).cloned().unwrap_or_default());
}

fn sync_current(ui: &AppWindow, st: &mut State) {
    let Some(game) = st.selected_game().cloned() else {
        ui.set_current(GameDetails::default());
        return;
    };
    let installed = st.installed.contains_key(&game.app_name);
    if !installed {
        st.request_sizes(&game);
    }

    let app = &game.app_name;
    ui.set_current(GameDetails {
        id: app.into(),
        title: game.title.clone().into(),
        description: game.description.clone().into(),
        // Enquanto o banner não chega, a capa ocupa o lugar.
        hero: st.heroes.get(app).or_else(|| st.covers.get(app)).cloned().unwrap_or_default(),
        installed,
        installing: st.job.as_ref().is_some_and(|(job_app, _)| job_app == app),
        update_available: installed && st.updates.contains(app.as_str()),
        update_queued: st.downloads.queue.iter().any(|p| p.app == *app),
        launch_args: st.settings.launch_args.get(app.as_str()).cloned().unwrap_or_default().into(),
    });
    let dlcs: Vec<crate::DlcItem> = st
        .dlcs_of(&game)
        .into_iter()
        .map(|d| crate::DlcItem {
            id: d.app_name.clone().into(),
            title: d.title.clone().into(),
            installed: st.installed.contains_key(&d.app_name),
            busy: st.job.as_ref().is_some_and(|(a, _)| *a == d.app_name) || st.downloads.queue.iter().any(|p| p.app == d.app_name),
        })
        .collect();
    set_if_changed(&st.models.dlcs, dlcs);
    let (summary, rows) = match st.achievements.get(app.as_str()) {
        Some(Ok(Some(p))) => (
            format!("{} de {} desbloqueadas  ·  {} / {} XP", p.unlocked, p.total, p.xp, p.total_xp),
            p.list
                .iter()
                .map(|a| crate::AchievementItem {
                    title: if a.hidden && !a.unlocked { "Conquista secreta".into() } else { a.title.clone().into() },
                    description: if a.hidden && !a.unlocked { "Desbloqueie para ver.".into() } else { a.description.clone().into() },
                    xp: a.xp,
                    unlocked: a.unlocked,
                })
                .collect(),
        ),
        Some(Ok(None)) => ("Este jogo não tem conquistas da Epic.".to_string(), Vec::new()),
        Some(Err(e)) => (format!("Não consegui carregar as conquistas: {e}"), Vec::new()),
        None => ("Carregando conquistas…".to_string(), Vec::new()),
    };
    ui.set_achievements_summary(summary.into());
    let (cloud_text, cloud_ok) = match st.cloud.get(app.as_str()) {
        Some(Ok(Some(c))) => (
            format!(
                "{}{}",
                if c.date.is_empty() {
                    "Ainda não há save na nuvem para este jogo.".to_string()
                } else {
                    format!("Save na nuvem de {}  ·  {} arquivo(s), {}", c.date, c.files, format::size(c.size))
                },
                c.folder.as_ref().map_or(String::new(), |f| format!("\nPasta: {}", f.display()))
            ),
            c.folder.is_some(),
        ),
        Some(Ok(None)) => ("Nenhum save na nuvem para este jogo.".to_string(), false),
        Some(Err(e)) => (e.clone(), false),
        None => (String::new(), false),
    };
    ui.set_cloud_text(cloud_text.into());
    ui.set_cloud_restorable(cloud_ok && matches!(st.cloud.get(app.as_str()), Some(Ok(Some(c))) if !c.date.is_empty()));
    ui.set_cloud_uploadable(cloud_ok);
    set_if_changed(&st.achievements_model, rows);
    set_if_changed(&st.models.stats, stats(st, &game));
    set_if_changed(&st.models.details, details(st, &game));
}

fn info(label: &str, value: impl Into<String>) -> InfoItem {
    InfoItem { label: label.into(), value: value.into().into() }
}

/// Números mostrados ao lado do botão principal da página do jogo.
fn stats(st: &State, game: &Game) -> Vec<InfoItem> {
    if let Some(installed) = st.installed.get(&game.app_name) {
        let last_session = st.last_played.seconds_since(&game.app_name).map_or("Nunca".into(), format::time_ago);
        return vec![
            info("ÚLTIMA SESSÃO", last_session),
            info("ESPAÇO EM DISCO", format::size(installed.size)),
            info("VERSÃO", installed.version.clone()),
        ];
    }
    match st.sizes.get(&game.app_name) {
        Some(Ok((download, on_disk))) => vec![
            info("DOWNLOAD", format::size(*download)),
            info("ESPAÇO NECESSÁRIO", format::size(*on_disk)),
        ],
        Some(Err(message)) => vec![info("TAMANHO", message.clone())],
        None => vec![info("TAMANHO", "Entre na conta para calcular")],
    }
}

fn details(st: &State, game: &Game) -> Vec<InfoItem> {
    let mut items = Vec::new();
    if !game.developer.is_empty() {
        items.push(info("DESENVOLVEDOR", game.developer.clone()));
    }
    items.push(info("IDENTIFICADOR", game.app_name.clone()));
    if let Some(installed) = st.installed.get(&game.app_name) {
        items.push(info("PASTA DE INSTALAÇÃO", installed.path.display().to_string()));
    }
    items
}

/// Evita redesenhar a lista quando o conteúdo é o mesmo (o sync roda a cada
/// intervalo durante uma instalação).
fn set_if_changed<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.iter().ne(rows.iter().cloned()) {
        model.set_vec(rows);
    }
}
