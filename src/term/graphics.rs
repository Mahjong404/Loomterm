//! The Client's textures for the Runtime's visible image placements.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{Bounds, RenderImage, point, size};
use image::{Frame, RgbaImage};
use loomterm_runtime::term::graphics::{CellBounds, Picture, Run, Shared};

pub(super) use loomterm_runtime::term::graphics::{Layer, PLACEHOLDER, runs};

pub struct Shown {
    pub layer: Layer,
    pub picture: Arc<RenderImage>,
    pub whole: Bounds<f32>,
    pub clip: Bounds<f32>,
}

#[derive(Default)]
pub struct Pictures {
    built: HashMap<u64, Arc<RenderImage>>,
}

impl Pictures {
    pub fn shown(
        &mut self,
        shared: &Shared,
        runs: &[Run],
        offset: usize,
        size: (usize, usize),
    ) -> (Vec<Shown>, Vec<Arc<RenderImage>>) {
        let shown = shared
            .shown(runs, offset, size)
            .into_iter()
            .map(|shown| Shown {
                layer: shown.layer,
                picture: self.texture(shown.picture),
                whole: bounds(shown.whole),
                clip: bounds(shown.clip),
            })
            .collect();
        let mut stale = Vec::new();
        if !self.built.is_empty() {
            let alive: HashSet<_> = shared.image_versions().collect();
            self.built.retain(|version, picture| {
                let keep = alive.contains(version);
                if !keep {
                    stale.push(Arc::clone(picture));
                }
                keep
            });
        }
        (shown, stale)
    }

    fn texture(&mut self, image: Picture<'_>) -> Arc<RenderImage> {
        self.built
            .entry(image.version)
            .or_insert_with(|| Arc::new(texture(image)))
            .clone()
    }

    pub fn release(&mut self) -> Vec<Arc<RenderImage>> {
        self.built.drain().map(|(_, picture)| picture).collect()
    }
}

fn bounds(rect: CellBounds) -> Bounds<f32> {
    Bounds::new(
        point(rect.origin.x, rect.origin.y),
        size(rect.size.width, rect.size.height),
    )
}

/// GPUI expects BGRA pixels.
fn texture(image: Picture<'_>) -> RenderImage {
    let mut pixels = image.rgba.to_vec();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(image.width, image.height, pixels)
        .expect("an image's pixels fill its size");
    RenderImage::new([Frame::new(buffer)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::{
        index::{Column, Line, Point},
        term::Graphics as _,
    };
    use loomterm_runtime::term::graphics::Graphics;

    #[test]
    fn hiding_or_deleting_a_placement_releases_its_texture() {
        let mut graphics = Graphics::new(1, (10, 5), (8, 16));
        let at = Point::new(Line(0), Column(0));
        graphics.command(b"a=T,i=1,s=1,v=1,C=1;/////w==", at);
        let shared = graphics.shared();
        let mut pictures = Pictures::default();
        let draw =
            |pictures: &mut Pictures| pictures.shown(&shared.lock().unwrap(), &[], 0, (10, 5));
        let (first, stale) = draw(&mut pictures);
        assert!(stale.is_empty());
        assert_eq!(first[0].picture.id, draw(&mut pictures).0[0].picture.id);
        assert_eq!(pictures.release().len(), 1);
        assert!(pictures.release().is_empty());
        let (rebuilt, _) = draw(&mut pictures);
        assert_ne!(rebuilt[0].picture.id, first[0].picture.id);

        graphics.command(b"a=d,d=A", at);
        let (shown, stale) = draw(&mut pictures);
        assert!(shown.is_empty());
        assert_eq!(stale[0].id, rebuilt[0].picture.id);
        assert!(pictures.release().is_empty());
    }
}
