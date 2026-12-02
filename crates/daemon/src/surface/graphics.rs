use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use loomterm_runtime::term::graphics::{CellBounds, CellPoint, CellSize, Layer, Shown};
use serde::{Deserialize, Serialize};

const MAX_PLACEMENTS: usize = 128;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
pub const IMAGE_PAGE_BYTES: usize = 36 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ImageRef {
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<u64>,
    pub width: u32,
    pub height: u32,
}

impl ImageRef {
    pub fn byte_len(self) -> anyhow::Result<usize> {
        let length = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .context("terminal image dimensions overflow")?;
        ensure!(
            (1..=MAX_IMAGE_BYTES).contains(&length),
            "terminal image exceeds the viewport budget"
        );
        Ok(length)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ImagePlacement {
    pub image: ImageRef,
    layer: u8,
    whole: [u32; 4],
    clip: [u32; 4],
}

impl ImagePlacement {
    pub fn geometry(self) -> anyhow::Result<(Layer, CellBounds, CellBounds)> {
        let layer = match self.layer {
            0 => Layer::Under,
            1 => Layer::Between,
            2 => Layer::Over,
            _ => anyhow::bail!("invalid terminal image layer"),
        };
        Ok((layer, bounds(self.whole)?, bounds(self.clip)?))
    }
}

fn bits(bounds: CellBounds) -> [u32; 4] {
    [
        bounds.origin.x,
        bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
    ]
    .map(f32::to_bits)
}

fn bounds(bits: [u32; 4]) -> anyhow::Result<CellBounds> {
    let values = bits.map(f32::from_bits);
    let [x, y, width, height] = values;
    ensure!(
        values.into_iter().all(f32::is_finite) && width > 0. && height > 0.,
        "invalid terminal image bounds"
    );
    Ok(CellBounds {
        origin: CellPoint { x, y },
        size: CellSize { width, height },
    })
}

pub(super) type Pixels = BTreeMap<u64, Arc<Vec<u8>>>;

pub(super) fn capture<'a>(shown: impl Iterator<Item = Shown<'a>>) -> (Vec<ImagePlacement>, Pixels) {
    let mut remaining = MAX_IMAGE_BYTES;
    let mut placements = Vec::new();
    let mut pixels = BTreeMap::new();
    for placement in shown {
        let picture = placement.picture;
        if let std::collections::btree_map::Entry::Vacant(entry) = pixels.entry(picture.version) {
            let Some(left) = remaining.checked_sub(picture.rgba.len()) else {
                continue;
            };
            remaining = left;
            entry.insert(Arc::clone(picture.rgba));
        }
        placements.push(ImagePlacement {
            image: ImageRef {
                version: picture.version,
                animation: picture.animation,
                width: picture.width,
                height: picture.height,
            },
            layer: match placement.layer {
                Layer::Under => 0,
                Layer::Between => 1,
                Layer::Over => 2,
            },
            whole: bits(placement.whole),
            clip: bits(placement.clip),
        });
        if placements.len() == MAX_PLACEMENTS {
            break;
        }
    }
    (placements, pixels)
}

pub(super) fn validate(placements: &[ImagePlacement]) -> anyhow::Result<()> {
    ensure!(
        placements.len() <= MAX_PLACEMENTS,
        "too many terminal image placements"
    );
    let mut images = BTreeMap::new();
    let mut remaining = MAX_IMAGE_BYTES;
    for placement in placements {
        placement.geometry()?;
        let image = placement.image;
        if let Some(prior) = images.insert(image.version, image) {
            ensure!(
                prior == image,
                "terminal image version has conflicting dimensions"
            );
        } else {
            remaining = remaining
                .checked_sub(image.byte_len()?)
                .context("terminal images exceed the viewport budget")?;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ImagePage {
    pub version: u64,
    pub offset: usize,
    pub data: String,
}

impl ImagePage {
    pub(super) fn encode(pixels: &Pixels, version: u64, offset: usize) -> anyhow::Result<Self> {
        let bytes = pixels
            .get(&version)
            .context("image is absent from this surface")?;
        ensure!(offset < bytes.len(), "invalid terminal image offset");
        Ok(Self {
            version,
            offset,
            data: STANDARD.encode(&bytes[offset..bytes.len().min(offset + IMAGE_PAGE_BYTES)]),
        })
    }

    pub fn decode(self, image: ImageRef, offset: usize) -> anyhow::Result<Vec<u8>> {
        ensure!(
            self.version == image.version && self.offset == offset,
            "unexpected terminal image page"
        );
        let expected = image
            .byte_len()?
            .checked_sub(offset)
            .context("invalid terminal image offset")?
            .min(IMAGE_PAGE_BYTES);
        ensure!(
            expected > 0 && self.data.len() == expected.div_ceil(3) * 4,
            "invalid encoded terminal image page length"
        );
        let bytes = STANDARD.decode(self.data)?;
        ensure!(
            bytes.len() == expected,
            "invalid terminal image page length"
        );
        Ok(bytes)
    }
}
