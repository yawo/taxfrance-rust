//! Watchlist *veille fiscale* digest renderers: Atom 1.0 XML feed + Markdown/HTML briefing.
//!
//! Privacy note: private dossier titles/IDs may be attached ONLY for privileged local/CLI output
//! (`include_dossiers = true`). Public/unauthenticated Atom feeds must pass empty `affected_dossiers`.

use frenchadmin_domain::diff::WordDiffPair;
use serde::{Deserialize, Serialize};

use crate::export::escape_html;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchDigestEntry {
    pub watch_id: String,
    pub label: String,
    pub pattern: String,
    pub match_reason: String,
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub observed_at: String,
    #[serde(default)]
    pub word_changes_preview: Vec<WordDiffPair>,
    #[serde(default)]
    pub affected_dossiers: Vec<(String, String)>,
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn summarize_word_changes(changes: &[WordDiffPair]) -> String {
    if changes.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for pair in changes.iter().take(3) {
        let mut s = String::new();
        for sp in &pair.spans {
            match sp.tag {
                frenchadmin_domain::DiffTag::Delete => s.push_str(&format!("[-{}]", sp.text)),
                frenchadmin_domain::DiffTag::Insert => s.push_str(&format!("[+{}]", sp.text)),
                frenchadmin_domain::DiffTag::Equal => s.push_str(&sp.text),
            }
        }
        parts.push(s.trim().to_owned());
    }
    parts.join(" | ")
}

/// Render an RFC 4287 Atom 1.0 XML feed from watch diff entries.
/// Caller is responsible for excluding private dossier references when unauthenticated.
pub fn render_watch_atom(
    feed_title: &str,
    updated_at: &str,
    entries: &[WatchDigestEntry],
) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<feed xmlns=\"http://www.w3.org/2005/Atom\">\n");
    out.push_str(&format!("  <title>{}</title>\n", escape_xml(feed_title)));
    out.push_str("  <id>urn:frenchadmin:watchlists:feed</id>\n");
    out.push_str(&format!(
        "  <updated>{}</updated>\n",
        escape_xml(updated_at)
    ));
    for e in entries {
        let id = format!(
            "urn:frenchadmin:watch:{}:{}:{}:{}",
            e.watch_id, e.corpus, e.source_id, e.observed_at
        );
        let title = format!(
            "[{}] {} ({}:{})",
            e.label,
            e.title.as_deref().unwrap_or(&e.source_id),
            e.corpus,
            e.source_id
        );
        let mut summary = format!("Règle « {} » — motif : {}.", e.pattern, e.match_reason);
        let diff_s = summarize_word_changes(&e.word_changes_preview);
        if !diff_s.is_empty() {
            summary.push_str(&format!(" Extrait diff : {diff_s}"));
        }
        if !e.affected_dossiers.is_empty() {
            let ds: Vec<&str> = e
                .affected_dossiers
                .iter()
                .map(|(_, t)| t.as_str())
                .collect();
            summary.push_str(&format!(" Dossiers concernés : {}.", ds.join(", ")));
        }
        out.push_str("  <entry>\n");
        out.push_str(&format!("    <id>{}</id>\n", escape_xml(&id)));
        out.push_str(&format!("    <title>{}</title>\n", escape_xml(&title)));
        out.push_str(&format!(
            "    <updated>{}</updated>\n",
            escape_xml(&e.observed_at)
        ));
        out.push_str(&format!(
            "    <summary type=\"text\">{}</summary>\n",
            escape_xml(&summary)
        ));
        out.push_str("  </entry>\n");
    }
    out.push_str("</feed>\n");
    out
}

pub fn render_watch_markdown(title: &str, entries: &[WatchDigestEntry]) -> String {
    let mut out = format!("# {title}\n\n");
    if entries.is_empty() {
        out.push_str("*Aucun changement détecté sur vos règles de veille.*\n");
        return out;
    }
    out.push_str(&format!("- Entrées détectées : **{}**\n\n", entries.len()));
    for e in entries {
        out.push_str(&format!(
            "## {} — `{}:{}`\n- **Règle** : {} (`{}`)\n- **Observé le** : {}\n- **Motif** : {}\n",
            e.title.as_deref().unwrap_or(&e.source_id),
            e.corpus,
            e.source_id,
            e.label,
            e.pattern,
            e.observed_at,
            e.match_reason
        ));
        let diff_s = summarize_word_changes(&e.word_changes_preview);
        if !diff_s.is_empty() {
            out.push_str(&format!("- **Extrait diff** : `{diff_s}`\n"));
        }
        if !e.affected_dossiers.is_empty() {
            let names: Vec<String> = e
                .affected_dossiers
                .iter()
                .map(|(id, t)| format!("{t} (`{id}`)"))
                .collect();
            out.push_str(&format!("- **Dossiers impactés** : {}\n", names.join(", ")));
        }
        out.push('\n');
    }
    out
}

pub fn render_watch_html(title: &str, entries: &[WatchDigestEntry]) -> String {
    let mut body = format!("<h1>{}</h1>", escape_html(title));
    if entries.is_empty() {
        body.push_str("<p><em>Aucun changement détecté sur vos règles de veille.</em></p>");
    } else {
        for e in entries {
            body.push_str(&format!(
                "<article><h2>{} <code>{}:{}</code></h2><p><strong>Règle :</strong> {} (<code>{}</code>) — <strong>Observé :</strong> {}</p>",
                escape_html(e.title.as_deref().unwrap_or(&e.source_id)),
                escape_html(&e.corpus),
                escape_html(&e.source_id),
                escape_html(&e.label),
                escape_html(&e.pattern),
                escape_html(&e.observed_at),
            ));
            let diff_s = summarize_word_changes(&e.word_changes_preview);
            if !diff_s.is_empty() {
                body.push_str(&format!(
                    "<p class=\"diff\"><strong>Diff :</strong> <code>{}</code></p>",
                    escape_html(&diff_s)
                ));
            }
            if !e.affected_dossiers.is_empty() {
                let names: Vec<String> = e
                    .affected_dossiers
                    .iter()
                    .map(|(_, t)| escape_html(t))
                    .collect();
                body.push_str(&format!(
                    "<p class=\"dos\"><strong>Dossiers impactés :</strong> {}</p>",
                    names.join(", ")
                ));
            }
            body.push_str("</article>");
        }
    }
    format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>{}</title>\
        <style>body{{font-family:system-ui,sans-serif;max-width:860px;margin:2rem auto;padding:0 1rem;color:#111}}\
        article{{border-bottom:1px solid #ddd;padding:.8rem 0}}\
        code{{background:#f0f0f0;padding:.08rem .25rem;border-radius:3px;font-size:.86em}}\
        .diff{{background:#fff8e6;padding:.35rem .6rem;border-left:3px solid #d97706}}\
        .dos{{color:#1e3a5f}}</style></head><body>{body}</body></html>",
        escape_html(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_escaped_atom_markdown_and_html() {
        let entries = vec![WatchDigestEntry {
            watch_id: "w1".to_owned(),
            label: "IS <PME>".to_owned(),
            pattern: "219".to_owned(),
            match_reason: "entity".to_owned(),
            corpus: "legi".to_owned(),
            source_id: "LEGIARTI1".to_owned(),
            title: Some("Art. 219 & al.".to_owned()),
            observed_at: "2026-12-25T10:00:00Z".to_owned(),
            word_changes_preview: Vec::new(),
            affected_dossiers: vec![("d1".to_owned(), "Client Secret".to_owned())],
        }];
        let xml = render_watch_atom("Veille <FR>", "2026-12-25T10:00:00Z", &entries);
        assert!(xml.contains("&lt;FR&gt;"));
        assert!(xml.contains("Art. 219 &amp; al."));
        assert!(render_watch_markdown("Veille", &entries).contains("Client Secret"));
        let html = render_watch_html("Veille", &entries);
        assert!(html.contains("&lt;PME&gt;"));
        // Public Atom omits dossier titles when caller leaves affected_dossiers empty.
        let mut pub_entries = entries;
        pub_entries[0].affected_dossiers.clear();
        assert!(
            !render_watch_atom("Veille", "2026-12-25T10:00:00Z", &pub_entries)
                .contains("Client Secret")
        );
    }
}
