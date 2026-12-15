//! Amigos, presença e chat da Epic.
//!
//! A lista vem da API REST do serviço de amigos. Presença, mensagens e avisos de
//! amizade seguem o caminho do launcher oficial (Epic Connect), com o mesmo token
//! EG1 da sessão.

use crate::epic::{client, Session};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const FRIENDS: &str = "https://friends-public-service-prod.ol.epicgames.com/friends/api/v1";
const ACCOUNTS: &str = "https://account-public-service-prod03.ol.epicgames.com/account/api/public/account";
const PRESENCE: &str = "https://presence-public-service-prod.ol.epicgames.com/presence/api/v1/_";
const CHAT: &str = "https://api.epicgames.dev/epic/chat/v1/public/_";
const PUBLIC_KEYS: &str = "https://publickey-service-prod.ecbc.live.use1a.on.epicgames.com/publickey/v2/publickey/";
const CONNECT_URL: &str = "wss://connect.epicgames.dev";
/// O CONNECT pede batidas a cada 35 s; mandamos um pouco antes.
const HEARTBEAT_EVERY: Duration = Duration::from_secs(30);
/// Republica a presença de tempos em tempos, como o launcher faz.
const PRESENCE_KEEPALIVE: Duration = Duration::from_secs(5 * 60);
const READ_TIMEOUT: Duration = Duration::from_millis(200);
/// A chave registrada vale ~60 dias; renovamos bem antes.
const KEY_LIFETIME: u64 = 30 * 24 * 3600;

// ---------- Lista de amigos (REST) ----------

#[derive(Clone, Debug)]
pub struct Friend {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct FriendList {
    pub friends: Vec<Friend>,
    pub incoming: Vec<Friend>,
    pub outgoing: Vec<Friend>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "accountId")]
    account_id: String,
    #[serde(default)]
    alias: String,
}

#[derive(Deserialize)]
struct Summary {
    #[serde(default)]
    friends: Vec<Entry>,
    #[serde(default)]
    incoming: Vec<Entry>,
    #[serde(default)]
    outgoing: Vec<Entry>,
}

#[derive(Deserialize)]
struct Account {
    id: String,
    #[serde(rename = "displayName", default)]
    display_name: String,
}

pub fn fetch_friends(s: &Session) -> Result<FriendList, String> {
    let summary: Summary = client()
        .get(format!("{FRIENDS}/{}/summary", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui carregar os amigos: {e}"))?;

    let ids: Vec<&str> = summary.friends.iter().chain(&summary.incoming).chain(&summary.outgoing).map(|e| e.account_id.as_str()).collect();
    let names = display_names(s, &ids);
    let to_friend = |e: &Entry| Friend {
        id: e.account_id.clone(),
        name: if !e.alias.is_empty() {
            e.alias.clone()
        } else {
            names.get(&e.account_id).cloned().unwrap_or_else(|| e.account_id.clone())
        },
    };
    Ok(FriendList {
        friends: summary.friends.iter().map(to_friend).collect(),
        incoming: summary.incoming.iter().map(to_friend).collect(),
        outgoing: summary.outgoing.iter().map(to_friend).collect(),
    })
}

/// Nomes de exibição, em lotes de 100 (limite da API). Falhas só deixam o id no lugar.
fn display_names(s: &Session, ids: &[&str]) -> HashMap<String, String> {
    let http = client();
    let mut out = HashMap::new();
    for batch in ids.chunks(100) {
        let query: Vec<(&str, &str)> = batch.iter().map(|id| ("accountId", *id)).collect();
        let accounts: Vec<Account> = http
            .get(ACCOUNTS)
            .query(&query)
            .bearer_auth(&s.access_token)
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json())
            .unwrap_or_default();
        out.extend(accounts.into_iter().filter(|a| !a.display_name.is_empty()).map(|a| (a.id, a.display_name)));
    }
    out
}

/// Acha uma conta pelo nome de exibição exato (maiúsculas não importam).
pub fn find_account(s: &Session, name: &str) -> Result<Friend, String> {
    let url = format!("{ACCOUNTS}/displayName/{}", urlencode(name.trim()));
    let resp = client().get(url).bearer_auth(&s.access_token).send().map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!("Ninguém com o nome \"{}\" foi encontrado.", name.trim()));
    }
    let account: Account = resp
        .error_for_status()
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui procurar a conta: {e}"))?;
    Ok(Friend { id: account.id, name: account.display_name })
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Aceita um pedido de amizade (ou envia um, se ainda não houver).
pub fn accept_friend(s: &Session, id: &str) -> Result<(), String> {
    client()
        .post(format!("{FRIENDS}/{}/friends/{id}", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(|e| format!("não consegui aceitar o pedido: {e}"))
}

/// Recusa um pedido recebido ou desfaz uma amizade.
pub fn remove_friend(s: &Session, id: &str) -> Result<(), String> {
    client()
        .delete(format!("{FRIENDS}/{}/friends/{id}", s.account_id))
        .bearer_auth(&s.access_token)
        .send()
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(|e| format!("não consegui recusar o pedido: {e}"))
}

// ---------- Presença e chat (Epic Connect) ----------
//
// O mesmo caminho do launcher oficial: um websocket STOMP em connect.epicgames.dev
// entrega presença, mensagens e avisos de amizade; a presença própria é publicada
// com PATCH no serviço de presença, e as mensagens saem pela API de chat do EOS,
// assinadas com uma chave Ed25519 registrada no serviço de chaves públicas.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Show {
    // A ordem define quem aparece primeiro na lista.
    Playing,
    Online,
    Away,
    Offline,
}

#[derive(Clone, Debug)]
pub struct Presence {
    pub show: Show,
    /// Texto livre do status, por exemplo o jogo aberto.
    pub activity: String,
}

pub enum Event {
    Connected,
    Disconnected(String),
    /// O token não foi aceito; o cliente para até haver uma sessão nova.
    AuthFailed,
    Presence { from: String, presence: Presence },
    /// `from` é a conversa: o id do amigo (direta) ou `g:<id>` (grupo); `sender` é quem escreveu.
    Message { from: String, sender: String, body: String },
    /// Um amigo foi adicionado, removido ou pediu amizade: a lista precisa ser recarregada.
    FriendsChanged,
    /// Uma mensagem enviada por nós não foi aceita pelo servidor.
    SendFailed { to: String, error: String },
}

pub enum Cmd {
    Send { to: String, body: String },
    Stop,
}

/// Abre a conexão numa thread própria, reconectando quando ela cai.
pub fn start(session: Session, on_event: impl Fn(Event) + Send + 'static) -> Sender<Cmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut chat = Chat::new(session.clone());
        let mut backoff = Duration::from_secs(2);
        loop {
            match run_once(&session, &mut chat, &rx, &on_event) {
                Ended::Stopped => return,
                Ended::AuthFailed => {
                    on_event(Event::AuthFailed);
                    return;
                }
                Ended::Dropped(reason, was_up) => {
                    on_event(Event::Disconnected(reason));
                    if was_up {
                        backoff = Duration::from_secs(2);
                    }
                }
            }
            // Espera antes de tentar de novo; mensagens pedidas nesse meio tempo ainda saem.
            let until = Instant::now() + backoff;
            while Instant::now() < until {
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Cmd::Send { to, body }) => chat.send_or_report(&to, &body, &on_event),
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    });
    tx
}

enum Ended {
    Stopped,
    AuthFailed,
    /// Motivo e se a conexão chegou a ficar ativa.
    Dropped(String, bool),
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn run_once(s: &Session, chat: &mut Chat, rx: &Receiver<Cmd>, on_event: &impl Fn(Event)) -> Ended {
    let mut ws = match connect(s) {
        Ok(ws) => ws,
        Err(ConnectError::Auth) => return Ended::AuthFailed,
        Err(ConnectError::Other(e)) => return Ended::Dropped(e, false),
    };
    let frames = [
        stomp_frame("CONNECT", &[("accept-version", "1.0,1.1,1.2"), ("heart-beat", "35000,0")]),
        stomp_frame("SUBSCRIBE", &[("id", "0"), ("destination", "launcher")]),
    ];
    for f in frames {
        if let Err(e) = ws.send(Message::text(f)) {
            return Ended::Dropped(e.to_string(), false);
        }
    }
    set_timeout(&mut ws, Some(READ_TIMEOUT));

    let mut connection_id: Option<String> = None;
    let mut last_heartbeat = Instant::now();
    let mut last_publish = Instant::now();
    loop {
        loop {
            match rx.try_recv() {
                Ok(Cmd::Send { to, body }) => chat.send_or_report(&to, &body, on_event),
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ended::Stopped;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if last_heartbeat.elapsed() >= HEARTBEAT_EVERY {
            last_heartbeat = Instant::now();
            if let Err(e) = ws.send(Message::text("\n")) {
                return Ended::Dropped(e.to_string(), connection_id.is_some());
            }
        }
        if let Some(id) = &connection_id {
            if last_publish.elapsed() >= PRESENCE_KEEPALIVE {
                last_publish = Instant::now();
                let _ = publish_presence(s, id);
            }
        }
        let text = match ws.read() {
            Ok(Message::Text(t)) => t.to_string(),
            Ok(Message::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
            Ok(Message::Close(_)) => return Ended::Dropped("o servidor encerrou a conexão".into(), connection_id.is_some()),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Ended::Dropped(e.to_string(), connection_id.is_some()),
        };
        let Some((command, body)) = parse_stomp(&text) else { continue };
        if command == "ERROR" {
            return Ended::Dropped(format!("erro do servidor: {}", body.chars().take(200).collect::<String>()), connection_id.is_some());
        }
        if command != "MESSAGE" {
            continue;
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) else { continue };
        debug_log(&json);
        match json["type"].as_str().unwrap_or_default() {
            "core.connect.v1.connected" => {
                let Some(id) = json["connectionId"].as_str() else { continue };
                // A presença dos amigos só começa a chegar depois que publicamos a nossa.
                if let Err(e) = publish_presence(s, id) {
                    return Ended::Dropped(e, false);
                }
                connection_id = Some(id.to_string());
                last_publish = Instant::now();
                on_event(Event::Connected);
            }
            other => {
                if let Some(event) = parse_event(other, &json, &s.account_id) {
                    on_event(event);
                }
            }
        }
    }
}

enum ConnectError {
    Auth,
    Other(String),
}

fn connect(s: &Session) -> Result<Socket, ConnectError> {
    let mut req = CONNECT_URL.into_client_request().map_err(|e| ConnectError::Other(e.to_string()))?;
    let auth = format!("Bearer {}", s.access_token).parse().map_err(|_| ConnectError::Auth)?;
    req.headers_mut().insert("Authorization", auth);
    match tungstenite::connect(req) {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::Error::Http(resp)) if matches!(resp.status().as_u16(), 401 | 403) => Err(ConnectError::Auth),
        Err(e) => Err(ConnectError::Other(format!("não consegui conectar ao chat: {e}"))),
    }
}

fn set_timeout(ws: &mut Socket, t: Option<Duration>) {
    let _ = match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(t),
        MaybeTlsStream::Rustls(s) => s.get_mut().set_read_timeout(t),
        _ => Ok(()),
    };
}

fn stomp_frame(command: &str, headers: &[(&str, &str)]) -> String {
    let mut f = format!("{command}\n");
    for (k, v) in headers {
        f.push_str(&format!("{k}:{v}\n"));
    }
    f.push_str("\n\0");
    f
}

/// Separa comando e corpo de um quadro STOMP; batidas de coração (só "\n") viram `None`.
fn parse_stomp(frame: &str) -> Option<(String, String)> {
    let frame = frame.trim_start_matches(['\n', '\r']);
    if frame.is_empty() {
        return None;
    }
    let (head, body) = frame.split_once("\n\n").unwrap_or((frame, ""));
    let command = head.lines().next()?.trim().to_string();
    Some((command, body.trim_end_matches('\0').to_string()))
}

/// Publica "online" para esta conexão; o servidor então passa a mandar a presença dos amigos.
fn publish_presence(s: &Session, connection_id: &str) -> Result<(), String> {
    let body = serde_json::json!({ "status": "online", "activity": { "value": "" }, "props": {}, "conn": { "props": {} } });
    client()
        .patch(format!("{PRESENCE}/{}/presence/{connection_id}", s.account_id))
        .bearer_auth(&s.access_token)
        .json(&body)
        .send()
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(|e| format!("não consegui publicar a presença: {e}"))
}

/// Registra os eventos recebidos (sem presença, que é muito frequente) para conferir formato
/// e atraso. O arquivo é zerado ao passar de 512 KB.
fn debug_log(json: &serde_json::Value) {
    use std::io::Write;
    let kind = json["type"].as_str().unwrap_or("?");
    if kind == "presence.v1.UPDATE" {
        return;
    }
    let path = crate::epic::data_dir().join("social-debug.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 512 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let sent = json["timestamp"].as_u64().unwrap_or(0);
        let _ = writeln!(f, "recebido={} enviado={} {kind} {json}", now_millis(), sent);
    }
}

fn parse_event(kind: &str, json: &serde_json::Value, me: &str) -> Option<Event> {
    if kind == "presence.v1.UPDATE" {
        let p = &json["payload"];
        let from = p["accountId"].as_str()?.to_string();
        return (from != me).then(|| Event::Presence { from, presence: parse_presence(p) });
    }
    if kind.starts_with("friends.v1.") {
        return Some(Event::FriendsChanged);
    }
    if kind == "social.chat.v1.NEW_MESSAGE" {
        let m = find_message(json)?;
        let from = m["senderId"].as_str()?.to_string();
        if from == me {
            return None;
        }
        let body = decode_body(message_body(m)?)?;
        let conv = &json["payload"]["conversation"];
        let chat = match (conv["type"].as_str(), conv["conversationId"].as_str()) {
            (Some("group"), Some(id)) => format!("g:{id}"),
            _ => from.clone(),
        };
        return Some(Event::Message { from: chat, sender: from, body });
    }
    None
}

fn parse_presence(p: &serde_json::Value) -> Presence {
    let status = p["status"].as_str().unwrap_or("offline");
    let ns = p["perNs"].as_array().and_then(|a| a.first());
    let activity = ns.and_then(|n| n["activity"]["value"].as_str()).unwrap_or_default().to_string();
    let show = match status {
        "offline" => Show::Offline,
        _ if ns.is_none() => Show::Offline,
        "away" | "dnd" => Show::Away,
        _ if !activity.is_empty() => Show::Playing,
        _ => Show::Online,
    };
    Presence { show, activity }
}

/// O corpo fica em `body` no evento ao vivo e em `message.body` no histórico.
fn message_body(m: &serde_json::Value) -> Option<&str> {
    m["body"].as_str().or_else(|| m["message"]["body"].as_str())
}

/// O evento traz a mensagem em algum nível do JSON: acha o objeto com remetente e corpo.
fn find_message(v: &serde_json::Value) -> Option<&serde_json::Value> {
    if v.get("senderId").is_some() && message_body(v).is_some() {
        return Some(v);
    }
    match v {
        serde_json::Value::Object(map) => map.values().find_map(find_message),
        serde_json::Value::Array(items) => items.iter().find_map(find_message),
        _ => None,
    }
}

/// O corpo é um JSON assinado em base64; o texto fica no campo `msg`.
fn decode_body(body: &str) -> Option<String> {
    let raw = B64.decode(body).ok()?;
    let text = String::from_utf8_lossy(&raw).replace('\0', "");
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json["msg"].as_str().map(str::to_string)
}

// ---------- Envio e histórico ----------

#[derive(Serialize, Deserialize)]
struct SavedKey {
    account_id: String,
    secret: String,
    jwt: String,
    registered_at: u64,
}

/// Chave de assinatura das mensagens, registrada uma vez e guardada em disco.
struct Chat {
    session: Session,
    key: Option<(SigningKey, String)>,
}

impl Chat {
    fn new(session: Session) -> Self {
        Self { session, key: None }
    }

    fn send_or_report(&mut self, to: &str, body: &str, on_event: &impl Fn(Event)) {
        if let Err(error) = self.send(to, body) {
            on_event(Event::SendFailed { to: to.to_string(), error });
        }
    }

    fn send(&mut self, to: &str, text: &str) -> Result<(), String> {
        let (key, jwt) = self.key()?;
        let me = self.session.account_id.clone();
        let mid = uuid();
        let group = to.strip_prefix("g:");
        let mut signed = serde_json::json!({
            "mid": mid, "sid": me, "msg": text, "tst": now_millis(),
            "seq": 1, "rec": false, "mts": [], "cty": "Persistent",
        });
        // Em grupo, a assinatura também cobre a conversa (`rid`), como na página oficial.
        if let Some(id) = group {
            signed["rid"] = id.into();
        }
        let payload = B64.encode(signed.to_string());
        let signature = key.sign(format!("{payload}\0").as_bytes());
        let mut body = serde_json::json!({
            "message": { "body": payload },
            "metadata": { "Sig": B64.encode(signature.to_bytes()), "Pub": jwt, "TmV": "2" },
        });
        let url = match group {
            Some(id) => {
                let members = group_members(&self.session, id).unwrap_or_default();
                body["allowedRecipients"] = members.into_iter().filter(|m| *m != me).collect::<Vec<_>>().into();
                body["prohibitedRecipients"] = serde_json::json!([]);
                format!("{CHAT}/conversations/{id}/messages?fromAccountId={me}&sourceMsgId={mid}")
            }
            None => format!("{CHAT}/dm/{me}/{to}?sourceMsgId={mid}"),
        };
        client()
            .post(url)
            .bearer_auth(&self.session.access_token)
            .header("X-Epic-Agent", "epic-social")
            .json(&body)
            .send()
            .and_then(|r| r.error_for_status())
            .map(|_| ())
            .map_err(|e| format!("a mensagem não foi enviada: {e}"))
    }

    fn key(&mut self) -> Result<(SigningKey, String), String> {
        if let Some(k) = &self.key {
            return Ok(k.clone());
        }
        let path = crate::epic::data_dir().join("chat-key.json");
        let saved: Option<SavedKey> = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok());
        let fresh = |k: &SavedKey| k.account_id == self.session.account_id && now_secs().saturating_sub(k.registered_at) < KEY_LIFETIME;
        let key = match saved.filter(fresh).and_then(|k| Some((signing_key(&k.secret)?, k.jwt))) {
            Some(k) => k,
            None => {
                let key = SigningKey::generate(&mut OsRng);
                let jwt = register_key(&self.session, &key)?;
                let saved = SavedKey {
                    account_id: self.session.account_id.clone(),
                    secret: B64.encode(key.to_bytes()),
                    jwt: jwt.clone(),
                    registered_at: now_secs(),
                };
                let _ = std::fs::write(&path, serde_json::to_string(&saved).unwrap_or_default());
                (key, jwt)
            }
        };
        self.key = Some(key.clone());
        Ok(key)
    }
}

fn signing_key(secret: &str) -> Option<SigningKey> {
    let bytes: [u8; 32] = B64.decode(secret).ok()?.try_into().ok()?;
    Some(SigningKey::from_bytes(&bytes))
}

fn register_key(s: &Session, key: &SigningKey) -> Result<String, String> {
    // O campo diz "rsa", mas a chave é Ed25519: é o que a página oficial envia.
    let body = serde_json::json!({ "algorithm": "rsa", "key": B64.encode(key.verifying_key().to_bytes()) });
    let resp: serde_json::Value = client()
        .post(PUBLIC_KEYS)
        .bearer_auth(&s.access_token)
        .json(&body)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui registrar a chave do chat: {e}"))?;
    resp["jwt"].as_str().map(str::to_string).ok_or_else(|| "o serviço de chaves não devolveu o certificado".into())
}

/// Conversa em grupo do chat da Epic.
#[derive(Clone, Debug)]
pub struct Group {
    pub id: String,
    pub title: String,
    pub members: Vec<String>,
}

fn chat_get(s: &Session, url: String) -> Result<serde_json::Value, String> {
    client()
        .get(url)
        .bearer_auth(&s.access_token)
        .header("X-Epic-Agent", "epic-social")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| e.to_string())
}

/// Grupos de que a conta participa.
pub fn fetch_groups(s: &Session) -> Result<Vec<Group>, String> {
    let v = chat_get(s, format!("{CHAT}/users/{}/conversations?sortBy=lastActivity", s.account_id))
        .map_err(|e| format!("não consegui carregar os grupos: {e}"))?;
    Ok(v["conversations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == "group")
        .filter_map(|c| {
            Some(Group {
                id: c["conversationId"].as_str()?.to_string(),
                title: c["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Grupo").to_string(),
                members: c["members"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)).collect(),
            })
        })
        .collect())
}

fn group_members(s: &Session, id: &str) -> Result<Vec<String>, String> {
    let v = chat_get(s, format!("{CHAT}/conversations/{id}/members?accountId={}", s.account_id))?;
    let list = v["members"].as_array().or_else(|| v.as_array()).cloned().unwrap_or_default();
    Ok(list
        .iter()
        .filter_map(|m| m.as_str().map(str::to_string).or_else(|| m["accountId"].as_str().map(str::to_string)))
        .collect())
}

/// Cria um grupo com os amigos escolhidos (eles recebem o convite).
pub fn create_group(s: &Session, title: &str, members: &[String]) -> Result<(), String> {
    // Quem cria precisa estar na lista de membros (exigência do serviço de chat).
    let mut all: Vec<&str> = vec![s.account_id.as_str()];
    all.extend(members.iter().map(String::as_str).filter(|m| *m != s.account_id));
    let body = serde_json::json!({ "title": title, "members": all, "type": "group" });
    let resp = client()
        .post(format!("{CHAT}/conversations?invite=true"))
        .bearer_auth(&s.access_token)
        .header("X-Epic-Agent", "epic-social")
        .json(&body)
        .send()
        .map_err(|e| format!("não consegui criar o grupo: {e}"))?;
    if resp.status().is_success() {
        return Ok(());
    }
    let status = resp.status();
    Err(format!("não consegui criar o grupo ({status}): {}", resp.text().unwrap_or_default().chars().take(300).collect::<String>()))
}

/// Mensagens de uma conversa, da mais antiga para a mais recente: (minha?, quem, texto).
fn conversation_messages(s: &Session, id: &str) -> Result<Vec<(bool, String, String)>, String> {
    let me = &s.account_id;
    let page = chat_get(s, format!("{CHAT}/conversations/{id}/messages?requestingAccountId={me}"))
        .map_err(|e| format!("não consegui carregar as mensagens: {e}"))?;
    let mut messages: Vec<(String, bool, String, String)> = page["page"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let text = decode_body(message_body(m)?)?;
            let at = m["createdAt"].as_str().unwrap_or_default().to_string();
            let sender = m["senderId"].as_str().unwrap_or_default().to_string();
            Some((at, sender == *me, sender, text))
        })
        .collect();
    messages.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(messages.into_iter().map(|(_, mine, who, text)| (mine, who, text)).collect())
}

/// Histórico de uma conversa em grupo (`id` sem o prefixo `g:`).
pub fn fetch_group_history(s: &Session, id: &str) -> Result<Vec<(bool, String, String)>, String> {
    conversation_messages(s, id)
}

/// Conversa com um amigo, da mais antiga para a mais recente: (minha?, texto).
pub fn fetch_history(s: &Session, friend: &str) -> Result<Vec<(bool, String)>, String> {
    let get = |url: String| {
        client()
            .get(url)
            .bearer_auth(&s.access_token)
            .header("X-Epic-Agent", "epic-social")
            .send()
            .map_err(|e| e.to_string())
    };
    let me = &s.account_id;
    let resp = get(format!("{CHAT}/users/{me}/conversations/dm/{friend}?includeLastMessage=true"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let conv: serde_json::Value = resp.error_for_status().and_then(|r| r.json()).map_err(|e| format!("não consegui abrir a conversa: {e}"))?;
    let Some(id) = conv["conversationId"].as_str() else { return Ok(Vec::new()) };
    let page: serde_json::Value = get(format!("{CHAT}/conversations/{id}/messages?requestingAccountId={me}"))?
        .error_for_status()
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui carregar as mensagens: {e}"))?;
    let mut messages: Vec<(String, bool, String)> = page["page"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let text = decode_body(message_body(m)?)?;
            let at = m["createdAt"].as_str().unwrap_or_default().to_string();
            Some((at, m["senderId"].as_str() == Some(me.as_str()), text))
        })
        .collect();
    messages.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(messages.into_iter().map(|(_, mine, text)| (mine, text)).collect())
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn uuid() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stomp_frames_roundtrip() {
        let f = stomp_frame("SUBSCRIBE", &[("id", "0"), ("destination", "launcher")]);
        assert_eq!(f, "SUBSCRIBE\nid:0\ndestination:launcher\n\n\0");
        assert_eq!(parse_stomp("\n"), None);
        let (cmd, body) = parse_stomp("MESSAGE\ndestination:launcher\n\n{\"a\":1}\0").unwrap();
        assert_eq!((cmd.as_str(), body.as_str()), ("MESSAGE", "{\"a\":1}"));
    }

    #[test]
    fn parses_presence_updates() {
        let online = serde_json::json!({"type":"presence.v1.UPDATE","payload":{"accountId":"abc","status":"online","perNs":[{"status":"online","ns":"_","conns":[]}]}});
        let playing = serde_json::json!({"payload":{"accountId":"abc","status":"online","perNs":[{"activity":{"value":"Jogando Fortnite"}}]}});
        let away = serde_json::json!({"payload":{"accountId":"abc","status":"away","perNs":[{}]}});
        let gone = serde_json::json!({"payload":{"accountId":"abc","status":"offline","perNs":[]}});
        let show = |j: &serde_json::Value| match parse_event("presence.v1.UPDATE", j, "me") {
            Some(Event::Presence { presence, .. }) => presence.show,
            _ => panic!("sem presença"),
        };
        assert_eq!(show(&online), Show::Online);
        assert_eq!(show(&playing), Show::Playing);
        assert_eq!(show(&away), Show::Away);
        assert_eq!(show(&gone), Show::Offline);
    }

    #[test]
    fn decodes_new_message_anywhere_in_payload() {
        // Mesmo formato do corpo visto na API: JSON em base64 com o texto em `msg`.
        let body = B64.encode(r#"{"mid":"x","sid":"abc","msg":"saeae","tst":1,"seq":1,"rec":false,"mts":[],"cty":"Persistent"}"#);
        let event = serde_json::json!({"type":"social.chat.v1.NEW_MESSAGE","payload":{"conversation":{"type":"dm"},"message":{"senderId":"abc","message":{"body":body}}}});
        assert!(matches!(parse_event("social.chat.v1.NEW_MESSAGE", &event, "me"), Some(Event::Message { from, body, .. }) if from == "abc" && body == "saeae"));
        assert!(parse_event("social.chat.v1.NEW_MESSAGE", &event, "abc").is_none());
        // Formato real do evento ao vivo (capturado do servidor): corpo direto em `message.body`.
        let live = serde_json::json!({"type":"social.chat.v1.NEW_MESSAGE","payload":{"conversation":{"conversationId":"c","type":"dm"},"message":{"body":body,"senderId":"abc","msgId":"m","metadata":{}},"namespace":"_"}});
        assert!(matches!(parse_event("social.chat.v1.NEW_MESSAGE", &live, "me"), Some(Event::Message { from, body, .. }) if from == "abc" && body == "saeae"));
        assert!(matches!(parse_event("friends.v1.FRIENDSHIP_REQUEST", &event, "me"), Some(Event::FriendsChanged)));
    }

    #[test]
    fn signature_verifies_like_the_overlay() {
        use ed25519_dalek::Verifier;
        let key = SigningKey::generate(&mut OsRng);
        let payload = B64.encode("{}");
        let sig = key.sign(format!("{payload}\0").as_bytes());
        assert!(key.verifying_key().verify(format!("{payload}\0").as_bytes(), &sig).is_ok());
        assert_eq!(uuid().len(), 36);
    }

    /// Conecta de verdade com a sessão salva: `cargo test live_ -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_connects_and_lists_friends() {
        let raw = std::fs::read_to_string(crate::epic::data_dir().join("session.json")).expect("sem sessão salva");
        let s: Session = serde_json::from_str(&raw).unwrap();
        let list = fetch_friends(&s).expect("lista de amigos");
        println!("amigos: {}, pedidos: {}", list.friends.len(), list.incoming.len());
        let (tx, rx) = channel();
        let cmd = start(s, move |e| {
            let _ = tx.send(match e {
                Event::Connected => "conectado".to_string(),
                Event::Disconnected(r) => format!("desconectado: {r}"),
                Event::AuthFailed => "auth falhou".into(),
                Event::Presence { presence, .. } => format!("presença: {:?} {}", presence.show, presence.activity),
                Event::Message { .. } => "mensagem".into(),
                Event::FriendsChanged => "amigos mudaram".into(),
                Event::SendFailed { error, .. } => format!("envio falhou: {error}"),
            });
        });
        let first = rx.recv_timeout(Duration::from_secs(20)).expect("sem resposta");
        println!("{first}");
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(5)) {
            println!("{e}");
        }
        let _ = cmd.send(Cmd::Stop);
        assert_eq!(first, "conectado");
    }

    /// Social de verdade (autorizado pelo usuário): convite para o copaia, grupo de teste
    /// com ele e mensagem no grupo, conferidos pela API. `cargo test live_social -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_social_invite_and_group() {
        let s = crate::epic::resume().and_then(|r| r.ok()).expect("sem sessão");
        let friends = fetch_friends(&s).expect("amigos");
        let copaia = friends.friends.iter().find(|f| f.name.eq_ignore_ascii_case("copaia")).expect("copaia na lista");
        let mut chat = Chat::new(s.clone());
        // O convite já foi testado (está no histórico da conversa); não manda de novo.
        let invite = "🎮 Bora jogar Among Us? (lightning-invite:963137e4c29d4c79a81323b8fab03a40) [teste do Lightning]";
        let dm = fetch_history(&s, &copaia.id).expect("histórico");
        assert!(dm.iter().any(|(mine, t)| *mine && t == invite), "o convite deveria estar no histórico");
        println!("convite está no histórico da conversa com {}", copaia.name);

        create_group(&s, "Lightning teste", &[copaia.id.clone()]).expect("criar grupo");
        let groups = fetch_groups(&s).expect("grupos");
        let group = groups.iter().find(|g| g.title == "Lightning teste").expect("grupo criado");
        println!("grupo criado: {} membros {:?}", group.title, group.members.len());
        let text = "Grupo de teste do Lightning 👋";
        chat.send(&format!("g:{}", group.id), text).expect("mensagem no grupo");
        let msgs = fetch_group_history(&s, &group.id).expect("histórico do grupo");
        assert!(msgs.iter().any(|(mine, _, t)| *mine && t == text), "a mensagem deveria estar no grupo");
        println!("mensagem do grupo no servidor ({} mensagens)", msgs.len());
    }
}
