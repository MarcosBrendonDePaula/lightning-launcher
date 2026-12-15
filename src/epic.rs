//! Cliente mínimo dos serviços da Epic (mesmo fluxo documentado pelo projeto Legendary).

use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, thread};

// Credenciais públicas do cliente do launcher, as mesmas usadas pelo Legendary.
const CLIENT_ID: &str = "34a02cf8f4414e29b15921876da36f9a";
const CLIENT_SECRET: &str = "daafbccc737745039dffe53d94fc76cf";
const OAUTH: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/token";
const LIBRARY: &str = "https://library-service.live.use1a.on.epicgames.com/library/api/public/items";
const EXCHANGE: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/exchange";
const CATALOG: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";

pub fn login_url() -> String {
    format!(
        "https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D{CLIENT_ID}%26responseType%3Dcode"
    )
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub account_id: String,
    #[serde(rename = "displayName", default)]
    pub display_name: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Game {
    pub title: String,
    pub namespace: String,
    pub catalog_item_id: String,
    pub app_name: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub hero_url: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub developer: String,
}

impl Game {
    /// Capa salva em disco (ou None se ainda não baixou).
    pub fn cover_path(&self) -> Option<PathBuf> {
        let p = data_dir().join("covers").join(format!("{}.jpg", self.app_name));
        p.exists().then_some(p)
    }

    /// Imagem larga (banner) salva em disco.
    pub fn hero_path(&self) -> Option<PathBuf> {
        let p = data_dir().join("heroes").join(format!("{}.jpg", self.app_name));
        p.exists().then_some(p)
    }

}

pub fn data_dir() -> PathBuf {
    // Pasta mantida com o nome antigo do projeto para não perder sessão e configurações.
    let d = dirs::data_dir().unwrap_or_else(|| ".".into()).join("fast-launcher");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent("lightning-launcher/0.1")
        .build()
        .expect("http client")
}

fn token(form: &[(&str, &str)]) -> Result<Session, String> {
    let r = client()
        .post(OAUTH)
        .basic_auth(CLIENT_ID, Some(CLIENT_SECRET))
        .form(form)
        .send()
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("login recusado ({}): {}", r.status(), r.text().unwrap_or_default()));
    }
    let s: Session = r.json().map_err(|e| e.to_string())?;
    let _ = std::fs::write(data_dir().join("session.json"), serde_json::to_string(&s).unwrap());
    Ok(s)
}

/// Aceita o código puro ou o JSON inteiro que a página de redirect mostra.
pub fn login_with_code(input: &str) -> Result<Session, String> {
    let input = input.trim();
    let code = serde_json::from_str::<serde_json::Value>(input)
        .ok()
        .and_then(|v| v["authorizationCode"].as_str().map(str::to_owned))
        .unwrap_or_else(|| input.trim_matches('"').to_owned());
    if code.is_empty() {
        return Err("cole o authorizationCode".into());
    }
    token(&[("grant_type", "authorization_code"), ("code", &code), ("token_type", "eg1")])
}

/// Renova a sessão salva (o access token dura poucas horas).
pub fn resume() -> Option<Result<Session, String>> {
    let raw = std::fs::read_to_string(data_dir().join("session.json")).ok()?;
    let old: Session = serde_json::from_str(&raw).ok()?;
    Some(token(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &old.refresh_token),
        ("token_type", "eg1"),
    ]))
}

/// Sessão gravada no disco, sem renovar (para o modo offline).
pub fn saved_session() -> Option<Session> {
    serde_json::from_str(&std::fs::read_to_string(data_dir().join("session.json")).ok()?).ok()
}

/// Código de uso único que loga outro cliente (jogo ou site) na mesma conta.
pub fn exchange_code(s: &Session) -> Result<String, String> {
    let v: serde_json::Value = client()
        .get(EXCHANGE)
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("falha ao gerar código de login: {e}"))?;
    v["code"].as_str().map(str::to_owned).ok_or_else(|| "resposta sem código".into())
}

pub fn has_saved_session() -> bool {
    data_dir().join("session.json").exists()
}

pub fn logout() {
    let _ = std::fs::remove_file(data_dir().join("session.json"));
    let _ = std::fs::remove_file(data_dir().join("library.json"));
    // Cookies do site da loja: sem isso a próxima conta abriria logada na anterior.
    let _ = std::fs::remove_dir_all(data_dir().join("webview"));
}

pub fn cached_library() -> Vec<Game> {
    std::fs::read_to_string(data_dir().join("library.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct Record {
    namespace: String,
    #[serde(rename = "catalogItemId")]
    catalog_item_id: String,
    #[serde(rename = "appName", default)]
    app_name: String,
    #[serde(rename = "sandboxType", default)]
    sandbox_type: String,
}

pub fn fetch_library(s: &Session) -> Result<Vec<Game>, String> {
    let c = client();
    let mut records = Vec::<Record>::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut req = c.get(LIBRARY).bearer_auth(&s.access_token).query(&[("includeMetadata", "true")]);
        if let Some(cur) = &cursor {
            req = req.query(&[("cursor", cur)]);
        }
        let v: serde_json::Value = req.send().and_then(|r| r.error_for_status()).and_then(|r| r.json()).map_err(|e| e.to_string())?;
        if let Some(arr) = v["records"].as_array() {
            records.extend(arr.iter().filter_map(|r| serde_json::from_value(r.clone()).ok()));
        }
        cursor = v["responseMetadata"]["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    records.retain(|r| r.namespace != "ue" && !r.app_name.is_empty() && r.sandbox_type != "PRIVATE");

    // Títulos: uma chamada de catálogo por namespace, em paralelo.
    let mut by_ns: HashMap<String, Vec<String>> = HashMap::new();
    for r in &records {
        by_ns.entry(r.namespace.clone()).or_default().push(r.catalog_item_id.clone());
    }
    let token = s.access_token.clone();
    let ns_list: Vec<_> = by_ns.into_iter().collect();
    let titles: HashMap<String, (String, Option<String>, Option<String>, String, String)> = ns_list
        .chunks(ns_list.len().div_ceil(16).max(1))
        .map(|chunk| {
            let chunk = chunk.to_vec();
            let token = token.clone();
            thread::spawn(move || {
                let c = client();
                let mut out = HashMap::new();
                for (ns, ids) in chunk {
                    let mut req = c.get(format!("{CATALOG}/{ns}/bulk/items")).bearer_auth(&token)
                        .query(&[("country", "BR"), ("locale", "pt-BR")]);
                    for id in &ids {
                        req = req.query(&[("id", id)]);
                    }
                    if let Ok(v) = req.send().and_then(|r| r.json::<serde_json::Value>()) {
                        if let Some(map) = v.as_object() {
                            for (id, item) in map {
                                if let Some(t) = item["title"].as_str() {
                                    out.insert(id.clone(), (
                                        t.to_owned(),
                                        pick(&item["keyImages"], &["DieselGameBoxTall", "OfferImageTall", "DieselStoreFrontTall", "Thumbnail"]),
                                        pick(&item["keyImages"], &["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide", "featuredMedia"]),
                                        item["description"].as_str().unwrap_or_default().to_owned(),
                                        item["developer"].as_str().unwrap_or_default().to_owned(),
                                    ));
                                }
                            }
                        }
                    }
                }
                out
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flat_map(|h| h.join().unwrap_or_default())
        .collect();

    let mut games: Vec<Game> = records
        .into_iter()
        .map(|r| Game {
            title: titles.get(&r.catalog_item_id).map(|t| t.0.clone()).unwrap_or_else(|| r.app_name.clone()),
            cover_url: titles.get(&r.catalog_item_id).and_then(|t| t.1.clone()),
            hero_url: titles.get(&r.catalog_item_id).and_then(|t| t.2.clone()),
            description: titles.get(&r.catalog_item_id).map(|t| t.3.clone()).unwrap_or_default(),
            developer: titles.get(&r.catalog_item_id).map(|t| t.4.clone()).unwrap_or_default(),
            namespace: r.namespace,
            catalog_item_id: r.catalog_item_id,
            app_name: r.app_name,
        })
        .collect();
    games.sort_by_key(|g| g.title.to_lowercase());
    games.dedup_by(|a, b| a.app_name == b.app_name);
    let _ = std::fs::write(data_dir().join("library.json"), serde_json::to_string(&games).unwrap());
    Ok(games)
}

fn pick(images: &serde_json::Value, kinds: &[&str]) -> Option<String> {
    let arr = images.as_array()?;
    for kind in kinds {
        if let Some(u) = arr.iter().find(|i| i["type"] == *kind).and_then(|i| i["url"].as_str()) {
            return Some(u.to_owned());
        }
    }
    arr.first()?["url"].as_str().map(str::to_owned)
}

/// Baixa as capas que faltam, em paralelo, já reduzidas pelo CDN.
pub fn download_covers(games: &[Game]) {
    let dir = data_dir().join("covers");
    let hdir = data_dir().join("heroes");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::create_dir_all(&hdir);
    let mut todo: Vec<(PathBuf, String, &str)> = games
        .iter()
        .filter(|g| g.cover_path().is_none())
        .filter_map(|g| Some((dir.join(format!("{}.jpg", g.app_name)), g.cover_url.clone()?, "h=400&w=300&resize=1")))
        .collect();
    todo.extend(games.iter().filter(|g| g.hero_path().is_none()).filter_map(|g| {
        Some((hdir.join(format!("{}.jpg", g.app_name)), g.hero_url.clone()?, "h=720&w=1280&resize=1"))
    }));
    if todo.is_empty() {
        return;
    }
    let handles: Vec<_> = todo
        .chunks(todo.len().div_ceil(12))
        .map(|c| {
            let c = c.to_vec();
            thread::spawn(move || {
                let http = client();
                for (path, url, size) in c {
                    let sep = if url.contains('?') { '&' } else { '?' };
                    if let Ok(b) = http.get(format!("{url}{sep}{size}")).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()) {
                        let tmp = path.with_extension("part");
                        if std::fs::write(&tmp, &b).is_ok() {
                            let _ = std::fs::rename(&tmp, &path);
                        }
                    }
                }
            })
        })
        .collect();
    for h in handles {
        let _ = h.join();
    }
}
