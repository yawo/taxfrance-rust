//! Deterministic client-ready Evidence Pack export (*Note de recherche fiscale*
//! / *Annexe rescrit L. 80 B / L. 80 C*). Pure templating — zero LLM synthesis.

use serde::{Deserialize, Serialize};

use crate::opposability::{OpposabilityReport, render_opposability_markdown};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportEvidenceItem {
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub text: String,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub publication_date: Option<String>,
    pub authority_label: String,
    pub opposability_note: Option<String>,
    pub canonical_uri: Option<String>,
    pub artifact_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPackInput {
    pub title: String,
    pub query: String,
    pub facts_date: Option<String>,
    pub generated_at: String,
    pub db_fingerprint: String,
    pub sufficient: bool,
    pub warnings: Vec<String>,
    pub items: Vec<ExportEvidenceItem>,
    #[serde(default)]
    pub opposability: Option<OpposabilityReport>,
}

pub fn render_evidence_markdown(pack: &ExportPackInput) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", pack.title.trim()));
    out.push_str(&format!(
        "- **Question recherchée** : {}\n",
        pack.query.trim()
    ));
    out.push_str(&format!(
        "- **Date des faits (`facts_date`)** : {}\n",
        pack.facts_date
            .as_deref()
            .unwrap_or("Non précisée (attention : applicabilité non vérifiée)")
    ));
    out.push_str(&format!("- **Généré le** : {}\n", pack.generated_at));
    out.push_str(&format!(
        "- **Empreinte base** : `{}`\n",
        pack.db_fingerprint
    ));
    out.push_str(&format!(
        "- **Statut de suffisance** : {}\n\n",
        if pack.sufficient {
            "Sources vérifiées (assemblage documentaire uniquement)"
        } else {
            "Alerte : vérification complémentaire requise"
        }
    ));

    out.push_str("> **Avertissement** : Ce document est un dossier de sources officielles assemblé de façon déterministe (sans génération IA distante). Toute qualification juridique ou position fiscale (notamment LPF art. L. 80 A / L. 80 B) relève de la validation d'un professionnel du droit.\n\n");

    if !pack.warnings.is_empty() {
        out.push_str("## Points de vigilance\n\n");
        for w in &pack.warnings {
            out.push_str(&format!("- {w}\n"));
        }
        out.push('\n');
    }

    out.push_str(&format!("## Sources citées ({})\n\n", pack.items.len()));
    for (idx, item) in pack.items.iter().enumerate() {
        let heading = item
            .title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&item.source_id);
        out.push_str(&format!(
            "### {}. [{}] {} — `{}`\n\n",
            idx + 1,
            item.corpus.to_uppercase(),
            heading,
            item.source_id
        ));
        out.push_str(&format!("- **Autorité** : {}\n", item.authority_label));
        if item.valid_from.is_some() || item.valid_to.is_some() {
            out.push_str(&format!(
                "- **Validité** : {} → {}\n",
                item.valid_from.as_deref().unwrap_or("inconnue"),
                item.valid_to.as_deref().unwrap_or("en cours / ouverte")
            ));
        }
        if let Some(pub_d) = &item.publication_date {
            out.push_str(&format!("- **Date de publication** : {pub_d}\n"));
        }
        if let Some(note) = &item.opposability_note {
            out.push_str(&format!("- **Opposabilité** : {note}\n"));
        }
        if let Some(uri) = &item.canonical_uri {
            out.push_str(&format!("- **Lien officiel** : {uri}\n"));
        }
        if let Some(sha) = &item.artifact_sha256 {
            out.push_str(&format!("- **Empreinte SHA-256** : `{sha}`\n"));
        }
        out.push('\n');
        for line in item.text.lines() {
            out.push_str("> ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }

    if let Some(opp) = &pack.opposability {
        out.push_str(&render_opposability_markdown(opp));
        out.push('\n');
    }

    out.push_str("---\n*Licence des sources publiques : Licence Ouverte Etalab 2.0 (DILA / DGFiP / Conseil d'État).*\n");
    out
}

pub fn render_evidence_html(pack: &ExportPackInput) -> String {
    let mut body = String::new();
    body.push_str(&format!("<h1>{}</h1>", escape_html(pack.title.trim())));
    body.push_str("<dl class=\"meta\">");
    body.push_str(&format!(
        "<dt>Question</dt><dd>{}</dd>",
        escape_html(pack.query.trim())
    ));
    body.push_str(&format!(
        "<dt>Date des faits</dt><dd>{}</dd>",
        escape_html(
            pack.facts_date
                .as_deref()
                .unwrap_or("Non précisée — applicabilité non vérifiée")
        )
    ));
    body.push_str(&format!(
        "<dt>Généré le</dt><dd>{}</dd>",
        escape_html(&pack.generated_at)
    ));
    body.push_str(&format!(
        "<dt>Empreinte base</dt><dd><code>{}</code></dd>",
        escape_html(&pack.db_fingerprint)
    ));
    body.push_str("</dl>");
    body.push_str(
        "<div class=\"notice\">Dossier documentaire assemblé localement de façon déterministe (sans génération IA distante). Validation professionnelle requise avant usage client ou rescrit LPF art. L. 80 B/C.</div>",
    );
    if !pack.warnings.is_empty() {
        body.push_str("<h2>Points de vigilance</h2><ul>");
        for w in &pack.warnings {
            body.push_str(&format!("<li>{}</li>", escape_html(w)));
        }
        body.push_str("</ul>");
    }
    body.push_str(&format!("<h2>Sources citées ({})</h2>", pack.items.len()));
    for (idx, item) in pack.items.iter().enumerate() {
        let heading = item
            .title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&item.source_id);
        body.push_str("<section class=\"src\">");
        body.push_str(&format!(
            "<h3>{}. <span class=\"tag\">{}</span> {} <code>{}</code></h3>",
            idx + 1,
            escape_html(&item.corpus.to_uppercase()),
            escape_html(heading),
            escape_html(&item.source_id)
        ));
        body.push_str(&format!(
            "<p class=\"sub\"><strong>Autorité :</strong> {}",
            escape_html(&item.authority_label)
        ));
        if item.valid_from.is_some() || item.valid_to.is_some() {
            body.push_str(&format!(
                " · <strong>Validité :</strong> {} → {}",
                escape_html(item.valid_from.as_deref().unwrap_or("inconnue")),
                escape_html(item.valid_to.as_deref().unwrap_or("en cours"))
            ));
        }
        if let Some(pub_d) = &item.publication_date {
            body.push_str(&format!(
                " · <strong>Publication :</strong> {}",
                escape_html(pub_d)
            ));
        }
        body.push_str("</p>");
        if let Some(note) = &item.opposability_note {
            body.push_str(&format!("<p class=\"opp\">{}</p>", escape_html(note)));
        }
        body.push_str(&format!(
            "<blockquote>{}</blockquote>",
            escape_html(&item.text).replace('\n', "<br>")
        ));
        if let Some(uri) = &item.canonical_uri {
            body.push_str(&format!(
                "<p class=\"prov\">Source : {}</p>",
                escape_html(uri)
            ));
        }
        if let Some(sha) = &item.artifact_sha256 {
            body.push_str(&format!(
                "<p class=\"prov\">SHA-256 : <code>{}</code></p>",
                escape_html(sha)
            ));
        }
        body.push_str("</section>");
    }
    if let Some(opp) = &pack.opposability {
        body.push_str("<h2>Contrôle d'opposabilité et d'applicabilité temporelle</h2>");
        body.push_str(&format!(
            "<p class=\"sub\">Sources : <strong>{}</strong> | Opposables L. 80 A : <strong>{}</strong> | Avertissements : <strong>{}</strong></p>",
            opp.total_items, opp.opposable_count, opp.warning_count
        ));
        body.push_str("<table class=\"opp-tbl\"><thead><tr><th>Source</th><th>Statut</th><th>L. 80 A</th><th>Observations</th></tr></thead><tbody>");
        for item in &opp.items {
            let mut obs = Vec::new();
            obs.extend(item.warnings.iter().map(|w| format!("⚠ {w}")));
            obs.extend(item.notes.iter().cloned());
            let status = serde_json::to_value(item.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            body.push_str(&format!(
                "<tr><td><code>{}:{}</code></td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                escape_html(&item.corpus),
                escape_html(&item.source_id),
                escape_html(&status),
                if item.opposable_l80a { "oui" } else { "non" },
                escape_html(&obs.join(" — "))
            ));
        }
        body.push_str("</tbody></table>");
    }
    format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>{}</title><style>\
        body{{font-family:Georgia,serif;color:#111;max-width:820px;margin:2rem auto;padding:0 1.2rem;line-height:1.5}}\
        h1{{font-size:1.5rem;border-bottom:2px solid #1e3a5f;padding-bottom:.4rem}}\
        h2{{font-size:1.15rem;margin-top:1.6rem;color:#1e3a5f}}\
        h3{{font-size:1rem;margin-bottom:.3rem}}\
        dl.meta{{display:grid;grid-template-columns:150px 1fr;gap:.2rem 1rem;font-family:system-ui,sans-serif;font-size:.9rem}}\
        dt{{font-weight:600;color:#444}}\
        .notice{{background:#f4f7fa;border-left:3px solid #1e3a5f;padding:.7rem 1rem;margin:1rem 0;font-family:system-ui,sans-serif;font-size:.88rem}}\
        .src{{page-break-inside:avoid;margin-bottom:1.2rem;border-bottom:1px solid #ddd;padding-bottom:.8rem}}\
        .tag{{background:#1e3a5f;color:#fff;font-family:system-ui,sans-serif;font-size:.72rem;padding:.1rem .4rem;border-radius:3px}}\
        .sub,.prov{{font-family:system-ui,sans-serif;font-size:.82rem;color:#444;margin:.2rem 0}}\
        .opp{{font-family:system-ui,sans-serif;font-size:.82rem;color:#7a4f00;background:#fff8e6;padding:.25rem .5rem;border-radius:3px}}\
        table.opp-tbl{{width:100%;border-collapse:collapse;font-family:system-ui,sans-serif;font-size:.82rem;margin:.6rem 0}}\
        table.opp-tbl th,table.opp-tbl td{{border:1px solid #ccc;padding:.35rem .5rem;text-align:left;vertical-align:top}}\
        table.opp-tbl th{{background:#f0f4f8}}\
        blockquote{{margin:.5rem 0;padding:.5rem .9rem;border-left:2px solid #999;background:#fafafa;font-size:.95rem}}\
        code{{font-size:.82em;background:#eee;padding:0 .25rem;border-radius:2px}}\
        footer{{margin-top:2rem;font-family:system-ui,sans-serif;font-size:.78rem;color:#666;border-top:1px solid #ccc;padding-top:.6rem}}\
        @media print{{body{{margin:0;max-width:none}}}}</style></head><body>{body}\
        <footer>Licence Ouverte Etalab 2.0 (DILA / DGFiP / Conseil d'État). Document imprimable (Ctrl+P).</footer></body></html>",
        escape_html(pack.title.trim())
    )
}

pub(crate) fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_and_escaped_html() {
        let pack = ExportPackInput {
            title: "Note fiscale <client>".to_owned(),
            query: "CGI art. 219".to_owned(),
            facts_date: Some("2026-01-15".to_owned()),
            generated_at: "2026-12-25T17:00:00Z".to_owned(),
            db_fingerprint: "abc123".to_owned(),
            sufficient: true,
            warnings: vec!["Vérifier clôture".to_owned()],
            items: vec![ExportEvidenceItem {
                corpus: "legi".to_owned(),
                source_id: "LEGIARTI00001".to_owned(),
                title: Some("Article 219".to_owned()),
                text: "Taux normal de 25 %.".to_owned(),
                valid_from: Some("2023-01-01".to_owned()),
                valid_to: None,
                publication_date: None,
                authority_label: "Loi (CGI)".to_owned(),
                opposability_note: None,
                canonical_uri: Some("https://www.legifrance.gouv.fr/".to_owned()),
                artifact_sha256: Some("deadbeef".to_owned()),
            }],
            opposability: None,
        };
        let md = render_evidence_markdown(&pack);
        assert!(md.contains("LEGIARTI00001"));
        assert!(md.contains("Etalab 2.0"));
        let html = render_evidence_html(&pack);
        assert!(html.contains("&lt;client&gt;"));
        assert!(!html.contains("<client>"));
    }
}
