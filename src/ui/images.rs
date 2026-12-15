//! Decodificação de imagens. Tudo aqui roda fora da thread da interface.

use image::DynamicImage;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::path::Path;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Miniatura da lista lateral.
const ICON_SIZE: (u32, u32) = (48, 64);
/// Capa da grade do Início.
const COVER_SIZE: (u32, u32) = (180, 240);
const HERO_SIZE: (u32, u32) = (1600, 900);

/// Os dois tamanhos da capa de um jogo.
pub struct CoverPixels {
    pub icon: Pixels,
    pub cover: Pixels,
}

fn load(path: &Path) -> Option<DynamicImage> {
    image::load_from_memory(&std::fs::read(path).ok()?).ok()
}

fn to_pixels(img: &DynamicImage) -> Pixels {
    let rgba = img.to_rgba8();
    SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
}

pub fn decode_cover(path: &Path) -> Option<CoverPixels> {
    let cover = load(path)?.thumbnail(COVER_SIZE.0, COVER_SIZE.1);
    // A miniatura sai da capa já reduzida, que é bem mais barata de encolher.
    let icon = cover.thumbnail(ICON_SIZE.0, ICON_SIZE.1);
    Some(CoverPixels { icon: to_pixels(&icon), cover: to_pixels(&cover) })
}

pub fn decode_hero(path: &Path) -> Option<Pixels> {
    Some(to_pixels(&load(path)?.thumbnail(HERO_SIZE.0, HERO_SIZE.1)))
}

/// Imagem larga dos cards de destaque da loja.
const WIDE_SIZE: (u32, u32) = (1280, 720);

pub fn decode_wide(path: &Path) -> Option<Pixels> {
    Some(to_pixels(&load(path)?.thumbnail(WIDE_SIZE.0, WIDE_SIZE.1)))
}

/// Capa vertical da loja, no mesmo tamanho das capas da biblioteca.
pub fn decode_tall(path: &Path) -> Option<Pixels> {
    Some(to_pixels(&load(path)?.thumbnail(COVER_SIZE.0, COVER_SIZE.1)))
}
