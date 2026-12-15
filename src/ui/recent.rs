//! Registro de quando cada jogo foi aberto pela última vez por este launcher.
//! A Epic não informa isso, então guardamos por conta própria.

use crate::epic;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn file() -> PathBuf {
    epic::data_dir().join("last_played.json")
}

/// Momento (segundos Unix) da última sessão, por `app_name`.
#[derive(Default)]
pub struct LastPlayed(HashMap<String, u64>);

impl LastPlayed {
    pub fn load() -> Self {
        let saved = std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok());
        Self(saved.unwrap_or_default())
    }

    pub fn record(&mut self, app: &str) {
        self.0.insert(app.to_string(), now());
        if let Ok(json) = serde_json::to_string_pretty(&self.0) {
            let _ = std::fs::write(file(), json);
        }
    }

    /// Segundos desde a última sessão, se houve alguma.
    pub fn seconds_since(&self, app: &str) -> Option<u64> {
        self.0.get(app).map(|&played| now().saturating_sub(played))
    }

    /// Jogos abertos mais recentemente, do mais novo para o mais antigo.
    pub fn most_recent(&self, limit: usize) -> Vec<&str> {
        let mut entries: Vec<(&str, u64)> = self.0.iter().map(|(app, &played)| (app.as_str(), played)).collect();
        entries.sort_by_key(|&(_, played)| std::cmp::Reverse(played));
        entries.into_iter().take(limit).map(|(app, _)| app).collect()
    }
}
