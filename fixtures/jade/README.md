# JADE fixtures

Authentic DILA open-data JADE decision members (administrative jurisprudence,
root element `TEXTE_JURI_ADMIN`, `CETATEXT…` identifiers), used as golden
parser fixtures.

- Source feed: `https://echanges.dila.gouv.fr/OPENDATA/JADE/`
- Archive: `JADE_20261113-215108.tar.gz`
  (MD5 `73ba17d4210b8c65ba905ac113df2ce4`, daily delta, 471 KB)
- Extracted 2026-12-24 from
  `jade/global/publie/CETA/TEXT/00/00/54/99/31/` and
  `jade/global/inedit/CETA/TEXT/00/00/54/98/78/`
- License: Etalab Open Licence 2.0 (same terms as the LEGI open-data feed)

| Fixture | Purpose |
|---|---|
| `CETATEXT000054993130.xml` | Golden member with **both** `SOMMAIRE/ANA` abstract material and a `BLOC_TEXTUEL/CONTENU` body, plus `SCT`, `CITATION_JP/CONTENU` and `LIENS` elements that must not leak into the body |
| `CETATEXT000054987858.xml` | Body-only member (no `ANA`) |

These are real decisions from the 2026-11-13 JADE delta; no synthetic
substitutes are used.
