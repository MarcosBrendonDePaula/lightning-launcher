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
    /// DLC: id de catálogo do jogo principal (vazio para jogos).
    #[serde(default)]
    pub main_game: Option<String>,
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

/// Como o launcher oficial se apresenta (`EpicGamesLauncher/<versão>`). Seguimos o mesmo
/// padrão: os serviços da Epic esperam esse cliente junto do client ID do launcher, e a
/// loja usa esse User-Agent para entrar no "launcher mode". Atualize junto com o oficial.
pub const OFFICIAL_LAUNCHER_VERSION: &str = "0.136.1";

pub fn user_agent() -> String {
    format!("EpicGamesLauncher/{OFFICIAL_LAUNCHER_VERSION}")
}

/// Cliente HTTP com os cabeçalhos do launcher oficial. Como no código da Epic, cada
/// requisição sai com um `X-Epic-Correlation-ID` novo (um UUID v4), além do User-Agent.
pub struct EpicClient(reqwest::blocking::Client);

impl EpicClient {
    fn with_id(&self, req: reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder {
        req.header("X-Epic-Correlation-ID", correlation_id())
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> reqwest::blocking::RequestBuilder {
        self.with_id(self.0.get(url))
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> reqwest::blocking::RequestBuilder {
        self.with_id(self.0.post(url))
    }
    pub fn put(&self, url: impl reqwest::IntoUrl) -> reqwest::blocking::RequestBuilder {
        self.with_id(self.0.put(url))
    }
    pub fn patch(&self, url: impl reqwest::IntoUrl) -> reqwest::blocking::RequestBuilder {
        self.with_id(self.0.patch(url))
    }
    pub fn delete(&self, url: impl reqwest::IntoUrl) -> reqwest::blocking::RequestBuilder {
        self.with_id(self.0.delete(url))
    }
}

/// Mesmo cliente, com tempos limite de conexão e de requisição (downloads de pedaços).
pub fn client_with_timeouts(connect: std::time::Duration, total: std::time::Duration) -> EpicClient {
    EpicClient(
        reqwest::blocking::Client::builder()
            .user_agent(user_agent())
            .connect_timeout(connect)
            .timeout(total)
            .build()
            .expect("http client"),
    )
}

pub fn client() -> EpicClient {
    EpicClient(reqwest::blocking::Client::builder().user_agent(user_agent()).build().expect("http client"))
}

/// UUID v4 aleatório, gerado como no JavaScript da Epic (bytes aleatórios com a versão 4
/// no byte 6 e a variante RFC 4122 no byte 8).
fn correlation_id() -> String {
    use rand_core::{OsRng, RngCore};
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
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

/// Contas de outras plataformas vinculadas à conta Epic: (plataforma, nome lá).
pub fn linked_accounts(s: &Session) -> Result<Vec<(String, String)>, String> {
    let list: Vec<serde_json::Value> = client()
        .get(format!("https://account-public-service-prod03.ol.epicgames.com/account/api/public/account/{}/externalAuths", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui ler as contas vinculadas: {e}"))?;
    Ok(list
        .iter()
        .map(|a| {
            let kind = match a["type"].as_str().unwrap_or_default() {
                "steam" => "Steam",
                "xbl" => "Xbox",
                "psn" => "PlayStation",
                "nintendo" => "Nintendo",
                "github" => "GitHub",
                "google" => "Google",
                "apple" => "Apple",
                "twitch" => "Twitch",
                "ubisoft" | "uplay" => "Ubisoft",
                "ea" | "origin" => "EA",
                other => other,
            };
            (kind.to_string(), a["externalDisplayName"].as_str().unwrap_or("(sem nome)").to_string())
        })
        .collect())
}

/// Regra do controle parental: (área, nome interno, rótulo, valor efetivo).
#[derive(Clone, Debug)]
pub struct ParentalRule {
    pub namespace: String,
    pub name: String,
    pub label: String,
    pub value: serde_json::Value,
}

/// Regras do controle parental da conta (as que têm nome legível).
pub fn parental_rules(s: &Session) -> Result<Vec<ParentalRule>, String> {
    let v: serde_json::Value = client()
        .get(format!("https://api.kws.ol.epicgames.com/v1/epic-settings/public/users/{}/values", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui ler o controle parental: {e}"))?;
    Ok(v["response"]["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            let tr = &x["definition"]["translations"];
            let label = tr["pt-BR"]["label"].as_str().or_else(|| tr["en"]["label"].as_str())?;
            (label != "TBD").then(|| ParentalRule {
                namespace: x["namespace"].as_str().unwrap_or_default().to_string(),
                name: x["settingName"].as_str().unwrap_or_default().to_string(),
                label: label.to_string(),
                value: x["effectiveValue"].clone(),
            })
        })
        .collect())
}

/// Valor da regra em português ("everybody" -> "Todos").
pub fn parental_value_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Bool(true) => "Ligado".into(),
        serde_json::Value::Bool(false) => "Desligado".into(),
        serde_json::Value::String(s) => match s.as_str() {
            "everybody" => "Todos".into(),
            "friends" | "friends-only" => "Só amigos".into(),
            "nobody" | "none" => "Ninguém".into(),
            "prefer-not-recording" => "Prefere não gravar".into(),
            "prefer-not-recording-and-auto-mute" => "Não gravar e silenciar".into(),
            other => other.to_string(),
        },
        other => other.to_string(),
    }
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
    let titles: HashMap<String, (String, Option<String>, Option<String>, String, String, Option<String>)> = ns_list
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
                                        // DLC: pelo jogo principal indicado ou, sem ele, só a marca de addon
                                        // (o jogo principal é achado depois, pelo namespace).
                                        item["mainGameItem"]["id"].as_str().map(str::to_owned).or_else(|| {
                                            item["categories"].as_array()?.iter().any(|c| c["path"] == "addons").then(|| String::new())
                                        }),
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
            main_game: titles.get(&r.catalog_item_id).and_then(|t| t.5.clone()),
            namespace: r.namespace,
            catalog_item_id: r.catalog_item_id,
            app_name: r.app_name,
        })
        .collect();
    // Addons sem jogo principal indicado: o jogo do mesmo namespace que não é addon.
    let mains: HashMap<String, String> = games
        .iter()
        .filter(|g| g.main_game.is_none())
        .map(|g| (g.namespace.clone(), g.catalog_item_id.clone()))
        .collect();
    for g in games.iter_mut().filter(|g| g.main_game.as_deref() == Some("")) {
        g.main_game = mains.get(&g.namespace).cloned();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correlation_ids_are_uuid_v4_and_unique() {
        let (a, b) = (correlation_id(), correlation_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4", "versão 4");
        assert!("89ab".contains(&a[19..20]), "variante RFC 4122");
        assert_eq!(a.matches('-').count(), 4);
    }

    /// `cargo test live_dlc -- --ignored --nocapture`: conta DLCs da biblioteca real.
    #[test]
    #[ignore]
    fn live_dlc_detection() {
        let s = resume().and_then(|r| r.ok()).expect("sem sessão");
        let games = fetch_library(&s).expect("biblioteca");
        let dlcs: Vec<&Game> = games.iter().filter(|g| g.main_game.is_some()).collect();
        println!("{} itens, {} DLCs", games.len(), dlcs.len());
        for d in dlcs.iter().take(5) {
            let main = games.iter().find(|g| Some(g.catalog_item_id.as_str()) == d.main_game.as_deref()).map(|g| g.title.as_str());
            println!("  {} -> {}", d.title, main.unwrap_or("(jogo principal fora da biblioteca)"));
        }
    }
}
