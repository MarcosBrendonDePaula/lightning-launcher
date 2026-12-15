//! Login dentro do app, como no launcher oficial: a página da Epic abre num WebView
//! sobre a janela e, quando ela redireciona com o código de autorização, o código
//! é lido direto da página e o login termina sozinho.

use super::state::Msg;
use crate::epic::{data_dir, login_url};
use crate::AppWindow;
use slint::ComponentHandle;
use std::sync::mpsc::Sender;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

/// Página que a Epic abre no fim do login, com o JSON do `authorizationCode`.
const REDIRECT: &str = "https://www.epicgames.com/id/api/redirect";

#[derive(Default)]
pub struct LoginWeb {
    tx: Option<Sender<Msg>>,
    webview: Option<WebView>,
    context: Option<WebContext>,
    bounds: Option<(i32, u32, u32)>,
    /// O usuário pediu o login pela página embutida.
    pub open: bool,
}

impl LoginWeb {
    pub fn new(tx: Sender<Msg>) -> Self {
        Self { tx: Some(tx), ..Self::default() }
    }

    /// Cria, posiciona ou fecha o WebView do login a cada ciclo da interface.
    pub fn tick(&mut self, ui: &AppWindow, show: bool) -> Result<(), String> {
        if !show {
            // Destruir o navegador devolve a memória; os cookies ficam no perfil em disco.
            self.webview = None;
            self.bounds = None;
            return Ok(());
        }
        let window = ui.window();
        let scale = window.scale_factor();
        let size = window.size();
        let top = (ui.get_login_top() * scale).round() as i32;
        let bounds = (top, size.width, size.height.saturating_sub(top as u32));
        let rect = Rect {
            position: PhysicalPosition::new(0, bounds.0).into(),
            size: PhysicalSize::new(bounds.1, bounds.2).into(),
        };
        if self.webview.is_none() {
            self.webview = Some(self.create(ui, rect)?);
            self.bounds = Some(bounds);
        } else if self.bounds != Some(bounds) {
            if let Some(w) = &self.webview {
                w.set_bounds(rect).map_err(|e| e.to_string())?;
            }
            self.bounds = Some(bounds);
        }
        Ok(())
    }

    fn create(&mut self, ui: &AppWindow, rect: Rect) -> Result<WebView, String> {
        let tx = self.tx.clone();
        // A página de redirecionamento mostra o JSON; ele é lido e devolvido ao Rust.
        let on_ipc = move |req: wry::http::Request<String>| {
            let Some(tx) = &tx else { return };
            let code = serde_json::from_str::<serde_json::Value>(req.body().trim())
                .ok()
                .and_then(|v| v["authorizationCode"].as_str().map(str::to_string));
            let _ = tx.send(match code {
                Some(code) => Msg::WebLoginCode(code),
                None => Msg::Error("A Epic não devolveu o código de login; tente de novo.".into()),
            });
        };
        let context = self.context.get_or_insert_with(|| WebContext::new(Some(data_dir().join("webview"))));
        let handle = ui.window().window_handle();
        let webview = WebViewBuilder::new_with_web_context(context)
            .with_url(login_url())
            .with_bounds(rect)
            .with_background_color((14, 15, 19, 255))
            .with_ipc_handler(on_ipc)
            .with_initialization_script(&format!(
                // Roda em toda página: só age na de redirecionamento, mandando o texto dela.
                "if (location.href.startsWith('{REDIRECT}')) {{ \
                   window.addEventListener('DOMContentLoaded', () => window.ipc.postMessage(document.body.innerText)); \
                 }}"
            ))
            .build_as_child(&handle)
            .map_err(|e| format!("não consegui abrir o login: {e}"))?;
        Ok(webview)
    }
}
