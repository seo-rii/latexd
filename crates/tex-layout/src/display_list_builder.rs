use tex_render_model::{
    BibliographyBlock, Destination, DocumentIr, DrawOp, FloatBlock, FloatKind, FloatPlacement,
    FontFamilyRequest, FontRequest, FontRole, FontSeries, FontShape, FootnoteAnchor, FootnoteId,
    FootnoteIr, GraphicAssetDensityUnit, ImageCrop, ImageRotation, ImageScale, ImageTrim,
    ImageViewport, InlineNode, IrBlock, LayoutAlignment, LayoutContainerBlock, LinkAnnotation,
    ListKind, MathNode, PageBreakKind, PageDisplayList, ParagraphBlock, Point, PositionedImage,
    PositionedTextRun, ProvenanceSpan, Rect, SourceProvenance, SourceSpan, TableColumnAlignment,
    TableRow, TableRuleSpan,
};

use crate::font_metrics::{approximate_text_clusters, text_advance_pt};
use crate::math_layout::{MathLayoutBox, layout_math_node};
use crate::paragraph_breaker::{
    ParagraphBreakRequest, ParagraphBreakSettings, select_paragraph_breaks,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PageDisplayListOptions {
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub margin_left_pt: f32,
    pub margin_top_pt: f32,
    pub margin_bottom_pt: f32,
    pub front_matter_top_pt: Option<f32>,
    pub column_count: usize,
    pub column_gap_pt: f32,
    pub abstract_indent_pt: f32,
    pub list_continuation_indent_pt: f32,
    pub bibliography_continuation_indent_pt: f32,
    pub bibliography_font_size_pt: Option<f32>,
    pub bibliography_line_height_pt: Option<f32>,
    pub bibliography_item_gap_pt: f32,
    pub max_chars_per_line: usize,
    pub line_height_pt: f32,
    pub block_gap_pt: f32,
    pub display_math_gap_before_pt: f32,
    pub display_math_gap_after_pt: f32,
    pub paragraph_first_line_indent_pt: f32,
    pub paragraph_gap_pt: Option<f32>,
    pub body_font_size_pt: f32,
    pub heading_font_size_pt: f32,
    pub heading_line_height_pt: Option<f32>,
    pub heading_gap_before_pt: Option<f32>,
    pub heading_gap_after_pt: Option<f32>,
    pub heading_number_separator: Option<String>,
    pub title_font_size_pt: f32,
    pub title_font_bold: bool,
    pub title_line_height_pt: Option<f32>,
    pub title_gap_pt: Option<f32>,
    pub author_date_font_size_pt: Option<f32>,
    pub author_date_line_height_pt: Option<f32>,
    pub author_bold_row_count: usize,
    pub author_first_row_extra_gap_pt: f32,
    pub authors_on_single_line: bool,
    pub author_date_gap_pt: f32,
    pub front_matter_gap_pt: f32,
    pub abstract_font_size_pt: Option<f32>,
    pub abstract_line_height_pt: Option<f32>,
    pub abstract_first_line_indent_pt: f32,
    pub abstract_heading_font_size_pt: Option<f32>,
    pub abstract_heading_line_height_pt: Option<f32>,
    pub abstract_heading_bold: bool,
    pub abstract_heading_centered: bool,
    pub abstract_heading_gap_pt: f32,
    pub abstract_gap_after_pt: Option<f32>,
    pub first_page_rules: Vec<Rect>,
    pub show_page_numbers: bool,
    pub page_number_font_size_pt: f32,
    pub page_number_offset_pt: f32,
}

impl Default for PageDisplayListOptions {
    fn default() -> Self {
        Self {
            page_width_pt: 612.0,
            page_height_pt: 792.0,
            margin_left_pt: 72.0,
            margin_top_pt: 72.0,
            margin_bottom_pt: 72.0,
            front_matter_top_pt: None,
            column_count: 1,
            column_gap_pt: 18.0,
            abstract_indent_pt: 18.0,
            list_continuation_indent_pt: 18.0,
            bibliography_continuation_indent_pt: 24.0,
            bibliography_font_size_pt: None,
            bibliography_line_height_pt: None,
            bibliography_item_gap_pt: 0.0,
            max_chars_per_line: 72,
            line_height_pt: 14.0,
            block_gap_pt: 7.0,
            display_math_gap_before_pt: 0.0,
            display_math_gap_after_pt: 20.9,
            paragraph_first_line_indent_pt: 0.0,
            paragraph_gap_pt: None,
            body_font_size_pt: 11.0,
            heading_font_size_pt: 15.0,
            heading_line_height_pt: None,
            heading_gap_before_pt: None,
            heading_gap_after_pt: None,
            heading_number_separator: None,
            title_font_size_pt: 18.0,
            title_font_bold: true,
            title_line_height_pt: None,
            title_gap_pt: None,
            author_date_font_size_pt: None,
            author_date_line_height_pt: None,
            author_bold_row_count: 0,
            author_first_row_extra_gap_pt: 0.0,
            authors_on_single_line: false,
            author_date_gap_pt: 0.0,
            front_matter_gap_pt: 14.0,
            abstract_font_size_pt: None,
            abstract_line_height_pt: None,
            abstract_first_line_indent_pt: 0.0,
            abstract_heading_font_size_pt: None,
            abstract_heading_line_height_pt: None,
            abstract_heading_bold: false,
            abstract_heading_centered: false,
            abstract_heading_gap_pt: 0.0,
            abstract_gap_after_pt: None,
            first_page_rules: Vec::new(),
            show_page_numbers: false,
            page_number_font_size_pt: 10.0,
            page_number_offset_pt: 18.0,
        }
    }
}

const A4_PAPER_PT: (f32, f32) = (595.276, 841.89);

// PostScript A4 media is specified in whole big points. Keep logical
// dimensions in millimetres (converted to points) for line and page fitting.
const POSTSCRIPT_A4_PT: (f32, f32) = (595.0, 842.0);

fn uses_postscript_a4(document: &DocumentIr) -> bool {
    let Some(class) = &document.document_class else {
        return false;
    };
    let name = class.name.trim().to_ascii_lowercase();
    let stem = class_file_stem(&name);
    if !matches!(stem, "bioinfo" | "elsarticle") {
        return false;
    }
    for option in class.options.iter().rev() {
        match option.trim().to_ascii_lowercase().as_str() {
            "pdftex" | "luatex" | "xetex" | "dvipdfmx" => return false,
            "dvips" => return true,
            _ => {}
        }
    }
    // Model the legacy crop driver's sheet for bioinfo. For elsarticle,
    // infer the PostScript path only from an actual EPS figure.
    fn has_eps(block: &IrBlock) -> bool {
        match block {
            IrBlock::Graphic(image) | IrBlock::FullWidthGraphic(image) => {
                image.asset_format == Some(tex_render_model::GraphicAssetFormat::Eps)
            }
            IrBlock::Float(float) => float.children.iter().any(has_eps),
            IrBlock::LayoutContainer(container) => container.children.iter().any(has_eps),
            _ => false,
        }
    }
    stem == "bioinfo" || document.blocks.iter().any(has_eps)
}

fn class_file_stem(lowercase_name: &str) -> &str {
    let name = lowercase_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    name.strip_suffix(".cls").unwrap_or(name)
}

/// Whether the margins are the ones of `\textheight` in the class, with the
/// top margin at the baseline of the first line. The other layouts are close to
/// their class, and leave a whole line free at the end of a page.
fn text_block_is_exact(document: &DocumentIr) -> bool {
    if let Some(layout) = &document.layout {
        if let Some(profile) = &layout.profile {
            return profile.trim().eq_ignore_ascii_case("nips_2014");
        }
        if layout.margin_top_pt_milli.is_some() || layout.text_height_pt_milli.is_some() {
            return false;
        }
    }
    let Some(class) = &document.document_class else {
        return false;
    };
    let name = class.name.trim().to_ascii_lowercase();
    match class_file_stem(&name) {
        "elsart" | "bioinfo" | "aa" => true,
        "elsarticle" => class.options.iter().any(|option| {
            matches!(
                option.trim().to_ascii_lowercase().as_str(),
                "1p" | "3p" | "5p"
            )
        }),
        _ => matches!(name.as_str(), "article" | "llncs") || is_jhep_class(&name),
    }
}

// A fixed text block can have different left and right margins. Never
// reconstruct its width from twice the left margin in the line fitter.
fn fixed_text_width_pt(document: &DocumentIr, columns: usize) -> Option<f32> {
    if let Some(layout) = &document.layout {
        if let Some(width) = layout.text_width_pt_milli {
            return Some((width as f32 / 1000.0).max(1.0));
        }
        if layout.profile.is_some() {
            return None;
        }
    }
    let class = document.document_class.as_ref()?;
    const PT: f32 = 72.0 / 72.27;
    match class_file_stem(&class.name.trim().to_ascii_lowercase()) {
        "article" if columns == 1 => Some(345.0 * PT),
        "elsart" => Some(33.0 * 12.0 * PT),
        "bioinfo" => Some(42.0 * 12.0 * PT),
        "aa" => {
            let referee = class
                .options
                .iter()
                .any(|option| option.trim().eq_ignore_ascii_case("referee"));
            Some(184.0 * 72.0 / 25.4 * if referee { 0.75 } else { 1.0 })
        }
        _ => None,
    }
}

fn is_jhep_class(name: &str) -> bool {
    let name = name.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    name.eq_ignore_ascii_case("JHEP3") || name.eq_ignore_ascii_case("JHEP3.cls")
}

fn jhep_explicit_paper(options: &[String]) -> Option<(f32, f32)> {
    options
        .iter()
        .rev()
        .find_map(|option| match option.trim().to_ascii_lowercase().as_str() {
            "a4paper" => Some(A4_PAPER_PT),
            "letterpaper" => Some((612.0, 792.0)),
            "legalpaper" => Some((612.0, 1008.0)),
            "executivepaper" => Some((522.0, 756.0)),
            _ => None,
        })
}

impl PageDisplayListOptions {
    /// Sets a text height of one \topskip and `lines` whole lines, which has
    /// room for `lines + 1` baselines.
    fn set_whole_line_height(&mut self, lines: usize) {
        // Match the line fitter's successive f32 additions at the boundary.
        let bottom = (0..lines).fold(self.margin_top_pt, |y, _| y + self.line_height_pt);
        self.margin_bottom_pt = self.page_height_pt - bottom;
    }

    fn output_media(&self, document: &DocumentIr) -> (f32, f32) {
        let logical = (self.page_width_pt, self.page_height_pt);
        // Legacy JHEP sets the TeX registers to A4 without selecting a
        // driver sheet. Preserve its text block and the default output
        // medium separately. Explicit class or package sizes take priority.
        if logical != A4_PAPER_PT
            || document.layout.as_ref().is_some_and(|layout| {
                layout.profile.is_some()
                    || layout.page_width_pt_milli.is_some()
                    || layout.page_height_pt_milli.is_some()
            })
        {
            return logical;
        }
        if document.document_class.as_ref().is_some_and(|class| {
            is_jhep_class(&class.name) && jhep_explicit_paper(&class.options).is_none()
        }) {
            let default = Self::default();
            (default.page_width_pt, default.page_height_pt)
        } else if uses_postscript_a4(document) {
            POSTSCRIPT_A4_PT
        } else {
            logical
        }
    }

    pub fn for_document_ir(document_ir: &DocumentIr) -> Self {
        let mut options = Self::default();
        let layout_profile = document_ir
            .layout
            .as_ref()
            .and_then(|layout| layout.profile.as_deref())
            .map(|profile| profile.trim().to_ascii_lowercase());
        let has_package_layout_profile = document_ir
            .layout
            .as_ref()
            .and_then(|layout| layout.profile.as_ref())
            .is_some();
        if let Some(document_class) = &document_ir.document_class {
            let class_name = document_class.name.trim().to_ascii_lowercase();
            let class_stem = class_file_stem(&class_name);
            options.max_chars_per_line = usize::MAX;
            // The legacy elsart class accepts no paper-size options.
            if class_stem != "elsart"
                && document_class
                    .options
                    .iter()
                    .any(|option| option.trim().eq_ignore_ascii_case("a4paper"))
            {
                options.page_width_pt = 595.276;
                options.page_height_pt = 841.89;
            }
            let requested_font_size_pt = document_class.options.iter().find_map(|option| {
                match option.trim().to_ascii_lowercase().as_str() {
                    "10pt" => Some(10.0),
                    "11pt" => Some(11.0),
                    "12pt" => Some(12.0),
                    _ => None,
                }
            });
            match requested_font_size_pt {
                Some(10.0) => {
                    options.body_font_size_pt = 10.0;
                    options.line_height_pt = 12.0;
                    options.heading_font_size_pt = 14.4;
                    options.title_font_size_pt = 17.0;
                    options.block_gap_pt = 6.0;
                }
                None if class_name == "article" => {
                    options.body_font_size_pt = 10.0;
                    options.line_height_pt = 12.0;
                    options.heading_font_size_pt = 14.4;
                    options.title_font_size_pt = 17.0;
                    options.block_gap_pt = 6.0;
                }
                Some(11.0) => {
                    options.body_font_size_pt = 11.0;
                    options.line_height_pt = 13.6;
                    options.heading_font_size_pt = 14.4;
                    options.title_font_size_pt = 17.0;
                    options.block_gap_pt = 6.5;
                }
                Some(12.0) => {
                    options.body_font_size_pt = 12.0;
                    options.line_height_pt = 14.5;
                    options.heading_font_size_pt = 17.28;
                    options.title_font_size_pt = 20.0;
                }
                _ => {}
            }
            let has_option = |name: &str| {
                document_class
                    .options
                    .iter()
                    .any(|option| option.trim().eq_ignore_ascii_case(name))
            };
            let explicitly_one_column = has_option("onecolumn");
            let explicitly_two_column = has_option("twocolumn");
            let revtex_reprint = matches!(class_stem, "revtex4" | "revtex4-1" | "revtex4-2")
                && !has_package_layout_profile
                && has_option("reprint")
                && !has_option("preprint");
            let class_defaults_to_two_columns = class_name == "ieeetran" || revtex_reprint;
            let uses_two_columns =
                !explicitly_one_column && (explicitly_two_column || class_defaults_to_two_columns);
            // elsarticle processes its journal models in declaration order
            // (5p, 3p, 1p). Geometry fixes the A4 sheet and centers the block.
            let elsarticle_geometry = if class_stem != "elsarticle" || has_package_layout_profile {
                None
            } else if has_option("1p") {
                Some((384.0, 562.0, 0.0, false))
            } else if has_option("3p") {
                Some((468.0, 622.0, 24.0, uses_two_columns))
            } else if has_option("5p") {
                Some((522.0, 682.0, 18.0, true))
            } else {
                None
            };
            if class_name == "article" && !has_package_layout_profile {
                const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;
                const TEX_INCH_PT: f32 = 72.27;
                let (
                    body_font_size_tex_pt,
                    baseline_skip_tex_pt,
                    heading_font_size_tex_pt,
                    title_font_size_tex_pt,
                    author_date_font_size_tex_pt,
                    abstract_font_size_tex_pt,
                    abstract_line_height_tex_pt,
                    paragraph_indent_tex_pt,
                ) = match requested_font_size_pt {
                    Some(12.0) => (12.0, 14.5, 17.28, 20.74, 14.4, 10.95, 13.6, 18.0),
                    Some(11.0) => (10.95, 13.6, 14.4, 17.28, 12.0, 10.0, 12.0, 17.0),
                    _ => (10.0, 12.0, 14.4, 17.28, 12.0, 9.0, 11.0, 15.0),
                };
                options.body_font_size_pt = body_font_size_tex_pt * TEX_POINT_TO_PDF_POINT;
                options.line_height_pt = baseline_skip_tex_pt * TEX_POINT_TO_PDF_POINT;
                options.heading_font_size_pt = heading_font_size_tex_pt * TEX_POINT_TO_PDF_POINT;
                let front_matter_scale = body_font_size_tex_pt / 10.0;
                let list_left_margin_em = if uses_two_columns { 2.0 } else { 2.5 };
                options.list_continuation_indent_pt =
                    list_left_margin_em * options.body_font_size_pt;
                let paper_width_tex_pt = options.page_width_pt / TEX_POINT_TO_PDF_POINT;
                let available_width_tex_pt = (paper_width_tex_pt - 2.0 * TEX_INCH_PT).max(1.0);
                let text_width_tex_pt = if uses_two_columns {
                    available_width_tex_pt.min(690.0)
                } else {
                    available_width_tex_pt.min(345.0)
                };
                let top_skip_tex_pt = body_font_size_tex_pt;
                let text_height_tex_pt = 550.0;
                let head_height_tex_pt = 12.0;
                let head_sep_tex_pt = 25.0;
                let foot_skip_tex_pt = 30.0;
                let top_margin_tex_pt = 16.0;
                let text_top_pt =
                    (TEX_INCH_PT + top_margin_tex_pt + head_height_tex_pt + head_sep_tex_pt)
                        * TEX_POINT_TO_PDF_POINT;
                let text_height_pt = text_height_tex_pt * TEX_POINT_TO_PDF_POINT;

                options.margin_left_pt = if uses_two_columns {
                    (options.page_width_pt - text_width_tex_pt * TEX_POINT_TO_PDF_POINT) / 2.0
                } else {
                    (TEX_INCH_PT + 62.0) * TEX_POINT_TO_PDF_POINT
                };
                options.margin_top_pt = text_top_pt + top_skip_tex_pt * TEX_POINT_TO_PDF_POINT;
                options.margin_bottom_pt =
                    (options.page_height_pt - text_top_pt - text_height_pt).max(0.0);
                options.front_matter_top_pt =
                    Some(options.margin_top_pt + 41.0 * front_matter_scale);
                options.paragraph_first_line_indent_pt = if uses_two_columns {
                    options.body_font_size_pt
                } else {
                    paragraph_indent_tex_pt * TEX_POINT_TO_PDF_POINT
                };
                options.paragraph_gap_pt = Some(0.0);
                options.title_font_size_pt = title_font_size_tex_pt * TEX_POINT_TO_PDF_POINT;
                options.title_font_bold = false;
                options.title_gap_pt = Some(16.0 * front_matter_scale);
                options.author_date_font_size_pt =
                    Some(author_date_font_size_tex_pt * TEX_POINT_TO_PDF_POINT);
                options.authors_on_single_line = true;
                options.author_date_gap_pt = 11.5 * front_matter_scale;
                options.front_matter_gap_pt = 26.0 * front_matter_scale;
                options.abstract_indent_pt = 25.0 * front_matter_scale * TEX_POINT_TO_PDF_POINT;
                options.abstract_font_size_pt =
                    Some(abstract_font_size_tex_pt * TEX_POINT_TO_PDF_POINT);
                options.abstract_line_height_pt =
                    Some(abstract_line_height_tex_pt * TEX_POINT_TO_PDF_POINT);
                options.abstract_first_line_indent_pt =
                    1.5 * abstract_font_size_tex_pt * TEX_POINT_TO_PDF_POINT;
                options.abstract_heading_bold = true;
                options.abstract_heading_centered = true;
                options.abstract_heading_gap_pt = 4.5 * front_matter_scale;
                options.column_count = if uses_two_columns { 2 } else { 1 };
                options.column_gap_pt = 10.0 * TEX_POINT_TO_PDF_POINT;
                options.show_page_numbers = true;
                options.page_number_font_size_pt = options.body_font_size_pt;
                options.page_number_offset_pt = foot_skip_tex_pt * TEX_POINT_TO_PDF_POINT;
            } else if class_stem == "elsart" && !has_package_layout_profile {
                // Legacy elsart fixes the type at 12pt, even for 10pt/11pt
                // requests. Its text height is quantized before conversion.
                const PT: f32 = 72.0 / 72.27;
                let stretch = if has_option("doublespacing") || has_option("reviewcopy") {
                    1.7
                } else {
                    1.0
                };
                let leading = 14.5_f32 * stretch;
                options.body_font_size_pt = 12.0 * PT;
                options.line_height_pt = leading * PT;
                options.margin_left_pt = 72.0 + 20.0 * PT;
                options.margin_top_pt = 72.0 + 10.0 * PT;
                options.set_whole_line_height(((651.0 - 10.0) / leading).floor() as usize);
                options.column_count = if uses_two_columns { 2 } else { 1 };
                options.column_gap_pt = 24.0 * PT;
                options.paragraph_gap_pt = Some(12.0 * PT);
                options.abstract_indent_pt = 0.1 * 33.0 * 12.0 * PT;
            } else if let Some((width, height, gap, two_columns)) = elsarticle_geometry {
                const PT: f32 = 72.0 / 72.27;
                let (font, leading, top_skip, footnote) = match requested_font_size_pt {
                    Some(11.0) => (10.95, 13.6, 11.0, 9.0),
                    Some(12.0) => (12.0, 14.5, 12.0, 10.0),
                    _ => (10.0, 12.0, 10.0, 8.0),
                };
                (options.page_width_pt, options.page_height_pt) = A4_PAPER_PT;
                options.margin_left_pt = (options.page_width_pt - width * PT) / 2.0;
                options.margin_bottom_pt = (options.page_height_pt - height * PT) / 2.0;
                options.margin_top_pt = options.margin_bottom_pt + top_skip * PT;
                options.column_count = if two_columns { 2 } else { 1 };
                options.column_gap_pt = gap * PT;
                options.body_font_size_pt = font * PT;
                options.line_height_pt = leading * PT;
                options.paragraph_first_line_indent_pt =
                    if two_columns { font * PT } else { 15.0 * PT };
                options.paragraph_gap_pt = Some(0.0);
                options.bibliography_font_size_pt = Some(footnote * PT);
                options.bibliography_item_gap_pt = 0.0;
            } else if class_stem == "bioinfo" && !has_package_layout_profile {
                // bioinfo asks crop to center a logical US Letter page on
                // A4. The nocrop default disables marks, not this translation.
                const PT: f32 = 72.0 / 72.27;
                (options.page_width_pt, options.page_height_pt) = A4_PAPER_PT;
                options.margin_left_pt = (options.page_width_pt - 612.0) / 2.0 + 4.5 * 12.0 * PT;
                options.margin_top_pt =
                    (options.page_height_pt - 792.0) / 2.0 + (2.9 * 12.0 + 16.0 + 19.0 + 10.0) * PT;
                options.body_font_size_pt = 9.0 * PT;
                options.line_height_pt = 11.0 * PT;
                options.set_whole_line_height(58);
                options.column_count = 2;
                options.column_gap_pt = 18.0 * PT;
                options.paragraph_first_line_indent_pt = 3.0 * 72.0 / 25.4;
                options.paragraph_gap_pt = Some(0.0);
            } else if class_stem == "aa" && !has_package_layout_profile {
                // Astronomy & Astrophysics specifies a fixed text area with
                // asymmetric side margins. Its paper options use declaration order.
                const PT: f32 = 72.0 / 72.27;
                (options.page_width_pt, options.page_height_pt) = if has_option("legalpaper") {
                    (612.0, 1008.0)
                } else if has_option("letterpaper") {
                    (612.0, 792.0)
                } else {
                    A4_PAPER_PT
                };
                let referee = has_option("referee");
                let (font, leading, indent, top_skip) = match requested_font_size_pt {
                    Some(11.0) => (10.95, 13.6, 17.0, 11.0),
                    Some(12.0) => (12.0, 14.5, 18.0, 12.0),
                    _ => (10.0, 11.0, 15.0, 10.0),
                };
                let text_top = 72.0 + (-40.0 + 12.0 + 12.0) * PT;
                options.margin_left_pt = 72.0 - 30.0 * PT;
                options.margin_top_pt = text_top + top_skip * PT;
                options.margin_bottom_pt = options.page_height_pt - text_top - 705.0 * PT;
                options.column_count = if explicitly_one_column || referee {
                    1
                } else {
                    2
                };
                options.column_gap_pt = 12.0 * PT;
                options.body_font_size_pt = font * PT;
                options.line_height_pt = leading * PT * if referee { 1.5 } else { 1.0 };
                options.paragraph_first_line_indent_pt = indent * PT;
                options.paragraph_gap_pt = Some(0.0);
            } else if is_jhep_class(&class_name) && !has_package_layout_profile {
                // JHEP3 defaults to A4 and 11pt, with a centred 72% text
                // column. Round the text height down to whole stretched
                // baselines, then allow one top skip for the first line.
                const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;
                (options.page_width_pt, options.page_height_pt) =
                    jhep_explicit_paper(&document_class.options).unwrap_or(A4_PAPER_PT);
                let (font, leading, top_skip) = match requested_font_size_pt {
                    Some(10.0) => (10.0, 12.0, 10.0),
                    Some(12.0) => (12.0, 14.5, 12.0),
                    _ => (10.95, 13.6, 11.0),
                };
                let top = 0.10 * options.page_height_pt;
                let first_line = top_skip * TEX_POINT_TO_PDF_POINT;
                options.body_font_size_pt = font * TEX_POINT_TO_PDF_POINT;
                options.line_height_pt = 1.1 * leading * TEX_POINT_TO_PDF_POINT;
                let lines = (0.76 * options.page_height_pt / options.line_height_pt).floor();
                options.margin_left_pt = 0.14 * options.page_width_pt;
                options.margin_top_pt = top + first_line;
                options.set_whole_line_height(lines as usize);
                options.front_matter_top_pt = Some(options.margin_top_pt);
                options.show_page_numbers = true;
                options.page_number_offset_pt = 0.07 * options.page_height_pt;
            } else if class_name == "llncs" {
                const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;
                const TEX_INCH_PT: f32 = 72.27;
                let text_width_pt = 12.2 * 72.0 / 2.54;
                let text_height_pt = 19.3 * 72.0 / 2.54;
                let text_top_pt = (TEX_INCH_PT + 16.0 + 12.0 + 16.0) * TEX_POINT_TO_PDF_POINT;

                options.margin_left_pt = (options.page_width_pt - text_width_pt) / 2.0;
                options.margin_top_pt = text_top_pt + 10.0 * TEX_POINT_TO_PDF_POINT;
                options.margin_bottom_pt = options.page_height_pt - text_top_pt - text_height_pt;
                options.front_matter_top_pt = Some(options.margin_top_pt);
                options.abstract_indent_pt = 0.0;
                options.line_height_pt = 12.0;
                options.block_gap_pt = 6.0;
                options.paragraph_first_line_indent_pt = 15.0 * TEX_POINT_TO_PDF_POINT;
                options.paragraph_gap_pt = Some(0.0);
                options.body_font_size_pt = 10.0;
                options.heading_font_size_pt = 12.0;
                options.title_font_size_pt = 14.0;
                options.front_matter_gap_pt = 18.0;
            } else if uses_two_columns {
                options.column_count = 2;
                options.column_gap_pt = 18.0;
                options.margin_top_pt = 54.0;
                options.margin_bottom_pt = 54.0;
                options.front_matter_top_pt = Some(96.0);
                options.block_gap_pt = 5.0;
                options.abstract_indent_pt = 9.0;
                options.list_continuation_indent_pt = 12.0;
                options.bibliography_continuation_indent_pt = 18.0;
                options.heading_font_size_pt = 12.5;
                options.title_font_size_pt = 16.0;
                options.front_matter_gap_pt = 36.0;
                if class_name == "ieeetran" {
                    options.margin_left_pt = 49.5;
                    options.body_font_size_pt = 9.0;
                    options.line_height_pt = 10.0;
                } else {
                    options.margin_left_pt = 54.0;
                    options.body_font_size_pt = 9.5;
                    options.line_height_pt = 10.5;
                }
            }
        }

        if let Some(layout) = &document_ir.layout {
            if layout
                .profile
                .as_deref()
                .is_some_and(|profile| profile.trim().eq_ignore_ascii_case("cvpr"))
            {
                options.bibliography_font_size_pt = Some(8.0);
                options.bibliography_line_height_pt = Some(9.5);
            }
            if let Some(value) = layout.page_width_pt_milli {
                options.page_width_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.page_height_pt_milli {
                options.page_height_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.margin_top_pt_milli {
                let top = value as f32 / 1000.0;
                if let Some(front_top) = &mut options.front_matter_top_pt {
                    *front_top += top - options.margin_top_pt;
                }
                options.margin_top_pt = top;
            }
            if let Some(value) = layout.text_width_pt_milli {
                let text_width_pt = value as f32 / 1000.0;
                options.margin_left_pt = ((options.page_width_pt - text_width_pt) / 2.0).max(0.0);
            }
            if let Some(value) = layout.margin_left_pt_milli {
                options.margin_left_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.text_height_pt_milli {
                let text_height_pt = value as f32 / 1000.0;
                options.margin_bottom_pt =
                    (options.page_height_pt - options.margin_top_pt - text_height_pt).max(0.0);
            }
            if let Some(value) = layout.front_matter_top_pt_milli {
                options.front_matter_top_pt = Some(value as f32 / 1000.0);
            }
            if let Some(value) = layout.column_count {
                options.column_count = value.max(1) as usize;
            }
            if let Some(value) = layout.column_gap_pt_milli {
                options.column_gap_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.body_font_size_pt_milli {
                options.body_font_size_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.line_height_pt_milli {
                options.line_height_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.heading_font_size_pt_milli {
                options.heading_font_size_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.title_font_size_pt_milli {
                options.title_font_size_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.block_gap_pt_milli {
                options.block_gap_pt = value as f32 / 1000.0;
            }
            if let Some(value) = layout.abstract_indent_pt_milli {
                options.abstract_indent_pt = value as f32 / 1000.0;
            }
        }
        if layout_profile.as_deref() == Some("nips_2014") {
            const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;
            options.page_width_pt = 612.0;
            options.page_height_pt = 792.0;
            options.margin_left_pt = 108.0;
            options.margin_top_pt = 91.824;
            options.margin_bottom_pt = 62.138;
            options.front_matter_top_pt = Some(122.909);
            options.body_font_size_pt = 9.9626;
            options.line_height_pt = 10.9589;
            options.bibliography_continuation_indent_pt = 20.0 * TEX_POINT_TO_PDF_POINT;
            options.bibliography_font_size_pt = Some(9.0 * TEX_POINT_TO_PDF_POINT);
            options.bibliography_line_height_pt = Some(10.0 * TEX_POINT_TO_PDF_POINT);
            options.bibliography_item_gap_pt = 4.0 * TEX_POINT_TO_PDF_POINT;
            options.block_gap_pt = 5.9776;
            options.paragraph_first_line_indent_pt = 0.0;
            options.paragraph_gap_pt = Some(5.9776);
            options.heading_font_size_pt = 11.9552;
            options.heading_line_height_pt = Some(13.9477);
            options.heading_gap_before_pt = Some(15.3575);
            options.heading_gap_after_pt = Some(11.5653);
            options.heading_number_separator = Some("    ".to_string());
            options.title_font_size_pt = 17.2154;
            options.title_line_height_pt = Some(19.9253);
            options.title_gap_pt = Some(32.6587);
            options.author_date_font_size_pt = Some(9.9626);
            options.author_date_line_height_pt = Some(10.9589);
            options.author_bold_row_count = 2;
            options.author_first_row_extra_gap_pt = 0.7871;
            options.front_matter_gap_pt = 30.2871;
            options.abstract_indent_pt = 35.8655;
            options.abstract_font_size_pt = Some(9.9626);
            options.abstract_line_height_pt = Some(10.9589);
            options.abstract_first_line_indent_pt = 0.0;
            options.abstract_heading_font_size_pt = Some(11.9552);
            options.abstract_heading_line_height_pt = Some(13.9477);
            options.abstract_heading_bold = true;
            options.abstract_heading_centered = true;
            options.abstract_heading_gap_pt = 12.2693;
            options.abstract_gap_after_pt = Some(12.7016);
            options.first_page_rules = vec![
                Rect {
                    x: 108.0,
                    y: 89.062,
                    width: 396.0,
                    height: 3.985,
                },
                Rect {
                    x: 108.0,
                    y: 138.129,
                    width: 396.0,
                    height: 0.996,
                },
            ];
            options.show_page_numbers = true;
            options.page_number_font_size_pt = 9.9626;
            options.page_number_offset_pt = 29.888;
        }
        let uses_standard_article_metrics = document_ir
            .document_class
            .as_ref()
            .is_some_and(|class| class.name.trim().eq_ignore_ascii_case("article"))
            && !has_package_layout_profile;
        if uses_standard_article_metrics {
            options.display_math_gap_before_pt = options.body_font_size_pt * 0.094444;
            options.display_math_gap_after_pt = options.body_font_size_pt * 1.794444;
        } else {
            options.display_math_gap_after_pt = options.body_font_size_pt * 1.9;
        }
        options
    }
}

/// The lengths of the page. They keep their value inside of the boxes on it,
/// except for the text width, which a minipage sets to its own width.
#[derive(Debug, Clone, Copy)]
struct PageLengths {
    text_width_pt: f32,
    text_height_pt: f32,
    paper_width_pt: f32,
    paper_height_pt: f32,
}

fn parse_table_width_spec_pt(
    width_spec: &str,
    content_width_pt: f32,
    page: PageLengths,
    options: &PageDisplayListOptions,
) -> Option<f32> {
    let normalized_width = width_spec
        .trim()
        .trim_matches(|ch| ch == '{' || ch == '}')
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>();
    let reference_widths = [
        ("\\hsize", content_width_pt),
        ("\\linewidth", content_width_pt),
        ("\\textwidth", page.text_width_pt),
        ("\\columnwidth", content_width_pt),
        ("\\paperwidth", page.paper_width_pt),
        ("\\pagewidth", page.paper_width_pt),
        ("\\vsize", page.text_height_pt),
        ("\\textheight", page.text_height_pt),
        ("\\paperheight", page.paper_height_pt),
        ("\\pageheight", page.paper_height_pt),
        ("\\tabcolsep", 6.0),
        ("\\arraycolsep", 5.0),
    ];
    let unit_widths = [
        ("truept", 1.0),
        ("bp", 1.0),
        ("pt", 1.0),
        ("in", 72.0),
        ("cm", 72.0 / 2.54),
        ("mm", 72.0 / 25.4),
        ("pc", 12.0),
        ("em", options.body_font_size_pt),
        ("ex", options.body_font_size_pt * 0.5),
    ];
    let parse_width_atom = |atom: &str| -> Option<f32> {
        let atom = atom.trim();
        if atom.is_empty() {
            return None;
        }
        reference_widths
            .iter()
            .find_map(|(name, reference_pt)| {
                if atom == *name {
                    return Some(*reference_pt);
                }
                atom.strip_suffix(name).and_then(|prefix| {
                    let factor = prefix.strip_suffix('*').unwrap_or(prefix);
                    let factor = if factor.is_empty() {
                        Some(1.0)
                    } else {
                        factor.parse::<f32>().ok()
                    }?;
                    let dimension = reference_pt * factor;
                    (dimension.is_finite() && dimension > 0.0).then_some(dimension)
                })
            })
            .or_else(|| {
                for (unit, multiplier) in unit_widths {
                    if let Some(number) = atom.strip_suffix(unit) {
                        let dimension = number.parse::<f32>().ok()? * multiplier;
                        if dimension.is_finite() && dimension > 0.0 {
                            return Some(dimension);
                        }
                    }
                }
                let dimension = atom.parse::<f32>().ok()?;
                (dimension.is_finite() && dimension > 0.0).then_some(dimension)
            })
    };
    let parse_width_expression = |expression: &str| -> Option<f32> {
        let mut expression = expression;
        if let Some(inner) = expression.strip_prefix("\\dimexpr") {
            expression = inner.strip_suffix("\\relax").unwrap_or(inner);
        }
        let mut total = 0.0;
        let mut sign = 1.0;
        let mut term_start = 0usize;
        let mut saw_operator = false;
        for (index, ch) in expression.char_indices() {
            if ch != '+' && ch != '-' {
                continue;
            }
            if index == term_start {
                sign = if ch == '-' { -1.0 } else { 1.0 };
                term_start = index + ch.len_utf8();
                continue;
            }
            total += sign * parse_width_atom(&expression[term_start..index])?;
            saw_operator = true;
            sign = if ch == '-' { -1.0 } else { 1.0 };
            term_start = index + ch.len_utf8();
        }
        if term_start >= expression.len() {
            return None;
        }
        total += sign * parse_width_atom(&expression[term_start..])?;
        (saw_operator && total.is_finite() && total > 0.0).then_some(total)
    };

    parse_width_atom(&normalized_width).or_else(|| parse_width_expression(&normalized_width))
}

struct PendingPage {
    is_included_pdf: bool,
    ops: Vec<DrawOp>,
    source_spans: Vec<SourceSpan>,
    text: String,
    hash_input: String,
    footnote_ids_by_column: Vec<Vec<FootnoteId>>,
    footnote_reserved_height_by_column: Vec<f32>,
}

#[derive(Clone)]
struct PreparedFootnote {
    note_id: FootnoteId,
    marker: String,
    lines: Vec<String>,
    source: SourceProvenance,
    height_pt: f32,
}

struct PendingImageRow {
    y: f32,
    used_width_pt: f32,
    height_pt: f32,
    gap_after_pt: f32,
    packable: bool,
}

#[derive(Clone)]
struct LogicalTextSegment {
    text: String,
    source: SourceProvenance,
    link_target: Option<String>,
    table_rule: bool,
    table_rule_trim_start_pt: Option<f32>,
    table_rule_trim_end_pt: Option<f32>,
    table_vertical_rule_offsets: Vec<(usize, u8)>,
}

struct LogicalTextRun {
    segments: Vec<LogicalTextSegment>,
    source: SourceProvenance,
    font: FontRequest,
    size_pt: f32,
    line_height_pt: f32,
    gap_after_pt: f32,
    first_line_indent_pt: f32,
    continuation_indent_pt: f32,
    right_indent_pt: f32,
    preserve_leading_whitespace: bool,
    full_width: bool,
}

struct LogicalDisplayMath {
    structure: Option<MathNode>,
    fallback_text: String,
    source: SourceProvenance,
    font: FontRequest,
    size_pt: f32,
    gap_before_pt: f32,
    gap_after_pt: f32,
}

struct LogicalImage {
    path: String,
    options: Option<String>,
    page_selection: Option<tex_render_model::GraphicPageSelection>,
    asset_format: Option<tex_render_model::GraphicAssetFormat>,
    asset_hash: Option<String>,
    asset_dimensions: Option<tex_render_model::GraphicAssetDimensions>,
    caption: Option<String>,
    caption_source: Option<SourceProvenance>,
    source: SourceProvenance,
    gap_after_pt: f32,
    full_width: bool,
}

struct LogicalContainer {
    name: String,
    width_pt: f32,
    height_pt: f32,
    alignment: Option<LayoutAlignment>,
    ops: Vec<DrawOp>,
    source_spans: Vec<SourceSpan>,
    source: SourceProvenance,
    content_hash: String,
    deferred_top_float: bool,
    requires_top_placement: bool,
    full_width: bool,
}

enum LogicalItem {
    Text(LogicalTextRun),
    KeepTogetherText(LogicalTextRun),
    DisplayMath(LogicalDisplayMath),
    VerticalGap(f32),
    Image(LogicalImage),
    FullPageImage(LogicalImage),
    PageBreak(PageBreakKind),
    Container(LogicalContainer),
    ContainerRow(Vec<LogicalContainer>),
}

/// Puts the footnotes of a container, which has no page foot, below its blocks.
fn with_notes(mut blocks: Vec<IrBlock>, footnotes: &[FootnoteIr]) -> Vec<IrBlock> {
    let mut anchors = Vec::new();
    for block in &mut blocks {
        let content: Vec<&InlineNode> = match block {
            IrBlock::Paragraph(block) => block.content.iter().collect(),
            IrBlock::Environment(block) => block.content.iter().collect(),
            IrBlock::List(block) => block.items.iter().flat_map(|item| &item.content).collect(),
            IrBlock::LayoutContainer(LayoutContainerBlock { children, .. })
            | IrBlock::Float(FloatBlock { children, .. }) => {
                *children = with_notes(std::mem::take(children), footnotes);
                continue;
            }
            _ => continue,
        };
        anchors.extend(content.into_iter().filter_map(|node| match node {
            InlineNode::FootnoteAnchor(anchor) => Some(anchor.note_id),
            _ => None,
        }));
    }
    for note in footnotes
        .iter()
        .filter(|note| anchors.contains(&note.note_id))
    {
        let mut content = vec![InlineNode::FootnoteAnchor(FootnoteAnchor {
            note_id: note.note_id,
            marker: note.marker.clone(),
            draw_reference: true,
            source: note.source.clone(),
        })];
        content.extend(note.content.iter().cloned());
        blocks.push(IrBlock::Paragraph(ParagraphBlock {
            content,
            source: note.source.clone(),
        }));
    }
    blocks
}

fn build_logical_container(
    name: String,
    width_pt: f32,
    declared_height_pt: Option<f32>,
    alignment: Option<LayoutAlignment>,
    inner_alignment: Option<LayoutAlignment>,
    children: Vec<IrBlock>,
    source: SourceProvenance,
    options: &PageDisplayListOptions,
    layout: Option<&tex_render_model::DocumentLayoutIntent>,
    page_lengths: PageLengths,
    deferred_top_float: bool,
    requires_top_placement: bool,
    full_width: bool,
) -> LogicalContainer {
    let nested_options = PageDisplayListOptions {
        page_width_pt: width_pt,
        page_height_pt: 100_000.0,
        margin_left_pt: 0.0,
        margin_top_pt: 0.0,
        margin_bottom_pt: 0.0,
        column_count: 1,
        column_gap_pt: 0.0,
        show_page_numbers: false,
        first_page_rules: Vec::new(),
        ..options.clone()
    };
    let mut nested_document = DocumentIr::new(children);
    // The container has its own width, not the one of the page.
    nested_document.layout = layout
        .cloned()
        .map(|layout| tex_render_model::DocumentLayoutIntent {
            text_width_pt_milli: None,
            ..layout
        });
    let nested_pages =
        build_page_display_lists_in(&nested_document, nested_options, Some(page_lengths));
    let mut ops = Vec::new();
    let mut source_spans = Vec::new();
    let mut content_height = 0.0_f32;
    let mut hash_input = format!(
        "layout-container:{name}:{width_pt:.3}:{alignment:?}:{declared_height_pt:?}:{inner_alignment:?}"
    );
    for page in nested_pages {
        let page_height = page.ops.iter().fold(0.0_f32, |height, op| {
            let bottom = match op {
                DrawOp::Save | DrawOp::Restore => 0.0,
                DrawOp::ClipRect(rect) | DrawOp::Rule(rect) => rect.y + rect.height,
                DrawOp::TextRun(run) => run.origin.y + options.line_height_pt,
                DrawOp::Image(image) => image.rect.y + image.rect.height,
                DrawOp::LinkAnnotation(link) => link.rect.y + link.rect.height,
                DrawOp::NamedDestination(destination) => destination.point.y,
            };
            height.max(bottom)
        });
        for mut op in page.ops {
            op.translate(0.0, content_height);
            ops.push(op);
        }
        for span in page.source_spans {
            if !source_spans.contains(&span) {
                source_spans.push(span);
            }
        }
        hash_input.push('\u{1f}');
        hash_input.push_str(&page.content_hash);
        if page_height > 0.0 {
            content_height += page_height + options.block_gap_pt;
        }
    }
    if content_height > 0.0 {
        content_height -= options.block_gap_pt;
    }
    let height_pt = declared_height_pt
        .unwrap_or(content_height)
        .max(content_height)
        .max(options.line_height_pt);
    let inner_offset_y = match inner_alignment {
        Some(LayoutAlignment::Bottom) => height_pt - content_height,
        Some(LayoutAlignment::Center) => (height_pt - content_height) / 2.0,
        Some(LayoutAlignment::Top | LayoutAlignment::Stretch) | None => 0.0,
    };
    if inner_offset_y > 0.0 {
        for op in &mut ops {
            op.translate(0.0, inner_offset_y);
        }
    }
    LogicalContainer {
        name,
        width_pt,
        height_pt,
        alignment,
        ops,
        source_spans,
        source,
        content_hash: blake3::hash(hash_input.as_bytes()).to_hex().to_string(),
        deferred_top_float,
        requires_top_placement,
        full_width,
    }
}

pub fn build_page_display_lists(
    document_ir: &DocumentIr,
    options: PageDisplayListOptions,
) -> Vec<PageDisplayList> {
    build_page_display_lists_in(document_ir, options, None)
}

/// Lays out a document, or with `enclosing_page` the content of a box on it.
fn build_page_display_lists_in(
    document_ir: &DocumentIr,
    mut options: PageDisplayListOptions,
    enclosing_page: Option<PageLengths>,
) -> Vec<PageDisplayList> {
    let mut state = PageSequence {
        pages: Vec::new(),
        pending_labels: document_ir.labels.clone(),
        occurrences: std::collections::BTreeMap::new(),
    };
    state.pending_labels.sort_by(|left, right| {
        match (&left.source.primary, &right.source.primary) {
            (ProvenanceSpan::File(left), ProvenanceSpan::File(right)) => left
                .path
                .cmp(&right.path)
                .then(left.start_utf8.cmp(&right.start_utf8)),
            (ProvenanceSpan::File(_), ProvenanceSpan::Generated(_)) => std::cmp::Ordering::Less,
            (ProvenanceSpan::Generated(_), ProvenanceSpan::File(_)) => std::cmp::Ordering::Greater,
            (ProvenanceSpan::Generated(left), ProvenanceSpan::Generated(right)) => {
                left.stable_id.cmp(&right.stable_id)
            }
        }
    });
    // Switching columns clears floats and changes the line measure, but
    // keeps the class text block, numbering, destinations and page identity.
    let text_width = fixed_text_width_pt(document_ir, options.column_count.max(1))
        .unwrap_or_else(|| (options.page_width_pt - options.margin_left_pt * 2.0).max(1.0));
    let mut start = 0;
    for (index, block) in document_ir.blocks.iter().enumerate() {
        let IrBlock::PageBreak(boundary) = block else {
            continue;
        };
        let columns = match boundary.kind {
            PageBreakKind::OneColumn => 1,
            PageBreakKind::TwoColumn => 2,
            _ => continue,
        };
        if start < index {
            layout_column_run(
                document_ir,
                &document_ir.blocks[start..index],
                options.clone(),
                text_width,
                enclosing_page,
                Some(&boundary.source),
                &mut state,
            );
        }
        options.column_count = columns;
        start = index + 1;
    }
    layout_column_run(
        document_ir,
        &document_ir.blocks[start..],
        options,
        text_width,
        enclosing_page,
        None,
        &mut state,
    );
    state.pages
}

struct PageSequence {
    pages: Vec<PageDisplayList>,
    pending_labels: Vec<tex_render_model::LabelDefinitionIr>,
    occurrences: std::collections::BTreeMap<String, usize>,
}

/// Page files of an earlier build are used again when the page hash is the
/// same. Raise this when the PDF or SVG of an unchanged display list changes.
const PAGE_WRITER_REVISION: u32 = 2;

fn layout_column_run(
    document_ir: &DocumentIr,
    blocks: &[IrBlock],
    options: PageDisplayListOptions,
    page_content_width_pt: f32,
    enclosing_page: Option<PageLengths>,
    boundary: Option<&SourceProvenance>,
    state: &mut PageSequence,
) {
    let text_block_is_exact = text_block_is_exact(document_ir);
    let content_height_pt =
        (options.page_height_pt - options.margin_top_pt - options.margin_bottom_pt).max(1.0);
    let page_lengths = enclosing_page.unwrap_or(PageLengths {
        text_width_pt: page_content_width_pt,
        text_height_pt: content_height_pt,
        paper_width_pt: options.page_width_pt,
        paper_height_pt: options.page_height_pt,
    });
    let (width_pt, height_pt) = options.output_media(document_ir);
    let mut page_hash_seed =
        format!("options:{options:?}:font-metrics:basic-v1:page-writer:{PAGE_WRITER_REVISION}");
    if (width_pt, height_pt) != (options.page_width_pt, options.page_height_pt) {
        page_hash_seed.push_str(&format!(":media:{width_pt}:{height_pt}"));
    }
    let is_core_relation_text =
        |text: &str| !text.is_empty() && text.chars().all(|ch| matches!(ch, '≤' | '≥' | '≠'));
    let text_advance_for_segment = |text: &str, font: &FontRequest, size_pt: f32| {
        if is_core_relation_text(text) {
            let mut symbol_font = font.clone();
            symbol_font.family = FontFamilyRequest::Symbol;
            symbol_font.series = FontSeries::Regular;
            symbol_font.shape = FontShape::Upright;
            symbol_font.role = FontRole::Math;
            text_advance_pt(text, &symbol_font, size_pt)
        } else {
            text_advance_pt(text, font, size_pt)
        }
    };
    let uses_nips_2014_metrics = document_ir
        .layout
        .as_ref()
        .and_then(|layout| layout.profile.as_deref())
        .is_some_and(|profile| profile.trim().eq_ignore_ascii_case("nips_2014"));
    let uses_cvpr_metrics = document_ir
        .layout
        .as_ref()
        .and_then(|layout| layout.profile.as_deref())
        .is_some_and(|profile| profile.trim().eq_ignore_ascii_case("cvpr"));
    let uses_standard_article_metrics = document_ir
        .document_class
        .as_ref()
        .is_some_and(|class| class.name.trim().eq_ignore_ascii_case("article"))
        && document_ir
            .layout
            .as_ref()
            .and_then(|layout| layout.profile.as_ref())
            .is_none();
    let column_count = options.column_count.max(1);
    let column_gap_pt = if options.column_gap_pt.is_finite() {
        options.column_gap_pt.max(0.0)
    } else {
        0.0
    };
    let total_column_gap_pt = column_gap_pt * column_count.saturating_sub(1) as f32;
    let column_width_pt =
        ((page_content_width_pt - total_column_gap_pt).max(1.0) / column_count as f32).max(1.0);
    let text_font_family = document_ir
        .layout
        .as_ref()
        .and_then(|layout| layout.text_font_family.as_ref())
        .map(|family| FontFamilyRequest::Named(family.clone()))
        .unwrap_or_else(|| {
            let uses_times = document_ir
                .layout
                .as_ref()
                .is_none_or(|layout| layout.profile.is_none())
                && document_ir.document_class.as_ref().is_some_and(|class| {
                    match class_file_stem(&class.name.trim().to_ascii_lowercase()) {
                        "bioinfo" => true,
                        "elsarticle" => class
                            .options
                            .iter()
                            .any(|option| option.trim().eq_ignore_ascii_case("times")),
                        _ => false,
                    }
                });
            if uses_times {
                FontFamilyRequest::Named("times".into())
            } else {
                FontFamilyRequest::Serif
            }
        });
    let body_font = FontRequest {
        family: text_font_family.clone(),
        series: FontSeries::Regular,
        shape: FontShape::Upright,
        size_pt: options.body_font_size_pt,
        role: FontRole::Body,
    };
    let bibliography_font_size_pt = options
        .bibliography_font_size_pt
        .unwrap_or(options.body_font_size_pt);
    let bibliography_line_height_pt = options
        .bibliography_line_height_pt
        .unwrap_or(options.line_height_pt);
    let bibliography_font = FontRequest {
        family: text_font_family.clone(),
        series: FontSeries::Regular,
        shape: FontShape::Upright,
        size_pt: bibliography_font_size_pt,
        role: FontRole::Body,
    };
    let heading_font = FontRequest {
        family: text_font_family.clone(),
        series: FontSeries::Bold,
        shape: FontShape::Upright,
        size_pt: options.heading_font_size_pt,
        role: FontRole::Heading,
    };
    let title_font = FontRequest {
        family: text_font_family.clone(),
        series: if options.title_font_bold {
            FontSeries::Bold
        } else {
            FontSeries::Regular
        },
        shape: FontShape::Upright,
        size_pt: options.title_font_size_pt,
        role: FontRole::Heading,
    };
    let author_date_font_size_pt = options
        .author_date_font_size_pt
        .unwrap_or(options.body_font_size_pt);
    let author_date_font = FontRequest {
        family: text_font_family.clone(),
        series: FontSeries::Regular,
        shape: FontShape::Upright,
        size_pt: author_date_font_size_pt,
        role: FontRole::Body,
    };
    let author_date_bold_font = FontRequest {
        series: FontSeries::Bold,
        ..author_date_font.clone()
    };
    let author_date_line_height_pt = options
        .author_date_line_height_pt
        .unwrap_or(options.line_height_pt);
    let abstract_font_size_pt = options
        .abstract_font_size_pt
        .unwrap_or(options.body_font_size_pt);
    let abstract_line_height_pt = options
        .abstract_line_height_pt
        .unwrap_or(options.line_height_pt);
    let abstract_font = FontRequest {
        family: text_font_family.clone(),
        series: FontSeries::Regular,
        shape: FontShape::Upright,
        size_pt: abstract_font_size_pt,
        role: FontRole::Body,
    };
    let abstract_heading_font_size_pt = options
        .abstract_heading_font_size_pt
        .unwrap_or(abstract_font_size_pt);
    let abstract_heading_line_height_pt = options
        .abstract_heading_line_height_pt
        .unwrap_or(abstract_line_height_pt);
    let abstract_heading_font = FontRequest {
        family: text_font_family,
        series: if options.abstract_heading_bold {
            FontSeries::Bold
        } else {
            FontSeries::Regular
        },
        shape: FontShape::Upright,
        size_pt: abstract_heading_font_size_pt,
        role: FontRole::Heading,
    };
    let math_font = FontRequest {
        family: FontFamilyRequest::Math,
        series: FontSeries::Regular,
        shape: FontShape::Upright,
        size_pt: options.body_font_size_pt,
        role: FontRole::Math,
    };
    let inline_segments = |content: &[InlineNode]| {
        let mut segments = Vec::new();
        for node in content {
            match node {
                InlineNode::Text { text, source } => {
                    segments.push(LogicalTextSegment {
                        text: text.clone(),
                        source: source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::Space { source } => {
                    segments.push(LogicalTextSegment {
                        text: " ".to_string(),
                        source: source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::LineBreak { source } => {
                    segments.push(LogicalTextSegment {
                        text: "\n".to_string(),
                        source: source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::Citation(citation) => {
                    segments.push(LogicalTextSegment {
                        text: citation.display_text.clone(),
                        source: citation.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::Reference(reference) => {
                    segments.push(LogicalTextSegment {
                        text: reference.display_text.clone(),
                        source: reference.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::Link(link) => {
                    segments.push(LogicalTextSegment {
                        text: link.display_text.clone(),
                        source: link.source.clone(),
                        link_target: Some(link.target.clone()),
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::FootnoteAnchor(anchor) => {
                    segments.push(LogicalTextSegment {
                        text: if anchor.draw_reference {
                            anchor.marker.clone()
                        } else {
                            String::new()
                        },
                        source: anchor.source.clone(),
                        link_target: Some(format!("latexd-footnote:{}", anchor.note_id)),
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                InlineNode::InlineMath {
                    raw_source,
                    normalized_text,
                    source,
                } => {
                    let text = normalized_text.as_ref().unwrap_or(raw_source);
                    let mut chunk_start = 0usize;
                    for (index, ch) in text.char_indices() {
                        if !matches!(ch, '≤' | '≥' | '≠') {
                            continue;
                        }
                        if chunk_start < index {
                            segments.push(LogicalTextSegment {
                                text: text[chunk_start..index].to_string(),
                                source: source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            });
                        }
                        let end = index + ch.len_utf8();
                        segments.push(LogicalTextSegment {
                            text: text[index..end].to_string(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                        chunk_start = end;
                    }
                    if chunk_start < text.len() {
                        segments.push(LogicalTextSegment {
                            text: text[chunk_start..].to_string(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                }
                InlineNode::RawFallback(fallback) => {
                    segments.push(LogicalTextSegment {
                        text: fallback
                            .normalized_visible_text
                            .clone()
                            .unwrap_or_else(|| fallback.source_excerpt.clone()),
                        source: fallback.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
            }
        }
        segments
    };

    let mut logical_items = Vec::new();
    for (block_index, block) in blocks.iter().enumerate() {
        match block {
            IrBlock::TitleBlock(block) => {
                if let Some(title) = &block.title {
                    let source = block
                        .title_source
                        .clone()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: title.clone(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: title_font.clone(),
                        size_pt: options.title_font_size_pt,
                        line_height_pt: options
                            .title_line_height_pt
                            .unwrap_or(options.line_height_pt),
                        gap_after_pt: options.title_gap_pt.unwrap_or(options.block_gap_pt * 2.0),
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
                let author_gap_after = if (uses_nips_2014_metrics || block.author_notes.is_empty())
                    && block.affiliations.is_empty()
                    && block.correspondence.is_empty()
                {
                    if block.date.is_some() {
                        options.author_date_gap_pt
                    } else if block.keywords.is_empty() && block.pacs.is_empty() {
                        options.front_matter_gap_pt
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                if options.authors_on_single_line && !block.authors.is_empty() {
                    let mut segments = Vec::new();
                    for (index, author) in block.authors.iter().enumerate() {
                        let source = block
                            .author_sources
                            .get(index)
                            .cloned()
                            .unwrap_or_else(|| block.source.clone());
                        if index > 0 {
                            segments.push(LogicalTextSegment {
                                text: "            ".to_string(),
                                source: block.source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            });
                        }
                        segments.push(LogicalTextSegment {
                            text: author.clone(),
                            source,
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments,
                        source: block.source.clone(),
                        font: if options.author_bold_row_count > 0 {
                            author_date_bold_font.clone()
                        } else {
                            author_date_font.clone()
                        },
                        size_pt: author_date_font_size_pt,
                        line_height_pt: author_date_line_height_pt,
                        gap_after_pt: author_gap_after,
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                } else {
                    for (index, author) in block.authors.iter().enumerate() {
                        let source = block
                            .author_sources
                            .get(index)
                            .cloned()
                            .unwrap_or_else(|| block.source.clone());
                        let mut gap_after_pt = if index + 1 == block.authors.len() {
                            author_gap_after
                        } else {
                            0.0
                        };
                        if index == 0 {
                            gap_after_pt += options.author_first_row_extra_gap_pt;
                        }
                        logical_items.push(LogicalItem::Text(LogicalTextRun {
                            segments: vec![LogicalTextSegment {
                                text: author.clone(),
                                source: source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            }],
                            source,
                            font: if index < options.author_bold_row_count {
                                author_date_bold_font.clone()
                            } else {
                                author_date_font.clone()
                            },
                            size_pt: author_date_font_size_pt,
                            line_height_pt: author_date_line_height_pt,
                            gap_after_pt,
                            first_line_indent_pt: 0.0,
                            continuation_indent_pt: 0.0,
                            right_indent_pt: 0.0,
                            preserve_leading_whitespace: false,
                            full_width: true,
                        }));
                    }
                }
                if !uses_nips_2014_metrics {
                    for (index, note) in block.author_notes.iter().enumerate() {
                        let source = block
                            .author_note_sources
                            .get(index)
                            .cloned()
                            .unwrap_or_else(|| block.source.clone());
                        logical_items.push(LogicalItem::Text(LogicalTextRun {
                            segments: vec![LogicalTextSegment {
                                text: note.clone(),
                                source: source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            }],
                            source,
                            font: body_font.clone(),
                            size_pt: options.body_font_size_pt,
                            line_height_pt: options.line_height_pt,
                            gap_after_pt: if index + 1 == block.author_notes.len()
                                && block.affiliations.is_empty()
                                && block.correspondence.is_empty()
                                && block.date.is_none()
                                && block.keywords.is_empty()
                                && block.pacs.is_empty()
                            {
                                options.front_matter_gap_pt
                            } else {
                                0.0
                            },
                            first_line_indent_pt: 0.0,
                            continuation_indent_pt: 0.0,
                            right_indent_pt: 0.0,
                            preserve_leading_whitespace: false,
                            full_width: true,
                        }));
                    }
                }
                for (index, affiliation) in block.affiliations.iter().enumerate() {
                    let source = block
                        .affiliation_sources
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: affiliation.clone(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if index + 1 == block.affiliations.len()
                            && block.correspondence.is_empty()
                            && block.date.is_none()
                            && block.keywords.is_empty()
                            && block.pacs.is_empty()
                        {
                            options.front_matter_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
                for (index, correspondence) in block.correspondence.iter().enumerate() {
                    let source = block
                        .correspondence_sources
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: correspondence.clone(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if index + 1 == block.correspondence.len()
                            && block.date.is_none()
                            && block.keywords.is_empty()
                            && block.pacs.is_empty()
                        {
                            options.front_matter_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
                if let Some(date) = &block.date {
                    let source = block
                        .date_source
                        .clone()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: date.clone(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: author_date_font.clone(),
                        size_pt: author_date_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if block.keywords.is_empty() && block.pacs.is_empty() {
                            options.front_matter_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
                for (index, keyword) in block.keywords.iter().enumerate() {
                    let source = block
                        .keyword_sources
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: format!("Keywords: {keyword}"),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if block.pacs.is_empty() && index + 1 == block.keywords.len()
                        {
                            options.front_matter_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
                for (index, pacs) in block.pacs.iter().enumerate() {
                    let source = block
                        .pacs_sources
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: format!("PACS: {pacs}"),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if index + 1 == block.pacs.len() {
                            options.front_matter_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: true,
                    }));
                }
            }
            IrBlock::Abstract(block) => {
                let abstract_heading_indent_pt = if options.abstract_heading_centered {
                    let heading_width_pt = text_advance_pt(
                        "Abstract",
                        &abstract_heading_font,
                        abstract_heading_font_size_pt,
                    );
                    ((column_width_pt - heading_width_pt) / 2.0).max(0.0)
                } else {
                    0.0
                };
                // The text after an equation in the abstract has no new heading.
                let is_continuation = blocks[..block_index].iter().any(|previous| {
                    matches!(
                        previous,
                        IrBlock::Abstract(previous) if previous.source == block.source
                    )
                });
                let abstract_heading = LogicalItem::Text(LogicalTextRun {
                    segments: vec![LogicalTextSegment {
                        text: "Abstract".to_string(),
                        source: block.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    }],
                    source: block.source.clone(),
                    font: abstract_heading_font.clone(),
                    size_pt: abstract_heading_font_size_pt,
                    line_height_pt: abstract_heading_line_height_pt,
                    gap_after_pt: options.abstract_heading_gap_pt,
                    first_line_indent_pt: abstract_heading_indent_pt,
                    continuation_indent_pt: 0.0,
                    right_indent_pt: 0.0,
                    preserve_leading_whitespace: false,
                    full_width: false,
                });
                if !is_continuation {
                    logical_items.push(abstract_heading);
                }
                if !block.content.is_empty() {
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: inline_segments(&block.content),
                        source: block.source.clone(),
                        font: abstract_font.clone(),
                        size_pt: abstract_font_size_pt,
                        line_height_pt: abstract_line_height_pt,
                        gap_after_pt: options
                            .abstract_gap_after_pt
                            .unwrap_or(options.block_gap_pt),
                        first_line_indent_pt: if is_continuation {
                            options.abstract_indent_pt
                        } else {
                            options.abstract_indent_pt + options.abstract_first_line_indent_pt
                        },
                        continuation_indent_pt: options.abstract_indent_pt,
                        right_indent_pt: options.abstract_indent_pt,
                        preserve_leading_whitespace: false,
                        full_width: false,
                    }));
                }
            }
            IrBlock::Heading(block) => {
                let legacy_metrics = (
                    options.heading_font_size_pt,
                    options.line_height_pt,
                    0.0,
                    options.block_gap_pt,
                    " ",
                );
                let (font_size_pt, line_height_pt, gap_before_pt, gap_after_pt, number_separator) =
                    if uses_standard_article_metrics {
                        let scale = options.body_font_size_pt / 10.0;
                        match block.level {
                            1 => (
                                options.heading_font_size_pt,
                                if options.heading_font_size_pt > 15.0 {
                                    22.0 * 72.0 / 72.27
                                } else {
                                    18.0 * 72.0 / 72.27
                                },
                                0.0,
                                3.0 * scale,
                                "     ",
                            ),
                            2 => (
                                if options.body_font_size_pt >= 11.5 {
                                    14.4 * 72.0 / 72.27
                                } else {
                                    12.0 * 72.0 / 72.27
                                },
                                if options.body_font_size_pt >= 11.5 {
                                    18.0 * 72.0 / 72.27
                                } else {
                                    14.0 * 72.0 / 72.27
                                },
                                16.0 * scale,
                                4.5 * scale,
                                "     ",
                            ),
                            3 => (
                                options.body_font_size_pt,
                                options.line_height_pt,
                                14.0 * scale,
                                6.5 * scale,
                                "     ",
                            ),
                            _ => legacy_metrics,
                        }
                    } else if uses_nips_2014_metrics && block.level == 1 {
                        (
                            options.heading_font_size_pt,
                            options
                                .heading_line_height_pt
                                .unwrap_or(options.line_height_pt),
                            options.heading_gap_before_pt.unwrap_or(0.0),
                            options.heading_gap_after_pt.unwrap_or(options.block_gap_pt),
                            options.heading_number_separator.as_deref().unwrap_or(" "),
                        )
                    } else {
                        legacy_metrics
                    };
                let font = FontRequest {
                    size_pt: font_size_pt,
                    ..heading_font.clone()
                };
                let mut segments = Vec::new();
                if let Some(number) = &block.number {
                    segments.push(LogicalTextSegment {
                        text: number.clone(),
                        source: block.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                    segments.push(LogicalTextSegment {
                        text: number_separator.to_string(),
                        source: block.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                }
                segments.extend(inline_segments(&block.content));
                if gap_before_pt > 0.0 {
                    logical_items.push(LogicalItem::VerticalGap(gap_before_pt));
                }
                logical_items.push(LogicalItem::Text(LogicalTextRun {
                    segments,
                    source: block.source.clone(),
                    font,
                    size_pt: font_size_pt,
                    line_height_pt,
                    gap_after_pt,
                    first_line_indent_pt: 0.0,
                    continuation_indent_pt: 0.0,
                    right_indent_pt: 0.0,
                    preserve_leading_whitespace: false,
                    full_width: false,
                }));
            }
            IrBlock::Paragraph(block) => {
                let follows_heading =
                    block_index > 0 && matches!(blocks[block_index - 1], IrBlock::Heading(_));
                let follows_display_math =
                    block_index > 0 && matches!(blocks[block_index - 1], IrBlock::DisplayMath(_));
                logical_items.push(LogicalItem::Text(LogicalTextRun {
                    segments: inline_segments(&block.content),
                    source: block.source.clone(),
                    font: body_font.clone(),
                    size_pt: options.body_font_size_pt,
                    line_height_pt: options.line_height_pt,
                    gap_after_pt: options.paragraph_gap_pt.unwrap_or(options.block_gap_pt),
                    first_line_indent_pt: if follows_heading || follows_display_math {
                        0.0
                    } else {
                        options.paragraph_first_line_indent_pt
                    },
                    continuation_indent_pt: 0.0,
                    right_indent_pt: 0.0,
                    preserve_leading_whitespace: false,
                    full_width: false,
                }));
            }
            IrBlock::Environment(block) => {
                logical_items.push(LogicalItem::Text(LogicalTextRun {
                    segments: inline_segments(&block.content),
                    source: block.source.clone(),
                    font: body_font.clone(),
                    size_pt: options.body_font_size_pt,
                    line_height_pt: options.line_height_pt,
                    gap_after_pt: options.block_gap_pt,
                    first_line_indent_pt: 0.0,
                    continuation_indent_pt: 0.0,
                    right_indent_pt: 0.0,
                    preserve_leading_whitespace: false,
                    full_width: false,
                }));
            }
            IrBlock::LayoutContainer(block) => {
                let width_pt = parse_table_width_spec_pt(
                    &block.width_spec,
                    column_width_pt,
                    page_lengths,
                    &options,
                )
                .unwrap_or(column_width_pt)
                .clamp(1.0, column_width_pt);
                let declared_height_pt = block.height_spec.as_deref().and_then(|height_spec| {
                    parse_table_width_spec_pt(height_spec, column_width_pt, page_lengths, &options)
                });
                let is_algorithm = matches!(block.name.as_str(), "algorithm" | "algorithm*");
                logical_items.push(LogicalItem::Container(build_logical_container(
                    block.name.clone(),
                    width_pt,
                    declared_height_pt,
                    block.alignment,
                    block.inner_alignment,
                    with_notes(block.children.clone(), &document_ir.footnotes),
                    block.source.clone(),
                    &options,
                    document_ir.layout.as_ref(),
                    PageLengths {
                        text_width_pt: if is_algorithm {
                            page_lengths.text_width_pt
                        } else {
                            width_pt
                        },
                        ..page_lengths
                    },
                    is_algorithm,
                    false,
                    false,
                )));
            }
            IrBlock::Float(block) => {
                let width_pt = if block.full_width {
                    page_content_width_pt
                } else {
                    column_width_pt
                };
                let mut children = block.children.clone();
                if let Some(caption) = &block.caption {
                    let source = block
                        .caption_source
                        .clone()
                        .unwrap_or_else(|| block.source.clone());
                    children.push(IrBlock::Paragraph(tex_render_model::ParagraphBlock {
                        content: vec![InlineNode::Text {
                            text: caption.clone(),
                            source: source.clone(),
                        }],
                        source,
                    }));
                }
                let name = match block.kind {
                    FloatKind::Figure => "figure",
                    FloatKind::Table => "table",
                };
                logical_items.push(LogicalItem::ContainerRow(vec![build_logical_container(
                    name.to_string(),
                    width_pt,
                    None,
                    Some(LayoutAlignment::Top),
                    Some(LayoutAlignment::Top),
                    with_notes(children, &document_ir.footnotes),
                    block.source.clone(),
                    &options,
                    document_ir.layout.as_ref(),
                    page_lengths,
                    !matches!(block.placement, FloatPlacement::Here),
                    !matches!(block.placement, FloatPlacement::Here),
                    block.full_width,
                )]));
            }
            IrBlock::List(block) => {
                let uses_standard_list_metrics = uses_standard_article_metrics
                    && matches!(block.kind, ListKind::Unordered | ListKind::Ordered);
                let (item_gap_after_pt, list_gap_before_pt, label_separator) =
                    if uses_standard_list_metrics {
                        const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;
                        let (top_sep_tex_pt, partop_sep_tex_pt) =
                            if options.body_font_size_pt >= 11.5 {
                                (10.0, 3.0)
                            } else if options.body_font_size_pt >= 10.5 {
                                (9.0, 3.0)
                            } else {
                                (8.0, 2.0)
                            };
                        let item_baseline_delta_pt =
                            (options.line_height_pt + top_sep_tex_pt) * TEX_POINT_TO_PDF_POINT;
                        let gap_before_tex_pt = if block_index > 0
                            && matches!(blocks[block_index - 1], IrBlock::List(_))
                        {
                            partop_sep_tex_pt
                        } else {
                            top_sep_tex_pt
                        };
                        (
                            (item_baseline_delta_pt - options.line_height_pt).max(0.0),
                            gap_before_tex_pt * TEX_POINT_TO_PDF_POINT,
                            "  ",
                        )
                    } else {
                        (0.0, 0.0, " ")
                    };
                // The first item can be the rest of one that has another block,
                // such as an equation, inside of it. An empty label alone can
                // also be the `\item[]` that begins a list.
                let continues_item = block
                    .items
                    .first()
                    .is_some_and(|item| item.marker.is_empty())
                    && blocks[..block_index].iter().any(|previous| {
                        matches!(
                            previous,
                            IrBlock::List(previous) if previous.source == block.source
                        )
                    });
                if list_gap_before_pt > 0.0 && !continues_item {
                    logical_items.push(LogicalItem::VerticalGap(list_gap_before_pt));
                }
                for (index, item) in block.items.iter().enumerate() {
                    let is_continuation = continues_item && index == 0;
                    let marker_text = if uses_standard_list_metrics {
                        item.marker.clone()
                    } else {
                        format!("{} ", item.marker)
                    };
                    let marker_advance_pt = text_advance_pt(
                        &format!("{marker_text}{label_separator}"),
                        &body_font,
                        options.body_font_size_pt,
                    );
                    let mut segments = Vec::new();
                    if !is_continuation {
                        segments.push(LogicalTextSegment {
                            text: marker_text,
                            source: item.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                    if uses_standard_list_metrics && !is_continuation {
                        segments.push(LogicalTextSegment {
                            text: label_separator.to_string(),
                            source: item.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                    segments.extend(inline_segments(&item.content));
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments,
                        source: item.source.clone(),
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: if uses_standard_list_metrics {
                            item_gap_after_pt
                        } else if index + 1 == block.items.len() {
                            options.block_gap_pt
                        } else {
                            0.0
                        },
                        first_line_indent_pt: if is_continuation {
                            options.list_continuation_indent_pt
                        } else if uses_standard_list_metrics {
                            (options.list_continuation_indent_pt - marker_advance_pt).max(0.0)
                        } else {
                            0.0
                        },
                        continuation_indent_pt: options.list_continuation_indent_pt,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: false,
                    }));
                }
                if block.items.is_empty() {
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: Vec::new(),
                        source: block.source.clone(),
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: options.block_gap_pt,
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: options.list_continuation_indent_pt,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: false,
                    }));
                }
            }
            IrBlock::DisplayMath(block) => {
                logical_items.push(LogicalItem::DisplayMath(LogicalDisplayMath {
                    structure: block.structure.clone(),
                    fallback_text: block
                        .normalized_text
                        .clone()
                        .unwrap_or_else(|| block.raw_source.clone()),
                    source: block.source.clone(),
                    font: math_font.clone(),
                    size_pt: options.body_font_size_pt,
                    gap_before_pt: options.display_math_gap_before_pt,
                    gap_after_pt: options.display_math_gap_after_pt,
                }));
            }
            IrBlock::Bibliography(block) => {
                let BibliographyBlock { items, source } = block;
                for (index, item) in items.iter().enumerate() {
                    let text = if let Some(label) = &item.label {
                        format!("[{label}] {}", item.content)
                    } else {
                        item.content.clone()
                    };
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text,
                            source: item.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source: item.source.clone(),
                        font: bibliography_font.clone(),
                        size_pt: bibliography_font_size_pt,
                        line_height_pt: bibliography_line_height_pt,
                        gap_after_pt: if index + 1 == items.len() {
                            options.block_gap_pt
                        } else {
                            options.bibliography_item_gap_pt
                        },
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: options.bibliography_continuation_indent_pt,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: false,
                    }));
                }
                if items.is_empty() {
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: Vec::new(),
                        source: source.clone(),
                        font: bibliography_font.clone(),
                        size_pt: bibliography_font_size_pt,
                        line_height_pt: bibliography_line_height_pt,
                        gap_after_pt: options.block_gap_pt,
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: options.bibliography_continuation_indent_pt,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width: false,
                    }));
                }
            }
            graphic @ (IrBlock::Graphic(_) | IrBlock::FullWidthGraphic(_)) => {
                let (block, full_width) = match graphic {
                    IrBlock::Graphic(block) => (block, false),
                    IrBlock::FullWidthGraphic(block) => (block, true),
                    _ => unreachable!(),
                };
                logical_items.push(LogicalItem::Image(LogicalImage {
                    path: block.path.clone(),
                    options: block.options.clone(),
                    page_selection: block.page_selection.clone(),
                    asset_format: block.asset_format,
                    asset_hash: block.asset_hash.clone(),
                    asset_dimensions: block.asset_dimensions,
                    caption: None,
                    caption_source: None,
                    source: block.source.clone(),
                    gap_after_pt: if block.caption.is_some() {
                        0.0
                    } else {
                        options.block_gap_pt
                    },
                    full_width,
                }));
                if let Some(caption) = &block.caption {
                    let source = block
                        .caption_source
                        .clone()
                        .unwrap_or_else(|| block.source.clone());
                    logical_items.push(LogicalItem::Text(LogicalTextRun {
                        segments: vec![LogicalTextSegment {
                            text: caption.clone(),
                            source: source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        }],
                        source,
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        line_height_pt: options.line_height_pt,
                        gap_after_pt: options.block_gap_pt,
                        first_line_indent_pt: 0.0,
                        continuation_indent_pt: 0.0,
                        right_indent_pt: 0.0,
                        preserve_leading_whitespace: false,
                        full_width,
                    }));
                }
            }
            IrBlock::IncludedPdfPage(block) => {
                logical_items.push(LogicalItem::FullPageImage(LogicalImage {
                    path: block.path.clone(),
                    options: block.options.clone(),
                    page_selection: block.page_selection.clone(),
                    asset_format: block.asset_format,
                    asset_hash: block.asset_hash.clone(),
                    asset_dimensions: block.asset_dimensions,
                    caption: None,
                    caption_source: None,
                    source: block.source.clone(),
                    gap_after_pt: 0.0,
                    full_width: true,
                }));
            }
            IrBlock::PageBreak(block) => {
                logical_items.push(LogicalItem::PageBreak(block.kind));
            }
            table @ (IrBlock::Table(_) | IrBlock::FullWidthTable(_)) => {
                let (block, full_width) = match table {
                    IrBlock::Table(block) => (block, false),
                    IrBlock::FullWidthTable(block) => (block, true),
                    _ => unreachable!(),
                };
                #[derive(Clone)]
                struct RenderedTableCell {
                    text: String,
                    column_span: usize,
                    column_index: usize,
                    alignment: Option<TableColumnAlignment>,
                    rule_before_count: u8,
                    rule_after_count: u8,
                }

                let row_column_count = |row: &TableRow| {
                    row.cells
                        .iter()
                        .map(|cell| cell.column_span.unwrap_or(1).max(1))
                        .sum::<usize>()
                };
                let expected_column_count = block
                    .columns
                    .len()
                    .max(block.rows.iter().map(row_column_count).max().unwrap_or(0));
                let mut active_row_spans = Vec::<usize>::new();
                let mut rendered_rows = Vec::new();
                for row in &block.rows {
                    let active_column_count = active_row_spans
                        .iter()
                        .take(expected_column_count)
                        .filter(|remaining| **remaining > 0)
                        .count();
                    let skip_active_columns = active_column_count > 0
                        && row_column_count(row) + active_column_count <= expected_column_count;
                    let mut column_index = 0usize;
                    let mut rendered_cells = Vec::new();
                    for cell in &row.cells {
                        if skip_active_columns {
                            while active_row_spans.get(column_index).copied().unwrap_or(0) > 0 {
                                rendered_cells.push(RenderedTableCell {
                                    text: String::new(),
                                    column_span: 1,
                                    column_index,
                                    alignment: None,
                                    rule_before_count: 0,
                                    rule_after_count: 0,
                                });
                                column_index += 1;
                            }
                        }
                        let column_span = cell.column_span.unwrap_or(1).max(1);
                        let row_span = cell.row_span.filter(|row_span| *row_span > 1);
                        while column_index + column_span > active_row_spans.len() {
                            active_row_spans.push(0);
                        }
                        if let Some(row_span) = row_span {
                            for column in column_index..column_index + column_span {
                                active_row_spans[column] = active_row_spans[column].max(row_span);
                            }
                        }
                        let mut text = String::new();
                        if let Some(prefix) = block
                            .columns
                            .get(column_index)
                            .and_then(|column| column.cell_prefix.as_deref())
                        {
                            text.push_str(prefix);
                        }
                        if let Some(prefix) = &cell.cell_prefix {
                            text.push_str(prefix);
                        }
                        text.push_str(&cell.text);
                        if let Some(suffix) = &cell.cell_suffix {
                            text.push_str(suffix);
                        }
                        if let Some(suffix) = block
                            .columns
                            .get(column_index)
                            .and_then(|column| column.cell_suffix.as_deref())
                        {
                            text.push_str(suffix);
                        }
                        rendered_cells.push(RenderedTableCell {
                            text,
                            column_span,
                            column_index,
                            alignment: cell.alignment,
                            rule_before_count: cell.rule_before_count,
                            rule_after_count: cell.rule_after_count,
                        });
                        column_index += column_span;
                    }
                    for remaining in &mut active_row_spans {
                        *remaining = remaining.saturating_sub(1);
                    }
                    rendered_rows.push(rendered_cells);
                }
                let mut segments = Vec::new();
                let mut column_widths = Vec::new();
                for row in &rendered_rows {
                    for cell in row {
                        let column_index = cell.column_index;
                        let column_span = cell.column_span;
                        while column_index + column_span > column_widths.len() {
                            column_widths.push(0usize);
                        }
                        let is_fixed_body_cell = cell.alignment.is_none()
                            && block
                                .columns
                                .get(column_index)
                                .is_some_and(|column| column.width_pt_milli.is_some());
                        if column_span == 1 {
                            let minimum_content_width = if is_fixed_body_cell {
                                cell.text
                                    .split_whitespace()
                                    .map(|word| word.chars().count())
                                    .max()
                                    .unwrap_or(0)
                            } else {
                                cell.text
                                    .split('\n')
                                    .map(|line| line.chars().count())
                                    .max()
                                    .unwrap_or(0)
                            };
                            column_widths[column_index] =
                                column_widths[column_index].max(minimum_content_width);
                        }
                    }
                }
                let mut decimal_left_widths = vec![0usize; column_widths.len()];
                let mut decimal_right_widths = vec![0usize; column_widths.len()];
                for row in &rendered_rows {
                    for cell in row {
                        let column_index = cell.column_index;
                        if cell.column_span != 1 {
                            continue;
                        }
                        let Some(column) = block.columns.get(column_index) else {
                            continue;
                        };
                        if !matches!(column.alignment, TableColumnAlignment::Decimal) {
                            continue;
                        }
                        while column_index >= decimal_left_widths.len() {
                            decimal_left_widths.push(0usize);
                            decimal_right_widths.push(0usize);
                        }
                        let (left_width, right_width) = if let Some(dot_index) = cell.text.find('.')
                        {
                            (
                                cell.text[..dot_index].chars().count(),
                                cell.text[dot_index + 1..].chars().count(),
                            )
                        } else {
                            (cell.text.chars().count(), 0)
                        };
                        decimal_left_widths[column_index] =
                            decimal_left_widths[column_index].max(left_width);
                        decimal_right_widths[column_index] =
                            decimal_right_widths[column_index].max(right_width);
                    }
                }
                for column_index in 0..column_widths.len() {
                    if !block.columns.get(column_index).is_some_and(|column| {
                        matches!(column.alignment, TableColumnAlignment::Decimal)
                    }) {
                        continue;
                    }
                    let right_width = decimal_right_widths.get(column_index).copied().unwrap_or(0);
                    let decimal_width = decimal_left_widths.get(column_index).copied().unwrap_or(0)
                        + if right_width > 0 { 1 + right_width } else { 0 };
                    column_widths[column_index] = column_widths[column_index].max(decimal_width);
                }
                let column_rule_before_count = |column_index: usize| -> u8 {
                    block
                        .columns
                        .get(column_index)
                        .map(|column| {
                            if column.rule_before_count > 0 {
                                column.rule_before_count
                            } else if column.rule_before {
                                1
                            } else {
                                0
                            }
                        })
                        .unwrap_or(0)
                };
                let column_rule_after_count = |column_index: usize| -> u8 {
                    block
                        .columns
                        .get(column_index)
                        .map(|column| {
                            if column.rule_after_count > 0 {
                                column.rule_after_count
                            } else if column.rule_after {
                                1
                            } else {
                                0
                            }
                        })
                        .unwrap_or(0)
                };
                let base_separator_width =
                    |previous_column_index: usize, column_index: usize| -> usize {
                        let rule_count = column_rule_after_count(previous_column_index)
                            .max(column_rule_before_count(column_index));
                        if rule_count > 0 {
                            3
                        } else if let Some(separator) = block
                            .columns
                            .get(previous_column_index)
                            .and_then(|column| column.separator_after.as_deref())
                        {
                            separator.chars().count()
                        } else {
                            3
                        }
                    };
                let base_spanned_separator_width =
                    |start_column: usize, end_column: usize| -> usize {
                        (start_column + 1..end_column)
                            .map(|column| base_separator_width(column - 1, column))
                            .sum()
                    };
                let table_glyph_width_pt = (options.body_font_size_pt * 0.6).max(1.0);
                for (column_index, column) in block.columns.iter().enumerate() {
                    if let Some(width_pt_milli) = column.width_pt_milli {
                        while column_index >= column_widths.len() {
                            column_widths.push(0usize);
                        }
                        let min_chars = (((width_pt_milli as f32 / 1000.0) / table_glyph_width_pt)
                            - 0.001)
                            .ceil()
                            .max(1.0) as usize;
                        column_widths[column_index] = column_widths[column_index].max(min_chars);
                    }
                }
                for row in &rendered_rows {
                    for cell in row {
                        let column_index = cell.column_index;
                        let column_span = cell.column_span;
                        let end_column = (column_index + column_span).min(column_widths.len());
                        let mut spanned_width = column_widths[column_index..end_column]
                            .iter()
                            .sum::<usize>();
                        spanned_width += base_spanned_separator_width(column_index, end_column);
                        let text_width = cell
                            .text
                            .split('\n')
                            .map(|line| line.chars().count())
                            .max()
                            .unwrap_or(0);
                        if (column_span > 1 || cell.alignment.is_some())
                            && text_width > spanned_width
                            && end_column > 0
                        {
                            column_widths[end_column - 1] += text_width - spanned_width;
                        }
                    }
                }
                let table_area_width_pt = if full_width {
                    page_content_width_pt
                } else {
                    column_width_pt
                };
                let mut separator_extra_widths =
                    vec![0usize; column_widths.len().saturating_sub(1)];
                let mut requested_table_width_pt = None;
                if let Some(width_spec) = block.width_spec.as_deref() {
                    if let Some(table_width_pt) = parse_table_width_spec_pt(
                        width_spec,
                        table_area_width_pt,
                        page_lengths,
                        &options,
                    ) && !column_widths.is_empty()
                    {
                        let table_width_pt = table_width_pt.clamp(1.0, table_area_width_pt);
                        requested_table_width_pt = Some(table_width_pt);
                        let line_char_budget = options.max_chars_per_line.max(1).min(
                            ((table_area_width_pt / table_glyph_width_pt).floor() as usize).max(1),
                        );
                        let current_chars = column_widths.iter().sum::<usize>()
                            + base_spanned_separator_width(0, column_widths.len());
                        let target_chars = ((table_width_pt / table_glyph_width_pt).floor()
                            as usize)
                            .max(1)
                            .min(line_char_budget);
                        if target_chars > current_chars {
                            let stretch_columns = block
                                .columns
                                .iter()
                                .enumerate()
                                .filter_map(|(index, column)| {
                                    (index < column_widths.len()
                                        && matches!(
                                            column.alignment,
                                            TableColumnAlignment::Paragraph
                                        )
                                        && column.width_pt_milli.is_none())
                                    .then_some(index)
                                })
                                .collect::<Vec<_>>();
                            let extra_chars = target_chars - current_chars;
                            if !stretch_columns.is_empty() {
                                let base_extra = extra_chars / stretch_columns.len();
                                let mut remainder = extra_chars % stretch_columns.len();
                                for column_index in stretch_columns {
                                    column_widths[column_index] += base_extra;
                                    if remainder > 0 {
                                        column_widths[column_index] += 1;
                                        remainder -= 1;
                                    }
                                }
                            } else if !separator_extra_widths.is_empty() {
                                let base_extra = extra_chars / separator_extra_widths.len();
                                let mut remainder = extra_chars % separator_extra_widths.len();
                                for extra_width in &mut separator_extra_widths {
                                    *extra_width += base_extra;
                                    if remainder > 0 {
                                        *extra_width += 1;
                                        remainder -= 1;
                                    }
                                }
                            } else if let Some(last_width) = column_widths.last_mut() {
                                *last_width += extra_chars;
                            }
                        }
                    }
                }
                let separator_width =
                    |previous_column_index: usize, column_index: usize| -> usize {
                        let extra_width = if column_index == previous_column_index + 1 {
                            separator_extra_widths
                                .get(previous_column_index)
                                .copied()
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        base_separator_width(previous_column_index, column_index) + extra_width
                    };
                let spanned_separator_width = |start_column: usize, end_column: usize| -> usize {
                    (start_column + 1..end_column)
                        .map(|column| separator_width(column - 1, column))
                        .sum()
                };
                struct RenderedTablePhysicalRow {
                    source_row_index: usize,
                    cells: Vec<RenderedTableCell>,
                    first_line: bool,
                    last_line: bool,
                }
                let wrap_table_cell_text = |text: &str, width_chars: usize| {
                    let width_chars = width_chars.max(1);
                    let mut lines = Vec::new();
                    for source_line in text.split('\n') {
                        let mut words = source_line.split_whitespace();
                        let Some(first_word) = words.next() else {
                            lines.push(String::new());
                            continue;
                        };
                        let mut line = first_word.to_string();
                        for word in words {
                            if line.chars().count() + 1 + word.chars().count() <= width_chars {
                                line.push(' ');
                                line.push_str(word);
                            } else {
                                lines.push(line.to_string());
                                line = word.to_string();
                            }
                        }
                        lines.push(line);
                    }
                    if lines.is_empty() {
                        lines.push(String::new());
                    }
                    lines
                };
                let mut physical_rows = Vec::new();
                for (source_row_index, rendered_cells) in rendered_rows.iter().enumerate() {
                    let wrapped_cells = rendered_cells
                        .iter()
                        .map(|cell| {
                            let end_column =
                                (cell.column_index + cell.column_span).min(column_widths.len());
                            let mut cell_width = column_widths[cell.column_index..end_column]
                                .iter()
                                .sum::<usize>();
                            cell_width += spanned_separator_width(cell.column_index, end_column);
                            let should_wrap = cell.column_span == 1
                                && cell.alignment.is_none()
                                && block
                                    .columns
                                    .get(cell.column_index)
                                    .is_some_and(|column| column.width_pt_milli.is_some());
                            if should_wrap {
                                wrap_table_cell_text(&cell.text, cell_width)
                            } else {
                                cell.text.split('\n').map(str::to_string).collect()
                            }
                        })
                        .collect::<Vec<_>>();
                    let line_count = wrapped_cells.iter().map(Vec::len).max().unwrap_or(1);
                    for line_index in 0..line_count {
                        let cells = rendered_cells
                            .iter()
                            .zip(&wrapped_cells)
                            .map(|(cell, lines)| {
                                let mut cell = cell.clone();
                                cell.text = lines.get(line_index).cloned().unwrap_or_default();
                                cell
                            })
                            .collect();
                        physical_rows.push(RenderedTablePhysicalRow {
                            source_row_index,
                            cells,
                            first_line: line_index == 0,
                            last_line: line_index + 1 == line_count,
                        });
                    }
                }
                let rule_width = column_widths.iter().sum::<usize>()
                    + spanned_separator_width(0, column_widths.len());
                let natural_table_width_pt = rule_width.max(1) as f32 * table_glyph_width_pt;
                let fitted_table_width_pt = requested_table_width_pt
                    .unwrap_or(table_area_width_pt)
                    .min(table_area_width_pt);
                let table_font_scale = if natural_table_width_pt > fitted_table_width_pt {
                    (fitted_table_width_pt / natural_table_width_pt).clamp(0.1, 1.0)
                } else {
                    1.0
                };
                let table_font_size_pt = options.body_font_size_pt * table_font_scale;
                let table_vertical_scale = if table_font_scale < 1.0 {
                    if requested_table_width_pt.is_some() {
                        // The fallback uses a monospaced row to preserve columns, while TeX tables
                        // normally use a substantially narrower proportional face. Compensate for
                        // that width overestimate before applying a resizebox scale vertically.
                        (table_font_scale * (0.6 / 0.45)).min(1.0)
                    } else {
                        // Width fitting is a fallback limitation, not an instruction to collapse
                        // the source table's baseline spacing.
                        table_font_scale.max(0.9)
                    }
                } else {
                    1.0
                };
                let table_row_stretch = if uses_cvpr_metrics { 1.1 } else { 1.0 };
                let table_line_height_pt =
                    options.line_height_pt * table_vertical_scale * table_row_stretch;
                let table_side_indent_pt = if full_width {
                    0.0
                } else if let Some(width) = requested_table_width_pt {
                    ((table_area_width_pt - width) / 2.0).max(0.0)
                } else if block.caption.is_none() {
                    options.paragraph_first_line_indent_pt
                } else {
                    0.0
                };
                let rule_text = "-".repeat(rule_width.max(3));
                let partial_rule_text = |span: &TableRuleSpan| {
                    if column_widths.is_empty() {
                        return rule_text.clone();
                    }
                    let start_column = span.start_column.min(column_widths.len().saturating_sub(1));
                    let end_column = span.end_column.min(column_widths.len().saturating_sub(1));
                    if end_column < start_column {
                        return rule_text.clone();
                    }
                    let mut start_offset = 0usize;
                    for column in 0..start_column {
                        start_offset += column_widths[column] + separator_width(column, column + 1);
                    }
                    let mut end_offset = start_offset;
                    for column in start_column..=end_column {
                        end_offset += column_widths[column];
                        if column < end_column {
                            end_offset += separator_width(column, column + 1);
                        }
                    }
                    let mut chars = vec![' '; rule_width.max(3)];
                    for index in start_offset..end_offset.min(chars.len()) {
                        chars[index] = '-';
                    }
                    chars.into_iter().collect::<String>()
                };
                let partial_rule_trim_pt = |enabled: bool, trim_pt_milli: Option<u32>| {
                    enabled.then(|| {
                        trim_pt_milli
                            .map(|trim| trim as f32 / 1000.0)
                            .unwrap_or(table_glyph_width_pt)
                    })
                };
                let table_vertical_rule_offsets = || {
                    let mut offsets = Vec::new();
                    if column_widths.is_empty() {
                        return offsets;
                    }

                    let left_rule_count = column_rule_before_count(0);
                    if left_rule_count > 0 {
                        offsets.push((0, left_rule_count));
                    }

                    let mut char_offset = 0usize;
                    for previous_column_index in 0..column_widths.len().saturating_sub(1) {
                        char_offset += column_widths[previous_column_index];
                        let column_index = previous_column_index + 1;
                        let rule_count = column_rule_after_count(previous_column_index)
                            .max(column_rule_before_count(column_index));
                        let separator_width = separator_width(previous_column_index, column_index);
                        if rule_count > 0 {
                            offsets.push((char_offset + separator_width / 2, rule_count));
                        }
                        char_offset += separator_width;
                    }

                    let last_column_index = column_widths.len() - 1;
                    char_offset += column_widths[last_column_index];
                    let right_rule_count = column_rule_after_count(last_column_index);
                    if right_rule_count > 0 {
                        offsets.push((char_offset, right_rule_count));
                    }
                    offsets
                };
                let table_vertical_rule_offsets_for_partial_rule =
                    |rule_text: &str, rule: &TableRuleSpan| {
                        let rule_chars = rule_text.chars().collect::<Vec<_>>();
                        let first_dash_offset = rule_chars.iter().position(|ch| *ch == '-');
                        let after_last_dash_offset = rule_chars
                            .iter()
                            .rposition(|ch| *ch == '-')
                            .map(|offset| offset + 1);
                        table_vertical_rule_offsets()
                            .into_iter()
                            .filter(|(offset, _)| {
                                let touches_rule =
                                    rule_chars.get(*offset).is_some_and(|ch| *ch == '-')
                                        || offset
                                            .checked_sub(1)
                                            .and_then(|previous| rule_chars.get(previous))
                                            .is_some_and(|ch| *ch == '-');
                                if !touches_rule {
                                    return false;
                                }
                                if rule.trim_start
                                    && first_dash_offset.is_some_and(|first| *offset <= first)
                                {
                                    return false;
                                }
                                if rule.trim_end
                                    && after_last_dash_offset.is_some_and(|end| *offset >= end)
                                {
                                    return false;
                                }
                                true
                            })
                            .collect::<Vec<_>>()
                    };
                let caption_precedes_table = match (
                    block.caption_source.as_ref().map(|source| &source.primary),
                    &block.source.primary,
                ) {
                    (Some(ProvenanceSpan::File(caption)), ProvenanceSpan::File(table))
                        if caption.path == table.path =>
                    {
                        caption.start_utf8 <= table.start_utf8
                    }
                    _ => true,
                };
                let mut caption_segment =
                    block.caption.as_ref().map(|caption| LogicalTextSegment {
                        text: caption.clone(),
                        source: block
                            .caption_source
                            .clone()
                            .unwrap_or_else(|| block.source.clone()),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    });
                if caption_precedes_table && let Some(caption) = caption_segment.take() {
                    segments.push(caption);
                }
                for physical_row in &physical_rows {
                    let row = &block.rows[physical_row.source_row_index];
                    let rendered_cells = &physical_row.cells;
                    if physical_row.first_line && row.rule_above {
                        if !segments.is_empty() {
                            segments.push(LogicalTextSegment {
                                text: "\n".to_string(),
                                source: block.source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            });
                        }
                        segments.push(LogicalTextSegment {
                            text: rule_text.clone(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: true,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: table_vertical_rule_offsets(),
                        });
                    }
                    for rule in row
                        .partial_rules_above
                        .iter()
                        .filter(|_| physical_row.first_line)
                    {
                        if !segments.is_empty() {
                            segments.push(LogicalTextSegment {
                                text: "\n".to_string(),
                                source: block.source.clone(),
                                link_target: None,
                                table_rule: false,
                                table_rule_trim_start_pt: None,
                                table_rule_trim_end_pt: None,
                                table_vertical_rule_offsets: Vec::new(),
                            });
                        }
                        let rule_text = partial_rule_text(rule);
                        let table_vertical_rule_offsets =
                            table_vertical_rule_offsets_for_partial_rule(&rule_text, rule);
                        segments.push(LogicalTextSegment {
                            text: rule_text,
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: true,
                            table_rule_trim_start_pt: partial_rule_trim_pt(
                                rule.trim_start,
                                rule.trim_start_pt_milli,
                            ),
                            table_rule_trim_end_pt: partial_rule_trim_pt(
                                rule.trim_end,
                                rule.trim_end_pt_milli,
                            ),
                            table_vertical_rule_offsets,
                        });
                    }
                    if !segments.is_empty() {
                        segments.push(LogicalTextSegment {
                            text: "\n".to_string(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                    let mut row_text = String::new();
                    let mut row_vertical_rule_offsets = Vec::new();
                    let mut column_index = 0usize;
                    let left_rule_count = column_rule_before_count(0).max(
                        rendered_cells
                            .first()
                            .map(|cell| cell.rule_before_count)
                            .unwrap_or(0),
                    );
                    if left_rule_count > 0 {
                        row_vertical_rule_offsets.push((0, left_rule_count));
                    }
                    for (cell_index, cell) in rendered_cells.iter().enumerate() {
                        column_index = cell.column_index;
                        if cell_index > 0 {
                            let separator_start = row_text.chars().count();
                            let previous_column_index = column_index.saturating_sub(1);
                            let previous_cell_rule_after = rendered_cells
                                .get(cell_index.saturating_sub(1))
                                .map(|cell| cell.rule_after_count)
                                .unwrap_or(0);
                            let rule_count = column_rule_after_count(previous_column_index)
                                .max(column_rule_before_count(column_index))
                                .max(previous_cell_rule_after)
                                .max(cell.rule_before_count);
                            let target_separator_width =
                                separator_width(previous_column_index, column_index);
                            if rule_count > 0 {
                                for _ in 0..target_separator_width {
                                    row_text.push(' ');
                                }
                            } else if let Some(separator) = block
                                .columns
                                .get(previous_column_index)
                                .and_then(|column| column.separator_after.as_deref())
                            {
                                row_text.push_str(separator);
                                for _ in separator.chars().count()..target_separator_width {
                                    row_text.push(' ');
                                }
                            } else {
                                row_text.push_str(" | ");
                                for _ in 3..target_separator_width {
                                    row_text.push(' ');
                                }
                            }
                            if rule_count > 0 {
                                row_vertical_rule_offsets.push((
                                    separator_start + target_separator_width / 2,
                                    rule_count,
                                ));
                            }
                        }
                        let column_span = cell.column_span;
                        let end_column = (column_index + column_span).min(column_widths.len());
                        let mut spanned_width = column_widths[column_index..end_column]
                            .iter()
                            .sum::<usize>();
                        spanned_width += spanned_separator_width(column_index, end_column);
                        let text_width = cell.text.chars().count();
                        let available_padding = spanned_width.saturating_sub(text_width);
                        let alignment = cell
                            .alignment
                            .or_else(|| {
                                block
                                    .columns
                                    .get(column_index)
                                    .map(|column| column.alignment)
                            })
                            .unwrap_or(TableColumnAlignment::Left);
                        let (left_padding, right_padding) = if column_span == 1
                            && matches!(alignment, TableColumnAlignment::Decimal)
                        {
                            let (left_width, _) = if let Some(dot_index) = cell.text.find('.') {
                                (
                                    cell.text[..dot_index].chars().count(),
                                    cell.text[dot_index + 1..].chars().count(),
                                )
                            } else {
                                (text_width, 0)
                            };
                            let left_padding = decimal_left_widths
                                .get(column_index)
                                .copied()
                                .unwrap_or(0)
                                .saturating_sub(left_width);
                            (
                                left_padding,
                                spanned_width.saturating_sub(left_padding + text_width),
                            )
                        } else if matches!(alignment, TableColumnAlignment::Right) {
                            (available_padding, 0)
                        } else if matches!(alignment, TableColumnAlignment::Center) {
                            (
                                available_padding / 2,
                                available_padding - available_padding / 2,
                            )
                        } else {
                            (0, available_padding)
                        };
                        for _ in 0..left_padding {
                            row_text.push(' ');
                        }
                        row_text.push_str(&cell.text);
                        let has_right_rule =
                            column_rule_after_count((column_index + column_span).saturating_sub(1))
                                .max(cell.rule_after_count)
                                > 0;
                        if cell_index + 1 < rendered_cells.len()
                            || block.width_spec.is_some()
                            || matches!(alignment, TableColumnAlignment::Decimal)
                            || has_right_rule
                        {
                            for _ in 0..right_padding {
                                row_text.push(' ');
                            }
                        }
                        column_index += column_span;
                    }
                    let right_rule_count = column_rule_after_count(column_index.saturating_sub(1))
                        .max(
                            rendered_cells
                                .last()
                                .map(|cell| cell.rule_after_count)
                                .unwrap_or(0),
                        );
                    if right_rule_count > 0 {
                        row_vertical_rule_offsets
                            .push((row_text.chars().count(), right_rule_count));
                    }
                    row_vertical_rule_offsets.sort_unstable_by_key(|(offset, _)| *offset);
                    let mut deduped_vertical_rule_offsets: Vec<(usize, u8)> = Vec::new();
                    for (offset, count) in row_vertical_rule_offsets {
                        if let Some((last_offset, last_count)) =
                            deduped_vertical_rule_offsets.last_mut()
                            && *last_offset == offset
                        {
                            *last_count = (*last_count).max(count);
                        } else {
                            deduped_vertical_rule_offsets.push((offset, count));
                        }
                    }
                    segments.push(LogicalTextSegment {
                        text: row_text,
                        source: block.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: deduped_vertical_rule_offsets,
                    });
                    if physical_row.last_line && row.rule_below {
                        segments.push(LogicalTextSegment {
                            text: "\n".to_string(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                        segments.push(LogicalTextSegment {
                            text: rule_text.clone(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: true,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: table_vertical_rule_offsets(),
                        });
                    }
                    for rule in row
                        .partial_rules_below
                        .iter()
                        .filter(|_| physical_row.last_line)
                    {
                        segments.push(LogicalTextSegment {
                            text: "\n".to_string(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                        let rule_text = partial_rule_text(rule);
                        let table_vertical_rule_offsets =
                            table_vertical_rule_offsets_for_partial_rule(&rule_text, rule);
                        segments.push(LogicalTextSegment {
                            text: rule_text,
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: true,
                            table_rule_trim_start_pt: partial_rule_trim_pt(
                                rule.trim_start,
                                rule.trim_start_pt_milli,
                            ),
                            table_rule_trim_end_pt: partial_rule_trim_pt(
                                rule.trim_end,
                                rule.trim_end_pt_milli,
                            ),
                            table_vertical_rule_offsets,
                        });
                    }
                }
                if let Some(caption) = caption_segment {
                    if !segments.is_empty() {
                        segments.push(LogicalTextSegment {
                            text: "\n".to_string(),
                            source: block.source.clone(),
                            link_target: None,
                            table_rule: false,
                            table_rule_trim_start_pt: None,
                            table_rule_trim_end_pt: None,
                            table_vertical_rule_offsets: Vec::new(),
                        });
                    }
                    segments.push(caption);
                }
                logical_items.push(LogicalItem::KeepTogetherText(LogicalTextRun {
                    segments,
                    source: block.source.clone(),
                    font: FontRequest {
                        family: FontFamilyRequest::Mono,
                        series: FontSeries::Regular,
                        shape: FontShape::Upright,
                        size_pt: table_font_size_pt,
                        role: FontRole::Mono,
                    },
                    size_pt: table_font_size_pt,
                    line_height_pt: table_line_height_pt,
                    gap_after_pt: options.block_gap_pt,
                    first_line_indent_pt: table_side_indent_pt,
                    continuation_indent_pt: table_side_indent_pt,
                    right_indent_pt: table_side_indent_pt,
                    preserve_leading_whitespace: true,
                    full_width,
                }));
            }
            IrBlock::RawFallback(block) => {
                logical_items.push(LogicalItem::Text(LogicalTextRun {
                    segments: vec![LogicalTextSegment {
                        text: block
                            .normalized_visible_text
                            .clone()
                            .unwrap_or_else(|| block.source_excerpt.clone()),
                        source: block.source.clone(),
                        link_target: None,
                        table_rule: false,
                        table_rule_trim_start_pt: None,
                        table_rule_trim_end_pt: None,
                        table_vertical_rule_offsets: Vec::new(),
                    }],
                    source: block.source.clone(),
                    font: body_font.clone(),
                    size_pt: options.body_font_size_pt,
                    line_height_pt: options.line_height_pt,
                    gap_after_pt: options.block_gap_pt,
                    first_line_indent_pt: 0.0,
                    continuation_indent_pt: 0.0,
                    right_indent_pt: 0.0,
                    preserve_leading_whitespace: false,
                    full_width: false,
                }));
            }
        }
    }

    let container_gap_pt = 4.0;
    let mut grouped_logical_items = Vec::new();
    let mut container_row = Vec::new();
    let mut container_row_width = 0.0_f32;
    for logical in logical_items {
        match logical {
            LogicalItem::Container(container) => {
                let next_width = if container_row.is_empty() {
                    container.width_pt
                } else {
                    container_row_width + container_gap_pt + container.width_pt
                };
                if !container_row.is_empty() && next_width > column_width_pt + 0.01 {
                    grouped_logical_items.push(LogicalItem::ContainerRow(std::mem::take(
                        &mut container_row,
                    )));
                    container_row_width = 0.0;
                }
                if !container_row.is_empty() {
                    container_row_width += container_gap_pt;
                }
                container_row_width += container.width_pt;
                container_row.push(container);
            }
            logical => {
                if !container_row.is_empty() {
                    grouped_logical_items.push(LogicalItem::ContainerRow(std::mem::take(
                        &mut container_row,
                    )));
                    container_row_width = 0.0;
                }
                grouped_logical_items.push(logical);
            }
        }
    }
    if !container_row.is_empty() {
        grouped_logical_items.push(LogicalItem::ContainerRow(container_row));
    }
    let logical_items = grouped_logical_items;

    let author_notes = blocks
        .iter()
        .find_map(|block| match block {
            IrBlock::TitleBlock(block) => Some(
                block
                    .author_notes
                    .iter()
                    .enumerate()
                    .map(|(index, note)| {
                        (
                            note.clone(),
                            block
                                .author_note_sources
                                .get(index)
                                .cloned()
                                .unwrap_or_else(|| block.source.clone()),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    let footnote_font_size_pt = (options.body_font_size_pt * 0.8).max(6.0);
    let footnote_line_height_pt = (options.line_height_pt * 0.86).max(footnote_font_size_pt * 1.15);
    let mut footnote_font = body_font.clone();
    footnote_font.size_pt = footnote_font_size_pt;
    let footnote_body_indent_pt = if uses_nips_2014_metrics { 16.139 } else { 14.0 };
    let footnote_text_width_pt = (column_width_pt - footnote_body_indent_pt).max(1.0);
    let mut prepared_footnotes = std::collections::BTreeMap::new();
    for footnote in &document_ir.footnotes {
        let mut text = String::new();
        for node in &footnote.content {
            match node {
                InlineNode::Text { text: value, .. } => text.push_str(value),
                InlineNode::Space { .. } => text.push(' '),
                InlineNode::LineBreak { .. } => text.push('\n'),
                InlineNode::Citation(citation) => text.push_str(&citation.display_text),
                InlineNode::Reference(reference) => text.push_str(&reference.display_text),
                InlineNode::Link(link) => text.push_str(&link.display_text),
                InlineNode::FootnoteAnchor(anchor) if anchor.draw_reference => {
                    text.push_str(&anchor.marker)
                }
                InlineNode::FootnoteAnchor(_) => {}
                InlineNode::InlineMath {
                    raw_source,
                    normalized_text,
                    ..
                } => text.push_str(normalized_text.as_deref().unwrap_or(raw_source)),
                InlineNode::RawFallback(fallback) => text.push_str(
                    fallback
                        .normalized_visible_text
                        .as_deref()
                        .unwrap_or(&fallback.source_excerpt),
                ),
            }
        }

        let mut lines = Vec::new();
        let mut current_line = String::new();
        for part in text.split('\n') {
            for word in part.split_whitespace() {
                let candidate = if current_line.is_empty() {
                    word.to_string()
                } else {
                    format!("{current_line} {word}")
                };
                if text_advance_pt(&candidate, &footnote_font, footnote_font_size_pt)
                    <= footnote_text_width_pt + 0.01
                {
                    current_line = candidate;
                    continue;
                }
                if !current_line.is_empty() {
                    lines.push(std::mem::take(&mut current_line));
                }
                if text_advance_pt(word, &footnote_font, footnote_font_size_pt)
                    <= footnote_text_width_pt + 0.01
                {
                    current_line.push_str(word);
                    continue;
                }
                for ch in word.chars() {
                    let mut candidate = current_line.clone();
                    candidate.push(ch);
                    if !current_line.is_empty()
                        && text_advance_pt(&candidate, &footnote_font, footnote_font_size_pt)
                            > footnote_text_width_pt + 0.01
                    {
                        lines.push(std::mem::take(&mut current_line));
                    }
                    current_line.push(ch);
                }
            }
            if !current_line.is_empty() {
                lines.push(std::mem::take(&mut current_line));
            }
        }
        if lines.is_empty() {
            lines.push(current_line);
        }
        let height_pt = lines.len() as f32 * footnote_line_height_pt + 2.0;
        prepared_footnotes.insert(
            footnote.note_id,
            PreparedFootnote {
                note_id: footnote.note_id,
                marker: footnote.marker.clone(),
                lines,
                source: footnote.source.clone(),
                height_pt,
            },
        );
    }
    let mut pages = std::mem::take(&mut state.pages);
    let pending_labels = &mut state.pending_labels;
    let page_content_occurrences = &mut state.occurrences;
    let mut finish_page = |pages: &mut Vec<PageDisplayList>, mut pending: PendingPage| {
        if !pending.is_included_pdf && uses_nips_2014_metrics && pages.is_empty() {
            let note_font_size_pt = 8.9664;
            let note_line_height_pt = 10.9589;
            let note_text_x = 124.139;
            let note_marker_x = 118.8;
            let mut note_font = body_font.clone();
            note_font.size_pt = note_font_size_pt;
            for (index, (note, source)) in author_notes.iter().enumerate() {
                let marker = match index {
                    0 => "*".to_string(),
                    1 => "†".to_string(),
                    2 => "‡".to_string(),
                    _ => format!("{}", index + 1),
                };
                let y = 698.78 + index as f32 * note_line_height_pt;
                if let ProvenanceSpan::File(span) = &source.primary
                    && !pending.source_spans.contains(span)
                {
                    pending.source_spans.push(span.clone());
                }
                for (text, x) in [(marker, note_marker_x), (note.clone(), note_text_x)] {
                    let advance = text_advance_pt(&text, &note_font, note_font_size_pt);
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str(&format!(
                        "author-note:{index}:{x:.3}:{y:.3}:{advance:.3}:{text}"
                    ));
                    pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                        origin: Point { x, y },
                        font: note_font.clone(),
                        size_pt: note_font_size_pt,
                        text: text.clone(),
                        approximate_advance_pt: advance,
                        resolved_font: None,
                        glyphs: None,
                        clusters: approximate_text_clusters(&text),
                        source: source.clone(),
                    }));
                }
            }
        }
        for (column_index, note_ids) in pending.footnote_ids_by_column.iter().enumerate() {
            if note_ids.is_empty() {
                continue;
            }
            let column_left_pt =
                options.margin_left_pt + column_index as f32 * (column_width_pt + column_gap_pt);
            let nips_first_page_after_author_notes =
                uses_nips_2014_metrics && pages.is_empty() && !author_notes.is_empty();
            let mut baseline_y = if nips_first_page_after_author_notes {
                698.78 + author_notes.len() as f32 * 10.9589
            } else {
                let reserved_height = pending
                    .footnote_reserved_height_by_column
                    .get(column_index)
                    .copied()
                    .unwrap_or(0.0);
                let top = options.page_height_pt - options.margin_bottom_pt - reserved_height;
                let first_baseline_y = top + 6.0 + footnote_font_size_pt;
                let rule = Rect {
                    x: column_left_pt,
                    y: if text_block_is_exact {
                        // The last line of the text can be at the top of the
                        // notes. \footnoterule is 3pt above their first line,
                        // which has the height of \footnotesep.
                        first_baseline_y - footnote_font_size_pt * 0.83 - 3.0
                    } else {
                        top
                    },
                    width: column_width_pt * 0.4,
                    height: 0.4,
                };
                pending.hash_input.push('\u{1f}');
                pending.hash_input.push_str(&format!(
                    "footnote-rule:{column_index}:{:.3}:{:.3}:{:.3}:{:.3}",
                    rule.x, rule.y, rule.width, rule.height
                ));
                pending.ops.push(DrawOp::Rule(rule));
                first_baseline_y
            };
            for note_id in note_ids {
                let Some(footnote) = prepared_footnotes.get(note_id) else {
                    continue;
                };
                if let ProvenanceSpan::File(span) = &footnote.source.primary
                    && !pending.source_spans.contains(span)
                {
                    pending.source_spans.push(span.clone());
                }
                let marker_x = if nips_first_page_after_author_notes {
                    118.8
                } else {
                    column_left_pt
                };
                let body_x = if nips_first_page_after_author_notes {
                    124.139
                } else {
                    column_left_pt + footnote_body_indent_pt
                };
                for (line_index, line) in footnote.lines.iter().enumerate() {
                    if line_index == 0 {
                        let marker_advance = text_advance_pt(
                            &footnote.marker,
                            &footnote_font,
                            footnote_font_size_pt,
                        );
                        pending.hash_input.push('\u{1f}');
                        pending.hash_input.push_str(&format!(
                            "footnote-marker:{}:{marker_x:.3}:{baseline_y:.3}:{marker_advance:.3}:{}",
                            footnote.note_id, footnote.marker
                        ));
                        pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                            origin: Point {
                                x: marker_x,
                                y: baseline_y - footnote_font_size_pt * 0.25,
                            },
                            font: footnote_font.clone(),
                            size_pt: footnote_font_size_pt,
                            text: footnote.marker.clone(),
                            approximate_advance_pt: marker_advance,
                            resolved_font: None,
                            glyphs: None,
                            clusters: approximate_text_clusters(&footnote.marker),
                            source: footnote.source.clone(),
                        }));
                    }
                    let advance = text_advance_pt(line, &footnote_font, footnote_font_size_pt);
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str(&format!(
                        "footnote-text:{}:{line_index}:{body_x:.3}:{baseline_y:.3}:{advance:.3}:{line}",
                        footnote.note_id
                    ));
                    pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                        origin: Point {
                            x: body_x,
                            y: baseline_y,
                        },
                        font: footnote_font.clone(),
                        size_pt: footnote_font_size_pt,
                        text: line.clone(),
                        approximate_advance_pt: advance,
                        resolved_font: None,
                        glyphs: None,
                        clusters: approximate_text_clusters(line),
                        source: footnote.source.clone(),
                    }));
                    baseline_y += footnote_line_height_pt;
                }
                baseline_y += 2.0;
            }
        }
        if options.show_page_numbers && !pending.is_included_pdf {
            let page_number = pages.len() + 1;
            let text = page_number.to_string();
            let mut font = body_font.clone();
            font.size_pt = options.page_number_font_size_pt;
            let advance = text_advance_pt(&text, &font, options.page_number_font_size_pt);
            let x = options.margin_left_pt + (page_content_width_pt - advance) / 2.0;
            let y = (options.page_height_pt - options.margin_bottom_pt
                + options.page_number_offset_pt)
                .min(options.page_height_pt - options.page_number_font_size_pt);
            let source = SourceProvenance::generated(
                format!("page-number:{page_number}"),
                format!("generated page number {page_number}"),
            );
            pending.hash_input.push('\u{1f}');
            pending
                .hash_input
                .push_str(&format!("page-number:{page_number}:{x:.3}:{y:.3}"));
            pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                origin: Point { x, y },
                font,
                size_pt: options.page_number_font_size_pt,
                text,
                approximate_advance_pt: advance,
                resolved_font: None,
                glyphs: None,
                clusters: None,
                source,
            }));
        }
        for op in &mut pending.ops {
            let DrawOp::TextRun(run) = op else {
                continue;
            };
            let Some(face) = tex_fonts::face_for_request(&run.font, run.size_pt) else {
                continue;
            };
            let Some(shaped) = tex_fonts::shape_text(face, &run.text, run.size_pt) else {
                continue;
            };
            pending.hash_input.push('\u{1f}');
            pending
                .hash_input
                .push_str("positioned-glyphs:type1-char-code-v1");
            pending.hash_input.push(':');
            pending
                .hash_input
                .push_str(shaped.resolved_font.face_id.as_str());
            pending.hash_input.push(':');
            pending
                .hash_input
                .push_str(&shaped.resolved_font.postscript_name);
            pending.hash_input.push(':');
            pending
                .hash_input
                .push_str(&shaped.resolved_font.content_hash);
            for glyph in &shaped.glyphs {
                pending.hash_input.push(':');
                pending.hash_input.push_str(&format!(
                    "{}:{:.5}:{:.5}:{:.5}",
                    glyph.glyph_id, glyph.offset.x, glyph.offset.y, glyph.advance_pt
                ));
            }
            run.approximate_advance_pt = shaped.advance_pt;
            run.resolved_font = Some(shaped.resolved_font);
            run.glyphs = Some(shaped.glyphs);
            run.clusters = Some(shaped.clusters);
        }
        let content_hash = blake3::hash(pending.hash_input.as_bytes())
            .to_hex()
            .to_string();
        let occurrence = page_content_occurrences
            .entry(content_hash.clone())
            .or_default();
        let page_id = blake3::hash(
            format!("display-list:{content_hash}:{width_pt}:{height_pt}:{occurrence}").as_bytes(),
        )
        .to_hex()
        .to_string();
        *occurrence += 1;
        pages.push(PageDisplayList {
            page_id,
            width_pt,
            height_pt,
            ops: pending.ops,
            source_spans: pending.source_spans,
            content_hash,
        });
    };
    let new_pending_page = || PendingPage {
        is_included_pdf: false,
        ops: Vec::new(),
        source_spans: Vec::new(),
        text: String::new(),
        hash_input: page_hash_seed.clone(),
        footnote_ids_by_column: vec![Vec::new(); column_count],
        footnote_reserved_height_by_column: vec![0.0; column_count],
    };
    let page_content_bottom_pt = |page_index: usize, pending: &PendingPage, column_index: usize| {
        let reserved_height = pending
            .footnote_reserved_height_by_column
            .get(column_index)
            .copied()
            .unwrap_or(0.0);
        if uses_nips_2014_metrics && page_index == 0 && !author_notes.is_empty() {
            680.952 - reserved_height
        } else {
            options.page_height_pt - options.margin_bottom_pt - reserved_height
        }
    };
    let parse_graphic_dimension_pt =
        |raw_value: &str, allow_zero: bool, full_width: bool| -> Option<f32> {
            let accepts_dimension = |dimension: f32| {
                dimension.is_finite() && (dimension > 0.0 || (allow_zero && dimension >= 0.0))
            };
            let normalized = raw_value
                .trim()
                .trim_matches(|ch| ch == '{' || ch == '}')
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>();
            if normalized.is_empty() {
                return None;
            }

            let line_width_pt = if full_width {
                page_content_width_pt
            } else {
                column_width_pt
            };
            let reference_dimensions = [
                ("\\hsize", line_width_pt),
                ("\\linewidth", line_width_pt),
                ("\\textwidth", page_lengths.text_width_pt),
                ("\\columnwidth", line_width_pt),
                ("\\paperwidth", page_lengths.paper_width_pt),
                ("\\pagewidth", page_lengths.paper_width_pt),
                ("\\vsize", page_lengths.text_height_pt),
                ("\\textheight", page_lengths.text_height_pt),
                ("\\paperheight", page_lengths.paper_height_pt),
                ("\\pageheight", page_lengths.paper_height_pt),
                ("\\fboxsep", 3.0),
            ];
            let unit_dimensions = [
                ("truept", 1.0),
                ("bp", 1.0),
                ("pt", 1.0),
                ("in", 72.0),
                ("cm", 72.0 / 2.54),
                ("mm", 72.0 / 25.4),
                ("pc", 12.0),
                ("em", options.body_font_size_pt),
                ("ex", options.body_font_size_pt * 0.5),
            ];
            let parse_dimension_atom = |atom: &str| -> Option<f32> {
                let atom = atom.trim();
                if atom.is_empty() {
                    return None;
                }

                for (name, reference_pt) in reference_dimensions {
                    if atom == name {
                        return Some(reference_pt);
                    }
                    if let Some(prefix) = atom.strip_suffix(name) {
                        let factor = prefix.strip_suffix('*').unwrap_or(prefix);
                        let factor = if factor.is_empty() {
                            Some(1.0)
                        } else {
                            factor.parse::<f32>().ok()
                        }?;
                        let dimension = reference_pt * factor;
                        if accepts_dimension(dimension) {
                            return Some(dimension);
                        }
                    }
                }

                for (unit, multiplier) in unit_dimensions {
                    if let Some(number) = atom.strip_suffix(unit) {
                        let dimension = number.parse::<f32>().ok()? * multiplier;
                        if accepts_dimension(dimension) {
                            return Some(dimension);
                        }
                    }
                }

                let dimension = atom.parse::<f32>().ok()?;
                accepts_dimension(dimension).then_some(dimension)
            };
            let parse_dimension_expression = |expression: &str| -> Option<f32> {
                let mut expression = expression;
                let is_dimexpr = if let Some(inner) = expression.strip_prefix("\\dimexpr") {
                    expression = inner.strip_suffix("\\relax").unwrap_or(inner);
                    true
                } else {
                    false
                };
                let mut total = 0.0;
                let mut sign = 1.0;
                let mut term_start = 0usize;
                let mut saw_operator = false;
                for (index, ch) in expression.char_indices() {
                    if ch != '+' && ch != '-' {
                        continue;
                    }
                    if index == term_start {
                        sign = if ch == '-' { -1.0 } else { 1.0 };
                        term_start = index + ch.len_utf8();
                        continue;
                    }
                    total += sign * parse_dimension_atom(&expression[term_start..index])?;
                    saw_operator = true;
                    sign = if ch == '-' { -1.0 } else { 1.0 };
                    term_start = index + ch.len_utf8();
                }
                if term_start >= expression.len() {
                    return None;
                }
                total += sign * parse_dimension_atom(&expression[term_start..])?;
                ((is_dimexpr || saw_operator) && accepts_dimension(total)).then_some(total)
            };

            parse_dimension_atom(&normalized).or_else(|| parse_dimension_expression(&normalized))
        };
    let parse_graphic_quad_pt = |raw_value: &str, full_width: bool| -> Option<[f32; 4]> {
        let normalized = raw_value
            .trim()
            .trim_matches(|ch| ch == '{' || ch == '}')
            .replace(',', " ");
        let parts = normalized.split_whitespace().collect::<Vec<_>>();
        if parts.len() != 4 {
            return None;
        }

        Some([
            parse_graphic_dimension_pt(parts[0], true, full_width)?,
            parse_graphic_dimension_pt(parts[1], true, full_width)?,
            parse_graphic_dimension_pt(parts[2], true, full_width)?,
            parse_graphic_dimension_pt(parts[3], true, full_width)?,
        ])
    };
    let mut pending = new_pending_page();
    let has_title_block = blocks
        .iter()
        .any(|block| matches!(block, IrBlock::TitleBlock(_)));
    if has_title_block {
        for rule in &options.first_page_rules {
            pending.hash_input.push('\u{1f}');
            pending.hash_input.push_str(&format!(
                "front-matter-rule:{:.3}:{:.3}:{:.3}:{:.3}",
                rule.x, rule.y, rule.width, rule.height
            ));
            pending.ops.push(DrawOp::Rule(rule.clone()));
        }
    }
    let mut pending_image_row: Option<PendingImageRow> = None;
    let mut column_index = 0usize;
    let first_page_top_pt = if has_title_block {
        options.front_matter_top_pt.unwrap_or(options.margin_top_pt)
    } else {
        options.margin_top_pt
    };
    let mut y = first_page_top_pt;
    let mut column_start_ys = vec![first_page_top_pt; column_count];
    let record_source_spans = |source: &SourceProvenance, source_spans: &mut Vec<SourceSpan>| {
        if let ProvenanceSpan::File(span) = &source.primary {
            if !source_spans.contains(span) {
                source_spans.push(span.clone());
            }
        }
        for related in &source.related {
            if let ProvenanceSpan::File(span) = &related.span {
                if !source_spans.contains(span) {
                    source_spans.push(span.clone());
                }
            }
        }
        for frame in &source.expansion_stack {
            if let ProvenanceSpan::File(span) = &frame.call_span {
                if !source_spans.contains(span) {
                    source_spans.push(span.clone());
                }
            }
            if let Some(ProvenanceSpan::File(span)) = &frame.definition_span {
                if !source_spans.contains(span) {
                    source_spans.push(span.clone());
                }
            }
        }
    };
    let mut emit_due_destinations =
        |current_source: &SourceProvenance, point: Point, pending: &mut PendingPage| {
            let ProvenanceSpan::File(current_span) = &current_source.primary else {
                return;
            };
            let mut index = 0usize;
            while index < pending_labels.len() {
                let should_emit = match &pending_labels[index].source.primary {
                    ProvenanceSpan::File(label_span) => {
                        label_span.path == current_span.path
                            && label_span.start_utf8 <= current_span.start_utf8
                    }
                    ProvenanceSpan::Generated(_) => false,
                };
                if should_emit {
                    let label = pending_labels.remove(index);
                    record_source_spans(&label.source, &mut pending.source_spans);
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("dest:");
                    pending.hash_input.push_str(&label.key);
                    pending.ops.push(DrawOp::NamedDestination(Destination {
                        name: label.key,
                        point,
                        source: label.source,
                    }));
                } else {
                    index += 1;
                }
            }
        };
    let additional_footnote_reservation_pt =
        |page_index: usize, pending: &PendingPage, column_index: usize, note_ids: &[FootnoteId]| {
            if uses_nips_2014_metrics && page_index == 0 && !author_notes.is_empty() {
                return 0.0;
            }
            let Some(existing_ids) = pending.footnote_ids_by_column.get(column_index) else {
                return 0.0;
            };
            let mut additional_height = 0.0;
            let mut has_new_note = false;
            for note_id in note_ids {
                if existing_ids.contains(note_id) {
                    continue;
                }
                if let Some(footnote) = prepared_footnotes.get(note_id) {
                    additional_height += footnote.height_pt;
                    has_new_note = true;
                }
            }
            if has_new_note && existing_ids.is_empty() {
                additional_height += 6.0;
            }
            additional_height
        };
    struct DeferredTopContainerRow {
        containers: Vec<LogicalContainer>,
        enqueued_page_index: usize,
    }

    let mut deferred_top_container_rows = Vec::<DeferredTopContainerRow>::new();
    let mut deferred_top_float_columns = Vec::<(String, usize)>::new();

    macro_rules! place_container_row {
        ($containers:expr) => {{
            let containers = $containers;
            let row_full_width = containers.iter().any(|container| container.full_width);
            let row_requires_top_placement = containers
                .iter()
                .any(|container| container.requires_top_placement);
            let row_reserves_column_top = row_requires_top_placement
                || containers
                    .iter()
                    .any(|container| container.deferred_top_float);
            if row_full_width {
                column_index = 0;
            }
            let row_started_at_column_top = (y - column_start_ys[column_index]).abs() <= 0.01;
            let row_height_pt = containers
                .iter()
                .map(|container| container.height_pt)
                .fold(options.line_height_pt, f32::max);
            let mut container_x = options.margin_left_pt
                + if row_full_width {
                    0.0
                } else {
                    column_index as f32 * (column_width_pt + column_gap_pt)
                };
            for container in containers {
                let alignment_offset_y = match container.alignment {
                    Some(LayoutAlignment::Top | LayoutAlignment::Stretch) => 0.0,
                    Some(LayoutAlignment::Bottom) => row_height_pt - container.height_pt,
                    Some(LayoutAlignment::Center) | None => {
                        (row_height_pt - container.height_pt) / 2.0
                    }
                };
                let container_y = y + alignment_offset_y;
                emit_due_destinations(
                    &container.source,
                    Point {
                        x: container_x,
                        y: container_y,
                    },
                    &mut pending,
                );
                if !pending.text.is_empty() {
                    pending.text.push('\n');
                }
                pending.text.push_str("[layout container]");
                pending.hash_input.push('\u{1f}');
                pending.hash_input.push_str(&format!(
                    "layout-container:{}:{:.3}:{:.3}:{:.3}:{:.3}:{}",
                    container.name,
                    container_x,
                    container_y,
                    container.width_pt,
                    container.height_pt,
                    container.content_hash
                ));
                record_source_spans(&container.source, &mut pending.source_spans);
                for span in container.source_spans {
                    if !pending.source_spans.contains(&span) {
                        pending.source_spans.push(span);
                    }
                }
                for mut op in container.ops {
                    op.translate(container_x, container_y);
                    let source_and_point = match &op {
                        DrawOp::TextRun(run) => Some((&run.source, run.origin)),
                        DrawOp::Image(image) => Some((
                            &image.source,
                            Point {
                                x: image.rect.x,
                                y: image.rect.y,
                            },
                        )),
                        DrawOp::LinkAnnotation(link) => Some((
                            &link.source,
                            Point {
                                x: link.rect.x,
                                y: link.rect.y,
                            },
                        )),
                        DrawOp::Save
                        | DrawOp::Restore
                        | DrawOp::ClipRect(_)
                        | DrawOp::Rule(_)
                        | DrawOp::NamedDestination(_) => None,
                    };
                    if let Some((source, point)) = source_and_point {
                        emit_due_destinations(source, point, &mut pending);
                    }
                    pending.ops.push(op);
                }
                container_x += container.width_pt + container_gap_pt;
            }
            y += row_height_pt + options.block_gap_pt;
            if row_full_width {
                column_start_ys.fill(y);
                deferred_top_float_columns.clear();
            } else if row_reserves_column_top && row_started_at_column_top {
                column_start_ys[column_index] = y;
            }
        }};
    }

    macro_rules! place_deferred_top_container_rows {
        () => {{
            loop {
                let Some(deferred) = deferred_top_container_rows.first() else {
                    break;
                };
                let containers = &deferred.containers;
                let row_full_width = containers.iter().any(|container| container.full_width);
                let row_requires_top_placement = containers
                    .iter()
                    .any(|container| container.requires_top_placement);
                if row_requires_top_placement && !row_full_width && column_count > 1 {
                    let float_name = containers
                        .first()
                        .map(|container| container.name.as_str())
                        .filter(|name| matches!(*name, "figure" | "table"));
                    let assigned_column = float_name.and_then(|name| {
                        deferred_top_float_columns
                            .iter()
                            .find_map(|(assigned_name, column)| {
                                (assigned_name == name).then_some(*column)
                            })
                    });
                    column_index = assigned_column.unwrap_or_else(|| {
                        column_start_ys
                            .iter()
                            .enumerate()
                            .min_by(|left, right| left.1.total_cmp(right.1))
                            .map(|(index, _)| index)
                            .unwrap_or(0)
                    });
                    if assigned_column.is_none()
                        && let Some(name) = float_name
                    {
                        deferred_top_float_columns.push((name.to_string(), column_index));
                    }
                    y = column_start_ys[column_index];
                } else if row_full_width {
                    let first_column_start_y = column_start_ys[0];
                    if column_start_ys
                        .iter()
                        .any(|start_y| (*start_y - first_column_start_y).abs() > 0.01)
                        && !pending.ops.is_empty()
                    {
                        break;
                    }
                    column_index = 0;
                    y = first_column_start_y;
                }
                let row_height_pt = containers
                    .iter()
                    .map(|container| container.height_pt)
                    .fold(options.line_height_pt, f32::max);
                if y + row_height_pt > page_content_bottom_pt(pages.len(), &pending, column_index)
                    && !pending.ops.is_empty()
                {
                    break;
                }
                let deferred = deferred_top_container_rows.remove(0);
                place_container_row!(deferred.containers);
            }
        }};
    }

    macro_rules! place_deferred_top_container_rows_in_current_column {
        () => {{
            loop {
                let Some(position) = deferred_top_container_rows.iter().position(|deferred| {
                    let float_name = deferred
                        .containers
                        .first()
                        .map(|container| container.name.as_str())
                        .filter(|name| matches!(*name, "figure" | "table"));
                    let assigned_column = float_name.and_then(|name| {
                        deferred_top_float_columns.iter().find_map(
                            |(assigned_name, assigned_column)| {
                                (assigned_name == name).then_some(*assigned_column)
                            },
                        )
                    });
                    let fills_complementary_column = match assigned_column {
                        Some(assigned_column) => assigned_column == column_index,
                        None => float_name.is_some() && !deferred_top_float_columns.is_empty(),
                    };

                    (deferred.enqueued_page_index < pages.len() || fills_complementary_column)
                        && !deferred
                            .containers
                            .iter()
                            .any(|container| container.full_width)
                }) else {
                    break;
                };
                let containers = &deferred_top_container_rows[position].containers;
                let row_height_pt = containers
                    .iter()
                    .map(|container| container.height_pt)
                    .fold(options.line_height_pt, f32::max);
                y = column_start_ys[column_index];
                if y + row_height_pt > page_content_bottom_pt(pages.len(), &pending, column_index) {
                    break;
                }
                if let Some(float_name) = containers
                    .first()
                    .map(|container| container.name.as_str())
                    .filter(|name| matches!(*name, "figure" | "table"))
                {
                    if let Some((_, assigned_column)) = deferred_top_float_columns
                        .iter_mut()
                        .find(|(assigned_name, _)| assigned_name == float_name)
                    {
                        *assigned_column = column_index;
                    } else {
                        deferred_top_float_columns.push((float_name.to_string(), column_index));
                    }
                }
                let deferred = deferred_top_container_rows.remove(position);
                place_container_row!(deferred.containers);
            }
            y = column_start_ys[column_index];
        }};
    }

    macro_rules! start_next_page {
        () => {{
            finish_page(&mut pages, pending);
            pending = new_pending_page();
            column_index = 0;
            column_start_ys.fill(options.margin_top_pt);
            deferred_top_float_columns.clear();
            y = column_start_ys[0];
            place_deferred_top_container_rows!();
            column_index = 0;
            y = column_start_ys[0];
        }};
    }

    for logical in logical_items {
        let (logical, keep_together) = match logical {
            LogicalItem::KeepTogetherText(logical) => (LogicalItem::Text(logical), true),
            logical => (logical, false),
        };
        match logical {
            LogicalItem::VerticalGap(gap_pt) => {
                if let Some(row) = pending_image_row.take() {
                    y = row.y + row.height_pt + row.gap_after_pt;
                }
                if y > column_start_ys[column_index] + 0.01 {
                    y += gap_pt.max(0.0);
                }
            }
            LogicalItem::DisplayMath(logical) => {
                if let Some(row) = pending_image_row.take() {
                    y = row.y + row.height_pt + row.gap_after_pt;
                }
                let mut layout = logical
                    .structure
                    .as_ref()
                    .map(|structure| {
                        layout_math_node(structure, logical.size_pt, &logical.source, &logical.font)
                    })
                    .unwrap_or_else(|| {
                        let advance =
                            text_advance_pt(&logical.fallback_text, &logical.font, logical.size_pt);
                        MathLayoutBox {
                            width_pt: advance,
                            ascent_pt: logical.size_pt * 0.75,
                            descent_pt: logical.size_pt * 0.2,
                            ops: vec![DrawOp::TextRun(PositionedTextRun {
                                origin: Point { x: 0.0, y: 0.0 },
                                text: logical.fallback_text.clone(),
                                font: logical.font.clone(),
                                size_pt: logical.size_pt,
                                approximate_advance_pt: advance,
                                resolved_font: None,
                                glyphs: None,
                                clusters: approximate_text_clusters(&logical.fallback_text),
                                source: logical.source.clone(),
                            })],
                        }
                    });
                let required_height_pt = logical.gap_before_pt
                    + layout.ascent_pt
                    + layout.descent_pt
                    + logical.gap_after_pt;
                let formula_overflows = if text_block_is_exact {
                    const MAX_DEPTH_PT: f32 = 5.0;
                    y + logical.gap_before_pt
                        + layout.ascent_pt
                        + (layout.descent_pt - MAX_DEPTH_PT).max(0.0)
                        > page_content_bottom_pt(pages.len(), &pending, column_index) + 0.05
                } else {
                    y + required_height_pt
                        > page_content_bottom_pt(pages.len(), &pending, column_index)
                };
                if formula_overflows && !pending.ops.is_empty() {
                    if column_index + 1 < column_count {
                        column_index += 1;
                        place_deferred_top_container_rows_in_current_column!();
                    } else {
                        start_next_page!();
                    }
                }
                let column_left_pt = options.margin_left_pt
                    + column_index as f32 * (column_width_pt + column_gap_pt);
                let formula_x =
                    column_left_pt + ((column_width_pt - layout.width_pt) / 2.0).max(0.0);
                let formula_baseline_y = y + logical.gap_before_pt + layout.ascent_pt;
                emit_due_destinations(
                    &logical.source,
                    Point {
                        x: formula_x,
                        y: formula_baseline_y,
                    },
                    &mut pending,
                );
                record_source_spans(&logical.source, &mut pending.source_spans);
                if !pending.text.is_empty() {
                    pending.text.push('\n');
                }
                pending.text.push_str(&logical.fallback_text);
                pending.hash_input.push_str(&format!(
                    "\u{1e}display_math:{formula_x:.3}:{formula_baseline_y:.3}:{:.3}:{:.3}\u{1f}{}",
                    layout.width_pt, required_height_pt, logical.fallback_text
                ));
                for op in &mut layout.ops {
                    op.translate(formula_x, formula_baseline_y);
                    pending.hash_input.push_str(&format!("\u{1f}{op:?}"));
                }
                pending.ops.extend(layout.ops);
                y += required_height_pt;
            }
            LogicalItem::Text(logical) => {
                let full_width = logical.full_width;
                if let Some(row) = pending_image_row.take() {
                    y = row.y + row.height_pt + row.gap_after_pt;
                }
                if full_width && column_index > 0 {
                    if !pending.ops.is_empty() {
                        start_next_page!();
                    } else {
                        column_index = 0;
                        column_start_ys.fill(options.margin_top_pt);
                        deferred_top_float_columns.clear();
                        y = column_start_ys[0];
                        place_deferred_top_container_rows!();
                        column_index = 0;
                        y = column_start_ys[0];
                    }
                }
                let mut wrapped_lines = Vec::new();
                let mut current_line = Vec::new();
                let mut current_len = 0usize;
                let average_glyph_width_pt =
                    text_advance_pt("n", &logical.font, logical.size_pt).max(0.1);
                let text_area_width_pt = if full_width {
                    page_content_width_pt
                } else {
                    column_width_pt
                };
                let available_width_pt_for_line = |line_index: usize| {
                    let left_indent_pt = if line_index == 0 {
                        logical.first_line_indent_pt
                    } else {
                        logical.continuation_indent_pt
                    };
                    (text_area_width_pt - left_indent_pt - logical.right_indent_pt)
                        .max(average_glyph_width_pt)
                };
                let max_chars_per_line = options.max_chars_per_line.max(1);
                let push_segment_text =
                    |mut text: &str,
                     source: &SourceProvenance,
                     link_target: Option<&str>,
                     table_rule: bool,
                     table_rule_trim_start_pt: Option<f32>,
                     table_rule_trim_end_pt: Option<f32>,
                     table_vertical_rule_offsets: &[(usize, u8)],
                     current_line: &mut Vec<LogicalTextSegment>,
                     current_len: &mut usize,
                     wrapped_lines: &mut Vec<Vec<LogicalTextSegment>>| {
                        let mut consumed_chars = 0usize;
                        while !text.is_empty() {
                            if *current_len == 0 && !logical.preserve_leading_whitespace {
                                let trimmed = text.trim_start_matches(char::is_whitespace);
                                consumed_chars +=
                                    text[..text.len() - trimmed.len()].chars().count();
                                text = trimmed;
                                if text.is_empty() {
                                    break;
                                }
                            }
                            if *current_len >= max_chars_per_line && !current_line.is_empty() {
                                wrapped_lines.push(std::mem::take(current_line));
                                *current_len = 0;
                                continue;
                            }
                            let current_width_pt = current_line
                                .iter()
                                .map(|segment| {
                                    text_advance_for_segment(
                                        &segment.text,
                                        &logical.font,
                                        logical.size_pt,
                                    )
                                })
                                .sum::<f32>();
                            let available_width_pt =
                                available_width_pt_for_line(wrapped_lines.len());
                            let remaining_width_pt =
                                (available_width_pt - current_width_pt).max(0.0);
                            let remaining_line_chars =
                                max_chars_per_line.saturating_sub(*current_len);
                            let text_char_count = text.chars().count();
                            let width_fitting_chars = text
                                .char_indices()
                                .scan(0.0, |width, (index, ch)| {
                                    let next_width = *width
                                        + text_advance_for_segment(
                                            &text[index..index + ch.len_utf8()],
                                            &logical.font,
                                            logical.size_pt,
                                        );
                                    (next_width <= remaining_width_pt + 0.01).then(|| {
                                        *width = next_width;
                                        1usize
                                    })
                                })
                                .sum::<usize>();
                            if width_fitting_chars == 0 && !current_line.is_empty() {
                                wrapped_lines.push(std::mem::take(current_line));
                                *current_len = 0;
                                continue;
                            }
                            let mut take_chars = remaining_line_chars
                                .max(1)
                                .min(width_fitting_chars.max(1))
                                .min(text_char_count);
                            let mut wrap_after_chunk = false;
                            let can_wrap_at_words = !logical.preserve_leading_whitespace
                                && !table_rule
                                && table_vertical_rule_offsets.is_empty();
                            if can_wrap_at_words && take_chars > 0 && text_char_count > take_chars {
                                let first_word_chars =
                                    text.chars().take_while(|ch| !ch.is_whitespace()).count();
                                let line_ends_with_whitespace = current_line
                                    .last()
                                    .and_then(|segment| segment.text.chars().last())
                                    .is_some_and(char::is_whitespace);
                                if *current_len > 0
                                    && line_ends_with_whitespace
                                    && first_word_chars > take_chars
                                    && first_word_chars <= max_chars_per_line
                                    && text_advance_for_segment(
                                        &text[..text
                                            .char_indices()
                                            .nth(first_word_chars)
                                            .map(|(index, _)| index)
                                            .unwrap_or(text.len())],
                                        &logical.font,
                                        logical.size_pt,
                                    ) <= available_width_pt
                                {
                                    wrapped_lines.push(std::mem::take(current_line));
                                    *current_len = 0;
                                    continue;
                                }
                                if let Some(word_end) = text
                                    .chars()
                                    .take(take_chars)
                                    .enumerate()
                                    .filter_map(|(index, ch)| {
                                        (index > 0 && ch.is_whitespace()).then_some(index)
                                    })
                                    .last()
                                {
                                    take_chars = word_end + 1;
                                    wrap_after_chunk = true;
                                }
                            }
                            let split_byte = if take_chars == text.chars().count() {
                                text.len()
                            } else {
                                text.char_indices()
                                    .nth(take_chars)
                                    .map(|(index, _)| index)
                                    .unwrap_or(text.len())
                            };
                            let chunk = &text[..split_byte];
                            if !chunk.is_empty() {
                                let chunk_start_chars = consumed_chars;
                                let chunk_end_chars = chunk_start_chars + take_chars;
                                let is_final_chunk = split_byte == text.len();
                                let table_vertical_rule_offsets = table_vertical_rule_offsets
                                    .iter()
                                    .filter_map(|(offset, count)| {
                                        if *offset >= chunk_start_chars
                                            && (*offset < chunk_end_chars
                                                || (is_final_chunk && *offset == chunk_end_chars))
                                        {
                                            Some((*offset - chunk_start_chars, *count))
                                        } else {
                                            None
                                        }
                                    })
                                    .collect::<Vec<_>>();
                                current_line.push(LogicalTextSegment {
                                    text: chunk.to_string(),
                                    source: source.clone(),
                                    link_target: link_target.map(ToOwned::to_owned),
                                    table_rule,
                                    table_rule_trim_start_pt,
                                    table_rule_trim_end_pt,
                                    table_vertical_rule_offsets,
                                });
                                *current_len += take_chars;
                            }
                            consumed_chars += take_chars;
                            text = &text[split_byte..];
                            let current_width_pt = current_line
                                .iter()
                                .map(|segment| {
                                    text_advance_for_segment(
                                        &segment.text,
                                        &logical.font,
                                        logical.size_pt,
                                    )
                                })
                                .sum::<f32>();
                            if wrap_after_chunk
                                || (!text.is_empty()
                                    && (*current_len >= max_chars_per_line
                                        || current_width_pt >= available_width_pt - 0.01))
                            {
                                wrapped_lines.push(std::mem::take(current_line));
                                *current_len = 0;
                            }
                        }
                    };

                for segment in &logical.segments {
                    if segment.text.is_empty()
                        && segment
                            .link_target
                            .as_deref()
                            .is_some_and(|target| target.starts_with("latexd-footnote:"))
                    {
                        current_line.push(segment.clone());
                        continue;
                    }
                    let mut remaining = segment.text.as_str();
                    let mut remaining_start_chars = 0usize;
                    while !remaining.is_empty() {
                        if let Some(newline_index) = remaining.find('\n') {
                            let before_newline = &remaining[..newline_index];
                            let before_newline_chars = before_newline.chars().count();
                            let table_vertical_rule_offsets = segment
                                .table_vertical_rule_offsets
                                .iter()
                                .filter_map(|(offset, count)| {
                                    if *offset >= remaining_start_chars
                                        && *offset <= remaining_start_chars + before_newline_chars
                                    {
                                        Some((*offset - remaining_start_chars, *count))
                                    } else {
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            push_segment_text(
                                before_newline,
                                &segment.source,
                                segment.link_target.as_deref(),
                                segment.table_rule,
                                segment.table_rule_trim_start_pt,
                                segment.table_rule_trim_end_pt,
                                &table_vertical_rule_offsets,
                                &mut current_line,
                                &mut current_len,
                                &mut wrapped_lines,
                            );
                            wrapped_lines.push(std::mem::take(&mut current_line));
                            current_len = 0;
                            remaining = &remaining[newline_index + 1..];
                            remaining_start_chars += before_newline_chars + 1;
                        } else {
                            let table_vertical_rule_offsets = segment
                                .table_vertical_rule_offsets
                                .iter()
                                .filter_map(|(offset, count)| {
                                    if *offset >= remaining_start_chars {
                                        Some((*offset - remaining_start_chars, *count))
                                    } else {
                                        None
                                    }
                                })
                                .collect::<Vec<_>>();
                            push_segment_text(
                                remaining,
                                &segment.source,
                                segment.link_target.as_deref(),
                                segment.table_rule,
                                segment.table_rule_trim_start_pt,
                                segment.table_rule_trim_end_pt,
                                &table_vertical_rule_offsets,
                                &mut current_line,
                                &mut current_len,
                                &mut wrapped_lines,
                            );
                            remaining = "";
                        }
                    }
                }
                if !current_line.is_empty() || wrapped_lines.is_empty() {
                    wrapped_lines.push(current_line);
                }
                let mut line_space_adjustments_pt = vec![0.0; wrapped_lines.len()];
                let can_set_as_paragraph = logical.font.role == FontRole::Body
                    && !full_width
                    && !logical.preserve_leading_whitespace
                    && options.max_chars_per_line == usize::MAX
                    && logical.segments.iter().all(|segment| {
                        !segment.table_rule
                            && segment.table_vertical_rule_offsets.is_empty()
                            && !is_core_relation_text(&segment.text)
                            && !segment.text.contains(['\n', '\r'])
                            && !(segment.text.is_empty()
                                && segment
                                    .link_target
                                    .as_deref()
                                    .is_some_and(|target| target.starts_with("latexd-footnote:")))
                    });
                if can_set_as_paragraph {
                    let mut paragraph_text = String::new();
                    let mut segment_ranges = Vec::with_capacity(logical.segments.len());
                    for (segment_index, segment) in logical.segments.iter().enumerate() {
                        let start_utf8 = paragraph_text.len();
                        paragraph_text.push_str(&segment.text);
                        segment_ranges.push((start_utf8, paragraph_text.len(), segment_index));
                    }
                    let first_line_width_pt = available_width_pt_for_line(0);
                    let continuation_width_pt = available_width_pt_for_line(1);
                    let paragraph_lines = select_paragraph_breaks(ParagraphBreakRequest {
                        text: &paragraph_text,
                        font: &logical.font,
                        font_size_pt: logical.size_pt,
                        first_line_width_pt,
                        continuation_width_pt,
                        settings: if uses_nips_2014_metrics {
                            ParagraphBreakSettings {
                                tolerance: 9_999.0,
                                emergency_stretch_pt: logical.size_pt * 3.0,
                                ..ParagraphBreakSettings::default()
                            }
                        } else {
                            ParagraphBreakSettings::default()
                        },
                    });
                    if let Some(paragraph_lines) = paragraph_lines
                        && !paragraph_lines.is_empty()
                    {
                        let mut paragraph_wrapped_lines = Vec::with_capacity(paragraph_lines.len());
                        let mut paragraph_space_adjustments =
                            Vec::with_capacity(paragraph_lines.len());
                        for (line_index, line) in paragraph_lines.into_iter().enumerate() {
                            let target_width_pt = if line_index == 0 {
                                first_line_width_pt
                            } else {
                                continuation_width_pt
                            };
                            let space_adjustment_pt = if !line.final_line
                                && !line.forced_break
                                && line.interword_spaces > 0
                            {
                                (target_width_pt - line.natural_width_pt)
                                    / line.interword_spaces as f32
                            } else {
                                0.0
                            };
                            let mut line_segments = Vec::new();
                            for (segment_start, segment_end, segment_index) in &segment_ranges {
                                let intersection_start = line.start_utf8.max(*segment_start);
                                let intersection_end = line.end_utf8.min(*segment_end);
                                if intersection_start >= intersection_end {
                                    continue;
                                }
                                let template = &logical.segments[*segment_index];
                                let text = &paragraph_text[intersection_start..intersection_end];
                                if space_adjustment_pt.abs() <= f32::EPSILON {
                                    line_segments.push(LogicalTextSegment {
                                        text: text.to_string(),
                                        source: template.source.clone(),
                                        link_target: template.link_target.clone(),
                                        table_rule: false,
                                        table_rule_trim_start_pt: None,
                                        table_rule_trim_end_pt: None,
                                        table_vertical_rule_offsets: Vec::new(),
                                    });
                                    continue;
                                }
                                let mut piece_start = 0usize;
                                let mut piece_is_whitespace =
                                    text.chars().next().is_some_and(char::is_whitespace);
                                for (offset, ch) in text.char_indices().skip(1) {
                                    let is_whitespace = ch.is_whitespace();
                                    if is_whitespace == piece_is_whitespace {
                                        continue;
                                    }
                                    line_segments.push(LogicalTextSegment {
                                        text: text[piece_start..offset].to_string(),
                                        source: template.source.clone(),
                                        link_target: template.link_target.clone(),
                                        table_rule: false,
                                        table_rule_trim_start_pt: None,
                                        table_rule_trim_end_pt: None,
                                        table_vertical_rule_offsets: Vec::new(),
                                    });
                                    piece_start = offset;
                                    piece_is_whitespace = is_whitespace;
                                }
                                if piece_start < text.len() {
                                    line_segments.push(LogicalTextSegment {
                                        text: text[piece_start..].to_string(),
                                        source: template.source.clone(),
                                        link_target: template.link_target.clone(),
                                        table_rule: false,
                                        table_rule_trim_start_pt: None,
                                        table_rule_trim_end_pt: None,
                                        table_vertical_rule_offsets: Vec::new(),
                                    });
                                }
                            }
                            if line.append_hyphen {
                                let template = line_segments.last().cloned().unwrap_or_else(|| {
                                    LogicalTextSegment {
                                        text: String::new(),
                                        source: logical.source.clone(),
                                        link_target: None,
                                        table_rule: false,
                                        table_rule_trim_start_pt: None,
                                        table_rule_trim_end_pt: None,
                                        table_vertical_rule_offsets: Vec::new(),
                                    }
                                });
                                line_segments.push(LogicalTextSegment {
                                    text: "-".to_string(),
                                    ..template
                                });
                            }
                            paragraph_wrapped_lines.push(line_segments);
                            paragraph_space_adjustments.push(space_adjustment_pt);
                        }
                        wrapped_lines = paragraph_wrapped_lines;
                        line_space_adjustments_pt = paragraph_space_adjustments;
                    }
                }
                if keep_together {
                    let required_height_pt = wrapped_lines
                        .iter()
                        .filter(|line| {
                            line.is_empty() || !line.iter().all(|segment| segment.table_rule)
                        })
                        .count() as f32
                        * logical.line_height_pt
                        + logical.gap_after_pt;
                    if y + required_height_pt
                        > page_content_bottom_pt(pages.len(), &pending, column_index)
                        && !pending.ops.is_empty()
                    {
                        if !full_width && column_index + 1 < column_count {
                            column_index += 1;
                            place_deferred_top_container_rows_in_current_column!();
                        } else {
                            start_next_page!();
                        }
                    }
                }
                for (line_index, line_segments) in wrapped_lines.into_iter().enumerate() {
                    let line_space_adjustment_pt = line_space_adjustments_pt
                        .get(line_index)
                        .copied()
                        .unwrap_or(0.0);
                    let line_is_table_rule = !line_segments.is_empty()
                        && line_segments.iter().all(|segment| segment.table_rule);
                    let line_advance_pt = if line_is_table_rule {
                        0.0
                    } else {
                        logical.line_height_pt
                    };
                    let mut line_footnote_ids = Vec::new();
                    for segment in &line_segments {
                        let Some(note_id) = segment
                            .link_target
                            .as_deref()
                            .and_then(|target| target.strip_prefix("latexd-footnote:"))
                            .and_then(|note_id| note_id.parse::<FootnoteId>().ok())
                        else {
                            continue;
                        };
                        if !line_footnote_ids.contains(&note_id) {
                            line_footnote_ids.push(note_id);
                        }
                    }
                    let prospective_footnote_height = additional_footnote_reservation_pt(
                        pages.len(),
                        &pending,
                        column_index,
                        &line_footnote_ids,
                    );
                    let bottom_pt = page_content_bottom_pt(pages.len(), &pending, column_index)
                        - prospective_footnote_height;
                    let line_overflows = if text_block_is_exact {
                        // A line fits when its baseline does. Its depth goes
                        // below the text block, as far as \maxdepth allows. A
                        // table rule stays with the row above it.
                        y + line_advance_pt - logical.line_height_pt > bottom_pt + 0.05
                    } else {
                        y + line_advance_pt > bottom_pt
                    };
                    if line_overflows && !pending.ops.is_empty() {
                        if !full_width && column_index + 1 < column_count {
                            column_index += 1;
                            place_deferred_top_container_rows_in_current_column!();
                        } else {
                            start_next_page!();
                        }
                    }
                    let additional_reserved_height = additional_footnote_reservation_pt(
                        pages.len(),
                        &pending,
                        column_index,
                        &line_footnote_ids,
                    );
                    if let Some(reserved_height) = pending
                        .footnote_reserved_height_by_column
                        .get_mut(column_index)
                    {
                        *reserved_height += additional_reserved_height;
                    }
                    if let Some(pending_note_ids) =
                        pending.footnote_ids_by_column.get_mut(column_index)
                    {
                        for note_id in line_footnote_ids {
                            if !pending_note_ids.contains(&note_id) {
                                pending_note_ids.push(note_id);
                            }
                        }
                    }
                    let line_width_pt = line_segments
                        .iter()
                        .filter(|segment| !segment.table_rule)
                        .map(|segment| {
                            text_advance_for_segment(&segment.text, &logical.font, logical.size_pt)
                        })
                        .sum::<f32>()
                        + line_space_adjustment_pt
                            * line_segments
                                .iter()
                                .filter(|segment| {
                                    !segment.text.is_empty()
                                        && segment.text.chars().all(char::is_whitespace)
                                })
                                .count() as f32;
                    let column_left_pt = if full_width {
                        options.margin_left_pt
                    } else {
                        options.margin_left_pt
                            + column_index as f32 * (column_width_pt + column_gap_pt)
                    };
                    let line_x = column_left_pt
                        + if full_width {
                            ((page_content_width_pt - line_width_pt) / 2.0).max(0.0)
                        } else {
                            0.0
                        }
                        + if line_index == 0 {
                            logical.first_line_indent_pt
                        } else {
                            logical.continuation_indent_pt
                        };

                    let destination_source = line_segments
                        .first()
                        .map(|segment| &segment.source)
                        .unwrap_or(&logical.source);
                    emit_due_destinations(destination_source, Point { x: line_x, y }, &mut pending);
                    let visible_line_text = line_segments
                        .iter()
                        .filter(|segment| !segment.table_rule)
                        .map(|segment| segment.text.as_str())
                        .collect::<String>();
                    let line_has_text = !visible_line_text.is_empty() || line_segments.is_empty();
                    if line_has_text {
                        if !pending.text.is_empty() {
                            pending.text.push('\n');
                            pending.hash_input.push('\n');
                        }
                        pending.hash_input.push_str(&format!(
                            "\u{1e}text_run:{line_x:.3}:{y:.3}:{:?}:{:.3}\u{1f}",
                            logical.font, logical.size_pt
                        ));
                        pending.text.push_str(&visible_line_text);
                        pending.hash_input.push_str(&visible_line_text);
                    }

                    if line_segments.is_empty() {
                        record_source_spans(&logical.source, &mut pending.source_spans);
                        pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                            origin: Point { x: line_x, y },
                            text: String::new(),
                            font: logical.font.clone(),
                            size_pt: logical.size_pt,
                            approximate_advance_pt: 0.0,
                            resolved_font: None,
                            glyphs: None,
                            clusters: None,
                            source: logical.source.clone(),
                        }));
                        y += logical.line_height_pt;
                        continue;
                    }

                    let mut x = line_x;
                    for segment in line_segments {
                        let segment_is_whitespace = !segment.text.is_empty()
                            && segment.text.chars().all(char::is_whitespace);
                        let is_footnote_reference = segment
                            .link_target
                            .as_deref()
                            .is_some_and(|target| target.starts_with("latexd-footnote:"));
                        let segment_size_pt = if is_footnote_reference {
                            logical.size_pt * 0.7
                        } else {
                            logical.size_pt
                        };
                        let segment_y = if is_footnote_reference {
                            y - logical.size_pt * 0.35
                        } else {
                            y
                        };
                        let mut segment_font = logical.font.clone();
                        segment_font.size_pt = segment_size_pt;
                        if is_core_relation_text(&segment.text) {
                            segment_font.family = FontFamilyRequest::Symbol;
                            segment_font.series = FontSeries::Regular;
                            segment_font.shape = FontShape::Upright;
                            segment_font.role = FontRole::Math;
                        }
                        record_source_spans(&segment.source, &mut pending.source_spans);
                        let advance =
                            text_advance_pt(&segment.text, &segment_font, segment_size_pt);
                        let mut table_rule_rects = Vec::new();
                        let mut table_vertical_rule_rects = Vec::new();
                        if segment.table_rule {
                            let mut push_table_rule_rect =
                                |prefix_advance: f32, rule_advance: f32| {
                                    let trim_start = segment
                                        .table_rule_trim_start_pt
                                        .unwrap_or(0.0)
                                        .min(rule_advance);
                                    let trim_end = segment
                                        .table_rule_trim_end_pt
                                        .unwrap_or(0.0)
                                        .min((rule_advance - trim_start).max(0.0));
                                    let trimmed_rule_advance = rule_advance - trim_start - trim_end;
                                    if trimmed_rule_advance > 0.0 {
                                        table_rule_rects.push(Rect {
                                            x: x + prefix_advance + trim_start,
                                            y: (y - logical.size_pt).max(0.0),
                                            width: trimmed_rule_advance,
                                            height: 0.8,
                                        });
                                    }
                                };
                            let mut rule_start_byte = None;
                            for (byte_index, ch) in segment.text.char_indices() {
                                if ch == '-' {
                                    if rule_start_byte.is_none() {
                                        rule_start_byte = Some(byte_index);
                                    }
                                } else if let Some(start_byte) = rule_start_byte.take() {
                                    let prefix_advance = text_advance_pt(
                                        &segment.text[..start_byte],
                                        &logical.font,
                                        logical.size_pt,
                                    );
                                    let rule_advance = text_advance_pt(
                                        &segment.text[start_byte..byte_index],
                                        &logical.font,
                                        logical.size_pt,
                                    );
                                    push_table_rule_rect(prefix_advance, rule_advance);
                                }
                            }
                            if let Some(start_byte) = rule_start_byte {
                                let prefix_advance = text_advance_pt(
                                    &segment.text[..start_byte],
                                    &logical.font,
                                    logical.size_pt,
                                );
                                let rule_advance = text_advance_pt(
                                    &segment.text[start_byte..],
                                    &logical.font,
                                    logical.size_pt,
                                );
                                push_table_rule_rect(prefix_advance, rule_advance);
                            }
                        }
                        for (offset, count) in &segment.table_vertical_rule_offsets {
                            let prefix_byte = if *offset >= segment.text.chars().count() {
                                segment.text.len()
                            } else {
                                segment
                                    .text
                                    .char_indices()
                                    .nth(*offset)
                                    .map(|(index, _)| index)
                                    .unwrap_or(segment.text.len())
                            };
                            let prefix_advance = text_advance_pt(
                                &segment.text[..prefix_byte],
                                &logical.font,
                                logical.size_pt,
                            );
                            let rule_count = (*count).clamp(1, 4);
                            let rule_spacing = 1.2;
                            let first_shift =
                                -((rule_count.saturating_sub(1) as f32) * rule_spacing) / 2.0;
                            for rule_index in 0..rule_count {
                                table_vertical_rule_rects.push(Rect {
                                    x: x + prefix_advance
                                        + first_shift
                                        + rule_index as f32 * rule_spacing,
                                    y: (y - logical.size_pt).max(0.0),
                                    width: 0.8,
                                    height: if segment.table_rule {
                                        0.8
                                    } else {
                                        logical.line_height_pt
                                    },
                                });
                            }
                        }
                        if !segment.table_rule {
                            pending.hash_input.push('\u{1f}');
                            pending.hash_input.push_str(&format!(
                                "text_segment:{x:.3}:{segment_y:.3}:{segment_size_pt:.3}:{advance:.3}:{}",
                                segment.text,
                            ));
                            let clusters = approximate_text_clusters(&segment.text);
                            let source = segment.source;
                            pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                                origin: Point { x, y: segment_y },
                                text: segment.text,
                                font: segment_font,
                                size_pt: segment_size_pt,
                                approximate_advance_pt: advance,
                                resolved_font: None,
                                glyphs: None,
                                clusters,
                                source: source.clone(),
                            }));
                            if !is_footnote_reference && let Some(target) = segment.link_target {
                                let rect = Rect {
                                    x,
                                    y: (y - logical.size_pt).max(0.0),
                                    width: advance,
                                    height: logical.line_height_pt,
                                };
                                pending.hash_input.push('\u{1f}');
                                pending.hash_input.push_str(&format!(
                                    "link:{target}:{:.3}:{:.3}:{:.3}:{:.3}",
                                    rect.x, rect.y, rect.width, rect.height
                                ));
                                pending.ops.push(DrawOp::LinkAnnotation(LinkAnnotation {
                                    rect,
                                    target,
                                    source,
                                }));
                            }
                        }
                        for rect in table_rule_rects {
                            pending.hash_input.push('\u{1f}');
                            pending.hash_input.push_str(&format!(
                                "table_rule:{:.3}:{:.3}:{:.3}:{:.3}",
                                rect.x, rect.y, rect.width, rect.height
                            ));
                            pending.ops.push(DrawOp::Rule(rect));
                        }
                        for rect in table_vertical_rule_rects {
                            pending.hash_input.push('\u{1f}');
                            pending.hash_input.push_str(&format!(
                                "table_vertical_rule:{:.3}:{:.3}:{:.3}:{:.3}",
                                rect.x, rect.y, rect.width, rect.height
                            ));
                            let mut merged = false;
                            for op in pending.ops.iter_mut().rev() {
                                let DrawOp::Rule(previous) = op else {
                                    continue;
                                };
                                if (previous.x - rect.x).abs() <= 0.01
                                    && (previous.width - rect.width).abs() <= 0.01
                                    && previous.y <= rect.y + rect.height + 0.01
                                    && rect.y <= previous.y + previous.height + 0.01
                                {
                                    let bottom =
                                        (previous.y + previous.height).max(rect.y + rect.height);
                                    previous.y = previous.y.min(rect.y);
                                    previous.height = bottom - previous.y;
                                    merged = true;
                                    break;
                                }
                            }
                            if !merged {
                                pending.ops.push(DrawOp::Rule(rect));
                            }
                        }
                        x += advance;
                        if segment_is_whitespace {
                            x += line_space_adjustment_pt;
                        }
                    }
                    y += line_advance_pt;
                }
                y += logical.gap_after_pt;
                if full_width {
                    column_start_ys.fill(y);
                    deferred_top_float_columns.clear();
                }
            }
            LogicalItem::ContainerRow(containers) => {
                if let Some(row) = pending_image_row.take() {
                    y = row.y + row.height_pt + row.gap_after_pt;
                }
                let row_height_pt = containers
                    .iter()
                    .map(|container| container.height_pt)
                    .fold(options.line_height_pt, f32::max);
                let is_deferred_top_float = containers
                    .iter()
                    .any(|container| container.deferred_top_float);
                let requires_top_placement = containers
                    .iter()
                    .any(|container| container.requires_top_placement);
                let is_full_width = containers.iter().any(|container| container.full_width);
                let is_at_column_top = (y - column_start_ys[column_index]).abs() <= 0.01;
                let overflows_last_column = y + row_height_pt
                    > page_content_bottom_pt(pages.len(), &pending, column_index)
                    && (is_full_width || column_index + 1 >= column_count);
                if is_deferred_top_float
                    && (!deferred_top_container_rows.is_empty()
                        || (requires_top_placement
                            && (!is_at_column_top || (is_full_width && column_index > 0)))
                        || (overflows_last_column && !pending.ops.is_empty()))
                {
                    deferred_top_container_rows.push(DeferredTopContainerRow {
                        containers,
                        enqueued_page_index: pages.len(),
                    });
                    continue;
                }
                if y + row_height_pt > page_content_bottom_pt(pages.len(), &pending, column_index)
                    && !pending.ops.is_empty()
                {
                    if !is_full_width && column_index + 1 < column_count {
                        column_index += 1;
                        place_deferred_top_container_rows_in_current_column!();
                    } else {
                        start_next_page!();
                    }
                }
                place_container_row!(containers);
            }
            LogicalItem::Container(_) => {
                unreachable!("layout containers must be grouped before page placement")
            }
            LogicalItem::KeepTogetherText(_) => {
                unreachable!("keep-together text must be normalized before page placement")
            }
            LogicalItem::PageBreak(kind) => {
                pending_image_row = None;
                if !pending.ops.is_empty() {
                    if matches!(kind, PageBreakKind::NewPage) && column_index + 1 < column_count {
                        column_index += 1;
                        place_deferred_top_container_rows_in_current_column!();
                    } else {
                        start_next_page!();
                    }
                } else {
                    column_index = 0;
                    column_start_ys.fill(options.margin_top_pt);
                    deferred_top_float_columns.clear();
                    y = column_start_ys[0];
                    place_deferred_top_container_rows!();
                    column_index = 0;
                    y = column_start_ys[0];
                }
            }
            LogicalItem::FullPageImage(logical) => {
                pending_image_row = None;
                if !pending.ops.is_empty() {
                    finish_page(&mut pages, pending);
                    pending = new_pending_page();
                    column_index = 0;
                    column_start_ys.fill(options.margin_top_pt);
                    deferred_top_float_columns.clear();
                    y = column_start_ys[0];
                    place_deferred_top_container_rows!();
                } else {
                    column_index = 0;
                    column_start_ys.fill(options.margin_top_pt);
                    deferred_top_float_columns.clear();
                    y = column_start_ys[0];
                    place_deferred_top_container_rows!();
                }
                while !deferred_top_container_rows.is_empty() {
                    finish_page(&mut pages, pending);
                    pending = new_pending_page();
                    column_index = 0;
                    column_start_ys.fill(options.margin_top_pt);
                    deferred_top_float_columns.clear();
                    y = column_start_ys[0];
                    place_deferred_top_container_rows!();
                }
                if !pending.ops.is_empty() {
                    finish_page(&mut pages, pending);
                    pending = new_pending_page();
                }

                // pdfpages defaults to an empty page style. Preserve the page
                // count without drawing a second footer over the source PDF.
                pending.is_included_pdf = true;
                let (natural_width_pt, natural_height_pt) = logical
                    .asset_dimensions
                    .and_then(|dimensions| {
                        match (
                            dimensions.natural_width_pt_milli,
                            dimensions.natural_height_pt_milli,
                        ) {
                            (Some(width), Some(height)) if width > 0 && height > 0 => {
                                Some((width as f32 / 1000.0, height as f32 / 1000.0))
                            }
                            _ if dimensions.width_px > 0 && dimensions.height_px > 0 => {
                                Some((dimensions.width_px as f32, dimensions.height_px as f32))
                            }
                            _ => None,
                        }
                    })
                    .unwrap_or((options.page_width_pt, options.page_height_pt));
                let fit_scale = (options.page_width_pt / natural_width_pt)
                    .min(options.page_height_pt / natural_height_pt);
                let image_width = natural_width_pt * fit_scale;
                let image_height = natural_height_pt * fit_scale;
                let image_x = (options.page_width_pt - image_width) / 2.0;
                let image_y = (options.page_height_pt - image_height) / 2.0;

                emit_due_destinations(
                    &logical.source,
                    Point {
                        x: image_x,
                        y: image_y,
                    },
                    &mut pending,
                );
                pending.hash_input.push('\u{1f}');
                pending.hash_input.push_str(&format!(
                    "included-pdf-page:{}:{:?}:{:.3}:{:.3}:{image_width:.3}:{image_height:.3}",
                    logical.path, logical.page_selection, image_x, image_y
                ));
                if let Some(asset_hash) = &logical.asset_hash {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("asset-hash:");
                    pending.hash_input.push_str(asset_hash);
                }
                record_source_spans(&logical.source, &mut pending.source_spans);
                pending.ops.push(DrawOp::Image(PositionedImage {
                    rect: Rect {
                        x: image_x,
                        y: image_y,
                        width: image_width,
                        height: image_height,
                    },
                    asset_ref: logical.path,
                    asset_format: logical.asset_format,
                    page_selection: logical.page_selection,
                    asset_hash: logical.asset_hash,
                    natural_width_pt: Some(natural_width_pt),
                    natural_height_pt: Some(natural_height_pt),
                    crop: None,
                    scale: None,
                    rotation: None,
                    diagnostic: None,
                    source: logical.source,
                }));
                finish_page(&mut pages, pending);
                pending = new_pending_page();
                column_index = 0;
                column_start_ys.fill(options.margin_top_pt);
                deferred_top_float_columns.clear();
                y = column_start_ys[0];
            }
            LogicalItem::Image(logical) => {
                let full_width = logical.full_width;
                let image_area_width_pt = if full_width {
                    page_content_width_pt
                } else {
                    column_width_pt
                };
                let (mut natural_image_width, mut natural_image_height) = if let Some(dimensions) =
                    logical.asset_dimensions
                {
                    let (mut natural_width, mut natural_height) =
                        if let (Some(width_pt_milli), Some(height_pt_milli)) = (
                            dimensions.natural_width_pt_milli,
                            dimensions.natural_height_pt_milli,
                        ) {
                            (
                                width_pt_milli as f32 / 1000.0,
                                height_pt_milli as f32 / 1000.0,
                            )
                        } else {
                            (dimensions.width_px as f32, dimensions.height_px as f32)
                        };
                    if dimensions.natural_width_pt_milli.is_none()
                        && dimensions.natural_height_pt_milli.is_none()
                        && let Some(density) = dimensions.density
                    {
                        let x_density_per_inch = match density.unit {
                            GraphicAssetDensityUnit::PixelsPerInch => density.x_density as f32,
                            GraphicAssetDensityUnit::PixelsPerCentimeter => {
                                density.x_density as f32 * 2.54
                            }
                            GraphicAssetDensityUnit::PixelsPerMeter => {
                                density.x_density as f32 * 0.0254
                            }
                        };
                        let y_density_per_inch = match density.unit {
                            GraphicAssetDensityUnit::PixelsPerInch => density.y_density as f32,
                            GraphicAssetDensityUnit::PixelsPerCentimeter => {
                                density.y_density as f32 * 2.54
                            }
                            GraphicAssetDensityUnit::PixelsPerMeter => {
                                density.y_density as f32 * 0.0254
                            }
                        };
                        if x_density_per_inch.is_finite()
                            && y_density_per_inch.is_finite()
                            && x_density_per_inch > 0.0
                            && y_density_per_inch > 0.0
                        {
                            natural_width = dimensions.width_px as f32 * 72.0 / x_density_per_inch;
                            natural_height =
                                dimensions.height_px as f32 * 72.0 / y_density_per_inch;
                        }
                    }
                    if natural_width.is_finite()
                        && natural_height.is_finite()
                        && natural_width > 0.0
                        && natural_height > 0.0
                    {
                        (natural_width, natural_height)
                    } else {
                        (image_area_width_pt, options.line_height_pt * 6.0)
                    }
                } else {
                    (image_area_width_pt, options.line_height_pt * 6.0)
                };
                let mut width_hint_pt = None;
                let mut height_hint_pt = None;
                let mut scale_hint = None;
                let mut x_scale_hint = None;
                let mut y_scale_hint = None;
                let mut natural_width_hint_pt = None;
                let mut natural_height_hint_pt = None;
                let mut keep_aspect_ratio = false;
                let mut trim = None;
                let mut viewport = None;
                let mut bb_llx_pt = None;
                let mut bb_lly_pt = None;
                let mut bb_urx_pt = None;
                let mut bb_ury_pt = None;
                let mut clip = false;
                let mut draft = false;
                let mut rotation_angle_degrees = None;
                let mut rotation_origin = None;
                if let Some(graphic_options) = &logical.options {
                    let mut option_parts = Vec::new();
                    let mut part_start = 0usize;
                    let mut brace_depth = 0usize;
                    for (index, ch) in graphic_options.char_indices() {
                        match ch {
                            '{' => brace_depth += 1,
                            '}' if brace_depth > 0 => brace_depth -= 1,
                            ',' if brace_depth == 0 => {
                                option_parts.push(&graphic_options[part_start..index]);
                                part_start = index + ch.len_utf8();
                            }
                            _ => {}
                        }
                    }
                    option_parts.push(&graphic_options[part_start..]);

                    for part in option_parts {
                        let part = part.trim();
                        if part == "keepaspectratio" {
                            keep_aspect_ratio = true;
                            continue;
                        }
                        if part == "clip" {
                            clip = true;
                            continue;
                        }
                        if part == "draft" {
                            draft = true;
                            continue;
                        }
                        if part == "final" {
                            draft = false;
                            continue;
                        }
                        let Some((key, value)) = part.split_once('=') else {
                            continue;
                        };
                        match key.trim() {
                            "width" => {
                                width_hint_pt =
                                    parse_graphic_dimension_pt(value, false, full_width);
                            }
                            "height" | "totalheight" => {
                                height_hint_pt =
                                    parse_graphic_dimension_pt(value, false, full_width);
                            }
                            "natwidth" => {
                                natural_width_hint_pt =
                                    parse_graphic_dimension_pt(value, false, full_width);
                            }
                            "natheight" => {
                                natural_height_hint_pt =
                                    parse_graphic_dimension_pt(value, false, full_width);
                            }
                            "scale" => {
                                let scale = value
                                    .trim()
                                    .parse::<f32>()
                                    .ok()
                                    .filter(|value| value.is_finite() && *value != 0.0);
                                scale_hint = scale;
                            }
                            "xscale" => {
                                x_scale_hint = value
                                    .trim()
                                    .parse::<f32>()
                                    .ok()
                                    .filter(|value| value.is_finite() && *value != 0.0);
                            }
                            "yscale" => {
                                y_scale_hint = value
                                    .trim()
                                    .parse::<f32>()
                                    .ok()
                                    .filter(|value| value.is_finite() && *value != 0.0);
                            }
                            "keepaspectratio" => {
                                keep_aspect_ratio = !matches!(value.trim(), "false" | "0" | "off");
                            }
                            "trim" => {
                                if let Some([left, bottom, right, top]) =
                                    parse_graphic_quad_pt(value, full_width)
                                {
                                    trim = Some(ImageTrim {
                                        left_pt: left,
                                        bottom_pt: bottom,
                                        right_pt: right,
                                        top_pt: top,
                                    });
                                }
                            }
                            "viewport" | "bb" => {
                                if let Some([llx, lly, urx, ury]) =
                                    parse_graphic_quad_pt(value, full_width)
                                {
                                    viewport = Some(ImageViewport {
                                        llx_pt: llx,
                                        lly_pt: lly,
                                        urx_pt: urx,
                                        ury_pt: ury,
                                    });
                                }
                            }
                            "bbllx" => {
                                bb_llx_pt = parse_graphic_dimension_pt(value, true, full_width);
                            }
                            "bblly" => {
                                bb_lly_pt = parse_graphic_dimension_pt(value, true, full_width);
                            }
                            "bburx" => {
                                bb_urx_pt = parse_graphic_dimension_pt(value, true, full_width);
                            }
                            "bbury" => {
                                bb_ury_pt = parse_graphic_dimension_pt(value, true, full_width);
                            }
                            "clip" => {
                                clip = !matches!(value.trim(), "false" | "0" | "off");
                            }
                            "draft" => {
                                draft = !matches!(value.trim(), "false" | "0" | "off");
                            }
                            "final" => {
                                if !matches!(value.trim(), "false" | "0" | "off") {
                                    draft = false;
                                }
                            }
                            "angle" => {
                                rotation_angle_degrees = value
                                    .trim()
                                    .trim_matches(|ch| ch == '{' || ch == '}')
                                    .parse::<f32>()
                                    .ok()
                                    .filter(|angle| angle.is_finite());
                            }
                            "origin" => {
                                let origin = value
                                    .trim()
                                    .trim_matches(|ch| ch == '{' || ch == '}')
                                    .to_string();
                                if !origin.is_empty() {
                                    rotation_origin = Some(origin);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if viewport.is_none()
                    && let (Some(llx), Some(lly), Some(urx), Some(ury)) =
                        (bb_llx_pt, bb_lly_pt, bb_urx_pt, bb_ury_pt)
                    && urx > llx
                    && ury > lly
                {
                    viewport = Some(ImageViewport {
                        llx_pt: llx,
                        lly_pt: lly,
                        urx_pt: urx,
                        ury_pt: ury,
                    });
                }
                match (natural_width_hint_pt, natural_height_hint_pt) {
                    (Some(width), Some(height)) => {
                        natural_image_width = width;
                        natural_image_height = height;
                    }
                    (Some(width), None) => {
                        let ratio = width / natural_image_width;
                        if ratio.is_finite() && ratio > 0.0 {
                            natural_image_width = width;
                            natural_image_height = (natural_image_height * ratio).max(1.0);
                        }
                    }
                    (None, Some(height)) => {
                        let ratio = height / natural_image_height;
                        if ratio.is_finite() && ratio > 0.0 {
                            natural_image_width = (natural_image_width * ratio).max(1.0);
                            natural_image_height = height;
                        }
                    }
                    (None, None) => {}
                }
                let crop = (clip || trim.is_some() || viewport.is_some()).then_some(ImageCrop {
                    trim,
                    viewport,
                    clip,
                });
                let rotation = rotation_angle_degrees.map(|angle_degrees| ImageRotation {
                    angle_degrees,
                    origin: rotation_origin,
                });
                let scale =
                    (scale_hint.is_some() || x_scale_hint.is_some() || y_scale_hint.is_some())
                        .then(|| {
                            let base_scale = scale_hint.unwrap_or(1.0);
                            ImageScale {
                                x: x_scale_hint.unwrap_or(base_scale),
                                y: y_scale_hint.unwrap_or(base_scale),
                            }
                        });
                let (source_image_width, source_image_height) = if let Some(crop) = crop {
                    let (mut source_left, mut source_bottom, mut source_right, mut source_top) =
                        if let Some(viewport) = crop.viewport {
                            (
                                viewport.llx_pt,
                                viewport.lly_pt,
                                viewport.urx_pt,
                                viewport.ury_pt,
                            )
                        } else {
                            (0.0, 0.0, natural_image_width, natural_image_height)
                        };
                    if let Some(trim) = crop.trim {
                        source_left += trim.left_pt;
                        source_bottom += trim.bottom_pt;
                        source_right -= trim.right_pt;
                        source_top -= trim.top_pt;
                    }
                    let source_width = source_right - source_left;
                    let source_height = source_top - source_bottom;
                    if source_width.is_finite()
                        && source_height.is_finite()
                        && source_width > 0.0
                        && source_height > 0.0
                    {
                        (source_width, source_height)
                    } else {
                        (natural_image_width, natural_image_height)
                    }
                } else {
                    (natural_image_width, natural_image_height)
                };
                let fit_scale = (image_area_width_pt / source_image_width).min(1.0);
                let (default_image_width, default_image_height) = (
                    source_image_width * fit_scale,
                    source_image_height * fit_scale,
                );
                let (mut image_width, mut image_height) = match (width_hint_pt, height_hint_pt) {
                    (Some(width), Some(height)) if keep_aspect_ratio => {
                        let scale =
                            (width / default_image_width).min(height / default_image_height);
                        (
                            (default_image_width * scale).max(1.0),
                            (default_image_height * scale).max(1.0),
                        )
                    }
                    (Some(width), Some(height)) => (width, height),
                    (Some(width), None) => (
                        width,
                        (default_image_height * (width / default_image_width)).max(1.0),
                    ),
                    (None, Some(height)) => (
                        (default_image_width * (height / default_image_height)).max(1.0),
                        height,
                    ),
                    (None, None) => {
                        let scale = scale.unwrap_or(ImageScale { x: 1.0, y: 1.0 });
                        let x_scale = scale.x.abs();
                        let y_scale = scale.y.abs();
                        (
                            default_image_width * x_scale,
                            default_image_height * y_scale,
                        )
                    }
                };
                let bounds_scale = (image_area_width_pt / image_width)
                    .min(content_height_pt / image_height)
                    .min(1.0);
                if bounds_scale < 1.0 {
                    image_width = (image_width * bounds_scale).max(1.0);
                    image_height = (image_height * bounds_scale).max(1.0);
                }
                let required_height = image_height
                    + if logical.caption.is_some() {
                        options.line_height_pt
                    } else {
                        0.0
                    };
                let row_gap_pt = 4.0;
                let image_is_packable = !full_width
                    && width_hint_pt.is_some()
                    && image_width + row_gap_pt < column_width_pt;
                let can_join_pending_row = pending_image_row.as_ref().is_some_and(|row| {
                    row.packable
                        && image_is_packable
                        && row.used_width_pt + row_gap_pt + image_width <= column_width_pt + 0.01
                        && row.y + required_height
                            <= page_content_bottom_pt(pages.len(), &pending, column_index)
                });
                let (image_x, image_y) = if can_join_pending_row {
                    let row = pending_image_row.as_mut().expect("pending image row");
                    let image_x = options.margin_left_pt
                        + column_index as f32 * (column_width_pt + column_gap_pt)
                        + row.used_width_pt
                        + row_gap_pt;
                    row.used_width_pt += row_gap_pt + image_width;
                    row.height_pt = row.height_pt.max(required_height);
                    row.gap_after_pt = row.gap_after_pt.max(logical.gap_after_pt);
                    (image_x, row.y)
                } else {
                    if let Some(row) = pending_image_row.take() {
                        y = row.y + row.height_pt + row.gap_after_pt;
                    }
                    if full_width && column_index > 0 {
                        if !pending.ops.is_empty() {
                            start_next_page!();
                        } else {
                            column_index = 0;
                            column_start_ys.fill(options.margin_top_pt);
                            deferred_top_float_columns.clear();
                            y = column_start_ys[0];
                            place_deferred_top_container_rows!();
                            column_index = 0;
                            y = column_start_ys[0];
                        }
                    }
                    if y + required_height
                        > page_content_bottom_pt(pages.len(), &pending, column_index)
                        && !pending.ops.is_empty()
                    {
                        if !full_width && column_index + 1 < column_count {
                            column_index += 1;
                            place_deferred_top_container_rows_in_current_column!();
                        } else {
                            start_next_page!();
                        }
                    }
                    let image_x = if full_width {
                        options.margin_left_pt
                    } else {
                        options.margin_left_pt
                            + column_index as f32 * (column_width_pt + column_gap_pt)
                    };
                    pending_image_row = Some(PendingImageRow {
                        y,
                        used_width_pt: image_width,
                        height_pt: required_height,
                        gap_after_pt: logical.gap_after_pt,
                        packable: image_is_packable,
                    });
                    (image_x, y)
                };
                if full_width {
                    column_index = 0;
                    column_start_ys.fill(image_y + required_height + logical.gap_after_pt);
                    deferred_top_float_columns.clear();
                }

                if !pending.text.is_empty() {
                    pending.text.push('\n');
                    pending.hash_input.push('\n');
                }
                emit_due_destinations(
                    &logical.source,
                    Point {
                        x: image_x,
                        y: image_y,
                    },
                    &mut pending,
                );
                let image_text = format!("[image: {}]", logical.path);
                pending.text.push_str(&image_text);
                pending.hash_input.push_str(&image_text);
                if let Some(graphic_options) = &logical.options {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("graphic-options:");
                    pending.hash_input.push_str(graphic_options);
                }
                if let Some(asset_format) = logical.asset_format {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("asset-format:");
                    pending.hash_input.push_str(asset_format.as_str());
                }
                if let Some(page_selection) = &logical.page_selection {
                    pending.hash_input.push('\u{1f}');
                    pending
                        .hash_input
                        .push_str(&format!("page-selection:{page_selection:?}"));
                }
                if let Some(asset_hash) = &logical.asset_hash {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("asset-hash:");
                    pending.hash_input.push_str(asset_hash);
                }
                if let Some(dimensions) = logical.asset_dimensions {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str(&format!(
                        "asset-dimensions:{}:{}:{:?}:{:?}:{:?}",
                        dimensions.width_px,
                        dimensions.height_px,
                        dimensions.density,
                        dimensions.natural_width_pt_milli,
                        dimensions.natural_height_pt_milli
                    ));
                }
                if let Some(crop) = crop {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str(&format!("image-crop:{crop:?}"));
                }
                if let Some(rotation) = &rotation {
                    pending.hash_input.push('\u{1f}');
                    pending
                        .hash_input
                        .push_str(&format!("image-rotation:{rotation:?}"));
                }
                if let Some(scale) = &scale {
                    pending.hash_input.push('\u{1f}');
                    pending
                        .hash_input
                        .push_str(&format!("image-scale:{scale:?}"));
                }
                let image_diagnostic =
                    draft.then(|| format!("draft graphic asset {}", logical.path));
                if let Some(diagnostic) = &image_diagnostic {
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str("image-diagnostic:");
                    pending.hash_input.push_str(diagnostic);
                }
                pending.hash_input.push('\u{1f}');
                pending.hash_input.push_str(&format!(
                    "image-rect:{:.3}:{:.3}:{image_width:.3}:{image_height:.3}",
                    image_x, image_y
                ));
                record_source_spans(&logical.source, &mut pending.source_spans);
                pending.ops.push(DrawOp::Image(PositionedImage {
                    rect: Rect {
                        x: image_x,
                        y: image_y,
                        width: image_width,
                        height: image_height,
                    },
                    asset_ref: logical.path.clone(),
                    asset_format: logical.asset_format,
                    page_selection: logical.page_selection.clone(),
                    asset_hash: logical.asset_hash.clone(),
                    natural_width_pt: Some(natural_image_width),
                    natural_height_pt: Some(natural_image_height),
                    crop,
                    scale,
                    rotation,
                    diagnostic: image_diagnostic,
                    source: logical.source.clone(),
                }));

                if let Some(caption) = &logical.caption {
                    if !pending.text.is_empty() {
                        pending.text.push('\n');
                        pending.hash_input.push('\n');
                    }
                    pending.text.push_str(caption);
                    pending.hash_input.push_str(caption);
                    let caption_source = logical
                        .caption_source
                        .clone()
                        .unwrap_or_else(|| logical.source.clone());
                    let caption_advance =
                        text_advance_pt(caption, &body_font, options.body_font_size_pt);
                    pending.hash_input.push('\u{1f}');
                    pending.hash_input.push_str(&format!(
                        "text_segment:{:.3}:{caption_advance:.3}:{}",
                        image_x, caption
                    ));
                    record_source_spans(&caption_source, &mut pending.source_spans);
                    pending.ops.push(DrawOp::TextRun(PositionedTextRun {
                        origin: Point {
                            x: image_x,
                            y: image_y + image_height,
                        },
                        text: caption.clone(),
                        font: body_font.clone(),
                        size_pt: options.body_font_size_pt,
                        approximate_advance_pt: caption_advance,
                        resolved_font: None,
                        glyphs: None,
                        clusters: None,
                        source: caption_source,
                    }));
                }
            }
        }
    }
    if let Some(row) = pending_image_row.take() {
        y = row.y + row.height_pt + row.gap_after_pt;
    }
    if !deferred_top_container_rows.is_empty() && !pending.ops.is_empty() {
        finish_page(&mut pages, pending);
        pending = new_pending_page();
        column_index = 0;
        column_start_ys.fill(options.margin_top_pt);
        deferred_top_float_columns.clear();
        y = column_start_ys[0];
    }
    while !deferred_top_container_rows.is_empty() {
        place_deferred_top_container_rows!();
        if !deferred_top_container_rows.is_empty() {
            finish_page(&mut pages, pending);
            pending = new_pending_page();
            column_index = 0;
            column_start_ys.fill(options.margin_top_pt);
            deferred_top_float_columns.clear();
            y = column_start_ys[0];
        }
    }
    if let Some(source) = boundary {
        let x = options.margin_left_pt + column_index as f32 * (column_width_pt + column_gap_pt);
        emit_due_destinations(source, Point { x, y }, &mut pending);
    }
    drop(emit_due_destinations);
    let remaining = if boundary.is_none() {
        pending_labels.len()
    } else {
        0
    };
    for label in pending_labels.drain(..remaining) {
        record_source_spans(&label.source, &mut pending.source_spans);
        pending.hash_input.push('\u{1f}');
        pending.hash_input.push_str("dest:");
        pending.hash_input.push_str(&label.key);
        let column_left_pt =
            options.margin_left_pt + column_index as f32 * (column_width_pt + column_gap_pt);
        pending.ops.push(DrawOp::NamedDestination(Destination {
            name: label.key,
            point: Point {
                x: column_left_pt,
                y,
            },
            source: label.source,
        }));
    }

    if pending.ops.is_empty() && pages.is_empty() && boundary.is_none() {
        pending.text = String::new();
        pending.hash_input =
            format!("options:{options:?}:font-metrics:basic-v1:page-writer:{PAGE_WRITER_REVISION}");
        finish_page(&mut pages, pending);
    } else if !pending.ops.is_empty() {
        finish_page(&mut pages, pending);
    }

    state.pages = pages;
}

#[cfg(test)]
mod tests {
    use tex_render_model::{
        AbstractBlock, BibliographyBlock, BibliographyItemIr, CitationInline, CitationStyleHint,
        DisplayMathBlock, DocumentClassIr, DocumentIr, DocumentLayoutIntent, DrawOp, FloatBlock,
        FloatKind, FloatPlacement, FontFamilyRequest, FontRequest, FontRole, FontSeries, FontShape,
        FootnoteAnchor, FootnoteCommandKind, FootnoteIr, GraphicAssetDensity,
        GraphicAssetDensityUnit, GraphicAssetDimensions, GraphicAssetFormat, GraphicBlock,
        GraphicPageSelection, HeadingBlock, ImageCrop, ImageRotation, ImageScale, ImageTrim,
        ImageViewport, InlineNode, IrBlock, LabelDefinitionIr, LayoutAlignment,
        LayoutContainerBlock, LinkInline, ListBlock, ListItemIr, ListKind, MathAtomKind,
        MathLargeOperator, MathNode, MathScriptPlacement, PageBreakBlock, PageBreakKind,
        PageDisplayList, ParagraphBlock, Point, ProvenanceSpan, ReferenceInline, SourceProvenance,
        SourceSpan, TableBlock, TableCell, TableColumnAlignment, TableColumnSpec, TableRow,
        TableRuleSpan, TextCluster, TitleBlock,
    };

    use super::{
        A4_PAPER_PT, PageDisplayListOptions, PageLengths, build_page_display_lists,
        parse_table_width_spec_pt,
    };
    use crate::font_metrics::text_advance_pt;

    #[test]
    fn builds_positioned_text_runs_from_document_ir() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::TitleBlock(TitleBlock {
                    title: Some("A Paper".to_string()),
                    title_source: None,
                    authors: vec!["Ada Lovelace".to_string()],
                    author_sources: Vec::new(),
                    author_notes: Vec::new(),
                    author_note_sources: Vec::new(),
                    affiliations: Vec::new(),
                    affiliation_sources: Vec::new(),
                    correspondence: Vec::new(),
                    correspondence_sources: Vec::new(),
                    date: None,
                    date_source: None,
                    keywords: Vec::new(),
                    keyword_sources: Vec::new(),
                    pacs: Vec::new(),
                    pacs_sources: Vec::new(),
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Hello world".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions::default(),
        );

        assert_eq!(display_lists.len(), 1);
        let text_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(text_runs[0].text, "A Paper");
        assert_eq!(text_runs[0].font.role, tex_render_model::FontRole::Heading);
        assert_eq!(text_runs[1].text, "Ada Lovelace");
        assert_eq!(text_runs[2].text, "Hello world");
        assert_eq!(display_lists[0].source_spans.len(), 1);
    }

    #[test]
    fn supported_native_text_runs_include_positioned_glyphs() {
        if tex_fonts::resolve_font(tex_fonts::TexFontFace::Roman10).is_none() {
            eprintln!("skipping positioned glyph layout test because cmr10 is not installed");
            return;
        }
        let source = SourceProvenance::file("main.tex", 0, 2);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "AV".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let run = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "AV" => Some(run),
                _ => None,
            })
            .expect("AV text run");
        let glyphs = run.glyphs.as_ref().expect("positioned glyphs");

        assert_eq!(glyphs.len(), 2);
        assert_eq!(
            run.resolved_font
                .as_ref()
                .expect("resolved font")
                .face_id
                .as_str(),
            "cmr10"
        );
        assert_eq!(glyphs[0].glyph_id, u32::from(b'A'));
        assert_eq!(glyphs[1].glyph_id, u32::from(b'V'));
        assert_eq!(run.clusters.as_ref().map(Vec::len), Some(2));
        let glyph_advance: f32 = glyphs.iter().map(|glyph| glyph.advance_pt).sum();
        assert!((glyph_advance - run.approximate_advance_pt).abs() < 0.000_1);
    }

    #[test]
    fn table_display_list_text_aligns_columns_by_cell_width() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Longer".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Alpha".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"A     | Longer"), "{lines:?}");
        assert!(lines.contains(&"Alpha | B"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_honors_column_alignment_specs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Center,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Long".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Left".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Wide".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "9".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"A    |  B   | Long"), "{lines:?}");
        assert!(lines.contains(&"Left | Wide |    9"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_aligns_decimal_columns() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Decimal,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "3.4".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "12".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "C".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "0.25".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"A |  3.4 "), "{lines:?}");
        assert!(lines.contains(&"B | 12   "), "{lines:?}");
        assert!(lines.contains(&"C |  0.25"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_uses_intercolumn_separators() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: Some("--".to_string()),
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "1".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "2".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"A--1"), "{lines:?}");
        assert!(lines.contains(&"B--2"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains(" | ")), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_uses_column_cell_hooks() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: Some("+".to_string()),
                        cell_suffix: Some("!".to_string()),
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "A".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "1".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"+A! | 1"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_uses_fixed_width_column_hints() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: Some(66_000),
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "A".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "1".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"A          | 1"), "{lines:?}");
    }

    #[test]
    fn fixed_width_table_cells_wrap_without_collapsing_the_font() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let fixed_column = || TableColumnSpec {
            alignment: TableColumnAlignment::Left,
            rule_before: false,
            rule_before_count: 0,
            rule_after: false,
            rule_after_count: 0,
            separator_after: None,
            width_pt_milli: Some(30_000),
            cell_prefix: None,
            cell_suffix: None,
        };
        let cell = |text: &str| TableCell {
            source: None,
            text: text.to_string(),
            column_span: None,
            row_span: None,
            alignment: None,
            rule_before_count: 0,
            rule_after_count: 0,
            cell_prefix: None,
            cell_suffix: None,
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![fixed_column(), fixed_column()],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![cell("alpha beta gamma delta"), cell("right")],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let table_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.font.role == FontRole::Mono => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();
        let distinct_baselines = table_runs
            .iter()
            .map(|run| run.origin.y)
            .collect::<Vec<_>>();

        assert!(
            table_runs.iter().all(|run| run.size_pt >= 9.9),
            "{table_runs:?}"
        );
        assert_eq!(distinct_baselines.len(), 4, "{table_runs:?}");
        assert!(
            distinct_baselines
                .windows(2)
                .all(|pair| ((pair[1] - pair[0]) - 12.0).abs() <= 0.01)
        );
        assert!(table_runs[0].text.contains("alpha"));
        assert!(table_runs[0].text.contains("right"));
        assert!(table_runs.iter().any(|run| run.text.contains("alpha")));
        assert!(table_runs.iter().any(|run| run.text.contains("delta")));
    }

    #[test]
    fn explicit_table_cell_lines_use_longest_line_for_font_scale() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![TableCell {
                        source: None,
                        text: "abcdefghij\nklmnopqrst".to_string(),
                        column_span: None,
                        row_span: None,
                        alignment: None,
                        rule_before_count: 0,
                        rule_after_count: 0,
                        cell_prefix: None,
                        cell_suffix: None,
                    }],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 80.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let table_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.font.role == FontRole::Mono => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(table_runs.len(), 2, "{table_runs:?}");
        assert!(
            table_runs.iter().all(|run| run.size_pt >= 9.9),
            "{table_runs:?}"
        );
        assert_eq!(table_runs[0].text, "abcdefghij");
        assert_eq!(table_runs[1].text, "klmnopqrst");
        assert!(((table_runs[1].origin.y - table_runs[0].origin.y) - 12.0).abs() <= 0.01);
    }

    #[test]
    fn multicolumn_overrides_fixed_width_cell_wrapping() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let fixed_column = || TableColumnSpec {
            alignment: TableColumnAlignment::Paragraph,
            rule_before: false,
            rule_before_count: 0,
            rule_after: false,
            rule_after_count: 0,
            separator_after: None,
            width_pt_milli: Some(30_000),
            cell_prefix: None,
            cell_suffix: None,
        };
        let pages = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![fixed_column(), fixed_column()],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![TableCell {
                        source: None,
                        text: "long multicolumn heading".to_string(),
                        column_span: Some(2),
                        row_span: None,
                        alignment: Some(TableColumnAlignment::Center),
                        rule_before_count: 0,
                        rule_after_count: 0,
                        cell_prefix: None,
                        cell_suffix: None,
                    }],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 240.0,
                margin_left_pt: 10.0,
                body_font_size_pt: 10.0,
                ..PageDisplayListOptions::default()
            },
        );
        let heading_runs = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.contains("multicolumn") => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(heading_runs.len(), 1, "{heading_runs:?}");
        assert!(heading_runs[0].size_pt >= 9.9, "{heading_runs:?}");
        assert!(heading_runs[0].text.contains("long multicolumn heading"));
    }

    #[test]
    fn wrapped_fixed_width_cells_keep_the_right_border_aligned() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let pages = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![TableColumnSpec {
                    alignment: TableColumnAlignment::Left,
                    rule_before: true,
                    rule_before_count: 1,
                    rule_after: true,
                    rule_after_count: 1,
                    separator_after: None,
                    width_pt_milli: Some(30_000),
                    cell_prefix: None,
                    cell_suffix: None,
                }],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![TableCell {
                        source: None,
                        text: "alpha beta gamma delta".to_string(),
                        column_span: None,
                        row_span: None,
                        alignment: None,
                        rule_before_count: 0,
                        rule_after_count: 0,
                        cell_prefix: None,
                        cell_suffix: None,
                    }],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                ..PageDisplayListOptions::default()
            },
        );
        let vertical_rule_xs = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => {
                    Some((rect.x * 100.0).round() as i32)
                }
                _ => None,
            })
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(vertical_rule_xs.len(), 2, "{vertical_rule_xs:?}");
    }

    #[test]
    fn moves_a_table_as_a_unit_when_it_does_not_fit_the_page() {
        let source = SourceProvenance::file("main.tex", 0, 96);
        let document = DocumentIr::new(vec![
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "before-1\nbefore-2\nbefore-3\nbefore-4\nbefore-5".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            }),
            IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![TableColumnSpec {
                    alignment: TableColumnAlignment::Left,
                    rule_before: false,
                    rule_before_count: 0,
                    rule_after: false,
                    rule_after_count: 0,
                    separator_after: None,
                    width_pt_milli: Some(30_000),
                    cell_prefix: None,
                    cell_suffix: None,
                }],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![TableCell {
                        source: None,
                        text: "alpha beta gamma delta".to_string(),
                        column_span: None,
                        row_span: None,
                        alignment: None,
                        rule_before_count: 0,
                        rule_after_count: 0,
                        cell_prefix: None,
                        cell_suffix: None,
                    }],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            }),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 100.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let page_contains = |page_index: usize, needle: &str| {
            pages[page_index]
                .ops
                .iter()
                .any(|op| matches!(op, DrawOp::TextRun(run) if run.text.contains(needle)))
        };

        assert_eq!(pages.len(), 2);
        assert!(!page_contains(0, "alpha"));
        assert!(page_contains(1, "alpha"));
        assert!(page_contains(1, "delta"));
    }

    #[test]
    fn table_caption_follows_the_tabular_when_it_appears_later_in_source() {
        let table_source = SourceProvenance::file("main.tex", 10, 30);
        let caption_source = SourceProvenance::file("main.tex", 40, 60);
        let pages = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![TableColumnSpec {
                    alignment: TableColumnAlignment::Left,
                    rule_before: false,
                    rule_before_count: 0,
                    rule_after: false,
                    rule_after_count: 0,
                    separator_after: None,
                    width_pt_milli: None,
                    cell_prefix: None,
                    cell_suffix: None,
                }],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![TableCell {
                        source: None,
                        text: "cell".to_string(),
                        column_span: None,
                        row_span: None,
                        alignment: None,
                        rule_before_count: 0,
                        rule_after_count: 0,
                        cell_prefix: None,
                        cell_suffix: None,
                    }],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: Some("Table caption".to_string()),
                caption_source: Some(caption_source),
                source: table_source,
            })]),
            PageDisplayListOptions {
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let baseline = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text.contains(text) => Some(run.origin.y),
                _ => None,
            })
        };

        assert!(baseline("cell").unwrap() < baseline("Table caption").unwrap());
    }

    #[test]
    fn table_display_list_text_stretches_flexible_columns_to_table_width_spec() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabularx".to_string(),
                width_spec: Some("\\textwidth".to_string()),
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Paragraph,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "Alpha".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "Beta".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let line = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .find(|line| line.starts_with("Alpha") && line.contains("Beta"))
            .expect("stretched table row");

        assert!(line.chars().count() > "Alpha | Beta".chars().count());
    }

    #[test]
    fn parses_simple_table_width_dimexpr_specs() {
        let options = PageDisplayListOptions::default();
        let content_width_pt = options.page_width_pt - options.margin_left_pt * 2.0;
        let page = PageLengths {
            text_width_pt: content_width_pt,
            text_height_pt: 600.0,
            paper_width_pt: options.page_width_pt,
            paper_height_pt: options.page_height_pt,
        };

        assert_eq!(
            parse_table_width_spec_pt("\\textwidth", content_width_pt, page, &options),
            Some(content_width_pt)
        );
        assert_eq!(
            parse_table_width_spec_pt("0.5\\textheight", content_width_pt, page, &options),
            Some(300.0)
        );
        assert_eq!(
            parse_table_width_spec_pt(
                "\\dimexpr\\textwidth-36pt\\relax",
                content_width_pt,
                page,
                &options,
            ),
            Some(content_width_pt - 36.0)
        );
        assert_eq!(
            parse_table_width_spec_pt(
                "\\dimexpr\\textwidth-2\\tabcolsep\\relax",
                content_width_pt,
                page,
                &options,
            ),
            Some(content_width_pt - 12.0)
        );
    }

    /// Two columns of 230pt in a text block of 480pt by 600pt.
    fn two_column_pages(blocks: Vec<IrBlock>) -> Vec<PageDisplayList> {
        let mut document = DocumentIr::new(blocks);
        document.layout = Some(DocumentLayoutIntent {
            text_width_pt_milli: Some(480_000),
            ..DocumentLayoutIntent::default()
        });
        build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 612.0,
                page_height_pt: 792.0,
                margin_left_pt: 66.0,
                margin_top_pt: 96.0,
                margin_bottom_pt: 96.0,
                column_count: 2,
                column_gap_pt: 20.0,
                max_chars_per_line: usize::MAX,
                ..PageDisplayListOptions::default()
            },
        )
    }

    fn two_column_float(children: Vec<IrBlock>) -> IrBlock {
        IrBlock::Float(FloatBlock {
            kind: FloatKind::Figure,
            placement: FloatPlacement::Top,
            full_width: false,
            children,
            caption: Some("caption ".repeat(60)),
            caption_source: None,
            source: SourceProvenance::file("main.tex", 0, 64),
        })
    }

    fn two_column_minipage(height: Option<&str>, children: Vec<IrBlock>) -> IrBlock {
        IrBlock::LayoutContainer(LayoutContainerBlock {
            name: "minipage".to_string(),
            width_spec: "0.3\\textwidth".to_string(),
            alignment: None,
            height_spec: height.map(ToOwned::to_owned),
            inner_alignment: None,
            children,
            source: SourceProvenance::file("main.tex", 0, 64),
        })
    }

    fn sized_graphic(options: &str) -> IrBlock {
        IrBlock::Graphic(GraphicBlock {
            path: "plot.pdf".to_string(),
            options: Some(options.to_string()),
            page_selection: None,
            asset_format: None,
            asset_hash: None,
            asset_dimensions: Some(GraphicAssetDimensions {
                width_px: 100,
                height_px: 100,
                density: None,
                natural_width_pt_milli: Some(100_000),
                natural_height_pt_milli: Some(100_000),
            }),
            caption: None,
            caption_source: None,
            source: SourceProvenance::file("main.tex", 0, 64),
        })
    }

    fn image_sizes(pages: &[PageDisplayList]) -> Vec<(f32, f32)> {
        pages
            .iter()
            .flat_map(|page| &page.ops)
            .filter_map(|op| match op {
                DrawOp::Image(image) => Some((image.rect.width, image.rect.height)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn boxes_on_a_page_have_their_own_width() {
        let words = |prefix: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: format!("{prefix} ").repeat(60),
                    source: SourceProvenance::file("main.tex", 0, 64),
                }],
                source: SourceProvenance::file("main.tex", 0, 64),
            })
        };
        let pages = two_column_pages(vec![
            two_column_float(vec![
                sized_graphic("width=2\\linewidth"),
                two_column_minipage(None, vec![words("narrow")]),
            ]),
            words("body"),
        ]);
        let extent = |word: &str| {
            let (left, right) = pages[0]
                .ops
                .iter()
                .filter_map(|op| match op {
                    DrawOp::TextRun(run) if run.text.starts_with(word) => {
                        Some((run.origin.x, run.origin.x + run.approximate_advance_pt))
                    }
                    _ => None,
                })
                .fold((f32::MAX, f32::MIN), |(left, right), run| {
                    (left.min(run.0), right.max(run.1))
                });
            right - left
        };
        for (word, width) in [("body", 230.0), ("caption", 230.0), ("narrow", 144.0)] {
            assert!(
                (0.75 * width..=width + 0.01).contains(&extent(word)),
                "{word}: {} for {width}",
                extent(word)
            );
        }
        assert!((image_sizes(&pages)[0].0 - 230.0).abs() < 0.01);
    }

    #[test]
    fn lengths_of_the_page_keep_their_value_in_a_float() {
        for (options, size) in [
            ("width=0.25\\textwidth", 120.0),
            ("width=0.5\\linewidth", 115.0),
            ("width=0.5\\columnwidth", 115.0),
            ("height=0.1\\textheight", 60.0),
            ("height=0.1\\paperheight", 79.2),
            ("width=0.25\\paperwidth", 153.0),
        ] {
            let sizes = image_sizes(&two_column_pages(vec![
                sized_graphic(options),
                two_column_float(vec![sized_graphic(options)]),
            ]));
            assert_eq!(sizes.len(), 2);
            for (width, height) in sizes {
                assert!((width - size).abs() < 0.01, "{options}: {width}");
                assert!((height - size).abs() < 0.01, "{options}: {height}");
            }
        }
    }

    #[test]
    fn a_minipage_is_the_text_width_of_its_content() {
        let pages = two_column_pages(vec![two_column_float(vec![two_column_minipage(
            Some("0.5\\textheight"),
            vec![
                sized_graphic("width=0.5\\textwidth"),
                sized_graphic("height=0.1\\textheight"),
            ],
        )])]);
        let sizes = image_sizes(&pages);
        assert!((sizes[0].0 - 72.0).abs() < 0.01, "{sizes:?}");
        assert!((sizes[1].1 - 60.0).abs() < 0.01, "{sizes:?}");
        let caption_y = pages[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::TextRun(run) if run.text.starts_with("caption") => Some(run.origin.y),
                _ => None,
            })
            .expect("caption");
        assert!(caption_y > 96.0 + 300.0, "{caption_y}");
    }

    #[test]
    fn table_display_list_text_stretches_simple_dimexpr_width_specs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let build_line_len = |width_spec: Option<&str>| -> usize {
            let display_lists = build_page_display_lists(
                &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                    environment: "tabularx".to_string(),
                    width_spec: width_spec.map(ToOwned::to_owned),
                    columns: vec![
                        TableColumnSpec {
                            alignment: TableColumnAlignment::Left,
                            rule_before: false,
                            rule_before_count: 0,
                            rule_after: false,
                            rule_after_count: 0,
                            separator_after: None,
                            width_pt_milli: None,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableColumnSpec {
                            alignment: TableColumnAlignment::Paragraph,
                            rule_before: false,
                            rule_before_count: 0,
                            rule_after: false,
                            rule_after_count: 0,
                            separator_after: None,
                            width_pt_milli: None,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rows: vec![TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Alpha".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Beta".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    }],
                    caption: None,
                    caption_source: None,
                    source: source.clone(),
                })]),
                PageDisplayListOptions::default(),
            );
            display_lists[0]
                .ops
                .iter()
                .filter_map(|op| match op {
                    DrawOp::TextRun(run) => Some(run.text.as_str()),
                    _ => None,
                })
                .find(|line| line.starts_with("Alpha") && line.contains("Beta"))
                .expect("table row")
                .chars()
                .count()
        };

        let natural = build_line_len(None);
        let full = build_line_len(Some("\\textwidth"));
        let minus_absolute = build_line_len(Some("\\dimexpr\\textwidth-36pt\\relax"));
        let minus_register = build_line_len(Some("\\dimexpr\\textwidth-20\\tabcolsep\\relax"));

        assert!(minus_absolute > natural, "{natural} {minus_absolute}");
        assert!(minus_absolute < full, "{minus_absolute} {full}");
        assert!(minus_register > natural, "{natural} {minus_register}");
        assert!(minus_register < full, "{minus_register} {full}");
    }

    #[test]
    fn table_display_list_text_stretches_target_width_separators_when_no_flexible_columns() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular*".to_string(),
                width_spec: Some("120pt".to_string()),
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "Alpha".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "Beta".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let line = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .find(|line| line.starts_with("Alpha"))
            .expect("table row");

        assert!(line.chars().count() > "Alpha | Beta".chars().count());
        assert!(line.starts_with("Alpha | "), "{line:?}");
        assert!(line.ends_with("Beta"), "{line:?}");
    }

    #[test]
    fn table_display_list_textwidth_target_width_does_not_wrap_rows() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular*".to_string(),
                width_spec: Some("\\textwidth".to_string()),
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "Alpha".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "Beta".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let line = lines
            .iter()
            .find(|line| line.starts_with("Alpha"))
            .expect("table row");

        assert!(line.ends_with("Beta"), "{lines:?}");
        assert!(line.chars().count() > "Alpha | Beta".chars().count());
        assert!(
            !lines.iter().any(|line| *line == "Beta"),
            "target-width row wrapped: {lines:?}"
        );
    }

    #[test]
    fn resizebox_width_scales_oversized_full_width_table_without_wrapping() {
        let source = SourceProvenance::file("main.tex", 0, 96);
        let columns = (0..2)
            .map(|_| TableColumnSpec {
                alignment: TableColumnAlignment::Left,
                rule_before: false,
                rule_before_count: 0,
                rule_after: false,
                rule_after_count: 0,
                separator_after: None,
                width_pt_milli: None,
                cell_prefix: None,
                cell_suffix: None,
            })
            .collect();
        let cells = ["A".repeat(40), "B".repeat(40)]
            .into_iter()
            .map(|text| TableCell {
                source: None,
                text,
                column_span: None,
                row_span: None,
                alignment: None,
                rule_before_count: 0,
                rule_after_count: 0,
                cell_prefix: None,
                cell_suffix: None,
            })
            .collect();
        let options = PageDisplayListOptions {
            page_width_pt: 600.0,
            margin_left_pt: 50.0,
            column_count: 2,
            column_gap_pt: 20.0,
            body_font_size_pt: 10.0,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::FullWidthTable(TableBlock {
                environment: "tabular".to_string(),
                width_spec: Some("0.5\\textwidth".to_string()),
                columns,
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells,
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            options,
        );
        let row_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.contains('A') => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(row_runs.len(), 1, "scaled table row wrapped: {row_runs:?}");
        assert!(row_runs[0].size_pt < 10.0);
        assert!(row_runs[0].approximate_advance_pt <= 250.1);
        assert!(
            (row_runs[0].origin.x + row_runs[0].approximate_advance_pt / 2.0 - 300.0).abs() < 0.1
        );
    }

    #[test]
    fn wide_table_fallback_does_not_collapse_row_height() {
        let source = SourceProvenance::file("main.tex", 0, 96);
        let columns = (0..2)
            .map(|_| TableColumnSpec {
                alignment: TableColumnAlignment::Left,
                rule_before: false,
                rule_before_count: 0,
                rule_after: false,
                rule_after_count: 0,
                separator_after: None,
                width_pt_milli: None,
                cell_prefix: None,
                cell_suffix: None,
            })
            .collect::<Vec<_>>();
        let row = |prefix: char| TableRow {
            source: None,
            rule_above: false,
            partial_rules_above: Vec::new(),
            cells: [prefix.to_string().repeat(20), prefix.to_string().repeat(20)]
                .into_iter()
                .map(|text| TableCell {
                    source: None,
                    text,
                    column_span: None,
                    row_span: None,
                    alignment: None,
                    rule_before_count: 0,
                    rule_after_count: 0,
                    cell_prefix: None,
                    cell_suffix: None,
                })
                .collect(),
            rule_below: false,
            partial_rules_below: Vec::new(),
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns,
                rows: vec![row('A'), row('B')],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let baselines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.contains('A') || run.text.contains('B') => {
                    Some(run.origin.y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(baselines.len(), 2, "{baselines:?}");
        assert!(
            baselines[1] - baselines[0] >= 10.7,
            "wide fallback table rows were vertically compressed: {baselines:?}"
        );
    }

    #[test]
    fn cvpr_tables_apply_profile_row_stretch() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let row = |text: &str| TableRow {
            source: None,
            rule_above: false,
            partial_rules_above: Vec::new(),
            cells: vec![TableCell {
                source: None,
                text: text.to_string(),
                column_span: None,
                row_span: None,
                alignment: None,
                rule_before_count: 0,
                rule_after_count: 0,
                cell_prefix: None,
                cell_suffix: None,
            }],
            rule_below: false,
            partial_rules_below: Vec::new(),
        };
        let mut document = DocumentIr::new(vec![IrBlock::Table(TableBlock {
            environment: "tabular".to_string(),
            width_spec: None,
            columns: vec![TableColumnSpec {
                alignment: TableColumnAlignment::Left,
                rule_before: false,
                rule_before_count: 0,
                rule_after: false,
                rule_after_count: 0,
                separator_after: None,
                width_pt_milli: None,
                cell_prefix: None,
                cell_suffix: None,
            }],
            rows: vec![row("first"), row("second")],
            caption: None,
            caption_source: None,
            source,
        })]);
        document.layout = Some(DocumentLayoutIntent {
            profile: Some("cvpr".to_string()),
            ..DocumentLayoutIntent::default()
        });
        let display_lists = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let baselines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if matches!(run.text.as_str(), "first" | "second") => {
                    Some(run.origin.y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(baselines, [10.0, 21.0]);
    }

    #[test]
    fn resizebox_table_uses_proportional_vertical_scale() {
        let source = SourceProvenance::file("main.tex", 0, 96);
        let columns = (0..2)
            .map(|_| TableColumnSpec {
                alignment: TableColumnAlignment::Left,
                rule_before: false,
                rule_before_count: 0,
                rule_after: false,
                rule_after_count: 0,
                separator_after: None,
                width_pt_milli: None,
                cell_prefix: None,
                cell_suffix: None,
            })
            .collect::<Vec<_>>();
        let row = |prefix: char| TableRow {
            source: None,
            rule_above: false,
            partial_rules_above: Vec::new(),
            cells: [prefix.to_string().repeat(40), prefix.to_string().repeat(40)]
                .into_iter()
                .map(|text| TableCell {
                    source: None,
                    text,
                    column_span: None,
                    row_span: None,
                    alignment: None,
                    rule_before_count: 0,
                    rule_after_count: 0,
                    cell_prefix: None,
                    cell_suffix: None,
                })
                .collect(),
            rule_below: false,
            partial_rules_below: Vec::new(),
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::FullWidthTable(TableBlock {
                environment: "tabular".to_string(),
                width_spec: Some("0.5\\textwidth".to_string()),
                columns,
                rows: vec![row('A'), row('B')],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 600.0,
                margin_left_pt: 50.0,
                body_font_size_pt: 10.0,
                line_height_pt: 12.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let baselines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.contains('A') || run.text.contains('B') => {
                    Some(run.origin.y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(!baselines.is_empty(), "{baselines:?}");
        assert!(
            baselines.windows(2).all(|pair| pair[1] - pair[0] >= 7.0),
            "resizebox fallback used monospaced width scale vertically: {baselines:?}"
        );
    }

    #[test]
    fn resizebox_exact_fit_does_not_emit_blank_table_lines() {
        let source = SourceProvenance::file("main.tex", 0, 96);
        let first_row = "A".repeat(40);
        let second_row = "B".repeat(40);
        let make_cell = |text: String| TableCell {
            source: None,
            text,
            column_span: None,
            row_span: None,
            alignment: None,
            rule_before_count: 0,
            rule_after_count: 0,
            cell_prefix: None,
            cell_suffix: None,
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: Some("0.5\\linewidth".to_string()),
                columns: vec![TableColumnSpec {
                    alignment: TableColumnAlignment::Left,
                    rule_before: false,
                    rule_before_count: 0,
                    rule_after: false,
                    rule_after_count: 0,
                    separator_after: None,
                    width_pt_milli: None,
                    cell_prefix: None,
                    cell_suffix: None,
                }],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: true,
                        partial_rules_above: Vec::new(),
                        cells: vec![make_cell(first_row.clone())],
                        rule_below: true,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![make_cell(second_row.clone())],
                        rule_below: true,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 600.0,
                margin_left_pt: 50.0,
                column_count: 2,
                column_gap_pt: 20.0,
                body_font_size_pt: 10.0,
                ..PageDisplayListOptions::default()
            },
        );
        let table_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.size_pt < 10.0 => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            table_runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<Vec<_>>(),
            vec![first_row.as_str(), second_row.as_str()]
        );
        assert!((table_runs[1].origin.y - table_runs[0].origin.y - 9.333_334).abs() < 0.001);
    }

    #[test]
    fn table_display_list_emits_vertical_rule_ops_from_column_specs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: true,
                        rule_before_count: 1,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "1".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "22".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(vertical_rules.len(), 3, "{vertical_rules:?}");
        assert!(
            vertical_rules
                .iter()
                .all(|rule| (rule.height - 28.0).abs() < 0.001),
            "{vertical_rules:?}"
        );
        assert!(lines.contains(&"A    1"), "{lines:?}");
        assert!(lines.contains(&"B   22"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains('|')), "{lines:?}");
    }

    #[test]
    fn table_display_list_vertical_rules_span_horizontal_rule_rows() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: true,
                        rule_before_count: 1,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: true,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "A".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "1".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: true,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let horizontal_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.width > rect.height => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(horizontal_rules.len(), 2, "{horizontal_rules:?}");
        assert_eq!(vertical_rules.len(), 3, "{vertical_rules:?}");
        let top_rule_y = horizontal_rules
            .iter()
            .map(|rule| rule.y)
            .fold(f32::INFINITY, f32::min);
        let bottom_rule_bottom = horizontal_rules
            .iter()
            .map(|rule| rule.y + rule.height)
            .fold(0.0, f32::max);
        assert!(
            vertical_rules
                .iter()
                .all(|rule| (rule.y - top_rule_y).abs() < 0.001
                    && (rule.y + rule.height - bottom_rule_bottom).abs() < 0.001),
            "{vertical_rules:?} {horizontal_rules:?}"
        );
        assert!(
            vertical_rules
                .iter()
                .all(|rule| rule.height < 16.0 && rule.height > 14.0),
            "{vertical_rules:?}"
        );
        assert!(lines.contains(&"A   1"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains('|')), "{lines:?}");
    }

    #[test]
    fn table_display_list_vertical_rules_keep_internal_horizontal_rule_connections() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: true,
                        rule_before_count: 1,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: true,
                        rule_after_count: 1,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "1".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: true,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "22".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let horizontal_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.width > rect.height => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(horizontal_rules.len(), 1, "{horizontal_rules:?}");
        assert_eq!(vertical_rules.len(), 3, "{vertical_rules:?}");
        assert!(
            vertical_rules
                .iter()
                .all(|rule| (rule.height - 28.0).abs() < 0.001),
            "{vertical_rules:?}"
        );
    }

    #[test]
    fn table_display_list_partial_rule_limits_vertical_rule_stubs_to_span() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let cell = |text: &str| TableCell {
            source: None,
            text: text.to_string(),
            column_span: None,
            row_span: None,
            alignment: None,
            rule_before_count: 0,
            rule_after_count: 0,
            cell_prefix: None,
            cell_suffix: None,
        };
        let column = |alignment| TableColumnSpec {
            alignment,
            rule_before: true,
            rule_before_count: 1,
            rule_after: true,
            rule_after_count: 1,
            separator_after: None,
            width_pt_milli: None,
            cell_prefix: None,
            cell_suffix: None,
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    column(TableColumnAlignment::Left),
                    column(TableColumnAlignment::Center),
                    column(TableColumnAlignment::Right),
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![cell("A"), cell("B"), cell("C")],
                        rule_below: false,
                        partial_rules_below: vec![TableRuleSpan {
                            start_column: 1,
                            end_column: 2,
                            trim_start: false,
                            trim_end: false,
                            trim_start_pt_milli: None,
                            trim_end_pt_milli: None,
                        }],
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![cell("D"), cell("E"), cell("F")],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let horizontal_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.width > rect.height => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(horizontal_rules.len(), 1, "{horizontal_rules:?}");
        let horizontal_rule = horizontal_rules[0];
        let overlapping_vertical_rules = vertical_rules
            .iter()
            .filter(|rule| {
                rule.y <= horizontal_rule.y + horizontal_rule.height + 0.01
                    && rule.y + rule.height >= horizontal_rule.y - 0.01
                    && rule.x >= horizontal_rule.x - 0.01
                    && rule.x <= horizontal_rule.x + horizontal_rule.width + 0.01
            })
            .collect::<Vec<_>>();

        assert_eq!(
            overlapping_vertical_rules.len(),
            2,
            "{overlapping_vertical_rules:?} {horizontal_rule:?}"
        );
        assert!(
            overlapping_vertical_rules.iter().all(|rule| {
                rule.x >= horizontal_rule.x - 0.01
                    && rule.x <= horizontal_rule.x + horizontal_rule.width + 0.01
            }),
            "{overlapping_vertical_rules:?} {horizontal_rule:?}"
        );
    }

    #[test]
    fn table_display_list_trimmed_partial_rule_omits_trimmed_side_vertical_rule_stubs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let cell = |text: &str| TableCell {
            source: None,
            text: text.to_string(),
            column_span: None,
            row_span: None,
            alignment: None,
            rule_before_count: 0,
            rule_after_count: 0,
            cell_prefix: None,
            cell_suffix: None,
        };
        let column = |alignment| TableColumnSpec {
            alignment,
            rule_before: true,
            rule_before_count: 1,
            rule_after: true,
            rule_after_count: 1,
            separator_after: None,
            width_pt_milli: None,
            cell_prefix: None,
            cell_suffix: None,
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    column(TableColumnAlignment::Left),
                    column(TableColumnAlignment::Center),
                    column(TableColumnAlignment::Right),
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![cell("A"), cell("B"), cell("C")],
                        rule_below: false,
                        partial_rules_below: vec![TableRuleSpan {
                            start_column: 0,
                            end_column: 1,
                            trim_start: true,
                            trim_end: true,
                            trim_start_pt_milli: None,
                            trim_end_pt_milli: None,
                        }],
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![cell("D"), cell("E"), cell("F")],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let horizontal_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.width > rect.height => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(horizontal_rules.len(), 1, "{horizontal_rules:?}");
        let horizontal_rule = horizontal_rules[0];
        let overlapping_vertical_rules = vertical_rules
            .iter()
            .filter(|rule| {
                rule.y <= horizontal_rule.y + horizontal_rule.height + 0.01
                    && rule.y + rule.height >= horizontal_rule.y - 0.01
                    && rule.x >= horizontal_rule.x - 0.01
                    && rule.x <= horizontal_rule.x + horizontal_rule.width + 0.01
            })
            .collect::<Vec<_>>();

        assert_eq!(
            overlapping_vertical_rules.len(),
            1,
            "{overlapping_vertical_rules:?} {horizontal_rule:?}"
        );
        assert!(
            overlapping_vertical_rules.iter().all(|rule| {
                rule.x >= horizontal_rule.x - 0.01
                    && rule.x <= horizontal_rule.x + horizontal_rule.width + 0.01
            }),
            "{overlapping_vertical_rules:?} {horizontal_rule:?}"
        );
    }

    #[test]
    fn table_display_list_emits_repeated_vertical_rule_ops_from_column_specs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: true,
                        rule_before_count: 2,
                        rule_after: true,
                        rule_after_count: 2,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Right,
                        rule_before: true,
                        rule_before_count: 2,
                        rule_after: true,
                        rule_after_count: 2,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![TableRow {
                    source: None,
                    rule_above: false,
                    partial_rules_above: Vec::new(),
                    cells: vec![
                        TableCell {
                            source: None,
                            text: "A".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                        TableCell {
                            source: None,
                            text: "1".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        },
                    ],
                    rule_below: false,
                    partial_rules_below: Vec::new(),
                }],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let vertical_rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) if rect.height > rect.width => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(vertical_rules.len(), 6, "{vertical_rules:?}");
        assert!(lines.contains(&"A   1"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains('|')), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_renders_horizontal_rules() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: true,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Head".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Value".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: true,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: true,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(
            !lines.iter().any(|line| line.contains("------------")),
            "{lines:?}"
        );
        assert!(lines.contains(&"Head | Value"), "{lines:?}");
        assert!(lines.contains(&"A    | B"), "{lines:?}");
        let row_origins = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !run.text.is_empty() => {
                    Some((run.text.as_str(), run.origin))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let head_y = row_origins
            .iter()
            .find_map(|(text, origin)| (*text == "Head | Value").then_some(origin.y))
            .expect("header row origin");
        let body_y = row_origins
            .iter()
            .find_map(|(text, origin)| (*text == "A    | B").then_some(origin.y))
            .expect("body row origin");
        assert!((body_y - head_y - 14.0).abs() < 0.001, "{row_origins:?}");
        let rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rules.len(), 3, "{rules:?}");
        assert!(rules.iter().all(|rule| rule.width > 70.0), "{rules:?}");
    }

    #[test]
    fn table_display_list_text_renders_partial_horizontal_rules() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Head".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Value".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Tail".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: vec![TableRuleSpan {
                            start_column: 1,
                            end_column: 2,
                            trim_start: false,
                            trim_end: false,
                            trim_start_pt_milli: None,
                            trim_end_pt_milli: None,
                        }],
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "C".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"Head | Value | Tail"), "{lines:?}");
        assert!(
            !lines
                .iter()
                .any(|line| line.contains(".......") || line.contains("------------")),
            "{lines:?}"
        );
        assert!(lines.contains(&"A    | B     | C"), "{lines:?}");
        let rules = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Rule(rect) => Some(rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rules.len(), 1, "{rules:?}");
        assert!(rules[0].x > PageDisplayListOptions::default().margin_left_pt);
    }

    #[test]
    fn table_display_list_partial_rule_uses_pt_trim_lengths() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let build = |trim_start_pt_milli: Option<u32>, trim_end_pt_milli: Option<u32>| {
            build_page_display_lists(
                &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                    environment: "tabular".to_string(),
                    width_spec: None,
                    columns: Vec::new(),
                    rows: vec![
                        TableRow {
                            source: None,
                            rule_above: false,
                            partial_rules_above: Vec::new(),
                            cells: vec![
                                TableCell {
                                    source: None,
                                    text: "Head".to_string(),
                                    column_span: None,
                                    row_span: None,
                                    alignment: None,
                                    rule_before_count: 0,
                                    rule_after_count: 0,
                                    cell_prefix: None,
                                    cell_suffix: None,
                                },
                                TableCell {
                                    source: None,
                                    text: "Value".to_string(),
                                    column_span: None,
                                    row_span: None,
                                    alignment: None,
                                    rule_before_count: 0,
                                    rule_after_count: 0,
                                    cell_prefix: None,
                                    cell_suffix: None,
                                },
                            ],
                            rule_below: false,
                            partial_rules_below: vec![TableRuleSpan {
                                start_column: 0,
                                end_column: 1,
                                trim_start: trim_start_pt_milli.is_some(),
                                trim_end: trim_end_pt_milli.is_some(),
                                trim_start_pt_milli,
                                trim_end_pt_milli,
                            }],
                        },
                        TableRow {
                            source: None,
                            rule_above: false,
                            partial_rules_above: Vec::new(),
                            cells: vec![
                                TableCell {
                                    source: None,
                                    text: "A".to_string(),
                                    column_span: None,
                                    row_span: None,
                                    alignment: None,
                                    rule_before_count: 0,
                                    rule_after_count: 0,
                                    cell_prefix: None,
                                    cell_suffix: None,
                                },
                                TableCell {
                                    source: None,
                                    text: "B".to_string(),
                                    column_span: None,
                                    row_span: None,
                                    alignment: None,
                                    rule_before_count: 0,
                                    rule_after_count: 0,
                                    cell_prefix: None,
                                    cell_suffix: None,
                                },
                            ],
                            rule_below: false,
                            partial_rules_below: Vec::new(),
                        },
                    ],
                    caption: None,
                    caption_source: None,
                    source: source.clone(),
                })]),
                PageDisplayListOptions::default(),
            )
        };
        let untrimmed = build(None, None);
        let trimmed = build(Some(2_500), Some(4_000));
        let horizontal_rule = |display_lists: &[tex_render_model::PageDisplayList]| {
            display_lists[0]
                .ops
                .iter()
                .find_map(|op| match op {
                    DrawOp::Rule(rect) if rect.width > rect.height => Some(rect.to_owned()),
                    _ => None,
                })
                .expect("horizontal partial rule")
        };
        let untrimmed_rule = horizontal_rule(&untrimmed);
        let trimmed_rule = horizontal_rule(&trimmed);
        let untrimmed_end = untrimmed_rule.x + untrimmed_rule.width;
        let trimmed_end = trimmed_rule.x + trimmed_rule.width;

        assert!(
            ((trimmed_rule.x - untrimmed_rule.x) - 2.5).abs() <= 0.01,
            "{trimmed_rule:?} {untrimmed_rule:?}"
        );
        assert!(
            ((untrimmed_end - trimmed_end) - 4.0).abs() <= 0.01,
            "{trimmed_rule:?} {untrimmed_rule:?}"
        );
    }

    #[test]
    fn table_display_list_text_uses_multicolumn_spans() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Wide".to_string(),
                                column_span: Some(2),
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Tail".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "B".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "C".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"Wide  | Tail"), "{lines:?}");
        assert!(lines.contains(&"A | B | C"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_uses_visible_separator_widths_inside_multicolumn_spans() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: vec![
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: Some("------".to_string()),
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                    TableColumnSpec {
                        alignment: TableColumnAlignment::Left,
                        rule_before: false,
                        rule_before_count: 0,
                        rule_after: false,
                        rule_after_count: 0,
                        separator_after: None,
                        width_pt_milli: None,
                        cell_prefix: None,
                        cell_suffix: None,
                    },
                ],
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Wide".to_string(),
                                column_span: Some(2),
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Tail".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Alpha".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Beta".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "Tail".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"Wide            | Tail"), "{lines:?}");
        assert!(lines.contains(&"Alpha------Beta | Tail"), "{lines:?}");
    }

    #[test]
    fn table_display_list_text_offsets_cells_below_multirow_spans() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Table(TableBlock {
                environment: "tabular".to_string(),
                width_spec: None,
                columns: Vec::new(),
                rows: vec![
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![
                            TableCell {
                                source: None,
                                text: "Span".to_string(),
                                column_span: None,
                                row_span: Some(2),
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                            TableCell {
                                source: None,
                                text: "A".to_string(),
                                column_span: None,
                                row_span: None,
                                alignment: None,
                                rule_before_count: 0,
                                rule_after_count: 0,
                                cell_prefix: None,
                                cell_suffix: None,
                            },
                        ],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                    TableRow {
                        source: None,
                        rule_above: false,
                        partial_rules_above: Vec::new(),
                        cells: vec![TableCell {
                            source: None,
                            text: "B".to_string(),
                            column_span: None,
                            row_span: None,
                            alignment: None,
                            rule_before_count: 0,
                            rule_after_count: 0,
                            cell_prefix: None,
                            cell_suffix: None,
                        }],
                        rule_below: false,
                        partial_rules_below: Vec::new(),
                    },
                ],
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let lines = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(lines.contains(&"Span | A"), "{lines:?}");
        assert!(lines.contains(&"     | B"), "{lines:?}");
    }

    #[test]
    fn page_source_spans_include_expansion_stack_frames() {
        let call_span = SourceSpan {
            path: "main.tex".into(),
            start_utf8: 0,
            end_utf8: 9,
        };
        let definition_span = SourceSpan {
            path: "macros.tex".into(),
            start_utf8: 12,
            end_utf8: 40,
        };
        let source = SourceProvenance::file("main.tex", 20, 24).with_expansion_frame(
            tex_render_model::ExpansionFrame {
                call_span: ProvenanceSpan::File(call_span.clone()),
                definition_span: Some(ProvenanceSpan::File(definition_span.clone())),
                command_name: Some("mytext".to_string()),
            },
        );
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "Text".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert!(display_lists[0].source_spans.contains(&call_span));
        assert!(display_lists[0].source_spans.contains(&definition_span));
    }

    #[test]
    fn graphic_source_spans_include_expansion_stack_frames() {
        let call_span = SourceSpan {
            path: "main.tex".into(),
            start_utf8: 0,
            end_utf8: 18,
        };
        let definition_span = SourceSpan {
            path: "macros.tex".into(),
            start_utf8: 10,
            end_utf8: 52,
        };
        let source = SourceProvenance::file("main.tex", 24, 42).with_expansion_frame(
            tex_render_model::ExpansionFrame {
                call_span: ProvenanceSpan::File(call_span.clone()),
                definition_span: Some(ProvenanceSpan::File(definition_span.clone())),
                command_name: Some("mygraphic".to_string()),
            },
        );
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.pdf".to_string(),
                options: None,
                page_selection: None,
                asset_format: None,
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert!(display_lists[0].source_spans.contains(&call_span));
        assert!(display_lists[0].source_spans.contains(&definition_span));
    }

    #[test]
    fn text_runs_include_approximate_text_clusters() {
        let source = SourceProvenance::file("main.tex", 0, 3);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "aé".to_string(),
                    source,
                }],
                source: SourceProvenance::file("main.tex", 0, 3),
            })]),
            PageDisplayListOptions::default(),
        );

        let run = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .expect("text run");

        assert_eq!(
            run.clusters.clone(),
            Some(vec![
                TextCluster {
                    text_start_utf8: 0,
                    text_end_utf8: 1,
                    glyph_start: 0,
                    glyph_end: 1,
                },
                TextCluster {
                    text_start_utf8: 1,
                    text_end_utf8: 3,
                    glyph_start: 1,
                    glyph_end: 2,
                }
            ])
        );
    }

    #[test]
    fn text_run_advances_use_basic_font_metrics() {
        let source = SourceProvenance::file("main.tex", 0, 7);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "WWW".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "iii".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions::default(),
        );

        let advances = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "WWW" || run.text == "iii" => {
                    Some((run.text.as_str(), run.approximate_advance_pt))
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        let wide = advances
            .iter()
            .find_map(|(text, advance)| (*text == "WWW").then_some(*advance))
            .expect("wide advance");
        let narrow = advances
            .iter()
            .find_map(|(text, advance)| (*text == "iii").then_some(*advance))
            .expect("narrow advance");
        assert!(wide > narrow, "wide={wide} narrow={narrow}");
    }

    #[test]
    fn text_run_segmentation_affects_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 2);
        let combined = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "Wi".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let split = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: "W".to_string(),
                        source: source.clone(),
                    },
                    InlineNode::Text {
                        text: "i".to_string(),
                        source: source.clone(),
                    },
                ],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_ne!(combined[0].content_hash, split[0].content_hash);
        assert_ne!(combined[0].page_id, split[0].page_id);
    }

    #[test]
    fn page_hashes_differ_from_those_of_an_earlier_page_writer() {
        let source = SourceProvenance::file("main.tex", 0, 9);
        let pages = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "two words".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        // This is the hash from when the PDF of the same display list had a
        // glyph for the space. A build directory can still have that file.
        assert_ne!(
            pages[0].content_hash,
            "2e40372c222f0a40f760bc49f9ba775072ec889fe9e5a7fb11044029c374493a"
        );
    }

    #[test]
    fn page_ids_use_content_occurrence_not_absolute_page_index() {
        let paragraph = |text: &str, start_utf8: u32| {
            let source =
                SourceProvenance::file("main.tex", start_utf8, start_utf8 + text.len() as u32);
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source,
            })
        };
        let options = PageDisplayListOptions {
            page_height_pt: 36.0,
            margin_top_pt: 4.0,
            margin_bottom_pt: 4.0,
            line_height_pt: 10.0,
            block_gap_pt: 10.0,
            ..PageDisplayListOptions::default()
        };

        let original = build_page_display_lists(
            &DocumentIr::new(vec![
                paragraph("first", 0),
                paragraph("tail", 10),
                paragraph("duplicate", 20),
                paragraph("duplicate", 30),
            ]),
            options.clone(),
        );
        let shifted = build_page_display_lists(
            &DocumentIr::new(vec![
                paragraph("first", 0),
                paragraph("inserted", 40),
                paragraph("tail", 10),
                paragraph("duplicate", 20),
                paragraph("duplicate", 30),
            ]),
            options,
        );

        assert_eq!(original.len(), 4);
        assert_eq!(shifted.len(), 5);

        let original_tail = original
            .iter()
            .find(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::TextRun(run) if run.text == "tail"
                    )
                })
            })
            .expect("original tail page");
        let shifted_tail = shifted
            .iter()
            .find(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::TextRun(run) if run.text == "tail"
                    )
                })
            })
            .expect("shifted tail page");
        assert_eq!(original_tail.content_hash, shifted_tail.content_hash);
        assert_eq!(original_tail.page_id, shifted_tail.page_id);

        let original_duplicates = original
            .iter()
            .filter(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::TextRun(run) if run.text == "duplicate"
                    )
                })
            })
            .collect::<Vec<_>>();
        let shifted_duplicates = shifted
            .iter()
            .filter(|page| {
                page.ops.iter().any(|op| {
                    matches!(
                        op,
                        DrawOp::TextRun(run) if run.text == "duplicate"
                    )
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(original_duplicates.len(), 2);
        assert_eq!(shifted_duplicates.len(), 2);
        assert_eq!(
            original_duplicates[0].content_hash,
            original_duplicates[1].content_hash
        );
        assert_ne!(
            original_duplicates[0].page_id,
            original_duplicates[1].page_id
        );
        assert_eq!(
            original_duplicates[0].page_id,
            shifted_duplicates[0].page_id
        );
        assert_eq!(
            original_duplicates[1].page_id,
            shifted_duplicates[1].page_id
        );
    }

    #[test]
    fn preserves_inline_node_sources_in_text_runs() {
        let text_source = SourceProvenance::file("main.tex", 0, 4);
        let reference_source = SourceProvenance::file("main.tex", 9, 18);
        let citation_source = SourceProvenance::file("main.tex", 30, 33);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: "See ".to_string(),
                        source: text_source,
                    },
                    InlineNode::Reference(ReferenceInline {
                        keys: vec!["sec:intro".to_string()],
                        command: "ref".to_string(),
                        resolved_target: Some("1".to_string()),
                        display_text: "1".to_string(),
                        source: reference_source,
                    }),
                    InlineNode::Text {
                        text: " and ".to_string(),
                        source: SourceProvenance::file("main.tex", 19, 24),
                    },
                    InlineNode::Citation(CitationInline {
                        keys: vec!["key".to_string()],
                        style_hint: CitationStyleHint::Parenthetical,
                        resolved_label: Some("[7]".to_string()),
                        display_text: "[7]".to_string(),
                        source: citation_source,
                    }),
                    InlineNode::Text {
                        text: ".".to_string(),
                        source: SourceProvenance::file("main.tex", 35, 36),
                    },
                ],
                source: SourceProvenance::file("main.tex", 0, 36),
            })]),
            PageDisplayListOptions::default(),
        );

        let text_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(text_runs.iter().any(|run| {
            run.text == "1"
                && matches!(
                    &run.source.primary,
                    tex_render_model::ProvenanceSpan::File(span)
                        if span.start_utf8 == 9 && span.end_utf8 == 18
                )
        }));
        assert!(text_runs.iter().any(|run| {
            run.text == "[7]"
                && matches!(
                        &run.source.primary,
                        tex_render_model::ProvenanceSpan::File(span)
                            if span.start_utf8 == 30 && span.end_utf8 == 33
                )
        }));
    }

    #[test]
    fn wrapped_lines_do_not_start_with_interword_space() {
        let source = SourceProvenance::file("main.tex", 0, 22);
        let options = PageDisplayListOptions {
            max_chars_per_line: 10,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: "alpha".to_string(),
                        source: source.clone(),
                    },
                    InlineNode::Space {
                        source: source.clone(),
                    },
                    InlineNode::Text {
                        text: "beta".to_string(),
                        source: source.clone(),
                    },
                    InlineNode::Space {
                        source: source.clone(),
                    },
                    InlineNode::Text {
                        text: "gamma".to_string(),
                        source: source.clone(),
                    },
                ],
                source,
            })]),
            options.clone(),
        );

        let gamma = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "gamma" => Some(run),
            _ => None,
        });
        assert_eq!(gamma.map(|run| run.origin.x), Some(options.margin_left_pt));
    }

    #[test]
    fn wrapped_lines_prefer_word_boundaries() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let options = PageDisplayListOptions {
            max_chars_per_line: 8,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "alpha beta".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let text_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some((run.text.as_str(), run.origin.x)),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            text_runs,
            vec![
                ("alpha ", options.margin_left_pt),
                ("beta", options.margin_left_pt),
            ]
        );
    }

    #[test]
    fn width_wrapping_moves_a_complete_word_to_the_next_line() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let options = PageDisplayListOptions {
            page_width_pt: 60.0,
            margin_left_pt: 10.0,
            max_chars_per_line: 100,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "alpha beta".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let text_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some((run.text.as_str(), run.origin.x)),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            text_runs,
            vec![
                ("alpha ", options.margin_left_pt),
                ("beta", options.margin_left_pt),
            ]
        );
    }

    #[test]
    fn paragraph_breaker_justifies_nonfinal_lines_and_keeps_the_last_line_ragged() {
        let text = "alpha alpha alpha alpha alpha alpha alpha tail";
        let source = SourceProvenance::file("main.tex", 0, text.len() as u32);
        let font = FontRequest {
            family: FontFamilyRequest::Serif,
            series: FontSeries::Regular,
            shape: FontShape::Upright,
            size_pt: 11.0,
            role: FontRole::Body,
        };
        let line_width_pt = text_advance_pt("alpha alpha alpha", &font, 11.0) + 2.0;
        let options = PageDisplayListOptions {
            page_width_pt: line_width_pt + 20.0,
            margin_left_pt: 10.0,
            max_chars_per_line: usize::MAX,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let text_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !run.text.is_empty() => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();
        let first_baseline = text_runs[0].origin.y;
        let first_line_end = text_runs
            .iter()
            .take_while(|run| (run.origin.y - first_baseline).abs() < 0.01)
            .map(|run| run.origin.x + run.approximate_advance_pt)
            .fold(options.margin_left_pt, f32::max);
        let last_baseline = text_runs.last().unwrap().origin.y;
        let last_line_end = text_runs
            .iter()
            .filter(|run| (run.origin.y - last_baseline).abs() < 0.01)
            .map(|run| run.origin.x + run.approximate_advance_pt)
            .fold(options.margin_left_pt, f32::max);
        let target_end = options.page_width_pt - options.margin_left_pt;

        assert!(last_baseline > first_baseline);
        assert!(
            (first_line_end - target_end).abs() < 0.02,
            "first line ended at {first_line_end}, expected {target_end}: {text_runs:?}"
        );
        assert!(last_line_end < target_end - 1.0);
    }

    #[test]
    fn paragraph_breaker_preserves_source_on_discretionary_hyphens() {
        let source = SourceProvenance::file("main.tex", 17, 26);
        let font = FontRequest {
            family: FontFamilyRequest::Serif,
            series: FontSeries::Regular,
            shape: FontShape::Upright,
            size_pt: 11.0,
            role: FontRole::Body,
        };
        let line_width_pt =
            text_advance_pt("exten", &font, 11.0) + text_advance_pt("-", &font, 11.0);
        let options = PageDisplayListOptions {
            page_width_pt: line_width_pt + 20.0,
            margin_left_pt: 10.0,
            max_chars_per_line: usize::MAX,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "extensive".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })]),
            options,
        );

        let hyphen = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "-" => Some(run),
            _ => None,
        });

        assert!(
            matches!(
                hyphen.map(|run| &run.source.primary),
                Some(ProvenanceSpan::File(span))
                    if span.start_utf8 == 17 && span.end_utf8 == 26
            ),
            "missing source-preserving discretionary hyphen: {:?}",
            display_lists[0].ops
        );
    }

    #[test]
    fn footnotes_render_below_body_text_with_a_superscript_reference() {
        let source = SourceProvenance::file("main.tex", 0, 40);
        let mut document = DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
            content: vec![
                InlineNode::Text {
                    text: "Before".to_string(),
                    source: source.clone(),
                },
                InlineNode::FootnoteAnchor(FootnoteAnchor {
                    note_id: 7,
                    marker: "1".to_string(),
                    draw_reference: true,
                    source: source.clone(),
                }),
                InlineNode::Space {
                    source: source.clone(),
                },
                InlineNode::Text {
                    text: "after.".to_string(),
                    source: source.clone(),
                },
            ],
            source: source.clone(),
        })]);
        document.footnotes.push(FootnoteIr {
            note_id: 7,
            marker: "1".to_string(),
            command: FootnoteCommandKind::Footnote,
            content: vec![
                InlineNode::Text {
                    text: "Note body.".to_string(),
                    source: source.clone(),
                },
                InlineNode::LineBreak {
                    source: source.clone(),
                },
                InlineNode::Text {
                    text: "Next line.".to_string(),
                    source: source.clone(),
                },
            ],
            source,
        });
        let options = PageDisplayListOptions {
            page_width_pt: 200.0,
            page_height_pt: 120.0,
            margin_left_pt: 10.0,
            margin_top_pt: 10.0,
            margin_bottom_pt: 10.0,
            body_font_size_pt: 10.0,
            line_height_pt: 14.0,
            max_chars_per_line: usize::MAX,
            ..PageDisplayListOptions::default()
        };
        let pages = build_page_display_lists(&document, options);
        let marker = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "1" => Some(run),
            _ => None,
        });
        let line = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run),
                _ => None,
            })
        };

        let marker = marker.expect("footnote reference marker");
        let note = line("Note body.").expect("footnote body");
        let next = line("Next line.").expect("second line of the footnote");
        assert!(marker.size_pt < 10.0);
        assert!(marker.origin.y < 10.0);
        assert!(note.origin.y > 70.0);
        assert!(next.origin.y > note.origin.y);
        assert!(pages[0].ops.iter().any(|op| matches!(op, DrawOp::Rule(_))));
    }

    #[test]
    fn notes_of_floats_and_containers_render_inside_them() {
        let source = SourceProvenance::file("main.tex", 0, 40);
        let anchored = |text: &str, note_id: u64| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: text.to_string(),
                        source: source.clone(),
                    },
                    InlineNode::FootnoteAnchor(FootnoteAnchor {
                        note_id,
                        marker: note_id.to_string(),
                        draw_reference: true,
                        source: source.clone(),
                    }),
                ],
                source: source.clone(),
            })
        };
        let container = IrBlock::LayoutContainer(LayoutContainerBlock {
            name: "minipage".to_string(),
            width_spec: "\\linewidth".to_string(),
            alignment: None,
            height_spec: None,
            inner_alignment: None,
            children: vec![anchored("Inner", 1)],
            source: source.clone(),
        });
        let mut document = DocumentIr::new(vec![
            IrBlock::Float(FloatBlock {
                kind: FloatKind::Table,
                placement: FloatPlacement::Here,
                full_width: false,
                children: vec![container, anchored("Outer", 2)],
                caption: None,
                caption_source: None,
                source: source.clone(),
            }),
            anchored("Text", 3),
        ]);
        document.footnotes = (1..=3)
            .map(|note_id| FootnoteIr {
                note_id,
                marker: note_id.to_string(),
                command: FootnoteCommandKind::Footnote,
                content: vec![InlineNode::Text {
                    text: format!("Note {note_id}."),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
            .collect();
        let pages = build_page_display_lists(&document, PageDisplayListOptions::default());
        let mut texts = pages
            .iter()
            .enumerate()
            .flat_map(|(page, list)| list.ops.iter().map(move |op| (page, op)))
            .filter_map(|(page, op)| match op {
                DrawOp::TextRun(run) if run.text.contains(' ') || run.text.len() > 3 => {
                    Some((page, run.origin.y, run.text.as_str()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        texts.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.total_cmp(&right.1)));

        assert_eq!(
            texts.iter().map(|(_, _, text)| *text).collect::<Vec<_>>(),
            ["Inner", "Note 1.", "Outer", "Note 2.", "Text", "Note 3."]
        );
    }

    #[test]
    fn footnote_reference_moves_with_its_note_when_footer_reservation_overflows() {
        let source = SourceProvenance::file("main.tex", 0, 40);
        let mut document = DocumentIr::new(vec![
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "Leading line.".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            }),
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: "Anchored".to_string(),
                        source: source.clone(),
                    },
                    InlineNode::FootnoteAnchor(FootnoteAnchor {
                        note_id: 8,
                        marker: "1".to_string(),
                        draw_reference: true,
                        source: source.clone(),
                    }),
                ],
                source: source.clone(),
            }),
        ]);
        document.footnotes.push(FootnoteIr {
            note_id: 8,
            marker: "1".to_string(),
            command: FootnoteCommandKind::Footnote,
            content: vec![InlineNode::Text {
                text: "Reserved note.".to_string(),
                source: source.clone(),
            }],
            source,
        });
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 60.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                body_font_size_pt: 10.0,
                line_height_pt: 14.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: usize::MAX,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(pages.len(), 2);
        assert!(!pages[0].ops.iter().any(|op| matches!(
            op,
            DrawOp::TextRun(run) if run.text == "1" || run.text == "Reserved note."
        )));
        assert!(pages[1].ops.iter().any(|op| matches!(
            op,
            DrawOp::TextRun(run) if run.text == "1"
        )));
        assert!(pages[1].ops.iter().any(|op| matches!(
            op,
            DrawOp::TextRun(run) if run.text == "Reserved note."
        )));
    }

    #[test]
    fn wraps_heading_text_by_approximate_available_width() {
        let source = SourceProvenance::file("main.tex", 0, 70);
        let options = PageDisplayListOptions::default();
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Heading(HeadingBlock {
                level: 1,
                number: None,
                content: vec![InlineNode::Text {
                    text: "x".repeat(70),
                    source,
                }],
                source: SourceProvenance::file("main.tex", 0, 70),
            })]),
            options.clone(),
        );

        let available_width = options.page_width_pt - options.margin_left_pt * 2.0;
        let heading_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(heading_runs.len() > 1);
        assert!(
            heading_runs
                .iter()
                .all(|run| run.approximate_advance_pt <= available_width)
        );
    }

    #[test]
    fn heading_numbers_survive_display_list_text() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Heading(HeadingBlock {
                level: 1,
                number: Some("1".to_string()),
                content: vec![InlineNode::Text {
                    text: "Intro".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        let text = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<String>();

        assert_eq!(text, "1 Intro");
    }

    fn journal_document(class: &str, args: &[&str]) -> DocumentIr {
        DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: class.into(),
                options: args.iter().map(|option| option.to_string()).collect(),
                source: SourceProvenance::file("main.tex", 0, 20),
            }),
            Vec::new(),
        )
    }

    /// Lays out one paragraph that is longer than two pages.
    fn long_paragraph_pages(
        mut document: DocumentIr,
        footnotes: Vec<FootnoteIr>,
    ) -> (Vec<PageDisplayList>, PageDisplayListOptions) {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let mut content = footnotes
            .iter()
            .map(|footnote| {
                InlineNode::FootnoteAnchor(FootnoteAnchor {
                    note_id: footnote.note_id,
                    marker: footnote.marker.clone(),
                    draw_reference: true,
                    source: source.clone(),
                })
            })
            .collect::<Vec<_>>();
        content.push(InlineNode::Text {
            text: "word ".repeat(6_000),
            source: source.clone(),
        });
        document
            .blocks
            .push(IrBlock::Paragraph(ParagraphBlock { content, source }));
        document.footnotes = footnotes;
        let options = PageDisplayListOptions::for_document_ir(&document);
        (
            build_page_display_lists(&document, options.clone()),
            options,
        )
    }

    /// The baselines of the text in the first column of a page.
    fn column_baselines(page: &PageDisplayList, options: &PageDisplayListOptions) -> Vec<f32> {
        let mut baselines = Vec::new();
        for op in &page.ops {
            if let DrawOp::TextRun(run) = op
                && run.text.contains("word")
                && run.origin.x < options.margin_left_pt + 30.0
                && !baselines.contains(&run.origin.y)
            {
                baselines.push(run.origin.y);
            }
        }
        baselines
    }

    #[test]
    fn a_page_has_as_many_lines_as_in_tex() {
        // Lines on the second page of one long paragraph, as pdfTeX sets it.
        for (class, args, lines) in [
            ("article", vec![], 46),
            ("article", vec!["11pt"], 40),
            ("article", vec!["12pt"], 38),
            ("article", vec!["twocolumn"], 46),
            ("elsart", vec![], 45),
            ("elsart", vec!["doublespacing"], 27),
            ("elsarticle", vec!["1p"], 47),
            ("elsarticle", vec!["3p"], 52),
            ("elsarticle", vec!["3p", "12pt"], 43),
            ("elsarticle", vec!["5p"], 57),
            ("bioinfo", vec![], 59),
            ("aa", vec![], 64),
            ("aa", vec!["referee"], 43),
            ("llncs", vec![], 45),
            ("JHEP3", vec![], 43),
            ("JHEP3", vec!["12pt", "letterpaper"], 38),
        ] {
            let (pages, options) = long_paragraph_pages(journal_document(class, &args), Vec::new());
            let baselines = column_baselines(&pages[1], &options);
            assert_eq!(baselines.len(), lines, "{class} {args:?}");
            assert_eq!(baselines[0], options.margin_top_pt, "{class} {args:?}");
            let last = *baselines.last().expect("last line");
            let bottom = options.page_height_pt - options.margin_bottom_pt;
            assert!(last <= bottom + 0.05, "{class} {args:?}: {last} {bottom}");
            assert!(last + options.line_height_pt > bottom, "{class} {args:?}");
        }

        let mut nips = journal_document("article", &[]);
        nips.layout = Some(DocumentLayoutIntent {
            profile: Some("nips_2014".to_string()),
            text_height_pt_milli: Some(638_038),
            margin_top_pt_milli: Some(91_824),
            line_height_pt_milli: Some(10_959),
            body_font_size_pt_milli: Some(9_963),
            ..DocumentLayoutIntent::default()
        });
        let (pages, options) = long_paragraph_pages(nips, Vec::new());
        assert_eq!(column_baselines(&pages[1], &options).len(), 59);
    }

    #[test]
    fn the_last_line_of_an_article_page_is_550pt_below_the_text_top() {
        const PT: f32 = 72.0 / 72.27;
        for args in [vec!["10pt", "letterpaper"], vec!["10pt", "twocolumn"]] {
            let (pages, options) =
                long_paragraph_pages(journal_document("article", &args), Vec::new());
            let text_top = options.margin_top_pt - 10.0 * PT;
            for page in &pages[..2] {
                let baselines = column_baselines(page, &options);
                let last = baselines.last().expect("last line");
                assert!((last - text_top - 550.0 * PT).abs() < 0.05, "{last}");
            }
        }
    }

    #[test]
    fn layouts_close_to_a_class_leave_a_line_free() {
        let (pages, options) = long_paragraph_pages(journal_document("IEEEtran", &[]), Vec::new());
        let last = *column_baselines(&pages[1], &options)
            .last()
            .expect("last line");
        let bottom = options.page_height_pt - options.margin_bottom_pt;
        assert!(last + options.line_height_pt <= bottom, "{last} {bottom}");
        assert!(last + 2.0 * options.line_height_pt > bottom);
    }

    #[test]
    fn the_last_line_of_an_article_page_is_clear_of_the_footnote_rule() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        for args in [vec!["10pt"], vec!["11pt"], vec!["12pt"]] {
            for notes in 1..12 {
                let footnotes = (0..notes)
                    .map(|index| FootnoteIr {
                        note_id: index + 1,
                        marker: (index + 1).to_string(),
                        command: FootnoteCommandKind::Footnote,
                        content: vec![InlineNode::Text {
                            text: "note".to_string(),
                            source: source.clone(),
                        }],
                        source: source.clone(),
                    })
                    .collect();
                let (pages, options) =
                    long_paragraph_pages(journal_document("article", &args), footnotes);
                let rule_y = pages[0]
                    .ops
                    .iter()
                    .find_map(|op| match op {
                        DrawOp::Rule(rule) => Some(rule.y),
                        _ => None,
                    })
                    .expect("footnote rule");
                let first_note_y = pages[0]
                    .ops
                    .iter()
                    .find_map(|op| match op {
                        DrawOp::TextRun(run) if run.text == "note" => Some(run.origin.y),
                        _ => None,
                    })
                    .expect("first footnote");
                let last = *column_baselines(&pages[0], &options)
                    .last()
                    .expect("last line");
                // The depth of the text and the height of the note.
                assert!(rule_y - last > 3.5, "{args:?} {notes}: {last} {rule_y}");
                assert!(first_note_y - rule_y > 8.0);
                assert!(rule_y - last < options.line_height_pt + 5.0);
            }
        }
    }

    #[test]
    fn elsart_uses_legacy_media_and_whole_baselines_even_with_unused_options() {
        const PT: f32 = 72.0 / 72.27;
        for (args, columns, lines) in [
            (vec!["10pt", "a4paper"], 1, 44),
            (vec!["twocolumn", "reviewcopy"], 2, 26),
            (vec!["doublespacing"], 1, 26),
        ] {
            let document = journal_document("styles/elsart.cls", &args);
            let page = PageDisplayListOptions::for_document_ir(&document);
            assert_eq!(page.output_media(&document), (612.0, 792.0));
            assert_eq!(page.body_font_size_pt, 12.0 * PT);
            assert_eq!(page.column_count, columns);
            assert_eq!(
                super::fixed_text_width_pt(&document, columns),
                Some(396.0 * PT)
            );
            assert_eq!(page.margin_left_pt, 72.0 + 20.0 * PT);
            let bottom = (0..lines).fold(page.margin_top_pt, |y, _| y + page.line_height_pt);
            assert!((bottom - (page.page_height_pt - page.margin_bottom_pt)).abs() < 0.001);
        }
    }

    #[test]
    fn elsarticle_journal_models_center_the_declared_text_area_on_a4() {
        const PT: f32 = 72.0 / 72.27;
        for (args, width, height, columns) in [
            (vec!["1p", "twocolumn"], 384.0, 562.0, 1),
            (vec!["3p"], 468.0, 622.0, 1),
            (vec!["final", "3p", "twocolumn"], 468.0, 622.0, 2),
            (vec!["5p"], 522.0, 682.0, 2),
        ] {
            let document = journal_document("elsarticle", &args);
            let page = PageDisplayListOptions::for_document_ir(&document);
            assert_eq!(page.output_media(&document), A4_PAPER_PT);
            assert_eq!(page.column_count, columns);
            assert!((page.page_width_pt - 2.0 * page.margin_left_pt - width * PT).abs() < 0.01);
            assert!((page.page_height_pt - 2.0 * page.margin_bottom_pt - height * PT).abs() < 0.01);
            assert!((page.margin_top_pt - page.margin_bottom_pt - 10.0 * PT).abs() < 0.01);
        }
    }

    #[test]
    fn bioinfo_centers_the_letter_layout_on_a4_with_or_without_crop_marks() {
        const PT: f32 = 72.0 / 72.27;
        for args in [vec![], vec!["crop"], vec!["nocrop"]] {
            let document = journal_document("bioinfo", &args);
            let page = PageDisplayListOptions::for_document_ir(&document);
            assert_eq!((page.page_width_pt, page.page_height_pt), A4_PAPER_PT);
            assert_eq!(page.output_media(&document), (595.0, 842.0));
            assert_eq!(page.column_count, 2);
            assert_eq!(page.column_gap_pt, 18.0 * PT);
            assert_eq!(super::fixed_text_width_pt(&document, 2), Some(504.0 * PT));
            assert!((page.margin_left_pt - 54.0 * PT - (A4_PAPER_PT.0 - 612.0) / 2.0).abs() < 0.01);
            assert!((page.margin_top_pt - 79.8 * PT - (A4_PAPER_PT.1 - 792.0) / 2.0).abs() < 0.01);
            let height = page.page_height_pt - page.margin_bottom_pt - page.margin_top_pt;
            assert!((height - 58.0 * page.line_height_pt).abs() < 0.01);
        }
    }

    #[test]
    fn journal_driver_changes_media_without_reflowing_content() {
        let mut doc = journal_document("elsarticle", &["final", "3p", "twocolumn"]);
        let source = SourceProvenance::file("main.tex", 0, 40);
        doc.blocks.push(IrBlock::Float(FloatBlock {
            kind: FloatKind::Figure,
            placement: FloatPlacement::Here,
            full_width: false,
            children: vec![IrBlock::Graphic(GraphicBlock {
                path: "plot.eps".into(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Eps),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source: source.clone(),
            })],
            caption: None,
            caption_source: None,
            source,
        }));
        let render = |doc: &DocumentIr| {
            build_page_display_lists(doc, PageDisplayListOptions::for_document_ir(doc))
        };
        let legacy = render(&doc);
        assert_eq!((legacy[0].width_pt, legacy[0].height_pt), (595.0, 842.0));
        doc.document_class
            .as_mut()
            .unwrap()
            .options
            .push("pdftex".into());
        let direct = render(&doc);
        assert_eq!((direct[0].width_pt, direct[0].height_pt), A4_PAPER_PT);
        assert_eq!(legacy[0].ops, direct[0].ops);
        assert_ne!(legacy[0].content_hash, direct[0].content_hash);

        let direct = journal_document("bioinfo", &["pdftex"]);
        assert_eq!(
            PageDisplayListOptions::for_document_ir(&direct).output_media(&direct),
            A4_PAPER_PT
        );
        let mut explicit = journal_document("bioinfo", &["dvips"]);
        explicit.layout = Some(DocumentLayoutIntent {
            page_width_pt_milli: Some(595_276),
            page_height_pt_milli: Some(841_890),
            ..Default::default()
        });
        assert_eq!(
            PageDisplayListOptions::for_document_ir(&explicit).output_media(&explicit),
            A4_PAPER_PT
        );
    }

    #[test]
    fn article_explicit_text_width_controls_line_fitting_and_footer_with_unequal_margins() {
        for args in [vec!["12pt"], vec!["12pt", "twocolumn"]] {
            let mut document = journal_document("article", &args);
            let source = SourceProvenance::file("main.tex", 0, 90);
            document.blocks.push(IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda".into(),
                    source: source.clone(),
                }],
                source,
            }));
            document.layout = Some(DocumentLayoutIntent {
                page_width_pt_milli: Some(700_000),
                margin_left_pt_milli: Some(37_000),
                margin_top_pt_milli: Some(55_000),
                text_width_pt_milli: Some(180_000),
                ..DocumentLayoutIntent::default()
            });
            let options = PageDisplayListOptions::for_document_ir(&document);
            assert_eq!(options.margin_left_pt, 37.0);
            assert!((options.front_matter_top_pt.unwrap() - 104.2).abs() < 0.01);
            let pages = build_page_display_lists(&document, options);
            assert_eq!(pages[0].width_pt, 700.0);
            let mut wrapped = false;
            let mut footer = None;
            for op in &pages[0].ops {
                if let DrawOp::TextRun(run) = op {
                    if run.text == "1" {
                        footer = Some(run.origin.x + run.approximate_advance_pt / 2.0);
                    } else if !run.text.trim().is_empty() && run.origin.y > 56.0 {
                        wrapped = true;
                    }
                }
            }
            assert!(wrapped);
            assert!((footer.unwrap() - 127.0).abs() < 0.01);
        }
    }

    #[test]
    fn aa_journal_uses_a4_and_fixed_text_area_with_column_and_paper_overrides() {
        let document = journal_document("aa", &[]);
        let page = PageDisplayListOptions::for_document_ir(&document);
        assert_eq!(page.output_media(&document), A4_PAPER_PT);
        assert_eq!(page.column_count, 2);
        assert!((super::fixed_text_width_pt(&document, 2).unwrap() - 521.575).abs() < 0.01);
        assert!((page.margin_left_pt - 42.112).abs() < 0.01);
        assert!((page.margin_top_pt - 66.022).abs() < 0.01);
        assert!((page.column_gap_pt - 11.955).abs() < 0.01);
        assert!((page.line_height_pt - 10.959).abs() < 0.01);
        assert!((page.page_height_pt - page.margin_bottom_pt - 758.426).abs() < 0.01);

        let letter = journal_document("styles/AA.cls", &["letterpaper", "onecolumn", "twocolumn"]);
        let options = PageDisplayListOptions::for_document_ir(&letter);
        assert_eq!(options.output_media(&letter), (612.0, 792.0));
        assert_eq!(options.column_count, 1);
        assert_eq!(
            super::fixed_text_width_pt(&letter, 1),
            super::fixed_text_width_pt(&document, 2)
        );

        let referee = journal_document("aa", &["referee"]);
        let options = PageDisplayListOptions::for_document_ir(&referee);
        assert_eq!(options.column_count, 1);
        assert_eq!(options.line_height_pt, 1.5 * page.line_height_pt);
        assert!((super::fixed_text_width_pt(&referee, 1).unwrap() - 391.181).abs() < 0.01);
    }

    #[test]
    fn revtex_reprint_selects_two_columns_only_for_supported_journal_classes() {
        let columns = |class, args: &[&str]| {
            PageDisplayListOptions::for_document_ir(&journal_document(class, args)).column_count
        };
        for name in ["revtex4", "revtex4-1", "revtex4-2", "styles/REVTeX4-2.cls"] {
            assert_eq!(columns(name, &["aps", "reprint"]), 2);
            assert_eq!(columns(name, &["reprint", "onecolumn"]), 1);
            assert_eq!(columns(name, &["preprint", "reprint"]), 1);
            assert_eq!(columns(name, &[]), 1);
        }
        for name in ["article", "revtex", "revtex4-3", "custom"] {
            assert_eq!(columns(name, &["reprint"]), 1);
        }
    }

    #[test]
    fn journal_class_defaults_defer_to_package_layout_profiles() {
        for name in ["aa", "revtex4-2", "elsart", "elsarticle", "bioinfo"] {
            let mut document = journal_document(name, &["reprint", "5p"]);
            document.layout = Some(DocumentLayoutIntent {
                profile: Some("custom".into()),
                text_width_pt_milli: Some(400_000),
                ..DocumentLayoutIntent::default()
            });
            let page = PageDisplayListOptions::for_document_ir(&document);
            assert_eq!(page.output_media(&document), (612.0, 792.0));
            assert_eq!(page.column_count, 1);
            assert_eq!(page.margin_left_pt, 106.0);
            assert_eq!(super::fixed_text_width_pt(&document, 1), Some(400.0));
        }
    }

    #[test]
    fn jhep3_uses_class_paper_width_and_whole_stretched_baselines() {
        let options = |args: &[&str]| {
            let document = DocumentIr::with_document_class_and_labels(
                Vec::new(),
                Some(DocumentClassIr {
                    name: "JHEP3".into(),
                    options: args.iter().map(|s| s.to_string()).collect(),
                    source: SourceProvenance::file("main.tex", 0, 20),
                }),
                Vec::new(),
            );
            PageDisplayListOptions::for_document_ir(&document)
        };
        let a4 = options(&[]);
        assert!((a4.page_width_pt - 595.276).abs() < 0.01);
        assert!((a4.page_width_pt - 2.0 * a4.margin_left_pt - 428.599).abs() < 0.01);
        assert!((a4.line_height_pt - 14.904).abs() < 0.01);
        let letter = options(&["letterpaper", "12pt"]);
        assert_eq!(
            (letter.page_width_pt, letter.page_height_pt),
            (612.0, 792.0)
        );
        assert!(letter.body_font_size_pt > a4.body_font_size_pt);
        for (page, lines) in [(a4, 42.0), (letter, 37.0)] {
            let height = page.page_height_pt - page.margin_top_pt - page.margin_bottom_pt;
            assert!((height / page.line_height_pt - lines).abs() < 0.001);
            let y = (0..lines as usize).fold(page.margin_top_pt, |y, _| y + page.line_height_pt);
            let bottom = page.page_height_pt - page.margin_bottom_pt;
            assert!(y <= bottom && y + page.line_height_pt > bottom);
        }
    }

    #[test]
    fn jhep_implicit_paper_keeps_the_text_block_separate_from_the_driver_sheet() {
        let render = |class: &str, args: &[&str]| {
            let source = SourceProvenance::file("main.tex", 0, 50);
            let document = DocumentIr::with_document_class_and_labels(
                vec![IrBlock::Heading(HeadingBlock {
                    level: 1,
                    number: None,
                    content: vec![InlineNode::Text {
                        text: "Example".into(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                })],
                Some(DocumentClassIr {
                    name: class.into(),
                    options: args.iter().map(|s| s.to_string()).collect(),
                    source,
                }),
                Vec::new(),
            );
            build_page_display_lists(
                &document,
                PageDisplayListOptions::for_document_ir(&document),
            )
        };
        let implicit = render("JHEP3", &[]);
        let explicit = render("styles/JHEP3.cls", &["letterpaper", "A4paper"]);
        assert_eq!(
            (implicit[0].width_pt, implicit[0].height_pt),
            (612.0, 792.0)
        );
        assert_eq!((explicit[0].width_pt, explicit[0].height_pt), A4_PAPER_PT);
        assert_eq!(implicit[0].ops, explicit[0].ops);
        assert_ne!(implicit[0].content_hash, explicit[0].content_hash);
        assert_ne!(implicit[0].page_id, explicit[0].page_id);
        let letter = render("JHEP3", &["letterpaper"]);
        assert_ne!(letter[0].ops, implicit[0].ops);
    }

    #[test]
    fn standard_article_heading_levels_use_distinct_metrics() {
        let source = SourceProvenance::file("main.tex", 0, 180);
        let heading = |level, number: &str, text: &str| {
            IrBlock::Heading(HeadingBlock {
                level,
                number: Some(number.to_string()),
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let document = DocumentIr::with_document_class_and_labels(
            vec![
                heading(1, "1", "Primary Heading"),
                paragraph("Primary body."),
                heading(2, "1.1", "Secondary Heading"),
                paragraph("Secondary body."),
                heading(3, "1.1.1", "Tertiary Heading"),
                paragraph("Tertiary body."),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let display_lists = build_page_display_lists(
            &document,
            PageDisplayListOptions::for_document_ir(&document),
        );
        let runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();
        let find_run = |text: &str| {
            runs.iter()
                .copied()
                .find(|run| run.text == text)
                .unwrap_or_else(|| panic!("missing text run {text:?}"))
        };
        let primary = find_run("1");
        let primary_title = find_run("Primary Heading");
        let primary_body = find_run("Primary body.");
        let secondary = find_run("1.1");
        let secondary_body = find_run("Secondary body.");
        let tertiary = find_run("1.1.1");
        let tertiary_body = find_run("Tertiary body.");

        let tex_point_to_pdf_point = 72.0 / 72.27;
        assert!((primary.size_pt - 14.4 * tex_point_to_pdf_point).abs() < 0.001);
        assert!((secondary.size_pt - 12.0 * tex_point_to_pdf_point).abs() < 0.001);
        assert!((tertiary.size_pt - 10.0 * tex_point_to_pdf_point).abs() < 0.001);
        assert!(
            (primary_body.origin.y - primary.origin.y - 21.0 * tex_point_to_pdf_point).abs() < 0.01
        );
        assert!(
            (secondary.origin.y - primary_body.origin.y - 28.0 * tex_point_to_pdf_point).abs()
                < 0.01
        );
        assert!(
            (secondary_body.origin.y - secondary.origin.y - 18.5 * tex_point_to_pdf_point).abs()
                < 0.01
        );
        assert!(
            (tertiary.origin.y - secondary_body.origin.y - 26.0 * tex_point_to_pdf_point).abs()
                < 0.01
        );
        assert!(
            (tertiary_body.origin.y - tertiary.origin.y - 18.5 * tex_point_to_pdf_point).abs()
                < 0.01
        );
        assert!(primary_title.origin.x - primary.origin.x - primary.approximate_advance_pt > 12.0);
    }

    #[test]
    fn normalized_math_text_survives_display_list_text() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::InlineMath {
                        raw_source: "\\alpha".to_string(),
                        normalized_text: Some("alpha".to_string()),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::DisplayMath(DisplayMathBlock {
                    raw_source: "\\beta".to_string(),
                    normalized_text: Some("beta".to_string()),
                    structure: None,
                    source,
                }),
            ]),
            PageDisplayListOptions::default(),
        );

        let text = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(text.contains("alpha"));
        assert!(text.contains("beta"));
        assert!(!text.contains("\\alpha"));
        assert!(!text.contains("\\beta"));
    }

    #[test]
    fn inline_relation_symbols_use_separate_symbol_text_runs() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::InlineMath {
                    raw_source: r"a\le b\ge c\neq d".to_string(),
                    normalized_text: Some("a ≤ b ≥ c ≠ d".to_string()),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        for relation in ["≤", "≥", "≠"] {
            let run = runs
                .iter()
                .find(|run| run.text == relation)
                .unwrap_or_else(|| panic!("missing relation run {relation}"));
            assert_eq!(run.font.family, FontFamilyRequest::Symbol);
            assert_eq!(run.font.role, FontRole::Math);
            assert_eq!(run.font.shape, FontShape::Upright);
        }
        assert!(
            runs.iter()
                .filter(|run| !["≤", "≥", "≠"].contains(&run.text.as_str()))
                .all(|run| run.font.family != FontFamilyRequest::Symbol)
        );
    }

    #[test]
    fn structured_display_math_centers_and_stacks_common_constructs() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let document = DocumentIr::with_document_class_and_labels(
            vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Before".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::DisplayMath(DisplayMathBlock {
                    raw_source: r"\sum_{lower}^{upper} q = \frac{numerator}{denominator}"
                        .to_string(),
                    normalized_text: Some(
                        "sum_{lower}^{upper} q = numerator/denominator".to_string(),
                    ),
                    structure: Some(MathNode::Row {
                        children: vec![
                            MathNode::Scripts {
                                base: Box::new(MathNode::LargeOperator {
                                    operator: MathLargeOperator::Sum,
                                }),
                                subscript: Some(Box::new(MathNode::Atom {
                                    text: "lower".to_string(),
                                    atom_kind: MathAtomKind::Identifier,
                                })),
                                superscript: Some(Box::new(MathNode::Atom {
                                    text: "upper".to_string(),
                                    atom_kind: MathAtomKind::Identifier,
                                })),
                                placement: MathScriptPlacement::Limits,
                            },
                            MathNode::Atom {
                                text: "q".to_string(),
                                atom_kind: MathAtomKind::Identifier,
                            },
                            MathNode::Atom {
                                text: "=".to_string(),
                                atom_kind: MathAtomKind::Relation,
                            },
                            MathNode::Fraction {
                                numerator: Box::new(MathNode::Atom {
                                    text: "numerator".to_string(),
                                    atom_kind: MathAtomKind::Identifier,
                                }),
                                denominator: Box::new(MathNode::Atom {
                                    text: "denominator".to_string(),
                                    atom_kind: MathAtomKind::Identifier,
                                }),
                            },
                        ],
                    }),
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "After".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options.clone());
        let text_run = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run),
                _ => None,
            })
        };

        let before = text_run("Before").expect("leading paragraph");
        let sum = text_run("∑").expect("sum operator");
        let lower = text_run("lower").expect("sum lower limit");
        let upper = text_run("upper").expect("sum upper limit");
        let numerator = text_run("numerator").expect("fraction numerator");
        let denominator = text_run("denominator").expect("fraction denominator");
        let after = text_run("After").expect("following paragraph");
        let rule = pages[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Rule(rule) => Some(rule),
                _ => None,
            })
            .expect("fraction rule");

        assert!(upper.origin.y < sum.origin.y);
        assert!(lower.origin.y > sum.origin.y);
        assert!(numerator.origin.y < rule.y);
        assert!(denominator.origin.y > rule.y + rule.height);
        let formula_left = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !matches!(run.text.as_str(), "Before" | "After" | "1") => {
                    Some(run.origin.x)
                }
                DrawOp::Rule(rule) => Some(rule.x),
                _ => None,
            })
            .fold(f32::INFINITY, f32::min);
        let formula_right = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !matches!(run.text.as_str(), "Before" | "After" | "1") => {
                    Some(run.origin.x + run.approximate_advance_pt)
                }
                DrawOp::Rule(rule) => Some(rule.x + rule.width),
                _ => None,
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let article_text_width_pt = 345.0 * 72.0 / 72.27;
        let content_center = options.margin_left_pt + article_text_width_pt / 2.0;
        // TeX centers the math list including invisible null-delimiter space, so
        // the visible glyph bounds can be slightly off the text-block center.
        assert!(((formula_left + formula_right) / 2.0 - content_center).abs() < 1.0);
        assert!(after.origin.y - before.origin.y > options.line_height_pt * 4.0);
    }

    #[test]
    fn uses_title_field_sources_for_text_runs() {
        let block_source = SourceProvenance::file("main.tex", 40, 50);
        let title_source = SourceProvenance::file("main.tex", 7, 14);
        let author_source = SourceProvenance::file("main.tex", 24, 36);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::TitleBlock(TitleBlock {
                title: Some("A Paper".to_string()),
                title_source: Some(title_source),
                authors: vec!["Ada Lovelace".to_string()],
                author_sources: vec![author_source],
                author_notes: Vec::new(),
                author_note_sources: Vec::new(),
                affiliations: Vec::new(),
                affiliation_sources: Vec::new(),
                correspondence: Vec::new(),
                correspondence_sources: Vec::new(),
                date: None,
                date_source: None,
                keywords: Vec::new(),
                keyword_sources: Vec::new(),
                pacs: Vec::new(),
                pacs_sources: Vec::new(),
                source: block_source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
                op,
                DrawOp::TextRun(run)
                    if run.text == "A Paper"
                        && matches!(
                            &run.source.primary,
                            tex_render_model::ProvenanceSpan::File(span)
                                if span.start_utf8 == 7 && span.end_utf8 == 14
                        )
            )
        }));
        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
                op,
                DrawOp::TextRun(run)
                    if run.text == "Ada Lovelace"
                        && matches!(
                            &run.source.primary,
                            tex_render_model::ProvenanceSpan::File(span)
                                if span.start_utf8 == 24 && span.end_utf8 == 36
                        )
            )
        }));
    }

    #[test]
    fn derives_link_annotations_from_link_inline_nodes() {
        let link_source = SourceProvenance::file("main.tex", 6, 16);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Link(LinkInline {
                    target: "https://example.test/paper".to_string(),
                    display_text: "paper link".to_string(),
                    source: link_source,
                })],
                source: SourceProvenance::file("main.tex", 0, 16),
            })]),
            PageDisplayListOptions::default(),
        );

        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
                op,
                DrawOp::TextRun(run) if run.text == "paper link"
            )
        }));
        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
            op,
            DrawOp::LinkAnnotation(link)
                if link.target == "https://example.test/paper"
                    && link.rect.width > 0.0
                    && matches!(
                        &link.source.primary,
                        tex_render_model::ProvenanceSpan::File(span)
                            if span.start_utf8 == 6 && span.end_utf8 == 16
                    )
            )
        }));
    }

    #[test]
    fn link_annotation_targets_affect_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let left = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Link(LinkInline {
                    target: "https://example.test/a".to_string(),
                    display_text: "paper".to_string(),
                    source: source.clone(),
                })],
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let right = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Link(LinkInline {
                    target: "https://example.test/b".to_string(),
                    display_text: "paper".to_string(),
                    source: source.clone(),
                })],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_ne!(left[0].content_hash, right[0].content_hash);
        assert_ne!(left[0].page_id, right[0].page_id);
    }

    #[test]
    fn link_annotation_geometry_affects_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let left = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Link(LinkInline {
                        target: "https://example.test".to_string(),
                        display_text: "A".to_string(),
                        source: source.clone(),
                    }),
                    InlineNode::Text {
                        text: "B".to_string(),
                        source: source.clone(),
                    },
                ],
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let right = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![
                    InlineNode::Text {
                        text: "A".to_string(),
                        source: source.clone(),
                    },
                    InlineNode::Link(LinkInline {
                        target: "https://example.test".to_string(),
                        display_text: "B".to_string(),
                        source: source.clone(),
                    }),
                ],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_ne!(left[0].content_hash, right[0].content_hash);
        assert_ne!(left[0].page_id, right[0].page_id);
    }

    #[test]
    fn layout_options_affect_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 5);
        let document = DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
            content: vec![InlineNode::Text {
                text: "hello".to_string(),
                source: source.clone(),
            }],
            source,
        })]);
        let default = build_page_display_lists(&document, PageDisplayListOptions::default());
        let larger_font = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                body_font_size_pt: 13.0,
                ..PageDisplayListOptions::default()
            },
        );

        assert_ne!(default[0].content_hash, larger_font[0].content_hash);
        assert_ne!(default[0].page_id, larger_font[0].page_id);
    }

    #[test]
    fn text_run_style_affects_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 5);
        let paragraph = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "Intro".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let heading = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Heading(HeadingBlock {
                level: 1,
                number: None,
                content: vec![InlineNode::Text {
                    text: "Intro".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_ne!(paragraph[0].content_hash, heading[0].content_hash);
        assert_ne!(paragraph[0].page_id, heading[0].page_id);
    }

    #[test]
    fn label_definitions_emit_named_destinations_near_following_content() {
        let label_source = SourceProvenance::file("main.tex", 5, 22);
        let paragraph_source = SourceProvenance::file("main.tex", 23, 28);
        let display_lists = build_page_display_lists(
            &DocumentIr::with_labels(
                vec![IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "hello".to_string(),
                        source: paragraph_source.clone(),
                    }],
                    source: paragraph_source,
                })],
                vec![LabelDefinitionIr {
                    key: "sec:intro".to_string(),
                    source: label_source,
                }],
            ),
            PageDisplayListOptions::default(),
        );

        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
                op,
                DrawOp::NamedDestination(destination)
                    if destination.name == "sec:intro"
                        && destination.point.x == 72.0
                        && destination.point.y == 72.0
            )
        }));
    }

    #[test]
    fn paginates_when_text_runs_exceed_page_height() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "one".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "two".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "three".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions {
                page_height_pt: 46.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(display_lists.len(), 2);
    }

    #[test]
    fn fills_columns_before_starting_a_new_page() {
        let source = SourceProvenance::file("main.tex", 0, 33);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "one\ntwo\nthree\nfour\nfive\nsix\nseven".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 50.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 20.0,
                max_chars_per_line: 100,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(display_lists.len(), 2);
        let second_column = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "four" => Some(run.origin),
            _ => None,
        });
        let next_page = display_lists[1].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "seven" => Some(run.origin),
            _ => None,
        });

        assert_eq!(second_column, Some(Point { x: 110.0, y: 10.0 }));
        assert_eq!(next_page, Some(Point { x: 10.0, y: 10.0 }));
    }

    #[test]
    fn infers_two_column_profiles_from_document_class_intent() {
        let source = SourceProvenance::file("main.tex", 0, 43);
        let article = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "twocolumn".to_string()],
                source: source.clone(),
            }),
            Vec::new(),
        );
        let ieee = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "IEEEtran".to_string(),
                options: vec!["journal".to_string()],
                source: source.clone(),
            }),
            Vec::new(),
        );
        let explicit_one_column = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "IEEEtran".to_string(),
                options: vec!["journal".to_string(), "onecolumn".to_string()],
                source: source.clone(),
            }),
            Vec::new(),
        );
        let a4_article = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["11pt".to_string(), "a4paper".to_string()],
                source: source.clone(),
            }),
            Vec::new(),
        );
        let llncs = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "llncs".to_string(),
                options: vec!["runningheads".to_string()],
                source: source.clone(),
            }),
            Vec::new(),
        );
        let a4_llncs = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "llncs".to_string(),
                options: vec!["a4paper".to_string()],
                source,
            }),
            Vec::new(),
        );

        let article_options = PageDisplayListOptions::for_document_ir(&article);
        let ieee_options = PageDisplayListOptions::for_document_ir(&ieee);

        let plain_article = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: Vec::new(),
                source: SourceProvenance::file("plain.tex", 0, 23),
            }),
            Vec::new(),
        );
        let plain_article_options = PageDisplayListOptions::for_document_ir(&plain_article);
        let ten_point_article = DocumentIr::with_document_class_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string()],
                source: SourceProvenance::file("ten-point.tex", 0, 28),
            }),
            Vec::new(),
        );
        let ten_point_article_options = PageDisplayListOptions::for_document_ir(&ten_point_article);

        assert_eq!(article_options.column_count, 2);
        assert!((article_options.body_font_size_pt - 10.0 * 72.0 / 72.27).abs() < 0.001);
        assert!((article_options.line_height_pt - 12.0 * 72.0 / 72.27).abs() < 0.001);
        assert!((article_options.column_gap_pt - 9.96).abs() < 0.02);
        assert!((article_options.list_continuation_indent_pt - 20.0 * 72.0 / 72.27).abs() < 0.02);
        assert!((article_options.margin_left_pt - 72.0).abs() < 0.2);
        assert_eq!(ieee_options.column_count, 2);
        assert_eq!(ieee_options.margin_left_pt, 49.5);
        assert_eq!(ieee_options.body_font_size_pt, 9.0);
        let a4_options = PageDisplayListOptions::for_document_ir(&a4_article);
        assert_eq!(a4_options.page_width_pt, 595.276);
        assert_eq!(a4_options.page_height_pt, 841.89);
        assert!((a4_options.body_font_size_pt - 10.95 * 72.0 / 72.27).abs() < 0.001);
        assert!((a4_options.line_height_pt - 13.6 * 72.0 / 72.27).abs() < 0.001);
        assert!((a4_options.list_continuation_indent_pt - 27.375 * 72.0 / 72.27).abs() < 0.02);
        assert!((plain_article_options.body_font_size_pt - 10.0 * 72.0 / 72.27).abs() < 0.001);
        assert!((plain_article_options.line_height_pt - 12.0 * 72.0 / 72.27).abs() < 0.001);
        assert!(
            (plain_article_options.list_continuation_indent_pt - 25.0 * 72.0 / 72.27).abs() < 0.02
        );
        assert!((plain_article_options.margin_left_pt - 133.768).abs() < 0.01);
        assert!((plain_article_options.margin_top_pt - 134.765).abs() < 0.01);
        assert!((plain_article_options.paragraph_first_line_indent_pt - 14.94).abs() < 0.02);
        assert_eq!(plain_article_options.paragraph_gap_pt, Some(0.0));
        assert!(plain_article_options.show_page_numbers);
        assert!((ten_point_article_options.body_font_size_pt - 10.0 * 72.0 / 72.27).abs() < 0.001);
        assert!((ten_point_article_options.line_height_pt - 12.0 * 72.0 / 72.27).abs() < 0.001);
        let llncs_options = PageDisplayListOptions::for_document_ir(&llncs);
        assert_eq!(llncs_options.page_width_pt, 612.0);
        assert_eq!(llncs_options.page_height_pt, 792.0);
        assert!((llncs_options.margin_left_pt - 133.1).abs() < 0.1);
        assert!((llncs_options.margin_top_pt - 125.8).abs() < 0.1);
        assert!((llncs_options.margin_bottom_pt - 129.1).abs() < 0.1);
        assert!((llncs_options.paragraph_first_line_indent_pt - 14.94).abs() < 0.02);
        assert_eq!(llncs_options.paragraph_gap_pt, Some(0.0));
        assert_eq!(llncs_options.body_font_size_pt, 10.0);
        let a4_llncs_options = PageDisplayListOptions::for_document_ir(&a4_llncs);
        assert_eq!(a4_llncs_options.page_width_pt, 595.276);
        assert_eq!(a4_llncs_options.page_height_pt, 841.89);
        assert!((a4_llncs_options.margin_left_pt - 124.7).abs() < 0.1);
        assert_eq!(
            PageDisplayListOptions::for_document_ir(&explicit_one_column),
            PageDisplayListOptions {
                max_chars_per_line: usize::MAX,
                ..PageDisplayListOptions::default()
            }
        );
    }

    #[test]
    fn article_two_column_layout_uses_the_full_text_width() {
        let source = SourceProvenance::file("main.tex", 0, 48);
        let document = DocumentIr::with_document_class_and_labels(
            vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "Column flow line 01 keeps deterministic text.".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "twocolumn".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options);
        let body_baselines = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !run.text.trim().is_empty() && run.text != "1" => {
                    Some(run.origin.y)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(!body_baselines.is_empty());
        assert!(
            body_baselines
                .iter()
                .all(|baseline| (*baseline - body_baselines[0]).abs() < 0.001)
        );
    }

    #[test]
    fn package_layout_profile_takes_precedence_over_article_defaults() {
        let source = SourceProvenance::file("main.tex", 0, 72);
        let document = DocumentIr::with_document_class_layout_and_labels(
            Vec::new(),
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "twocolumn".to_string()],
                source,
            }),
            Some(DocumentLayoutIntent {
                profile: Some("wacv".to_string()),
                text_width_pt_milli: Some(495_000),
                text_height_pt_milli: Some(639_000),
                margin_top_pt_milli: Some(72_000),
                column_count: Some(2),
                column_gap_pt_milli: Some(22_500),
                body_font_size_pt_milli: Some(10_000),
                line_height_pt_milli: Some(12_000),
                ..DocumentLayoutIntent::default()
            }),
            Vec::new(),
        );

        let options = PageDisplayListOptions::for_document_ir(&document);

        assert_eq!(options.column_count, 2);
        assert_eq!(options.line_height_pt, 12.0);
        assert_eq!(options.margin_left_pt, 58.5);
        assert_eq!(options.margin_top_pt, 72.0);
        assert_eq!(options.margin_bottom_pt, 81.0);
        assert_eq!(options.paragraph_first_line_indent_pt, 0.0);
        assert_eq!(options.paragraph_gap_pt, None);
        assert!(!options.show_page_numbers);
    }

    #[test]
    fn nips_2014_profile_reproduces_measured_front_matter_baselines() {
        let source = SourceProvenance::file("main.tex", 0, 256);
        let document = DocumentIr::with_document_class_layout_and_labels(
            vec![
                IrBlock::TitleBlock(TitleBlock {
                    title: Some("Generative Adversarial Nets".to_string()),
                    title_source: Some(source.clone()),
                    authors: vec![
                        "First author row".to_string(),
                        "Second author row".to_string(),
                        "First affiliation row".to_string(),
                        "Second affiliation row".to_string(),
                        "Third affiliation row".to_string(),
                    ],
                    author_sources: vec![source.clone(); 5],
                    author_notes: vec!["First author note.".to_string()],
                    author_note_sources: vec![source.clone()],
                    affiliations: Vec::new(),
                    affiliation_sources: Vec::new(),
                    correspondence: Vec::new(),
                    correspondence_sources: Vec::new(),
                    date: None,
                    date_source: None,
                    keywords: Vec::new(),
                    keyword_sources: Vec::new(),
                    pacs: Vec::new(),
                    pacs_sources: Vec::new(),
                    source: source.clone(),
                }),
                IrBlock::Abstract(AbstractBlock {
                    content: vec![InlineNode::Text {
                        text: "Abstract body.".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Heading(HeadingBlock {
                    level: 1,
                    number: Some("1".to_string()),
                    content: vec![InlineNode::Text {
                        text: "Introduction".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Body.".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: Vec::new(),
                source: source.clone(),
            }),
            Some(DocumentLayoutIntent {
                profile: Some("nips_2014".to_string()),
                text_font_family: Some("times".to_string()),
                ..DocumentLayoutIntent::default()
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options.clone());
        let run = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run),
                _ => None,
            })
        };

        let title = run("Generative Adversarial Nets").expect("title");
        let author_1 = run("First author row").expect("first author row");
        let author_2 = run("Second author row").expect("second author row");
        let affiliation = run("First affiliation row").expect("affiliation row");
        let abstract_heading = run("Abstract").expect("abstract heading");
        let abstract_body = run("Abstract body.").expect("abstract body");
        let heading_number = run("1").expect("heading number");
        let body = run("Body.").expect("body");
        let author_note = run("First author note.").expect("author note");

        assert!((title.origin.y - 122.909).abs() < 0.001);
        assert!((author_1.origin.y - 175.493).abs() < 0.001);
        assert!((author_2.origin.y - 187.239).abs() < 0.001);
        assert!((affiliation.origin.y - 198.198).abs() < 0.001);
        assert_eq!(author_1.font.series, FontSeries::Bold);
        assert_eq!(author_2.font.series, FontSeries::Bold);
        assert_eq!(affiliation.font.series, FontSeries::Regular);
        assert!(
            (abstract_heading.origin.y - 261.362).abs() < 0.002,
            "abstract heading baseline was {}",
            abstract_heading.origin.y
        );
        assert!(
            (abstract_body.origin.y - abstract_heading.origin.y - 13.9477 - 12.2693).abs() < 0.001
        );
        assert!((body.origin.y - heading_number.origin.y - 13.9477 - 11.5653).abs() < 0.001);
        assert!((author_note.origin.y - 698.78).abs() < 0.001);
        assert_eq!(options.first_page_rules.len(), 2);
        assert!(pages[0].ops.iter().any(|op| {
            matches!(op, DrawOp::Rule(rule) if (rule.y - 89.062).abs() < 0.001 && (rule.height - 3.985).abs() < 0.001)
        }));
        assert!(run("1").is_some());
    }

    #[test]
    fn document_text_font_intent_applies_to_body_and_heading_runs() {
        let source = SourceProvenance::file("main.tex", 0, 32);
        let document = DocumentIr::with_document_class_layout_and_labels(
            vec![
                IrBlock::Heading(HeadingBlock {
                    level: 1,
                    number: Some("1".to_string()),
                    content: vec![InlineNode::Text {
                        text: "Intro".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Body".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: Vec::new(),
                source,
            }),
            Some(DocumentLayoutIntent {
                text_font_family: Some("times".to_string()),
                ..DocumentLayoutIntent::default()
            }),
            Vec::new(),
        );

        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions::for_document_ir(&document),
        );
        let text_runs = pages
            .iter()
            .flat_map(|page| &page.ops)
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert!(text_runs.iter().any(|run| run.text.contains("Intro")));
        assert!(text_runs.iter().any(|run| run.text.contains("Body")));
        assert!(
            text_runs
                .iter()
                .all(|run| { run.font.family == FontFamilyRequest::Named("times".to_string()) })
        );
    }

    #[test]
    fn article_paragraphs_indent_except_immediately_after_headings() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let document = DocumentIr::with_document_class_and_labels(
            vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "opening".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Heading(HeadingBlock {
                    level: 1,
                    number: Some("1".to_string()),
                    content: vec![InlineNode::Text {
                        text: "Heading".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "after-heading".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "later".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options.clone());
        let origin_x = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin.x),
                _ => None,
            })
        };

        assert_eq!(
            origin_x("opening"),
            Some(options.margin_left_pt + options.paragraph_first_line_indent_pt)
        );
        assert_eq!(origin_x("after-heading"), Some(options.margin_left_pt));
        assert_eq!(
            origin_x("later"),
            Some(options.margin_left_pt + options.paragraph_first_line_indent_pt)
        );
    }

    #[test]
    fn article_pages_include_centered_generated_page_numbers() {
        let source = SourceProvenance::file("main.tex", 0, 5);
        let document = DocumentIr::with_document_class_and_labels(
            vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "hello".to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options.clone());
        let page_number = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run)
                if matches!(
                    &run.source.primary,
                    ProvenanceSpan::Generated(span) if span.stable_id == "page-number:1"
                ) =>
            {
                Some(run)
            }
            _ => None,
        });

        let page_number = page_number.expect("generated page number");
        assert_eq!(page_number.text, "1");
        assert!(page_number.origin.y > options.page_height_pt - options.margin_bottom_pt);
        let content_center = options.margin_left_pt + 345.0 * 72.0 / 72.27 / 2.0;
        assert!(
            (page_number.origin.x + page_number.approximate_advance_pt / 2.0 - content_center)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn article_front_matter_uses_standard_author_and_abstract_layout() {
        let source = SourceProvenance::file("main.tex", 0, 128);
        let document = DocumentIr::with_document_class_and_labels(
            vec![
                IrBlock::TitleBlock(TitleBlock {
                    title: Some("A Paper".to_string()),
                    title_source: Some(source.clone()),
                    authors: vec!["Ada Example".to_string(), "Grace Sample".to_string()],
                    author_sources: vec![source.clone(), source.clone()],
                    author_notes: Vec::new(),
                    author_note_sources: Vec::new(),
                    affiliations: Vec::new(),
                    affiliation_sources: Vec::new(),
                    correspondence: Vec::new(),
                    correspondence_sources: Vec::new(),
                    date: Some("15 July 2026".to_string()),
                    date_source: Some(source.clone()),
                    keywords: Vec::new(),
                    keyword_sources: Vec::new(),
                    pacs: Vec::new(),
                    pacs_sources: Vec::new(),
                    source: source.clone(),
                }),
                IrBlock::Abstract(AbstractBlock {
                    content: vec![InlineNode::Text {
                        text: "Compact abstract body.".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let pages = build_page_display_lists(&document, options.clone());
        let text_run = |text: &str| {
            pages[0].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run),
                _ => None,
            })
        };

        let title = text_run("A Paper").expect("title run");
        let first_author = text_run("Ada Example").expect("first author run");
        let second_author = text_run("Grace Sample").expect("second author run");
        let date = text_run("15 July 2026").expect("date run");
        let abstract_heading = text_run("Abstract").expect("abstract heading run");
        let abstract_body = text_run("Compact abstract body.").expect("abstract body run");

        assert_eq!(title.font.series, FontSeries::Regular);
        assert_eq!(first_author.origin.y, second_author.origin.y);
        assert_eq!(
            first_author.size_pt,
            options.author_date_font_size_pt.unwrap()
        );
        assert!(
            second_author.origin.x
                > first_author.origin.x + first_author.approximate_advance_pt + 20.0
        );
        assert!(
            (date.origin.y
                - first_author.origin.y
                - options.line_height_pt
                - options.author_date_gap_pt)
                .abs()
                < 0.01
        );
        assert_eq!(abstract_heading.font.series, FontSeries::Bold);
        let content_center = options.margin_left_pt + 345.0 * 72.0 / 72.27 / 2.0;
        assert!(
            (abstract_heading.origin.x + abstract_heading.approximate_advance_pt / 2.0
                - content_center)
                .abs()
                < 0.01
        );
        assert!(
            (abstract_body.origin.x
                - options.margin_left_pt
                - options.abstract_indent_pt
                - options.abstract_first_line_indent_pt)
                .abs()
                < 0.01
        );
    }

    #[test]
    fn title_text_uses_and_centers_within_the_full_page_width() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let options = PageDisplayListOptions {
            page_width_pt: 200.0,
            page_height_pt: 200.0,
            margin_left_pt: 10.0,
            margin_top_pt: 10.0,
            margin_bottom_pt: 10.0,
            column_count: 2,
            column_gap_pt: 20.0,
            max_chars_per_line: 100,
            title_font_size_pt: 10.0,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::TitleBlock(TitleBlock {
                title: Some("MMMMMMMMMM".to_string()),
                title_source: Some(source.clone()),
                authors: Vec::new(),
                author_sources: Vec::new(),
                author_notes: Vec::new(),
                author_note_sources: Vec::new(),
                affiliations: Vec::new(),
                affiliation_sources: Vec::new(),
                correspondence: Vec::new(),
                correspondence_sources: Vec::new(),
                date: None,
                date_source: None,
                keywords: Vec::new(),
                keyword_sources: Vec::new(),
                pacs: Vec::new(),
                pacs_sources: Vec::new(),
                source,
            })]),
            options,
        );
        let title_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if !run.text.is_empty() => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(title_runs.len(), 1);
        assert!(title_runs[0].approximate_advance_pt > 80.0);
        assert!(title_runs[0].origin.x > 10.0);
    }

    #[test]
    fn later_columns_start_below_full_width_front_matter() {
        let source = SourceProvenance::file("main.tex", 0, 10);
        let mut blocks = vec![IrBlock::TitleBlock(TitleBlock {
            title: Some("Title".to_string()),
            title_source: Some(source.clone()),
            authors: Vec::new(),
            author_sources: Vec::new(),
            author_notes: Vec::new(),
            author_note_sources: Vec::new(),
            affiliations: Vec::new(),
            affiliation_sources: Vec::new(),
            correspondence: Vec::new(),
            correspondence_sources: Vec::new(),
            date: None,
            date_source: None,
            keywords: Vec::new(),
            keyword_sources: Vec::new(),
            pacs: Vec::new(),
            pacs_sources: Vec::new(),
            source: source.clone(),
        })];
        blocks.extend((0..8).map(|index| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: format!("p{index}"),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        }));
        let display_lists = build_page_display_lists(
            &DocumentIr::new(blocks),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 20.0,
                max_chars_per_line: 100,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let second_column = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "p7" => Some(run.origin),
            _ => None,
        });

        assert_eq!(second_column, Some(Point { x: 110.0, y: 20.0 }));
    }

    #[test]
    fn full_width_graphics_span_columns_and_advance_both_column_origins() {
        let source = SourceProvenance::file("main.tex", 0, 64);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::FullWidthGraphic(GraphicBlock {
                    path: "figures/wide.pdf".to_string(),
                    options: Some("width=\\textwidth".to_string()),
                    page_selection: None,
                    asset_format: Some(GraphicAssetFormat::Pdf),
                    asset_hash: None,
                    asset_dimensions: Some(GraphicAssetDimensions {
                        width_px: 180,
                        height_px: 20,
                        density: None,
                        natural_width_pt_milli: Some(180_000),
                        natural_height_pt_milli: Some(20_000),
                    }),
                    caption: Some("Wide caption".to_string()),
                    caption_source: Some(source.clone()),
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "one\ntwo\nthree\nfour\nfive\nsix".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 10.0,
                max_chars_per_line: 100,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                body_font_size_pt: 10.0,
                ..PageDisplayListOptions::default()
            },
        );

        let page = &display_lists[0];
        let image = page
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) => Some(image),
                _ => None,
            })
            .expect("full-width image");
        let caption = page
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "Wide caption" => Some(run),
                _ => None,
            })
            .expect("full-width caption");
        let second_column = page.ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "six" => Some(run.origin),
            _ => None,
        });

        assert_eq!(image.rect.x, 10.0);
        assert!((image.rect.width - 180.0).abs() < 0.01);
        assert!(caption.origin.y >= image.rect.y + image.rect.height);
        assert_eq!(second_column, Some(Point { x: 105.0, y: 40.0 }));
    }

    #[test]
    fn moves_images_to_the_next_column() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "one\ntwo\nthree".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Graphic(GraphicBlock {
                    path: "figures/plot.png".to_string(),
                    options: None,
                    page_selection: None,
                    asset_format: Some(GraphicAssetFormat::Png),
                    asset_hash: None,
                    asset_dimensions: Some(GraphicAssetDimensions {
                        width_px: 20,
                        height_px: 10,
                        density: None,
                        natural_width_pt_milli: None,
                        natural_height_pt_milli: None,
                    }),
                    caption: None,
                    caption_source: None,
                    source,
                }),
            ]),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 50.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 20.0,
                max_chars_per_line: 100,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let image = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
            _ => None,
        });

        assert_eq!(display_lists.len(), 1);
        assert_eq!(image.map(|image| image.rect.x), Some(110.0));
        assert_eq!(image.map(|image| image.rect.y), Some(10.0));
    }

    #[test]
    fn lays_out_sibling_containers_with_local_text_and_graphic_widths() {
        let container_source = SourceProvenance::file("main.tex", 0, 10);
        let source = SourceProvenance::file("main.tex", 30, 120);
        let expected_source = source.clone();
        let left = IrBlock::LayoutContainer(LayoutContainerBlock {
            name: "minipage".to_string(),
            width_spec: "0.55\\linewidth".to_string(),
            alignment: Some(LayoutAlignment::Top),
            height_spec: None,
            inner_alignment: None,
            children: vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "left".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::Graphic(GraphicBlock {
                    path: "figures/left.png".to_string(),
                    options: Some("width=0.5\\linewidth".to_string()),
                    page_selection: None,
                    asset_format: Some(GraphicAssetFormat::Png),
                    asset_hash: None,
                    asset_dimensions: Some(GraphicAssetDimensions {
                        width_px: 100,
                        height_px: 100,
                        density: None,
                        natural_width_pt_milli: None,
                        natural_height_pt_milli: None,
                    }),
                    caption: None,
                    caption_source: None,
                    source: source.clone(),
                }),
            ],
            source: container_source.clone(),
        });
        let right = IrBlock::LayoutContainer(LayoutContainerBlock {
            name: "minipage".to_string(),
            width_spec: "0.4\\linewidth".to_string(),
            alignment: Some(LayoutAlignment::Top),
            height_spec: None,
            inner_alignment: None,
            children: vec![IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Link(LinkInline {
                    target: "https://example.test/right".to_string(),
                    display_text: "right".to_string(),
                    source: source.clone(),
                })],
                source: source.clone(),
            })],
            source: container_source,
        });
        let pages = build_page_display_lists(
            &DocumentIr::with_labels(
                vec![left, right],
                vec![LabelDefinitionIr {
                    key: "fig:inside".to_string(),
                    source: SourceProvenance::file("main.tex", 20, 29),
                }],
            ),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 300.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let left_text = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "left" => Some(run.origin),
            _ => None,
        });
        let right_text = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "right" => Some(run.origin),
            _ => None,
        });
        let image = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::Image(image) => Some(image.rect),
            _ => None,
        });
        let link = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::LinkAnnotation(link) if link.target == "https://example.test/right" => {
                Some(link)
            }
            _ => None,
        });
        let destination = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::NamedDestination(destination) if destination.name == "fig:inside" => {
                Some(destination.point)
            }
            _ => None,
        });

        assert_eq!(left_text, Some(Point { x: 10.0, y: 10.0 }));
        assert_eq!(right_text, Some(Point { x: 113.0, y: 10.0 }));
        assert_eq!(image.map(|rect| rect.x), Some(10.0));
        assert_eq!(image.map(|rect| rect.width), Some(49.5));
        assert!(image.is_some_and(|rect| rect.y > 10.0));
        assert!(
            link.is_some_and(|link| { link.rect.x == 113.0 && link.source == expected_source })
        );
        assert_eq!(destination, Some(Point { x: 10.0, y: 10.0 }));
    }

    #[test]
    fn resolves_nested_container_widths_against_the_nearest_parent() {
        let source = SourceProvenance::file("main.tex", 0, 100);
        let document = DocumentIr::new(vec![IrBlock::LayoutContainer(LayoutContainerBlock {
            name: "minipage".to_string(),
            width_spec: "0.5\\linewidth".to_string(),
            alignment: Some(LayoutAlignment::Top),
            height_spec: None,
            inner_alignment: None,
            children: vec![IrBlock::LayoutContainer(LayoutContainerBlock {
                name: "minipage".to_string(),
                width_spec: "0.5\\linewidth".to_string(),
                alignment: Some(LayoutAlignment::Top),
                height_spec: None,
                inner_alignment: None,
                children: vec![IrBlock::Graphic(GraphicBlock {
                    path: "figures/nested.png".to_string(),
                    options: Some("width=\\linewidth".to_string()),
                    page_selection: None,
                    asset_format: Some(GraphicAssetFormat::Png),
                    asset_hash: None,
                    asset_dimensions: Some(GraphicAssetDimensions {
                        width_px: 100,
                        height_px: 100,
                        density: None,
                        natural_width_pt_milli: None,
                        natural_height_pt_milli: None,
                    }),
                    caption: None,
                    caption_source: None,
                    source: source.clone(),
                })],
                source: source.clone(),
            })],
            source,
        })]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 300.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let image = pages[0].ops.iter().find_map(|op| match op {
            DrawOp::Image(image) => Some(image.rect),
            _ => None,
        });

        assert_eq!(image.map(|rect| rect.x), Some(10.0));
        assert_eq!(image.map(|rect| rect.width), Some(45.0));
    }

    #[test]
    fn nested_containers_do_not_inherit_parent_page_decorations() {
        let source = SourceProvenance::file("main.tex", 0, 100);
        let document = DocumentIr::new(vec![
            IrBlock::LayoutContainer(LayoutContainerBlock {
                name: "algorithm".to_string(),
                width_spec: "\\linewidth".to_string(),
                alignment: Some(LayoutAlignment::Top),
                height_spec: None,
                inner_alignment: Some(LayoutAlignment::Top),
                children: vec![IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "inside".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                })],
                source: source.clone(),
            }),
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "after".to_string(),
                    source: source.clone(),
                }],
                source,
            }),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 200.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                show_page_numbers: true,
                page_number_offset_pt: 10.0,
                ..PageDisplayListOptions::default()
            },
        );
        let text_runs = pages
            .iter()
            .flat_map(|page| page.ops.iter())
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some((run.text.as_str(), run.origin)),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(pages.len(), 1);
        assert_eq!(text_runs.iter().filter(|(text, _)| *text == "1").count(), 1);
        assert!(
            text_runs
                .iter()
                .any(|(text, point)| { *text == "after" && point.y < 100.0 })
        );
    }

    #[test]
    fn defers_overflowing_floats_in_fifo_order() {
        let source = SourceProvenance::file("main.tex", 0, 200);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let float = |label: &str| {
            IrBlock::Float(FloatBlock {
                kind: FloatKind::Figure,
                placement: FloatPlacement::Top,
                full_width: false,
                children: vec![paragraph(&format!("{label}-1\n{label}-2\n{label}-3"))],
                caption: Some(format!("{label}-caption")),
                caption_source: Some(source.clone()),
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("before-1\nbefore-2\nbefore-3\nbefore-4\nbefore-5"),
            float("first-float"),
            float("second-float"),
            paragraph("after-1\nafter-2\nafter-3"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(pages.len(), 2);
        assert!(find_run(0, "after-1").is_some());
        assert!(find_run(0, "first-float-1").is_none());
        assert_eq!(
            find_run(1, "first-float-1"),
            Some(Point { x: 10.0, y: 10.0 })
        );
        assert!(find_run(1, "first-float-caption").is_some());
        assert!(find_run(1, "second-float-1").is_some_and(|point| point.y >= 50.0));
    }

    #[test]
    fn groups_deferred_top_floats_by_kind_across_two_column_tops() {
        let source = SourceProvenance::file("main.tex", 0, 200);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let float = |label: &str, kind: FloatKind| {
            IrBlock::Float(FloatBlock {
                kind,
                placement: FloatPlacement::Top,
                full_width: false,
                children: vec![paragraph(&format!("{label}-1\n{label}-2"))],
                caption: Some(format!("{label}-caption")),
                caption_source: Some(source.clone()),
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("before"),
            float("first-table", FloatKind::Table),
            float("second-table", FloatKind::Table),
            float("right-figure", FloatKind::Figure),
            IrBlock::PageBreak(PageBreakBlock {
                kind: PageBreakKind::ClearPage,
                source: source.clone(),
            }),
            paragraph("after"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(
            find_run(1, "first-table-1"),
            Some(Point { x: 10.0, y: 10.0 })
        );
        assert_eq!(
            find_run(1, "second-table-1"),
            Some(Point { x: 10.0, y: 50.0 })
        );
        assert_eq!(
            find_run(1, "right-figure-1"),
            Some(Point { x: 105.0, y: 10.0 })
        );
        assert_eq!(find_run(1, "after"), Some(Point { x: 105.0, y: 50.0 }));
    }

    #[test]
    fn defers_mid_page_top_float_past_the_next_column() {
        let source = SourceProvenance::file("main.tex", 0, 200);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("before-1\nbefore-2\nbefore-3\nbefore-4\nbefore-5"),
            IrBlock::Float(FloatBlock {
                kind: FloatKind::Table,
                placement: FloatPlacement::Top,
                full_width: false,
                children: vec![paragraph("table-1\ntable-2")],
                caption: Some("table-caption".to_string()),
                caption_source: Some(source.clone()),
                source: source.clone(),
            }),
            paragraph("after-1\nafter-2\nafter-3\nafter-4\nafter-5"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(pages.len(), 2);
        assert!(find_run(0, "table-1").is_none());
        assert_eq!(find_run(1, "table-1"), Some(Point { x: 10.0, y: 10.0 }));
        assert_eq!(find_run(0, "after-4"), Some(Point { x: 105.0, y: 10.0 }));
    }

    #[test]
    fn fills_complementary_column_top_with_a_new_float_kind() {
        let source = SourceProvenance::file("main.tex", 0, 240);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let float = |kind, text: &str| {
            IrBlock::Float(FloatBlock {
                kind,
                placement: FloatPlacement::Top,
                full_width: false,
                children: vec![paragraph(text)],
                caption: Some(format!("{text}-caption")),
                caption_source: Some(source.clone()),
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("page-zero-1\npage-zero-2\npage-zero-3\npage-zero-4\npage-zero-5"),
            float(FloatKind::Table, "table"),
            IrBlock::PageBreak(PageBreakBlock {
                kind: PageBreakKind::ClearPage,
                source: source.clone(),
            }),
            paragraph("left-1\nleft-2\nleft-3"),
            float(FloatKind::Figure, "figure"),
            paragraph("after-1\nafter-2\nafter-3\nafter-4\nafter-5"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(find_run(1, "table"), Some(Point { x: 10.0, y: 10.0 }));
        assert_eq!(find_run(1, "figure"), Some(Point { x: 105.0, y: 10.0 }));
        assert_eq!(find_run(1, "after-4"), Some(Point { x: 105.0, y: 30.0 }));
    }

    #[test]
    fn defers_full_width_top_float_encountered_mid_column() {
        let source = SourceProvenance::file("main.tex", 0, 200);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("before-1\nbefore-2\nbefore-3"),
            IrBlock::Float(FloatBlock {
                kind: FloatKind::Figure,
                placement: FloatPlacement::Top,
                full_width: true,
                children: vec![paragraph("wide-float")],
                caption: Some("wide-caption".to_string()),
                caption_source: Some(source.clone()),
                source: source.clone(),
            }),
            paragraph("after-float"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                column_count: 2,
                column_gap_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(pages.len(), 2);
        assert!(find_run(0, "before-1").is_some());
        assert!(find_run(0, "wide-float").is_none());
        assert_eq!(find_run(1, "wide-float"), Some(Point { x: 10.0, y: 10.0 }));
        assert!(find_run(1, "wide-caption").is_some());
    }

    #[test]
    fn defers_overflowing_algorithms_to_the_next_page_top() {
        let source = SourceProvenance::file("main.tex", 0, 100);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let document = DocumentIr::new(vec![
            paragraph("before-1\nbefore-2\nbefore-3\nbefore-4\nbefore-5"),
            IrBlock::LayoutContainer(LayoutContainerBlock {
                name: "algorithm".to_string(),
                width_spec: "\\linewidth".to_string(),
                alignment: Some(LayoutAlignment::Top),
                height_spec: None,
                inner_alignment: Some(LayoutAlignment::Top),
                children: vec![paragraph(
                    "algorithm-1\nalgorithm-2\nalgorithm-3\nalgorithm-4",
                )],
                source: source.clone(),
            }),
            paragraph("after-1\nafter-2\nafter-3\nafter-4\nafter-5"),
        ]);
        let pages = build_page_display_lists(
            &document,
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 100.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                paragraph_gap_pt: Some(0.0),
                max_chars_per_line: 100,
                ..PageDisplayListOptions::default()
            },
        );
        let find_run = |page_index: usize, text: &str| {
            pages[page_index].ops.iter().find_map(|op| match op {
                DrawOp::TextRun(run) if run.text == text => Some(run.origin),
                _ => None,
            })
        };

        assert_eq!(pages.len(), 2);
        assert!(find_run(0, "after-1").is_some());
        assert!(find_run(0, "algorithm-1").is_none());
        assert_eq!(find_run(1, "algorithm-1"), Some(Point { x: 10.0, y: 10.0 }));
        assert!(find_run(1, "after-4").is_some_and(|point| point.y > 40.0));
    }

    #[test]
    fn wraps_overflowing_sibling_containers_to_the_next_row() {
        let source = SourceProvenance::file("main.tex", 0, 100);
        let blocks = (0..3)
            .map(|index| {
                IrBlock::LayoutContainer(LayoutContainerBlock {
                    name: "minipage".to_string(),
                    width_spec: "0.48\\linewidth".to_string(),
                    alignment: Some(LayoutAlignment::Top),
                    height_spec: None,
                    inner_alignment: None,
                    children: vec![IrBlock::Paragraph(ParagraphBlock {
                        content: vec![InlineNode::Text {
                            text: format!("box-{index}"),
                            source: source.clone(),
                        }],
                        source: source.clone(),
                    })],
                    source: source.clone(),
                })
            })
            .collect();
        let pages = build_page_display_lists(
            &DocumentIr::new(blocks),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 300.0,
                margin_left_pt: 10.0,
                margin_top_pt: 10.0,
                margin_bottom_pt: 10.0,
                line_height_pt: 10.0,
                block_gap_pt: 0.0,
                ..PageDisplayListOptions::default()
            },
        );
        let origins = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.starts_with("box-") => Some(run.origin),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(origins.len(), 3);
        assert_eq!(origins[0].y, origins[1].y);
        assert!(origins[1].x > origins[0].x);
        assert_eq!(origins[2].x, 10.0);
        assert!(origins[2].y > origins[0].y);
    }

    #[test]
    fn packs_only_adjacent_explicitly_sized_images() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let blocks = (0..3)
            .map(|index| {
                IrBlock::Graphic(GraphicBlock {
                    path: format!("figures/plot-{index}.png"),
                    options: Some("width=0.48\\linewidth".to_string()),
                    page_selection: None,
                    asset_format: Some(GraphicAssetFormat::Png),
                    asset_hash: None,
                    asset_dimensions: Some(GraphicAssetDimensions {
                        width_px: 100,
                        height_px: 100,
                        density: None,
                        natural_width_pt_milli: None,
                        natural_height_pt_milli: None,
                    }),
                    caption: None,
                    caption_source: None,
                    source: source.clone(),
                })
            })
            .collect::<Vec<_>>();
        let options = PageDisplayListOptions {
            page_width_pt: 200.0,
            page_height_pt: 300.0,
            margin_left_pt: 10.0,
            margin_top_pt: 10.0,
            margin_bottom_pt: 10.0,
            block_gap_pt: 0.0,
            ..PageDisplayListOptions::default()
        };
        let packed = build_page_display_lists(&DocumentIr::new(blocks), options.clone());
        let packed_rects = packed[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Image(image) => Some(image.rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let natural = build_page_display_lists(
            &DocumentIr::new(
                (0..2)
                    .map(|index| {
                        IrBlock::Graphic(GraphicBlock {
                            path: format!("figures/icon-{index}.png"),
                            options: None,
                            page_selection: None,
                            asset_format: Some(GraphicAssetFormat::Png),
                            asset_hash: None,
                            asset_dimensions: Some(GraphicAssetDimensions {
                                width_px: 20,
                                height_px: 10,
                                density: None,
                                natural_width_pt_milli: None,
                                natural_height_pt_milli: None,
                            }),
                            caption: None,
                            caption_source: None,
                            source: source.clone(),
                        })
                    })
                    .collect(),
            ),
            options.clone(),
        );
        let natural_rects = natural[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::Image(image) => Some(image.rect),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(packed_rects.len(), 3);
        assert_eq!(packed_rects[0].y, packed_rects[1].y);
        assert!(packed_rects[1].x > packed_rects[0].x);
        assert_eq!(packed_rects[2].x, options.margin_left_pt);
        assert!(packed_rects[2].y > packed_rects[0].y);
        assert_eq!(natural_rects[0].x, natural_rects[1].x);
        assert!(natural_rects[1].y > natural_rects[0].y);
    }

    #[test]
    fn builds_image_ops_from_graphic_blocks() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let caption_related_span = tex_render_model::SourceSpan {
            path: "main.tex".into(),
            start_utf8: 39,
            end_utf8: 48,
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.pdf".to_string(),
                options: Some("width=0.8\\linewidth".to_string()),
                page_selection: None,
                asset_format: None,
                asset_hash: None,
                asset_dimensions: None,
                caption: Some("Plot caption.".to_string()),
                caption_source: Some(SourceProvenance::file("main.tex", 25, 38).with_related(
                    tex_render_model::SourceSpanRole::EmitSite,
                    tex_render_model::ProvenanceSpan::File(caption_related_span.clone()),
                )),
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_eq!(display_lists.len(), 1);
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.pdf" => Some(image),
                _ => None,
            })
            .expect("image op");
        assert_eq!(image.rect.x, 72.0);
        assert!((image.rect.width - 374.4).abs() < 0.01);
        assert!((image.rect.height - 67.2).abs() < 0.01);
        assert!(display_lists[0].ops.iter().any(|op| {
            matches!(
                op,
                DrawOp::TextRun(run) if run.text == "Plot caption."
                    && matches!(
                        &run.source.primary,
                        tex_render_model::ProvenanceSpan::File(span)
                            if span.start_utf8 == 25 && span.end_utf8 == 38
                    )
            )
        }));
        assert!(
            display_lists[0]
                .source_spans
                .contains(&caption_related_span)
        );
        assert_eq!(display_lists[0].source_spans.len(), 3);
    }

    #[test]
    fn graphic_absolute_dimension_options_affect_image_rect_and_hash() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.pdf".to_string(),
                options: Some("width=5cm,height=2cm".to_string()),
                page_selection: None,
                asset_format: None,
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let different_width = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.pdf".to_string(),
                options: Some("width=6cm,height=2cm".to_string()),
                page_selection: None,
                asset_format: None,
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.pdf" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - (5.0 * 72.0 / 2.54)).abs() < 0.01);
        assert!((image.rect.height - (2.0 * 72.0 / 2.54)).abs() < 0.01);
        assert_ne!(
            display_lists[0].content_hash,
            different_width[0].content_hash
        );
    }

    #[test]
    fn included_pdf_pages_are_centered_on_dedicated_pages() {
        let source = SourceProvenance::file("main.tex", 0, 48);
        let included_page = |page, width, height| {
            IrBlock::IncludedPdfPage(GraphicBlock {
                path: "paper.pdf".to_string(),
                options: Some("pages=1-last".to_string()),
                page_selection: Some(GraphicPageSelection {
                    page: Some(page),
                    pagebox: None,
                }),
                asset_format: Some(GraphicAssetFormat::Pdf),
                asset_hash: Some("blake3:paper".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: width,
                    height_px: height,
                    density: None,
                    natural_width_pt_milli: Some(width * 1000),
                    natural_height_pt_milli: Some(height * 1000),
                }),
                caption: None,
                caption_source: None,
                source: source.clone(),
            })
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![included_page(1, 100, 100), included_page(2, 200, 100)]),
            PageDisplayListOptions {
                page_width_pt: 200.0,
                page_height_pt: 300.0,
                show_page_numbers: true,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(display_lists.len(), 2);
        assert!(
            display_lists
                .iter()
                .all(|page| matches!(page.ops.as_slice(), [DrawOp::Image(_)]))
        );
        let first = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) => Some(image),
                _ => None,
            })
            .expect("first included page");
        assert_eq!(first.rect.x, 0.0);
        assert_eq!(first.rect.y, 50.0);
        assert_eq!(first.rect.width, 200.0);
        assert_eq!(first.rect.height, 200.0);
        let second = display_lists[1]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) => Some(image),
                _ => None,
            })
            .expect("second included page");
        assert_eq!(second.rect.x, 0.0);
        assert_eq!(second.rect.y, 100.0);
        assert_eq!(second.rect.width, 200.0);
        assert_eq!(second.rect.height, 100.0);
        assert_eq!(
            second
                .page_selection
                .as_ref()
                .and_then(|selection| selection.page),
            Some(2)
        );
    }

    #[test]
    fn graphic_dimexpr_dimension_options_affect_image_rect() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let options = PageDisplayListOptions::default();
        let content_width_pt = options.page_width_pt - options.margin_left_pt * 2.0;
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some(r"width=\dimexpr\textwidth-2\fboxsep\relax".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 200,
                    height_px: 100,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            options,
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");
        let expected_width = content_width_pt - 6.0;

        assert!((image.rect.width - expected_width).abs() < 0.01);
        assert!((image.rect.height - expected_width / 2.0).abs() < 0.01);
    }

    #[test]
    fn graphic_nonuniform_scale_options_affect_image_rect_and_hash() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("scale=0.5,yscale=2".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 120,
                    height_px: 60,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let different_y_scale = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("scale=0.5,yscale=1".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 120,
                    height_px: 60,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 60.0).abs() < 0.01);
        assert!((image.rect.height - 120.0).abs() < 0.01);
        assert_eq!(image.scale, Some(ImageScale { x: 0.5, y: 2.0 }));
        assert_ne!(
            display_lists[0].content_hash,
            different_y_scale[0].content_hash
        );
    }

    #[test]
    fn graphic_asset_format_affects_page_content_hash() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let pdf_display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.asset".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Pdf),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let svg_display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.asset".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Svg),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );

        assert_ne!(
            pdf_display_lists[0].content_hash,
            svg_display_lists[0].content_hash
        );
        assert_ne!(pdf_display_lists[0].page_id, svg_display_lists[0].page_id);
    }

    #[test]
    fn graphic_asset_dimensions_affect_default_image_rect_and_hash() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 120,
                    height_px: 60,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let without_dimensions = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 120.0).abs() < 0.01);
        assert!((image.rect.height - 60.0).abs() < 0.01);
        assert_ne!(
            display_lists[0].content_hash,
            without_dimensions[0].content_hash
        );
    }

    #[test]
    fn graphic_asset_density_affects_default_image_rect_and_hash() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 288,
                    height_px: 144,
                    density: Some(GraphicAssetDensity {
                        x_density: 144,
                        y_density: 144,
                        unit: GraphicAssetDensityUnit::PixelsPerInch,
                    }),
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source: source.clone(),
            })]),
            PageDisplayListOptions::default(),
        );
        let without_density = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 288,
                    height_px: 144,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 144.0).abs() < 0.01);
        assert!((image.rect.height - 72.0).abs() < 0.01);
        assert_ne!(
            display_lists[0].content_hash,
            without_density[0].content_hash
        );
    }

    #[test]
    fn graphic_asset_natural_point_dimensions_override_pixel_dimensions() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/vector.svg".to_string(),
                options: None,
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Svg),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 640,
                    height_px: 480,
                    density: None,
                    natural_width_pt_milli: Some(144_000),
                    natural_height_pt_milli: Some(72_000),
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/vector.svg" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 144.0).abs() < 0.01);
        assert!((image.rect.height - 72.0).abs() < 0.01);
        assert_eq!(image.natural_width_pt, Some(144.0));
        assert_eq!(image.natural_height_pt, Some(72.0));
    }

    #[test]
    fn graphic_keepaspectratio_fits_within_width_and_height() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("width=100pt,height=100pt,keepaspectratio".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: Some("blake3:asset".to_string()),
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 400,
                    height_px: 200,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 100.0).abs() < 0.01);
        assert!((image.rect.height - 50.0).abs() < 0.01);
    }

    #[test]
    fn graphic_trim_and_clip_options_are_preserved_on_image_ops() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("trim=1pt 2pt 3pt 4pt,clip".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert_eq!(
            image.crop,
            Some(ImageCrop {
                trim: Some(ImageTrim {
                    left_pt: 1.0,
                    bottom_pt: 2.0,
                    right_pt: 3.0,
                    top_pt: 4.0,
                }),
                viewport: None,
                clip: true,
            })
        );
    }

    #[test]
    fn graphic_viewport_option_is_preserved_on_image_ops() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("viewport=0pt 0pt 120pt 60pt,clip=false".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert_eq!(
            image.crop,
            Some(ImageCrop {
                trim: None,
                viewport: Some(ImageViewport {
                    llx_pt: 0.0,
                    lly_pt: 0.0,
                    urx_pt: 120.0,
                    ury_pt: 60.0,
                }),
                clip: false,
            })
        );
    }

    #[test]
    fn graphic_braced_comma_viewport_option_is_preserved_on_image_ops() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("viewport={0pt,0pt,120pt,60pt},clip".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert_eq!(
            image.crop,
            Some(ImageCrop {
                trim: None,
                viewport: Some(ImageViewport {
                    llx_pt: 0.0,
                    lly_pt: 0.0,
                    urx_pt: 120.0,
                    ury_pt: 60.0,
                }),
                clip: true,
            })
        );
    }

    #[test]
    fn graphic_trim_affects_default_image_rect() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("trim=50pt 0pt 50pt 0pt,clip".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 200,
                    height_px: 100,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 100.0).abs() < 0.01);
        assert!((image.rect.height - 100.0).abs() < 0.01);
    }

    #[test]
    fn graphic_viewport_affects_default_image_rect() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("viewport=10pt 20pt 60pt 45pt,clip".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: Some(GraphicAssetDimensions {
                    width_px: 200,
                    height_px: 100,
                    density: None,
                    natural_width_pt_milli: None,
                    natural_height_pt_milli: None,
                }),
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert!((image.rect.width - 50.0).abs() < 0.01);
        assert!((image.rect.height - 25.0).abs() < 0.01);
    }

    #[test]
    fn graphic_angle_and_origin_options_are_preserved_on_image_ops() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.png".to_string(),
                options: Some("width=100pt,angle=90,origin=c".to_string()),
                page_selection: None,
                asset_format: Some(GraphicAssetFormat::Png),
                asset_hash: None,
                asset_dimensions: None,
                caption: None,
                caption_source: None,
                source,
            })]),
            PageDisplayListOptions::default(),
        );
        let image = display_lists[0]
            .ops
            .iter()
            .find_map(|op| match op {
                DrawOp::Image(image) if image.asset_ref == "figures/plot.png" => Some(image),
                _ => None,
            })
            .expect("image op");

        assert_eq!(
            image.rotation,
            Some(ImageRotation {
                angle_degrees: 90.0,
                origin: Some("c".to_string()),
            })
        );
    }

    #[test]
    fn wraps_graphic_caption_text_runs() {
        let source = SourceProvenance::file("main.tex", 0, 24);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Graphic(GraphicBlock {
                path: "figures/plot.pdf".to_string(),
                options: None,
                page_selection: None,
                asset_format: None,
                asset_hash: None,
                asset_dimensions: None,
                caption: Some("abcdefghi".to_string()),
                caption_source: Some(SourceProvenance::file("main.tex", 25, 34)),
                source,
            })]),
            PageDisplayListOptions {
                max_chars_per_line: 6,
                ..PageDisplayListOptions::default()
            },
        );

        let caption_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "abcdef" || run.text == "ghi" => {
                    Some(run.text.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(caption_runs, vec!["abcdef", "ghi"]);
    }

    #[test]
    fn standard_article_lists_use_class_indentation_and_spacing() {
        let source = SourceProvenance::file("main.tex", 0, 120);
        let paragraph = |text: &str| {
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        let list = |kind, first_marker: &str, second_marker: &str| {
            IrBlock::List(ListBlock {
                kind,
                items: vec![
                    ListItemIr {
                        marker: first_marker.to_string(),
                        content: vec![InlineNode::Text {
                            text: "First item".to_string(),
                            source: source.clone(),
                        }],
                        source: source.clone(),
                    },
                    ListItemIr {
                        marker: second_marker.to_string(),
                        content: vec![InlineNode::Text {
                            text: "Second item".to_string(),
                            source: source.clone(),
                        }],
                        source: source.clone(),
                    },
                ],
                source: source.clone(),
            })
        };
        let document = DocumentIr::with_document_class_and_labels(
            vec![
                paragraph("Before"),
                list(ListKind::Unordered, "-", "-"),
                list(ListKind::Ordered, "1.", "2."),
                paragraph("After"),
            ],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        let display_lists = build_page_display_lists(&document, options.clone());
        let runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();
        let find_runs = |text: &str| {
            runs.iter()
                .copied()
                .filter(|run| run.text == text)
                .collect::<Vec<_>>()
        };
        let before = find_runs("Before")[0];
        let first_items = find_runs("First item");
        let second_items = find_runs("Second item");
        let after = find_runs("After")[0];
        let tex_point_to_pdf_point = 72.0 / 72.27;
        let regular_baseline_delta = (options.line_height_pt + 8.0) * tex_point_to_pdf_point;
        let adjacent_list_baseline_delta = regular_baseline_delta + 2.0 * tex_point_to_pdf_point;
        let content_x = options.margin_left_pt + 25.0 * tex_point_to_pdf_point;

        for item in first_items.iter().chain(&second_items) {
            assert!((item.origin.x - content_x).abs() < 0.05);
        }
        assert!((first_items[0].origin.y - before.origin.y - regular_baseline_delta).abs() < 0.05);
        assert!(
            (second_items[0].origin.y - first_items[0].origin.y - regular_baseline_delta).abs()
                < 0.05
        );
        assert!(
            (first_items[1].origin.y - second_items[0].origin.y - adjacent_list_baseline_delta)
                .abs()
                < 0.05
        );
        assert!(
            (second_items[1].origin.y - first_items[1].origin.y - regular_baseline_delta).abs()
                < 0.05
        );
        assert!((after.origin.y - second_items[1].origin.y - regular_baseline_delta).abs() < 0.05);
    }

    #[test]
    fn standard_article_list_continuations_align_with_item_content() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let document = DocumentIr::with_document_class_and_labels(
            vec![IrBlock::List(ListBlock {
                kind: ListKind::Unordered,
                items: vec![ListItemIr {
                    marker: "-".to_string(),
                    content: vec![InlineNode::Text {
                        text: "abcdefghi".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }],
                source: source.clone(),
            })],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "letterpaper".to_string()],
                source,
            }),
            Vec::new(),
        );
        let mut options = PageDisplayListOptions::for_document_ir(&document);
        options.max_chars_per_line = 6;
        let display_lists = build_page_display_lists(&document, options.clone());
        let content_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text.chars().any(char::is_alphabetic) => Some(run),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            content_runs.len(),
            2,
            "the fixture must wrap onto exactly two content lines"
        );
        let content_x = options.margin_left_pt + options.list_continuation_indent_pt;
        for run in content_runs {
            assert!((run.origin.x - content_x).abs() < 0.05);
        }
    }

    #[test]
    fn indents_wrapped_list_item_continuation_lines() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let options = PageDisplayListOptions {
            max_chars_per_line: 6,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::List(ListBlock {
                kind: ListKind::Unordered,
                items: vec![ListItemIr {
                    marker: "*".to_string(),
                    content: vec![InlineNode::Text {
                        text: "abcdefghi".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let continuation = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "efghi" => Some(run),
            _ => None,
        });
        assert_eq!(
            continuation.map(|run| run.origin.x),
            Some(options.margin_left_pt + options.list_continuation_indent_pt)
        );
    }

    #[test]
    fn text_after_a_block_in_an_item_or_abstract_goes_on_without_a_label() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let text = |text: &str| {
            vec![InlineNode::Text {
                text: text.to_string(),
                source: source.clone(),
            }]
        };
        let abstract_block = |content: &str| {
            IrBlock::Abstract(AbstractBlock {
                content: text(content),
                source: source.clone(),
            })
        };
        let list = |marker: &str, content: &str| {
            IrBlock::List(ListBlock {
                kind: ListKind::Ordered,
                items: vec![ListItemIr {
                    marker: marker.to_string(),
                    content: text(content),
                    source: source.clone(),
                }],
                source: source.clone(),
            })
        };
        for class in ["article", "unknown"] {
            let document = DocumentIr::with_document_class_and_labels(
                vec![
                    abstract_block("alpha"),
                    list("1.", "beta"),
                    list("", "gamma"),
                    abstract_block("delta"),
                ],
                Some(DocumentClassIr {
                    name: class.to_string(),
                    options: vec!["10pt".to_string(), "letterpaper".to_string()],
                    source: source.clone(),
                }),
                Vec::new(),
            );
            let options = PageDisplayListOptions::for_document_ir(&document);
            let display_lists = build_page_display_lists(&document, options.clone());
            let runs = display_lists[0]
                .ops
                .iter()
                .filter_map(|op| match op {
                    DrawOp::TextRun(run) => Some(run),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                runs.iter().filter(|run| run.text == "Abstract").count(),
                1,
                "{class}"
            );
            let x = |text: &str| {
                runs.iter()
                    .find(|run| run.text == text)
                    .unwrap_or_else(|| panic!("no {text} for {class}"))
                    .origin
                    .x
                    - options.margin_left_pt
            };
            assert!((x("gamma") - options.list_continuation_indent_pt).abs() < 0.05);
            assert!((x("delta") - options.abstract_indent_pt).abs() < 0.05);
        }
    }

    #[test]
    fn a_list_that_begins_with_an_empty_label_keeps_its_gap() {
        let first_item_y = |marker: &str| {
            let paragraph_source = SourceProvenance::file("main.tex", 0, 5);
            let source = SourceProvenance::file("main.tex", 6, 16);
            let text = |text: &str, source: &SourceProvenance| {
                vec![InlineNode::Text {
                    text: text.to_string(),
                    source: source.clone(),
                }]
            };
            let document = DocumentIr::with_document_class_and_labels(
                vec![
                    IrBlock::Paragraph(ParagraphBlock {
                        content: text("alpha", &paragraph_source),
                        source: paragraph_source.clone(),
                    }),
                    IrBlock::List(ListBlock {
                        kind: ListKind::Unordered,
                        items: vec![ListItemIr {
                            marker: marker.to_string(),
                            content: text("beta", &source),
                            source: source.clone(),
                        }],
                        source: source.clone(),
                    }),
                ],
                Some(DocumentClassIr {
                    name: "article".to_string(),
                    options: vec!["10pt".to_string(), "letterpaper".to_string()],
                    source,
                }),
                Vec::new(),
            );
            let options = PageDisplayListOptions::for_document_ir(&document);
            build_page_display_lists(&document, options)[0]
                .ops
                .iter()
                .find_map(|op| match op {
                    DrawOp::TextRun(run) if run.text.ends_with("beta") => Some(run.origin.y),
                    _ => None,
                })
                .expect("item text")
        };

        assert_eq!(first_item_y(""), first_item_y("-"));
    }

    #[test]
    fn an_abstract_that_begins_with_a_block_has_no_empty_line() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let document = DocumentIr::new(vec![
            IrBlock::Abstract(AbstractBlock {
                content: Vec::new(),
                source: source.clone(),
            }),
            IrBlock::Paragraph(ParagraphBlock {
                content: vec![InlineNode::Text {
                    text: "alpha".to_string(),
                    source: source.clone(),
                }],
                source,
            }),
        ]);
        let texts = build_page_display_lists(&document, PageDisplayListOptions::default())[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) => Some(run.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(texts, ["Abstract", "alpha"]);
    }

    #[test]
    fn indents_abstract_first_and_continuation_lines() {
        let source = SourceProvenance::file("main.tex", 0, 16);
        let options = PageDisplayListOptions {
            max_chars_per_line: 8,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Abstract(AbstractBlock {
                content: vec![InlineNode::Text {
                    text: "abcdefghi".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let heading = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "Abstract" => Some(run),
            _ => None,
        });
        let first_line = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "abcdefgh" => Some(run),
            _ => None,
        });
        let continuation = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "i" => Some(run),
            _ => None,
        });
        assert_eq!(
            heading.map(|run| run.origin.x),
            Some(options.margin_left_pt)
        );
        assert_eq!(
            first_line.map(|run| run.origin.x),
            Some(options.margin_left_pt + options.abstract_indent_pt)
        );
        assert_eq!(
            continuation.map(|run| run.origin.x),
            Some(options.margin_left_pt + options.abstract_indent_pt)
        );
    }

    #[test]
    fn indents_wrapped_bibliography_continuation_lines() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let options = PageDisplayListOptions {
            max_chars_per_line: 6,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![IrBlock::Bibliography(BibliographyBlock {
                items: vec![BibliographyItemIr {
                    key: "key".to_string(),
                    label: Some("1".to_string()),
                    content: "abcdefghi".to_string(),
                    source: source.clone(),
                }],
                source,
            })]),
            options.clone(),
        );

        let continuation = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "abcdef" => Some(run),
            _ => None,
        });
        assert_eq!(
            continuation.map(|run| run.origin.x),
            Some(options.margin_left_pt + options.bibliography_continuation_indent_pt)
        );
    }

    #[test]
    fn cvpr_profile_uses_compact_bibliography_metrics() {
        let source = SourceProvenance::file("main.tex", 0, 40);
        let document = DocumentIr::with_document_class_layout_and_labels(
            vec![IrBlock::Bibliography(BibliographyBlock {
                items: vec![
                    BibliographyItemIr {
                        key: "one".to_string(),
                        label: Some("1".to_string()),
                        content: "First.".to_string(),
                        source: source.clone(),
                    },
                    BibliographyItemIr {
                        key: "two".to_string(),
                        label: Some("2".to_string()),
                        content: "Second.".to_string(),
                        source: source.clone(),
                    },
                ],
                source: source.clone(),
            })],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: vec!["10pt".to_string(), "twocolumn".to_string()],
                source,
            }),
            Some(DocumentLayoutIntent {
                profile: Some("cvpr".to_string()),
                body_font_size_pt_milli: Some(10_000),
                line_height_pt_milli: Some(12_000),
                ..DocumentLayoutIntent::default()
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);
        assert_eq!(options.body_font_size_pt, 10.0);
        assert_eq!(options.line_height_pt, 12.0);
        assert_eq!(options.bibliography_font_size_pt, Some(8.0));
        assert_eq!(options.bibliography_line_height_pt, Some(9.5));
        let display_lists = build_page_display_lists(&document, options);
        let bibliography_runs = display_lists[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "[1] First." || run.text == "[2] Second." => {
                    Some(run)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(bibliography_runs.len(), 2);
        assert_eq!(bibliography_runs[0].size_pt, 8.0);
        assert_eq!(bibliography_runs[1].size_pt, 8.0);
        assert!(
            (bibliography_runs[1].origin.y - bibliography_runs[0].origin.y - 9.5).abs() < 0.001
        );
    }

    #[test]
    fn nips_2014_profile_uses_small_bibliography_metrics_and_item_spacing() {
        const TEX_POINT_TO_PDF_POINT: f32 = 72.0 / 72.27;

        let source = SourceProvenance::file("main.tex", 0, 40);
        let document = DocumentIr::with_document_class_layout_and_labels(
            vec![IrBlock::Bibliography(BibliographyBlock {
                items: vec![
                    BibliographyItemIr {
                        key: "one".to_string(),
                        label: Some("1".to_string()),
                        content: "First.".to_string(),
                        source: source.clone(),
                    },
                    BibliographyItemIr {
                        key: "two".to_string(),
                        label: Some("2".to_string()),
                        content: "Second.".to_string(),
                        source: source.clone(),
                    },
                ],
                source: source.clone(),
            })],
            Some(DocumentClassIr {
                name: "article".to_string(),
                options: Vec::new(),
                source,
            }),
            Some(DocumentLayoutIntent {
                profile: Some("nips_2014".to_string()),
                text_font_family: Some("times".to_string()),
                ..DocumentLayoutIntent::default()
            }),
            Vec::new(),
        );
        let options = PageDisplayListOptions::for_document_ir(&document);

        assert_eq!(
            options.bibliography_font_size_pt,
            Some(9.0 * TEX_POINT_TO_PDF_POINT)
        );
        assert_eq!(
            options.bibliography_line_height_pt,
            Some(10.0 * TEX_POINT_TO_PDF_POINT)
        );
        assert_eq!(
            options.bibliography_continuation_indent_pt,
            20.0 * TEX_POINT_TO_PDF_POINT
        );
        assert_eq!(
            options.bibliography_item_gap_pt,
            4.0 * TEX_POINT_TO_PDF_POINT
        );

        let pages = build_page_display_lists(&document, options.clone());
        let bibliography_runs = pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                DrawOp::TextRun(run) if run.text == "[1] First." || run.text == "[2] Second." => {
                    Some(run)
                }
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(bibliography_runs.len(), 2);
        assert_eq!(bibliography_runs[0].size_pt, 9.0 * TEX_POINT_TO_PDF_POINT);
        assert!(
            (bibliography_runs[1].origin.y
                - bibliography_runs[0].origin.y
                - 14.0 * TEX_POINT_TO_PDF_POINT)
                .abs()
                < 0.001
        );
    }

    #[test]
    fn leaves_block_gap_after_last_bibliography_item() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let options = PageDisplayListOptions {
            line_height_pt: 10.0,
            block_gap_pt: 5.0,
            ..PageDisplayListOptions::default()
        };
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Bibliography(BibliographyBlock {
                    items: vec![
                        BibliographyItemIr {
                            key: "one".to_string(),
                            label: Some("1".to_string()),
                            content: "First.".to_string(),
                            source: source.clone(),
                        },
                        BibliographyItemIr {
                            key: "two".to_string(),
                            label: Some("2".to_string()),
                            content: "Second.".to_string(),
                            source: source.clone(),
                        },
                    ],
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "After".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            options.clone(),
        );

        let after = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "After" => Some(run),
            _ => None,
        });
        assert_eq!(
            after.map(|run| run.origin.y),
            Some(options.margin_top_pt + options.line_height_pt * 2.0 + options.block_gap_pt)
        );
    }

    #[test]
    fn forced_page_break_starts_following_content_on_a_new_page() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Before".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::PageBreak(PageBreakBlock {
                    kind: PageBreakKind::NewPage,
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "After".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions::default(),
        );

        assert_eq!(display_lists.len(), 2);
        assert!(
            display_lists[0]
                .ops
                .iter()
                .any(|op| matches!(op, DrawOp::TextRun(run) if run.text == "Before"))
        );
        assert!(
            display_lists[1]
                .ops
                .iter()
                .any(|op| matches!(op, DrawOp::TextRun(run) if run.text == "After"))
        );
    }

    #[test]
    fn newpage_advances_to_the_next_column_in_two_column_layout() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Bibliography(BibliographyBlock {
                    items: vec![BibliographyItemIr {
                        key: "one".to_string(),
                        label: Some("1".to_string()),
                        content: "Reference.".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::PageBreak(PageBreakBlock {
                    kind: PageBreakKind::NewPage,
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Appendix".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions {
                page_width_pt: 240.0,
                margin_left_pt: 20.0,
                column_count: 2,
                column_gap_pt: 20.0,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(display_lists.len(), 1);
        let reference_x = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text.contains("Reference") => Some(run.origin.x),
            _ => None,
        });
        let appendix_x = display_lists[0].ops.iter().find_map(|op| match op {
            DrawOp::TextRun(run) if run.text == "Appendix" => Some(run.origin.x),
            _ => None,
        });
        assert_eq!(reference_x, Some(20.0));
        assert_eq!(appendix_x, Some(130.0));
    }

    #[test]
    fn clearpage_starts_a_physical_page_in_two_column_layout() {
        let source = SourceProvenance::file("main.tex", 0, 20);
        let display_lists = build_page_display_lists(
            &DocumentIr::new(vec![
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "Before".to_string(),
                        source: source.clone(),
                    }],
                    source: source.clone(),
                }),
                IrBlock::PageBreak(PageBreakBlock {
                    kind: PageBreakKind::ClearPage,
                    source: source.clone(),
                }),
                IrBlock::Paragraph(ParagraphBlock {
                    content: vec![InlineNode::Text {
                        text: "After".to_string(),
                        source: source.clone(),
                    }],
                    source,
                }),
            ]),
            PageDisplayListOptions {
                page_width_pt: 240.0,
                margin_left_pt: 20.0,
                column_count: 2,
                column_gap_pt: 20.0,
                ..PageDisplayListOptions::default()
            },
        );

        assert_eq!(display_lists.len(), 2);
        assert!(
            display_lists[1]
                .ops
                .iter()
                .any(|op| matches!(op, DrawOp::TextRun(run) if run.text == "After"))
        );
    }
}
