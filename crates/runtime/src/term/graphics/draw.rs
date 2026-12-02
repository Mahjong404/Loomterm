//! Placements as the view draws them: under, between, over text.

use std::{collections::HashMap, sync::Arc};

use super::{
    Shared,
    place::{Kind, Placement},
    store::Image,
    unicode::Run,
};

/// Where a placement draws, by its z-index, as kitty layers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// Under every cell's ground.
    Under,
    /// Over the grounds, under the text.
    Between,
    Over,
}

impl Layer {
    fn of(z: i32) -> Self {
        match z {
            z if z < i32::MIN / 2 => Self::Under,
            z if z < 0 => Self::Between,
            _ => Self::Over,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellBounds {
    pub origin: CellPoint,
    pub size: CellSize,
}

impl CellBounds {
    fn new(origin: CellPoint, size: CellSize) -> Self {
        Self { origin, size }
    }

    fn intersect(&self, other: &Self) -> Self {
        let left = self.origin.x.max(other.origin.x);
        let top = self.origin.y.max(other.origin.y);
        let right = (self.origin.x + self.size.width).min(other.origin.x + other.size.width);
        let bottom = (self.origin.y + self.size.height).min(other.origin.y + other.size.height);
        Self::new(
            point(left, top),
            size((right - left).max(0.), (bottom - top).max(0.)),
        )
    }
}

fn point(x: f32, y: f32) -> CellPoint {
    CellPoint { x, y }
}

fn size(width: f32, height: f32) -> CellSize {
    CellSize { width, height }
}

/// A CPU image frame borrowed from the terminal's image store.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub version: u64,
    pub animation: Option<u64>,
    pub width: u32,
    pub height: u32,
    pub rgba: &'a Arc<Vec<u8>>,
}

/// A placement to paint, in cells from the grid's top-left.
pub struct Shown<'a> {
    pub layer: Layer,
    pub picture: Picture<'a>,
    pub whole: CellBounds,
    pub clip: CellBounds,
}

impl Shared {
    pub fn has_placements(&self) -> bool {
        !self.screens[usize::from(self.alt)].placements.is_empty()
    }

    pub fn has_virtual_placements(&self) -> bool {
        self.screens[usize::from(self.alt)]
            .placements
            .iter()
            .any(|placement| placement.kind == Kind::Virtual)
    }

    /// Returns visible placements in paint order for the given viewport.
    pub fn shown<'a>(
        &'a self,
        runs: &[Run],
        offset: usize,
        (columns, lines): (usize, usize),
    ) -> impl Iterator<Item = Shown<'a>> + use<'a> {
        let screen = &self.screens[usize::from(self.alt)];
        let cell = self.cell;
        let grid = CellBounds::new(point(0., 0.), size(columns as f32, lines as f32));
        let mut drawn = Vec::new();
        // A virtual placement's top-left: its placeholders' least column and row.
        let mut corners: HashMap<u64, (f32, f32)> = HashMap::new();
        let mut named = HashMap::new();
        let mut virtuals = HashMap::new();
        if !runs.is_empty() {
            for kept in &screen.placements {
                if kept.id != 0 {
                    named.insert((kept.image, kept.id), kept);
                }
                if kept.kind == Kind::Virtual {
                    virtuals.entry(kept.image).or_insert(kept);
                }
            }
        }
        for run in runs {
            let target = if run.placement == 0 {
                virtuals.get(&run.image)
            } else {
                named.get(&(run.image, run.placement))
            };
            let Some(&target) = target else {
                continue;
            };
            let Some(image) = screen.store.get(target.image) else {
                continue;
            };
            let corner = corners.entry(target.serial).or_insert((f32::MAX, f32::MAX));
            *corner = (
                corner.0.min(run.column as f32),
                corner.1.min(run.row as f32),
            );
            let cells = size(run.width as f32, 1.);
            let clip = CellBounds::new(point(run.column as f32, run.row as f32), cells);
            let clip = clip.intersect(&grid);
            if clip.size.width > 0. && clip.size.height > 0. {
                drawn.push((target, image, fitted(target, image, cell, run), clip));
            }
        }
        for kept in &screen.placements {
            let (Some(image), Some((root, columns, lines))) =
                (screen.store.get(kept.image), screen.root(kept))
            else {
                continue;
            };
            let corner = match root.kind {
                _ if kept.kind == Kind::Virtual => continue,
                Kind::Grid => (root.column as f32, (root.line + offset as i32) as f32),
                Kind::Virtual => match corners.get(&root.serial) {
                    Some(&corner) => corner,
                    None => continue,
                },
                Kind::Relative { .. } => unreachable!("a root is no relative placement"),
            };
            let corner = (corner.0 + columns as f32, corner.1 + lines as f32);
            if let Some((whole, clip)) = placed(kept, image, cell, corner) {
                let clip = clip.intersect(&grid);
                if clip.size.width > 0. && clip.size.height > 0. {
                    drawn.push((kept, image, whole, clip));
                }
            }
        }
        drawn.sort_by_key(|(kept, image, ..)| {
            let z = kept.display.z;
            (Layer::of(z), z, image.id, kept.serial)
        });
        drawn.into_iter().map(|(kept, image, whole, clip)| Shown {
            layer: Layer::of(kept.display.z),
            picture: Picture {
                version: image.shown_version(),
                animation: image
                    .animation
                    .as_ref()
                    .filter(|animation| {
                        animation.count() > 1 && animation.state != super::frames::State::Stopped
                    })
                    .map(|_| image.generation),
                width: image.width,
                height: image.height,
                rgba: image.shown(),
            },
            whole,
            clip,
        })
    }

    /// Versions still in either screen's image store, including hidden images.
    pub fn image_versions(&self) -> impl Iterator<Item = u64> + '_ {
        self.screens
            .iter()
            .flat_map(|screen| screen.store.images().map(Image::shown_version))
    }
}

/// The whole image and the cells it fills, from `corner`.
fn placed(
    kept: &Placement,
    image: &Image,
    cell: (u32, u32),
    corner: (f32, f32),
) -> Option<(CellBounds, CellBounds)> {
    let (width, height) = (cell.0.max(1) as f32, cell.1.max(1) as f32);
    let [x, y, w, h] = kept.source(image);
    let (wide, tall) = kept.size(image, cell);
    if w <= 0. || h <= 0. || wide == 0 || tall == 0 {
        return None;
    }
    let (ox, oy) = kept.offset(cell);
    let corner = point(corner.0 + ox as f32 / width, corner.1 + oy as f32 / height);
    let area = size(wide as f32 / width, tall as f32 / height);
    let (kx, ky) = (area.width / w, area.height / h);
    let whole = CellBounds::new(
        point(corner.x - x * kx, corner.y - y * ky),
        size(image.width as f32 * kx, image.height as f32 * ky),
    );
    Some((whole, CellBounds::new(corner, area)))
}

/// The whole image `run` shows, fitted as Ghostty fits.
fn fitted(target: &Placement, image: &Image, cell: (u32, u32), run: &Run) -> CellBounds {
    let (width, height) = (cell.0.max(1) as f32, cell.1.max(1) as f32);
    let (w, h) = (image.width as f32, image.height as f32);
    let given = |cells: u32, length: f32, side: f32| match cells {
        0 => (length / side).ceil(),
        cells => cells as f32,
    };
    let (columns, rows) = target.display.cells;
    let (wide, tall) = (
        given(columns, w, width) * width,
        given(rows, h, height) * height,
    );
    // Whole in its cells, centred, its aspect kept.
    let scale = if w * tall > h * wide {
        wide / w
    } else {
        tall / h
    };
    let (fw, fh) = (w * scale, h * scale);
    let x = run.column as f32 - run.at.1 as f32 + (wide - fw) / 2. / width;
    let y = run.row as f32 - run.at.0 as f32 + (tall - fh) / 2. / height;
    CellBounds::new(point(x, y), size(fw / width, fh / height))
}
