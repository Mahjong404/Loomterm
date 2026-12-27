//! Kitty placements are already projected to the viewport. Hold GPUI's
//! texture only while its image version is still part of this surface.
use gpui::{Bounds, ContentMask, Corners, Pixels, RenderImage, Size, Window, point, size};
use image::{Frame as ImageFrame, RgbaImage};
use loom_api::ImageRef;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Pictures(BTreeMap<u64, Arc<RenderImage>>);

fn texture(image: ImageRef, rgba: &[u8]) -> Option<RenderImage> {
    let n = (image.width as usize)
        .checked_mul(image.height as usize)?
        .checked_mul(4)?;
    if rgba.len() != n || n == 0 {
        return None;
    }
    let mut bgra = rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let bitmap = RgbaImage::from_raw(image.width, image.height, bgra)?;
    Some(RenderImage::new([ImageFrame::new(bitmap)]))
}

pub(super) struct Shown {
    placement: ImageRef,
    picture: Arc<RenderImage>,
}
impl Pictures {
    pub(super) fn sync(&mut self, frame: &crate::Frame, window: &mut Window) -> Vec<Shown> {
        let mut seen = BTreeSet::new();
        let mut shown = Vec::with_capacity(frame.grid.images.len());
        for &placement in &frame.grid.images {
            let version = placement.version;
            let picture = match self.0.entry(version) {
                std::collections::btree_map::Entry::Occupied(e) => e.get().clone(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    let Some(rgba) = frame.pixels.get(&version) else {
                        continue;
                    };
                    let Some(texture) = texture(placement, rgba) else {
                        continue;
                    };
                    e.insert(Arc::new(texture)).clone()
                }
            };
            seen.insert(version);
            shown.push(Shown { placement, picture });
        }
        self.0.retain(|version, picture| {
            if seen.contains(version) {
                return true;
            }
            let _ = window.drop_image(picture.clone());
            false
        });
        shown
    }

    pub(super) fn release(&mut self, window: &mut Window) {
        for (_, image) in std::mem::take(&mut self.0) {
            let _ = window.drop_image(image);
        }
    }
}

pub(super) fn draw(
    shown: &[Shown],
    layer: u8,
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    window: &mut Window,
) {
    let rect = |[x, y, w, h]: [f32; 4]| {
        Bounds::new(
            bounds.origin + point(cell.width * x, cell.height * y),
            size(cell.width * w, cell.height * h),
        )
    };
    for image in shown.iter().filter(|i| i.placement.layer == layer) {
        let clip = rect(image.placement.clip);
        let whole = rect(image.placement.whole);
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            let _ = window.paint_image(
                whole,
                whole,
                Corners::default(),
                image.picture.clone(),
                0,
                false,
            );
        });
    }
}
