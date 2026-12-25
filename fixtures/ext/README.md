# Supplementary Open-Data Corpora (Etalab Open Licence 2.0)

This directory documents the JSON input envelopes accepted by `frenchadmin ingest-ext`:

- `rep_min`: *Réponses ministérielles* (Assemblée nationale / Sénat open data). Marked `opposable_l80a = true` **only** when `jo_publication_date` and `answer_text` are both present (LPF art. L. 80 A al. 2).
- `convention_fiscale`: Bilateral tax treaties (*conventions fiscales*), preserving `signed_date`, `effective_date` (`valid_from`), `terminated_date` (`valid_to`), and `oecd_article`.
- `judilibre_cass`: Cour de cassation decisions in the official Judilibre API JSON envelope (`{ "results": [...] }`). Live API access requires a **PISTE API key** (`PISTE_API_KEY`); local JSON exports can be imported directly without network access.

No synthetic or fabricated legal rulings are bundled here. Import verified official open-data exports directly:

```bash
frenchadmin ingest-ext --corpus rep_min --input /path/to/rep_min.json
frenchadmin ingest-ext --corpus convention_fiscale --input /path/to/conventions.json
frenchadmin ingest-ext --corpus judilibre_cass --input /path/to/judilibre-export.json
```
