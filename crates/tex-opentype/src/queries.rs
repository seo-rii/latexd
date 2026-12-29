//! OpenType queries used by font selection macros.

use rustybuzz::ttf_parser as ttf;

use crate::{Face, Tag};

impl Face {
    /// First and last Unicode scalars that map to a nonzero glyph.
    pub fn character_range(&self) -> Option<(u32, u32)> {
        let face = self.parsed();
        let mut first = u32::MAX;
        let mut last = 0;
        for subtable in face.tables().cmap?.subtables {
            if subtable.is_unicode() {
                subtable.codepoints(|code| {
                    if (code < first || code > last)
                        && let Some(c) = char::from_u32(code)
                        && face.glyph_index(c).is_some_and(|id| id.0 != 0)
                    {
                        first = first.min(code);
                        last = last.max(code);
                    }
                });
            }
        }
        (first <= last).then_some((first, last))
    }

    /// XeTeX enumerates the scripts of the substitution table.
    pub fn scripts(&self) -> Vec<Tag> {
        let Some(table) = self.parsed().tables().gsub else {
            return Vec::new();
        };
        table
            .scripts
            .into_iter()
            .filter(|script| script.tag.0 != 0)
            .map(|script| Tag::from(script.tag.0))
            .collect()
    }

    /// The language count includes both tables at the script's GSUB index,
    /// even if the script order differs. Indexed tags come from GSUB alone.
    pub fn languages(&self, script: Tag) -> (usize, Vec<Tag>) {
        let face = self.parsed();
        let tables = face.tables();
        let script = ttf::Tag(script.number());
        let Some((index, script)) = tables.gsub.and_then(|t| {
            t.scripts
                .into_iter()
                .enumerate()
                .find(|(_, s)| s.tag == script)
        }) else {
            return (0, Vec::new());
        };
        let tags: Vec<_> = script
            .languages
            .into_iter()
            .map(|language| Tag::from(language.tag.0))
            .collect();
        let extra = tables
            .gpos
            .and_then(|table| table.scripts.get(index as u16))
            .map_or(0, |script| usize::from(script.languages.len()));
        (tags.len() + extra, tags)
    }

    /// Substitution features followed by positioning features. A zero
    /// language tag selects the script's default language system.
    pub fn features(&self, script: Tag, language: Tag) -> Vec<Tag> {
        let face = self.parsed();
        let tables = face.tables();
        let mut tags = Vec::new();
        for table in [tables.gsub, tables.gpos].into_iter().flatten() {
            let Some(script) = table.scripts.find(ttf::Tag(script.number())) else {
                continue;
            };
            let language = if language.number() == 0 {
                script.default_language
            } else {
                script.languages.find(ttf::Tag(language.number()))
            };
            if let Some(system) = language {
                for index in system.feature_indices {
                    if let Some(feature) = table.features.get(index) {
                        tags.push(Tag::from(feature.tag.0));
                    }
                }
            }
        }
        tags
    }
}
