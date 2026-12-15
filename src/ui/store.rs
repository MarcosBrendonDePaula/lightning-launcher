//! Aba LOJA: o site da Epic num WebView2 embutido na janela.
//!
//! O navegador só é criado quando a aba abre e é destruído depois de um tempo
//! fora dela. Os processos do WebView2 fecham junto, devolvendo a memória.

use super::state::Msg;
use crate::epic::data_dir;
use std::sync::mpsc::Sender;
use crate::AppWindow;
use slint::ComponentHandle;
use std::time::{Duration, Instant};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

/// Esquema que o site usa para chamar o launcher oficial (instalar, abrir jogo).
const LAUNCHER_SCHEME: &str = "com.epicgames.launcher://";
const STORE_HOME: &str = "https://store.epicgames.com/pt-BR/";
const EXCHANGE_LOGIN: &str = "https://www.epicgames.com/id/exchange";

/// Quanto tempo fora da aba antes de liberar o navegador. Evita recarregar
/// a loja em idas e vindas rápidas.
const IDLE_UNLOAD: Duration = Duration::from_secs(60);

/// URL que entra na conta pelo código de troca e cai na página inicial da loja.
pub fn login_url(exchange_code: &str) -> String {
    format!("{EXCHANGE_LOGIN}?exchangeCode={exchange_code}&redirectUrl={}", encode(STORE_HOME))
}

fn encode(url: &str) -> String {
    url.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Extrai o `appName` de um link `com.epicgames.launcher://apps/<ns>%3A<item>%3A<app>?action=...`.
pub fn app_from_launcher_link(url: &str) -> Option<String> {
    let path = url.strip_prefix(LAUNCHER_SCHEME)?.strip_prefix("apps/")?;
    let id = path.split(['?', '/']).next()?;
    let app = id.replace("%3A", ":").replace("%3a", ":").rsplit(':').next()?.to_owned();
    (!app.is_empty()).then_some(app)
}

#[derive(Clone, Copy, PartialEq)]
struct Bounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl Bounds {
    /// Área entre a barra de cima e a barra de downloads, em pixels físicos.
    fn of(ui: &AppWindow) -> Self {
        let window = ui.window();
        let scale = window.scale_factor();
        let size = window.size();
        let top = (ui.get_store_top() * scale).round() as i32;
        let bottom = (ui.get_store_bottom() * scale).round() as u32;
        Self { x: 0, y: top, width: size.width, height: size.height.saturating_sub(top as u32 + bottom) }
    }

    fn rect(self) -> Rect {
        Rect { position: PhysicalPosition::new(self.x, self.y).into(), size: PhysicalSize::new(self.width, self.height).into() }
    }
}

#[derive(Default)]
pub struct Store {
    tx: Option<Sender<Msg>>,
    webview: Option<WebView>,
    context: Option<WebContext>,
    pending_url: Option<String>,
    bounds: Option<Bounds>,
    visible: bool,
    hidden_since: Option<Instant>,
}

impl Store {
    pub fn new(tx: Sender<Msg>) -> Self {
        Self { tx: Some(tx), ..Self::default() }
    }

    pub fn is_loaded(&self) -> bool {
        self.webview.is_some() || self.pending_url.is_some()
    }

    /// Guarda a URL para o navegador ser criado no próximo `tick`.
    pub fn load(&mut self, url: String) {
        self.pending_url = Some(url);
    }

    /// Chamado a cada ciclo da interface: cria, posiciona, esconde ou libera o navegador.
    pub fn tick(&mut self, ui: &AppWindow, open: bool) -> Result<(), String> {
        if open {
            self.show(ui)
        } else {
            self.hide_or_unload();
            Ok(())
        }
    }

    fn show(&mut self, ui: &AppWindow) -> Result<(), String> {
        self.hidden_since = None;
        if self.webview.is_none() {
            let Some(url) = self.pending_url.take() else { return Ok(()) };
            self.webview = Some(self.create(ui, &url)?);
            self.visible = true;
        }
        let Some(webview) = &self.webview else { return Ok(()) };
        let bounds = Bounds::of(ui);
        if self.bounds != Some(bounds) {
            webview.set_bounds(bounds.rect()).map_err(|e| e.to_string())?;
            self.bounds = Some(bounds);
        }
        if !self.visible {
            webview.set_visible(true).map_err(|e| e.to_string())?;
            self.visible = true;
        }
        Ok(())
    }

    fn hide_or_unload(&mut self) {
        let Some(webview) = &self.webview else { return };
        if self.visible {
            let _ = webview.set_visible(false);
            self.visible = false;
            self.hidden_since = Some(Instant::now());
        } else if self.hidden_since.is_some_and(|t| t.elapsed() >= IDLE_UNLOAD) {
            self.unload();
        }
    }

    /// Destrói o navegador. A sessão do site fica salva no disco para a próxima vez.
    pub fn unload(&mut self) {
        self.webview = None;
        self.bounds = None;
        self.visible = false;
        self.hidden_since = None;
    }

    /// Em vez de deixar o site abrir o launcher oficial, o pedido vem para nós.
    fn launcher_link_handler(&self) -> impl Fn(String) -> bool + 'static {
        let tx = self.tx.clone();
        move |url: String| {
            if !url.starts_with(LAUNCHER_SCHEME) {
                return true;
            }
            if let Some(tx) = &tx {
                let _ = tx.send(Msg::LauncherLink(url));
            }
            false
        }
    }

    fn create(&mut self, ui: &AppWindow, url: &str) -> Result<WebView, String> {
        let bounds = Bounds::of(ui);
        self.bounds = Some(bounds);
        let on_launcher_link = self.launcher_link_handler();
        let context = self.context.get_or_insert_with(|| WebContext::new(Some(data_dir().join("webview"))));
        let handle = ui.window().window_handle();
        WebViewBuilder::new_with_web_context(context)
            .with_url(url)
            .with_bounds(bounds.rect())
            .with_background_color((14, 15, 19, 255))
            .with_navigation_handler(on_launcher_link)
            .build_as_child(&handle)
            .map_err(|e| format!("não consegui abrir a loja: {e}"))
    }
}
