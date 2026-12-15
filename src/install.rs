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
const WORKERS: usize = 16;

#[derive(Serialize, Deserialize, Clone)]
pub struct Installed {
    pub path: PathBuf,
    pub launch_exe: String,
    pub launch_command: String,
    pub version: String,
    pub size: u64,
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
}

impl Progress {
    fn set_phase(&self, s: &str) {
        *self.phase.lock().unwrap() = s.to_owned();
    }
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
    let all = vec![true; m.files.len()];
    write_files(&m, &bases, dir, &all, prog)?;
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
        },
    );
    save_installed(&db);
    save_manifest(&g.app_name, raw);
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
    prog.set_phase("Baixando…");

    let queue = Arc::new(Mutex::new(work.into_iter()));
    let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let paths = Arc::new(paths);
    let bases = Arc::new(bases.to_vec());
    std::thread::scope(|sc| {
        for _ in 0..WORKERS {
            let (queue, error, paths, bases) = (queue.clone(), error.clone(), paths.clone(), bases.clone());
            sc.spawn(move || {
                let http = client();
                loop {
                    if prog.cancel.load(Ordering::Relaxed) || error.lock().unwrap().is_some() {
                        return;
                    }
                    let Some((path, tgts, csize)) = queue.lock().unwrap().next() else { return };
                    let res = (|| -> Result<(), String> {
                        let mut last = String::new();
                        let mut raw = None;
                        // Tenta cada CDN, com algumas repetições.
                        'outer: for _attempt in 0..3 {
                            for b in bases.iter() {
                                match http.get(format!("{b}/{path}")).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
                                    Ok(x) => {
                                        raw = Some(x);
                                        break 'outer;
                                    }
                                    Err(e) => last = e.to_string(),
                                }
                            }
                        }
                        let data = manifest::decode_chunk(&raw.ok_or(format!("falha ao baixar {path}: {last}"))?)?;
                        for t in &tgts {
                            let piece = data
                                .get(t.chunk_offset as usize..(t.chunk_offset + t.size) as usize)
                                .ok_or("pedaço fora do chunk")?;
                            let mut f = OpenOptions::new().write(true).open(&paths[t.file]).map_err(|e| e.to_string())?;
                            f.seek(SeekFrom::Start(t.file_offset)).map_err(|e| e.to_string())?;
                            f.write_all(piece).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    })();
                    match res {
                        Ok(()) => {
                            prog.done.fetch_add(csize, Ordering::Relaxed);
                        }
                        Err(e) => {
                            *error.lock().unwrap() = Some(e);
                            return;
                        }
                    }
                }
            });
        }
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
pub fn launch(s: &Session, g: &Game) -> Result<(), String> {
    let db = installed();
    let inst = db.get(&g.app_name).ok_or("jogo não instalado por este launcher")?;
    let exe = inst.path.join(inst.launch_exe.replace('/', "\\"));
    if !exe.exists() {
        return Err(format!("executável não encontrado: {}", exe.display()));
    }
    let code = crate::epic::exchange_code(s)?;

    let mut cmd = std::process::Command::new(&exe);
    cmd.current_dir(&inst.path);
    cmd.args(inst.launch_command.split_whitespace());
    cmd.args([
        "-AUTH_LOGIN=unused".to_owned(),
        format!("-AUTH_PASSWORD={code}"),
        "-AUTH_TYPE=exchangecode".to_owned(),
        format!("-epicapp={}", g.app_name),
        "-epicenv=Prod".to_owned(),
        "-EpicPortal".to_owned(),
        format!("-epicusername={}", s.display_name),
        format!("-epicuserid={}", s.account_id),
        "-epiclocale=pt-BR".to_owned(),
        format!("-epicsandboxid={}", g.namespace),
    ]);
    cmd.spawn().map_err(|e| format!("não consegui abrir o jogo: {e}"))?;
    Ok(())
}
