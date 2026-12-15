//! Pastas de biblioteca, no estilo do gerenciador de armazenamento da Steam: o usuário
//! cadastra pastas, escolhe a padrão, e cada jogo é instalado numa subpasta dela.

use super::format;
use super::state::State;
use crate::{LibraryFolder, LibraryGame};
use std::collections::HashSet;
use slint::{Model, VecModel};
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Default)]
pub struct Libraries {
    pub model: Rc<VecModel<LibraryFolder>>,
    /// Nomes curtos para o seletor da página do jogo ("D:\Jogos — 120 GB livres").
    pub choices: Rc<VecModel<slint::SharedString>>,
    /// Pasta escolhida para a próxima instalação (índice em `folders()`).
    pub target: usize,
    pub dialog_open: bool,
    pub status: String,
    /// Pasta mostrada na página Armazenamento e os jogos dela.
    pub view: usize,
    pub games: Rc<VecModel<LibraryGame>>,
    pub checked: HashSet<String>,
    /// Janela "Instalar" (escolha da pasta) aberta.
    pub install_dialog: bool,
    /// A mesma janela, no modo "Mover para outra pasta".
    pub moving: bool,
}

/// Pasta usada quando nenhuma foi cadastrada.
fn fallback() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| "C:\\".into()).join("Games")
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches('\\'))
}

/// O jogo está dentro desta pasta de biblioteca?
fn inside(game_dir: &Path, library: &Path) -> bool {
    game_dir.parent().is_some_and(|p| same(p, library))
}

/// Espaço livre e total do disco da pasta (sobe até achar algo que exista).
fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let existing = path.ancestors().find(|p| p.exists())?;
    Some((fs2::available_space(existing).ok()?, fs2::total_space(existing).ok()?))
}

impl State {
    pub fn library_folders(&self) -> Vec<PathBuf> {
        let list: Vec<PathBuf> = self.settings.library_folders.iter().map(PathBuf::from).collect();
        if list.is_empty() {
            vec![fallback()]
        } else {
            list
        }
    }

    fn default_library_index(&self) -> usize {
        let folders = self.library_folders();
        folders.iter().position(|f| same(f, Path::new(&self.settings.default_library))).unwrap_or(0)
    }

    /// Onde o jogo aberto seria instalado com a pasta escolhida no seletor.
    pub fn install_target(&self) -> Option<PathBuf> {
        let game = self.selected_game()?;
        let folders = self.library_folders();
        let base = folders.get(self.libraries.target).or_else(|| folders.first())?;
        Some(crate::install::dir_in(base, game))
    }

    /// Volta o seletor para a pasta padrão (ao abrir outro jogo).
    pub fn reset_install_target(&mut self) {
        self.libraries.target = self.default_library_index();
    }

    pub fn rebuild_libraries(&self) {
        let folders = self.library_folders();
        let default = self.default_library_index();
        // Espaço que o jogo aberto precisa, para marcar as pastas onde ele não cabe.
        let needed = if self.libraries.moving {
            self.selected_game().and_then(|g| self.installed.get(&g.app_name)).map(|i| i.size)
        } else {
            self.selected_game().and_then(|g| self.sizes.get(&g.app_name)).and_then(|s| s.as_ref().ok()).map(|(_, disk)| *disk)
        };
        let rows: Vec<LibraryFolder> = folders
            .iter()
            .enumerate()
            .map(|(i, folder)| {
                let games: Vec<_> = self.installed.values().filter(|g| inside(&g.path, folder)).collect();
                let (free, total) = disk_space(folder).unwrap_or((0, 0));
                let ours: u64 = games.iter().map(|g| g.size).sum();
                let share = |bytes: u64| if total > 0 { bytes as f32 / total as f32 } else { 0.0 };
                let drive = folder.components().next().map(|c| c.as_os_str().to_string_lossy().trim_end_matches('\\').to_string()).unwrap_or_default();
                LibraryFolder {
                    drive: format!("Disco local ({drive})").into(),
                    games_share: share(ours),
                    other_share: share(total.saturating_sub(free).saturating_sub(ours)),
                    free_text: format::size(free).into(),
                    other_text: format::size(total.saturating_sub(free).saturating_sub(ours)).into(),
                    path: folder.display().to_string().into(),
                    free: format!("{} livres de {}", format::size(free), format::size(total)).into(),
                    used: if total > 0 { 1.0 - free as f32 / total as f32 } else { 0.0 },
                    is_default: i == default,
                    games: games.len() as i32,
                    size: format::size(games.iter().map(|g| g.size).sum()).into(),
                    removable: folders.len() > 1 && games.is_empty(),
                    fits: needed.is_none_or(|n| free >= n),
                }
            })
            .collect();
        if self.libraries.model.iter().ne(rows.iter().cloned()) {
            self.libraries.model.set_vec(rows);
        }
        let choices: Vec<slint::SharedString> = folders
            .iter()
            .map(|f| {
                let free = disk_space(f).map_or(String::new(), |(free, _)| format!("  —  {} livres", format::size(free)));
                format!("{}{free}", f.display()).into()
            })
            .collect();
        if self.libraries.choices.iter().ne(choices.iter().cloned()) {
            self.libraries.choices.set_vec(choices);
        }
        self.rebuild_library_games();
    }

    /// Jogos instalados na pasta mostrada, do maior para o menor (como na Steam).
    fn rebuild_library_games(&self) {
        let folders = self.library_folders();
        let Some(folder) = folders.get(self.libraries.view).or_else(|| folders.first()) else { return };
        let mut entries: Vec<_> = self.installed.iter().filter(|(_, g)| inside(&g.path, folder)).collect();
        entries.sort_by_key(|(_, g)| std::cmp::Reverse(g.size));
        let rows: Vec<LibraryGame> = entries
            .into_iter()
            .map(|(app, g)| LibraryGame {
                id: app.clone().into(),
                title: self.game(app).map_or(app.clone(), |x| x.title.clone()).into(),
                icon: self.covers.get(app).cloned().unwrap_or_default(),
                last_played: self.last_played.seconds_since(app).map_or("Nunca jogado".into(), |s| format!("Última sessão {}", format::time_ago(s))).into(),
                size: format::size(g.size).into(),
                checked: self.libraries.checked.contains(app),
            })
            .collect();
        if self.libraries.games.iter().ne(rows.iter().cloned()) {
            self.libraries.games.set_vec(rows);
        }
    }

    pub fn view_library(&mut self, index: usize) {
        self.libraries.view = index;
        self.libraries.checked.clear();
        self.rebuild_library_games();
    }

    pub fn toggle_library_game(&mut self, app: &str) {
        if !self.libraries.checked.remove(app) {
            self.libraries.checked.insert(app.to_string());
        }
        self.rebuild_library_games();
    }

    /// Desinstala os jogos marcados (a confirmação acontece na janela).
    pub fn uninstall_checked(&mut self) {
        let apps: Vec<String> = self.libraries.checked.drain().collect();
        for app in apps {
            self.uninstall(&app);
        }
        self.rebuild_libraries();
    }

    pub fn open_library_folder(&self, index: usize) {
        if let Some(folder) = self.library_folders().get(index) {
            let _ = std::fs::create_dir_all(folder);
            let _ = open::that(folder);
        }
    }

    pub fn open_libraries(&mut self) {
        self.load_linked_accounts();
        self.load_parental();
        self.libraries.dialog_open = true;
        self.libraries.status.clear();
        self.libraries.view = self.default_library_index();
        self.libraries.checked.clear();
        self.rebuild_libraries();
    }

    pub fn close_libraries(&mut self) {
        self.libraries.dialog_open = false;
    }

    /// Abre o seletor de pastas do Windows e cadastra a escolhida.
    pub fn add_library(&mut self) {
        let Some(folder) = rfd::FileDialog::new().set_title("Escolha uma pasta para instalar jogos").pick_folder() else { return };
        let mut folders = self.library_folders();
        if folders.iter().any(|f| same(f, &folder)) {
            self.libraries.status = "Essa pasta já está na lista.".into();
            return;
        }
        // A primeira pasta cadastrada substitui a padrão implícita só se ela não tiver jogos.
        if self.settings.library_folders.is_empty() && !self.installed.values().any(|g| inside(&g.path, &fallback())) {
            folders.clear();
        }
        folders.push(folder);
        self.settings.library_folders = folders.iter().map(|f| f.display().to_string()).collect();
        if self.settings.default_library.is_empty() {
            self.settings.default_library = self.settings.library_folders[0].clone();
        }
        self.settings.save();
        self.libraries.status.clear();
        self.reset_install_target();
        self.libraries.view = self.library_folders().len() - 1;
        self.rebuild_libraries();
    }

    pub fn remove_library(&mut self, index: usize) {
        let folders = self.library_folders();
        let Some(folder) = folders.get(index) else { return };
        if folders.len() <= 1 || self.installed.values().any(|g| inside(&g.path, folder)) {
            self.libraries.status = "Só dá para remover pastas sem jogos instalados, e sempre fica pelo menos uma.".into();
            return;
        }
        let removed_default = same(folder, Path::new(&self.settings.default_library));
        let rest: Vec<String> = folders.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, f)| f.display().to_string()).collect();
        self.settings.library_folders = rest;
        if removed_default {
            self.settings.default_library = self.settings.library_folders[0].clone();
        }
        self.settings.save();
        self.reset_install_target();
        self.libraries.view = 0;
        self.rebuild_libraries();
    }

    pub fn set_default_library(&mut self, index: usize) {
        let folders = self.library_folders();
        let Some(folder) = folders.get(index) else { return };
        // Grava a lista também, caso ainda fosse só a pasta implícita.
        self.settings.library_folders = folders.iter().map(|f| f.display().to_string()).collect();
        self.settings.default_library = folder.display().to_string();
        self.settings.save();
        self.reset_install_target();
        self.rebuild_libraries();
    }

    pub fn set_install_library(&mut self, index: usize) {
        if index < self.library_folders().len() {
            self.libraries.target = index;
        }
    }

    /// Botão Instalar da página do jogo: abre a janela de escolha da pasta.
    pub fn open_install_dialog(&mut self) {
        self.reset_install_target();
        self.libraries.moving = false;
        self.libraries.install_dialog = true;
        self.rebuild_libraries();
    }

    pub fn close_install_dialog(&mut self) {
        self.libraries.install_dialog = false;
    }

    pub fn confirm_install(&mut self) {
        self.libraries.install_dialog = false;
        if self.libraries.moving {
            self.libraries.moving = false;
            let (Some(app), Some(target)) = (self.selected.clone(), self.install_target()) else { return };
            if self.installed.get(&app).is_some_and(|i| same(&i.path, &target)) {
                self.status = "O jogo já está nessa pasta.".into();
                return;
            }
            self.enqueue_move(app, target);
        } else {
            self.install_selected();
        }
    }

    /// "Mover para outra pasta…" na página do jogo: a janela Instalar no modo mover.
    pub fn open_move_dialog(&mut self) {
        self.reset_install_target();
        self.libraries.moving = true;
        self.libraries.install_dialog = true;
        self.rebuild_libraries();
    }

    /// Importa jogos que já estão no disco (instalados pelo launcher oficial): procura na
    /// pasta escolhida e no registro do launcher antigo. Nada é baixado.
    pub fn import_games(&mut self) {
        let Some(folder) = rfd::FileDialog::new().set_title("Escolha a pasta onde estão os jogos da Epic").pick_folder() else { return };
        let mut apps = crate::install::import_folder(&folder);
        apps.extend(crate::install::import_legacy_launcher());
        apps.sort();
        apps.dedup();
        self.installed = crate::install::installed();
        self.rebuild_lists();
        self.rebuild_libraries();
        let names: Vec<String> = apps.iter().map(|a| self.game(a).map_or(a.clone(), |g| g.title.clone())).collect();
        self.libraries.status = match names.len() {
            0 => "Nenhum jogo da Epic encontrado nessa pasta (procuro a pasta .egstore de cada jogo).".into(),
            1 => format!("Importado: {}", names[0]),
            n => format!("{n} jogos importados: {}", names.join(", ")),
        };
        // Jogos importados podem estar desatualizados: confere já.
        self.updates_checked = None;
    }
}
