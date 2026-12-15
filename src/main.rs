#![windows_subsystem = "windows"]

mod achievements;
mod cloud;
mod epic;
mod install;
mod manifest;
mod self_update;
mod notify;
mod settings;
mod social;
mod storefront;
mod ui;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    ui::run()
}
