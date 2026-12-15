//! Notificações do Windows (as que aparecem no canto da tela).

use tauri_winrt_notification::Toast;

/// Identidade do app para o Windows. Sem ela, a notificação diria que veio do PowerShell.
const APP_ID: &str = "Lightning.Desktop";

/// Registra o nome do app para as notificações (só no usuário atual, sem instalador).
pub fn register() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let key = format!(r"HKCU\Software\Classes\AppUserModelId\{APP_ID}");
    let _ = std::process::Command::new("reg")
        .args(["add", &key, "/v", "DisplayName", "/t", "REG_SZ", "/d", "Lightning", "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

/// Mostra a notificação numa thread própria; `on_click` roda quando ela é clicada.
pub fn show(title: String, body: String, on_click: impl FnMut() + Send + 'static) {
    std::thread::spawn(move || {
        let mut on_click = on_click;
        let _ = Toast::new(APP_ID)
            .title(&title)
            .text1(&body)
            .on_activated(move |_| {
                on_click();
                Ok(())
            })
            .show();
    });
}
