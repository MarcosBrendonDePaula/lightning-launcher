//! Instalação, desinstalação e execução de jogos sem o launcher oficial.

use crate::epic::{client, data_dir, Game, Session};
use crate::manifest::{self, Guid, Manifest};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const ASSETS: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/v2/platform/Windows";
/// Limites das conexões adaptativas (como o "Concurrency" do launcher oficial): começa em
/// `START_WORKERS`, sobe enquanto a velocidade melhora e desce quando há erros.
const MAX_WORKERS: usize = 48;
const START_WORKERS: usize = 32;
const MIN_WORKERS: usize = 4;

#[derive(Serialize, Deserialize, Clone)]
pub struct Installed {
    pub path: PathBuf,
    pub launch_exe: String,
    pub launch_command: String,
    pub version: String,
    pub size: u64,
    /// Instalador de pré-requisitos do jogo (relativo à pasta) e seus argumentos.
    #[serde(default)]
    pub prereq_path: String,
    #[serde(default)]
    pub prereq_args: String,
    /// Já rodou o instalador de pré-requisitos desta versão.
    #[serde(default)]
    pub prereq_done: bool,
}

pub fn installed() -> HashMap<String, Installed> {
    fs::read_to_string(data_dir().join("installed.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_installed(m: &HashMap<String, Installed>) {
    let _ = fs::write(data_dir().join("installed.json"), serde_json::to_string_pretty(m).unwrap());
}

/// Subpasta do jogo dentro de uma pasta de biblioteca (nome limpo do título).
pub fn dir_in(library: &Path, g: &Game) -> PathBuf {
    let clean: String = g.title.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
    library.join(clean.trim())
}

/// Progresso compartilhado com a interface.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    pub phase: Mutex<String>,
    /// Limite de download em bytes/s (0 = sem limite); pode mudar durante o download.
    pub limit: AtomicU64,
    /// Bytes já gravados no disco (para o gráfico de disco).
    pub written: AtomicU64,
    /// Tipo do disco de destino ("SSD", "HDD" ou vazio enquanto não detectado).
    pub storage: Mutex<String>,
    /// Limitador: início da medição, bytes desde então e o limite em vigor nela.
    window: Mutex<(Option<std::time::Instant>, u64, u64)>,
}

impl Progress {
    fn set_phase(&self, s: &str) {
        *self.phase.lock().unwrap() = s.to_owned();
    }

    /// Segura a thread o suficiente para a média ficar abaixo do limite.
    fn throttle(&self, bytes: u64) {
        let limit = self.limit.load(Ordering::Relaxed);
        if limit == 0 {
            return;
        }
        let wait = {
            let mut w = self.window.lock().unwrap();
            let now = std::time::Instant::now();
            // A média vale desde o início; recomeça só quando o limite muda.
            if w.0.is_none() || w.2 != limit {
                *w = (Some(now), 0, limit);
            }
            w.1 += bytes;
            let start = w.0.unwrap_or(now);
            let allowed_at = start + std::time::Duration::from_secs_f64(w.1 as f64 / limit as f64);
            allowed_at.saturating_duration_since(now)
        };
        if !wait.is_zero() {
            std::thread::sleep(wait.min(std::time::Duration::from_secs(30)));
        }
    }
}

/// Arquivos da instalação que não batem com o manifesto (faltando, tamanho ou SHA-1
/// diferente). É a base de "verificar arquivos", de reparar e de retomar downloads.
pub fn verify(m: &Manifest, dir: &Path, prog: &Progress) -> Vec<bool> {
    use sha1::{Digest, Sha1};
    use std::io::Read;
    prog.set_phase("Verificando arquivos…");
    prog.total.store(m.install_size(), Ordering::Relaxed);
    prog.done.store(0, Ordering::Relaxed);
    let mut buf = vec![0u8; 1 << 20];
    m.files
        .iter()
        .map(|f| {
            let path = dir.join(f.name.replace('/', "\\"));
            let size = f.size();
            let ok = (|| {
                if prog.cancel.load(Ordering::Relaxed) || fs::metadata(&path).ok()?.len() != size {
                    return None;
                }
                let mut file = fs::File::open(&path).ok()?;
                let mut hasher = Sha1::new();
                loop {
                    let n = file.read(&mut buf).ok()?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    prog.done.fetch_add(n as u64, Ordering::Relaxed);
                }
                (hasher.finalize().as_slice() == f.sha1).then_some(())
            })()
            .is_some();
            !ok
        })
        .collect()
}

/// Verifica a instalação e baixa de novo só os arquivos estragados ou faltando.
pub fn repair(s: &Session, g: &Game, prog: &Progress) -> Result<usize, String> {
    let dir = installed().get(&g.app_name).map(|i| i.path.clone()).ok_or("jogo não instalado por este launcher")?;
    prog.set_phase("Lendo manifesto…");
    let (m, bases, raw) = fetch_manifest(s, g)?;
    let bad = verify(&m, &dir, prog);
    if prog.cancel.load(Ordering::Relaxed) {
        return Err("verificação cancelada".into());
    }
    let count = bad.iter().filter(|b| **b).count();
    if count > 0 {
        write_files(&m, &bases, &dir, &bad, prog)?;
    }
    record_install(g, &dir, &m, &raw);
    prog.set_phase(if count > 0 { "Reparado" } else { "Arquivos íntegros" });
    Ok(count)
}

/// Busca o manifesto atual do jogo e as URLs base do CDN.
fn fetch_manifest(s: &Session, g: &Game) -> Result<(Manifest, Vec<String>, Vec<u8>), String> {
    let http = client();
    let url = format!("{ASSETS}/namespace/{}/catalogItem/{}/app/{}/label/Live", g.namespace, g.catalog_item_id, g.app_name);
    let v: serde_json::Value = http
        .get(url)
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não achei a build do jogo: {e}"))?;
    let entries = v["elements"][0]["manifests"].as_array().ok_or("resposta sem manifestos")?;
    let mut bases = Vec::new();
    let mut raw = None;
    for m in entries {
        let Some(uri) = m["uri"].as_str() else { continue };
        bases.push(uri.rsplit_once('/').map(|(b, _)| b.to_owned()).unwrap_or_default());
        if raw.is_some() {
            continue;
        }
        let params: Vec<String> = m["queryParams"]
            .as_array()
            .map(|a| a.iter().map(|p| format!("{}={}", p["name"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or(""))).collect())
            .unwrap_or_default();
        let full = if params.is_empty() { uri.to_owned() } else { format!("{uri}?{}", params.join("&")) };
        if let Ok(b) = http.get(full).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
            raw = Some(b);
        }
    }
    let raw = raw.ok_or("não consegui baixar o manifesto")?;
    Ok((manifest::parse(&raw)?, bases, raw.to_vec()))
}

/// Manifesto da versão instalada, guardado para a próxima atualização baixar só o que mudou.
fn manifest_path(app: &str) -> PathBuf {
    data_dir().join("manifests").join(format!("{app}.manifest"))
}

fn save_manifest(app: &str, raw: &[u8]) {
    let path = manifest_path(app);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, raw);
}

fn saved_manifest(app: &str) -> Option<Manifest> {
    manifest::parse(&fs::read(manifest_path(app)).ok()?).ok()
}

/// Versão atual de cada jogo na Epic (uma chamada para a biblioteca toda).
pub fn latest_versions(s: &Session) -> Result<HashMap<String, String>, String> {
    let list: Vec<serde_json::Value> = client()
        .get("https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/Windows?label=Live")
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui conferir atualizações: {e}"))?;
    Ok(list
        .iter()
        .filter_map(|a| Some((a["appName"].as_str()?.to_string(), a["buildVersion"].as_str()?.to_string())))
        .collect())
}

/// Tamanho do download e da instalação, para mostrar antes de instalar.
pub fn size_info(s: &Session, g: &Game) -> Result<(u64, u64), String> {
    let (m, _, _) = fetch_manifest(s, g)?;
    Ok((m.download_size(), m.install_size()))
}

struct Target {
    file: usize,
    file_offset: u64,
    chunk_offset: u32,
    size: u32,
}

pub fn install(s: &Session, g: &Game, dir: &Path, prog: &Progress) -> Result<(), String> {
    prog.set_phase("Lendo manifesto…");
    let (m, bases, raw) = fetch_manifest(s, g)?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Pasta com arquivos de uma tentativa anterior (download pausado ou interrompido):
    // confere o que já está certo e baixa só o resto.
    let resuming = fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false);
    let wanted = if resuming { verify(&m, dir, prog) } else { vec![true; m.files.len()] };
    if prog.cancel.load(Ordering::Relaxed) {
        return Err("instalação cancelada".into());
    }
    write_files(&m, &bases, dir, &wanted, prog)?;
    record_install(g, dir, &m, &raw);
    prog.set_phase("Instalado");
    Ok(())
}

/// Atualiza um jogo instalado: baixa só os arquivos que mudaram entre o manifesto
/// guardado e o novo, e apaga os que deixaram de existir. Sem manifesto guardado
/// (jogos instalados antes desta versão), regrava tudo, como uma verificação completa.
pub fn update(s: &Session, g: &Game, prog: &Progress) -> Result<(), String> {
    let dir = installed().get(&g.app_name).map(|i| i.path.clone()).ok_or("jogo não instalado por este launcher")?;
    prog.set_phase("Lendo manifesto…");
    let (m, bases, raw) = fetch_manifest(s, g)?;
    let old = saved_manifest(&g.app_name);
    let changed: Vec<bool> = m
        .files
        .iter()
        .map(|f| match &old {
            Some(o) => !o.files.iter().any(|of| of.name == f.name && of.parts == f.parts) || !dir.join(f.name.replace('/', "\\")).exists(),
            None => true,
        })
        .collect();
    write_files(&m, &bases, &dir, &changed, prog)?;
    if let Some(o) = &old {
        prog.set_phase("Removendo arquivos antigos…");
        for of in o.files.iter().filter(|of| !m.files.iter().any(|f| f.name == of.name)) {
            let _ = fs::remove_file(dir.join(of.name.replace('/', "\\")));
        }
    }
    record_install(g, &dir, &m, &raw);
    prog.set_phase("Atualizado");
    Ok(())
}

fn record_install(g: &Game, dir: &Path, m: &Manifest, raw: &[u8]) {
    let mut db = installed();
    db.insert(
        g.app_name.clone(),
        Installed {
            path: dir.to_owned(),
            launch_exe: m.launch_exe.clone(),
            launch_command: m.launch_command.clone(),
            version: m.build_version.clone(),
            size: m.install_size(),
            prereq_path: m.prereq_path.clone(),
            prereq_args: m.prereq_args.clone(),
            prereq_done: false,
        },
    );
    save_installed(&db);
    save_manifest(&g.app_name, raw);
}

/// Tipo do disco onde fica `dir`, pelo Windows: "SSD", "HDD" ou "" (desconhecido).
/// `LIGHTNING_FORCE_HDD=1` força o modo HD mecânico (desenvolvimento).
pub fn storage_class(dir: &Path) -> String {
    if std::env::var_os("LIGHTNING_FORCE_HDD").is_some() {
        return "HDD".into();
    }
    let Some(letter) = dir.to_string_lossy().chars().next().filter(|c| c.is_ascii_alphabetic()) else { return String::new() };
    use std::os::windows::process::CommandExt;
    let script = format!("(Get-Partition -DriveLetter {letter} | Get-Disk | Get-PhysicalDisk).MediaType");
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .creation_flags(0x0800_0000)
        .output();
    match out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).as_deref() {
        Some("SSD") => "SSD".into(),
        Some("HDD") => "HDD".into(),
        _ => String::new(),
    }
}

/// Grava um pedaço já baixado nos arquivos de destino.
fn write_targets(paths: &[PathBuf], tgts: &[Target], data: &[u8], prog: &Progress) -> Result<(), String> {
    for t in tgts {
        let piece = data.get(t.chunk_offset as usize..(t.chunk_offset + t.size) as usize).ok_or("pedaço fora do chunk")?;
        let mut f = OpenOptions::new().write(true).open(&paths[t.file]).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(t.file_offset)).map_err(|e| e.to_string())?;
        f.write_all(piece).map_err(|e| e.to_string())?;
        prog.written.fetch_add(piece.len() as u64, Ordering::Relaxed);
    }
    Ok(())
}

/// Cliente para pedaços: tempo limite por pedaço (como o "ms ceiling" do oficial), para
/// um pedaço travado ir para a próxima CDN em vez de segurar a conexão.
fn chunk_client() -> crate::epic::EpicClient {
    crate::epic::client_with_timeouts(std::time::Duration::from_secs(5), std::time::Duration::from_secs(20))
}

/// CDNs em ordem de preferência; a que falha acumula pontos e desce na lista.
struct CdnPool {
    order: Mutex<Vec<(String, u32)>>,
}

impl CdnPool {
    fn new(bases: &[String]) -> Self {
        Self { order: Mutex::new(bases.iter().map(|b| (b.clone(), 0)).collect()) }
    }

    fn snapshot(&self) -> Vec<String> {
        self.order.lock().unwrap().iter().map(|(b, _)| b.clone()).collect()
    }

    /// Três falhas seguidas mandam a CDN para o fim da fila (o "CdnFailover" do oficial).
    fn failed(&self, base: &str) {
        let mut order = self.order.lock().unwrap();
        if let Some(i) = order.iter().position(|(b, _)| b == base) {
            order[i].1 += 1;
            if order[i].1 >= 3 && i + 1 < order.len() {
                let mut item = order.remove(i);
                item.1 = 0;
                order.push(item);
            }
        }
    }

    fn succeeded(&self, base: &str) {
        if let Some(item) = self.order.lock().unwrap().iter_mut().find(|(b, _)| b == base) {
            item.1 = 0;
        }
    }

    /// Baixa o pedaço tentando as CDNs em ordem, por até 3 voltas.
    fn fetch(&self, http: &crate::epic::EpicClient, path: &str, gate: &Gate) -> Result<Vec<u8>, String> {
        let mut last = String::new();
        for round in 0..3 {
            for base in self.snapshot() {
                match http.get(format!("{base}/{path}")).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
                    Ok(b) => {
                        self.succeeded(&base);
                        return Ok(b.to_vec());
                    }
                    Err(e) => {
                        let busy = e.status().is_some_and(|s| s.as_u16() == 429 || s.is_server_error());
                        gate.error();
                        self.failed(&base);
                        last = e.to_string();
                        // Servidor sobrecarregado: dá um respiro antes da próxima tentativa.
                        if busy {
                            std::thread::sleep(std::time::Duration::from_millis(500 * (round + 1) as u64));
                        }
                    }
                }
            }
        }
        Err(format!("falha ao baixar {path}: {last}"))
    }
}

/// Quantas conexões podem baixar ao mesmo tempo, ajustado a cada segundo pela velocidade.
struct Gate {
    allowed: std::sync::atomic::AtomicUsize,
    errors: std::sync::atomic::AtomicUsize,
}

impl Gate {
    fn new() -> Self {
        Self { allowed: std::sync::atomic::AtomicUsize::new(START_WORKERS), errors: std::sync::atomic::AtomicUsize::new(0) }
    }

    fn allowed(&self) -> usize {
        self.allowed.load(Ordering::Relaxed)
    }

    fn error(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }

    /// Sobe 4 conexões enquanto a velocidade cresce; corta 25% quando há erros e espera
    /// dois ciclos antes de mexer de novo (o "cooldown").
    fn control(&self, prog: &Progress, finished: &AtomicBool) {
        let tick = std::time::Duration::from_secs(1);
        let (mut last_done, mut last_speed, mut cooldown) = (prog.done.load(Ordering::Relaxed), 0f64, 0u32);
        while !finished.load(Ordering::Relaxed) && !prog.cancel.load(Ordering::Relaxed) {
            std::thread::sleep(tick);
            let done = prog.done.load(Ordering::Relaxed);
            let speed = done.saturating_sub(last_done) as f64 / tick.as_secs_f64();
            last_done = done;
            let errors = self.errors.swap(0, Ordering::Relaxed);
            let now = self.allowed();
            if errors > 0 {
                self.allowed.store((now * 3 / 4).max(MIN_WORKERS), Ordering::Relaxed);
                cooldown = 2;
            } else if cooldown > 0 {
                cooldown -= 1;
            } else if speed > last_speed * 1.05 && now < MAX_WORKERS && prog.limit.load(Ordering::Relaxed) == 0 {
                self.allowed.store((now + 4).min(MAX_WORKERS), Ordering::Relaxed);
            }
            last_speed = speed;
        }
    }
}

/// Ordena as CDNs da mais rápida para a mais lenta, baixando `sample` de todas ao mesmo
/// tempo (no máximo ~4 s). As que falham vão para o fim, mas continuam como reserva.
fn rank_cdns(bases: &[String], sample: &[&str]) -> Vec<String> {
    if bases.len() < 2 || sample.is_empty() {
        return bases.to_vec();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    let mut scored: Vec<(f64, String)> = std::thread::scope(|sc| {
        let handles: Vec<_> = bases
            .iter()
            .map(|base| {
                sc.spawn(move || {
                    let http = client();
                    let start = std::time::Instant::now();
                    let mut bytes = 0u64;
                    for path in sample {
                        if std::time::Instant::now() > deadline {
                            break;
                        }
                        match http.get(format!("{base}/{path}")).timeout(std::time::Duration::from_secs(4)).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
                            Ok(b) => bytes += b.len() as u64,
                            Err(_) => return (0.0, base.clone()),
                        }
                    }
                    (bytes as f64 / start.elapsed().as_secs_f64().max(0.001), base.clone())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or((0.0, String::new()))).filter(|(_, b)| !b.is_empty()).collect()
    });
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(_, b)| b).collect()
}

/// Baixa e grava os arquivos marcados em `wanted` (índices de `m.files`).
fn write_files(m: &Manifest, bases: &[String], dir: &Path, wanted: &[bool], prog: &Progress) -> Result<(), String> {
    // Cria os arquivos já com o tamanho final.
    prog.set_phase("Preparando arquivos…");
    let paths: Vec<PathBuf> = m.files.iter().map(|f| dir.join(f.name.replace('/', "\\"))).collect();
    for (f, p) in m.files.iter().zip(&paths).enumerate().filter(|(i, _)| wanted[*i]).map(|(_, x)| x) {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(p).map_err(|e| format!("{}: {e}", p.display()))?;
        file.set_len(f.size()).map_err(|e| e.to_string())?;
    }

    // Para cada chunk, onde seus pedaços vão parar.
    let mut targets: HashMap<Guid, Vec<Target>> = HashMap::new();
    for (fi, f) in m.files.iter().enumerate().filter(|(i, _)| wanted[*i]) {
        let mut off = 0u64;
        for p in &f.parts {
            targets.entry(p.guid).or_default().push(Target { file: fi, file_offset: off, chunk_offset: p.offset, size: p.size });
            off += p.size as u64;
        }
    }
    let work: Vec<(String, Vec<Target>, u64)> = m
        .chunks
        .iter()
        .filter_map(|c| targets.remove(&c.guid).map(|t| (m.chunk_path(c), t, c.file_size.max(0) as u64)))
        .collect();

    prog.total.store(work.iter().map(|w| w.2).sum(), Ordering::Relaxed);
    prog.done.store(0, Ordering::Relaxed);
    // As CDNs da Epic variam muito (medido: CloudFront 43 MB/s, Akamai 3,6 MB/s na mesma
    // conexão). Mede cada uma com alguns pedaços e usa a mais rápida primeiro.
    prog.set_phase("Escolhendo o servidor mais rápido…");
    let sample: Vec<&str> = work.iter().take(4).map(|w| w.0.as_str()).collect();
    let bases = rank_cdns(bases, &sample);
    prog.set_phase("Baixando…");

    let queue = Arc::new(Mutex::new(work.into_iter()));
    let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let paths = Arc::new(paths);
    let cdns = CdnPool::new(&bases);
    let gate = Gate::new();
    let finished = AtomicBool::new(false);
    // HD mecânico: muitas gravações em paralelo fazem o braço do disco pular sem parar.
    // Lá, os downloads continuam em paralelo, mas um escritor só grava, em fila.
    let storage = storage_class(dir);
    *prog.storage.lock().unwrap() = storage.clone();
    let hdd = storage == "HDD";
    let (to_writer, from_workers) = std::sync::mpsc::sync_channel::<(Vec<Target>, Vec<u8>)>(64);
    let to_writer = hdd.then_some(to_writer);
    std::thread::scope(|sc| {
        if hdd {
            let (paths, error) = (paths.clone(), error.clone());
            sc.spawn(move || {
                for (tgts, data) in from_workers {
                    if let Err(e) = write_targets(&paths, &tgts, &data, prog) {
                        *error.lock().unwrap() = Some(e);
                    }
                }
            });
        } else {
            drop(from_workers);
        }
        // Controlador: ajusta quantas conexões ficam ativas conforme a velocidade e os erros.
        sc.spawn(|| gate.control(prog, &finished));
        let mut handles = Vec::new();
        for worker in 0..MAX_WORKERS {
            let (queue, error, paths, cdns, gate) = (queue.clone(), error.clone(), paths.clone(), &cdns, &gate);
            let to_writer = to_writer.clone();
            handles.push(sc.spawn(move || {
                let http = chunk_client();
                loop {
                    if prog.cancel.load(Ordering::Relaxed) || error.lock().unwrap().is_some() {
                        return;
                    }
                    // Conexões acima do limite atual ficam esperando a vez.
                    if worker >= gate.allowed() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        if queue.lock().unwrap().len() == 0 {
                            return;
                        }
                        continue;
                    }
                    let Some((path, tgts, csize)) = queue.lock().unwrap().next() else { return };
                    let res = (|| -> Result<(), String> {
                        let raw = cdns.fetch(&http, &path, gate)?;
                        let data = manifest::decode_chunk(&raw)?;
                        match &to_writer {
                            // HDD: entrega para o escritor (a fila limitada segura a memória).
                            Some(tx) => tx.send((tgts, data)).map_err(|_| "o escritor do disco parou".to_string()),
                            None => write_targets(&paths, &tgts, &data, prog),
                        }
                    })();
                    match res {
                        Ok(()) => {
                            prog.done.fetch_add(csize, Ordering::Relaxed);
                            prog.throttle(csize);
                        }
                        Err(e) => {
                            *error.lock().unwrap() = Some(e);
                            return;
                        }
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        // Fecha a fila: o escritor termina de gravar o que falta e sai.
        drop(to_writer);
        finished.store(true, Ordering::Relaxed);
    });

    if let Some(e) = error.lock().unwrap().take() {
        return Err(e);
    }
    if prog.cancel.load(Ordering::Relaxed) {
        return Err("instalação cancelada".into());
    }

    Ok(())
}

pub fn uninstall(app_name: &str) -> Result<(), String> {
    let mut db = installed();
    if let Some(i) = db.remove(app_name) {
        fs::remove_dir_all(&i.path).map_err(|e| e.to_string())?;
    }
    save_installed(&db);
    Ok(())
}

/// Abre o jogo direto, passando um código de troca para ele logar na conta.
/// Abre o jogo. `extra` são os argumentos escolhidos pelo usuário; sem internet
/// (ou com `offline`), abre sem o código de login, como o modo offline da Epic.
pub fn launch(s: &Session, g: &Game, extra: &str, offline: bool) -> Result<bool, String> {
    let db = installed();
    let inst = db.get(&g.app_name).ok_or("jogo não instalado por este launcher")?;
    let exe = inst.path.join(inst.launch_exe.replace('/', "\\"));
    if !exe.exists() {
        return Err(format!("executável não encontrado: {}", exe.display()));
    }
    let code = if offline { None } else { crate::epic::exchange_code(s).ok() };

    let mut cmd = std::process::Command::new(&exe);
    cmd.current_dir(&inst.path);
    cmd.args(inst.launch_command.split_whitespace());
    if let Some(code) = &code {
        cmd.args(["-AUTH_LOGIN=unused".to_owned(), format!("-AUTH_PASSWORD={code}"), "-AUTH_TYPE=exchangecode".to_owned()]);
    }
    cmd.args([
        format!("-epicapp={}", g.app_name),
        "-epicenv=Prod".to_owned(),
        "-EpicPortal".to_owned(),
        format!("-epicusername={}", s.display_name),
        format!("-epicuserid={}", s.account_id),
        "-epiclocale=pt-BR".to_owned(),
        format!("-epicsandboxid={}", g.namespace),
    ]);
    cmd.args(split_args(extra));
    cmd.spawn().map_err(|e| format!("não consegui abrir o jogo: {e}"))?;
    Ok(code.is_none())
}

/// Divide os argumentos do usuário respeitando aspas: `-a "com espaço" -b`.
fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------- Pré-requisitos ----------

/// Roda o instalador de pré-requisitos (DirectX, VC++) do jogo, se houver e ainda não
/// tiver rodado. O Windows pede permissão de administrador. Devolve se havia algo a rodar.
pub fn run_prereqs(app: &str) -> Result<bool, String> {
    let mut db = installed();
    let Some(inst) = db.get_mut(app) else { return Ok(false) };
    if inst.prereq_path.is_empty() || inst.prereq_done {
        return Ok(false);
    }
    let exe = inst.path.join(inst.prereq_path.replace('/', "\\"));
    if !exe.exists() {
        inst.prereq_done = true;
        save_installed(&db);
        return Ok(false);
    }
    // Start-Process -Verb RunAs abre a confirmação do UAC e espera o instalador terminar.
    let args = inst.prereq_args.replace('\'', "''");
    let script = format!(
        "Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs -Wait",
        exe.display().to_string().replace('\'', "''"),
        args
    );
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(0x0800_0000)
        .status()
        .map_err(|e| format!("não consegui rodar os pré-requisitos: {e}"))?;
    if !status.success() {
        return Err("a instalação dos pré-requisitos foi recusada ou falhou".into());
    }
    inst.prereq_done = true;
    save_installed(&db);
    Ok(true)
}

// ---------- Mover ----------

/// Move a instalação para `target`. Na mesma unidade é só renomear (instantâneo);
/// entre discos, copia com progresso e apaga o original só depois de tudo copiado.
pub fn move_game(app: &str, target: &Path, prog: &Progress) -> Result<(), String> {
    let mut db = installed();
    let inst = db.get(app).cloned().ok_or("jogo não instalado por este launcher")?;
    if target.exists() && fs::read_dir(target).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("a pasta de destino já tem arquivos: {}", target.display()));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    prog.set_phase("Movendo…");
    if fs::rename(&inst.path, target).is_err() {
        // Outro disco: copia tudo e só então apaga a origem.
        prog.set_phase("Copiando para o novo disco…");
        prog.total.store(inst.size.max(1), Ordering::Relaxed);
        prog.done.store(0, Ordering::Relaxed);
        if let Err(e) = copy_tree(&inst.path, target, prog) {
            let _ = fs::remove_dir_all(target);
            return Err(e);
        }
        prog.set_phase("Apagando a pasta antiga…");
        fs::remove_dir_all(&inst.path).map_err(|e| format!("copiado, mas não consegui apagar a pasta antiga: {e}"))?;
    }
    if let Some(entry) = db.get_mut(app) {
        entry.path = target.to_owned();
    }
    save_installed(&db);
    prog.set_phase("Movido");
    Ok(())
}

fn copy_tree(from: &Path, to: &Path, prog: &Progress) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        if prog.cancel.load(Ordering::Relaxed) {
            return Err("cópia cancelada".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let dest = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&entry.path(), &dest, prog)?;
        } else {
            let n = fs::copy(entry.path(), &dest).map_err(|e| format!("{}: {e}", entry.path().display()))?;
            prog.done.fetch_add(n, Ordering::Relaxed);
        }
    }
    Ok(())
}

// ---------- Importar jogos instalados por outro launcher ----------

/// Registra um jogo que já está no disco (instalado pelo launcher oficial), sem baixar nada.
fn register_existing(app: &str, dir: &Path, m: &Manifest, raw: &[u8]) {
    let mut db = installed();
    db.insert(
        app.to_string(),
        Installed {
            path: dir.to_owned(),
            launch_exe: m.launch_exe.clone(),
            launch_command: m.launch_command.clone(),
            version: m.build_version.clone(),
            size: m.install_size(),
            prereq_path: m.prereq_path.clone(),
            prereq_args: m.prereq_args.clone(),
            prereq_done: false,
        },
    );
    save_installed(&db);
    save_manifest(app, raw);
}

/// Lê a pasta `.egstore` de uma instalação da Epic: o `.mancpn` diz qual é o jogo e o
/// `.manifest` ao lado traz versão, executável e arquivos. Devolve o `appName`.
fn import_egstore(game_dir: &Path) -> Option<String> {
    let (app, m, raw) = read_egstore(game_dir)?;
    register_existing(&app, game_dir, &m, &raw);
    Some(app)
}

/// Só lê a `.egstore` (sem registrar nada): jogo, manifesto e bytes do manifesto.
fn read_egstore(game_dir: &Path) -> Option<(String, Manifest, Vec<u8>)> {
    let store = game_dir.join(".egstore");
    let entries: Vec<PathBuf> = fs::read_dir(&store).ok()?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    let mancpn = entries.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("mancpn")))?;
    let info: serde_json::Value = serde_json::from_str(&fs::read_to_string(mancpn).ok()?).ok()?;
    let app = info["AppName"].as_str()?.to_string();
    // O manifesto tem o mesmo nome do .mancpn.
    let raw = fs::read(mancpn.with_extension("manifest")).ok()?;
    let m = manifest::parse(&raw).ok()?;
    Some((app, m, raw))
}

/// Procura instalações da Epic dentro de `folder` (a própria pasta ou até 2 níveis abaixo).
pub fn import_folder(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if let Some(app) = import_egstore(&dir) {
            found.push(app);
            continue;
        }
        if depth >= 2 {
            continue;
        }
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name() != ".egstore" {
                    stack.push((e.path(), depth + 1));
                }
            }
        }
    }
    found
}

/// Jogos registrados pelo launcher oficial antigo em `C:\ProgramData\Epic\...\Manifests\*.item`.
pub fn import_legacy_launcher() -> Vec<String> {
    let dir = PathBuf::from(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")))
        .filter_map(|e| {
            let item: serde_json::Value = serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok()?;
            let location = PathBuf::from(item["InstallLocation"].as_str()?);
            import_egstore(&location)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failing_cdn_moves_to_the_end() {
        let pool = CdnPool::new(&["a".to_string(), "b".to_string(), "c".to_string()]);
        pool.failed("a");
        pool.failed("a");
        assert_eq!(pool.snapshot(), ["a", "b", "c"], "duas falhas ainda não rebaixam");
        pool.failed("a");
        assert_eq!(pool.snapshot(), ["b", "c", "a"], "a terceira falha manda para o fim");
        pool.failed("b");
        pool.succeeded("b");
        pool.failed("b");
        pool.failed("b");
        assert_eq!(pool.snapshot()[0], "b", "um sucesso zera a contagem de falhas");
    }

    #[test]
    fn splits_user_arguments() {
        assert_eq!(split_args(r#"-dx11  -nosplash "-name=Meu Nome" "#), vec!["-dx11", "-nosplash", "-name=Meu Nome"]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn copy_tree_copies_everything() {
        let root = std::env::temp_dir().join(format!("lightning-copy-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::write(a.join("x.txt"), b"12345").unwrap();
        fs::write(a.join("sub").join("y.bin"), vec![7u8; 1000]).unwrap();
        let prog = Progress::default();
        copy_tree(&a, &b, &prog).unwrap();
        assert_eq!(fs::read(b.join("x.txt")).unwrap(), b"12345");
        assert_eq!(fs::read(b.join("sub").join("y.bin")).unwrap().len(), 1000);
        assert_eq!(prog.done.load(Ordering::Relaxed), 1005);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn imports_from_egstore_folder() {
        // Instalação falsa: .mancpn + um manifesto mínimo válido não existe sem a Epic,
        // então aqui só confere que uma pasta sem manifesto legível é ignorada.
        let root = std::env::temp_dir().join(format!("lightning-import-{}", std::process::id()));
        let store = root.join("Jogo").join(".egstore");
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("abc.mancpn"), r#"{"AppName":"Teste","CatalogNamespace":"ns"}"#).unwrap();
        fs::write(store.join("abc.manifest"), b"lixo").unwrap();
        assert!(import_folder(&root).is_empty(), "manifesto inválido não deve virar instalação");
        let _ = fs::remove_dir_all(&root);
    }

    /// Procura na biblioteca um jogo com manifesto JSON e confere a leitura (não instala nada).
    /// `cargo test live_json_manifest -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_json_manifest_in_library() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let mut seen = 0;
        let mut library = crate::epic::cached_library();
        // Começa pelo jogo já conhecido com manifesto JSON, para não baixar todos de novo.
        library.sort_by_key(|g| g.title != "Cursed to Golf");
        for g in library {
            let Ok((m, _, raw)) = fetch_manifest(&s, &g) else { continue };
            seen += 1;
            let is_json = raw.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') || raw.starts_with(b"\xef\xbb\xbf");
            if is_json {
                println!("JSON: {} — versão {}, exe {}, {} arquivos, {} chunks, {} bytes, nível {}",
                    g.title, m.build_version, m.launch_exe, m.files.len(), m.chunks.len(), m.install_size(), m.feature_level);
                println!("exemplo de chunk: {}", m.chunk_path(&m.chunks[0]));
                assert!(!m.files.is_empty() && !m.chunks.is_empty());
                // Baixa e descompacta um pedaço de verdade, para provar que o caminho está certo.
                let (_, bases, _) = fetch_manifest(&s, &g).unwrap();
                let path = m.chunk_path(&m.chunks[0]);
                let bytes = bases.iter().find_map(|b| client().get(format!("{b}/{path}")).send().ok()?.error_for_status().ok()?.bytes().ok()).expect("pedaço não encontrado na CDN");
                let data = manifest::decode_chunk(&bytes).expect("pedaço inválido");
                println!("pedaço baixado: {} bytes, descompactado: {} bytes", bytes.len(), data.len());
                assert!(!data.is_empty());
                return;
            }
        }
        println!("nenhum manifesto JSON entre {seen} jogos");
    }

    /// O hash "rolling" e o SHA-1 que o gerador calcula batem com os de pedaços reais da Epic.
    /// `cargo test live_rolling_hash -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_rolling_hash_matches_epic() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let g = crate::epic::cached_library().into_iter().find(|g| installed().contains_key(&g.app_name)).expect("nenhum jogo instalado");
        let (m, bases, _) = fetch_manifest(&s, &g).expect("manifesto");
        for c in m.chunks.iter().take(3) {
            let path = m.chunk_path(c);
            let bytes = bases.iter().find_map(|b| client().get(format!("{b}/{path}")).send().ok()?.error_for_status().ok()?.bytes().ok()).expect("pedaço");
            let data = manifest::decode_chunk(&bytes).expect("decodificar");
            let ours = manifest::rolling_hash(&data);
            println!("{path}: manifesto {:016X}, calculado {:016X}", c.hash, ours);
            assert_eq!(ours, c.hash);
            println!("  grupo: manifesto {:02}, calculado {:02}", c.group, manifest::chunk_group(&c.guid));
            assert_eq!(manifest::chunk_group(&c.guid), c.group);
        }
    }

    /// Pausa e retoma de verdade: instala o menor jogo (entre os primeiros da biblioteca)
    /// numa pasta temporária, cancela no meio e retoma, conferindo que o que já estava
    /// completo não é baixado de novo. Nada é registrado. `cargo test live_pause -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_pause_and_resume() {
        use std::sync::Arc;
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let mut best: Option<(u64, Game)> = None;
        for g in crate::epic::cached_library().into_iter().filter(|g| g.main_game.is_none()).take(25) {
            if let Ok((download, _)) = size_info(&s, &g) {
                if download > 20_000_000 && best.as_ref().is_none_or(|(b, _)| download < *b) {
                    best = Some((download, g));
                }
            }
        }
        let (size, g) = best.expect("nenhum jogo");
        println!("jogo: {} ({} MB para baixar)", g.title, size / 1_000_000);
        let dir = std::env::temp_dir().join(format!("lightning-pause-{}", std::process::id()));
        let before = installed().len();

        // 1ª parte: baixa por ~6 s e "pausa".
        let prog = Arc::new(Progress::default());
        prog.limit.store(3 * 1024 * 1024, Ordering::Relaxed);
        let (p2, g2, d2, s2) = (prog.clone(), g.clone(), dir.clone(), s.clone());
        let worker = std::thread::spawn(move || install(&s2, &g2, &d2, &p2));
        std::thread::sleep(std::time::Duration::from_secs(6));
        prog.cancel.store(true, Ordering::Relaxed);
        let first = worker.join().unwrap();
        let baixado = prog.done.load(Ordering::Relaxed);
        println!("pausado: {:?}, {} MB baixados (limite 3 MB/s)", first.err(), baixado / 1_000_000);

        // 2ª parte: retoma; a verificação acha os arquivos já completos.
        let (m, _, _) = fetch_manifest(&s, &g).unwrap();
        let check = Progress::default();
        let bad = verify(&m, &dir, &check);
        let ok_files = bad.iter().filter(|b| !**b).count();
        println!("ao retomar: {} de {} arquivos já completos (não serão baixados de novo)", ok_files, m.files.len());
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(installed().len(), before, "nada deveria ser registrado");
        assert!(baixado > 0);
    }

    /// Mede a velocidade de cada CDN e de quantidades de downloads paralelos, baixando
    /// pedaços de verdade para a memória (nada é gravado). `cargo test live_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_bench_download() {
        use std::sync::atomic::AtomicUsize;
        use std::time::Instant;
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let g = crate::epic::cached_library().into_iter().find(|g| g.title.starts_with("A Game Of Thrones")).expect("jogo");
        let (m, bases, _) = fetch_manifest(&s, &g).expect("manifesto");
        let paths: Vec<String> = m.chunks.iter().map(|c| m.chunk_path(c)).collect();
        let run = |base: &str, workers: usize, n: usize| -> f64 {
            let next = AtomicUsize::new(0);
            let bytes = AtomicU64::new(0);
            let t = Instant::now();
            std::thread::scope(|sc| {
                for _ in 0..workers {
                    sc.spawn(|| {
                        let http = client();
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= n { return; }
                            if let Ok(b) = http.get(format!("{base}/{}", paths[i % paths.len()])).send().and_then(|r| r.bytes()) {
                                bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
                            }
                        }
                    });
                }
            });
            bytes.load(Ordering::Relaxed) as f64 / t.elapsed().as_secs_f64() / 1_000_000.0
        };
        for b in &bases {
            let host = b.split('/').nth(2).unwrap_or(b);
            println!("CDN {host}: {:.1} MB/s (16 conexões, 48 pedaços)", run(b, 16, 48));
        }
        let best = bases[0].clone();
        for w in [8, 16, 32, 64] {
            println!("{w} conexões na primeira CDN: {:.1} MB/s", run(&best, w, 96));
        }
    }

    /// Troca de CDN de verdade: uma CDN inexistente em primeiro não impede o download, e
    /// depois de 3 falhas ela desce para o fim. `cargo test live_cdn_failover -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_cdn_failover() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let g = crate::epic::cached_library().into_iter().find(|g| g.title.starts_with("A Game Of Thrones")).expect("jogo");
        let (m, bases, _) = fetch_manifest(&s, &g).expect("manifesto");
        let mut list = vec!["https://cdn-que-nao-existe.invalid/Builds".to_string()];
        list.extend(bases);
        let pool = CdnPool::new(&list);
        let (gate, http) = (Gate::new(), chunk_client());
        for c in m.chunks.iter().take(4) {
            let data = pool.fetch(&http, &m.chunk_path(c), &gate).expect("deveria baixar pela próxima CDN");
            assert!(manifest::decode_chunk(&data).is_ok());
        }
        let order = pool.snapshot();
        println!("ordem depois: {:?}", order.iter().map(|b| b.split('/').nth(2).unwrap_or("")).collect::<Vec<_>>());
        assert!(order.last().unwrap().contains("invalid"), "a CDN quebrada deveria estar no fim");
    }

    /// A corrida entre CDNs põe a lenta no fim e a instalação completa é cronometrada
    /// (pasta temporária, nada registrado). `cargo test live_cdn_race -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_cdn_race_and_full_install() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let g = crate::epic::cached_library().into_iter().find(|g| g.title.starts_with("A Game Of Thrones")).expect("jogo");
        let (m, mut bases, _) = fetch_manifest(&s, &g).expect("manifesto");
        // Pior caso: a Akamai (a mais lenta na medição) em primeiro.
        bases.sort_by_key(|b| !b.contains("akamai"));
        let sample: Vec<String> = m.chunks.iter().take(4).map(|c| m.chunk_path(c)).collect();
        let refs: Vec<&str> = sample.iter().map(String::as_str).collect();
        let t = std::time::Instant::now();
        let ranked = rank_cdns(&bases, &refs);
        println!("antes: {:?}", bases.iter().map(|b| b.split('/').nth(2).unwrap_or("")).collect::<Vec<_>>());
        println!("depois ({:.1} s): {:?}", t.elapsed().as_secs_f64(), ranked.iter().map(|b| b.split('/').nth(2).unwrap_or("")).collect::<Vec<_>>());
        assert!(!ranked[0].contains("akamai"), "a CDN lenta não deveria ficar em primeiro");

        let dir = std::env::temp_dir().join(format!("lightning-full-{}", std::process::id()));
        let before = installed();
        let prog = Progress::default();
        let t = std::time::Instant::now();
        install(&s, &g, &dir, &prog).expect("instalar");
        let secs = t.elapsed().as_secs_f64();
        let total = prog.total.load(Ordering::Relaxed) as f64 / 1_000_000.0;
        let storage = prog.storage.lock().unwrap().clone();
        println!("instalação completa ({storage}): {total:.0} MB em {secs:.1} s = {:.1} MB/s, {} MB gravados", total / secs, prog.written.load(Ordering::Relaxed) / 1_000_000);
        // Tudo o que foi gravado tem que bater com o SHA-1 do manifesto.
        let check = Progress::default();
        let bad = verify(&m, &dir, &check).iter().filter(|b| **b).count();
        println!("verificação: {bad} arquivo(s) com problema");
        assert_eq!(bad, 0);
        // O teste não deve deixar rastro no registro de jogos instalados.
        save_installed(&before);
        let _ = fs::remove_file(manifest_path(&g.app_name));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Monta uma `.egstore` com um manifesto real da Epic e confere a leitura (não registra nada).
    /// `cargo test live_egstore -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_egstore_reads_real_manifest() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let g = crate::epic::cached_library().into_iter().find(|g| installed().contains_key(&g.app_name)).expect("nenhum jogo instalado");
        let (_, _, raw) = fetch_manifest(&s, &g).expect("manifesto");
        let root = std::env::temp_dir().join(format!("lightning-egstore-{}", std::process::id()));
        fs::create_dir_all(root.join(".egstore")).unwrap();
        fs::write(root.join(".egstore").join("X.manifest"), &raw).unwrap();
        fs::write(root.join(".egstore").join("X.mancpn"), format!(r#"{{"AppName":"{}"}}"#, g.app_name)).unwrap();
        let (app, m, _) = read_egstore(&root).expect("leitura da .egstore");
        println!("{app}: versão {}, exe {}, {} arquivos", m.build_version, m.launch_exe, m.files.len());
        assert_eq!(app, g.app_name);
        let _ = fs::remove_dir_all(&root);
    }

    /// Só lê: baixa o manifesto do primeiro jogo instalado e confere os arquivos no disco.
    /// `cargo test live_verify -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_verify_installed_game() {
        let raw = fs::read_to_string(data_dir().join("session.json")).expect("sem sessão");
        let s: Session = serde_json::from_str(&raw).unwrap();
        let s = crate::epic::resume().and_then(|r| r.ok()).unwrap_or(s);
        let (app, inst) = installed().into_iter().next().expect("nenhum jogo instalado");
        let g = crate::epic::cached_library().into_iter().find(|g| g.app_name == app).expect("jogo fora da biblioteca");
        let (m, _, _) = fetch_manifest(&s, &g).expect("manifesto");
        let prog = Progress::default();
        let bad = verify(&m, &inst.path, &prog);
        let n_bad = bad.iter().filter(|b| **b).count();
        println!("{}: {} arquivos, {} com problema, {} bytes lidos", g.title, m.files.len(), n_bad, prog.done.load(Ordering::Relaxed));
        assert_eq!(n_bad, 0, "instalação recém-feita deveria estar íntegra");
    }
}
