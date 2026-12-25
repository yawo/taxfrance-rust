//! Deterministic procedural templates for French tax practice (zero LLM, zero invented facts).
//!
//! All client-specific narrative slots emit explicit `[À COMPLÉTER]` placeholders.
//! All output digests are deterministic SHA-256 hashes of inputs + cited references.

use frenchadmin_domain::Sha256Digest;
use serde::{Deserialize, Serialize};

use crate::export::escape_html;
use crate::opposability::OpposabilityReport;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateInfo {
    pub id: &'static str,
    pub title: &'static str,
    pub legal_basis: &'static str,
    pub description: &'static str,
}

pub const TEMPLATES: &[TemplateInfo] = &[
    TemplateInfo {
        id: "rescrit_l80b",
        title: "Projet de rescrit fiscal général",
        legal_basis: "LPF art. L. 80 B",
        description: "Demande écrite de prise de position formelle de l'administration sur une situation de fait précise.",
    },
    TemplateInfo {
        id: "reclamation_r190",
        title: "Réclamation contentieuse",
        legal_basis: "LPF art. R.* 190-1 / R.* 196-1",
        description: "Contestation motivée d'une imposition avec demande éventuelle de sursis de paiement (L. 277).",
    },
    TemplateInfo {
        id: "observations_l57",
        title: "Observations sur proposition de rectification",
        legal_basis: "LPF art. L. 57",
        description: "Réponse écrite contradictoire aux rehaussements envisagés (délai légal de 30 j + 30 j prorogables).",
    },
    TemplateInfo {
        id: "note_client",
        title: "Note de synthèse client",
        legal_basis: "Note informative",
        description: "Synthèse structurée à destination du dirigeant/entrepreneur avec références légales et date des faits.",
    },
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateCitation {
    pub corpus: String,
    pub source_id: String,
    pub title: Option<String>,
    pub official_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TemplateRenderInput {
    pub template_id: String,
    pub client_name: Option<String>,
    pub dossier_ref: Option<String>,
    pub facts_date: Option<String>,
    pub summary: Option<String>,
    #[serde(default)]
    pub citations: Vec<TemplateCitation>,
    #[serde(default)]
    pub opposability: Option<OpposabilityReport>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RenderedTemplate {
    pub template_id: String,
    pub title: String,
    pub legal_basis: String,
    pub input_digest: String,
    pub markdown: String,
}

pub fn render_template(input: &TemplateRenderInput) -> Result<RenderedTemplate, String> {
    let info = TEMPLATES
        .iter()
        .find(|t| t.id == input.template_id)
        .ok_or_else(|| format!("unknown template_id {:?}", input.template_id))?;
    let client = input
        .client_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("[À COMPLÉTER — Identité / raison sociale du contribuable]");
    let ref_s = input
        .dossier_ref
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("[À COMPLÉTER — Référence dossier]");
    let facts_date = input
        .facts_date
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("[À COMPLÉTER — YYYY-MM-DD]");
    let summary = input
        .summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("[À COMPLÉTER — Exposé précis, complet et de bonne foi des faits]");

    let mut md = String::new();
    md.push_str(&format!("# {} ({})\n\n", info.title, info.legal_basis));
    md.push_str(&format!("- **Contribuable / Client** : {client}\n"));
    md.push_str(&format!("- **Référence dossier** : {ref_s}\n"));
    md.push_str(&format!(
        "- **Date des faits (`facts_date`)** : {facts_date}\n\n"
    ));

    match info.id {
        "rescrit_l80b" => {
            md.push_str("## Destinataire\n[À COMPLÉTER — Service des impôts des entreprises (SIE) / Direction régionale compétente]\n\n");
            md.push_str("## 1. Présentation de la situation de fait\n");
            md.push_str(&format!("{summary}\n\n"));
            md.push_str("## 2. Question précise soumise à l'administration\n[À COMPLÉTER — Formuler une question juridique univoque portant sur l'interprétation des textes ci-dessous]\n\n");
            md.push_str("## 3. Pièces justificatives annexées\n- [À COMPLÉTER — Statuts / projets d'actes / liasses fiscales]\n\n");
        }
        "reclamation_r190" => {
            md.push_str("## 1. Identification de l'imposition contestée\n- Impôt / exercice : [À COMPLÉTER]\n- Date de mise en recouvrement / paiement : [À COMPLÉTER]\n- Montant contesté (droits + pénalités) : [À COMPLÉTER]\n\n");
            md.push_str("## 2. Exposé des faits\n");
            md.push_str(&format!("{summary}\n\n"));
            md.push_str("## 3. Moyens de droit et demande de dégrèvement\n[À COMPLÉTER — Articuler les moyens fondés sur les textes cités]\n\n");
            md.push_str("## 4. Sursis de paiement (LPF art. L. 277)\n[À COMPLÉTER — Indiquer si le sursis de paiement est expressément sollicité et les garanties proposées au-delà de 4 500 €]\n\n");
        }
        "observations_l57" => {
            md.push_str("## Références du contrôle\n- Proposition de rectification n° : [À COMPLÉTER]\n- Date de réception : [À COMPLÉTER]\n- Demande de prorogation de 30 jours : [OUI / NON — LPF art. L. 57]\n\n");
            md.push_str("## 1. Rappel factuel\n");
            md.push_str(&format!("{summary}\n\n"));
            md.push_str("## 2. Observations chef de rectification par chef de rectification\n[À COMPLÉTER — Accepter ou contester chaque chef motivé en fait et en droit]\n\n");
            md.push_str("## 3. Pénalités et garanties procédurales\n[À COMPLÉTER — Contester le cas échéant les majorations art. 1729 / demander le maintien de la Charte du contribuable vérifié]\n\n");
        }
        _ => {
            md.push_str("## 1. Contexte et question posée\n");
            md.push_str(&format!("{summary}\n\n"));
            md.push_str("## 2. Points clés à retenir\n- [À COMPLÉTER — Impact chiffré / options retenues]\n- [À COMPLÉTER — Échéances déclaratives ou contentieuses]\n\n");
            md.push_str("## 3. Prochaines étapes\n- [À COMPLÉTER — Actions, pièces attendues, validation expert-comptable / conseil]\n\n");
        }
    }

    md.push_str("## Sources et références citées\n");
    if input.citations.is_empty() {
        md.push_str("- [À COMPLÉTER — Aucune source épinglée]\n");
    } else {
        for c in &input.citations {
            let label = c
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&c.source_id);
            match &c.official_url {
                Some(u) => md.push_str(&format!(
                    "- `{}:{}` — {} ([lien officiel]({u}))\n",
                    c.corpus, c.source_id, label
                )),
                None => md.push_str(&format!("- `{}:{}` — {}\n", c.corpus, c.source_id, label)),
            }
        }
    }

    if let Some(opp) = &input.opposability {
        md.push('\n');
        md.push_str(&crate::opposability::render_opposability_markdown(opp));
    }
    md.push_str("\n---\n*Brouillon déterministe généré localement sans synthèse LLM. Les mentions `[À COMPLÉTER]` doivent être validées par un professionnel habilité avant dépôt.*\n");

    let digest_bytes = serde_json::to_vec(input).unwrap_or_default();
    let input_digest = Sha256Digest::of_bytes(&digest_bytes).to_hex();
    Ok(RenderedTemplate {
        template_id: info.id.to_owned(),
        title: info.title.to_owned(),
        legal_basis: info.legal_basis.to_owned(),
        input_digest,
        markdown: md,
    })
}

/// Escape and wrap a rendered Markdown template into a print-ready local HTML document.
pub fn render_template_html(rendered: &RenderedTemplate) -> String {
    format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>{}</title>\
        <style>body{{font-family:Georgia,serif;max-width:820px;margin:2rem auto;padding:0 1.2rem;line-height:1.5;color:#111}}\
        pre{{white-space:pre-wrap;font-family:Georgia,serif;font-size:.98rem;background:#fafafa;border:1px solid #ddd;padding:1.2rem;border-radius:4px}}\
        .meta{{font-family:system-ui,sans-serif;font-size:.82rem;color:#555;margin-bottom:1rem}}\
        @media print{{body{{margin:0;max-width:none}}}}</style></head><body>\
        <div class=\"meta\"><strong>{}</strong> ({}) — SHA-256 : <code>{}</code></div>\
        <pre>{}</pre></body></html>",
        escape_html(&rendered.title),
        escape_html(&rendered.title),
        escape_html(&rendered.legal_basis),
        escape_html(&rendered.input_digest),
        escape_html(&rendered.markdown),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_emit_placeholders_are_deterministic_and_escape_html() {
        let input = TemplateRenderInput {
            template_id: "rescrit_l80b".to_owned(),
            client_name: Some("SAS <Test>".to_owned()),
            dossier_ref: Some("DOS-1".to_owned()),
            facts_date: Some("2026-02-01".to_owned()),
            summary: None,
            citations: vec![TemplateCitation {
                corpus: "legi".to_owned(),
                source_id: "LEGIARTI1".to_owned(),
                title: Some("CGI art. 150-0 B ter".to_owned()),
                official_url: None,
            }],
            opposability: None,
        };
        let r1 = render_template(&input).unwrap();
        let r2 = render_template(&input).unwrap();
        assert_eq!(r1.input_digest, r2.input_digest);
        assert_eq!(r1.markdown, r2.markdown);
        assert!(r1.markdown.contains("[À COMPLÉTER"));
        let html = render_template_html(&r1);
        assert!(html.contains("&lt;Test&gt;"));
        assert!(!html.contains("<Test>"));
    }
}
