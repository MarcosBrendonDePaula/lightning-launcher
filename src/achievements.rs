//! Conquistas da Epic (as mesmas do launcher oficial): a lista do jogo e o progresso da conta.

use crate::epic::{client, Session};
use serde_json::Value;
use std::collections::HashMap;

const BASE: &str = "https://api.epicgames.dev/epic/achievements/v1/public/achievements";

#[derive(Clone, Debug, Default)]
pub struct Achievement {
    pub title: String,
    pub description: String,
    pub xp: i32,
    pub hidden: bool,
    pub unlocked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub total: i32,
    pub unlocked: i32,
    pub xp: i32,
    pub total_xp: i32,
    pub list: Vec<Achievement>,
}

fn get(s: &Session, url: String) -> Result<Option<Value>, String> {
    let resp = client()
        .get(url)
        .bearer_auth(&s.access_token)
        .header("X-Epic-Agent", "epic-social")
        .send()
        .map_err(|e| e.to_string())?;
    // 404 = o jogo não tem conquistas da Epic (ou o jogador ainda não tem progresso).
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    resp.error_for_status().and_then(|r| r.json()).map(Some).map_err(|e| e.to_string())
}

/// Conquistas do jogo (pelo namespace) e quais a conta já desbloqueou.
/// `None` quando o jogo não tem conquistas da Epic.
pub fn fetch(s: &Session, namespace: &str) -> Result<Option<Progress>, String> {
    let Some(product) = get(s, format!("{BASE}/product/{namespace}/locale/pt-BR?includeAchievements=true"))? else {
        return Ok(None);
    };
    let player = get(s, format!("{BASE}/player/{}/game/{namespace}?includeAchievements=true", s.account_id))?.unwrap_or_default();
    Ok(Some(parse(&product, &player)))
}

fn parse(product: &Value, player: &Value) -> Progress {
    let unlocked: HashMap<&str, bool> = player["playerAchievements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let a = &p["playerAchievement"];
            let name = a["achievementName"].as_str()?;
            Some((name, a["unlocked"].as_bool().unwrap_or(true)))
        })
        .collect();
    let mut list: Vec<Achievement> = product["achievements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let a = &item["achievement"];
            let got = unlocked.get(a["name"].as_str()?).copied().unwrap_or(false);
            let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            Some(Achievement {
                title: if got { text("unlockedDisplayName") } else { text("lockedDisplayName") },
                description: if got { text("unlockedDescription") } else { text("lockedDescription") },
                xp: a["XP"].as_i64().unwrap_or(0) as i32,
                hidden: a["hidden"].as_bool().unwrap_or(false),
                unlocked: got,
            })
        })
        .collect();
    // Desbloqueadas primeiro; depois as de mais XP.
    list.sort_by_key(|a| (!a.unlocked, -a.xp));
    let num = |v: &Value| v.as_i64().unwrap_or(0) as i32;
    Progress {
        total: num(&product["totalAchievements"]).max(list.len() as i32),
        unlocked: list.iter().filter(|a| a.unlocked).count() as i32,
        xp: num(&player["totalXP"]),
        total_xp: num(&product["totalProductXP"]),
        list,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_product_and_player() {
        let product = serde_json::json!({"totalAchievements": 2, "totalProductXP": 50, "achievements": [
            {"achievement": {"name": "a1", "XP": 10, "hidden": false, "lockedDisplayName": "Trancada", "unlockedDisplayName": "Feita", "lockedDescription": "x", "unlockedDescription": "y"}},
            {"achievement": {"name": "a2", "XP": 40, "hidden": true, "lockedDisplayName": "Segredo"}}
        ]});
        let player = serde_json::json!({"totalXP": 10, "playerAchievements": [{"playerAchievement": {"achievementName": "a1", "unlocked": true}}]});
        let p = parse(&product, &player);
        assert_eq!((p.total, p.unlocked, p.xp, p.total_xp), (2, 1, 10, 50));
        assert_eq!((p.list[0].title.as_str(), p.list[0].unlocked), ("Feita", true));
        assert!(p.list[1].hidden && !p.list[1].unlocked);
    }
}
