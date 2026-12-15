//! Atualização do próprio Lightning pelos Releases do GitHub.
//!
//! O Windows deixa renomear um .exe em uso: o atual vira `.old`, o novo entra no lugar
//! e passa a valer na próxima vez que o app abrir. O `.old` é apagado na abertura seguinte.

use std::path::PathBuf;

const LATEST: &str = "https://api.github.com/repos/MarcosBrendonDePaula/lightning-launcher/releases/latest";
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
pub fn check() -> Result<Option<(String, String)>, String> {
    check_against(env!("CARGO_PKG_VERSION"))
}

/// O mesmo que `check`, comparando com uma versão qualquer (usado nos testes).
fn check_against(current: &str) -> Result<Option<(String, String)>, String> {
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
    Ok(url.map(|u| (tag, u)))
}

/// Baixa e põe a versão nova no lugar do executável atual (vale ao reabrir).
pub fn install(url: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bytes = fetch_exe(url)?;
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
