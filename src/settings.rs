//! Preferências do usuário, salvas em `settings.json` na pasta de dados.

use crate::epic::data_dir;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct Settings {
    /// Abre sozinho o checkout dos jogos grátis da semana que ainda não estão na conta.
    pub auto_claim_free: bool,
    /// Ofertas grátis já oferecidas, para não abrir o mesmo checkout de novo.
    pub offered_free: BTreeSet<String>,
    /// Avisar quando um amigo fica online (desligado por padrão: pode incomodar).
    pub notify_friend_online: bool,
    /// Jogos grátis já avisados, para não repetir o aviso.
    pub notified_free: BTreeSet<String>,
    /// Pastas de biblioteca onde os jogos são instalados (vazio = ~/Games).
    pub library_folders: Vec<String>,
    /// Pasta padrão para novas instalações.
    pub default_library: String,
    /// Atualizações só por clique; o padrão (false) é atualizar sozinho, como na Steam.
    pub manual_updates: bool,
    /// Limite de download em KB/s (0 = sem limite).
    pub download_limit_kb: u64,
    /// Argumentos extras ao abrir cada jogo (appName -> texto).
    pub launch_args: std::collections::BTreeMap<String, String>,
    /// Fechar a janela encerra o app (o padrão é ir para a bandeja, como na Steam).
    pub quit_on_close: bool,
    pub start_with_windows: bool,
    /// Não atualizar o próprio Lightning sozinho.
    pub no_self_update: bool,
    /// Jogos favoritos e ocultos da biblioteca (appName).
    pub favorites: BTreeSet<String>,
    pub hidden: BTreeSet<String>,
    /// Ordenação da biblioteca: "az", "recent" ou "size".
    pub library_sort: String,
    /// Coleções criadas pelo usuário: nome -> jogos (appName).
    pub collections: std::collections::BTreeMap<String, BTreeSet<String>>,
    /// Lista de desejos da loja (guardada no app) e o último desconto visto de cada jogo.
    pub wishlist: Vec<WishEntry>,
    /// Ordenação e filtro da busca da loja.
    pub store_sort: String,
    pub store_on_sale: bool,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct WishEntry {
    pub id: String,
    pub namespace: String,
    pub title: String,
    pub discount: i32,
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(data_dir().join("settings.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(data_dir().join("settings.json"), json);
        }
    }
}
