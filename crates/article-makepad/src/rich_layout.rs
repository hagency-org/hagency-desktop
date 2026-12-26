//! Mixed-face text layout shared by selection, native IME and rendering.
use std::{collections::HashMap, rc::Rc};
use makepad_widgets::{
    *,
    text::{
        layouter::{LaidoutText, LaidoutRow},
        substr::Substr,
        geom::{Point, Size as TextSize},
        line_break::PrecedingContext,
    },
};
use unicode_segmentation::UnicodeSegmentation;
use super::document::Mark;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StyleFace {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

impl StyleFace {
    const NORMAL: Self = Self {
        bold: false,
        italic: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StyleRun {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) face: StyleFace,
}

/// Converts an arbitrary slice of [`Mark`]s into sorted, non-overlapping,
/// adjacent-merged [`StyleRun`] intervals in O(M) when already sorted & disjoint
/// (the common case for normalized `Block::marks`) or O(M log M) in the general case.
pub(crate) fn build_style_runs(text_len: usize, marks: &[Mark]) -> Vec<StyleRun> {
    if marks.is_empty() || text_len == 0 {
        return Vec::new();
    }

    // Fast O(M) path for already-sorted, non-overlapping marks (the invariant of Block::marks).
    let mut is_sorted_disjoint = true;
    let mut prev_end = 0usize;
    for m in marks {
        if m.start < prev_end || m.start > m.end {
            is_sorted_disjoint = false;
            break;
        }
        prev_end = m.end;
    }

    if is_sorted_disjoint {
        let mut runs: Vec<StyleRun> = Vec::with_capacity(marks.len());
        for m in marks {
            if !m.bold && !m.italic {
                continue;
            }
            let start = m.start.min(text_len);
            let end = m.end.min(text_len);
            if start >= end {
                continue;
            }
            let face = StyleFace {
                bold: m.bold,
                italic: m.italic,
            };
            if let Some(last) = runs.last_mut()
                && last.end == start
                && last.face == face
            {
                last.end = end;
            } else {
                runs.push(StyleRun { start, end, face });
            }
        }
        return runs;
    }

    // General O(M log M) endpoint sweep for overlapping or unsorted marks.
    // Event: (byte_pos, bold_delta, italic_delta)
    let mut events: Vec<(usize, i32, i32)> = Vec::with_capacity(marks.len() * 2);
    for m in marks {
        if !m.bold && !m.italic {
            continue;
        }
        let start = m.start.min(text_len);
        let end = m.end.min(text_len);
        if start >= end {
            continue;
        }
        let db = i32::from(m.bold);
        let di = i32::from(m.italic);
        events.push((start, db, di));
        events.push((end, -db, -di));
    }
    if events.is_empty() {
        return Vec::new();
    }
    events.sort_unstable_by_key(|e| e.0);

    let mut runs: Vec<StyleRun> = Vec::with_capacity(marks.len());
    let mut bold_depth = 0i32;
    let mut italic_depth = 0i32;
    let mut idx = 0usize;
    while idx < events.len() {
        let pos = events[idx].0;
        while idx < events.len() && events[idx].0 == pos {
            bold_depth += events[idx].1;
            italic_depth += events[idx].2;
            idx += 1;
        }
        if idx < events.len() {
            let next_pos = events[idx].0;
            if next_pos > pos && (bold_depth > 0 || italic_depth > 0) {
                let face = StyleFace {
                    bold: bold_depth > 0,
                    italic: italic_depth > 0,
                };
                if let Some(last) = runs.last_mut()
                    && last.end == pos
                    && last.face == face
                {
                    last.end = next_pos;
                } else {
                    runs.push(StyleRun {
                        start: pos,
                        end: next_pos,
                        face,
                    });
                }
            }
        }
    }
    runs
}

/// Monotonic O(1)-amortized style cursor over sorted, disjoint [`StyleRun`]s.
struct StyleCursor<'a> {
    runs: &'a [StyleRun],
    idx: usize,
}

impl<'a> StyleCursor<'a> {
    fn new(runs: &'a [StyleRun]) -> Self {
        Self { runs, idx: 0 }
    }

    #[inline]
    fn advance_to(&mut self, pos: usize) {
        while self.idx < self.runs.len() && self.runs[self.idx].end <= pos {
            self.idx += 1;
        }
    }

    /// Returns `(face, run_end)` where `face` is uniform on `[pos..run_end)`.
    #[inline]
    fn face_and_limit(&mut self, pos: usize, text_len: usize) -> (StyleFace, usize) {
        self.advance_to(pos);
        if let Some(run) = self.runs.get(self.idx) {
            if pos >= run.start {
                (run.face, run.end)
            } else {
                (StyleFace::NORMAL, run.start)
            }
        } else {
            (StyleFace::NORMAL, text_len)
        }
    }
}

/// Splits `text` into styled word chunks in O(N + M) without per-word `Vec` allocations
/// or redundant grapheme scans for single-style words.
#[cfg(test)]
pub(crate) fn collect_styled_chunks<'a>(
    text: &'a str,
    marks: &[Mark],
    out: &mut Vec<(usize, &'a str, StyleFace)>,
) {
    out.clear();
    let runs = build_style_runs(text.len(), marks);
    let mut cursor = StyleCursor::new(&runs);
    let text_len = text.len();

    for (word_start, word) in text.split_word_bound_indices() {
        let word_end = word_start + word.len();
        let (first_face, limit) = cursor.face_and_limit(word_start, text_len);
        // Fast path: 99%+ of words live inside a single style run -> O(1), no grapheme scan.
        if word_end <= limit {
            out.push((word_start, word, first_face));
            continue;
        }
        // Slow path: word crosses a style boundary; split at grapheme boundaries.
        let mut run = 0usize;
        let mut previous = first_face;
        for (i, _) in word.grapheme_indices(true).skip(1) {
            let (next, _) = cursor.face_and_limit(word_start + i, text_len);
            if next != previous {
                out.push((word_start + run, &word[run..i], previous));
                run = i;
                previous = next;
            }
        }
        out.push((word_start + run, &word[run..], previous));
    }
}

pub fn layout(
    cx: &mut Cx,
    normal: &DrawText,
    bold: &DrawText,
    italic: &DrawText,
    both: &DrawText,
    text: &str,
    marks: &[Mark],
    width: Option<f32>,
) -> Rc<LaidoutText> {
    if marks.is_empty() {
        return normal.layout(cx, 0.0, 0.0, width, width.is_some(), Align::default(), text);
    }
    let runs = build_style_runs(text.len(), marks);
    if runs.is_empty() {
        return normal.layout(cx, 0.0, 0.0, width, width.is_some(), Align::default(), text);
    }

    let parent = Substr::from(text);
    let empty = normal.layout(cx, 0.0, 0.0, None, false, Align::default(), "");
    let seed = empty.rows[0].clone();
    let mut rows = Vec::new();
    let mut row = seed.clone();
    row.glyphs.clear();
    row.width_in_lpxs = 0.0;
    let mut row_start = 0;
    let mut y = 0.0;
    let finish = |rows: &mut Vec<LaidoutRow>,
                  row: &mut LaidoutRow,
                  end: usize,
                  newline: bool,
                  start: &mut usize,
                  y: &mut f32| {
        row.text = parent.substr(*start..end);
        row.newline = newline;
        row.origin_in_lpxs = Point::new(0.0, *y + row.ascender_in_lpxs);
        *y += (row.ascender_in_lpxs - row.descender_in_lpxs + row.line_gap_in_lpxs)
            * row.line_spacing_scale;
        rows.push(row.clone());
        *row = seed.clone();
        row.glyphs.clear();
        row.width_in_lpxs = 0.0;
        *start = end;
    };

    // Per-pass word shaping cache eliminates thousands of redundant `DrawText::layout` calls
    // for spaces, punctuation, and repeated words while keeping identical glyph positioning.
    let mut shaped_cache: HashMap<(StyleFace, &str), Rc<LaidoutText>> = HashMap::with_capacity(256);
    let mut word_chunks: Vec<(usize, &str, StyleFace)> = Vec::with_capacity(4);
    let mut cursor = StyleCursor::new(&runs);
    let text_len = text.len();

    let face_drawer = |face: StyleFace| match (face.bold, face.italic) {
        (true, true) => both,
        (true, false) => bold,
        (false, true) => italic,
        (false, false) => normal,
    };

    // Shape whole words where possible, keeping ligatures and kerning. Long words
    // are split only at grapheme boundaries. CJK word boundaries wrap naturally.
    for (word_start, word) in text.split_word_bound_indices() {
        word_chunks.clear();
        let word_end = word_start + word.len();
        let (first_face, limit) = cursor.face_and_limit(word_start, text_len);
        if word_end <= limit {
            word_chunks.push((word_start, word, first_face));
        } else {
            let mut run = 0usize;
            let mut previous = first_face;
            for (i, _) in word.grapheme_indices(true).skip(1) {
                let (next, _) = cursor.face_and_limit(word_start + i, text_len);
                if next != previous {
                    word_chunks.push((word_start + run, &word[run..i], previous));
                    run = i;
                    previous = next;
                }
            }
            word_chunks.push((word_start + run, &word[run..], previous));
        }

        for &(start, chunk, face) in &word_chunks {
            if chunk == "\n" || chunk == "\r\n" {
                finish(&mut rows, &mut row, start, true, &mut row_start, &mut y);
                row_start = start + chunk.len();
                continue;
            }
            let styled = face_drawer(face);
            let shaped = shaped_cache
                .entry((face, chunk))
                .or_insert_with(|| styled.layout(cx, 0.0, 0.0, None, false, Align::default(), chunk))
                .clone();

            let mut append_shaped = |offset: usize, laidout: &LaidoutText| {
                let Some(fragment) = laidout.rows.first() else {
                    return;
                };
                if width.is_some_and(|w| {
                    row.width_in_lpxs > 0.0 && row.width_in_lpxs + fragment.width_in_lpxs > w
                }) {
                    finish(&mut rows, &mut row, offset, false, &mut row_start, &mut y);
                }
                for glyph in &fragment.glyphs {
                    let mut g = glyph.clone();
                    g.cluster += offset - row_start;
                    g.origin_in_lpxs.x += row.width_in_lpxs;
                    row.glyphs.push(g);
                }
                row.width_in_lpxs += fragment.width_in_lpxs;
                row.ascender_in_lpxs = row.ascender_in_lpxs.max(fragment.ascender_in_lpxs);
                row.descender_in_lpxs = row.descender_in_lpxs.min(fragment.descender_in_lpxs);
                row.line_gap_in_lpxs = row.line_gap_in_lpxs.max(fragment.line_gap_in_lpxs);
            };

            if width.is_some_and(|w| shaped.size_in_lpxs.width > w) {
                for (i, grapheme) in chunk.grapheme_indices(true) {
                    let piece = shaped_cache
                        .entry((face, grapheme))
                        .or_insert_with(|| {
                            styled.layout(cx, 0.0, 0.0, None, false, Align::default(), grapheme)
                        })
                        .clone();
                    append_shaped(start + i, &piece);
                }
            } else {
                append_shaped(start, &shaped);
            }
        }
    }
    finish(
        &mut rows,
        &mut row,
        text.len(),
        false,
        &mut row_start,
        &mut y,
    );
    let max = rows.iter().map(|r| r.width_in_lpxs).fold(0.0, f32::max);
    // JIT PORT: upstream's LaidoutText also carries run-joining state. This
    // layout is a whole paragraph, so the next run starts after all of it.
    let mut line_break_before_next_run = PrecedingContext::PARAGRAPH_START;
    line_break_before_next_run.append(text);
    Rc::new(LaidoutText {
        text: parent,
        size_in_lpxs: TextSize::new(max, y),
        rows,
        has_missing_glyph: false,
        is_truncated: false,
        line_break_before_next_run,
        is_trailing_glue_reserved: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_chunks<'a>(text: &'a str, marks: &[Mark]) -> Vec<(usize, &'a str, StyleFace)> {
        let mut out = Vec::new();
        let flags = |pos: usize| {
            let mut f = StyleFace::NORMAL;
            for m in marks {
                if pos >= m.start && pos < m.end {
                    f.bold |= m.bold;
                    f.italic |= m.italic;
                }
            }
            f
        };
        for (word_start, word) in text.split_word_bound_indices() {
            let mut run = 0;
            let mut previous = flags(word_start);
            for (i, _) in word.grapheme_indices(true).skip(1) {
                let next = flags(word_start + i);
                if next != previous {
                    out.push((word_start + run, &word[run..i], previous));
                    run = i;
                    previous = next;
                }
            }
            out.push((word_start + run, &word[run..], previous));
        }
        out
    }

    fn build_10k_formatted_article() -> (String, Vec<Mark>) {
        let sentence = "Makepad renders rich formatted articles with bold words, italic phrases, CJK中文, and emoji 🎉 smoothly. ";
        let mut text = String::with_capacity(11_000);
        let mut marks = Vec::with_capacity(220);
        while text.len() < 10_000 {
            let base = text.len();
            text.push_str(sentence);
            // Add a bold mark and an overlapping italic mark per sentence (~200+ marks total).
            let b_start = base + 16; // "rich formatted"
            let b_end = base + 30;
            let i_start = base + 21; // overlaps bold ("formatted articles")
            let i_end = base + 39;
            marks.push(Mark {
                start: b_start,
                end: b_end,
                bold: true,
                italic: false,
                link: None,
            });
            marks.push(Mark {
                start: i_start,
                end: i_end,
                bold: false,
                italic: true,
                link: None,
            });
        }
        (text, marks)
    }

    #[test]
    fn style_cursor_matches_naive_scan_on_overlapping_multibyte_and_10k_article() {
        // Test overlapping, unsorted, mid-word, CJK, and emoji marks.
        let sample = "Hello世界! bold_and_italic 🎉\nSecond line";
        let marks = vec![
            Mark {
                start: 14,
                end: 24,
                bold: false,
                italic: true,
                link: None,
            },
            Mark {
                start: 9,
                end: 18,
                bold: true,
                italic: false,
                link: None,
            },
            Mark {
                start: 0,
                end: 11,
                bold: true,
                italic: false,
                link: Some("https://example.org".into()),
            },
        ];
        let expected = naive_chunks(sample, &marks);
        let mut actual = Vec::new();
        collect_styled_chunks(sample, &marks, &mut actual);
        assert_eq!(actual, expected);

        // 10,000-char formatted article equivalence + steady-state speedup benchmark.
        let (article, article_marks) = build_10k_formatted_article();
        assert!(article.len() >= 10_000 && article_marks.len() >= 180);

        // Warm up both paths once so JIT lazy compilation is excluded from steady-state timings.
        let naive = naive_chunks(&article, &article_marks);
        let mut fast = Vec::new();
        collect_styled_chunks(&article, &article_marks, &mut fast);
        assert_eq!(fast, naive, "O(N+M) sweep must produce 100% identical styled chunks");

        const ITERS: usize = 10;
        let t_naive = std::time::Instant::now();
        for _ in 0..ITERS {
            let _ = std::hint::black_box(naive_chunks(&article, &article_marks));
        }
        let naive_elapsed = t_naive.elapsed();

        let t_fast = std::time::Instant::now();
        for _ in 0..ITERS {
            collect_styled_chunks(&article, &article_marks, &mut fast);
            std::hint::black_box(&fast);
        }
        let fast_elapsed = t_fast.elapsed();

        assert!(
            fast_elapsed < naive_elapsed,
            "O(N+M) style sweep ({fast_elapsed:?}) should beat naive O(N*M) scan ({naive_elapsed:?})"
        );
        eprintln!(
            "[bench rich_layout chunking {ITERS}x 10k chars, {} marks] naive={:?}, fast={:?}, speedup={:.1}x",
            article_marks.len(),
            naive_elapsed,
            fast_elapsed,
            naive_elapsed.as_secs_f64() / fast_elapsed.as_secs_f64().max(1e-9)
        );
    }
}
