#![windows_subsystem = "windows"]

mod epic;
mod install;
mod manifest;
mod notify;
mod settings;
mod social;
mod storefront;
mod ui;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    ui::run()
}
