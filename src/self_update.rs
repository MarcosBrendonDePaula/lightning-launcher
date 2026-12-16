//! Atualização do próprio Lightning pelos Releases do GitHub.
//!
//! O Windows deixa renomear um .exe em uso: o atual vira `.old`, o novo entra no lugar
//! e passa a valer na próxima vez que o app abrir. O `.old` é apagado na abertura seguinte.

use std::path::PathBuf;

const LATEST: &str = "https://api.github.com/repos/MarcosBrendonDePaula/lightning-launcher/releases/latest";
/// Link direto do Release (não passa pela API do GitHub nem pelo limite de consultas dela),
/// publicado pelo workflow com versão, notas, link do exe e a assinatura Ed25519 dele.
const LATEST_JSON: &str = "https://github.com/MarcosBrendonDePaula/lightning-launcher/releases/latest/download/latest.json";
/// Chave pública que confere a assinatura do exe (a privada fica no segredo
/// LIGHTNING_SIGNING_KEY do repositório). Atualização sem assinatura válida é descartada.
const PUBLIC_KEY: &str = "5EoqOBV88xceDW8PPOzWx2ROYRirhtIsiSBkoQ9GkZI=";
const ASSET: &str = "lightning-launcher.exe";

/// O GitHub não é serviço da Epic: aqui o app se identifica como ele mesmo.
fn client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent(concat!("Lightning/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

/// "v1.2.3" -> (1, 2, 3); partes faltando viram 0.
fn version(tag: &str) -> (u64, u64, u64) {
    let mut it = tag.trim_start_matches('v').split(['.', '-']).map(|p| p.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// Versão mais nova publicada e o link do executável, se for mais nova que esta.
pub fn check() -> Result<Option<Update>, String> {
    check_update(env!("CARGO_PKG_VERSION"))
}

/// Versão nova disponível: tag, link do exe, notas e assinatura (base64; vazia se não houver).
pub struct Update {
    pub tag: String,
    pub url: String,
    pub notes: String,
    pub signature: String,
}

/// O mesmo que `check`, comparando com uma versão qualquer (usado nos testes).
#[cfg(test)]
fn check_against(current: &str) -> Result<Option<(String, String)>, String> {
    Ok(check_update(current)?.map(|u| (u.tag, u.url)))
}

/// Lê o `latest.json` do Release; se não existir (releases antigos), cai na API do GitHub.
pub fn check_update(current: &str) -> Result<Option<Update>, String> {
    if let Ok(resp) = client().get(LATEST_JSON).send().and_then(|r| r.error_for_status()) {
        if let Ok(j) = resp.json::<serde_json::Value>() {
            let tag = j["version"].as_str().map(|v| format!("v{}", v.trim_start_matches('v'))).unwrap_or_default();
            if version(&tag) <= version(current) {
                return Ok(None);
            }
            return Ok(Some(Update {
                tag,
                url: j["url"].as_str().unwrap_or_default().to_string(),
                notes: j["notes"].as_str().unwrap_or_default().to_string(),
                signature: j["signature"].as_str().unwrap_or_default().to_string(),
            }));
        }
    }
    let release: serde_json::Value = client()
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui procurar atualizações do Lightning: {e}"))?;
    let tag = release["tag_name"].as_str().unwrap_or_default().to_string();
    if version(&tag) <= version(current) {
        return Ok(None);
    }
    let url = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"] == ASSET)
        .and_then(|a| a["browser_download_url"].as_str())
        .map(str::to_string);
    Ok(url.map(|url| Update { tag, url, notes: release["body"].as_str().unwrap_or_default().to_string(), signature: String::new() }))
}

/// Confere a assinatura Ed25519 do exe com a chave pública embutida.
fn verify_signature(bytes: &[u8], signature_b64: &str) -> Result<(), String> {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    if PUBLIC_KEY.is_empty() {
        return Ok(());
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let key: [u8; 32] = b64.decode(PUBLIC_KEY).ok().and_then(|k| k.try_into().ok()).ok_or("chave pública inválida")?;
    let sig: [u8; 64] = b64.decode(signature_b64.trim()).ok().and_then(|s| s.try_into().ok()).ok_or("a atualização não veio assinada")?;
    VerifyingKey::from_bytes(&key)
        .map_err(|_| "chave pública inválida".to_string())?
        .verify(bytes, &Signature::from_bytes(&sig))
        .map_err(|_| "a assinatura da atualização não confere; ela foi descartada".to_string())
}

/// Baixa e põe a versão nova no lugar do executável atual (vale ao reabrir).
pub fn install(update: &Update) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bytes = fetch_exe(&update.url)?;
    verify_signature(&bytes, &update.signature)?;
    let new = exe.with_extension("new");
    let old = exe.with_extension("old");
    std::fs::write(&new, &bytes).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("não consegui trocar o executável: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("não consegui trocar o executável: {e}"));
    }
    Ok(())
}

/// Baixa o executável e confere que parece um .exe de verdade.
fn fetch_exe(url: &str) -> Result<Vec<u8>, String> {
    let bytes = client()
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.bytes())
        .map_err(|e| format!("não consegui baixar a atualização: {e}"))?;
    if bytes.len() < 1_000_000 || &bytes[..2] != b"MZ" {
        return Err("o arquivo baixado não parece um executável válido".into());
    }
    Ok(bytes.to_vec())
}

/// Apaga o executável antigo deixado pela última atualização.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(PathBuf::from(&exe).with_extension("old"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_check() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        let b64 = base64::engine::general_purpose::STANDARD;
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let data = b"MZ conteudo do exe";
        let sig = b64.encode(key.sign(data).to_bytes());
        let pubkey = b64.encode(key.verifying_key().to_bytes());
        // Mesma lógica de verify_signature, com uma chave de teste.
        let check = |bytes: &[u8], s: &str| -> bool {
            use ed25519_dalek::{Signature, Verifier, VerifyingKey};
            let k: [u8; 32] = b64.decode(&pubkey).unwrap().try_into().unwrap();
            let s: [u8; 64] = b64.decode(s).unwrap().try_into().unwrap();
            VerifyingKey::from_bytes(&k).unwrap().verify(bytes, &Signature::from_bytes(&s)).is_ok()
        };
        assert!(check(data, &sig));
        assert!(!check(b"MZ exe adulterado", &sig));
    }

    #[test]
    fn compares_versions() {
        assert!(version("v0.2.0") > version("0.1.9"));
        assert!(version("v1.0") > version("0.9.9"));
        assert_eq!(version("v0.1.0"), version("0.1.0"));
        assert!(version("v0.1.1-beta") > version("0.1.0"));
    }

    /// Contra o GitHub de verdade: uma versão antiga vê a mais nova e baixa um .exe válido
    /// (sem trocar nada). `cargo test live_self_update -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_self_update_against_github() {
        assert!(check().expect("consulta").is_none(), "a versão atual já é a mais nova publicada");
        let (tag, url) = check_against("0.0.1").expect("consulta").expect("deveria achar versão nova");
        let bytes = fetch_exe(&url).expect("download");
        println!("mais nova: {tag}, {} bytes, cabeçalho MZ ok", bytes.len());
    }
}
