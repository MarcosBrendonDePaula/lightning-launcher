#![windows_subsystem = "windows"]

mod epic;
mod install;
mod manifest;
mod ui;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    ui::run()
}
