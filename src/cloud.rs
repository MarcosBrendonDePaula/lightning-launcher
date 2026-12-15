//! Saves na nuvem da Epic (o mesmo serviço do launcher oficial, documentado pelo Legendary).
//!
//! Cada jogo guarda, por conta, uma série de manifestos datados (o mesmo formato dos
//! manifestos de jogo) e os pedaços que eles citam. Restaurar = baixar o manifesto mais
//! novo, juntar os pedaços e gravar os arquivos na pasta de saves do jogo.

use crate::epic::{client, Game, Session};
use crate::manifest::{self, Manifest};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const BASE: &str = "https://datastorage-public-service-liveegs.live.use1a.on.epicgames.com/api/v1/access/egstore/savesync";

/// Arquivos guardados na nuvem para um jogo: caminho -> link de leitura.
fn listing(s: &Session, app: &str) -> Result<HashMap<String, String>, String> {
    let v: Value = client()
        .get(format!("{BASE}/{}/{app}/", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui ler os saves na nuvem: {e}"))?;
    Ok(v["files"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, f)| Some((k.clone(), f["readLink"].as_str()?.to_string())))
        .collect())
}

/// Jogos com saves na nuvem (appName). Usado no teste ao vivo.
#[cfg_attr(not(test), allow(dead_code))]
pub fn games_with_saves(s: &Session) -> Result<Vec<String>, String> {
    let v: Value = client()
        .get(format!("{BASE}/{}/", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui ler os saves na nuvem: {e}"))?;
    let mut apps: Vec<String> = v["files"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, _)| k.split('/').nth(2).map(str::to_string))
        .collect();
    apps.sort();
    apps.dedup();
    Ok(apps)
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    client()
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.bytes())
        .map(|b| b.to_vec())
        .map_err(|e| e.to_string())
}

/// Save mais recente na nuvem: data (nome do manifesto) e o manifesto.
pub struct CloudSave {
    pub date: String,
    pub manifest: Manifest,
    files: HashMap<String, String>,
    prefix: String,
}

impl CloudSave {
    pub fn file_count(&self) -> usize {
        self.manifest.files.len()
    }

    pub fn size(&self) -> u64 {
        self.manifest.install_size()
    }
}

pub fn latest(s: &Session, app: &str) -> Result<Option<CloudSave>, String> {
    let files = listing(s, app)?;
    let prefix = format!("savesync/{}/{app}/", s.account_id);
    // Os manifestos têm a data no nome ("2025.08.02-23.09.06.manifest"): o maior é o mais novo.
    let Some((path, link)) = files.iter().filter(|(k, _)| k.contains("/manifests/") && k.ends_with(".manifest")).max_by(|a, b| a.0.cmp(b.0)) else {
        return Ok(None);
    };
    let date = path.rsplit('/').next().unwrap_or_default().trim_end_matches(".manifest").to_string();
    let manifest = manifest::parse(&download(link)?)?;
    Ok(Some(CloudSave { date, manifest, files: files.clone(), prefix }))
}

/// Grava o save da nuvem na pasta `dest` (os arquivos existentes são sobrescritos).
pub fn restore(save: &CloudSave, dest: &Path) -> Result<usize, String> {
    let m = &save.manifest;
    let mut chunks: HashMap<manifest::Guid, Vec<u8>> = HashMap::new();
    for c in &m.chunks {
        let key = format!("{}{}", save.prefix, m.chunk_path(c));
        let link = save.files.get(&key).ok_or_else(|| format!("pedaço do save não está na nuvem: {key}"))?;
        chunks.insert(c.guid, manifest::decode_chunk(&download(link)?)?);
    }
    for f in &m.files {
        let mut data = Vec::with_capacity(f.size() as usize);
        for p in &f.parts {
            let chunk = chunks.get(&p.guid).ok_or("pedaço do save faltando")?;
            data.extend_from_slice(chunk.get(p.offset as usize..(p.offset + p.size) as usize).ok_or("pedaço do save truncado")?);
        }
        let path = dest.join(f.name.replace('/', "\\"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(m.files.len())
}

/// Pasta de saves do jogo, a partir do `CloudSaveFolder` do catálogo
/// (com variáveis como `{AppData}` e `{InstallDir}`).
pub fn save_folder(s: &Session, g: &Game, install_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let v: Value = client()
        .get(format!("https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace/{}/bulk/items", g.namespace))
        .query(&[("id", g.catalog_item_id.as_str()), ("country", "BR"), ("locale", "pt-BR")])
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| e.to_string())?;
    let Some(raw) = v[&g.catalog_item_id]["customAttributes"]["CloudSaveFolder"]["value"].as_str() else { return Ok(None) };
    Ok(Some(expand(raw, &s.account_id, install_dir)))
}

fn expand(raw: &str, account: &str, install_dir: Option<&Path>) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let vars: [(&str, PathBuf); 7] = [
        ("{appdata}", dirs::data_local_dir().unwrap_or_default()),
        ("{userdir}", dirs::document_dir().unwrap_or_default()),
        ("{usersavedgames}", home.join("Saved Games")),
        ("{userprofile}", home.clone()),
        ("{installdir}", install_dir.map(Path::to_path_buf).unwrap_or_default()),
        ("{epicid}", PathBuf::from(account)),
        ("{roamingappdata}", dirs::data_dir().unwrap_or_default()),
    ];
    let mut out = raw.replace('/', "\\");
    for (k, v) in vars {
        // Os nomes vêm com maiúsculas variadas ({AppData}, {APPDATA}).
        while let Some(i) = out.to_lowercase().find(k) {
            out.replace_range(i..i + k.len(), &v.display().to_string());
        }
    }
    PathBuf::from(out)
}

/// Resumo do save na nuvem de um jogo, para a página do jogo.
#[derive(Clone, Debug)]
pub struct Info {
    pub date: String,
    pub files: usize,
    pub size: u64,
    pub folder: Option<PathBuf>,
}

/// Resumo para a página do jogo. Sem save na nuvem, ainda devolve a pasta local (data
/// vazia) quando o jogo tem saves, para permitir o primeiro envio.
pub fn info(s: &Session, g: &Game, install_dir: Option<&Path>) -> Result<Option<Info>, String> {
    let folder = save_folder(s, g, install_dir).unwrap_or(None);
    match latest(s, &g.app_name)? {
        Some(save) => Ok(Some(Info { date: pretty_date(&save.date), files: save.file_count(), size: save.size(), folder })),
        None if folder.as_ref().is_some_and(|f| f.exists()) => Ok(Some(Info { date: String::new(), files: 0, size: 0, folder })),
        None => Ok(None),
    }
}

/// "2025.08.02-23.09.06" -> "02/08/2025 23:09".
fn pretty_date(raw: &str) -> String {
    match (raw.get(0..4), raw.get(5..7), raw.get(8..10), raw.get(11..13), raw.get(14..16)) {
        (Some(y), Some(m), Some(d), Some(h), Some(mi)) => format!("{d}/{m}/{y} {h}:{mi}"),
        _ => raw.to_string(),
    }
}

/// Restaura o save mais novo na pasta de saves do jogo, guardando antes uma cópia
/// dos saves locais em `fast-launcher\save-backups`. Devolve quantos arquivos gravou.
pub fn restore_latest(s: &Session, g: &Game, install_dir: Option<&Path>) -> Result<String, String> {
    let save = latest(s, &g.app_name)?.ok_or("este jogo não tem save na nuvem")?;
    let folder = save_folder(s, g, install_dir)?.ok_or("o jogo não informa a pasta de saves")?;
    if folder.exists() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let backup = crate::epic::data_dir().join("save-backups").join(format!("{}-{stamp}", g.app_name));
        copy_dir(&folder, &backup).map_err(|e| format!("não consegui fazer a cópia de segurança: {e}"))?;
    }
    let n = restore(&save, &folder)?;
    Ok(format!("{n} arquivo(s) do save de {} restaurados em {}", pretty_date(&save.date), folder.display()))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

// ---------- Envio ----------

/// Arquivos da pasta (caminho relativo com "/", conteúdo), em ordem estável.
fn collect_files(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            if e.file_type().map_err(|e| e.to_string())?.is_dir() {
                stack.push(e.path());
            } else {
                let rel = e.path().strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                out.push((rel, std::fs::read(e.path()).map_err(|e| e.to_string())?));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn random_guid() -> manifest::Guid {
    use rand_core::{OsRng, RngCore};
    [OsRng.next_u32(), OsRng.next_u32(), OsRng.next_u32(), OsRng.next_u32()]
}

/// Data atual no formato dos manifestos de save ("2026.12.15-21.30.05", UTC).
fn manifest_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}.{m:02}.{d:02}-{:02}.{:02}.{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Monta pedaços e manifesto para a pasta de saves (sem enviar nada).
fn build_upload(app: &str, feature_level: u32, files: &[(String, Vec<u8>)]) -> Result<(Manifest, Vec<(String, Vec<u8>)>), String> {
    use sha1::{Digest, Sha1};
    let mut chunks = Vec::new();
    let mut entries = Vec::new();
    let (mut guid, mut buf) = (random_guid(), Vec::with_capacity(manifest::CHUNK_WINDOW));
    let mut sealed: Vec<(manifest::Guid, Vec<u8>)> = Vec::new();
    for (name, data) in files {
        let mut parts = Vec::new();
        let mut rest = &data[..];
        while !rest.is_empty() {
            let room = manifest::CHUNK_WINDOW - buf.len();
            let take = room.min(rest.len());
            parts.push(manifest::ChunkPart { guid, offset: buf.len() as u32, size: take as u32 });
            buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if buf.len() == manifest::CHUNK_WINDOW {
                sealed.push((guid, std::mem::take(&mut buf)));
                guid = random_guid();
            }
        }
        entries.push(manifest::FileEntry { name: name.clone(), sha1: Sha1::digest(data).into(), parts });
    }
    if !buf.is_empty() {
        sealed.push((guid, buf));
    }
    let mut uploads = Vec::new();
    let mut shas = HashMap::new();
    let mut m = Manifest {
        feature_level,
        app_name: app.to_string(),
        build_version: String::new(),
        launch_exe: String::new(),
        launch_command: String::new(),
        prereq_name: String::new(),
        prereq_path: String::new(),
        prereq_args: String::new(),
        chunks: Vec::new(),
        files: entries,
    };
    for (guid, data) in sealed {
        let (file, hash, sha) = manifest::encode_chunk(guid, &data)?;
        let info = manifest::ChunkInfo { guid, hash, group: manifest::chunk_group(&guid), window_size: manifest::CHUNK_WINDOW as u32, file_size: file.len() as i64 };
        shas.insert(guid, sha);
        uploads.push((m.chunk_path(&info), file));
        chunks.push(info);
    }
    m.chunks = chunks;
    let raw = manifest::write_manifest(&m, &shas)?;
    uploads.push((format!("manifests/{}.manifest", manifest_stamp()), raw));
    Ok((m, uploads))
}

/// Envia os saves locais para a nuvem como um save novo (os anteriores continuam lá).
pub fn upload(s: &Session, g: &Game, install_dir: Option<&Path>) -> Result<String, String> {
    let folder = save_folder(s, g, install_dir)?.ok_or("o jogo não informa a pasta de saves")?;
    upload_dir(s, &g.app_name, &folder)
}

/// Envia o conteúdo de `folder` como o save mais novo do jogo `app`.
pub fn upload_dir(s: &Session, app: &str, folder: &Path) -> Result<String, String> {
    let files = collect_files(folder)?;
    if files.is_empty() {
        return Err(format!("não há saves em {}", folder.display()));
    }
    // Mantém o nível do formato que o jogo já usa na nuvem (ou o atual, 18).
    let level = latest(s, app).ok().flatten().map_or(18, |c| c.manifest.feature_level.max(18));
    let (_, uploads) = build_upload(app, level, &files)?;
    let names: Vec<&str> = uploads.iter().map(|(n, _)| n.as_str()).collect();
    let links: Value = client()
        .post(format!("{BASE}/{}/{app}/", s.account_id))
        .bearer_auth(&s.access_token)
        .json(&serde_json::json!({ "files": names }))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("a nuvem recusou o envio: {e}"))?;
    // Pedaços primeiro; o manifesto (último da lista) só depois de todos chegarem.
    for (name, data) in &uploads {
        let link = links["files"][name.as_str()]["writeLink"].as_str().ok_or_else(|| format!("sem link de escrita para {name}"))?;
        client()
            .put(link)
            .header("Content-Type", "application/octet-stream")
            .body(data.clone())
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("falha ao enviar {name}: {e}"))?;
    }
    Ok(format!("{} arquivo(s) de save enviados para a nuvem", files.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_package_reads_back() {
        // Um arquivo pequeno e um maior que um pedaço: o manifesto gerado tem que remontar os dois.
        let big: Vec<u8> = (0..(manifest::CHUNK_WINDOW + 5000)).map(|i| (i % 253) as u8).collect();
        let files = vec![("a.sav".to_string(), b"ola".to_vec()), ("dir/b.sav".to_string(), big.clone())];
        let (_, uploads) = build_upload("Jogo", 18, &files).unwrap();
        let (mname, mraw) = uploads.last().unwrap();
        assert!(mname.starts_with("manifests/") && mname.ends_with(".manifest"));
        let m = manifest::parse(mraw).unwrap();
        let chunks: HashMap<manifest::Guid, Vec<u8>> = uploads[..uploads.len() - 1]
            .iter()
            .map(|(path, file)| {
                let data = manifest::decode_chunk(file).unwrap();
                let info = m.chunks.iter().find(|c| m.chunk_path(c) == *path).expect("pedaço citado");
                (info.guid, data)
            })
            .collect();
        for (f, (_, original)) in m.files.iter().zip(&files) {
            let rebuilt: Vec<u8> = f.parts.iter().flat_map(|p| chunks[&p.guid][p.offset as usize..(p.offset + p.size) as usize].to_vec()).collect();
            assert_eq!(&rebuilt, original);
        }
    }

    #[test]
    fn formats_save_date() {
        assert_eq!(pretty_date("2025.08.02-23.09.06"), "02/08/2025 23:09");
    }

    #[test]
    fn expands_save_folder_variables() {
        let p = expand("{AppData}/Jogo/{EpicId}/Saves", "abc", None);
        let s = p.display().to_string();
        assert!(s.ends_with(r"Jogo\abc\Saves") && !s.contains('{'));
        let p = expand("{InstallDir}/save", "x", Some(Path::new(r"D:\Jogos\X")));
        assert_eq!(p, PathBuf::from(r"D:\Jogos\X\save"));
    }

    /// Envio de verdade, sem mudar o conteúdo: baixa o save mais novo, envia o mesmo
    /// conteúdo como save novo e confere que o novo mais recente é idêntico.
    /// `cargo test live_cloud_upload -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_cloud_upload_roundtrip() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let app = games_with_saves(&s).expect("lista").into_iter().next().expect("nenhum save na nuvem");
        let before = latest(&s, &app).unwrap().expect("sem save");
        let tmp = std::env::temp_dir().join(format!("lightning-upload-{}", std::process::id()));
        let (a, b) = (tmp.join("antes"), tmp.join("depois"));
        restore(&before, &a).expect("baixar o save atual");
        println!("save atual: {} ({} arquivos)", before.date, before.file_count());
        println!("{}", upload_dir(&s, &app, &a).expect("enviar"));
        let after = latest(&s, &app).unwrap().expect("sem save depois");
        println!("novo mais recente: {} ({} arquivos)", after.date, after.file_count());
        assert!(after.date > before.date, "o envio deveria virar o save mais novo");
        restore(&after, &b).expect("baixar o enviado");
        for (name, data) in collect_files(&a).unwrap() {
            let got = std::fs::read(b.join(name.replace('/', "\\"))).expect("arquivo enviado");
            assert_eq!(got, data, "{name} mudou no caminho");
        }
        println!("conteúdo idêntico depois do envio");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Só lê: baixa o save mais novo do primeiro jogo com saves e confere os pedaços.
    /// `cargo test live_cloud -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_cloud_save_is_readable() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let apps = games_with_saves(&s).expect("lista");
        let app = apps.first().expect("nenhum save na nuvem");
        let save = latest(&s, app).expect("manifesto").expect("sem manifesto");
        let missing = save.manifest.chunks.iter().filter(|c| !save.files.contains_key(&format!("{}{}", save.prefix, save.manifest.chunk_path(c)))).count();
        println!("{app}: save de {}, {} arquivos, {} bytes, {} pedaços, {} faltando", save.date, save.file_count(), save.size(), save.manifest.chunks.len(), missing);
        assert_eq!(missing, 0);
        // Restaura numa pasta temporária (não mexe nos saves reais).
        let tmp = std::env::temp_dir().join(format!("lightning-save-{}", std::process::id()));
        let n = restore(&save, &tmp).expect("restaurar");
        println!("restaurados {n} arquivos em {}", tmp.display());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
