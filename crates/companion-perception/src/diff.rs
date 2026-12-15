//! Screen change detection over tile hashes.
//!
//! A frame is reduced to a grid of 64-bit tile hashes. Each tile hash is
//! FNV-1a over the tile's pixel channels quantised to `pixel_threshold` steps,
//! so small colour noise below the threshold maps to the same value and does
//! not change the hash. Comparing two [`FrameSignature`]s is therefore cheap
//! and never requires keeping the previous frame's pixels around.
//!
//! A tile "changed" when its hash differs from the previous signature's hash:
//! a 64-bit hash can prove that at least one pixel crossed a quantisation step,
//! but it cannot measure *how many* pixels changed. Consequently
//! [`FrameDiffConfig::changed_tile_fraction`] is applied to the frame-level
//! [`DiffResult::changed_ratio`] (changed tiles / total tiles) as the minimum
//! significance for [`DiffResult::changed`]; the region list still describes
//! every changed tile. Set it to `0.0` to report any single changed tile.

use companion_protocol::{Rect, ScreenFrame};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Tunables for [`FrameDiffer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameDiffConfig {
    /// Tile edge in pixels. Partial tiles at the right/bottom edges are
    /// handled by hashing only the pixels that exist.
    pub tile_size: u32,
    /// Quantisation step per colour channel. A channel change smaller than
    /// half a step usually maps to the same quantised value; larger changes
    /// flip the tile hash.
    pub pixel_threshold: u8,
    /// Minimum changed-tile ratio for a frame to be reported as changed.
    /// See the module docs for why this is a frame-level threshold.
    pub changed_tile_fraction: f32,
    /// Upper bound on the number of regions returned by [`FrameDiffer::diff`].
    /// Excess regions are merged into one bounding box.
    pub max_regions: usize,
}

impl Default for FrameDiffConfig {
    fn default() -> Self {
        Self {
            tile_size: 32,
            pixel_threshold: 24,
            changed_tile_fraction: 0.04,
            max_regions: 16,
        }
    }
}

/// Compact, pixel-free fingerprint of one frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameSignature {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row-major tile hashes (`ceil(width/tile) * ceil(height/tile)` entries).
    pub tile_hashes: Vec<u64>,
    /// Hex SHA-256 over dimensions, screen origin, tile size and tile hashes.
    pub frame_hash: String,
}

/// Outcome of comparing a frame against the previous signature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    /// True when a previous signature existed, at least one tile changed and
    /// the changed ratio reached [`FrameDiffConfig::changed_tile_fraction`].
    pub changed: bool,
    /// Changed tiles divided by total tiles (0.0 for an empty frame).
    pub changed_ratio: f32,
    /// Number of tiles whose hash differs from the previous signature.
    pub changed_tiles: usize,
    /// Total tiles in the frame's grid.
    pub total_tiles: usize,
    /// Rectangles (screen coordinates, origin included) covering changed
    /// tiles. May be non-empty even when `changed` is false because the
    /// significance threshold was not reached.
    pub regions: Vec<Rect>,
    /// Convenience copy of `signature.frame_hash`.
    pub frame_hash: String,
    /// The signature of the frame that was diffed.
    pub signature: FrameSignature,
}

/// Count the differing bits of two 64-bit values.
pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Stateless differ; cheap to clone and share.
#[derive(Debug, Clone, Default)]
pub struct FrameDiffer {
    config: FrameDiffConfig,
}

impl FrameDiffer {
    pub fn new(config: FrameDiffConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &FrameDiffConfig {
        &self.config
    }

    fn tile_size(&self) -> u32 {
        self.config.tile_size.max(1)
    }

    /// Compute the tile hashes and frame hash for `frame`.
    pub fn signature(&self, frame: &ScreenFrame) -> FrameSignature {
        let tile_size = self.tile_size();
        let cols = frame.width.div_ceil(tile_size);
        let rows = frame.height.div_ceil(tile_size);
        let mut tile_hashes = Vec::with_capacity((cols as usize) * (rows as usize));
        for row in 0..rows {
            for col in 0..cols {
                tile_hashes.push(tile_hash(
                    frame,
                    tile_size,
                    self.config.pixel_threshold,
                    col,
                    row,
                ));
            }
        }
        let frame_hash = frame_hash(
            frame.width,
            frame.height,
            frame.origin_x,
            frame.origin_y,
            tile_size,
            &tile_hashes,
        );
        FrameSignature {
            width: frame.width,
            height: frame.height,
            tile_hashes,
            frame_hash,
        }
    }

    /// Compare `frame` against `previous` (if any).
    ///
    /// With no previous signature the frame is a baseline: `changed` is false
    /// and no regions are reported. A dimension change invalidates the grid
    /// and marks every tile changed.
    pub fn diff(&self, previous: Option<&FrameSignature>, frame: &ScreenFrame) -> DiffResult {
        let signature = self.signature(frame);
        let total_tiles = signature.tile_hashes.len();
        let mut mask = vec![false; total_tiles];
        let mut changed_tiles = 0usize;
        let comparable = previous.map(|prev| {
            prev.width == signature.width
                && prev.height == signature.height
                && prev.tile_hashes.len() == total_tiles
        });
        match previous {
            Some(prev) if comparable == Some(true) => {
                for (index, (old, new)) in prev
                    .tile_hashes
                    .iter()
                    .zip(signature.tile_hashes.iter())
                    .enumerate()
                {
                    if old != new {
                        changed_tiles += 1;
                        mask[index] = true;
                    }
                }
            }
            Some(_) => {
                // Geometry changed: the tile grid is not comparable.
                changed_tiles = total_tiles;
                mask.fill(true);
            }
            None => {}
        }
        let changed_ratio = if total_tiles == 0 {
            0.0
        } else {
            changed_tiles as f32 / total_tiles as f32
        };
        let threshold = if self.config.changed_tile_fraction.is_finite() {
            self.config.changed_tile_fraction.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let changed = previous.is_some() && changed_tiles > 0 && changed_ratio >= threshold;
        let regions = if changed_tiles == 0 {
            Vec::new()
        } else {
            let cols = frame.width.div_ceil(self.tile_size());
            let rows = frame.height.div_ceil(self.tile_size());
            self.regions(&mask, cols, rows, frame)
        };
        DiffResult {
            changed,
            changed_ratio,
            changed_tiles,
            total_tiles,
            regions,
            frame_hash: signature.frame_hash.clone(),
            signature,
        }
    }

    fn regions(&self, mask: &[bool], cols: u32, rows: u32, frame: &ScreenFrame) -> Vec<Rect> {
        #[derive(Debug, Clone, Copy)]
        struct Region {
            row_start: u32,
            row_end: u32,
            col_start: u32,
            col_end: u32,
        }
        fn overlaps(a_start: u32, a_end: u32, b_start: u32, b_end: u32) -> bool {
            a_start <= b_end && b_start <= a_end
        }
        fn merge_overlapping(mut regions: Vec<Region>) -> Vec<Region> {
            let mut merged: Vec<Region> = Vec::with_capacity(regions.len());
            for region in regions.drain(..) {
                let mut region = region;
                let mut index = 0;
                while index < merged.len() {
                    if overlaps(
                        merged[index].col_start,
                        merged[index].col_end,
                        region.col_start,
                        region.col_end,
                    ) {
                        let other = merged.remove(index);
                        region.col_start = region.col_start.min(other.col_start);
                        region.col_end = region.col_end.max(other.col_end);
                        region.row_start = region.row_start.min(other.row_start);
                        region.row_end = region.row_end.max(other.row_end);
                        index = 0;
                    } else {
                        index += 1;
                    }
                }
                merged.push(region);
            }
            merged
        }

        let mut open: Vec<Region> = Vec::new();
        let mut finished: Vec<Region> = Vec::new();
        for row in 0..rows {
            // Horizontal runs of changed tiles in this row.
            let mut runs: Vec<(u32, u32)> = Vec::new();
            let mut col = 0;
            while col < cols {
                if mask[(row * cols + col) as usize] {
                    let start = col;
                    while col + 1 < cols && mask[(row * cols + col + 1) as usize] {
                        col += 1;
                    }
                    runs.push((start, col));
                }
                col += 1;
            }
            let mut next_open: Vec<Region> = Vec::new();
            for mut region in std::mem::take(&mut open) {
                let mut touched = false;
                loop {
                    let mut merged_any = false;
                    let mut index = 0;
                    while index < runs.len() {
                        let (start, end) = runs[index];
                        if overlaps(region.col_start, region.col_end, start, end) {
                            region.col_start = region.col_start.min(start);
                            region.col_end = region.col_end.max(end);
                            runs.remove(index);
                            merged_any = true;
                            touched = true;
                        } else {
                            index += 1;
                        }
                    }
                    if !merged_any {
                        break;
                    }
                }
                if touched {
                    region.row_end = row;
                    next_open.push(region);
                } else {
                    finished.push(region);
                }
            }
            for (start, end) in runs {
                next_open.push(Region {
                    row_start: row,
                    row_end: row,
                    col_start: start,
                    col_end: end,
                });
            }
            open = merge_overlapping(next_open);
        }
        finished.extend(open);
        finished.sort_by_key(|region| (region.row_start, region.col_start));

        let tile_size = self.tile_size();
        let mut rects: Vec<Rect> = finished
            .iter()
            .map(|region| {
                let x0 = region.col_start * tile_size;
                let y0 = region.row_start * tile_size;
                let x1 = ((region.col_end + 1) * tile_size).min(frame.width);
                let y1 = ((region.row_end + 1) * tile_size).min(frame.height);
                Rect::new(
                    frame.origin_x + x0 as i32,
                    frame.origin_y + y0 as i32,
                    x1.saturating_sub(x0) as i32,
                    y1.saturating_sub(y0) as i32,
                )
            })
            .collect();

        let cap = self.config.max_regions;
        if rects.len() > cap {
            if cap == 0 {
                rects.clear();
            } else {
                let rest = rects.split_off(cap - 1);
                let x0 = rest.iter().map(|r| r.x).min().unwrap_or(0);
                let y0 = rest.iter().map(|r| r.y).min().unwrap_or(0);
                let x1 = rest.iter().map(|r| r.x + r.width).max().unwrap_or(x0);
                let y1 = rest.iter().map(|r| r.y + r.height).max().unwrap_or(y0);
                rects.push(Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0)));
            }
        }
        rects
    }
}

fn tile_hash(frame: &ScreenFrame, tile_size: u32, pixel_threshold: u8, col: u32, row: u32) -> u64 {
    let step = u32::from(pixel_threshold);
    let x0 = col * tile_size;
    let y0 = row * tile_size;
    let x1 = ((col + 1) * tile_size).min(frame.width);
    let y1 = ((row + 1) * tile_size).min(frame.height);
    let mut hash = FNV_OFFSET_BASIS;
    // Mix the tile extent in so partial edge tiles cannot collide with full
    // tiles that happen to contain the same pixels.
    for value in [x1 - x0, y1 - y0] {
        hash ^= u64::from(value);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).unwrap_or([0, 0, 0, 0]);
            for channel in pixel {
                let quantised = quantize(channel, step);
                hash ^= u64::from(quantised);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
        }
    }
    hash
}

fn quantize(channel: u8, step: u32) -> u8 {
    if step <= 1 {
        return channel;
    }
    (((u32::from(channel) + step / 2) / step) * step).min(255) as u8
}

fn frame_hash(
    width: u32,
    height: u32,
    origin_x: i32,
    origin_y: i32,
    tile_size: u32,
    tile_hashes: &[u64],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(width.to_le_bytes());
    hasher.update(height.to_le_bytes());
    hasher.update(origin_x.to_le_bytes());
    hasher.update(origin_y.to_le_bytes());
    hasher.update(tile_size.to_le_bytes());
    hasher.update((tile_hashes.len() as u64).to_le_bytes());
    for hash in tile_hashes {
        hasher.update(hash.to_le_bytes());
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support;

    fn differ() -> FrameDiffer {
        FrameDiffer::new(FrameDiffConfig::default())
    }

    #[test]
    fn identical_frames_are_unchanged() {
        let d = differ();
        let f = test_support::frame(128, 96);
        let prev = d.signature(&f);
        let result = d.diff(Some(&prev), &f);
        assert!(!result.changed);
        assert_eq!(result.changed_tiles, 0);
        assert_eq!(result.changed_ratio, 0.0);
        assert!(result.regions.is_empty());
        assert_eq!(result.total_tiles, 4 * 3);
    }

    #[test]
    fn first_frame_is_a_baseline() {
        let d = differ();
        let f = test_support::frame(64, 64);
        let result = d.diff(None, &f);
        assert!(!result.changed);
        assert_eq!(result.changed_ratio, 0.0);
        assert!(result.regions.is_empty());
        assert_eq!(result.frame_hash, d.signature(&f).frame_hash);
    }

    #[test]
    fn block_change_reports_region_containing_the_block() {
        let d = differ();
        let before = test_support::frame(128, 96);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 40, 30, 40, 40, 200);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(result.changed);
        assert!(result.changed_tiles > 0);
        assert!(result.changed_ratio > 0.0 && result.changed_ratio < 1.0);
        assert!(
            result.regions.iter().any(|region| region.contains(60, 50)),
            "regions: {:?}",
            result.regions
        );
        assert!(
            !result.regions.iter().any(|region| region.contains(120, 90)),
            "regions: {:?}",
            result.regions
        );
        for region in &result.regions {
            assert!(region.x >= 0 && region.y >= 0);
            assert!(region.x + region.width <= 128);
            assert!(region.y + region.height <= 96);
        }
    }

    #[test]
    fn noise_below_threshold_does_not_change_the_hash() {
        let d = differ();
        let before = test_support::frame(128, 96);
        let mut after = before.clone();
        test_support::apply_noise(&mut after, 5);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(!result.changed);
        assert_eq!(result.changed_tiles, 0);
        assert_eq!(result.changed_ratio, 0.0);
        assert_eq!(
            d.signature(&before).tile_hashes,
            d.signature(&after).tile_hashes
        );
    }

    #[test]
    fn large_change_reports_full_ratio() {
        let d = differ();
        let before = test_support::frame(128, 96);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 0, 0, 128, 96, 220);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(result.changed);
        assert_eq!(result.changed_tiles, result.total_tiles);
        assert!((result.changed_ratio - 1.0).abs() < f32::EPSILON);
        assert_eq!(result.regions.len(), 1);
        assert_eq!(result.regions[0], Rect::new(0, 0, 128, 96));
    }

    #[test]
    fn handles_frames_that_are_not_multiples_of_the_tile_size() {
        let d = differ();
        let before = test_support::frame(100, 70);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 90, 60, 10, 10, 200);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(result.changed);
        assert_eq!(result.total_tiles, 4 * 3);
        let region = result.regions.first().expect("region");
        assert!(region.contains(95, 65), "region: {region:?}");
        assert!(region.x + region.width <= 100);
        assert!(region.y + region.height <= 70);
        assert!(region.width > 0 && region.height > 0);
    }

    #[test]
    fn regions_are_offset_by_the_frame_origin() {
        let d = differ();
        let before = test_support::with_origin(test_support::frame(128, 96), 10, 20);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 40, 30, 40, 40, 200);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(result.changed);
        let region = result.regions.first().expect("region");
        assert!(region.x >= 10 && region.y >= 20);
        assert!(region.contains(10 + 60, 20 + 50), "region: {region:?}");
        assert!(region.x + region.width <= 10 + 128);
        assert!(region.y + region.height <= 20 + 96);
    }

    #[test]
    fn signatures_are_deterministic() {
        let d = differ();
        let f = test_support::frame(128, 96);
        let a = d.signature(&f);
        let b = d.signature(&f);
        assert_eq!(a, b);
        assert_eq!(a.frame_hash.len(), 64);
        let mut g = f.clone();
        test_support::draw_block(&mut g, 0, 0, 8, 8, 200);
        assert_ne!(a.frame_hash, d.signature(&g).frame_hash);
    }

    #[test]
    fn dimension_change_marks_every_tile() {
        let d = differ();
        let before = test_support::frame(64, 64);
        let after = test_support::frame(128, 96);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert!(result.changed);
        assert_eq!(result.changed_tiles, result.total_tiles);
        assert_eq!(result.changed_ratio, 1.0);
    }

    #[test]
    fn max_regions_caps_the_output_without_changing_the_ratio() {
        let d = FrameDiffer::new(FrameDiffConfig {
            max_regions: 1,
            ..FrameDiffConfig::default()
        });
        let before = test_support::frame(128, 96);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 1, 1, 4, 4, 200);
        test_support::draw_block(&mut after, 100, 70, 4, 4, 200);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert_eq!(result.changed_tiles, 2);
        assert_eq!(result.regions.len(), 1);
        assert!((result.changed_ratio - 2.0 / 12.0).abs() < 1e-6);
    }

    #[test]
    fn significance_threshold_gates_changed_but_keeps_regions() {
        let d = FrameDiffer::new(FrameDiffConfig {
            changed_tile_fraction: 0.5,
            ..FrameDiffConfig::default()
        });
        let before = test_support::frame(128, 96);
        let mut after = before.clone();
        test_support::draw_block(&mut after, 1, 1, 4, 4, 200);
        let result = d.diff(Some(&d.signature(&before)), &after);
        assert_eq!(result.changed_tiles, 1);
        assert!(!result.changed);
        assert_eq!(result.regions.len(), 1);
    }

    #[test]
    fn hamming_distance_counts_differing_bits() {
        assert_eq!(hamming_distance(0, 0), 0);
        assert_eq!(hamming_distance(0b1011, 0b0010), 2);
        assert_eq!(hamming_distance(u64::MAX, 0), 64);
    }
}
