//! Textos para números mostrados na tela.

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

/// Tempo decorrido em palavras, a partir de segundos.
pub fn time_ago(seconds: u64) -> String {
    match seconds {
        s if s < HOUR => "Agora há pouco".into(),
        s if s < DAY => format!("Há {} h", s / HOUR),
        s if s < 2 * DAY => "Ontem".into(),
        s => format!("Há {} dias", s / DAY),
    }
}
