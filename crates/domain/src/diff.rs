//! Deterministic line- and word-level LCS text diff for comparing two legal
//! versions (e.g., *Loi de finances* N-1 vs N). Zero external dependencies.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffTag {
    Equal,
    Delete,
    Insert,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub tag: DiffTag,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffStats {
    pub equal_lines: usize,
    pub deleted_lines: usize,
    pub inserted_lines: usize,
    pub unchanged: bool,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordSpan {
    pub tag: DiffTag,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordDiffPair {
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub spans: Vec<WordSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionDiff {
    pub stats: DiffStats,
    pub lines: Vec<DiffLine>,
    /// Inline word-level diffs for paired Delete/Insert lines (e.g. `30 %` -> `31,4 %`).
    pub word_changes: Vec<WordDiffPair>,
    /// Compact unified-diff style rendering (` `, `-`, `+`).
    pub unified: String,
}

const MAX_LCS_CELLS: usize = 400_000;

/// Compute a deterministic line diff between `before` and `after`.
///
/// Falls back to a prefix/suffix-trimmed single hunk if the matrix would exceed
/// `MAX_LCS_CELLS` so very large documents remain bounded in memory and time.
pub fn diff_text(before: &str, after: &str) -> VersionDiff {
    let old_lines: Vec<&str> = split_lines(before);
    let new_lines: Vec<&str> = split_lines(after);

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];

    let mut out = Vec::with_capacity(old_lines.len().max(new_lines.len()));
    for (i, line) in old_lines[..prefix].iter().enumerate() {
        out.push(DiffLine {
            tag: DiffTag::Equal,
            old_line: Some(i + 1),
            new_line: Some(i + 1),
            text: (*line).to_owned(),
        });
    }

    let truncated = if old_mid.len().saturating_mul(new_mid.len()) <= MAX_LCS_CELLS {
        lcs_diff_lines(old_mid, new_mid, prefix, &mut out);
        false
    } else {
        for (i, line) in old_mid.iter().enumerate() {
            out.push(DiffLine {
                tag: DiffTag::Delete,
                old_line: Some(prefix + i + 1),
                new_line: None,
                text: (*line).to_owned(),
            });
        }
        for (j, line) in new_mid.iter().enumerate() {
            out.push(DiffLine {
                tag: DiffTag::Insert,
                old_line: None,
                new_line: Some(prefix + j + 1),
                text: (*line).to_owned(),
            });
        }
        true
    };

    let old_tail_start = old_lines.len() - suffix;
    let new_tail_start = new_lines.len() - suffix;
    for k in 0..suffix {
        out.push(DiffLine {
            tag: DiffTag::Equal,
            old_line: Some(old_tail_start + k + 1),
            new_line: Some(new_tail_start + k + 1),
            text: old_lines[old_tail_start + k].to_owned(),
        });
    }

    let mut equal_lines = 0usize;
    let mut deleted_lines = 0usize;
    let mut inserted_lines = 0usize;
    let mut unified = String::new();
    for line in &out {
        let marker = match line.tag {
            DiffTag::Equal => {
                equal_lines += 1;
                ' '
            }
            DiffTag::Delete => {
                deleted_lines += 1;
                '-'
            }
            DiffTag::Insert => {
                inserted_lines += 1;
                '+'
            }
        };
        unified.push(marker);
        unified.push(' ');
        unified.push_str(&line.text);
        unified.push('\n');
    }

    let word_changes = build_word_changes(&out);

    VersionDiff {
        stats: DiffStats {
            equal_lines,
            deleted_lines,
            inserted_lines,
            unchanged: deleted_lines == 0 && inserted_lines == 0,
            truncated,
        },
        lines: out,
        word_changes,
        unified,
    }
}

/// Compute a deterministic token/word-level diff preserving whitespace runs.
pub fn diff_words(before: &str, after: &str) -> Vec<WordSpan> {
    let old_toks = split_word_tokens(before);
    let new_toks = split_word_tokens(after);
    if old_toks.len().saturating_mul(new_toks.len()) > MAX_LCS_CELLS {
        let mut out = Vec::new();
        if !before.is_empty() {
            out.push(WordSpan {
                tag: DiffTag::Delete,
                text: before.to_owned(),
            });
        }
        if !after.is_empty() {
            out.push(WordSpan {
                tag: DiffTag::Insert,
                text: after.to_owned(),
            });
        }
        return out;
    }
    let m = old_toks.len();
    let n = new_toks.len();
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if old_toks[i] == new_toks[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }
    let mut raw: Vec<WordSpan> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if old_toks[i] == new_toks[j] {
            push_word_span(&mut raw, DiffTag::Equal, old_toks[i]);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            push_word_span(&mut raw, DiffTag::Delete, old_toks[i]);
            i += 1;
        } else {
            push_word_span(&mut raw, DiffTag::Insert, new_toks[j]);
            j += 1;
        }
    }
    while i < m {
        push_word_span(&mut raw, DiffTag::Delete, old_toks[i]);
        i += 1;
    }
    while j < n {
        push_word_span(&mut raw, DiffTag::Insert, new_toks[j]);
        j += 1;
    }
    raw
}

fn push_word_span(out: &mut Vec<WordSpan>, tag: DiffTag, tok: &str) {
    if let Some(last) = out.last_mut()
        && last.tag == tag
    {
        last.text.push_str(tok);
        return;
    }
    out.push(WordSpan {
        tag,
        text: tok.to_owned(),
    });
}

fn split_word_tokens(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0usize;
    let mut in_ws: Option<bool> = None;
    for (idx, ch) in input.char_indices() {
        let ws = ch.is_whitespace();
        match in_ws {
            None => in_ws = Some(ws),
            Some(prev) if prev != ws => {
                tokens.push(&input[start..idx]);
                start = idx;
                in_ws = Some(ws);
            }
            Some(_) => {}
        }
    }
    if start < input.len() {
        tokens.push(&input[start..]);
    }
    tokens
}

fn build_word_changes(lines: &[DiffLine]) -> Vec<WordDiffPair> {
    let mut pairs = Vec::new();
    let mut i = 0usize;
    while i + 1 < lines.len() {
        if lines[i].tag == DiffTag::Delete && lines[i + 1].tag == DiffTag::Insert {
            pairs.push(WordDiffPair {
                old_line: lines[i].old_line,
                new_line: lines[i + 1].new_line,
                spans: diff_words(&lines[i].text, &lines[i + 1].text),
            });
            i += 2;
        } else {
            i += 1;
        }
    }
    pairs
}

fn split_lines(input: &str) -> Vec<&str> {
    if input.is_empty() {
        return Vec::new();
    }
    input.lines().collect()
}

fn lcs_diff_lines(old: &[&str], new: &[&str], offset: usize, out: &mut Vec<DiffLine>) {
    let m = old.len();
    let n = new.len();
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];

    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if old[i] == new[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < m && j < n {
        if old[i] == new[j] {
            out.push(DiffLine {
                tag: DiffTag::Equal,
                old_line: Some(offset + i + 1),
                new_line: Some(offset + j + 1),
                text: old[i].to_owned(),
            });
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            out.push(DiffLine {
                tag: DiffTag::Delete,
                old_line: Some(offset + i + 1),
                new_line: None,
                text: old[i].to_owned(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                tag: DiffTag::Insert,
                old_line: None,
                new_line: Some(offset + j + 1),
                text: new[j].to_owned(),
            });
            j += 1;
        }
    }
    while i < m {
        out.push(DiffLine {
            tag: DiffTag::Delete,
            old_line: Some(offset + i + 1),
            new_line: None,
            text: old[i].to_owned(),
        });
        i += 1;
    }
    while j < n {
        out.push(DiffLine {
            tag: DiffTag::Insert,
            old_line: None,
            new_line: Some(offset + j + 1),
            text: new[j].to_owned(),
        });
        j += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_text_reports_unchanged() {
        let d = diff_text(
            "Article 219\nTaux normal 25 %.",
            "Article 219\nTaux normal 25 %.",
        );
        assert!(d.stats.unchanged);
        assert_eq!(d.stats.equal_lines, 2);
        assert_eq!(d.stats.deleted_lines, 0);
        assert_eq!(d.stats.inserted_lines, 0);
    }

    #[test]
    fn detects_inserted_and_deleted_lines() {
        let old = "I. Le taux est fixé à 30 %.\nII. Disposition inchangée.\n";
        let new =
            "I. Le taux est fixé à 31,4 %.\nII. Disposition inchangée.\nIII. Alinéa ajouté.\n";
        let d = diff_text(old, new);
        assert!(!d.stats.unchanged);
        assert_eq!(d.stats.deleted_lines, 1);
        assert_eq!(d.stats.inserted_lines, 2);
        assert_eq!(d.stats.equal_lines, 1);
        assert!(d.unified.contains("- I. Le taux est fixé à 30 %."));
        assert!(d.unified.contains("+ I. Le taux est fixé à 31,4 %."));
        assert!(d.unified.contains("+ III. Alinéa ajouté."));
    }

    #[test]
    fn handles_empty_inputs() {
        assert!(diff_text("", "").stats.unchanged);
        let ins = diff_text("", "ligne 1\nligne 2");
        assert_eq!(ins.stats.inserted_lines, 2);
        assert_eq!(ins.stats.deleted_lines, 0);
    }

    #[test]
    fn computes_inline_word_level_changes() {
        let d = diff_text(
            "Le taux du PFU est fixé à 30 %.",
            "Le taux du PFU est fixé à 31,4 %.",
        );
        assert_eq!(d.word_changes.len(), 1);
        let spans = &d.word_changes[0].spans;
        assert!(
            spans
                .iter()
                .any(|s| s.tag == DiffTag::Delete && s.text.contains("30"))
        );
        assert!(
            spans
                .iter()
                .any(|s| s.tag == DiffTag::Insert && s.text.contains("31,4"))
        );
    }
}
