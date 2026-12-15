//! Truncate the display label only. Keep the extension, version and current
//! search hit visible while the row or tile changes width.
use super::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

fn extension(name: &str, directory: bool) -> usize {
    name.rfind('.')
        .filter(|&dot| !directory && dot > 0 && dot + 1 < name.len())
        .unwrap_or(name.len())
}

pub(crate) fn match_range(name: &str, query: Option<&str>) -> Option<Range<usize>> {
    let query = query.filter(|s| !s.is_empty())?.to_lowercase();
    let lower = name.to_lowercase();
    let start = lower.find(&query)?;
    // Case folding can expand a single character. Highlight whole graphemes.
    let mut offset = 0;
    let mut first = None;
    for (i, part) in name.grapheme_indices(true) {
        offset += part.to_lowercase().len();
        if offset > start {
            first.get_or_insert(i);
        }
        if offset >= start + query.len() {
            return Some(first?..i + part.len());
        }
    }
    None
}

fn shorten(
    name: &str,
    directory: bool,
    highlights: &[Range<usize>],
    fits: impl Fn(&str) -> bool,
) -> (String, Vec<Range<usize>>) {
    if fits(name) {
        return (name.to_owned(), highlights.to_vec());
    }
    let mut boundaries: Vec<_> = name.grapheme_indices(true).map(|(i, _)| i).collect();
    boundaries.push(name.len());
    let count = boundaries.len() - 1;
    let ext = extension(name, directory);
    let stem = &name[..ext];
    let tail = stem
        .rfind(['-', '_', ' '])
        .filter(|&i| stem[i..].chars().any(|c| c.is_ascii_digit()))
        .unwrap_or(ext);
    let suffix = count - boundaries.partition_point(|&i| i < tail);

    // Measure candidates in the actual font. Trimming by byte count can cut
    // through emoji and overestimates how many wide glyphs fit in a tile.
    let candidate = |keep: usize, hit: Option<&Range<usize>>| {
        let end_count = (keep / 2).max(suffix.min(keep.saturating_sub(1)));
        let left = boundaries[keep - end_count];
        let right = boundaries[count - end_count];
        let mut label = String::new();
        let mut mapped = Vec::new();
        let mut previous = 0;
        // Map original hits through each retained slice. Re-running a regex
        // on the shortened text would invent matches at ellipses and anchors.
        let mut append = |part: Range<usize>| {
            if previous < part.start {
                label.push('…');
            }
            for hit in highlights {
                let start = hit.start.max(part.start);
                let end = hit.end.min(part.end);
                if start < end {
                    mapped.push(label.len() + start - part.start..label.len() + end - part.start);
                }
            }
            label.push_str(&name[part.clone()]);
            previous = part.end;
        };
        if let Some(hit) = hit
            && hit.end > left
            && hit.start < right
        {
            append(0..left.min(hit.start));
            append(hit.clone());
            append(right.max(hit.end)..name.len());
        } else {
            append(0..left);
            append(right..name.len());
        }
        (label, mapped)
    };
    let fit = |hit| {
        let mut best = None;
        let mut low = 0;
        let mut high = count;
        while low < high {
            let mid = low + (high - low) / 2;
            let label = candidate(mid, hit);
            if fits(&label.0) {
                best = Some(label);
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        best
    };
    // For a match wider than the column, tint the visible ends of the
    // name and leave the inserted ellipsis unmarked.
    highlights
        .first()
        .and_then(|hit| fit(Some(hit)))
        .or_else(|| fit(None))
        .unwrap_or_else(|| ("…".into(), vec![]))
}

pub(super) const ICON_SIZE: Pixels = px(19.);

pub(super) fn filename(
    name: String,
    directory: bool,
    theme: Theme,
    highlights: Vec<Range<usize>>,
    list_target: Option<Stateful<Div>>,
) -> impl IntoElement {
    let tile = list_target.is_none();
    gpui::canvas(
        move |bounds, window, cx| {
            let (inset, padding) = if tile {
                (px(0.), px(0.))
            } else {
                let gap = window.rem_size() * 0.75;
                (ICON_SIZE + gap, gap)
            };
            let available = (bounds.size.width - inset - padding).max(px(0.));
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            let name = name.replace(['\r', '\n', '\t'], " ");
            let (label, ranges) = shorten(&name, directory, &highlights, |text| {
                window
                    .text_system()
                    .shape_line(
                        text.to_owned().into(),
                        size,
                        &[style.to_run(text.len())],
                        None,
                    )
                    .width
                    <= available
            });
            let ext = extension(&label, directory);
            let mut cuts = vec![0, ext, label.len()];
            cuts.extend(ranges.iter().flat_map(|range| [range.start, range.end]));
            cuts.sort_unstable();
            let mut runs = Vec::new();
            for pair in cuts.windows(2).filter(|pair| pair[0] != pair[1]) {
                let mut run = style.to_run(pair[1] - pair[0]);
                if ranges.iter().any(|range| range.contains(&pair[0])) {
                    run.color = theme.text;
                    run.background_color = Some(theme.amber.opacity(0.35));
                } else if pair[0] >= ext {
                    run.color = theme.muted;
                }
                runs.push(run);
            }
            let line = window
                .text_system()
                .shape_line(label.into(), size, &runs, None);
            let mut origin = bounds.origin;
            let target = list_target.map(|target| {
                // Use the final shaped label, including truncation and search
                // highlights. Keep a small margin for imprecise pointer hits.
                let width = (inset + line.width + padding).min(bounds.size.width);
                let height = px(theme.row_height);
                let mut target = target.w(width).h(height).into_any_element();
                target.layout_as_root(bounds.size.map(gpui::AvailableSpace::Definite), window, cx);
                target.prepaint_at(
                    gpui::point(bounds.left(), bounds.center().y - height / 2.),
                    window,
                    cx,
                );
                target
            });
            origin.x += if tile {
                (bounds.size.width - line.width).max(px(0.)) / 2.
            } else {
                inset
            };
            (line, origin, target)
        },
        move |bounds, (line, origin, target), window, cx| {
            if let Some(mut target) = target {
                target.paint(window, cx);
            }
            let _ = line.paint_background(origin, bounds.size.height, window, cx);
            let _ = line.paint(origin, bounds.size.height, window, cx);
        },
    )
    .h(px(if tile { 20. } else { 24. }))
    .w_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(max: usize) -> impl Fn(&str) -> bool {
        move |s| s.graphemes(true).count() <= max
    }

    #[test]
    fn version_extension_and_search_survive_narrow_labels() {
        let name = "2026-12-14_Summer_Vacation_Final_Export_v03.mov";
        let (label, _) = shorten(name, false, &[], limit(31));
        assert!(
            label.starts_with("2026-12-14_") && label.ends_with("Export_v03.mov"),
            "{label}"
        );
        let (hit, ranges) = shorten(
            name,
            false,
            &[match_range(name, Some("vac")).unwrap()],
            limit(20),
        );
        assert_eq!(&hit[ranges[0].clone()], "Vac");
        assert!(hit.contains("Vac") && hit.ends_with("_v03.mov"), "{hit}");
        let (long, _) = shorten("very-long-filename.customextension", false, &[], limit(20));
        assert!(long.ends_with(".customextension"));
        assert_eq!(extension(".profile", false), 8);
        assert_eq!(extension("dir.ext", true), 7);
    }

    #[test]
    fn anchored_full_name_match_paints_only_visible_parts() {
        let name = "holiday-in-the-mountains.txt";
        let (label, hits) = shorten(
            name,
            false,
            std::slice::from_ref(&(0..name.len())),
            limit(12),
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(&label[hits[0].end..hits[1].start], "…");
        assert_eq!(hits[1].end, label.len());
    }

    #[test]
    fn unicode_and_combining_marks_are_never_split() {
        let text = "👩🏽‍🔧_İstanbul_v2.txt";
        let hit = match_range(text, Some("i")).unwrap();
        assert_eq!(&text[hit], "İ");
        let (label, _) = shorten(text, false, &[], limit(10));
        assert!(
            label.starts_with("👩🏽‍🔧") && label.ends_with("v2.txt"),
            "{label}"
        );
    }
}
