//! Locale tailoring for native paragraph runs. The line breaker sees
//! adjusted classes. Shaping and source positions use the original text.

use unicode_linebreak::{BreakClass, break_property};

/// The discriminants are part of the OpenType format. Zero disables
/// paragraph opportunities and is represented separately on the engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum BreakStyle {
    #[default]
    Strict = 1,
    Kana = 2,
    CjkNormal = 3,
    Loose = 4,
    CjkLoose = 5,
}

impl BreakStyle {
    pub(crate) fn for_locale(locale: &str) -> Self {
        // ICU names use an @lb= keyword. BCP 47 locale tags put lb
        // in the Unicode extension, e.g. ja-JP-u-lb-strict.
        let (tag, options) = locale.split_once('@').unwrap_or((locale, ""));
        let tag = tag.to_ascii_lowercase();
        let language = tag.split(['-', '_']).next().unwrap_or("");
        let kana = matches!(language, "ja" | "jpn" | "ko" | "kor");
        let cjk = kana || matches!(language, "zh" | "zho");
        let style = options
            .split(';')
            .find_map(|option| {
                let (key, value) = option.split_once('=')?;
                key.eq_ignore_ascii_case("lb").then_some(value)
            })
            .or_else(|| {
                let (_, extension) = tag.split_once("-u-")?;
                let mut parts = extension.split('-');
                parts.find(|part| *part == "lb")?;
                parts.next()
            });
        match style {
            Some("strict") => Self::Strict,
            Some("normal") if cjk => Self::CjkNormal,
            Some("normal") => Self::Kana,
            Some("loose") if cjk => Self::CjkLoose,
            Some("loose") => Self::Loose,
            _ if kana => Self::Kana,
            _ => Self::Strict,
        }
    }

    /// Return internal byte offsets, including opportunities at wide
    /// punctuation that the untailored Unicode algorithm suppresses.
    pub(crate) fn opportunities(self, text: &str) -> Vec<usize> {
        let mut positions = Vec::new();
        let adjusted = if text.is_ascii() && !text.starts_with('-') {
            None
        } else {
            self.adjust(text, &mut positions)
        };
        let extra = !positions.is_empty();
        positions.extend(
            unicode_linebreak::linebreaks(adjusted.as_deref().unwrap_or(text))
                .map(|(offset, _)| offset)
                .take_while(|&offset| offset < text.len()),
        );
        if extra {
            positions.sort_unstable();
            positions.dedup();
        }
        positions
    }

    /// Conditional Japanese starters act like ideographs in Japanese
    /// and Korean by default. Explicit styles also relax selected marks.
    /// Use an ideograph of the same UTF-8 length as a class substitute.
    /// This lets the Unicode algorithm still enforce surrounding rules,
    /// including opening punctuation and combining marks.
    fn adjust(self, text: &str, positions: &mut Vec<usize>) -> Option<String> {
        use BreakClass::*;
        let mut adjusted = None;
        let mut previous = None;
        for (at, ch) in text.char_indices() {
            let class = break_property(ch as u32);
            if let Some((prev, before)) = previous {
                // A wide or halfwidth opening bracket can start a line
                // after a letter or digit. An ASCII parenthesis cannot.
                let wide_open = class == OpenPunctuation
                    && matches!(ch, '〈' | '\u{3000}'..='\u{303f}' | '\u{fe10}'..='\u{fe6f}' | '\u{ff00}'..='\u{ffef}')
                    && matches!(before, Alphabetic | HebrewLetter | Numeric);
                if wide_open
                    || (self == Self::CjkLoose && loose_symbol_break(prev, before, ch, class))
                {
                    positions.push(at);
                }
            }
            let kana = self != Self::Strict && class == ConditionalJapaneseStarter;
            let relax = match ch {
                '〜' | '゠' => matches!(self, Self::CjkNormal | Self::CjkLoose),
                '々' | '〻' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' => {
                    matches!(self, Self::Loose | Self::CjkLoose)
                }
                '・' | '･' | '！' | '？' | '：' | '；' | '‼' | '⁇' | '⁈' | '⁉' => {
                    self == Self::CjkLoose
                }
                '‐' | '–' => {
                    self == Self::CjkLoose
                        && matches!(
                            previous,
                            Some((_, Ideographic | ConditionalJapaneseStarter))
                        )
                }
                _ => false,
            };
            // A hyphen beginning a run stays with the following letter.
            // Loose breaks can also make U+2010 a leading hyphen.
            let leading = (at == 0 || relax)
                && matches!(ch, '-' | '‐')
                && text[at + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|next| {
                        matches!(
                            break_property(next as u32),
                            Alphabetic | Ambiguous | ComplexContext
                        )
                    });
            if kana || relax || leading {
                let replacement = match (leading, ch.len_utf8()) {
                    (true, 1) => "A",
                    (true, 3) => "ℬ",
                    (false, 3) => "中",
                    (false, 4) => "𠀀",
                    _ => continue,
                };
                adjusted
                    .get_or_insert_with(|| text.to_owned())
                    .replace_range(at..at + replacement.len(), replacement);
            }
            if class != CombiningMark {
                previous = Some((ch, class));
            }
        }
        adjusted
    }
}

/// Loose CJK rules allow additional breaks next to wide units and
/// currency symbols. A numeric prefix and suffix behave differently.
fn loose_symbol_break(prev: char, before: BreakClass, ch: char, class: BreakClass) -> bool {
    use BreakClass::*;
    let currency = |c| matches!(c, '＄' | '￥' | '￡' | '￦' | '€' | '¤' | '±' | '№');
    let unit = matches!(ch, '％' | '‰' | '°' | '℃' | '℉' | '￠' | '‵' | '′' | '″');
    let eastern = |class| {
        matches!(
            class,
            Ideographic | ConditionalJapaneseStarter | HangulLvSyllable | HangulLvtSyllable
        )
    };
    (unit && (before == Numeric || eastern(before)))
        || (currency(ch) && matches!(before, Alphabetic | HebrewLetter))
        || (currency(prev)
            && (eastern(class)
                || matches!(class, Alphabetic | HebrewLetter | Numeric | OpenPunctuation)))
}
