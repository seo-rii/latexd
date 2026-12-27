//! Actor-owned decoded rasters. Tile misses for pages too large to retain
//! use a bounded Ghostscript device when the renderer supports it.
use std::{collections::BTreeMap, collections::VecDeque, sync::Arc};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use tex_render_gs::{
    PageRenderInput, RasterImage, Rect, RegionTiles, Renderer, TileImage, crop_tiles_from_full,
    padded_region_bounds,
};

use crate::{
    RENDER_SESSION_TILE_CACHE_BUDGET, RENDER_SESSION_TILE_CACHE_PAGE_BUDGET,
    RenderSessionEventKind, RenderSessionMetrics, RenderSessionTileCacheKey,
    raster_spec::RasterSpec,
};

pub(super) const FULL_PAGE_CACHE_ENTRY_BUDGET: usize = 8;
pub(super) const FULL_PAGE_CACHE_BYTE_BUDGET: usize = 64 * 1024 * 1024;
pub(super) const TILE_CACHE_BYTE_BUDGET: usize = 64 * 1024 * 1024;

impl RenderSessionTileCacheKey {
    fn same_pixels(&self, other: &Self) -> bool {
        self.rect_x == other.rect_x
            && self.rect_y == other.rect_y
            && self.rect_width == other.rect_width
            && self.rect_height == other.rect_height
            && self.raster_size == other.raster_size
            && self.bucket.zoom_bucket == other.bucket.zoom_bucket
            && match (self.local_paint, other.local_paint) {
                (Some(left), Some(right)) => left == right,
                (None, None) => self.bucket.content_hash == other.bucket.content_hash,
                _ => false,
            }
    }
}

/// One actor, one renderer mode. Keep one copy of each painted rectangle.
/// Revision and page ID identify its most recent owner for eviction, not its
/// pixels. The small bounded LRU also serves as the lookup index.
pub(super) struct SessionTileCache<'a> {
    entries: VecDeque<(RenderSessionTileCacheKey, TileImage)>,
    metrics: &'a RenderSessionMetrics,
    byte_budget: usize,
}

impl<'a> SessionTileCache<'a> {
    pub fn new(metrics: &'a RenderSessionMetrics, byte_budget: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            metrics,
            byte_budget,
        }
    }

    pub fn keys(&self) -> impl Iterator<Item = &RenderSessionTileCacheKey> {
        self.entries.iter().map(|(key, _)| key)
    }

    pub fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(_, tile)| tile.image.rgba.len())
            .sum()
    }

    pub fn forget_revision(&mut self, rev: u64) {
        self.entries.retain(|(key, _)| key.bucket.rev != rev);
    }

    pub fn get(&mut self, key: &RenderSessionTileCacheKey) -> Option<&TileImage> {
        let pos = self
            .entries
            .iter()
            .rposition(|(old, _)| old.same_pixels(key))?;
        let (old, mut tile) = self.entries.remove(pos)?;
        if old.bucket.page_id != key.bucket.page_id
            || old.bucket.content_hash != key.bucket.content_hash
        {
            // Public tile digests still describe the whole current page.
            tile.key = tex_render_gs::tile_key(
                &key.bucket.page_id,
                &key.bucket.content_hash,
                key.bucket.zoom_bucket,
                tile.key.tile_x,
                tile.key.tile_y,
            );
        }
        if old.bucket != key.bucket {
            self.make_room_on_page(key);
        }
        self.entries.push_back((key.clone(), tile));
        self.entries.back().map(|(_, tile)| tile)
    }

    pub fn insert(&mut self, key: RenderSessionTileCacheKey, tile: TileImage) {
        let bytes = tile.image.rgba.len();
        if bytes > self.byte_budget || key.bucket.content_hash.is_empty() {
            return;
        }
        self.entries.retain(|(old, _)| !old.same_pixels(&key));
        self.make_room_on_page(&key);
        let mut used = self.bytes();
        while self.entries.len() >= RENDER_SESSION_TILE_CACHE_BUDGET
            || used > self.byte_budget - bytes
        {
            used -= self.evict(0);
        }
        self.entries.push_back((key, tile));
    }

    fn make_room_on_page(&mut self, key: &RenderSessionTileCacheKey) {
        let same_page = |other: &RenderSessionTileCacheKey| {
            other.bucket.rev == key.bucket.rev && other.bucket.page_id == key.bucket.page_id
        };
        let mut owned = self
            .keys()
            .enumerate()
            .filter(|(_, other)| same_page(other));
        if let Some((oldest, _)) = owned.next()
            && owned.count() + 1 >= RENDER_SESSION_TILE_CACHE_PAGE_BUDGET
        {
            self.evict(oldest);
        }
    }

    fn evict(&mut self, index: usize) -> usize {
        let (key, tile) = self.entries.remove(index).expect("cached tile");
        self.metrics
            .tile_cache_evict_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.metrics.record_event(
            RenderSessionEventKind::EvictTileCache,
            Some(key.bucket.rev),
            Some(&key.bucket.page_id),
            Some(key.bucket.zoom_bucket as f32 / 100.0),
            None,
            None,
        );
        tile.image.rgba.len()
    }
}

/// Renderer mode is fixed for the owning actor. Tile size and source/revision
/// identity do not affect pixels in a full raster and are deliberately absent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PageRasterKey {
    paint_hash: String,
    width: u32,
    height: u32,
    zoom_bucket: u16,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct FullPageRasterMetrics {
    pub entries: usize,
    pub bytes: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub oversized_bypasses: u64,
    /// Actual backend calls, including failed calls; excludes cached crops.
    pub renderer_invocations: u64,
    /// Successful full-page and region raster pixels, including edge padding.
    pub pixels_rasterized: u64,
    /// Subset of renderer_invocations using the region backend.
    pub region_invocations: u64,
    pub region_pixels_rasterized: u64,
    /// Compared with one full raster per successful uncached region batch.
    pub region_pixels_avoided: u64,
    pub tiles_sliced: u64,
}

pub(super) struct CachedPageRenderer<R> {
    renderer: R,
    entries: BTreeMap<PageRasterKey, Arc<RasterImage>>,
    order: VecDeque<PageRasterKey>,
    entry_budget: usize,
    byte_budget: usize,
    metrics: FullPageRasterMetrics,
}

struct SparseBatch {
    groups: [Vec<Rect>; 2],
    order: Vec<usize>,
}

/// Compare just two midpoint cuts. Both cost estimates use the actual padded
/// device bounds. No sorting, recursive splitting or allocation on dense misses.
fn sparse_batch(
    page: &PageRenderInput,
    spec: RasterSpec,
    rects: &[Rect],
) -> Result<Option<SparseBatch>> {
    const MIN_SAVED_PIXELS: u64 = 1024 * 1024;
    if rects.len() < 2 {
        return Ok(None);
    }
    let area = |r: &Rect| u64::from(r.width) * u64::from(r.height);
    let scale = spec.scale();
    let Some(bounds) = padded_region_bounds(page, scale, rects)? else {
        return Ok(None);
    };
    let total = area(&bounds);
    if total <= MIN_SAVED_PIXELS {
        return Ok(None);
    }
    // Compare doubled centers, clipping even a u32::MAX edge request to
    // RasterSpec's bounded dimensions before adding the two endpoints.
    let second_half = |r: &Rect, vertical: bool| {
        if vertical {
            r.x + r.x.saturating_add(r.width).min(spec.width_px) >= 2 * bounds.x + bounds.width
        } else {
            r.y + r.y.saturating_add(r.height).min(spec.height_px) >= 2 * bounds.y + bounds.height
        }
    };
    let mut best = None;
    for vertical in [true, false] {
        let half = |side| {
            padded_region_bounds(
                page,
                scale,
                rects.iter().filter(|r| second_half(r, vertical) == side),
            )
        };
        let (Some(first), Some(second)) = (half(false)?, half(true)?) else {
            continue;
        };
        let cost = area(&first) + area(&second);
        if cost <= total / 2
            && total - cost >= MIN_SAVED_PIXELS
            && best.is_none_or(|(prior, _)| cost < prior)
        {
            best = Some((cost, vertical));
        }
    }
    let Some((_, vertical)) = best else {
        return Ok(None);
    };
    let mut groups = [Vec::new(), Vec::new()];
    let mut order = Vec::with_capacity(rects.len());
    for rect in rects {
        let group = usize::from(second_half(rect, vertical));
        groups[group].push(rect.clone());
        order.push(group);
    }
    Ok(Some(SparseBatch { groups, order }))
}

impl<R: Renderer> CachedPageRenderer<R> {
    pub fn new(renderer: R, entry_budget: usize, byte_budget: usize) -> Self {
        Self {
            renderer,
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            entry_budget,
            byte_budget,
            metrics: FullPageRasterMetrics::default(),
        }
    }

    pub fn metrics(&self) -> FullPageRasterMetrics {
        self.metrics.clone()
    }

    fn raster(&mut self, page: &PageRenderInput, spec: RasterSpec) -> Result<Arc<RasterImage>> {
        let key = PageRasterKey {
            paint_hash: page.content_hash.clone(),
            width: spec.width_px,
            height: spec.height_px,
            zoom_bucket: spec.zoom_bucket,
        };
        if let Some(image) = self.entries.get(&key).cloned() {
            self.metrics.hits += 1;
            self.order.retain(|candidate| candidate != &key);
            self.order.push_back(key);
            return Ok(image);
        }
        self.metrics.misses += 1;
        self.metrics.renderer_invocations += 1;
        let image = self.renderer.render_full_page(page, spec.scale())?;
        let pixel_count = u64::from(image.width) * u64::from(image.height);
        if pixel_count.checked_mul(4) != Some(image.rgba.len() as u64) {
            return Err(anyhow!("renderer returned an invalid RGBA page buffer"));
        }
        self.metrics.pixels_rasterized += pixel_count;
        let image = Arc::new(image);
        if image.rgba.len() > self.byte_budget || self.entry_budget == 0 {
            self.metrics.oversized_bypasses += 1;
            return Ok(image);
        }
        while self.entries.len() >= self.entry_budget
            || self.metrics.bytes > self.byte_budget - image.rgba.len()
        {
            let oldest = self.order.pop_front().expect("occupied raster cache");
            let removed = self.entries.remove(&oldest).expect("cached raster");
            self.metrics.bytes -= removed.rgba.len();
            self.metrics.evictions += 1;
        }
        self.metrics.bytes += image.rgba.len();
        self.entries.insert(key.clone(), image.clone());
        self.order.push_back(key);
        self.metrics.entries = self.entries.len();
        Ok(image)
    }

    pub fn render_full_page(&mut self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        let spec =
            RasterSpec::from_page_scale(page, scale, None).map_err(|error| anyhow!(error))?;
        Ok((*self.raster(page, spec)?).clone())
    }

    fn record_region(
        &mut self,
        result: Result<RegionTiles>,
        expected: usize,
    ) -> Result<RegionTiles> {
        self.metrics.renderer_invocations += 1;
        self.metrics.region_invocations += 1;
        let batch = result?;
        self.metrics.pixels_rasterized += batch.pixels_rasterized;
        self.metrics.region_pixels_rasterized += batch.pixels_rasterized;
        self.metrics.tiles_sliced += batch.tiles.len() as u64;
        if batch.tiles.len() != expected {
            return Err(anyhow!(
                "region returned {} tiles for {expected} rectangles",
                batch.tiles.len()
            ));
        }
        Ok(batch)
    }

    pub fn render_tiles(
        &mut self,
        page: &PageRenderInput,
        scale: f32,
        rects: &[Rect],
    ) -> Result<Vec<TileImage>> {
        if rects.is_empty() {
            return Ok(Vec::new());
        }
        let spec =
            RasterSpec::from_page_scale(page, scale, None).map_err(|error| anyhow!(error))?;
        if let Some(rect) = rects
            .iter()
            .find(|rect| rect.x >= spec.width_px || rect.y >= spec.height_px)
        {
            return Err(anyhow!(
                "tile rect {},{} is outside rendered page {}x{}",
                rect.x,
                rect.y,
                spec.width_px,
                spec.height_px
            ));
        }
        let full_pixels = u64::from(spec.width_px) * u64::from(spec.height_px);
        let bypass = self.entry_budget == 0 || full_pixels * 4 > self.byte_budget as u64;
        if bypass {
            let split = sparse_batch(page, spec, rects)?;
            let first = split.as_ref().map_or(rects, |s| s.groups[0].as_slice());
            if let Some(result) = self.renderer.render_region_tiles(page, spec.scale(), first) {
                self.metrics.misses += 1;
                let batch = self.record_region(result, first.len())?;
                let mut pixels = batch.pixels_rasterized;
                let tiles = if let Some(split) = split {
                    let second = &split.groups[1];
                    let result = self
                        .renderer
                        .render_region_tiles(page, spec.scale(), second)
                        .ok_or_else(|| anyhow!("region support lost during split batch"))?;
                    let other = self.record_region(result, second.len())?;
                    pixels += other.pixels_rasterized;
                    let mut groups = [batch.tiles.into_iter(), other.tiles.into_iter()];
                    split
                        .order
                        .into_iter()
                        .map(|index| groups[index].next().expect("validated region tile count"))
                        .collect()
                } else {
                    batch.tiles
                };
                // Credit savings only after the entire logical miss succeeds.
                self.metrics.oversized_bypasses += 1;
                self.metrics.region_pixels_avoided += full_pixels.saturating_sub(pixels);
                return Ok(tiles);
            }
        }
        let full = self.raster(page, spec)?;
        let tiles = crop_tiles_from_full(page, spec.scale(), rects, &full)?;
        self.metrics.tiles_sliced += tiles.len() as u64;
        Ok(tiles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tex_render_gs::MockRenderer;

    fn page() -> PageRenderInput {
        PageRenderInput {
            page_id: "first".into(),
            revision: 1,
            content_hash: "paint-a".into(),
            width_px: 8,
            height_px: 8,
            natural_size_pt: None,
            pdf_path: "first.pdf".into(),
        }
    }

    fn rect(x: u32) -> Rect {
        Rect {
            x,
            y: 0,
            width: 4,
            height: 4,
        }
    }

    #[test]
    fn tile_cache_rebinds_lru_ownership_and_bounds_live_bytes() {
        let metrics = crate::RenderSessionMetrics::default();
        let mut cache = SessionTileCache::new(&metrics, 2 * 4 * 4 * 4);
        let mut page = page();
        let key = |page: &PageRenderInput, x| {
            crate::render_session_tile_cache_key(page, 1.0, &rect(x), None)
        };
        let mut renderer = MockRenderer;
        let mut insert = |cache: &mut SessionTileCache, page: &PageRenderInput, rect: Rect| {
            let tile = renderer
                .render_tiles(page, 1.0, &[rect])
                .unwrap()
                .pop()
                .unwrap();
            cache.insert(
                crate::render_session_tile_cache_key(page, 1.0, &tile.rect, None),
                tile,
            );
        };
        insert(&mut cache, &page, rect(0));
        insert(&mut cache, &page, rect(4));
        page.revision += 1;
        page.page_id = "new".into();
        assert_eq!(cache.get(&key(&page, 0)).unwrap().key.page_id, "new");
        insert(&mut cache, &page, rect(2));
        assert!(cache.get(&key(&page, 4)).is_none());
        cache.forget_revision(1);
        assert_eq!(cache.keys().count(), 2);
        assert_eq!(cache.bytes(), 128);
        insert(
            &mut cache,
            &page,
            Rect {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
        );
        assert_eq!(cache.bytes(), 128);
        assert!(cache.get(&key(&page, 0)).is_some());
        cache.forget_revision(2);
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.keys().count(), 0);
    }

    #[test]
    fn distinct_tile_misses_share_raster_across_revision_and_page_identity() {
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 4096);
        let page = page();
        let first = cache.render_tiles(&page, 1.234, &[rect(0)]).unwrap();
        let mut moved_page = page.clone();
        moved_page.revision = 2;
        moved_page.page_id = "moved".into();
        moved_page.pdf_path = "second.pdf".into();
        let second = cache.render_tiles(&moved_page, 1.23, &[rect(4)]).unwrap();
        let clean = MockRenderer.render_full_page(&moved_page, 1.23).unwrap();
        assert_eq!(
            second,
            crop_tiles_from_full(&moved_page, 1.23, &[rect(4)], &clean).unwrap()
        );
        assert_eq!(first[0].key.zoom_bucket, 123);
        assert_eq!(second[0].key.page_id, "moved");
        assert_eq!(cache.metrics.renderer_invocations, 1);
        assert_eq!(cache.metrics.pixels_rasterized, 100);
        assert_eq!(cache.metrics.hits, 1);
        assert_eq!(cache.metrics.tiles_sliced, 2);
    }

    #[test]
    fn fractional_geometry_cache_keys_use_actual_raster_dimensions() {
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 4096);
        let mut page = page();
        page.natural_size_pt = Some([8.2, 8.2]);
        let first = cache.render_full_page(&page, 2.0).unwrap();
        page.natural_size_pt = Some([8.4, 8.4]);
        let second = cache.render_full_page(&page, 2.0).unwrap();
        assert_eq!((first.width, first.height), (16, 16));
        assert_eq!((second.width, second.height), (17, 17));
        assert_eq!(cache.metrics.renderer_invocations, 2);
    }

    #[test]
    fn changed_paint_geometry_or_scale_rasterizes_again() {
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 4096);
        let mut page = page();
        cache.render_tiles(&page, 1.0, &[rect(0)]).unwrap();
        page.content_hash = "paint-b".into();
        cache.render_tiles(&page, 1.0, &[rect(0)]).unwrap();
        page.width_px = 9;
        cache.render_tiles(&page, 1.0, &[rect(0)]).unwrap();
        cache.render_tiles(&page, 1.01, &[rect(0)]).unwrap();
        assert_eq!(cache.metrics.renderer_invocations, 4);
    }

    #[test]
    fn cache_evicts_by_bytes_and_entry_count_with_lru_hits() {
        for (entries, bytes) in [(2, 4096), (8, 512)] {
            let mut cache = CachedPageRenderer::new(MockRenderer, entries, bytes);
            let a = page();
            let mut b = a.clone();
            b.content_hash = "b".into();
            let mut c = a.clone();
            c.content_hash = "c".into();
            for page in [&a, &b, &a, &c, &a] {
                cache.render_tiles(page, 1.0, &[rect(0)]).unwrap();
            }
            assert_eq!(cache.metrics.entries, 2);
            assert_eq!(cache.metrics.bytes, 512);
            assert_eq!(cache.metrics.evictions, 1);
            assert_eq!(cache.metrics.renderer_invocations, 3);
            cache.render_tiles(&b, 1.0, &[rect(0)]).unwrap();
            assert_eq!(cache.metrics.renderer_invocations, 4);
        }
    }

    #[test]
    fn oversized_pages_and_disabled_caches_do_not_evict_useful_rasters() {
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 256);
        let small = page();
        cache.render_tiles(&small, 1.0, &[rect(0)]).unwrap();
        let mut large = small.clone();
        large.width_px = 9;
        cache.render_tiles(&large, 1.0, &[rect(0)]).unwrap();
        cache.render_tiles(&small, 1.0, &[rect(0)]).unwrap();
        assert_eq!(cache.metrics.entries, 1);
        assert_eq!(cache.metrics.bytes, 256);
        assert_eq!(cache.metrics.oversized_bypasses, 1);
        assert_eq!(cache.metrics.region_invocations, 0);
        assert_eq!(cache.metrics.pixels_rasterized, 64 + 72);
        assert_eq!(cache.metrics.hits, 1);
        let mut disabled = CachedPageRenderer::new(MockRenderer, 0, 4096);
        disabled.render_full_page(&small, 1.0).unwrap();
        assert_eq!(disabled.metrics.entries, 0);
    }

    #[derive(Default)]
    struct RegionProbe {
        calls: Vec<Vec<Rect>>,
        fail_second: bool,
        short_second: bool,
    }

    impl Renderer for RegionProbe {
        fn render_full_page(&mut self, _: &PageRenderInput, _: f32) -> Result<RasterImage> {
            panic!("a failed region must not retry a full render")
        }

        fn render_region_tiles(
            &mut self,
            page: &PageRenderInput,
            scale: f32,
            rects: &[Rect],
        ) -> Option<Result<tex_render_gs::RegionTiles>> {
            self.calls.push(rects.to_vec());
            if self.calls.len() == 2 && self.fail_second {
                return Some(Err(anyhow!("second device failed")));
            }
            let bounds = tex_render_gs::padded_region_bounds(page, scale, rects)
                .unwrap()
                .unwrap();
            let mut tiles = MockRenderer.render_tiles(page, scale, rects).unwrap();
            if self.calls.len() == 2 && self.short_second {
                tiles.pop();
            }
            Some(Ok(tex_render_gs::RegionTiles {
                tiles,
                pixels_rasterized: u64::from(bounds.width) * u64::from(bounds.height),
            }))
        }
    }

    #[test]
    fn sparse_misses_keep_order_and_keys_and_charge_one_logical_miss() {
        let page = PageRenderInput {
            width_px: 4096,
            height_px: 4096,
            ..page()
        };
        let near = rect(0);
        let far = Rect {
            y: 4092,
            ..rect(2044)
        };
        let middle = Rect { y: 4092, ..rect(0) };
        // A horizontal cut separates a single top tile from the bottom row.
        // Sending duplicate requests through the cache must preserve their order.
        let rects = [far.clone(), near.clone(), middle.clone(), far.clone()];
        let mut cache = CachedPageRenderer::new(RegionProbe::default(), 8, 256);
        let tiles = cache.render_tiles(&page, 1.004, &rects).unwrap();
        assert_eq!(
            cache.renderer.calls,
            [vec![near], vec![far.clone(), middle, far]]
        );
        assert_eq!(tiles.len(), rects.len());
        for (tile, rect) in tiles.iter().zip(&rects) {
            assert_eq!(&tile.rect, rect);
            assert_eq!(
                tile.key,
                tex_render_gs::tile_key("first", "paint-a", 100, rect.x / 4, rect.y / 4)
            );
        }
        let metrics = cache.metrics();
        assert_eq!((metrics.misses, metrics.oversized_bypasses), (1, 1));
        assert_eq!(
            (metrics.renderer_invocations, metrics.region_invocations),
            (2, 2)
        );
        assert_eq!(metrics.region_pixels_rasterized, 6 * 6 + 2050 * 6);
        assert_eq!(metrics.pixels_rasterized, metrics.region_pixels_rasterized);
        assert_eq!(
            metrics.region_pixels_avoided,
            4096 * 4096 - metrics.region_pixels_rasterized
        );
        assert_eq!(metrics.tiles_sliced, 4);
    }

    #[test]
    fn small_or_dense_region_misses_keep_one_device() {
        let page = PageRenderInput {
            width_px: 4096,
            height_px: 4096,
            ..page()
        };
        let mut cache = CachedPageRenderer::new(RegionProbe::default(), 8, 256);
        for rects in [
            [
                rect(0),
                Rect {
                    y: 1000,
                    ..rect(1000)
                },
            ],
            [
                Rect {
                    width: 1024,
                    height: 1024,
                    ..rect(0)
                },
                Rect {
                    width: 1024,
                    height: 1024,
                    ..rect(1024)
                },
            ],
            [
                Rect {
                    width: 1200,
                    height: 800,
                    ..rect(0)
                },
                Rect {
                    width: 1200,
                    height: 800,
                    ..rect(2800)
                },
            ],
        ] {
            cache.render_tiles(&page, 1.0, &rects).unwrap();
            assert_eq!(cache.renderer.calls.last().unwrap(), &rects);
        }
        assert_eq!(cache.metrics.region_invocations, 3);
    }

    #[test]
    fn sparse_rectangles_without_region_support_fall_back_to_one_complete_page() {
        let page = PageRenderInput {
            width_px: 1536,
            height_px: 1024,
            ..page()
        };
        let rects = [
            Rect {
                y: 1020,
                ..rect(1532)
            },
            rect(0),
        ];
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 256);
        let tiles = cache.render_tiles(&page, 1.0, &rects).unwrap();
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].rect, rects[0]);
        assert_eq!(tiles[1].rect, rects[1]);
        assert_eq!(
            (cache.metrics.renderer_invocations, cache.metrics.misses),
            (1, 1)
        );
        assert_eq!(cache.metrics.region_invocations, 0);
        assert_eq!(cache.metrics.pixels_rasterized, 1536 * 1024);
        assert_eq!(cache.metrics.region_pixels_avoided, 0);
    }

    #[test]
    fn sparse_second_region_failure_or_short_result_never_claims_savings() {
        let page = PageRenderInput {
            width_px: 4096,
            height_px: 4096,
            ..page()
        };
        let rects = [
            rect(0),
            Rect {
                y: 4092,
                ..rect(4092)
            },
        ];
        for fail_second in [true, false] {
            let probe = RegionProbe {
                fail_second,
                short_second: !fail_second,
                ..Default::default()
            };
            let mut cache = CachedPageRenderer::new(probe, 8, 256);
            assert!(cache.render_tiles(&page, 1.0, &rects).is_err());
            let metrics = cache.metrics();
            assert_eq!(
                (metrics.renderer_invocations, metrics.region_invocations),
                (2, 2)
            );
            assert_eq!((metrics.misses, metrics.oversized_bypasses), (1, 0));
            assert_eq!(
                metrics.region_pixels_rasterized,
                if fail_second { 36 } else { 72 }
            );
            assert_eq!(metrics.region_pixels_avoided, 0);
            assert_eq!(metrics.entries, 0);
        }
    }

    fn oversized_pdf() -> (tempfile::NamedTempFile, PageRenderInput, Rect) {
        use lopdf::{Document, Object, Stream, dictionary};

        let mut pdf = Document::with_version("1.7");
        let pages = pdf.new_object_id();
        let contents = pdf.add_object(Stream::new(
            dictionary! {},
            b"1 0 0 rg 64 32 64 64 re f 0 0 1 rg 128 32 64 64 re f 0 1 0 rg 960 1088 64 64 re f"
                .to_vec(),
        ));
        let page_id = pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => contents,
            "MediaBox" => vec![0.into(), 0.into(), 1024.into(), 1152.into()],
        });
        pdf.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page_id)],
            }),
        );
        let catalog = pdf.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        pdf.trailer.set("Root", catalog);
        let file = tempfile::NamedTempFile::new().unwrap();
        pdf.save(file.path()).unwrap();
        let page = PageRenderInput {
            width_px: 1024,
            height_px: 1152,
            pdf_path: file.path().display().to_string(),
            ..page()
        };
        let rect = Rect {
            x: 256,
            y: 4224,
            width: 256,
            height: 256,
        };
        (file, page, rect)
    }

    #[test]
    fn ghostscript_splits_far_apart_tiles_and_preserves_clipped_edge_pixels() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let (_file, page, red) = oversized_pdf();
        let blue = Rect {
            x: 512,
            ..red.clone()
        };
        let green = Rect {
            x: 3840,
            y: 0,
            width: u32::MAX,
            height: 256,
        };
        let mut cache = CachedPageRenderer::new(
            tex_render_gs::CliRenderer {
                program: program.display().to_string(),
            },
            FULL_PAGE_CACHE_ENTRY_BUDGET,
            FULL_PAGE_CACHE_BYTE_BUDGET,
        );
        let tiles = cache
            .render_tiles(&page, 4.004, &[red.clone(), green, blue, red])
            .unwrap();
        let colors = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 0, 0, 255],
        ];
        assert_eq!(tiles.len(), colors.len());
        for (tile, color) in tiles.iter().zip(colors) {
            assert_eq!((tile.rect.width, tile.rect.height), (256, 256));
            assert_eq!(tile.image.rgba.len(), 256 * 256 * 4);
            assert!(tile.image.rgba.chunks_exact(4).all(|pixel| pixel == color));
        }
        assert!(tiles[0] == tiles[3]);
        let metrics = cache.metrics();
        assert_eq!(metrics.region_invocations, 2);
        assert_eq!(metrics.region_pixels_rasterized, 516 * 260 + 258 * 258);
        assert_eq!(
            metrics.region_pixels_avoided,
            4096 * 4608 - (516 * 260 + 258 * 258)
        );
        assert_eq!(metrics.tiles_sliced, 4);
    }

    #[test]
    fn ghostscript_renders_only_the_requested_area_above_the_byte_budget() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let (_file, page, rect) = oversized_pdf();
        let mut cache = CachedPageRenderer::new(
            tex_render_gs::CliRenderer {
                program: program.display().to_string(),
            },
            FULL_PAGE_CACHE_ENTRY_BUDGET,
            FULL_PAGE_CACHE_BYTE_BUDGET,
        );
        let tiles = cache.render_tiles(&page, 4.004, &[rect]).unwrap();
        assert_eq!(tiles[0].key.zoom_bucket, 400);
        assert_eq!(tiles[0].image.rgba.len(), 256 * 256 * 4);
        assert!(
            tiles[0]
                .image
                .rgba
                .chunks_exact(4)
                .all(|pixel| pixel == [255, 0, 0, 255])
        );
        let metrics = cache.metrics();
        assert_eq!(metrics.renderer_invocations, 1);
        assert_eq!(metrics.region_invocations, 1);
        assert_eq!(metrics.pixels_rasterized, 260 * 260);
        assert_eq!(metrics.region_pixels_rasterized, 260 * 260);
        assert_eq!(metrics.region_pixels_avoided, 4096 * 4608 - 260 * 260);
        assert_eq!(metrics.oversized_bypasses, 1);
        assert_eq!(metrics.tiles_sliced, 1);
        assert_eq!((metrics.entries, metrics.bytes), (0, 0));
    }

    #[tokio::test]
    async fn ghostscript_actor_reuses_moved_oversized_tiles_and_renders_only_new_neighbors() {
        use crate::tests::{render_tiles_with_session, renderer_tile_test_state};

        let Ok(program) = which::which("gs") else {
            return;
        };
        let (_dir, state) = renderer_tile_test_state(crate::TileRendererConfig::GsCli {
            program: program.display().to_string(),
        });
        let (_file, mut page, red) = oversized_pdf();
        let blue = Rect {
            x: 512,
            ..red.clone()
        };
        let first = render_tiles_with_session(&state, &page, 4.0, vec![red.clone()]).await;
        page.revision += 1;
        page.page_id = "moved".into();
        let second = render_tiles_with_session(&state, &page, 4.004, vec![blue.clone(), red]).await;
        assert_eq!(first[0].image, second[1].image);
        assert_eq!(
            second[1].key,
            tex_render_gs::tile_key("moved", "paint-a", 400, 1, 16)
        );
        let [blue_tile, red_tile] = &second[..] else {
            panic!("expected two tiles")
        };
        for (tile, color) in [(blue_tile, [0, 0, 255, 255]), (red_tile, [255, 0, 0, 255])] {
            assert_eq!(tile.image.rgba.len(), 256 * 256 * 4);
            assert!(tile.image.rgba.chunks_exact(4).all(|pixel| pixel == color));
        }
        let third = render_tiles_with_session(&state, &page, 4.0, vec![blue]).await;
        assert_eq!(&third[0], blue_tile);
        let snapshot = crate::render_session_metrics_snapshot(&state).await;
        assert_eq!(snapshot.full_page_raster.entries, 0);
        assert_eq!(snapshot.full_page_raster.region_invocations, 2);
        assert_eq!(
            snapshot.full_page_raster.region_pixels_rasterized,
            2 * 260 * 260
        );
        assert_eq!(snapshot.full_page_raster.tiles_sliced, 2);
        assert_eq!(snapshot.tile_cache_bytes, 2 * 256 * 256 * 4);
    }

    #[test]
    fn failed_regions_neither_claim_savings_nor_evict_cached_rasters() {
        struct RegionFails;
        impl Renderer for RegionFails {
            fn render_full_page(
                &mut self,
                page: &PageRenderInput,
                scale: f32,
            ) -> Result<RasterImage> {
                assert_eq!(
                    scale, 1.0,
                    "oversized requests must not retry a full render"
                );
                MockRenderer.render_full_page(page, scale)
            }

            fn render_region_tiles(
                &mut self,
                _: &PageRenderInput,
                scale: f32,
                _: &[Rect],
            ) -> Option<Result<tex_render_gs::RegionTiles>> {
                assert_eq!(scale, 2.0);
                Some(Err(anyhow!("region failed")))
            }
        }
        let mut cache = CachedPageRenderer::new(RegionFails, 1, 256);
        cache.render_tiles(&page(), 1.0, &[rect(0)]).unwrap();
        assert!(cache.render_tiles(&page(), 2.0, &[rect(16)]).is_err());
        assert!(
            cache
                .render_tiles(&page(), 2.0, &[rect(0), rect(4)])
                .is_err()
        );
        cache.render_tiles(&page(), 1.0, &[rect(4)]).unwrap();
        assert_eq!(cache.metrics.renderer_invocations, 2);
        assert_eq!(cache.metrics.region_invocations, 1);
        assert_eq!(cache.metrics.pixels_rasterized, 64);
        assert_eq!(cache.metrics.region_pixels_rasterized, 0);
        assert_eq!(cache.metrics.region_pixels_avoided, 0);
        assert_eq!(cache.metrics.tiles_sliced, 2);
        assert_eq!((cache.metrics.hits, cache.metrics.misses), (1, 2));
        assert_eq!((cache.metrics.entries, cache.metrics.evictions), (1, 0));
    }

    #[test]
    fn invalid_scale_and_empty_batches_do_not_invoke_the_renderer() {
        let mut cache = CachedPageRenderer::new(MockRenderer, 8, 4096);
        assert!(cache.render_tiles(&page(), f32::NAN, &[rect(0)]).is_err());
        assert!(cache.render_tiles(&page(), 1.0, &[]).unwrap().is_empty());
        assert_eq!(cache.metrics.renderer_invocations, 0);
    }

    #[test]
    fn failed_raster_is_retried_and_never_enters_the_cache() {
        struct FailsOnce(bool);
        impl Renderer for FailsOnce {
            fn render_full_page(
                &mut self,
                page: &PageRenderInput,
                scale: f32,
            ) -> Result<RasterImage> {
                if !self.0 {
                    self.0 = true;
                    return Err(anyhow!("simulated renderer failure"));
                }
                MockRenderer.render_full_page(page, scale)
            }

            fn render_tiles(
                &mut self,
                _: &PageRenderInput,
                _: f32,
                _: &[Rect],
            ) -> Result<Vec<TileImage>> {
                unreachable!("the cache must count full-page work honestly")
            }
        }
        let mut cache = CachedPageRenderer::new(FailsOnce(false), 8, 4096);
        assert!(cache.render_tiles(&page(), 1.0, &[rect(0)]).is_err());
        assert_eq!(cache.metrics.entries, 0);
        assert_eq!(cache.metrics.pixels_rasterized, 0);
        cache.render_tiles(&page(), 1.0, &[rect(4)]).unwrap();
        assert_eq!(cache.metrics.renderer_invocations, 2);
        assert_eq!(cache.metrics.pixels_rasterized, 64);
        assert_eq!(cache.metrics.entries, 1);
    }
}
