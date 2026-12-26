use std::{
    ffi::{CString, c_char, c_int, c_void},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use libloading::Library;

#[derive(Debug, Clone, PartialEq)]
pub struct PageRenderInput {
    pub page_id: String,
    pub revision: u64,
    pub content_hash: String,
    pub width_px: u32,
    pub height_px: u32,
    /// Exact visible dimensions in PDF points, after crop, units, and rotation.
    pub natural_size_pt: Option<[f64; 2]>,
    pub pdf_path: String,
}

impl PageRenderInput {
    pub fn size_pt(&self) -> [f64; 2] {
        self.natural_size_pt
            .unwrap_or([f64::from(self.width_px), f64::from(self.height_px)])
    }

    /// Match the canonical hundredth-scale raster requested by tile URLs.
    pub fn raster_dimensions(&self, scale: f32) -> [u32; 2] {
        let scale = f64::from(bucket_for_scale(scale)) / 100.0;
        self.size_pt()
            .map(|dimension| ((dimension * scale).round() as u32).max(1))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewport {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileKey {
    pub page_id: String,
    pub zoom_bucket: u16,
    pub tile_x: u32,
    pub tile_y: u32,
    pub content_hash: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileRequest {
    pub key: TileKey,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileImage {
    pub key: TileKey,
    pub rect: Rect,
    pub image: RasterImage,
}

/// One bounding rectangle rasterized for a batch, including any edge padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionTiles {
    pub tiles: Vec<TileImage>,
    pub pixels_rasterized: u64,
}

pub trait Renderer {
    fn render_full_page(&mut self, page: &PageRenderInput, scale: f32) -> Result<RasterImage>;
    fn render_tiles(
        &mut self,
        page: &PageRenderInput,
        scale: f32,
        rects: &[Rect],
    ) -> Result<Vec<TileImage>> {
        if let Some(region) = self.render_region_tiles(page, scale, rects) {
            return Ok(region?.tiles);
        }
        crop_tiles_from_full(page, scale, rects, &self.render_full_page(page, scale)?)
    }

    /// Return None when the backend only supports full-page rasters.
    fn render_region_tiles(
        &mut self,
        _page: &PageRenderInput,
        _scale: f32,
        _rects: &[Rect],
    ) -> Option<Result<RegionTiles>> {
        None
    }
}

#[derive(Debug, Default, Clone)]
pub struct MockRenderer;

#[derive(Debug, Clone)]
pub struct CliRenderer {
    pub program: String,
}

#[derive(Default, Clone)]
pub struct GsApiRenderer {
    pub library_path: Option<String>,
    pub runtime: Option<Arc<GsApiRuntime>>,
    pub runtime_pool: Option<Arc<GsApiRuntimePool>>,
}

pub struct GsApiRuntime {
    library_path: PathBuf,
    _library: Library,
    new_instance: unsafe extern "C" fn(*mut *mut c_void, *mut c_void) -> c_int,
    delete_instance: unsafe extern "C" fn(*mut c_void),
    init_with_args: unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char) -> c_int,
    exit: unsafe extern "C" fn(*mut c_void) -> c_int,
    set_arg_encoding: Option<unsafe extern "C" fn(*mut c_void, c_int) -> c_int>,
    instance: Mutex<usize>,
}

pub struct GsApiRuntimePool {
    library_path: PathBuf,
    runtimes: Vec<Arc<GsApiRuntime>>,
    next_index: Mutex<usize>,
}

impl std::fmt::Debug for GsApiRenderer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GsApiRenderer")
            .field("library_path", &self.library_path)
            .field("has_runtime", &self.runtime.is_some())
            .field("has_runtime_pool", &self.runtime_pool.is_some())
            .finish()
    }
}

impl std::fmt::Debug for GsApiRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GsApiRuntime")
            .field("library_path", &self.library_path)
            .finish()
    }
}

impl std::fmt::Debug for GsApiRuntimePool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GsApiRuntimePool")
            .field("library_path", &self.library_path)
            .field("size", &self.runtimes.len())
            .finish()
    }
}

impl GsApiRuntime {
    pub fn new(explicit: Option<&str>) -> Result<Self> {
        let library_path = probe_gsapi_library(explicit)
            .ok_or_else(|| anyhow!("failed to locate a loadable libgs shared library"))?;
        // SAFETY: The library path was successfully probed above. Symbol types below match the
        // public Ghostscript C API.
        unsafe {
            let library = Library::new(&library_path)
                .with_context(|| format!("failed to load libgs {}", library_path.display()))?;
            let new_instance = *library
                .get::<unsafe extern "C" fn(*mut *mut c_void, *mut c_void) -> c_int>(
                    b"gsapi_new_instance\0",
                )?;
            let delete_instance =
                *library.get::<unsafe extern "C" fn(*mut c_void)>(b"gsapi_delete_instance\0")?;
            let init_with_args =
                *library
                    .get::<unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char) -> c_int>(
                        b"gsapi_init_with_args\0",
                    )?;
            let exit =
                *library.get::<unsafe extern "C" fn(*mut c_void) -> c_int>(b"gsapi_exit\0")?;
            let set_arg_encoding = library
                .get::<unsafe extern "C" fn(*mut c_void, c_int) -> c_int>(
                    b"gsapi_set_arg_encoding\0",
                )
                .ok()
                .map(|symbol| *symbol);

            let mut instance = std::ptr::null_mut();
            let status = new_instance(&mut instance, std::ptr::null_mut());
            if status != 0 {
                return Err(anyhow!("gsapi_new_instance failed with status {status}"));
            }
            if let Some(set_arg_encoding) = set_arg_encoding {
                let _ = set_arg_encoding(instance, 1);
            }
            Ok(Self {
                library_path,
                _library: library,
                new_instance,
                delete_instance,
                init_with_args,
                exit,
                set_arg_encoding,
                instance: Mutex::new(instance as usize),
            })
        }
    }

    pub fn library_path(&self) -> &Path {
        &self.library_path
    }

    pub fn render_full_page(&self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        self.render(page, scale, None)
    }

    fn render(
        &self,
        page: &PageRenderInput,
        scale: f32,
        region: Option<&Rect>,
    ) -> Result<RasterImage> {
        ensure_pdf_path(page)?;
        let output = tempfile::Builder::new()
            .suffix(".png")
            .tempfile()
            .context("failed to create temporary output png")?;
        let output_path = output.path();
        let output_path_text = output_path
            .to_str()
            .ok_or_else(|| anyhow!("temporary output path is not valid UTF-8"))?;
        let args = page_args(page, scale, output_path_text, region);
        let cstrings = std::iter::once("gsapi".to_string())
            .chain(args)
            .map(|arg| {
                CString::new(arg).map_err(|error| anyhow!("invalid ghostscript arg: {error}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut argv = cstrings
            .iter()
            .map(|arg| arg.as_ptr() as *mut c_char)
            .collect::<Vec<_>>();

        let mut instance = self
            .instance
            .lock()
            .map_err(|_| anyhow!("ghostscript runtime mutex is poisoned"))?;
        let init_status = unsafe {
            (self.init_with_args)(
                *instance as *mut c_void,
                argv.len() as c_int,
                argv.as_mut_ptr(),
            )
        };
        let exit_status = unsafe { (self.exit)(*instance as *mut c_void) };
        unsafe {
            (self.delete_instance)(*instance as *mut c_void);
        }
        let mut replacement = std::ptr::null_mut();
        let replacement_status =
            unsafe { (self.new_instance)(&mut replacement, std::ptr::null_mut()) };
        if replacement_status == 0 {
            if let Some(set_arg_encoding) = self.set_arg_encoding {
                let _ = unsafe { set_arg_encoding(replacement, 1) };
            }
            *instance = replacement as usize;
        } else {
            *instance = 0;
        }
        if init_status != 0 && init_status != -101 {
            return Err(anyhow!(
                "gsapi_init_with_args failed with status {init_status} (exit {exit_status}, replacement {replacement_status})"
            ));
        }
        if replacement_status != 0 {
            return Err(anyhow!(
                "ghostscript completed render but failed to prepare replacement instance: {replacement_status}"
            ));
        }
        drop(instance);

        let bytes = std::fs::read(output_path).with_context(|| {
            format!("failed to read gsapi output png {}", output_path.display())
        })?;
        decode_png_raster(&bytes)
    }
}

impl GsApiRuntimePool {
    pub fn new(explicit: Option<&str>, size: usize) -> Result<Self> {
        let first = Arc::new(GsApiRuntime::new(explicit)?);
        let library_path = first.library_path().to_path_buf();
        let pool_size = size.max(1);
        let mut runtimes = Vec::with_capacity(pool_size);
        runtimes.push(first);
        for _ in 1..pool_size {
            runtimes.push(Arc::new(GsApiRuntime::new(Some(
                library_path.to_string_lossy().as_ref(),
            ))?));
        }
        Ok(Self {
            library_path,
            runtimes,
            next_index: Mutex::new(0),
        })
    }

    pub fn library_path(&self) -> &Path {
        &self.library_path
    }

    pub fn render_full_page(&self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        self.next_runtime()?.render_full_page(page, scale)
    }

    fn next_runtime(&self) -> Result<Arc<GsApiRuntime>> {
        let mut index = self
            .next_index
            .lock()
            .map_err(|_| anyhow!("ghostscript runtime pool mutex is poisoned"))?;
        let runtime = self.runtimes[*index % self.runtimes.len()].clone();
        *index = (*index + 1) % self.runtimes.len();
        Ok(runtime)
    }
}

impl Drop for GsApiRuntime {
    fn drop(&mut self) {
        if let Ok(instance) = self.instance.lock()
            && *instance != 0
        {
            unsafe {
                (self.delete_instance)(*instance as *mut c_void);
            }
        }
    }
}

impl Renderer for MockRenderer {
    fn render_full_page(&mut self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        let [width, height] = page.raster_dimensions(scale);
        Ok(mock_image(
            width,
            height,
            &format!("{}:{scale}", page.content_hash),
        ))
    }

    fn render_tiles(
        &mut self,
        page: &PageRenderInput,
        scale: f32,
        rects: &[Rect],
    ) -> Result<Vec<TileImage>> {
        let zoom_bucket = bucket_for_scale(scale);
        Ok(rects
            .iter()
            .enumerate()
            .map(|(index, rect)| TileImage {
                key: tile_key(
                    &page.page_id,
                    &page.content_hash,
                    zoom_bucket,
                    rect.x / rect.width.max(1),
                    rect.y / rect.height.max(1),
                ),
                rect: rect.clone(),
                image: mock_image(
                    rect.width,
                    rect.height,
                    &format!("{}:{scale}:{index}", page.page_id),
                ),
            })
            .collect())
    }
}

impl Renderer for CliRenderer {
    fn render_full_page(&mut self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        render_with_cli(&self.program, page, scale, None)
    }

    fn render_region_tiles(
        &mut self,
        page: &PageRenderInput,
        scale: f32,
        rects: &[Rect],
    ) -> Option<Result<RegionTiles>> {
        Some(render_region(page, scale, rects, |region| {
            render_with_cli(&self.program, page, scale, Some(region))
        }))
    }
}

impl GsApiRenderer {
    fn render(
        &self,
        page: &PageRenderInput,
        scale: f32,
        region: Option<&Rect>,
    ) -> Result<RasterImage> {
        if let Some(runtime_pool) = &self.runtime_pool {
            return runtime_pool.next_runtime()?.render(page, scale, region);
        }
        if let Some(runtime) = &self.runtime {
            return runtime.render(page, scale, region);
        }
        GsApiRuntime::new(self.library_path.as_deref())?.render(page, scale, region)
    }
}

impl Renderer for GsApiRenderer {
    fn render_full_page(&mut self, page: &PageRenderInput, scale: f32) -> Result<RasterImage> {
        self.render(page, scale, None)
    }

    fn render_region_tiles(
        &mut self,
        page: &PageRenderInput,
        scale: f32,
        rects: &[Rect],
    ) -> Option<Result<RegionTiles>> {
        Some(render_region(page, scale, rects, |region| {
            self.render(page, scale, Some(region))
        }))
    }
}

pub fn probe_gsapi_library(explicit: Option<&str>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = explicit {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(path) = std::env::var("LATEXD_LIBGS") {
        candidates.push(PathBuf::from(path));
    }
    candidates.extend(
        [
            "/usr/lib/x86_64-linux-gnu/libgs.so.10",
            "/usr/lib/x86_64-linux-gnu/libgs.so.9",
            "/usr/lib/libgs.so",
            "/usr/local/lib/libgs.so",
            "libgs.so.10",
            "libgs.so.9",
            "libgs.so",
        ]
        .into_iter()
        .map(PathBuf::from),
    );

    candidates.into_iter().find(|candidate| {
        // SAFETY: Loading the library only probes runtime availability. The handle is dropped
        // immediately and no symbols are invoked here.
        unsafe { Library::new(candidate).is_ok() }
    })
}

pub fn tile_key(
    page_id: &str,
    content_hash: &str,
    zoom_bucket: u16,
    tile_x: u32,
    tile_y: u32,
) -> TileKey {
    let digest = blake3::hash(
        format!("{page_id}:{content_hash}:{zoom_bucket}:{tile_x}:{tile_y}").as_bytes(),
    )
    .to_hex()
    .to_string();

    TileKey {
        page_id: page_id.to_string(),
        zoom_bucket,
        tile_x,
        tile_y,
        content_hash: content_hash.to_string(),
        digest,
    }
}

pub fn required_tiles_for_viewport(
    page: &PageRenderInput,
    scale: f32,
    viewport: &Viewport,
    tile_size: u32,
) -> Vec<TileRequest> {
    assert!(tile_size > 0, "tile size must be positive");

    let [width, height] = page.raster_dimensions(scale);
    let left = viewport.left.min(width);
    let top = viewport.top.min(height);
    let right = viewport.left.saturating_add(viewport.width).min(width);
    let bottom = viewport.top.saturating_add(viewport.height).min(height);
    if right <= left || bottom <= top {
        return Vec::new();
    }

    let zoom_bucket = bucket_for_scale(scale);
    let start_tile_x = left / tile_size;
    let end_tile_x = (right - 1) / tile_size;
    let start_tile_y = top / tile_size;
    let end_tile_y = (bottom - 1) / tile_size;
    let mut requests = Vec::new();

    for tile_y in start_tile_y..=end_tile_y {
        for tile_x in start_tile_x..=end_tile_x {
            let x = tile_x * tile_size;
            let y = tile_y * tile_size;
            let rect = Rect {
                x,
                y,
                width: (width - x).min(tile_size),
                height: (height - y).min(tile_size),
            };
            requests.push(TileRequest {
                key: tile_key(
                    &page.page_id,
                    &page.content_hash,
                    zoom_bucket,
                    tile_x,
                    tile_y,
                ),
                rect,
            });
        }
    }

    requests
}

pub fn stale_tiles(cached: &[TileKey], required: &[TileRequest]) -> Vec<TileKey> {
    let required_digests = required
        .iter()
        .map(|request| request.key.digest.as_str())
        .collect::<std::collections::BTreeSet<_>>();

    cached
        .iter()
        .filter(|key| !required_digests.contains(key.digest.as_str()))
        .cloned()
        .collect()
}

pub fn convert_pdf_or_eps_asset_to_png_with_cli(
    program: &str,
    asset_ref: &str,
    bytes: &[u8],
    page: Option<u32>,
    pagebox: Option<&str>,
) -> Result<Vec<u8>> {
    let suffix = Path::new(asset_ref)
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!(".{extension}"))
        .unwrap_or_else(|| ".pdf".to_string());
    let input = tempfile::Builder::new()
        .prefix("latexd-asset-")
        .suffix(&suffix)
        .tempfile()
        .with_context(|| format!("failed to create temporary input for {asset_ref}"))?;
    std::fs::write(input.path(), bytes)
        .with_context(|| format!("failed to write temporary input for {asset_ref}"))?;
    let page = page.filter(|page| *page > 0).unwrap_or(1);
    let first_page_arg = format!("-dFirstPage={page}");
    let last_page_arg = format!("-dLastPage={page}");
    let pagebox_arg = ghostscript_pagebox_arg(pagebox);
    let mut args = vec![
        "-q",
        "-dSAFER",
        "-dBATCH",
        "-dNOPAUSE",
        "-dEPSCrop",
        "-sDEVICE=pngalpha",
        "-dTextAlphaBits=4",
        "-dGraphicsAlphaBits=4",
        first_page_arg.as_str(),
        last_page_arg.as_str(),
        "-r72",
        "-sOutputFile=%stdout",
    ];
    if let Some(pagebox_arg) = pagebox_arg.as_deref() {
        args.push(pagebox_arg);
    }

    let output = std::process::Command::new(program)
        .args(args)
        .arg(input.path())
        .output()
        .map_err(|error| anyhow!("failed to run ghostscript {program} for {asset_ref}: {error}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ghostscript {program} failed to convert {asset_ref}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    image::load_from_memory_with_format(&output.stdout, image::ImageFormat::Png)
        .with_context(|| format!("ghostscript output for {asset_ref} was not PNG"))?;
    Ok(output.stdout)
}

pub fn convert_pdf_asset_to_png_with_pdftoppm(
    program: &str,
    asset_ref: &str,
    bytes: &[u8],
    page: Option<u32>,
    pagebox: Option<&str>,
) -> Result<Vec<u8>> {
    let input = tempfile::Builder::new()
        .prefix("latexd-asset-")
        .suffix(".pdf")
        .tempfile()
        .with_context(|| format!("failed to create temporary PDF input for {asset_ref}"))?;
    std::fs::write(input.path(), bytes)
        .with_context(|| format!("failed to write temporary PDF input for {asset_ref}"))?;
    let output_dir = tempfile::tempdir()
        .with_context(|| format!("failed to create temporary output dir for {asset_ref}"))?;
    let output_prefix = output_dir.path().join("page");
    let page = page.filter(|page| *page > 0).unwrap_or(1).to_string();
    let mut args = vec![
        "-q",
        "-png",
        "-singlefile",
        "-f",
        page.as_str(),
        "-l",
        page.as_str(),
        "-r",
        "72",
    ];
    if matches!(normalized_pagebox(pagebox).as_deref(), Some("cropbox")) {
        args.push("-cropbox");
    }
    let output = std::process::Command::new(program)
        .args(args)
        .arg(input.path())
        .arg(&output_prefix)
        .output()
        .map_err(|error| anyhow!("failed to run pdftoppm {program} for {asset_ref}: {error}"))?;
    if !output.status.success() {
        return Err(anyhow!(
            "pdftoppm {program} failed to convert {asset_ref}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let output_path = output_prefix.with_extension("png");
    let png = std::fs::read(&output_path).with_context(|| {
        format!(
            "failed to read pdftoppm output {} for {asset_ref}",
            output_path.display()
        )
    })?;
    image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .with_context(|| format!("pdftoppm output for {asset_ref} was not PNG"))?;
    Ok(png)
}

fn normalized_pagebox(pagebox: Option<&str>) -> Option<String> {
    pagebox
        .map(str::trim)
        .filter(|pagebox| !pagebox.is_empty())
        .map(|pagebox| pagebox.to_ascii_lowercase())
}

fn ghostscript_pagebox_arg(pagebox: Option<&str>) -> Option<String> {
    match normalized_pagebox(pagebox).as_deref()? {
        "cropbox" => Some("-dUseCropBox".to_string()),
        "trimbox" => Some("-dUseTrimBox".to_string()),
        "bleedbox" => Some("-dUseBleedBox".to_string()),
        "artbox" => Some("-dUseArtBox".to_string()),
        "mediabox" => None,
        _ => None,
    }
}

fn bucket_for_scale(scale: f32) -> u16 {
    (scale * 100.0).round().clamp(1.0, u16::MAX as f32) as u16
}

fn mock_image(width: u32, height: u32, seed: &str) -> RasterImage {
    let color = blake3::hash(seed.as_bytes()).as_bytes()[0];
    RasterImage {
        width,
        height,
        rgba: vec![color; width as usize * height as usize * 4],
    }
}

fn page_args(
    page: &PageRenderInput,
    scale: f32,
    output: &str,
    region: Option<&Rect>,
) -> Vec<String> {
    let bucket = f64::from(bucket_for_scale(scale).max(10));
    let mut args = vec![
        "-q".into(),
        "-dSAFER".into(),
        "-dBATCH".into(),
        "-dNOPAUSE".into(),
        "-sDEVICE=pngalpha".into(),
        "-dTextAlphaBits=4".into(),
        "-dGraphicsAlphaBits=4".into(),
        "-dFirstPage=1".into(),
        "-dLastPage=1".into(),
        format!("-r{}", 72.0 * bucket / 100.0),
        format!("-sOutputFile={output}"),
    ];
    if let Some(region) = region {
        // PageOffset is measured in points from the lower left, with a
        // positive Y offset moving the page down. Anchor to the rounded
        // full raster so fractional PDF sizes keep the same pixel grid.
        let [_, height] = page.raster_dimensions(scale.max(0.1));
        let bottom = height - region.y - region.height;
        let x = -f64::from(region.x) * 100.0 / bucket;
        let y = f64::from(bottom) * 100.0 / bucket;
        args.extend([
            "-dFIXEDMEDIA".into(),
            format!("-g{}x{}", region.width, region.height),
            "-c".into(),
            format!("<</PageOffset [{x} {y}]>> setpagedevice"),
            "-f".into(),
        ]);
    }
    args.push(page.pdf_path.clone());
    args
}

fn render_with_cli(
    program: &str,
    page: &PageRenderInput,
    scale: f32,
    region: Option<&Rect>,
) -> Result<RasterImage> {
    ensure_pdf_path(page)?;
    let output = std::process::Command::new(program)
        .args(page_args(page, scale, "%stdout", region))
        .output()
        .map_err(|error| anyhow!("failed to run ghostscript {}: {error}", program))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ghostscript {} failed: {}",
            program,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    decode_png_raster(&output.stdout)
}

fn ensure_pdf_path(page: &PageRenderInput) -> Result<()> {
    if page.pdf_path.is_empty() {
        return Err(anyhow!(
            "page {} does not declare a PDF source",
            page.page_id
        ));
    }
    if !Path::new(&page.pdf_path).exists() {
        return Err(anyhow!("page PDF source {} does not exist", page.pdf_path));
    }
    Ok(())
}

fn decode_png_raster(bytes: &[u8]) -> Result<RasterImage> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|error| anyhow!("failed to decode ghostscript PNG output: {error}"))?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Ok(RasterImage {
        width,
        height,
        rgba: image.into_raw(),
    })
}

/// Device bounds for a batch, including the exact antialias guard and page
/// clipping used by both Ghostscript backends. An empty batch needs no device.
pub fn padded_region_bounds<'a>(
    page: &PageRenderInput,
    scale: f32,
    rects: impl IntoIterator<Item = &'a Rect>,
) -> Result<Option<Rect>> {
    let [width, height] = page.raster_dimensions(scale.max(0.1));
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for rect in rects {
        if rect.x >= width || rect.y >= height {
            return Err(anyhow!(
                "tile rect {},{} is outside rendered page {width}x{height}",
                rect.x,
                rect.y,
            ));
        }
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.x.saturating_add(rect.width));
        bottom = bottom.max(rect.y.saturating_add(rect.height));
    }
    if left == width {
        return Ok(None);
    }
    // Keep the device clip away from anti-aliased tile edges.
    const PADDING: u32 = 2;
    let x = left.saturating_sub(PADDING);
    let y = top.saturating_sub(PADDING);
    Ok(Some(Rect {
        x,
        y,
        width: right.saturating_add(PADDING).min(width) - x,
        height: bottom.saturating_add(PADDING).min(height) - y,
    }))
}

/// Render the union of a batch once, then slice in the caller's request order.
fn render_region(
    page: &PageRenderInput,
    scale: f32,
    rects: &[Rect],
    render: impl FnOnce(&Rect) -> Result<RasterImage>,
) -> Result<RegionTiles> {
    let Some(region) = padded_region_bounds(page, scale, rects)? else {
        return Ok(RegionTiles {
            tiles: Vec::new(),
            pixels_rasterized: 0,
        });
    };
    let raster = render(&region)?;
    if [raster.width, raster.height] != [region.width, region.height] {
        return Err(anyhow!(
            "expected {}x{} region, got {}x{}",
            region.width,
            region.height,
            raster.width,
            raster.height
        ));
    }
    Ok(RegionTiles {
        tiles: crop_tiles(page, scale, rects, &raster, [region.x, region.y])?,
        pixels_rasterized: u64::from(raster.width) * u64::from(raster.height),
    })
}

/// Slice a previously rendered page without copying the full page buffer.
pub fn crop_tiles_from_full(
    page: &PageRenderInput,
    scale: f32,
    rects: &[Rect],
    full: &RasterImage,
) -> Result<Vec<TileImage>> {
    crop_tiles(page, scale, rects, full, [0, 0])
}

fn crop_tiles(
    page: &PageRenderInput,
    scale: f32,
    rects: &[Rect],
    raster: &RasterImage,
    [origin_x, origin_y]: [u32; 2],
) -> Result<Vec<TileImage>> {
    let pixels = u64::from(raster.width) * u64::from(raster.height);
    if pixels.checked_mul(4) != Some(raster.rgba.len() as u64) {
        return Err(anyhow!("invalid RGBA raster buffer"));
    }
    let zoom_bucket = bucket_for_scale(scale);
    let stride = raster.width as usize * 4;
    let mut tiles = Vec::with_capacity(rects.len());
    for rect in rects {
        let x = rect
            .x
            .checked_sub(origin_x)
            .context("tile left of raster")?;
        let y = rect.y.checked_sub(origin_y).context("tile above raster")?;
        if x >= raster.width || y >= raster.height {
            return Err(anyhow!(
                "tile rect {},{} is outside rendered page {}x{}",
                rect.x,
                rect.y,
                raster.width,
                raster.height
            ));
        }
        let clipped_width = rect.width.min(raster.width - x);
        let clipped_height = rect.height.min(raster.height - y);
        let mut rgba = Vec::with_capacity(clipped_width as usize * clipped_height as usize * 4);
        for row in y..y + clipped_height {
            let start = row as usize * stride + x as usize * 4;
            let end = start + clipped_width as usize * 4;
            rgba.extend_from_slice(&raster.rgba[start..end]);
        }
        tiles.push(TileImage {
            key: tile_key(
                &page.page_id,
                &page.content_hash,
                zoom_bucket,
                rect.x / rect.width.max(1),
                rect.y / rect.height.max(1),
            ),
            rect: Rect {
                x: rect.x,
                y: rect.y,
                width: clipped_width,
                height: clipped_height,
            },
            image: RasterImage {
                width: clipped_width,
                height: clipped_height,
                rgba,
            },
        });
    }
    Ok(tiles)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use tempfile::NamedTempFile;

    use super::{
        CliRenderer, GsApiRenderer, GsApiRuntime, GsApiRuntimePool, MockRenderer, PageRenderInput,
        Rect, Renderer, Viewport, convert_pdf_asset_to_png_with_pdftoppm,
        convert_pdf_or_eps_asset_to_png_with_cli, probe_gsapi_library, required_tiles_for_viewport,
        stale_tiles, tile_key,
    };

    fn sample_page() -> PageRenderInput {
        PageRenderInput {
            page_id: "page-a".to_string(),
            revision: 3,
            content_hash: "hash-a".to_string(),
            width_px: 512,
            height_px: 640,
            natural_size_pt: None,
            pdf_path: String::new(),
        }
    }

    fn write_sample_pdf(path: &std::path::Path, width: u32, height: u32) {
        write_graphics_pdf(
            path,
            &format!("/MediaBox [0 0 {width} {height}]"),
            "BT /F1 12 Tf 18 36 Td (latexd gs smoke) Tj ET",
        );
    }

    fn write_graphics_pdf(path: &std::path::Path, geometry: &str, stream: &str) {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.6\n");
        let objects = [
            "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".to_string(),
            "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n".to_string(),
            format!(
                "3 0 obj << /Type /Page /Parent 2 0 R {geometry} /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >> endobj\n"
            ),
            "4 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n".to_string(),
            format!(
                "5 0 obj << /Length {} >> stream\n{}\nendstream\nendobj\n",
                stream.len(),
                stream
            ),
        ];
        let mut offsets = vec![0usize];
        for object in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(object.as_bytes());
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer << /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        fs::write(path, pdf).expect("write sample pdf");
    }

    fn write_sample_multipage_pdf(path: &std::path::Path, pages: &[(u32, u32)]) {
        let mut objects = vec![
            "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".to_string(),
            String::new(),
            "3 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n".to_string(),
        ];
        let kids = pages
            .iter()
            .enumerate()
            .map(|(index, _)| format!("{} 0 R", 4 + index * 2))
            .collect::<Vec<_>>()
            .join(" ");
        objects[1] = format!(
            "2 0 obj << /Type /Pages /Kids [{}] /Count {} >> endobj\n",
            kids,
            pages.len()
        );
        for (index, (width, height)) in pages.iter().enumerate() {
            let page_id = 4 + index * 2;
            let content_id = page_id + 1;
            let stream = format!("BT /F1 12 Tf 18 18 Td (page {}) Tj ET", index + 1);
            objects.push(format!(
                "{page_id} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >> endobj\n"
            ));
            objects.push(format!(
                "{content_id} 0 obj << /Length {} >> stream\n{}\nendstream\nendobj\n",
                stream.len(),
                stream
            ));
        }

        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = vec![0usize];
        for object in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(object.as_bytes());
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer << /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        fs::write(path, pdf).expect("write sample multipage pdf");
    }

    fn write_sample_cropped_pdf(path: &std::path::Path) {
        let stream = "BT /F1 12 Tf 18 18 Td (cropped page) Tj ET";
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let objects = [
            "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n".to_string(),
            "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n".to_string(),
            "3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 144 72] /CropBox [0 0 72 36] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >> endobj\n".to_string(),
            "4 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n"
                .to_string(),
            format!(
                "5 0 obj << /Length {} >> stream\n{}\nendstream\nendobj\n",
                stream.len(),
                stream
            ),
        ];
        let mut offsets = vec![0usize];
        for object in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(object.as_bytes());
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer << /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_offset
            )
            .as_bytes(),
        );
        fs::write(path, pdf).expect("write sample cropped pdf");
    }

    fn gs_page(program: &str) -> (NamedTempFile, PageRenderInput) {
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_pdf(pdf_file.path(), 144, 72);
        let page = PageRenderInput {
            page_id: "page-a".to_string(),
            revision: 9,
            content_hash: "hash-a".to_string(),
            width_px: 144,
            height_px: 72,
            natural_size_pt: None,
            pdf_path: pdf_file.path().display().to_string(),
        };
        assert!(
            std::path::Path::new(&page.pdf_path).exists(),
            "sample pdf must exist for {program}"
        );
        (pdf_file, page)
    }

    #[test]
    fn region_batch_clips_orders_and_counts_one_raster() {
        let page = sample_page();
        let edge = Rect {
            x: 500,
            y: 610,
            width: u32::MAX,
            height: u32::MAX,
        };
        let other = Rect {
            x: 484,
            y: 602,
            width: 16,
            height: 8,
        };
        let rects = [edge.clone(), other, edge];
        let full = MockRenderer.render_full_page(&page, 1.0).unwrap();
        let expected = super::crop_tiles_from_full(&page, 1.0, &rects, &full).unwrap();
        let result = super::render_region(&page, 1.0, &rects, |region| {
            assert_eq!(
                (region.x, region.y, region.width, region.height),
                (482, 600, 30, 40)
            );
            Ok(super::RasterImage {
                width: region.width,
                height: region.height,
                rgba: vec![full.rgba[0]; 30 * 40 * 4],
            })
        })
        .unwrap();
        assert_eq!(result.pixels_rasterized, 30 * 40);
        assert_eq!(result.tiles, expected);
    }

    #[test]
    fn empty_and_invalid_batches_skip_the_device_and_wrong_geometry_is_rejected() {
        let page = sample_page();
        let empty = super::render_region(&page, 1.0, &[], |_| unreachable!()).unwrap();
        assert_eq!(empty.pixels_rasterized, 0);
        assert!(empty.tiles.is_empty());
        let mut rect = Rect {
            x: page.width_px,
            y: 0,
            width: 16,
            height: 16,
        };
        assert!(super::render_region(&page, 1.0, &[rect.clone()], |_| unreachable!()).is_err());
        rect.x = 10;
        assert!(
            super::render_region(&page, 1.0, &[rect], |_| {
                MockRenderer.render_full_page(&page, 1.0)
            })
            .is_err()
        );
    }

    #[test]
    fn cli_independent_tiles_match_transformed_full_raster_at_both_seams() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let mut renderer = CliRenderer {
            program: program.display().to_string(),
        };
        let file = NamedTempFile::new().unwrap();
        write_graphics_pdf(
            file.path(),
            "/MediaBox [2.5 1.11 182.82 121.59] /Rotate 90 /UserUnit 1.5",
            "q 1.2 0 0 0.8 4.5 8.75 cm \
             0.12 0.13 0.14 rg 43.25 0.3 13.4 150.15 re f \
             0.42 0.64 0.22 rg 2.5 61.7 111.9 16.1 re f \
             1 0 0 rg BT /F1 16 Tf 21 53 Td (latexd gs smoke) Tj ET Q",
        );
        let page = PageRenderInput {
            width_px: 181,
            height_px: 270,
            natural_size_pt: Some([120.48 * 1.5, 180.32 * 1.5]),
            pdf_path: file.path().display().to_string(),
            ..sample_page()
        };
        let scale = 1.374;
        let full = renderer.render_full_page(&page, scale).unwrap();
        assert_eq!([full.width, full.height], page.raster_dimensions(scale));
        let rects = [(64, 64), (128, 64), (64, 128), (128, 128)].map(|(x, y)| Rect {
            x,
            y,
            width: 64,
            height: 64,
        });
        let expected = super::crop_tiles_from_full(&page, scale, &rects, &full).unwrap();
        for tile in &expected {
            assert!(tile.image.rgba.chunks_exact(4).any(|pixel| pixel[3] > 0));
            let result = renderer
                .render_region_tiles(&page, scale, std::slice::from_ref(&tile.rect))
                .unwrap()
                .unwrap();
            assert_eq!(result.pixels_rasterized, 68 * 68);
            assert!(
                result.tiles == std::slice::from_ref(tile),
                "seam mismatch at {:?}",
                tile.rect
            );
        }
        let batch = renderer
            .render_region_tiles(&page, scale, &rects)
            .unwrap()
            .unwrap();
        assert_eq!(batch.pixels_rasterized, 132 * 132);
        assert!(batch.tiles == expected);
    }

    #[test]
    fn gs_api_pool_preserves_diagonal_coverage_and_resets_page_offsets() {
        let Some(path) = probe_gsapi_library(None) else {
            return;
        };
        let pool = GsApiRuntimePool::new(path.to_str(), 1).unwrap();
        let mut renderer = GsApiRenderer {
            runtime_pool: Some(Arc::new(pool)),
            ..Default::default()
        };
        let file = NamedTempFile::new().unwrap();
        write_graphics_pdf(
            file.path(),
            "/MediaBox [2.5 1.11 182.82 121.59] /Rotate 270",
            "0 0 1 RG 3.6 w 0 0 m 225.3 131.7 l S",
        );
        let page = PageRenderInput {
            width_px: 120,
            height_px: 180,
            natural_size_pt: Some([120.48, 180.32]),
            pdf_path: file.path().display().to_string(),
            ..sample_page()
        };
        let rects = [Rect {
            x: 23,
            y: 27,
            width: 66,
            height: 52,
        }];
        let batch = renderer
            .render_region_tiles(&page, 1.37, &rects)
            .unwrap()
            .unwrap();
        assert_eq!(batch.pixels_rasterized, 70 * 56);
        let full = renderer.render_full_page(&page, 1.37).unwrap();
        assert_eq!([full.width, full.height], page.raster_dimensions(1.37));
        let expected = super::crop_tiles_from_full(&page, 1.37, &rects, &full).unwrap();
        let alpha = |pixel: &[u8]| pixel[3];
        let actual = batch.tiles[0].image.rgba.chunks_exact(4).map(alpha);
        let reference = expected[0].image.rgba.chunks_exact(4).map(alpha);
        assert_eq!(actual.len(), reference.len());
        assert!(reference.clone().any(|a| a == 255));
        // Device clipping can move a diagonal by one antialias coverage step.
        let errors = actual.zip(reference).map(|(a, b)| a.abs_diff(b));
        assert!(errors.clone().max().unwrap() <= 17);
        assert!(errors.filter(|&e| e > 0).count() <= 4);
    }

    #[test]
    fn fractional_geometry_matches_mock_raster_and_viewport_tiles() {
        let mut page = sample_page();
        page.width_px = 595;
        page.height_px = 842;
        page.natural_size_pt = Some([595.276, 841.89]);
        for (scale, width, height) in [(1.23, 732, 1036), (2.0, 1191, 1684), (4.0, 2381, 3368)] {
            let image = MockRenderer.render_full_page(&page, scale).unwrap();
            assert_eq!((image.width, image.height), (width, height));
            let tiles = required_tiles_for_viewport(
                &page,
                scale,
                &Viewport {
                    left: 0,
                    top: 0,
                    width: u32::MAX,
                    height: u32::MAX,
                },
                256,
            );
            assert_eq!(
                tiles
                    .iter()
                    .map(|tile| u64::from(tile.rect.width) * u64::from(tile.rect.height))
                    .sum::<u64>(),
                u64::from(width) * u64::from(height)
            );
            let last = &tiles.last().unwrap().rect;
            assert_eq!((last.x + last.width, last.y + last.height), (width, height));
        }
        // Using the raw f32 value 1.27 in f64 multiplication would round down
        // 63.5 to 63; the raster contract uses the exact bucket ratio.
        page.natural_size_pt = Some([50.0, 50.0]);
        assert_eq!(page.raster_dimensions(1.27), [64, 64]);
    }

    #[test]
    fn mock_renderer_matches_trait_contract() {
        let mut renderer = MockRenderer;
        let page = sample_page();
        let full = renderer.render_full_page(&page, 1.5).expect("full page");
        let tiles = renderer
            .render_tiles(
                &page,
                1.0,
                &[
                    Rect {
                        x: 0,
                        y: 0,
                        width: 128,
                        height: 64,
                    },
                    Rect {
                        x: 128,
                        y: 64,
                        width: 128,
                        height: 64,
                    },
                ],
            )
            .expect("tiles");

        assert_eq!(full.width, 768);
        assert_eq!(full.height, 960);
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].image.width, 128);
        assert_eq!(tiles[1].image.height, 64);
        assert_ne!(tiles[0].key.digest, tiles[1].key.digest);
    }

    #[test]
    fn tile_key_hash_changes_with_zoom_or_content() {
        let base = tile_key("page-a", "hash-a", 100, 0, 0);
        let zoom = tile_key("page-a", "hash-a", 150, 0, 0);
        let content = tile_key("page-a", "hash-b", 100, 0, 0);

        assert_ne!(base.digest, zoom.digest);
        assert_ne!(base.digest, content.digest);
    }

    #[test]
    fn required_tiles_cover_visible_viewport() {
        let page = sample_page();
        let tiles = required_tiles_for_viewport(
            &page,
            1.0,
            &Viewport {
                left: 128,
                top: 128,
                width: 300,
                height: 300,
            },
            256,
        );

        assert_eq!(tiles.len(), 4);
        assert_eq!(tiles[0].key.tile_x, 0);
        assert_eq!(tiles[0].key.tile_y, 0);
        assert_eq!(tiles[3].key.tile_x, 1);
        assert_eq!(tiles[3].key.tile_y, 1);
        assert_eq!(tiles[3].rect.width, 256);
    }

    #[test]
    fn required_tiles_clip_to_page_bounds() {
        let page = sample_page();
        let tiles = required_tiles_for_viewport(
            &page,
            1.0,
            &Viewport {
                left: 400,
                top: 512,
                width: 200,
                height: 200,
            },
            256,
        );

        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].rect.width, 256);
        assert_eq!(tiles[0].rect.height, 128);
    }

    #[test]
    fn stale_tile_invalidation_drops_non_required_tiles() {
        let page = sample_page();
        let required = required_tiles_for_viewport(
            &page,
            1.0,
            &Viewport {
                left: 0,
                top: 0,
                width: 256,
                height: 256,
            },
            256,
        );
        let cached = vec![
            required[0].key.clone(),
            tile_key("page-a", "hash-a", 100, 1, 1),
            tile_key("page-a", "old-hash", 100, 0, 0),
        ];

        let stale = stale_tiles(&cached, &required);

        assert_eq!(stale.len(), 2);
        assert!(stale.iter().any(|key| key.tile_x == 1 && key.tile_y == 1));
        assert!(stale.iter().any(|key| key.content_hash == "old-hash"));
    }

    #[test]
    fn cli_renderer_renders_page_with_ghostscript_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let (_pdf_file, page) = gs_page(program.to_string_lossy().as_ref());
        let mut renderer = CliRenderer {
            program: program.to_string_lossy().to_string(),
        };

        let image = renderer.render_full_page(&page, 1.0).expect("full page");

        assert_eq!(image.width, 144);
        assert_eq!(image.height, 72);
        assert_eq!(image.rgba.len(), 144 * 72 * 4);
    }

    #[test]
    fn cli_renderer_crops_tiles_from_rendered_page_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let (_pdf_file, page) = gs_page(program.to_string_lossy().as_ref());
        let mut renderer = CliRenderer {
            program: program.to_string_lossy().to_string(),
        };

        let tiles = renderer
            .render_tiles(
                &page,
                1.0,
                &[
                    Rect {
                        x: 0,
                        y: 0,
                        width: 32,
                        height: 16,
                    },
                    Rect {
                        x: 80,
                        y: 24,
                        width: 32,
                        height: 16,
                    },
                ],
            )
            .expect("tiles");

        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].image.width, 32);
        assert_eq!(tiles[0].image.height, 16);
        assert_eq!(tiles[1].rect.x, 80);
        assert_eq!(tiles[1].rect.y, 24);
    }

    #[test]
    fn cli_converter_converts_pdf_asset_to_png_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_pdf(pdf_file.path(), 144, 72);
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_or_eps_asset_to_png_with_cli(
            program.to_string_lossy().as_ref(),
            "figures/vector.pdf",
            &pdf,
            None,
            None,
        )
        .expect("convert pdf asset");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 144);
        assert_eq!(image.height(), 72);
    }

    #[test]
    fn cli_converter_uses_selected_pdf_page_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_multipage_pdf(pdf_file.path(), &[(72, 36), (144, 72)]);
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_or_eps_asset_to_png_with_cli(
            program.to_string_lossy().as_ref(),
            "figures/vector.pdf",
            &pdf,
            Some(2),
            None,
        )
        .expect("convert selected pdf page");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 144);
        assert_eq!(image.height(), 72);
    }

    #[test]
    fn cli_converter_uses_cropbox_pagebox_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_cropped_pdf(pdf_file.path());
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_or_eps_asset_to_png_with_cli(
            program.to_string_lossy().as_ref(),
            "figures/cropped.pdf",
            &pdf,
            None,
            Some("cropbox"),
        )
        .expect("convert cropped pdf asset");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 72);
        assert_eq!(image.height(), 36);
    }

    #[test]
    fn cli_converter_converts_eps_asset_to_png_when_available() {
        let Ok(program) = which::which("gs") else {
            return;
        };
        let eps = b"%!PS-Adobe-3.0 EPSF-3.0
%%BoundingBox: 0 0 144 72
newpath 0 0 moveto 144 72 lineto 144 0 lineto closepath
0.2 setgray fill
showpage
";

        let png = convert_pdf_or_eps_asset_to_png_with_cli(
            program.to_string_lossy().as_ref(),
            "figures/vector.eps",
            eps,
            None,
            None,
        )
        .expect("convert eps asset");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 144);
        assert_eq!(image.height(), 72);
    }

    #[test]
    fn pdftoppm_converter_converts_pdf_asset_to_png_when_available() {
        let Ok(program) = which::which("pdftoppm") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_pdf(pdf_file.path(), 144, 72);
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_asset_to_png_with_pdftoppm(
            program.to_string_lossy().as_ref(),
            "figures/vector.pdf",
            &pdf,
            None,
            None,
        )
        .expect("convert pdf asset");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 144);
        assert_eq!(image.height(), 72);
    }

    #[test]
    fn pdftoppm_converter_uses_selected_pdf_page_when_available() {
        let Ok(program) = which::which("pdftoppm") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_multipage_pdf(pdf_file.path(), &[(72, 36), (144, 72)]);
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_asset_to_png_with_pdftoppm(
            program.to_string_lossy().as_ref(),
            "figures/vector.pdf",
            &pdf,
            Some(2),
            None,
        )
        .expect("convert selected pdf page");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 144);
        assert_eq!(image.height(), 72);
    }

    #[test]
    fn pdftoppm_converter_uses_cropbox_pagebox_when_available() {
        let Ok(program) = which::which("pdftoppm") else {
            return;
        };
        let pdf_file = NamedTempFile::new().expect("named temp file");
        write_sample_cropped_pdf(pdf_file.path());
        let pdf = fs::read(pdf_file.path()).expect("read sample pdf");

        let png = convert_pdf_asset_to_png_with_pdftoppm(
            program.to_string_lossy().as_ref(),
            "figures/cropped.pdf",
            &pdf,
            None,
            Some("cropbox"),
        )
        .expect("convert cropped pdf asset");
        let image =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png).expect("decode png");

        assert_eq!(image.width(), 72);
        assert_eq!(image.height(), 36);
    }

    #[test]
    fn probe_gsapi_library_finds_system_library_when_available() {
        let Some(path) = probe_gsapi_library(None) else {
            return;
        };

        assert!(!path.as_os_str().is_empty());
    }

    #[test]
    fn gs_api_renderer_renders_page_when_library_available() {
        let Some(library_path) = probe_gsapi_library(None) else {
            return;
        };
        let (_pdf_file, page) = gs_page(library_path.to_string_lossy().as_ref());
        let runtime = Arc::new(
            GsApiRuntime::new(Some(library_path.to_string_lossy().as_ref())).expect("runtime"),
        );
        let mut renderer = GsApiRenderer {
            library_path: Some(library_path.to_string_lossy().to_string()),
            runtime: Some(runtime),
            runtime_pool: None,
        };

        let image = renderer.render_full_page(&page, 1.0).expect("full page");

        assert_eq!(image.width, 144);
        assert_eq!(image.height, 72);
        assert_eq!(image.rgba.len(), 144 * 72 * 4);
    }

    #[test]
    fn gs_api_renderer_crops_tiles_when_library_available() {
        let Some(library_path) = probe_gsapi_library(None) else {
            return;
        };
        let (_pdf_file, page) = gs_page(library_path.to_string_lossy().as_ref());
        let runtime = Arc::new(
            GsApiRuntime::new(Some(library_path.to_string_lossy().as_ref())).expect("runtime"),
        );
        let mut renderer = GsApiRenderer {
            library_path: Some(library_path.to_string_lossy().to_string()),
            runtime: Some(runtime),
            runtime_pool: None,
        };

        let tiles = renderer
            .render_tiles(
                &page,
                1.0,
                &[
                    Rect {
                        x: 0,
                        y: 0,
                        width: 32,
                        height: 16,
                    },
                    Rect {
                        x: 80,
                        y: 24,
                        width: 32,
                        height: 16,
                    },
                ],
            )
            .expect("tiles");

        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].image.width, 32);
        assert_eq!(tiles[0].image.height, 16);
    }

    #[test]
    fn gs_api_runtime_can_be_reused_across_multiple_renders() {
        let Some(library_path) = probe_gsapi_library(None) else {
            return;
        };
        let (_pdf_file, page) = gs_page(library_path.to_string_lossy().as_ref());
        let runtime =
            GsApiRuntime::new(Some(library_path.to_string_lossy().as_ref())).expect("runtime");

        let first = runtime.render_full_page(&page, 1.0).expect("first render");
        let second = runtime.render_full_page(&page, 1.0).expect("second render");

        assert_eq!(first.width, second.width);
        assert_eq!(first.height, second.height);
        assert_eq!(first.rgba, second.rgba);
    }

    #[test]
    fn gs_api_runtime_pool_can_render_multiple_times() {
        let Some(library_path) = probe_gsapi_library(None) else {
            return;
        };
        let (_pdf_file, page) = gs_page(library_path.to_string_lossy().as_ref());
        let pool = Arc::new(
            GsApiRuntimePool::new(Some(library_path.to_string_lossy().as_ref()), 2).expect("pool"),
        );
        let mut renderer = GsApiRenderer {
            library_path: Some(library_path.to_string_lossy().to_string()),
            runtime: None,
            runtime_pool: Some(pool),
        };

        let first = renderer.render_full_page(&page, 1.0).expect("first render");
        let second = renderer
            .render_full_page(&page, 1.0)
            .expect("second render");

        assert_eq!(first.width, second.width);
        assert_eq!(first.height, second.height);
        assert_eq!(first.rgba, second.rgba);
    }
}
