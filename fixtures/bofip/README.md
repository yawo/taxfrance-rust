# BOFiP fixtures

Authentic BOFiP open-data document pairs (`document.xml` + `data.html`),
used as golden parser fixtures. Each document directory preserves the feed
layout `<document_number>/document.xml` + `data.html`; the taxonomy path
(`BOFiP/documents/Contenu/Commentaire/IF/<number>/<version-date>/`) is
recorded here and passed as the member source path in tests.

- Source feed: `https://bofip.impots.gouv.fr/opendata` (BOFiP open-data portal)
- Archive: `bofip_flux_live` delta, downloaded 2026-12-24 from
  `https://bofip.impots.gouv.fr/opendata/flux/50`
  (SHA-256 `ec65329ed8717fac8831613b1c1d83451afcd7e3d972f1842013870a9728af5c`)
- Original in-archive paths:
  - `BOFiP/documents/Contenu/Commentaire/IF/3891-PGP/2026-12-09/`
  - `BOFiP/documents/Contenu/Commentaire/IF/117-PGP/2026-12-09/`
- License: "Accès libre - réutilisation soumise à licence" (per document
  `dc:rights`); Etalab Open Licence 2.0 terms for the open-data feed.

| Fixture | Purpose |
|---|---|
| `3891-PGP/` | Golden pair: CDATA `dc:title`, two `dc:subject` (IF, TFNB), dual `dc:identifier` (number + URL), 9 `dc:relation` entries including a non-`Contenu` `Actualite:` reference, `bofip:contenu_id`, and a 46 KB `data.html` body with `<p>`/`<ul>`/`<li>` blocks, inline `<span>`/`<a>` tags and internal link targets |
| `117-PGP/` | Second pair: 5 relations, subjects IF/TFB; used for cross-document `references` assertions |

These are real publications from the December 2026 BOFiP flux; no synthetic
substitutes are used.
