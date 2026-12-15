//! Downloads no estilo da Steam: um jogo baixando por vez, uma fila "a seguir",
//! velocidade com histórico para o gráfico e a lista do que já terminou.

use super::format;
use super::state::{Msg, State};
use crate::install;
use crate::{DoneItem, QueueItem};
use slint::{Model, VecModel};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Quantas amostras de velocidade o gráfico mostra (uma por segundo).
const HISTORY: usize = 60;
const SAMPLE_EVERY: Duration = Duration::from_secs(1);

/// Jogo esperando na fila: instalação nova ou atualização.
#[derive(Clone)]
pub struct Pending {
    pub app: String,
    pub dir: PathBuf,
    pub update: bool,
}

pub struct Finished {
    pub app: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Default)]
pub struct Downloads {
    /// Esperando a vez: jogo e pasta de destino.
    pub queue: VecDeque<Pending>,
    /// O download atual é uma atualização (muda os textos e o aviso no fim).
    pub current_update: bool,
    pub finished: Vec<Finished>,
    pub page_open: bool,
    /// Velocidades recentes em bytes/s, da mais antiga para a mais nova.
    pub history: VecDeque<f64>,
    pub speed: f64,
    pub peak: f64,
    last_sample: Option<(Instant, u64)>,
    pub queue_model: Rc<VecModel<QueueItem>>,
    pub done_model: Rc<VecModel<DoneItem>>,
    pub graph_model: Rc<VecModel<f32>>,
}

fn speed_text(bytes_per_sec: f64) -> String {
    format!("{}/s", format::size(bytes_per_sec.max(0.0) as u64))
}

fn eta_text(remaining: u64, speed: f64) -> String {
    if speed < 1.0 {
        return String::new();
    }
    let secs = (remaining as f64 / speed) as u64;
    match secs {
        0..=59 => format!("{secs} s restantes"),
        60..=3599 => format!("{} min restantes", secs / 60),
        _ => format!("{} h {} min restantes", secs / 3600, secs % 3600 / 60),
    }
}

impl State {
    /// Põe o jogo na fila; começa na hora se nada estiver baixando.
    pub fn enqueue_install(&mut self, app: String, dir: PathBuf) {
        self.enqueue(Pending { app, dir, update: false });
    }

    /// Atualização: vai para a pasta onde o jogo já está.
    pub fn enqueue_update(&mut self, app: String) {
        let Some(dir) = self.installed.get(&app).map(|i| i.path.clone()) else { return };
        self.enqueue(Pending { app, dir, update: true });
    }

    fn enqueue(&mut self, item: Pending) {
        if self.job.as_ref().is_some_and(|(a, _)| *a == item.app) || self.downloads.queue.iter().any(|p| p.app == item.app) {
            return;
        }
        self.downloads.queue.push_back(item);
        self.start_next_download();
        self.rebuild_downloads();
    }

    fn start_next_download(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some(session) = self.session.clone() else { return };
        let Some(Pending { app, dir, update }) = self.downloads.queue.pop_front() else { return };
        let Some(game) = self.game(&app).cloned() else { return self.start_next_download() };
        self.downloads.current_update = update;
        let progress = Arc::new(install::Progress::default());
        self.job = Some((app.clone(), progress.clone()));
        self.downloads.history.clear();
        self.downloads.speed = 0.0;
        self.downloads.peak = 0.0;
        self.downloads.last_sample = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = if update { install::update(&session, &game, &progress) } else { install::install(&session, &game, &dir, &progress) };
            let _ = tx.send(Msg::InstallDone(app, result));
        });
    }

    /// Chamado quando uma instalação termina (com sucesso, erro ou cancelada).
    pub fn download_finished(&mut self, app: &str, result: &Result<(), String>) {
        let verb = if self.downloads.current_update { "Atualizado" } else { "Instalado" };
        let detail = match result {
            Ok(()) => self.installed.get(app).map_or(verb.into(), |i| format!("{verb} · {}", format::size(i.size))),
            Err(e) => e.clone(),
        };
        self.downloads.finished.insert(0, Finished { app: app.to_string(), ok: result.is_ok(), detail });
        self.downloads.history.clear();
        self.downloads.speed = 0.0;
        self.start_next_download();
        self.rebuild_downloads();
    }

    /// Mede a velocidade uma vez por segundo enquanto há download.
    pub fn sample_download(&mut self) {
        let Some((_, progress)) = &self.job else { return };
        let done = progress.done.load(Ordering::Relaxed);
        let now = Instant::now();
        let d = &mut self.downloads;
        match d.last_sample {
            Some((t, before)) if now.duration_since(t) >= SAMPLE_EVERY => {
                let speed = done.saturating_sub(before) as f64 / now.duration_since(t).as_secs_f64();
                d.speed = speed;
                d.peak = d.peak.max(speed);
                d.history.push_back(speed);
                while d.history.len() > HISTORY {
                    d.history.pop_front();
                }
                d.last_sample = Some((now, done));
                let peak = d.peak.max(1.0);
                let bars: Vec<f32> = (0..HISTORY.saturating_sub(d.history.len()))
                    .map(|_| 0.0)
                    .chain(d.history.iter().map(|s| (*s / peak) as f32))
                    .collect();
                d.graph_model.set_vec(bars);
            }
            Some(_) => {}
            None => d.last_sample = Some((now, done)),
        }
    }

    pub fn download_stats(&self) -> (String, String, String) {
        let d = &self.downloads;
        let eta = self.job.as_ref().map_or(String::new(), |(_, p)| {
            let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
            eta_text(total.saturating_sub(done), d.speed)
        });
        (speed_text(d.speed), speed_text(d.peak), eta)
    }

    pub fn rebuild_downloads(&self) {
        let d = &self.downloads;
        let queue: Vec<QueueItem> = d
            .queue
            .iter()
            .map(|p| QueueItem {
                id: p.app.clone().into(),
                title: self.game(&p.app).map_or(p.app.clone(), |g| g.title.clone()).into(),
                image: self.covers.get(&p.app).cloned().unwrap_or_default(),
                detail: match (p.update, self.sizes.get(&p.app)) {
                    (true, _) => format!("ATUALIZAÇÃO · {}", p.dir.display()),
                    (false, Some(Ok((download, _)))) => format!("{} · {}", format::size(*download), p.dir.display()),
                    _ => p.dir.display().to_string(),
                }
                .into(),
            })
            .collect();
        if d.queue_model.iter().ne(queue.iter().cloned()) {
            d.queue_model.set_vec(queue);
        }
        let done: Vec<DoneItem> = d
            .finished
            .iter()
            .map(|f| DoneItem {
                id: f.app.clone().into(),
                title: self.game(&f.app).map_or(f.app.clone(), |g| g.title.clone()).into(),
                image: self.covers.get(&f.app).cloned().unwrap_or_default(),
                ok: f.ok,
                installed: self.installed.contains_key(&f.app),
                detail: f.detail.clone().into(),
            })
            .collect();
        if d.done_model.iter().ne(done.iter().cloned()) {
            d.done_model.set_vec(done);
        }
    }

    pub fn open_downloads(&mut self) {
        self.downloads.page_open = true;
        self.store_open = false;
        self.storefront.web = false;
        self.rebuild_downloads();
    }

    pub fn close_downloads(&mut self) {
        self.downloads.page_open = false;
    }

    pub fn remove_from_queue(&mut self, app: &str) {
        self.downloads.queue.retain(|p| p.app != app);
        self.rebuild_downloads();
    }

    /// Leva para o topo da fila (é o próximo a baixar).
    pub fn queue_first(&mut self, app: &str) {
        if let Some(i) = self.downloads.queue.iter().position(|p| p.app == app) {
            if let Some(item) = self.downloads.queue.remove(i) {
                self.downloads.queue.push_front(item);
            }
        }
        self.rebuild_downloads();
    }

    pub fn clear_finished(&mut self) {
        self.downloads.finished.clear();
        self.rebuild_downloads();
    }
}

// ---------- Atualizações ----------

/// De quanto em quanto tempo conferir se saiu versão nova.
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(3 * 3600);

impl State {
    pub fn check_updates(&mut self) {
        if self.session.is_none() || self.installed.is_empty() {
            return;
        }
        if self.updates_checked.is_some_and(|t| t.elapsed() < UPDATE_CHECK_EVERY) {
            return;
        }
        self.updates_checked = Some(Instant::now());
        let (session, tx) = (self.session.clone().unwrap(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Updates(install::latest_versions(&session)));
        });
    }

    pub fn updates_done(&mut self, result: Result<std::collections::HashMap<String, String>, String>) {
        let Ok(latest) = result else { return };
        let found: Vec<String> = self
            .installed
            .iter()
            .filter(|(app, i)| latest.get(*app).is_some_and(|v| *v != i.version))
            .map(|(app, _)| app.clone())
            .collect();
        let new: Vec<String> = found.iter().filter(|a| !self.updates.contains(*a)).cloned().collect();
        self.updates = found.into_iter().collect();
        for app in new {
            let title = self.game(&app).map_or(app.clone(), |g| g.title.clone());
            if self.settings.manual_updates {
                self.notify("installed", "Atualização disponível".into(), title, super::notices::Target::Game(app.clone()));
            } else {
                self.enqueue_update(app);
            }
        }
    }

    /// Botão "Atualizar" da página do jogo.
    pub fn update_game(&mut self, app: &str) {
        self.enqueue_update(app.to_string());
    }

    pub fn toggle_auto_update(&mut self) {
        self.settings.manual_updates = !self.settings.manual_updates;
        self.settings.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_is_readable() {
        assert_eq!(eta_text(1000, 0.0), "");
        assert_eq!(eta_text(30, 1.0), "30 s restantes");
        assert_eq!(eta_text(600, 1.0), "10 min restantes");
        assert_eq!(eta_text(3900, 1.0), "1 h 5 min restantes");
    }
}
