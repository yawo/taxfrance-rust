//! Deterministic chunking for the M0 walking skeleton.
//!
//! This is intentionally not the final BGE-M3 tokenizer chunker. It splits on
//! paragraph and sentence boundaries using byte offsets and records a distinct
//! `chunker_version`, so the M2 tokenizer implementation produces a new
//! embedding/chunk generation rather than silently changing identity.

use frenchadmin_domain::Chunk;

use crate::ParseError;

pub const M0_CHUNKER_VERSION: &str = "m0-chars-v1";
pub const LEGAL_CHUNKER_VERSION: &str = "m2-legal-chars-v1";
pub const M0_MAX_CHARS: usize = 3_000;
pub const M0_OVERLAP_CHARS: usize = 300;
pub const M0_MIN_CHARS: usize = 200;

/// Exact ordered French legal separators from `04-specs/parser-chunker.md`
/// (Python parity baseline).
pub const LEGAL_SEPARATORS: &[&str] = &[
    "\nI. ", "\nII. ", "\nIII. ", "\nIV. ", "\nV. ", "\n1° ", "\n2° ", "\n3° ", "\n4° ", "\n5° ",
    "\na) ", "\nb) ", "\nc) ", "\nd) ", "\ne) ", "\nA) ", "\nB) ", "\nC) ", "\nD) ", "\nE) ",
    "\na. ", "\nb. ", "\nc. ", "\nd. ", "\ne. ", "\nA. ", "\nB. ", "\nC. ", "\nD. ", "\nE. ",
    "\n- ", "\n\n", "\n", ". ", " ",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkSpec {
    pub chunker_version: String,
    pub max_chars: usize,
    pub overlap_chars: usize,
    pub min_chars: usize,
}

impl Default for ChunkSpec {
    fn default() -> Self {
        Self {
            chunker_version: M0_CHUNKER_VERSION.to_owned(),
            max_chars: M0_MAX_CHARS,
            overlap_chars: M0_OVERLAP_CHARS,
            min_chars: M0_MIN_CHARS,
        }
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

/// Find the best split end at or before `max_end`, preferring paragraph and
/// sentence boundaries. Returns a byte offset that is strictly greater than
/// `start`.
fn choose_split_end(text: &str, start: usize, max_end: usize, min_chars: usize) -> usize {
    choose_split_end_with(text, start, max_end, min_chars, &["\n\n", "\n", ". ", " "])
}

fn choose_split_end_with(
    text: &str,
    start: usize,
    max_end: usize,
    min_chars: usize,
    separators: &[&str],
) -> usize {
    let window = &text[start..max_end];
    let min_end = (start + min_chars).min(max_end);

    // Ordered from strongest to weakest boundary. Keep the separator at the
    // end of the chunk so the next chunk begins after it.
    for separator in separators {
        if let Some(relative) = window.rfind(separator) {
            let candidate = start + relative + separator.len();
            if candidate >= min_end && candidate > start {
                return floor_char_boundary(text, candidate);
            }
        }
    }

    floor_char_boundary(text, max_end)
}

fn snap_overlap_start(text: &str, start: usize, end: usize, overlap_bytes: usize) -> usize {
    let mut next_start = end.saturating_sub(overlap_bytes);
    next_start = ceil_char_boundary(text, next_start);
    if next_start <= start {
        return end;
    }
    // Avoid starting the next chunk mid-word when a whitespace boundary exists
    // near the overlap start.
    if next_start > 0
        && !text[..next_start].ends_with(char::is_whitespace)
        && let Some(rel) = text[next_start..end].find(char::is_whitespace)
    {
        let ws_end = next_start + rel;
        let trimmed = ws_end
            + text[ws_end..]
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum::<usize>();
        if trimmed < end && trimmed > start {
            return trimmed;
        }
    }
    next_start
}

/// Split `text` into half-open byte ranges `[start, end)` using the spec's
/// `separators` list and word-boundary-safe overlap for `m2-legal-chars-v1`.
pub fn chunk_ranges_legal(text: &str, spec: &ChunkSpec) -> Vec<(u32, u32)> {
    if text.is_empty() || spec.max_chars == 0 {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let max_end = ceil_char_boundary(text, (start + spec.max_chars).min(text.len()));
        if max_end >= text.len() {
            ranges.push((start as u32, text.len() as u32));
            break;
        }
        let mut end = choose_split_end_with(text, start, max_end, spec.min_chars, LEGAL_SEPARATORS);
        if end <= start {
            end = max_end;
        }
        ranges.push((start as u32, end as u32));
        start = snap_overlap_start(text, start, end, spec.overlap_chars);
    }
    ranges
}

/// Split `text` into half-open byte ranges `[start, end)`.
pub fn chunk_ranges(text: &str, spec: &ChunkSpec) -> Vec<(u32, u32)> {
    if text.is_empty() {
        return Vec::new();
    }
    if spec.max_chars == 0 {
        return Vec::new();
    }

    let mut ranges = Vec::new();
    let mut start = 0usize;

    while start < text.len() {
        let max_end = ceil_char_boundary(text, (start + spec.max_chars).min(text.len()));
        if max_end >= text.len() {
            ranges.push((start as u32, text.len() as u32));
            break;
        }

        let mut end = choose_split_end(text, start, max_end, spec.min_chars);
        if end <= start {
            end = max_end;
        }

        ranges.push((start as u32, end as u32));

        let mut next_start = end.saturating_sub(spec.overlap_chars);
        next_start = ceil_char_boundary(text, next_start);
        if next_start <= start {
            next_start = end;
        }
        start = next_start;
    }

    ranges
}

/// Chunk a unit's immutable `display_text` into content-addressed chunks.
pub fn chunk_unit(
    unit_id: frenchadmin_domain::UnitId,
    display_text: &str,
    spec: &ChunkSpec,
) -> Result<Vec<Chunk>, ParseError> {
    if display_text.len() > u32::MAX as usize {
        return Err(ParseError::LimitExceeded {
            limit: "display_text bytes",
            value: display_text.len() as u64,
            max: u64::from(u32::MAX),
        });
    }
    let ranges = chunk_ranges(display_text, spec);
    let mut chunks = Vec::with_capacity(ranges.len());

    for (byte_start, byte_end) in ranges {
        let text = display_text
            .get(byte_start as usize..byte_end as usize)
            .ok_or(ParseError::InvalidOffset {
                start: byte_start as usize,
                end: byte_end as usize,
                len: display_text.len(),
            })?;

        if text.trim().is_empty() {
            continue;
        }

        let ordinal = chunks.len() as u32 + 1;
        let digest = frenchadmin_domain::chunk_content_digest(
            &spec.chunker_version,
            ordinal,
            byte_start,
            byte_end,
            text,
        );
        let chunk_id =
            frenchadmin_domain::chunk_id(unit_id, &spec.chunker_version, ordinal, digest);

        chunks.push(Chunk {
            chunk_id,
            unit_id,
            chunker_version: spec.chunker_version.clone(),
            ordinal,
            byte_start,
            byte_end,
            content_digest: digest,
            text: text.to_owned(),
        });
    }

    Ok(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_one_chunk() {
        let spec = ChunkSpec::default();
        let ranges = chunk_ranges("Bonjour le monde.", &spec);
        assert_eq!(ranges, vec![(0, 17)]);
    }

    #[test]
    fn boundaries_are_utf8_safe() {
        let spec = ChunkSpec {
            max_chars: 10,
            overlap_chars: 2,
            min_chars: 2,
            ..ChunkSpec::default()
        };
        let text = "ééééééééééééééé";
        let ranges = chunk_ranges(text, &spec);
        assert!(!ranges.is_empty());
        for (start, end) in ranges {
            assert!(text.is_char_boundary(start as usize));
            assert!(text.is_char_boundary(end as usize));
            assert!(end > start);
        }
    }

    #[test]
    fn legal_chunker_prefers_legal_separators_and_word_boundary_overlap() {
        let spec = ChunkSpec {
            chunker_version: LEGAL_CHUNKER_VERSION.to_owned(),
            max_chars: 70,
            overlap_chars: 15,
            min_chars: 10,
        };
        let text = "Intro longue avec des mots.\nI. Premier point juridique complet.\nII. Second point juridique détaillé avec du texte.";
        let ranges = chunk_ranges_legal(text, &spec);
        assert!(ranges.len() >= 2, "{ranges:?}");
        for (start, end) in &ranges {
            let slice = &text[*start as usize..*end as usize];
            if *start > 0 {
                // Next chunk must not start in the middle of an ASCII/UTF-8 word.
                assert!(
                    text[..*start as usize].ends_with(char::is_whitespace),
                    "mid-word start at {start}: {slice:?}"
                );
            }
        }
    }

    #[test]
    fn chunks_cover_text_with_overlap_and_progress() {
        let spec = ChunkSpec {
            max_chars: 40,
            overlap_chars: 8,
            min_chars: 10,
            ..ChunkSpec::default()
        };
        let text =
            "Premier paragraphe.\n\nDeuxième paragraphe avec du texte.\n\nTroisième paragraphe.";
        let ranges = chunk_ranges(text, &spec);
        assert!(ranges.len() >= 2);
        assert_eq!(ranges.first().unwrap().0, 0);
        assert_eq!(ranges.last().unwrap().1 as usize, text.len());
        for pair in ranges.windows(2) {
            assert!(pair[1].0 >= pair[0].0);
            assert!(pair[1].1 > pair[0].1);
        }
    }
}
