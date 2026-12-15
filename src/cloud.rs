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

pub fn info(s: &Session, g: &Game, install_dir: Option<&Path>) -> Result<Option<Info>, String> {
    let Some(save) = latest(s, &g.app_name)? else { return Ok(None) };
    let folder = save_folder(s, g, install_dir).unwrap_or(None);
    Ok(Some(Info { date: pretty_date(&save.date), files: save.file_count(), size: save.size(), folder }))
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

#[cfg(test)]
mod tests {
    use super::*;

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
