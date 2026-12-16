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

/// O que um item da fila faz.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Install,
    Update,
    /// Verificar arquivos e baixar de novo só os estragados.
    Repair,
    /// Mover a instalação para `dir` (outra pasta de biblioteca).
    Move,
}

/// Jogo esperando na fila.
#[derive(Clone)]
pub struct Pending {
    pub app: String,
    pub dir: PathBuf,
    pub kind: Kind,
    /// Pausado pelo usuário: fica na fila, mas não começa sozinho.
    pub paused: bool,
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
    /// Item que está baixando agora (para pausar e para os textos do fim).
    pub current: Option<Pending>,
    /// O cancelamento em curso é uma pausa: o item volta para a fila.
    pub pausing: bool,
    pub finished: Vec<Finished>,
    pub page_open: bool,
    /// Velocidades recentes em bytes/s, da mais antiga para a mais nova.
    pub history: VecDeque<f64>,
    pub speed: f64,
    pub peak: f64,
    last_sample: Option<(Instant, u64)>,
    /// Gravação no disco: velocidade atual, histórico e última amostra (bytes gravados).
    pub disk_speed: f64,
    pub disk_history: VecDeque<f64>,
    last_written: u64,
    pub disk_graph_model: Rc<VecModel<f32>>,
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
        self.enqueue(Pending { app, dir, kind: Kind::Install, paused: false });
    }

    /// Atualização: vai para a pasta onde o jogo já está.
    pub fn enqueue_update(&mut self, app: String) {
        let Some(dir) = self.installed.get(&app).map(|i| i.path.clone()) else { return };
        self.enqueue(Pending { app, dir, kind: Kind::Update, paused: false });
    }

    /// Verificar arquivos: confere cada arquivo pelo SHA-1 e repara os que estiverem errados.
    pub fn enqueue_repair(&mut self, app: String) {
        let Some(dir) = self.installed.get(&app).map(|i| i.path.clone()) else { return };
        self.enqueue(Pending { app, dir, kind: Kind::Repair, paused: false });
    }

    pub fn enqueue(&mut self, item: Pending) {
        if self.job.as_ref().is_some_and(|(a, _)| *a == item.app) || self.downloads.queue.iter().any(|p| p.app == item.app) {
            return;
        }
        self.downloads.queue.push_back(item);
        self.start_next_download();
        self.rebuild_downloads();
    }

    pub fn start_next_download(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some(session) = self.session.clone() else { return };
        // O primeiro da fila que não esteja pausado.
        let Some(pos) = self.downloads.queue.iter().position(|p| !p.paused) else { return };
        let Some(item) = self.downloads.queue.remove(pos) else { return };
        let Some(game) = self.game(&item.app).cloned() else { return self.start_next_download() };
        let (app, dir, kind) = (item.app.clone(), item.dir.clone(), item.kind);
        self.downloads.current = Some(item);
        let progress = Arc::new(install::Progress::default());
        progress.limit.store(self.settings.download_limit_kb * 1024, Ordering::Relaxed);
        self.job = Some((app.clone(), progress.clone()));
        self.clear_speed_graph();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = match kind {
                Kind::Install => install::install(&session, &game, &dir, &progress),
                Kind::Update => install::update(&session, &game, &progress),
                Kind::Repair => install::repair(&session, &game, &progress).map(|_| ()),
                Kind::Move => install::move_game(&app, &dir, &progress),
            };
            let _ = tx.send(Msg::InstallDone(app, result));
        });
    }

    /// Chamado quando uma instalação termina (com sucesso, erro ou cancelada).
    pub fn download_finished(&mut self, app: &str, result: &Result<(), String>, phase: String) {
        let kind = self.current_kind();
        self.downloads.current = None;
        let verb = match kind {
            Kind::Install => "Instalado".to_string(),
            Kind::Update => "Atualizado".to_string(),
            // A fase final já diz se reparou algo ou se estava tudo certo.
            Kind::Repair => phase,
            Kind::Move => "Movido".to_string(),
        };
        let detail = match result {
            Ok(()) => self.installed.get(app).map_or(verb.clone(), |i| format!("{verb} · {}", format::size(i.size))),
            Err(e) => e.clone(),
        };
        self.downloads.finished.insert(0, Finished { app: app.to_string(), ok: result.is_ok(), detail });
        self.clear_speed_graph();
        self.start_next_download();
        self.rebuild_downloads();
    }

    /// Mede a velocidade uma vez por segundo enquanto há download.
    pub fn sample_download(&mut self) {
        let Some((_, progress)) = &self.job else { return };
        let done = progress.done.load(Ordering::Relaxed);
        let written = progress.written.load(Ordering::Relaxed);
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
                // Disco: bytes gravados no mesmo intervalo.
                let secs = SAMPLE_EVERY.as_secs_f64();
                d.disk_speed = written.saturating_sub(d.last_written) as f64 / secs;
                d.last_written = written;
                d.disk_history.push_back(d.disk_speed);
                while d.disk_history.len() > HISTORY {
                    d.disk_history.pop_front();
                }
                // As duas curvas usam a mesma escala, para dar para comparar rede e disco.
                let peak = d.peak.max(d.disk_history.iter().cloned().fold(0.0, f64::max)).max(1.0);
                let disk: Vec<f32> = (0..HISTORY.saturating_sub(d.disk_history.len()))
                    .map(|_| 0.0)
                    .chain(d.disk_history.iter().map(|s| (*s / peak) as f32))
                    .collect();
                d.disk_graph_model.set_vec(disk);
                let bars: Vec<f32> = (0..HISTORY.saturating_sub(d.history.len()))
                    .map(|_| 0.0)
                    .chain(d.history.iter().map(|s| (*s / peak) as f32))
                    .collect();
                d.graph_model.set_vec(bars);
            }
            Some(_) => {}
            None => {
                d.last_sample = Some((now, done));
                d.last_written = written;
            }
        }
    }

    /// Velocidade de gravação e o tipo do disco ("SSD", "HDD").
    pub fn disk_stats(&self) -> (String, String) {
        let storage = self.job.as_ref().map(|(_, p)| p.storage.lock().unwrap().clone()).unwrap_or_default();
        (speed_text(self.downloads.disk_speed), storage)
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
                detail: format!(
                    "{}{}",
                    if p.paused { "PAUSADO · " } else { "" },
                    match (p.kind, self.sizes.get(&p.app)) {
                        (Kind::Update, _) => format!("ATUALIZAÇÃO · {}", p.dir.display()),
                        (Kind::Repair, _) => format!("VERIFICAR ARQUIVOS · {}", p.dir.display()),
                        (Kind::Move, _) => format!("MOVER PARA · {}", p.dir.display()),
                        (Kind::Install, Some(Ok((download, _)))) => format!("{} · {}", format::size(*download), p.dir.display()),
                        _ => p.dir.display().to_string(),
                    }
                )
                .into(),
                paused: p.paused,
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

// ---------- Pausar, retomar e limite ----------

impl State {
    pub fn current_kind(&self) -> Kind {
        self.downloads.current.as_ref().map_or(Kind::Install, |p| p.kind)
    }

    /// Pausa o download atual: ele para e volta para o topo da fila, pausado.
    /// Ao retomar, os arquivos já baixados são conferidos e só o resto é baixado.
    pub fn pause_download(&mut self) {
        if let Some((_, progress)) = &self.job {
            self.downloads.pausing = true;
            progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// O download parou por causa da pausa (chamado no lugar de `download_finished`).
    pub fn download_paused(&mut self) {
        self.downloads.pausing = false;
        if let Some(mut item) = self.downloads.current.take() {
            item.paused = true;
            // Instalação pausada vira "instalar retomando"; o instalador detecta os arquivos.
            self.downloads.queue.push_front(item);
        }
        self.clear_speed_graph();
        self.start_next_download();
        self.rebuild_downloads();
    }

    /// Sem download em andamento, o gráfico e os números de velocidade zeram.
    fn clear_speed_graph(&mut self) {
        let d = &mut self.downloads;
        d.history.clear();
        d.speed = 0.0;
        d.peak = 0.0;
        d.last_sample = None;
        d.graph_model.set_vec(Vec::<f32>::new());
        d.disk_speed = 0.0;
        d.disk_history.clear();
        d.last_written = 0;
        d.disk_graph_model.set_vec(Vec::<f32>::new());
    }

    pub fn resume_download(&mut self, app: &str) {
        if let Some(p) = self.downloads.queue.iter_mut().find(|p| p.app == app) {
            p.paused = false;
        }
        self.start_next_download();
        self.rebuild_downloads();
    }

    /// Limite em KB/s (0 = sem limite); vale na hora para o download atual.
    pub fn set_download_limit(&mut self, kb: u64) {
        self.settings.download_limit_kb = kb;
        self.settings.save();
        if let Some((_, progress)) = &self.job {
            progress.limit.store(kb * 1024, Ordering::Relaxed);
        }
    }

    pub fn verify_game(&mut self, app: &str) {
        self.enqueue_repair(app.to_string());
    }

    pub fn enqueue_move(&mut self, app: String, target: PathBuf) {
        self.enqueue(Pending { app, dir: target, kind: Kind::Move, paused: false });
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
