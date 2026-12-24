use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use anyhow::{Context, Result, bail};
use camino::{Utf8Path, Utf8PathBuf};
use hmr_protocol::PagePreviewArtifact;
use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId, Stream, dictionary};

use crate::{compiler::PageArtifactMeta, viewer_prefixed_path};

/// Where cross-page links of an extracted page lead.
#[derive(Clone, Copy)]
pub(crate) enum LinkTarget<'a> {
    /// The immutable full PDF next to the page's owner revision. A page with
    /// such links can only be reused while that PDF is byte-identical.
    Revision(&'a str),
    /// The latest published PDF, by destination name. Links of an unchanged page
    /// stay correct when other pages change.
    Latest,
}

pub(crate) struct ExtractionOptions<'a> {
    pub links: LinkTarget<'a>,
    /// The PDF came from a TeX engine run by latexd, whose page-level fonts are
    /// subsets of installed fonts under their original glyph names or indices.
    pub engine_fonts: bool,
    /// The document ends early, so links may lead to pages that are missing.
    pub partial: bool,
    /// Pages of the published revision that may still be referenced.
    pub previous: &'a [PageArtifactMeta],
}

/// Retain native painting and annotation appearance. Same-page destinations
/// remain local; cross-page GoTo links target the immutable original full PDF.
/// Links to missing names stay dead, as in the full PDF. Damaged destination
/// trees reject extraction for full-PDF passthrough.
#[cfg(test)]
pub(crate) fn extract_page_artifacts(
    pdf: &[u8],
    build_root: &Utf8Path,
    rev: u64,
    original_pdf_filename: &str,
) -> Result<(Vec<PageArtifactMeta>, Vec<PagePreviewArtifact>)> {
    extract_pages(
        pdf,
        build_root,
        rev,
        &ExtractionOptions {
            links: LinkTarget::Revision(original_pdf_filename),
            engine_fonts: false,
            partial: false,
            previous: &[],
        },
    )
}

pub(crate) fn extract_pages(
    pdf: &[u8],
    build_root: &Utf8Path,
    rev: u64,
    options: &ExtractionOptions<'_>,
) -> Result<(Vec<PageArtifactMeta>, Vec<PagePreviewArtifact>)> {
    if pdf.len() > 256 * 1024 * 1024 {
        bail!("external PDF exceeds the 256 MiB input budget");
    }
    let source = Document::load_mem_with_options(
        pdf,
        LoadOptions::with_max_decompressed_size(64 * 1024 * 1024),
    )?;
    if source.was_encrypted() || source.is_encrypted() {
        bail!("encrypted PDF page previews are unsupported");
    }
    let pages = source.get_pages();
    if pages.is_empty() || pages.len() > 4096 {
        bail!("external PDF must have between 1 and 4096 pages");
    }
    let (original_file, original_pdf_hash) = match options.links {
        LinkTarget::Revision(name) => {
            if name.is_empty() || name.contains(['/', '\\', '\0']) || matches!(name, "." | "..") {
                bail!("original PDF artifact must be a filename in the revision directory");
            }
            (format!("../{name}"), Some(blake3::hash(pdf)))
        }
        // Page artifacts are served from `/artifacts/rev/<rev>/pages/`.
        LinkTarget::Latest => ("../../../latest.pdf".to_owned(), None),
    };
    let page_indices = pages
        .values()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect::<BTreeMap<_, _>>();
    let mut destinations = NamedDestinations::read(&source, &page_indices)?;
    if options.partial {
        destinations.expect_later_pages(&source, pages[&1]);
    }
    let local_destinations = destinations.page_contexts();
    // These document-level dictionaries influence page painting even though
    // they are not reachable from the Page's Resources dictionary.
    let mut paint_context = Dictionary::new();
    for name in [b"OCProperties".as_slice(), b"OutputIntents", b"AcroForm"] {
        if let Ok(value) = source.catalog()?.get(name) {
            paint_context.set(name, value.clone());
        }
    }
    let page_dir = build_root.join(format!("rev-{rev}/pages"));
    fs::create_dir_all(&page_dir)?;
    let ids = pages.values().copied().collect::<Vec<_>>();
    // Pages are independent once the document is parsed.
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
    let chunk = ids.len().div_ceil(workers);
    let mut prepared = Vec::with_capacity(ids.len());
    std::thread::scope(|scope| -> Result<()> {
        let tasks = ids
            .chunks(chunk)
            .map(|ids| {
                let (source, page_indices, destinations) = (&source, &page_indices, &destinations);
                let (local_destinations, paint_context) = (&local_destinations, &paint_context);
                let original_file = &original_file;
                scope.spawn(move || {
                    ids.iter()
                        .map(|&id| {
                            prepare_page(
                                source,
                                id,
                                page_indices,
                                destinations,
                                local_destinations.get(&id),
                                paint_context,
                                original_file,
                                original_pdf_hash.as_ref(),
                                options.engine_fonts,
                            )
                        })
                        .collect::<Result<Vec<_>>>()
                })
            })
            .collect::<Vec<_>>();
        for task in tasks {
            let pages = task
                .join()
                .map_err(|_| anyhow::anyhow!("external page extraction panicked"))??;
            prepared.extend(pages);
        }
        Ok(())
    })?;

    let reusable = options
        .previous
        .iter()
        .filter(|page| build_root.join(&page.pdf_artifact_path).is_file())
        .map(|page| (page.page_id.as_str(), page))
        .collect::<BTreeMap<_, _>>();
    let mut occurrences = BTreeMap::<String, usize>::new();
    let mut metadata = Vec::new();
    let mut artifacts = Vec::new();
    let mut writes = Vec::new();
    for (index, page) in prepared.into_iter().enumerate() {
        let occurrence = occurrences.entry(page.content_hash.clone()).or_default();
        let page_id = format!("external-{}-{}", &page.content_hash[..24], *occurrence);
        *occurrence += 1;
        let relative = match reusable.get(page_id.as_str()) {
            Some(previous) if previous.content_hash == page.content_hash => {
                previous.pdf_artifact_path.clone()
            }
            _ => {
                let relative = Utf8PathBuf::from(format!("rev-{rev}/pages/{page_id}.pdf"));
                writes.push((
                    build_root.join(&relative),
                    page.id,
                    page.page,
                    page.overrides,
                    page.context,
                ));
                relative
            }
        };
        artifacts.push(PagePreviewArtifact {
            page_id: page_id.clone(),
            pdf_url: page_artifact_url(&relative),
            svg_url: None,
        });
        let [width, height] = page.size;
        metadata.push(PageArtifactMeta {
            page_id,
            index,
            line_count: 0,
            width_pt: width.round().max(1.0) as u32,
            height_pt: height.round().max(1.0) as u32,
            natural_size_pt: Some([width, height]),
            content_hash: page.content_hash,
            text_start_utf8: 0,
            text_end_utf8: 0,
            pdf_artifact_path: relative,
            source_spans: Vec::new(),
        });
    }
    let chunk = writes.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| -> Result<()> {
        let mut tasks = Vec::new();
        while !writes.is_empty() {
            let rest = writes.split_off(chunk.min(writes.len()));
            let batch = std::mem::replace(&mut writes, rest);
            let source = &source;
            tasks.push(scope.spawn(move || {
                batch
                    .into_iter()
                    .try_for_each(|(path, id, page, overrides, context)| {
                        write_page(source, &path, id, page, overrides, context)
                    })
            }));
        }
        for task in tasks {
            task.join()
                .map_err(|_| anyhow::anyhow!("external page export panicked"))??;
        }
        Ok(())
    })?;
    fs::write(
        build_root.join(format!("rev-{rev}/page-metadata.json")),
        serde_json::to_vec_pretty(&metadata)?,
    )?;
    Ok((metadata, artifacts))
}

/// `rev-<n>/pages/<id>.pdf` as served by the revision artifact route.
pub(crate) fn page_artifact_url(relative: &Utf8Path) -> String {
    let path = relative
        .as_str()
        .strip_prefix("rev-")
        .unwrap_or(relative.as_str());
    viewer_prefixed_path(&format!("/artifacts/rev/{path}"))
}

type Objects = BTreeMap<ObjectId, Object>;

struct PreparedPage {
    id: ObjectId,
    page: Dictionary,
    /// Rewritten annotations that keep their object identity.
    overrides: Objects,
    context: Dictionary,
    content_hash: String,
    size: [f64; 2],
}

#[allow(clippy::too_many_arguments)]
fn prepare_page(
    source: &Document,
    id: ObjectId,
    page_indices: &BTreeMap<ObjectId, usize>,
    destinations: &NamedDestinations,
    local_destinations: Option<&Dictionary>,
    paint_context: &Dictionary,
    original_file: &str,
    original_pdf_hash: Option<&blake3::Hash>,
    engine_fonts: bool,
) -> Result<PreparedPage> {
    let mut page = source.get_dictionary(id)?.clone();
    for name in [b"MediaBox".as_slice(), b"CropBox", b"Resources", b"Rotate"] {
        if let Some(value) = inherited(source, id, name)? {
            page.set(name, value);
        }
    }
    page.remove(b"Parent");
    let mut overrides = Objects::new();
    let remote_links = rewrite_annotations(
        source,
        &mut overrides,
        &mut page,
        id,
        page_indices,
        destinations,
        original_file,
    )?;
    // These number the pages and links of a tagged PDF. Without its structure they mean nothing,
    // and an edit changes those of all later pages.
    page.remove(b"StructParents");
    let mut context = paint_context.clone();
    if let Some(local) = local_destinations {
        for (key, value) in local.iter() {
            context.set(key.clone(), value.clone());
        }
    }
    let media = rect(source, page.get(b"MediaBox")?)?;
    let bounds = if let Ok(crop) = page.get(b"CropBox") {
        let crop = rect(source, crop)?;
        [
            media[0].max(crop[0]),
            media[1].max(crop[1]),
            media[2].min(crop[2]),
            media[3].min(crop[3]),
        ]
    } else {
        media
    };
    let unit = page
        .get(b"UserUnit")
        .ok()
        .map(|value| number(source, value))
        .transpose()?
        .unwrap_or(1.0);
    let rotate = page
        .get(b"Rotate")
        .ok()
        .map(|value| number(source, value))
        .transpose()?
        .unwrap_or(0.0);
    if unit <= 0.0 || rotate % 90.0 != 0.0 {
        bail!("invalid external PDF page units or rotation");
    }
    let (mut width, mut height) = (
        (bounds[2] - bounds[0]) * unit,
        (bounds[3] - bounds[1]) * unit,
    );
    if rotate.rem_euclid(180.0) == 90.0 {
        std::mem::swap(&mut width, &mut height);
    }
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > 32768.0
        || height > 32768.0
    {
        bail!("external PDF page geometry is outside the preview budget");
    }
    // A standalone page uses the same visible box for PDF and raster views.
    // Contents/resources remain the original engine's, without semantic relayout.
    for name in ["MediaBox", "CropBox"] {
        page.set(
            name,
            bounds.into_iter().map(Object::Real).collect::<Vec<_>>(),
        );
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"latexd-external-page-v3\0");
    let mut fonts = BTreeMap::new();
    let mut shared = BTreeSet::new();
    if engine_fonts && let Some(content) = page_content(source, &page) {
        fonts = engine_font_identities(source, &page, &content);
        if let Some((resources, dictionaries)) = own_resources(source, &page, &content) {
            page.set("Resources", resources);
            shared = dictionaries;
        }
    }
    let view = HashView {
        source,
        overrides: &overrides,
        fonts: &fonts,
        shared: &shared,
    };
    let mut seen = BTreeMap::from([(id, 0)]);
    hash_dictionary(&view, &page, &mut hasher, &mut seen, 0)?;
    hash_dictionary(&view, &context, &mut hasher, &mut seen, 0)?;
    if remote_links && let Some(original_pdf_hash) = original_pdf_hash {
        // A cached page's relative GoToR file refers to its artifact owner.
        // Reuse is safe only when that owner's full PDF has identical bytes.
        hasher.update(b"original-full-pdf\0");
        hasher.update(original_pdf_hash.as_bytes());
    }
    Ok(PreparedPage {
        id,
        page,
        overrides,
        context,
        content_hash: hasher.finalize().to_hex().to_string(),
        size: [width, height],
    })
}

/// Writes one page with only the objects it can reach.
fn write_page(
    source: &Document,
    path: &Utf8Path,
    id: ObjectId,
    mut page: Dictionary,
    mut overrides: Objects,
    context: Dictionary,
) -> Result<()> {
    let mut document = Document::with_version(source.version.clone());
    document.max_id = source.max_id;
    let mut queue = Vec::new();
    collect_references(&Object::Dictionary(page.clone()), &mut queue, 0)?;
    collect_references(&Object::Dictionary(context.clone()), &mut queue, 0)?;
    while let Some(reference) = queue.pop() {
        if reference == id || document.objects.contains_key(&reference) {
            continue;
        }
        let object = match overrides.remove(&reference) {
            Some(object) => object,
            None => match source.get_object(reference) {
                Ok(object) => object.clone(),
                Err(_) => continue, // A dangling reference reads as null.
            },
        };
        // Another page is only reachable through structure or parent links;
        // its content is not part of this page.
        let is_other_page = object
            .as_dict()
            .and_then(|dictionary| dictionary.get(b"Type"))
            .and_then(Object::as_name)
            .is_ok_and(|name| name == b"Page" || name == b"Pages");
        if is_other_page {
            continue;
        }
        collect_references(&object, &mut queue, 0)?;
        document.objects.insert(reference, object);
    }
    let pages_id = document.new_object_id();
    page.set("Parent", pages_id);
    document.objects.insert(id, Object::Dictionary(page));
    document.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![Object::Reference(id)], "Count" => 1
        }),
    );
    let mut catalog = context;
    catalog.set("Type", "Catalog");
    catalog.set("Pages", pages_id);
    let catalog = document.add_object(catalog);
    document.trailer = dictionary! {"Root" => catalog};
    document.renumber_objects();
    document
        .save(path)
        .map(|_| ())
        .context("failed to write external page PDF")
}

fn collect_references(object: &Object, found: &mut Vec<ObjectId>, depth: usize) -> Result<()> {
    if depth > 256 || found.len() > 1_000_000 {
        bail!("external PDF resource graph exceeds preview budget");
    }
    match object {
        Object::Reference(id) => found.push(*id),
        Object::Array(values) => {
            for value in values {
                collect_references(value, found, depth + 1)?;
            }
        }
        Object::Dictionary(dictionary) => {
            for (_, value) in dictionary.iter() {
                collect_references(value, found, depth + 1)?;
            }
        }
        Object::Stream(stream) => {
            for (_, value) in stream.dict.iter() {
                collect_references(value, found, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

struct NamedDestination {
    value: Object,
    page: ObjectId,
}

#[derive(Default)]
struct NamedDestinations {
    names: BTreeMap<Vec<u8>, NamedDestination>,
    legacy: BTreeMap<Vec<u8>, NamedDestination>,
    /// Unknown names belong to pages that the document does not contain yet.
    partial: bool,
}

impl NamedDestinations {
    /// Treats names without a destination like those on other pages. TeX
    /// engines make them point to the whole first page.
    fn expect_later_pages(&mut self, source: &Document, first: ObjectId) {
        self.partial = true;
        self.names.retain(|_, destination| {
            destination.page != first
                || !destination_array(source, &destination.value).is_ok_and(|values| {
                    values.len() == 2 && values[1].as_name().is_ok_and(|view| view == b"Fit")
                })
        });
    }

    fn read(source: &Document, pages: &BTreeMap<ObjectId, usize>) -> Result<Self> {
        let mut result = Self::default();
        let mut values = BTreeMap::new();
        let catalog = source.catalog()?;
        if let Ok(names) = catalog.get(b"Names") {
            let names = source.dereference(names)?.1.as_dict()?;
            if let Ok(tree) = names.get(b"Dests") {
                collect_destination_names(source, tree, &mut values, &mut BTreeSet::new(), 0)?;
            }
        }
        for (name, value) in values {
            let page = destination_page(source, &value, pages)?;
            result.names.insert(name, NamedDestination { value, page });
        }
        if let Ok(legacy) = catalog.get(b"Dests") {
            for (name, value) in source.dereference(legacy)?.1.as_dict()?.iter() {
                if result.names.len() + result.legacy.len() >= 100_000 {
                    bail!("external PDF destination entry budget exceeded");
                }
                let page = destination_page(source, value, pages)?;
                result.legacy.insert(
                    name.clone(),
                    NamedDestination {
                        value: value.clone(),
                        page,
                    },
                );
            }
        }
        Ok(result)
    }

    fn page_contexts(&self) -> BTreeMap<ObjectId, Dictionary> {
        let mut names = BTreeMap::<ObjectId, Vec<Object>>::new();
        let mut legacy = BTreeMap::<ObjectId, Dictionary>::new();
        for (name, destination) in &self.names {
            names.entry(destination.page).or_default().extend([
                Object::string_literal(name.clone()),
                destination.value.clone(),
            ]);
        }
        for (name, destination) in &self.legacy {
            legacy
                .entry(destination.page)
                .or_default()
                .set(name.clone(), destination.value.clone());
        }
        let mut contexts = BTreeMap::<ObjectId, Dictionary>::new();
        for (page, entries) in names {
            contexts.entry(page).or_default().set(
                "Names",
                dictionary! {"Dests" => dictionary! {"Names" => entries}},
            );
        }
        for (page, entries) in legacy {
            contexts.entry(page).or_default().set("Dests", entries);
        }
        contexts
    }
}

fn collect_destination_names(
    source: &Document,
    tree: &Object,
    names: &mut BTreeMap<Vec<u8>, Object>,
    visited: &mut BTreeSet<ObjectId>,
    depth: usize,
) -> Result<()> {
    if depth > 128 || visited.len() > 100_000 {
        bail!("external PDF destination name tree budget exceeded");
    }
    if let Object::Reference(id) = tree {
        if !visited.insert(*id) {
            bail!("cyclic or repeated external PDF destination name tree node");
        }
    }
    let tree = source.dereference(tree)?.1.as_dict()?;
    if let Ok(kids) = tree.get(b"Kids") {
        for child in source.dereference(kids)?.1.as_array()? {
            collect_destination_names(source, child, names, visited, depth + 1)?;
        }
    }
    if let Ok(entries) = tree.get(b"Names") {
        let entries = source.dereference(entries)?.1.as_array()?;
        if entries.len() % 2 != 0 {
            bail!("invalid external PDF destination name pairs");
        }
        for pair in entries.chunks_exact(2) {
            if names.len() >= 100_000 {
                bail!("external PDF destination entry budget exceeded");
            }
            if names
                .insert(pair[0].as_str()?.to_vec(), pair[1].clone())
                .is_some()
            {
                bail!("duplicate external PDF named destination");
            }
        }
    }
    Ok(())
}

fn destination_array<'a>(source: &'a Document, destination: &'a Object) -> Result<&'a Vec<Object>> {
    let mut destination = source.dereference(destination)?.1;
    if let Object::Dictionary(dictionary) = destination {
        destination = source.dereference(dictionary.get(b"D")?)?.1;
    }
    let values = destination.as_array()?;
    if values.len() < 2 {
        bail!("external PDF destination needs a page and view");
    }
    Ok(values)
}

fn destination_page(
    source: &Document,
    destination: &Object,
    pages: &BTreeMap<ObjectId, usize>,
) -> Result<ObjectId> {
    let page = destination_array(source, destination)?[0].as_reference()?;
    if !pages.contains_key(&page) {
        bail!("external PDF destination refers to a page outside its page tree");
    }
    Ok(page)
}

/// Returns a remote destination only when its target is another original page.
fn remote_destination(
    source: &Document,
    value: &Object,
    page: ObjectId,
    pages: &BTreeMap<ObjectId, usize>,
    named: &NamedDestinations,
) -> Result<Option<Object>> {
    let value = source.dereference(value)?.1;
    let named_value = match value {
        Object::Name(name) => Some(named.legacy.get(name)),
        Object::String(name, _) => Some(named.names.get(name)),
        _ => None,
    };
    if let Some(destination) = named_value {
        let is_remote = match destination {
            Some(destination) => destination.page != page,
            // A link to a missing name leads nowhere in the original PDF
            // either, so it can stay as it is.
            None => named.partial,
        };
        return Ok(is_remote.then(|| value.clone()));
    }
    let target = destination_page(source, value, pages)?;
    if target == page {
        return Ok(None);
    }
    let mut values = destination_array(source, value)?.clone();
    values[0] = Object::Integer(pages[&target] as i64);
    Ok(Some(Object::Array(values)))
}

fn remote_file_spec(path: &str) -> Dictionary {
    let mut unicode = vec![0xfe, 0xff];
    unicode.extend(path.encode_utf16().flat_map(u16::to_be_bytes));
    dictionary! {"Type" => "Filespec", "F" => Object::string_literal(path), "UF" => Object::string_literal(unicode)}
}

fn rewrite_action(
    source: &Document,
    action: &Object,
    page: ObjectId,
    pages: &BTreeMap<ObjectId, usize>,
    named: &NamedDestinations,
    original_file: &str,
    depth: usize,
    actions: &mut usize,
) -> Result<(Object, bool)> {
    *actions += 1;
    if depth > 128 || *actions > 100_000 {
        bail!("external PDF annotation action graph exceeds preview budget");
    }
    let mut action = source.dereference(action)?.1.as_dict()?.clone();
    // In a tagged PDF, a link also names its target in the structure of the whole document.
    action.remove(b"SD");
    let mut remote = false;
    if action.get(b"S").and_then(Object::as_name).ok() == Some(b"GoTo") {
        if let Some(destination) =
            remote_destination(source, action.get(b"D")?, page, pages, named)?
        {
            action.set("S", "GoToR");
            action.set("F", remote_file_spec(original_file));
            action.set("D", destination);
            remote = true;
        }
    }
    if let Ok(next) = action.get(b"Next") {
        let next = source.dereference(next)?.1;
        let replacement = if let Object::Array(next) = next {
            let mut rewritten = Vec::with_capacity(next.len());
            for next in next {
                let (next, changed) = rewrite_action(
                    source,
                    next,
                    page,
                    pages,
                    named,
                    original_file,
                    depth + 1,
                    actions,
                )?;
                remote |= changed;
                rewritten.push(next);
            }
            Object::Array(rewritten)
        } else {
            let (next, changed) = rewrite_action(
                source,
                next,
                page,
                pages,
                named,
                original_file,
                depth + 1,
                actions,
            )?;
            remote |= changed;
            next
        };
        action.set("Next", replacement);
    }
    Ok((Object::Dictionary(action), remote))
}

fn rewrite_additional_actions(
    source: &Document,
    target: &mut Dictionary,
    page: ObjectId,
    pages: &BTreeMap<ObjectId, usize>,
    named: &NamedDestinations,
    original_file: &str,
    actions: &mut usize,
) -> Result<bool> {
    let Ok(additional) = target.get(b"AA") else {
        return Ok(false);
    };
    let mut additional = source.dereference(additional)?.1.as_dict()?.clone();
    let keys = additional
        .iter()
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    let mut remote = false;
    for key in keys {
        let (action, changed) = rewrite_action(
            source,
            additional.get(&key)?,
            page,
            pages,
            named,
            original_file,
            0,
            actions,
        )?;
        remote |= changed;
        additional.set(key, action);
    }
    target.set("AA", additional);
    Ok(remote)
}

fn rewrite_annotations(
    source: &Document,
    overrides: &mut Objects,
    page: &mut Dictionary,
    page_id: ObjectId,
    pages: &BTreeMap<ObjectId, usize>,
    named: &NamedDestinations,
    original_file: &str,
) -> Result<bool> {
    let mut actions = 0;
    let mut remote = rewrite_additional_actions(
        source,
        page,
        page_id,
        pages,
        named,
        original_file,
        &mut actions,
    )?;
    let Ok(annotations) = page.get(b"Annots") else {
        return Ok(remote);
    };
    let annotations = source.dereference(annotations)?.1.as_array()?.clone();
    if annotations.len() > 100_000 {
        bail!("external PDF annotation count exceeds preview budget");
    }
    let mut rewritten = Vec::with_capacity(annotations.len());
    for original in annotations {
        let (annotation_id, annotation) = source.dereference(&original)?;
        let mut annotation = annotation.as_dict()?.clone();
        annotation.remove(b"StructParent");
        if let Ok(destination) = annotation.get(b"Dest") {
            if annotation.get(b"A").is_ok() {
                bail!("external PDF annotation has ambiguous Dest and A entries");
            }
            if let Some(destination) =
                remote_destination(source, destination, page_id, pages, named)?
            {
                annotation.remove(b"Dest");
                annotation.set("A", dictionary! {"S" => "GoToR", "F" => remote_file_spec(original_file), "D" => destination});
                remote = true;
            }
        }
        if let Ok(action) = annotation.get(b"A") {
            let (action, changed) = rewrite_action(
                source,
                action,
                page_id,
                pages,
                named,
                original_file,
                0,
                &mut actions,
            )?;
            remote |= changed;
            annotation.set("A", action);
        }
        remote |= rewrite_additional_actions(
            source,
            &mut annotation,
            page_id,
            pages,
            named,
            original_file,
            &mut actions,
        )?;
        if let Some(id) = annotation_id {
            // AcroForm Fields may reference this same widget. Retain object
            // identity so the field tree and Page Annots observe one action.
            overrides.insert(id, Object::Dictionary(annotation));
            rewritten.push(original);
        } else {
            rewritten.push(Object::Dictionary(annotation));
        }
    }
    page.set("Annots", rewritten);
    Ok(remote)
}

fn inherited(source: &Document, id: ObjectId, key: &[u8]) -> Result<Option<Object>> {
    let mut current = id;
    let mut seen = BTreeSet::new();
    while seen.insert(current) {
        let dict = source.get_dictionary(current)?;
        if let Ok(value) = dict.get(key) {
            return Ok(Some(value.clone()));
        }
        let Ok(parent) = dict.get(b"Parent") else {
            return Ok(None);
        };
        current = parent.as_reference()?;
    }
    bail!("cyclic PDF page inheritance")
}

fn number(source: &Document, value: &Object) -> Result<f64> {
    let (_, value) = source.dereference(value)?;
    let result = match value {
        Object::Integer(v) => *v as f64,
        Object::Real(v) => *v,
        _ => bail!("invalid PDF number"),
    };
    if !result.is_finite() {
        bail!("nonfinite PDF number");
    }
    Ok(result)
}

fn rect(source: &Document, value: &Object) -> Result<[f64; 4]> {
    let (_, value) = source.dereference(value)?;
    let values = value.as_array()?;
    if values.len() != 4 {
        bail!("invalid PDF page box");
    }
    Ok([
        number(source, &values[0])?,
        number(source, &values[1])?,
        number(source, &values[2])?,
        number(source, &values[3])?,
    ])
}

struct HashView<'a> {
    source: &'a Document,
    overrides: &'a Objects,
    /// Fonts with an identity that survives re-subsetting.
    fonts: &'a BTreeMap<ObjectId, blake3::Hash>,
    /// Resource dictionaries that every page of the document refers to.
    shared: &'a BTreeSet<ObjectId>,
}

/// Hash reachable paint/resource data by traversal identity, not original PDF
/// object numbering. Extra annotation/metadata changes can cause conservative
/// misses; omitted font/image/graphics state must never create a false hit.
fn hash_object(
    view: &HashView<'_>,
    object: &Object,
    hash: &mut blake3::Hasher,
    seen: &mut BTreeMap<ObjectId, u64>,
    depth: usize,
) -> Result<()> {
    if depth > 256 || seen.len() > 100_000 {
        bail!("external PDF resource graph exceeds preview budget");
    }
    match object {
        Object::Reference(id) => {
            if let Some(index) = seen.get(id) {
                hash.update(b"ref");
                hash.update(&index.to_le_bytes());
            } else {
                let index = seen.len() as u64;
                seen.insert(*id, index);
                if let Some(identity) = view.fonts.get(id) {
                    hash.update(b"engine-font");
                    hash.update(identity.as_bytes());
                    return Ok(());
                }
                hash.update(b"object");
                let object = match view.overrides.get(id) {
                    Some(object) => object,
                    // Figures can refer to an object that they do not have, which reads as null.
                    None => view.source.get_object(*id).unwrap_or(&Object::Null),
                };
                hash_object(view, object, hash, seen, depth + 1)?;
            }
        }
        Object::Array(values) => {
            hash.update(b"array");
            hash.update(&(values.len() as u64).to_le_bytes());
            for value in values {
                hash_object(view, value, hash, seen, depth + 1)?;
            }
        }
        Object::Dictionary(dict) => hash_dictionary(view, dict, hash, seen, depth)?,
        Object::Stream(stream) => {
            hash.update(b"stream");
            // Preserve filter/decoding metadata with encoded bytes. Different
            // compression can miss, but identical compressed bytes are unambiguous.
            match own_form_resources(view, stream) {
                Some(dictionary) => hash_dictionary(view, &dictionary, hash, seen, depth)?,
                None => hash_dictionary(view, &stream.dict, hash, seen, depth)?,
            }
            hash.update(&(stream.content.len() as u64).to_le_bytes());
            hash.update(&stream.content);
        }
        Object::Null => {
            hash.update(b"null");
        }
        Object::Boolean(value) => {
            hash.update(if *value { b"true" } else { b"false" });
        }
        Object::Integer(value) => {
            hash.update(b"integer");
            hash.update(&value.to_le_bytes());
        }
        Object::Real(value) => {
            hash.update(b"real");
            hash.update(&value.to_bits().to_le_bytes());
        }
        Object::Name(value) => {
            hash.update(b"name");
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value);
        }
        Object::String(value, _) => {
            hash.update(b"string");
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value);
        }
    }
    Ok(())
}

fn hash_dictionary(
    view: &HashView<'_>,
    dict: &Dictionary,
    hash: &mut blake3::Hasher,
    seen: &mut BTreeMap<ObjectId, u64>,
    depth: usize,
) -> Result<()> {
    hash.update(b"dictionary");
    let entries = dict.iter().collect::<BTreeMap<_, _>>();
    hash.update(&(entries.len() as u64).to_le_bytes());
    for (key, value) in entries {
        hash.update(&(key.len() as u64).to_le_bytes());
        hash.update(key);
        hash_object(view, value, hash, seen, depth + 1)?;
    }
    Ok(())
}

/// The decoded instructions that paint a page.
fn page_content(source: &Document, page: &Dictionary) -> Option<Vec<u8>> {
    let contents = page.get(b"Contents").ok()?;
    let streams = match source.dereference(contents).ok()?.1 {
        Object::Array(streams) => streams.clone(),
        stream => vec![stream.clone()],
    };
    let mut content = Vec::new();
    for stream in &streams {
        content.extend(stream_content(
            source.dereference(stream).ok()?.1.as_stream().ok()?,
        )?);
        content.push(b'\n');
    }
    Some(content)
}

fn stream_content(stream: &Stream) -> Option<Vec<u8>> {
    match stream.decompressed_content() {
        Ok(bytes) => Some(bytes),
        Err(_) if stream.dict.get(b"Filter").is_err() => Some(stream.content.clone()),
        Err(_) => None,
    }
}

/// Resources that packages collect for the whole document and attach to every
/// page, such as the opacities, patterns and shadings of all TikZ pictures.
const SHARED_RESOURCES: [&[u8]; 6] = [
    b"ExtGState",
    b"Pattern",
    b"ColorSpace",
    b"Shading",
    b"XObject",
    b"Properties",
];

/// The page's resources without those its content never names, and the
/// dictionaries they were taken from. A resource can only be used by name, so
/// the page paints the same without the others.
fn own_resources(
    source: &Document,
    page: &Dictionary,
    content: &[u8],
) -> Option<(Dictionary, BTreeSet<ObjectId>)> {
    let resources = source.dereference(page.get(b"Resources").ok()?).ok()?.1;
    let resources = resources.as_dict().ok()?;
    // A form without resources uses those of the page.
    if forms_inherit_resources(source, resources, &mut BTreeSet::new())? {
        return None;
    }
    let shared = SHARED_RESOURCES
        .iter()
        .filter_map(|category| resources.get(category).ok()?.as_reference().ok())
        .collect();
    Some((named_resources(source, resources, content), shared))
}

/// The same for a form that refers to the document-wide dictionaries itself.
fn own_form_resources(view: &HashView<'_>, stream: &Stream) -> Option<Dictionary> {
    if view.shared.is_empty() {
        return None;
    }
    let resources = view.source.dereference(stream.dict.get(b"Resources").ok()?);
    let resources = resources.ok()?.1.as_dict().ok()?;
    let refers = SHARED_RESOURCES.iter().any(|category| {
        resources
            .get(category)
            .and_then(Object::as_reference)
            .is_ok_and(|id| view.shared.contains(&id))
    });
    if !refers {
        return None;
    }
    let mut dictionary = stream.dict.clone();
    dictionary.set(
        "Resources",
        named_resources(view.source, resources, &stream_content(stream)?),
    );
    Some(dictionary)
}

fn named_resources(source: &Document, resources: &Dictionary, content: &[u8]) -> Dictionary {
    let names = names_in(content);
    let mut result = resources.clone();
    for category in SHARED_RESOURCES {
        let Some(entries) = resources
            .get(category)
            .and_then(|entries| source.dereference(entries))
            .and_then(|(_, entries)| entries.as_dict())
            .ok()
        else {
            continue;
        };
        let mut used = Dictionary::new();
        for (name, value) in entries.iter() {
            // Default color spaces apply without being named.
            if names.contains(name.as_slice()) || name.starts_with(b"Default") {
                used.set(name.clone(), value.clone());
            }
        }
        result.set(category, used);
    }
    result
}

/// Everything in `content` that could be a name, wherever it occurs.
fn names_in(content: &[u8]) -> BTreeSet<Vec<u8>> {
    let mut names = BTreeSet::new();
    let mut rest = content;
    while let Some(start) = rest.iter().position(|byte| *byte == b'/') {
        rest = &rest[start + 1..];
        let length = rest
            .iter()
            .position(|byte| b"()<>[]{}/% \t\r\n\x0c\0".contains(byte))
            .unwrap_or(rest.len());
        let mut name = Vec::with_capacity(length);
        let mut position = 0;
        while position < length {
            let digit = |offset: usize| (*rest[..length].get(offset)? as char).to_digit(16);
            let escaped = (rest[position] == b'#')
                .then(|| Some(digit(position + 1)? * 16 + digit(position + 2)?))
                .flatten();
            name.push(escaped.map_or(rest[position], |value| value as u8));
            position += if escaped.is_some() { 3 } else { 1 };
        }
        names.insert(name);
        rest = &rest[length..];
    }
    names
}

/// `None` if the resources are too damaged to tell.
fn forms_inherit_resources(
    source: &Document,
    resources: &Dictionary,
    visited: &mut BTreeSet<ObjectId>,
) -> Option<bool> {
    let Ok(forms) = resources.get(b"XObject") else {
        return Some(false);
    };
    for (_, form) in source.dereference(forms).ok()?.1.as_dict().ok()?.iter() {
        let (id, form) = source.dereference(form).ok()?;
        if id.is_some_and(|id| !visited.insert(id)) {
            continue;
        }
        let form = &form.as_stream().ok()?.dict;
        if form.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Form") {
            continue;
        }
        let Ok(resources) = form.get(b"Resources") else {
            return Some(true);
        };
        let resources = source.dereference(resources).ok()?.1.as_dict().ok()?;
        if visited.len() > 10_000 || forms_inherit_resources(source, resources, visited)? {
            return Some(true);
        }
    }
    Some(false)
}

/// Engines embed one subset per font and document, so adding a glyph anywhere
/// rewrites the font object of every page. Identify a page's own fonts by what
/// this page can paint with them: the installed font's name, and the glyph and
/// width behind each code the page uses. Fonts this cannot be shown for, and all
/// fonts inside included figures, keep their exact object hash.
fn engine_font_identities(
    source: &Document,
    page: &Dictionary,
    content: &[u8],
) -> BTreeMap<ObjectId, blake3::Hash> {
    let mut identities = BTreeMap::new();
    let Some(fonts) = page
        .get(b"Resources")
        .and_then(|resources| source.dereference(resources))
        .and_then(|(_, resources)| resources.as_dict())
        .and_then(|resources| resources.get(b"Font"))
        .and_then(|fonts| source.dereference(fonts))
        .and_then(|(_, fonts)| fonts.as_dict())
        .ok()
    else {
        return identities;
    };
    let Some(used) = used_font_codes(content) else {
        return identities;
    };
    for (name, font) in fonts.iter() {
        let Object::Reference(id) = font else {
            continue;
        };
        let codes = used.get(name.as_slice()).copied().unwrap_or([false; 256]);
        if let Ok(dictionary) = source.get_dictionary(*id)
            && let Some(identity) = engine_font_identity(source, dictionary, &codes)
        {
            identities.insert(*id, identity);
        }
    }
    identities
}

fn engine_font_identity(
    source: &Document,
    font: &Dictionary,
    codes: &[bool; 256],
) -> Option<blake3::Hash> {
    let subtype = font.get(b"Subtype").and_then(Object::as_name).ok()?;
    let name = font.get(b"BaseFont").and_then(Object::as_name).ok()?;
    let name = match name {
        [tag @ .., _] if tag.len() > 6 && name[6] == b'+' => &name[7..],
        _ => name,
    };
    let mut hash = blake3::Hasher::new();
    hash.update(subtype);
    hash.update(b"\0");
    hash.update(name);
    hash.update(b"\0");
    match subtype {
        b"Type1" | b"TrueType" => {
            let glyphs = match font.get(b"Encoding") {
                Ok(encoding) => match source.dereference(encoding).ok()?.1 {
                    Object::Name(encoding) => {
                        hash.update(encoding);
                        None
                    }
                    Object::Dictionary(encoding) => {
                        let mut glyphs: [Option<&[u8]>; 256] = [None; 256];
                        let differences = encoding.get(b"Differences").ok()?;
                        let mut code = 0usize;
                        for entry in source.dereference(differences).ok()?.1.as_array().ok()? {
                            match entry {
                                Object::Integer(next) => code = usize::try_from(*next).ok()?,
                                Object::Name(glyph) => {
                                    *glyphs.get_mut(code)? = Some(glyph);
                                    code += 1;
                                }
                                _ => return None,
                            }
                        }
                        Some(glyphs)
                    }
                    _ => return None,
                },
                // The installed Type 1 program's own encoding.
                Err(_) if subtype == b"Type1" => None,
                Err(_) => return None,
            };
            let first = font.get(b"FirstChar").and_then(Object::as_i64).ok()?;
            let widths = source
                .dereference(font.get(b"Widths").ok()?)
                .ok()?
                .1
                .as_array()
                .ok()?;
            for code in (0..256usize).filter(|code| codes[*code]) {
                hash.update(&[code as u8]);
                if let Some(glyphs) = &glyphs {
                    hash.update(glyphs[code]?);
                }
                hash.update(b"\0");
                let width = usize::try_from(code as i64 - first)
                    .ok()
                    .and_then(|index| widths.get(index))?;
                hash.update(&number(source, width).ok()?.to_bits().to_le_bytes());
            }
        }
        // Codes are glyph indices of the complete installed font.
        b"Type0" => {
            let encoding = font.get(b"Encoding").and_then(Object::as_name).ok()?;
            if !matches!(encoding, b"Identity-H" | b"Identity-V") {
                return None;
            }
            hash.update(encoding);
        }
        _ => return None,
    }
    Some(hash.finalize())
}

/// Codes shown with each page font, or `None` when the stream uses constructs
/// this scan does not follow.
fn used_font_codes(content: &[u8]) -> Option<BTreeMap<Vec<u8>, [bool; 256]>> {
    let mut used = BTreeMap::<Vec<u8>, [bool; 256]>::new();
    let mut font: Option<Vec<u8>> = None;
    let mut saved = Vec::new();
    let mut name: Option<&[u8]> = None;
    let mut position = 0;
    let is_delimiter =
        |byte: u8| b"()<>[]{}/%".contains(&byte) || byte.is_ascii_whitespace() || byte == 0;
    while let Some(&byte) = content.get(position) {
        position += 1;
        match byte {
            b'%' => {
                while content
                    .get(position)
                    .is_some_and(|byte| !b"\r\n".contains(byte))
                {
                    position += 1;
                }
            }
            b'(' => {
                let codes = used.entry(font.clone()?).or_insert([false; 256]);
                let mut depth = 1;
                while depth > 0 {
                    let mut code = *content.get(position)?;
                    position += 1;
                    match code {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        b'\\' => {
                            let escaped = *content.get(position)?;
                            position += 1;
                            code = match escaped {
                                b'n' => b'\n',
                                b'r' => b'\r',
                                b't' => b'\t',
                                b'b' => 8,
                                b'f' => 12,
                                b'0'..=b'7' => {
                                    let mut value = u32::from(escaped - b'0');
                                    for _ in 0..2 {
                                        match content.get(position) {
                                            Some(digit @ b'0'..=b'7') => {
                                                value = value * 8 + u32::from(digit - b'0');
                                                position += 1;
                                            }
                                            _ => break,
                                        }
                                    }
                                    value as u8
                                }
                                b'\r' => {
                                    if content.get(position) == Some(&b'\n') {
                                        position += 1;
                                    }
                                    continue;
                                }
                                b'\n' => continue,
                                other => other,
                            };
                        }
                        _ => {}
                    }
                    codes[usize::from(code)] = true;
                }
            }
            b'<' if content.get(position) == Some(&b'<') => position += 1,
            b'<' => {
                let codes = used.entry(font.clone()?).or_insert([false; 256]);
                let mut pending = None;
                loop {
                    let digit = *content.get(position)?;
                    position += 1;
                    if digit == b'>' {
                        break;
                    }
                    let Some(value) = (digit as char).to_digit(16) else {
                        continue;
                    };
                    match pending.take() {
                        None => pending = Some(value),
                        Some(high) => codes[(high * 16 + value) as usize] = true,
                    }
                }
                if let Some(high) = pending {
                    codes[(high * 16) as usize] = true;
                }
            }
            b'/' => {
                let start = position;
                while content
                    .get(position)
                    .is_some_and(|byte| !is_delimiter(*byte))
                {
                    position += 1;
                }
                name = Some(&content[start..position]);
            }
            byte if is_delimiter(byte) => {}
            _ => {
                let start = position - 1;
                while content
                    .get(position)
                    .is_some_and(|byte| !is_delimiter(*byte))
                {
                    position += 1;
                }
                match &content[start..position] {
                    b"Tf" => font = Some(name.take()?.to_vec()),
                    b"q" => saved.push(font.clone()),
                    b"Q" => font = saved.pop()?,
                    // Inline image data and graphics state fonts are not scanned.
                    b"BI" => return None,
                    _ => {}
                }
            }
        }
    }
    Some(used)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_page_hash_preserves_binary_strings_and_names() {
        let source = Document::new();
        let hash = |object| {
            let mut hash = blake3::Hasher::new();
            let view = HashView {
                source: &source,
                overrides: &Objects::new(),
                fonts: &BTreeMap::new(),
                shared: &BTreeSet::new(),
            };
            hash_object(&view, &object, &mut hash, &mut BTreeMap::new(), 0).unwrap();
            hash.finalize()
        };
        assert_ne!(
            hash(Object::Name(vec![0xfe])),
            hash(Object::Name(vec![0xff]))
        );
        assert_ne!(
            hash(Object::string_literal(vec![0xfe])),
            hash(Object::string_literal(vec![0xff]))
        );
        assert_ne!(
            hash(Object::Name(b"same".to_vec())),
            hash(Object::string_literal("same"))
        );
    }

    #[test]
    fn external_pages_preserve_and_hash_optional_content_visibility() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let mut source = fixture();
        let layer = source
            .add_object(dictionary! {"Type" => "OCG", "Name" => Object::string_literal("layer")});
        let properties = dictionary! {"OCGs" => vec![Object::Reference(layer)],
        "D" => dictionary! {"OFF" => vec![Object::Reference(layer)]}};
        source
            .catalog_mut()
            .unwrap()
            .set("OCProperties", properties);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (first, _) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        let standalone = Document::load(root.join(&first[0].pdf_artifact_path)).unwrap();
        let props = standalone
            .catalog()
            .unwrap()
            .get(b"OCProperties")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(
            props
                .get(b"D")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"OFF")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        source
            .catalog_mut()
            .unwrap()
            .get_mut(b"OCProperties")
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("D", dictionary! {"ON" => vec![Object::Reference(layer)]});
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (second, _) = extract_page_artifacts(&bytes, root, 2, "main.pdf").unwrap();
        assert_ne!(first[0].content_hash, second[0].content_hash);
    }

    fn fixture() -> Document {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"}}});
        let mut kids = Vec::new();
        for text in ["Alpha", "Bravo"] {
            let content = doc.add_object(Stream::new(
                Dictionary::new(),
                format!("BT /F1 12 Tf 10 20 Td ({text}) Tj ET").into_bytes(),
            ));
            kids.push(Object::Reference(doc.add_object(
                dictionary! {"Type" => "Page", "Parent" => pages, "Contents" => content},
            )));
        }
        doc.objects.insert(pages, Object::Dictionary(dictionary! {"Type" => "Pages", "Count" => 2, "Kids" => kids, "MediaBox" => vec![0.into(),0.into(),400.into(),300.into()], "Resources" => resources}));
        let root = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        doc.trailer.set("Root", root);
        doc
    }

    #[test]
    fn external_pages_preserve_page_local_named_destinations_from_kids_and_legacy_catalogs() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let page_ids = source.get_pages().values().copied().collect::<Vec<_>>();
        let mut leaves = Vec::new();
        let mut legacy = Dictionary::new();
        for (index, page_id) in page_ids.iter().enumerate() {
            let name = format!("named-{index}");
            let legacy_name = format!("legacy-{index}");
            let destination = vec![
                Object::Reference(*page_id),
                Object::Name(b"XYZ".to_vec()),
                Object::Integer(10),
                Object::Integer(200),
                Object::Null,
            ];
            let value = source.add_object(dictionary! {"D" => destination.clone()});
            leaves.push(Object::Reference(source.add_object(dictionary! {
                "Names" => vec![Object::string_literal(name.clone()), Object::Reference(value)]
            })));
            legacy.set(legacy_name.as_bytes(), Object::Array(destination));
            source.get_dictionary_mut(*page_id).unwrap().set("Annots", vec![
                Object::Dictionary(dictionary! {"Type" => "Annot", "Subtype" => "Link",
                    "Rect" => vec![0.into(),0.into(),10.into(),10.into()], "Dest" => Object::string_literal(name)}),
                Object::Dictionary(dictionary! {"Type" => "Annot", "Subtype" => "Link",
                    "Rect" => vec![10.into(),0.into(),20.into(),10.into()],
                    "A" => dictionary! {"S" => "GoTo", "D" => Object::Name(legacy_name.into_bytes())}}),
                Object::Dictionary(dictionary! {"Type" => "Annot", "Subtype" => "Link",
                    "Rect" => vec![20.into(),0.into(),30.into(),10.into()],
                    "Dest" => Object::string_literal(format!("named-{}", 1 - index))}),
            ]);
        }
        let subtree = source.add_object(dictionary! {"Kids" => leaves});
        let tree = source.add_object(dictionary! {"Kids" => vec![Object::Reference(subtree)]});
        let names = source.add_object(dictionary! {"Dests" => tree});
        let legacy = source.add_object(legacy);
        source.catalog_mut().unwrap().set("Names", names);
        source.catalog_mut().unwrap().set("Dests", legacy);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (pages, _) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        for (index, page) in pages.iter().enumerate() {
            let extracted = Document::load(root.join(&page.pdf_artifact_path)).unwrap();
            let extracted_pages = extracted.get_pages();
            assert_eq!(extracted_pages.len(), 1);
            let page_id = extracted_pages[&1];
            let names = extracted
                .catalog()
                .unwrap()
                .get(b"Names")
                .expect("named destinations retained")
                .as_dict()
                .unwrap();
            let tree = names.get(b"Dests").unwrap().as_dict().unwrap();
            let entries = tree.get(b"Names").unwrap().as_array().unwrap();
            assert_eq!(
                entries.len(),
                2,
                "cross-page names are not exported as local targets"
            );
            assert_eq!(
                entries[0].as_str().unwrap(),
                format!("named-{index}").as_bytes()
            );
            let dest = extracted
                .dereference(&entries[1])
                .unwrap()
                .1
                .as_dict()
                .unwrap()
                .get(b"D")
                .unwrap()
                .as_array()
                .unwrap();
            assert_eq!(dest[0].as_reference().unwrap(), page_id);
            assert_eq!(dest[1].as_name().unwrap(), b"XYZ");
            assert_eq!(dest[2].as_i64().unwrap(), 10);
            assert_eq!(dest[3].as_i64().unwrap(), 200);
            let legacy = extracted
                .catalog()
                .unwrap()
                .get(b"Dests")
                .unwrap()
                .as_dict()
                .unwrap();
            assert_eq!(legacy.len(), 1);
            assert_eq!(
                legacy
                    .get(format!("legacy-{index}").as_bytes())
                    .unwrap()
                    .as_array()
                    .unwrap()[0]
                    .as_reference()
                    .unwrap(),
                page_id
            );
            let annotations = extracted
                .get_dictionary(page_id)
                .unwrap()
                .get(b"Annots")
                .unwrap()
                .as_array()
                .unwrap();
            assert_eq!(
                annotations.len(),
                3,
                "annotation paint and actions remain native"
            );
            assert!(annotations[0].as_dict().unwrap().get(b"Dest").is_ok());
            assert_eq!(
                annotations[1]
                    .as_dict()
                    .unwrap()
                    .get(b"A")
                    .unwrap()
                    .as_dict()
                    .unwrap()
                    .get(b"S")
                    .unwrap()
                    .as_name()
                    .unwrap(),
                b"GoTo"
            );
            let remote = annotations[2]
                .as_dict()
                .unwrap()
                .get(b"A")
                .unwrap()
                .as_dict()
                .unwrap();
            assert_eq!(remote.get(b"S").unwrap().as_name().unwrap(), b"GoToR");
            assert_eq!(
                remote.get(b"D").unwrap().as_str().unwrap(),
                format!("named-{}", 1 - index).as_bytes()
            );
            assert_eq!(
                remote
                    .get(b"F")
                    .unwrap()
                    .as_dict()
                    .unwrap()
                    .get(b"F")
                    .unwrap()
                    .as_str()
                    .unwrap(),
                b"../main.pdf"
            );
        }
    }

    #[test]
    fn external_cross_page_links_target_original_pdf_and_invalidate_with_its_content() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let ids = source.get_pages();
        let destination = source.add_object(vec![
            Object::Reference(ids[&2]),
            Object::Name(b"FitH".to_vec()),
            200.into(),
        ]);
        source
            .catalog_mut()
            .unwrap()
            .set("Dests", dictionary! {"target" => destination});
        let annotation = dictionary! {"Type" => "Annot", "Subtype" => "Link",
        "Rect" => vec![1.into(),2.into(),30.into(),40.into()],
        "Border" => vec![0.into(),0.into(),3.into()],
        "Dest" => vec![Object::Reference(ids[&2]), Object::Name(b"FitH".to_vec()), 123.into()]};
        let action = dictionary! {"S" => "GoTo", "D" => Object::Name(b"target".to_vec()),
        "Next" => dictionary! {"S" => "GoTo", "D" => vec![Object::Reference(ids[&1]), Object::Name(b"Fit".to_vec())]}};
        source.get_dictionary_mut(ids[&1]).unwrap().set("Annots", vec![
            Object::Dictionary(annotation.clone()),
            Object::Dictionary(dictionary! {"Subtype" => "Link", "Rect" => vec![0.into(),0.into(),10.into(),10.into()], "A" => action}),
        ]);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (first, _) = extract_page_artifacts(&bytes, root, 1, "original paper.pdf").unwrap();
        // The original artifact is retained in the same immutable owner revision.
        fs::write(root.join("rev-1/original paper.pdf"), &bytes).unwrap();
        let extracted = Document::load(root.join(&first[0].pdf_artifact_path)).unwrap();
        let page = extracted.get_dictionary(extracted.get_pages()[&1]).unwrap();
        let annotations = page.get(b"Annots").unwrap().as_array().unwrap();
        let first_annotation = annotations[0].as_dict().unwrap();
        assert_eq!(
            first_annotation.get(b"Rect").unwrap(),
            annotation.get(b"Rect").unwrap()
        );
        assert_eq!(
            first_annotation.get(b"Border").unwrap(),
            annotation.get(b"Border").unwrap()
        );
        let remote = first_annotation.get(b"A").unwrap().as_dict().unwrap();
        assert_eq!(remote.get(b"S").unwrap().as_name().unwrap(), b"GoToR");
        let target = remote.get(b"D").unwrap().as_array().unwrap();
        assert_eq!(
            target[0].as_i64().unwrap(),
            1,
            "GoToR page indices are zero-based"
        );
        assert_eq!(target[1].as_name().unwrap(), b"FitH");
        assert_eq!(target[2].as_i64().unwrap(), 123);
        let filename = remote
            .get(b"F")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"F")
            .unwrap()
            .as_str()
            .unwrap();
        let file = root
            .join(&first[0].pdf_artifact_path)
            .parent()
            .unwrap()
            .join(std::str::from_utf8(filename).unwrap());
        assert_eq!(fs::read(file).unwrap(), bytes);
        let second_action = annotations[1]
            .as_dict()
            .unwrap()
            .get(b"A")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(
            second_action.get(b"S").unwrap().as_name().unwrap(),
            b"GoToR"
        );
        assert_eq!(
            second_action.get(b"D").unwrap().as_name().unwrap(),
            b"target"
        );
        let next = second_action.get(b"Next").unwrap().as_dict().unwrap();
        assert_eq!(next.get(b"S").unwrap().as_name().unwrap(), b"GoTo");
        assert_eq!(
            next.get(b"D").unwrap().as_array().unwrap()[0]
                .as_reference()
                .unwrap(),
            extracted.get_pages()[&1]
        );

        // Even a target PDF metadata change conservatively invalidates remote links.
        // Pages without rewritten links remain independent of that document identity.
        let info = source
            .add_object(dictionary! {"Producer" => Object::string_literal("changed target PDF")});
        source.trailer.set("Info", info);
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (second, _) = extract_page_artifacts(&bytes, root, 2, "original paper.pdf").unwrap();
        assert_ne!(first[0].content_hash, second[0].content_hash);
        assert_eq!(first[1].content_hash, second[1].content_hash);
    }

    #[test]
    fn external_pages_with_links_to_the_latest_pdf_survive_edits_elsewhere() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let ids = source.get_pages();
        source.get_dictionary_mut(ids[&1]).unwrap().set(
            "Annots",
            vec![Object::Dictionary(dictionary! {"Subtype" => "Link",
            "Dest" => vec![Object::Reference(ids[&2]), Object::Name(b"Fit".to_vec())]})],
        );
        let options = |previous| ExtractionOptions {
            links: LinkTarget::Latest,
            engine_fonts: false,
            partial: false,
            previous,
        };
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (first, _) = extract_pages(&bytes, root, 1, &options(&[])).unwrap();
        let extracted = Document::load(root.join(&first[0].pdf_artifact_path)).unwrap();
        let page = extracted.get_dictionary(extracted.get_pages()[&1]).unwrap();
        let link = page.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        let link = extracted.dereference(&link).unwrap().1.as_dict().unwrap();
        let action = link.get(b"A").unwrap().as_dict().unwrap();
        assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"GoToR");
        let file = action.get(b"F").unwrap().as_dict().unwrap();
        assert_eq!(
            file.get(b"F").unwrap().as_str().unwrap(),
            b"../../../latest.pdf"
        );

        source
            .get_dictionary_mut(ids[&2])
            .unwrap()
            .set("MediaBox", vec![0.into(), 0.into(), 321.into(), 123.into()]);
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (second, _) = extract_pages(&bytes, root, 2, &options(&first)).unwrap();
        assert_eq!(second[0].pdf_artifact_path, first[0].pdf_artifact_path);
        assert!(second[1].pdf_artifact_path.starts_with("rev-2/"));
        assert_ne!(second[1].content_hash, first[1].content_hash);
    }

    #[test]
    fn external_pages_keep_only_the_shared_resources_they_name() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let ids = source.get_pages();
        let opacities = source.add_object(dictionary! {
            "half" => dictionary! {"ca" => 0.5}, "a b" => dictionary! {"ca" => 0.25}
        });
        let shared = dictionary! {"ExtGState" => opacities};
        let form = source.add_object(Stream::new(
            dictionary! {"Subtype" => "Form", "Resources" => shared.clone()},
            b"/a#20b gs".to_vec(),
        ));
        let mut resources = shared;
        resources.set("XObject", dictionary! {"Fm" => form});
        for (page, content) in [(1, "/half gs"), (2, "/Fm Do")] {
            let content =
                source.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
            let page = source.get_dictionary_mut(ids[&page]).unwrap();
            page.set("Contents", content);
            page.set("Resources", resources.clone());
        }
        let hashes = |source: &Document, rev| {
            let mut bytes = Vec::new();
            source.clone().save_to(&mut bytes).unwrap();
            let options = ExtractionOptions {
                links: LinkTarget::Latest,
                engine_fonts: true,
                partial: false,
                previous: &[],
            };
            let (pages, _) = extract_pages(&bytes, root, rev, &options).unwrap();
            pages
                .into_iter()
                .map(|page| (page.content_hash, page.pdf_artifact_path))
                .collect::<Vec<_>>()
        };
        let first = hashes(&source, 1);
        let extracted = Document::load(root.join(&first[0].1)).unwrap();
        let states = extracted
            .objects
            .values()
            .filter(|object| {
                object
                    .as_dict()
                    .is_ok_and(|dictionary| dictionary.has(b"ca"))
            })
            .count();
        assert!(states <= 1, "unused opacities are not copied");

        // Another picture in the document registers one more opacity.
        let states = source.get_dictionary_mut(opacities).unwrap();
        states.set("later", dictionary! {"ca" => 0.75});
        let second = hashes(&source, 2);
        assert_eq!(first[0].0, second[0].0);
        assert_eq!(first[1].0, second[1].0);

        // The one that only the form uses changes only the form's page.
        let states = source.get_dictionary_mut(opacities).unwrap();
        states.set("a b", dictionary! {"ca" => 0.1});
        let third = hashes(&source, 3);
        assert_eq!(second[0].0, third[0].0);
        assert_ne!(second[1].0, third[1].0);
        let states = source.get_dictionary_mut(opacities).unwrap();
        states.set("half", dictionary! {"ca" => 0.6});
        let fourth = hashes(&source, 4);
        assert_ne!(third[0].0, fourth[0].0);
        assert_eq!(third[1].0, fourth[1].0);

        // A form without resources of its own can name anything of the page.
        let form = source
            .get_object_mut(form)
            .unwrap()
            .as_stream_mut()
            .unwrap();
        form.dict.remove(b"Resources");
        let inherited = hashes(&source, 5);
        let states = source.get_dictionary_mut(opacities).unwrap();
        states.set("a b", dictionary! {"ca" => 0.9});
        assert_ne!(inherited[1].0, hashes(&source, 6)[1].0);
    }

    #[test]
    fn external_broken_destination_trees_request_passthrough_but_dead_links_do_not() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let tree = source.new_object_id();
        source.objects.insert(
            tree,
            Object::Dictionary(dictionary! {"Kids" => vec![Object::Reference(tree)]}),
        );
        source
            .catalog_mut()
            .unwrap()
            .set("Names", dictionary! {"Dests" => tree});
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        assert!(
            extract_page_artifacts(&bytes, root, 1, "main.pdf")
                .unwrap_err()
                .to_string()
                .contains("cyclic")
        );
        source.catalog_mut().unwrap().remove(b"Names");
        let page = source.get_pages()[&1];
        source.get_dictionary_mut(page).unwrap().set(
            "Annots",
            vec![Object::Dictionary(
                dictionary! {"Subtype" => "Link", "Dest" => Object::string_literal("missing")},
            )],
        );
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (metadata, _) = extract_page_artifacts(&bytes, root, 2, "main.pdf").unwrap();
        let exported = Document::load(root.join(&metadata[0].pdf_artifact_path)).unwrap();
        let page = exported.get_dictionary(exported.get_pages()[&1]).unwrap();
        let link = page.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        let link = exported.dereference(&link).unwrap().1.as_dict().unwrap();
        assert_eq!(link.get(b"Dest").unwrap().as_str().unwrap(), b"missing");
        assert!(link.get(b"A").is_err(), "a dead link must not open a file");
    }

    #[test]
    fn external_link_rewrite_retains_widget_identity_and_page_additional_actions() {
        let temp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(temp.path()).unwrap();
        let mut source = fixture();
        let ids = source.get_pages();
        let appearance = source.add_object(Stream::new(
            dictionary! {"Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(),0.into(),20.into(),10.into()]},
            b"0 0 20 10 re S".to_vec(),
        ));
        let widget = source.add_object(dictionary! {"Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn",
            "T" => Object::string_literal("button"), "P" => ids[&1],
            "Rect" => vec![0.into(),0.into(),20.into(),10.into()], "AP" => dictionary! {"N" => appearance},
            "A" => dictionary! {"S" => "GoTo", "D" => vec![Object::Reference(ids[&2]), Object::Name(b"Fit".to_vec())]}});
        source
            .get_dictionary_mut(ids[&1])
            .unwrap()
            .set("Annots", vec![Object::Reference(widget)]);
        source.catalog_mut().unwrap().set(
            "AcroForm",
            dictionary! {"Fields" => vec![Object::Reference(widget)]},
        );
        source.catalog_mut().unwrap().set("OutputIntents", vec![Object::Dictionary(
            dictionary! {"S" => "GTS_PDFA1", "OutputConditionIdentifier" => Object::string_literal("sRGB")}
        )]);
        source.get_dictionary_mut(ids[&2]).unwrap().set("AA", dictionary! {"O" => dictionary! {
            "S" => "GoTo", "D" => vec![Object::Reference(ids[&1]), Object::Name(b"Fit".to_vec())]
        }});
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (pages, _) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        let first = Document::load(root.join(&pages[0].pdf_artifact_path)).unwrap();
        let page = first.get_dictionary(first.get_pages()[&1]).unwrap();
        let annotation = page.get(b"Annots").unwrap().as_array().unwrap()[0]
            .as_reference()
            .unwrap();
        let fields = first
            .catalog()
            .unwrap()
            .get(b"AcroForm")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Fields")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(
            fields[0].as_reference().unwrap(),
            annotation,
            "one widget is shared by page and field tree"
        );
        let widget = first.get_dictionary(annotation).unwrap();
        assert_eq!(
            widget
                .get(b"A")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"S")
                .unwrap()
                .as_name()
                .unwrap(),
            b"GoToR"
        );
        let appearance = widget
            .get(b"AP")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"N")
            .unwrap();
        assert_eq!(
            first
                .dereference(appearance)
                .unwrap()
                .1
                .as_stream()
                .unwrap()
                .content,
            b"0 0 20 10 re S"
        );
        assert_eq!(
            first
                .catalog()
                .unwrap()
                .get(b"OutputIntents")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let second = Document::load(root.join(&pages[1].pdf_artifact_path)).unwrap();
        let page = second.get_dictionary(second.get_pages()[&1]).unwrap();
        let action = page
            .get(b"AA")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"O")
            .unwrap()
            .as_dict()
            .unwrap();
        assert_eq!(action.get(b"S").unwrap().as_name().unwrap(), b"GoToR");
        assert_eq!(
            action.get(b"D").unwrap().as_array().unwrap()[0]
                .as_i64()
                .unwrap(),
            0
        );
    }

    #[test]
    fn external_pages_preserve_native_content_resources_and_stable_hashes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let mut source = fixture();
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (first, artifacts) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(artifacts.len(), 2);
        for (index, page) in first.iter().enumerate() {
            assert_eq!((page.width_pt, page.height_pt), (400, 300));
            let extracted = Document::load(root.join(&page.pdf_artifact_path)).unwrap();
            assert_eq!(extracted.get_pages().len(), 1);
            assert_eq!(
                extracted.extract_text(&[1]).unwrap().trim(),
                ["Alpha", "Bravo"][index]
            );
        }
        source.renumber_objects_with(999);
        let info = source.add_object(
            dictionary! {"CreationDate" => Object::string_literal("a different build time")},
        );
        source.trailer.set("Info", info);
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (second, _) = extract_page_artifacts(&bytes, root, 2, "main.pdf").unwrap();
        assert_eq!(
            first
                .iter()
                .map(|p| (&p.content_hash, &p.page_id))
                .collect::<Vec<_>>(),
            second
                .iter()
                .map(|p| (&p.content_hash, &p.page_id))
                .collect::<Vec<_>>()
        );
        // Resource content is part of identity even when drawing operators do not change.
        for object in source.objects.values_mut() {
            if let Ok(dict) = object.as_dict_mut() {
                if let Ok(fonts) = dict.get_mut(b"Font").and_then(Object::as_dict_mut) {
                    fonts
                        .get_mut(b"F1")
                        .unwrap()
                        .as_dict_mut()
                        .unwrap()
                        .set("BaseFont", "Courier");
                }
            }
        }
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        let (third, _) = extract_page_artifacts(&bytes, root, 3, "main.pdf").unwrap();
        assert_ne!(second[0].content_hash, third[0].content_hash);
    }

    #[test]
    fn external_pages_can_refer_to_objects_that_do_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let mut source = fixture();
        let missing = source.new_object_id();
        let pages = source.get_pages();
        let page = source.get_dictionary_mut(pages[&1]).unwrap();
        page.set(
            "Group",
            dictionary! {"S" => "Transparency", "CS" => Object::Reference(missing)},
        );
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (pages, artifacts) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        assert_eq!((pages.len(), artifacts.len()), (2, 2));
        let extracted = Document::load(root.join(&pages[0].pdf_artifact_path)).unwrap();
        assert_eq!(extracted.extract_text(&[1]).unwrap().trim(), "Alpha");
    }

    /// pdfTeX without compression, which `axessibility` asks for, writes a comment
    /// with its number before every object of an object stream.
    #[test]
    fn external_pages_read_commented_object_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let (mut index, mut objects) = (String::new(), String::new());
        for (id, object) in [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400.25 300] /Contents 5 0 R
                 /Resources << /Font << /F1 4 0 R >> >> >>",
            ),
            (4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ] {
            index += &format!("{id} {} ", objects.len());
            objects += &format!("% {id} 0 obj\n{object}\n");
        }
        let mut pdf = b"%PDF-1.5\n".to_vec();
        let mut offsets = Vec::new();
        for (id, dictionary, content) in [
            (
                5,
                String::new(),
                "BT /F1 12 Tf 10 20 Td (Alpha) Tj ET".into(),
            ),
            (
                6,
                format!("/Type /ObjStm /N 4 /First {}", index.len()),
                index + &objects,
            ),
        ] {
            offsets.push(pdf.len());
            let length = content.len();
            pdf.extend(
                format!("{id} 0 obj\n<< {dictionary} /Length {length} >>\nstream\n{content}\nendstream\nendobj\n")
                    .bytes(),
            );
        }
        offsets.push(pdf.len());
        let mut entries = vec![[0, 0, 0, 255]];
        entries.extend((0..4).map(|index| [2, 0, 6, index]));
        entries.extend(offsets.iter().map(|offset| {
            let [high, low] = (*offset as u16).to_be_bytes();
            [1, high, low, 0]
        }));
        pdf.extend(
            b"7 0 obj\n<< /Type /XRef /Size 8 /W [1 2 1] /Root 1 0 R /Length 32 >>\nstream\n",
        );
        pdf.extend(entries.as_flattened());
        pdf.extend(format!("\nendstream\nendobj\nstartxref\n{}\n%%EOF\n", offsets[2]).bytes());
        let (pages, _) = extract_page_artifacts(&pdf, root, 1, "main.pdf").unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].natural_size_pt, Some([400.25, 300.0]));
        let extracted = Document::load(root.join(&pages[0].pdf_artifact_path)).unwrap();
        assert_eq!(extracted.extract_text(&[1]).unwrap().trim(), "Alpha");
    }

    #[test]
    fn external_pages_leave_out_the_structure_of_a_tagged_pdf() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let mut ids = Vec::new();
        for elements in [1, 300] {
            let mut source = fixture();
            let pages = source.get_pages();
            // Every element refers to the one before.
            let mut element = source.add_object(dictionary! {"S" => "Document"});
            for _ in 0..elements {
                element = source.add_object(dictionary! {"S" => "P", "P" => element});
            }
            let link = source.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Link", "StructParent" => elements,
                "Rect" => vec![1.into(), 1.into(), 9.into(), 9.into()],
                "A" => dictionary! {
                    "S" => "GoTo", "SD" => vec![element.into(), "Fit".into()],
                    "D" => vec![pages[&1].into(), "Fit".into()],
                },
            });
            let page = source.get_dictionary_mut(pages[&1]).unwrap();
            page.set("StructParents", elements + 1);
            page.set("Annots", vec![link.into()]);
            let mut bytes = Vec::new();
            source.save_to(&mut bytes).unwrap();
            let (pages, _) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
            let extracted = Document::load(root.join(&pages[0].pdf_artifact_path)).unwrap();
            assert!(!extracted.objects.values().any(|object| {
                object
                    .as_dict()
                    .is_ok_and(|dictionary| dictionary.has(b"P"))
            }));
            ids.push(pages[0].page_id.clone());
        }
        assert_eq!(ids[0], ids[1]);
    }

    #[test]
    fn external_pages_use_visible_crop_rotation_and_units() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Utf8Path::from_path(tmp.path()).unwrap();
        let mut source = fixture();
        let id = source.get_pages()[&1];
        let page = source.get_dictionary_mut(id).unwrap();
        page.set(
            "CropBox",
            vec![10.into(), 20.into(), 110.into(), 220.into()],
        );
        page.set("Rotate", 90);
        page.set("UserUnit", 2);
        let mut bytes = Vec::new();
        source.save_to(&mut bytes).unwrap();
        let (pages, _) = extract_page_artifacts(&bytes, root, 1, "main.pdf").unwrap();
        assert_eq!((pages[0].width_pt, pages[0].height_pt), (400, 200));
        let page = source.get_dictionary_mut(id).unwrap();
        page.set("Rotate", 45);
        bytes.clear();
        source.save_to(&mut bytes).unwrap();
        assert!(extract_page_artifacts(&bytes, root, 2, "main.pdf").is_err());
    }
}
