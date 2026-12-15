//! Ícone na bandeja do sistema (perto do relógio), com menu, e "iniciar com o Windows".

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// O que o usuário pediu pela bandeja.
pub enum TrayAction {
    Show,
    Library,
    Store,
    Downloads,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    show: MenuId,
    library: MenuId,
    store: MenuId,
    downloads: MenuId,
    quit: MenuId,
}

fn icon() -> Option<tray_icon::Icon> {
    let img = image::load_from_memory(include_bytes!("../../assets/icon.png")).ok()?.thumbnail(64, 64).to_rgba8();
    let (w, h) = img.dimensions();
    tray_icon::Icon::from_rgba(img.into_raw(), w, h).ok()
}

impl Tray {
    pub fn create() -> Option<Self> {
        let show = MenuItem::new("Abrir o Lightning", true, None);
        let library = MenuItem::new("Biblioteca", true, None);
        let store = MenuItem::new("Loja", true, None);
        let downloads = MenuItem::new("Downloads", true, None);
        let quit = MenuItem::new("Sair", true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &PredefinedMenuItem::separator(), &library, &store, &downloads, &PredefinedMenuItem::separator(), &quit])
            .ok()?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Lightning")
            .with_icon(icon()?)
            .build()
            .ok()?;
        Some(Self {
            _icon: icon,
            show: show.id().clone(),
            library: library.id().clone(),
            store: store.id().clone(),
            downloads: downloads.id().clone(),
            quit: quit.id().clone(),
        })
    }

    /// Lê os cliques acumulados desde o último ciclo.
    pub fn poll(&self) -> Vec<TrayAction> {
        let mut out = Vec::new();
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            // Clique esquerdo no ícone abre a janela; o direito abre o menu (o sistema cuida).
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                out.push(TrayAction::Show);
            }
        }
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            let id = e.id();
            out.push(if *id == self.show {
                TrayAction::Show
            } else if *id == self.library {
                TrayAction::Library
            } else if *id == self.store {
                TrayAction::Store
            } else if *id == self.downloads {
                TrayAction::Downloads
            } else if *id == self.quit {
                TrayAction::Quit
            } else {
                continue;
            });
        }
        out
    }
}

/// Liga ou desliga "iniciar com o Windows" (chave Run do usuário, já minimizado na bandeja).
pub fn set_start_with_windows(on: bool) {
    use std::os::windows::process::CommandExt;
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let mut cmd = std::process::Command::new("reg");
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        let value = format!("\"{}\" --minimized", exe.display());
        cmd.args(["add", KEY, "/v", "Lightning", "/t", "REG_SZ", "/d", &value, "/f"]);
    } else {
        cmd.args(["delete", KEY, "/v", "Lightning", "/f"]);
    }
    let _ = cmd.creation_flags(0x0800_0000).status();
}
