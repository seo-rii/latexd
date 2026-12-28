/// Resolve pdfpages' one-based page list in inclusion order. Bound each range
/// before iteration, and let callers enforce their own total expansion limit.
pub fn included_pdf_pages(
    options: Option<&str>,
    page_count: u32,
) -> impl Iterator<Item = u32> + '_ {
    let mut brace_depth = 0usize;
    let specification = options
        .unwrap_or_default()
        .split(|ch| match ch {
            '{' => {
                brace_depth += 1;
                false
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                false
            }
            ',' => brace_depth == 0,
            _ => false,
        })
        .find_map(|part| {
            let (key, value) = part.split_once('=')?;
            key.trim()
                .eq_ignore_ascii_case("pages")
                .then_some(value.trim())
        })
        .unwrap_or("1");
    let specification = specification
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
        .unwrap_or(specification);
    let endpoint = move |value: &str, default: u32| {
        let value = value.trim();
        if value.is_empty() {
            Some(default)
        } else if value.eq_ignore_ascii_case("last") {
            Some(page_count)
        } else {
            value.parse::<u32>().ok()
        }
    };
    let mut pages = specification
        .split(',')
        .filter_map(move |part| {
            if let Some((start, end)) = part.split_once('-') {
                Some((endpoint(start, 1)?, endpoint(end, page_count)?))
            } else {
                let page = endpoint(part, 1)?;
                Some((page, page))
            }
        })
        .flat_map(move |(start, end)| {
            let first = start.min(end).max(1);
            let last = start.max(end).min(page_count);
            (first..=last).map(move |page| {
                if start <= end {
                    page
                } else {
                    last - page + first
                }
            })
        })
        .peekable();
    let fallback = (page_count > 0 && pages.peek().is_none()).then_some(1);
    pages.chain(fallback)
}

#[cfg(test)]
mod tests {
    use super::included_pdf_pages;

    #[test]
    fn included_pdf_ranges_preserve_order_and_ignore_nested_options() {
        let pages = |options| included_pdf_pages(Some(options), 4).collect::<Vec<_>>();
        assert_eq!(pages("pages=1-last"), [1, 2, 3, 4]);
        assert_eq!(pages("pages=-"), [1, 2, 3, 4]);
        assert_eq!(pages("pages={-2,last-2,3-}"), [1, 2, 4, 3, 2, 3, 4]);
        assert_eq!(
            pages("pagecommand={a,pages=2}, Pages = {last,2,2}, fitpaper"),
            [4, 2, 2]
        );
        assert_eq!(pages("pages={0,8,bad}"), [1]);
        assert_eq!(included_pdf_pages(None, 4).collect::<Vec<_>>(), [1]);
        assert_eq!(included_pdf_pages(None, 0).next(), None);
    }

    #[test]
    fn included_pdf_ranges_are_clipped_before_iteration() {
        let pages = included_pdf_pages(Some("pages={4294967295-3,0-4294967295}"), 4);
        assert_eq!(pages.collect::<Vec<_>>(), [4, 3, 1, 2, 3, 4]);
        let mut reverse = included_pdf_pages(Some("pages=last-1"), u32::MAX);
        assert_eq!(reverse.next(), Some(u32::MAX));
        assert_eq!(reverse.next(), Some(u32::MAX - 1));
    }
}
