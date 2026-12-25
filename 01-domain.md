# Phase 1 — corpus and legal domain model

## Scope correction and corpus facts

| Corpus | Decision and evidence |
|---|---|
| LEGI | `[VERIFIED, 2026-12-21; DILA’s LEGI presentation and live directory]` LEGI provides consolidated legislative and regulatory texts, with versions and enriched links; DILA documents XML/DTD stock and incremental updates. Its current listing showed a 2026-11-08 stock and deltas through 2026-12-18. See [DILA LEGI technical presentation](https://echanges.dila.gouv.fr/OPENDATA/LEGI/DILA_LEGI_Presentation_20170824.pdf) and [live LEGI directory](https://echanges.dila.gouv.fr/OPENDATA/LEGI/). |
| JADE | `[VERIFIED, 2026-12-21; dataset owner’s description]` The product is **JADE**, not “CETA”. Its published scope is selected administrative decisions, including Conseil d’État, Cours administratives d’appel and Tribunal des conflits; coverage and selection vary by period. Do not describe it as all administrative case law or assume exhaustive tribunal coverage. The repository’s `CETATEXT` filename branch is an implementation clue, not the name of the dataset. See [official JADE dataset description](https://www.data.gouv.fr/datasets/jade) and [DILA JADE feed](https://echanges.dila.gouv.fr/OPENDATA/JADE/). |
| BOFiP-Impôts | `[VERIFIED, 2026-12-21; DGFiP technical documentation and dataset page]` Delivery includes a monthly current stock and weekly deltas, with archive members carrying `document.xml` and `data.html`, publication-date versions and MD5s. Metadata includes Dublin Core and BOFiP-specific relation types. See [DGFiP BOFiP technical documentation](https://data.economie.gouv.fr/api/explore/v2.1/catalog/datasets/bofip-impots/attachments/bofip_documentation_pdf) and [official dataset page](https://www.data.gouv.fr/datasets/bulletin-officiel-des-finances-publiques-impots). |

`[VERIFIED, 2026-12-21; official source documents]` LEGI XML schema stability does not guarantee unchanged value semantics: DILA’s [technical migration note](https://echanges.dila.gouv.fr/OPENDATA/DTD_LEGIFRANCE/Dila_Note_migration_technique_opendata_04102023.pdf) warns values can change while the DTD shape remains stable. Pin both the DTD/schema fingerprint and parser normalizer version.

## Default scope

[DECISION] Include CGI and Annexes I–IV, **LPF**, BOFiP, and JADE. `[INFERRED: `crossreference/extractor.py`] The repository already recognizes CIBS in aliases; include the Code des impositions sur les biens et services (CIBS) because it is relevant to tax-domain routing. Include linked articles in other codes as external references when they resolve in LEGI. Do not ingest every code’s full text as first-release search scope. Rejected: CGI-only because procedural rules, recovery, control, claims and doctrine opposability frequently require LPF context; rejected: all LEGI as default because it expands scope without a measured user need.

`[INFERRED: `download_and_processing/smart_process_tax.sh`]` Current Python selection already hard-codes the LEGI text families of this scope: `LEGI*.xml` files whose content matches `LEGITEXT000006069577` (CGI), `LEGITEXT000006069568` (Annexe I), `LEGITEXT000006069569` (Annexe II), `LEGITEXT000006069574` (Annexe III), `LEGITEXT000006069576` (Annexe IV), `LEGITEXT000006069583` (LPF) or `LEGITEXT000044595989` (CIBS). It is a filename/content regex selection, not the target closure manifest; JADE is filtered by `CETA*.xml` plus `SCT [^>]*?>19-`, and BOFiP moves the whole selected work directory. Treat current selection as a parity baseline, not as an authoritative scope definition.

### Volume evidence and limit

`[INFERRED: `CROSSREFERENCE.md`, snapshot dated 2026-04-27; `data/perf_reports/*.json`]` Historical notes cite 74,494 LEGI documents, 60,654 JADE documents and 6,309 BOFiP documents (about 141,457 total). April 2026 telemetry counters show different run-dependent totals (for example 60,666 JADE documents and 6,396 BOFiP documents in some runs), so these are historical run counts, not a deduplicated feed census, article-version count, chunk count, archive size or graph-edge count. No reliable current byte volume or update rate is available in this checkout. The first implementation milestone must record those values from pinned feed manifests and a representative import before worker, disk or refresh budgets are set.

### Canonical entities

```text
SourceArtifact(source, object_key, sha256, source_published_at, retrieved_at, license_ref)
LegalDocument(document_id, corpus, document_kind, parent_id, source_id)
LegalVersion(version_id, document_id, valid_from, valid_to, validity_state, publication_date, status, raw_metadata)
Decision(decision_id, court, chamber, decision_date, publication_level, solution)
DoctrineDocument(bofip_id, publication_date, doctrine_status, document_number, path)
TextUnit(unit_id, version_id | decision_id | doctrine_version_id, unit_kind, ordinal, raw_span, normalized_text)
Mention(mention_id, source_unit_id, raw_surface, span, syntax, candidates, resolver_version)
Relation(relation_id, source_entity, target_entity, kind, evidence_mention_id, provenance, confidence_state)
```

[DECISION] Preserve the source ID byte-for-byte and add a typed canonical ID. Never derive identity solely from display title, number, URL fragment, or chunk position. A legal article number such as `L. 80 A` is a label, not a stable version ID.

## Corpus identity and hierarchy

### LEGI

- Document: source `ID` (often an article ID for `LEGIARTI…`); retain source kind and ID namespace. Distinguish article (`LEGIARTI`), whole text/code (`LEGITEXT`), publication text (`JORFTEXT`) and other DILA IDs.
- Hierarchy: code/text → book/part/title/chapter/section → article → article version → content blocks/paragraphs. Preserve every title/subtitle node and its source order.
- References: preserve original `LIENS` codes, target ID, link direction and dates; do not reduce to a generic “related” edge.
- Text: store raw XML member and normalized display text separately. Keep block/paragraph boundaries for sentence citations.
- `[INFERRED: `files_processing.py`]` Current Python parser flattens article metadata and chunks into `LEGI` rows; it reads `CONTEXTE//TEXTE` attributes (`cid`, `ministere`), `ETAT`, `ID`, `NATURE`, `TITRE_TM` subtitles, `TITRE_TXT` (`c_titre_court` fallback), `NUM`, dates, `NOTA`, `.//LIENS` and `BLOC_TEXTUEL/CONTENU`. Target preserves the document/version/unit hierarchy instead of repeating fields per chunk.

### BOFiP

- Identity: retain `contenu_id`, `document_number`, canonical URL and archive path as separate attributes. A `123-PGP`-like display/document number is not sufficient as the only key.
- Version: an issued document version is keyed by source identifier plus publication date and source artifact hash. A later update is a new version, not an overwrite.
- Hierarchy: source archive path and metadata subject/category path are separate structures; do not treat a path string as a legal taxonomy.
- Relations: retain Dublin Core `relation` and BOFiP relation type (`references`, `isReferencedBy`, `requires`, `isRequiredBy`) with raw target and parsed direction.
- `[INFERRED: `files_processing.py`]` Current parser prefers `doc_id` from `document_number`, then URL-derived `/bofip/...` or `identifiant=`, then `contenu_id`, then path. Its relation parser assumes a colon (`split(':')[1]`) and keeps only `references`/`isReferencedBy`; unknown/malformed relations are not retained. It chunks the combined title/`Type`/`Domaine`/`Chemin`/`Date de publication`/body despite a docstring suggesting one chunk.

### JADE

- Identity: preserve exact XML decision ID and raw decision number separately. Store court, formation, date, solution and publication/selection metadata when present.
- Body and abstract are distinct. `[DECISION]` Keep both `ANA` summary and `BLOC_TEXTUEL`; never let an abstract replace the decision body.
- `[INFERRED: `files_processing.py`]` Current parser selects `CETATEXT*.xml`; if any `ANA` exists it concatenates `ANA` text and skips `BLOC_TEXTUEL`, so the decision body is currently lost whenever an abstract is present. That bug is part of the parity baseline and must be fixed versioned.
- Coverage is selection-based. Store the source selection metadata, if provided, so absence from JADE cannot be interpreted as “no case law exists.”

## Temporal semantics

The system has multiple clocks. Do not collapse them into one `date` column.

| Clock | Meaning | Used for |
|---|---|---|
| `valid_from`, `valid_to` | Legal effectiveness interval of a LEGI article version, when reliably provided | Law applicable to a stated date/facts period |
| `publication_date` | Date source text or doctrine was published | Citation, source ordering, historical discovery |
| `decision_date` | Date of judgment | Case-law chronology, with later publication separately represented |
| `source_retrieved_at` | When this system fetched the artifact | Provenance and reproducibility |
| `tax_period_start/end` | User facts’ fiscal period | Tax applicability and retrieval |

[INFERRED: `files_processing.py`, `crossreference/resolver.py`, `web/services/vector_search.py`] Current Python predicates are inclusive at both date ends: the LEGI catalog/selection uses `start_date <= source_date AND end_date >= source_date`, and vector search applies LEGI `start_date::date >= date_start` and `end_date::date <= date_end` (dense search only; FTS/sparse/graph ignore date bounds). Current code has no document-version model or period segmentation. `[DECISION]` Canonical database intervals will be half-open `[from, to)` after fixture confirmation. Until DILA fixtures prove exact end semantics, preserve raw source dates and use a `date_boundary_policy` version; do not rewrite historical end dates silently. If two versions overlap, return both as a temporal conflict and block definitive advice. If neither matches, report missing coverage.

A missing endpoint is not automatically an infinite endpoint. Store `validity_state` as `bounded`, `open_start`, `open_end`, `unbounded` (only when the source explicitly establishes it), or `unknown`. Normalize `valid_from`/`valid_to` only when their semantics are supported; preserve incomplete/raw date values in source metadata. `unknown` validity cannot be treated as an absent version or a safe match: it makes applicable-law selection unresolved until source evidence or review establishes the interval.

```rust
pub struct DateRange { pub start: NaiveDate, pub end_exclusive: NaiveDate }
pub enum TemporalSelection {
    One(LegalVersion),
    None,
    Ambiguous(Vec<LegalVersion>),
    UnknownValidity(Vec<LegalVersion>),
}
pub struct TemporalSegment { pub period: DateRange, pub selection: TemporalSelection }
```

`[VERIFIED, 2026-12-21; Légifrance help pages]` Légifrance describes article-by-article consolidation and historical version navigation; it also cautions that a consolidated text by itself is not always the promulgated source for legal certainty. See [updates](https://www.legifrance.gouv.fr/Bases-de-donnees/Mises-a-jour) and [ChronoLégi use](https://www.legifrance.gouv.fr/contenu/menu/cas-d-usage). Keep source publication and consolidated view provenance available.

### Temporal selection algorithm

1. Require `facts_date` or a fiscal period for an applicability conclusion. If omitted, use current date only for a clearly labeled “current law” search.
2. Select versions using half-open normalized intervals and their explicit `validity_state`; apply the configured policy for legacy inclusive source-end representation. Only `open_start`, `open_end` and `unbounded` states permit an unbounded interval edge.
3. If one match exists, return it plus neighboring versions and the source artifact reference.
4. If zero matches, mark `temporal_gap`; if multiple, mark `temporal_overlap`; if an unknown interval could apply, mark `temporal_unknown`. Do not choose newest by default or treat unknown as a gap.
5. Preserve repeal, modification, renumbering and codification as distinct events. A renumbering does not prove semantic equivalence.

### Tax-period selection

`DateRange` is a half-open calendar interval `[start, end_exclusive)`. A named calendar tax year is converted to those boundaries only when the user explicitly means that calendar year. Do not assume every tax rule applies based on one year-end date: a rule may attach to a transaction, filing, payment, close or other legally defined event date. If the triggering date is not known, ask for it before stating applicability.

For a period query that genuinely needs the law across time, intersect each provision’s known version intervals with the requested period and return ordered applicability segments. Split at every version boundary; report a gap or overlap for any part that lacks exactly one candidate. A potentially applicable `unknown` interval yields `UnknownValidity`, not a match or a gap. Do not select only the first or last day’s version for the whole period. Preserve per-claim citations to the version/segment used. This is a retrieval policy, not a legal conclusion that the whole tax period shares one regime.

## Relationship taxonomy

`[INFERRED: `crossreference/pipeline.py`]` Current Python emits only two inferred PostgreSQL relation kinds: `applies_to` for JADE→LEGI and `interprets` for BOFiP→LEGI (mirrored as uppercase graph edges). It does not yet separately model official DILA links, ranges, procedure history, `ANNULS`, `MODIFIES`, `REPEALS`, `CODIFIES` or BOFiP `REQUIRES`. The table below is the target canonical taxonomy; mapping current rows into it is a versioned migration, not a claim that current code already distinguishes every kind.

| Kind | Direction | Source of evidence | Default confidence state |
|---|---|---|---|
| `CITES` / `REFERS_TO` | source → cited target | explicit legal citation / DILA link | literal or resolved |
| `MODIFIES` | modifying text → modified provision | DILA metadata or explicit provision | official / extracted |
| `REPEALS` | repealing text → repealed provision | DILA metadata / explicit provision | official / extracted |
| `CODIFIES` | codifying text → earlier provision | explicit codification context | extracted / human-reviewed |
| `CONCORDS_WITH` | provision ↔ corresponding version | DILA concordance | official |
| `COMMENTS` | BOFiP version → legal provision | explicit BOFiP reference / reviewed link | extracted / reviewed |
| `APPLIES` | judgment → legal provision | cited and reasoned provision | extracted / reviewed |
| `INTERPRETS` | judgment → legal provision | reasoning context, not citation alone | reviewed or model-candidate |
| `ANNULS` | judgment → act/provision | dispositive text | extracted / reviewed |
| `CONFIRMS` / `REVERSES` | later decision → earlier decision | procedural history | extracted / reviewed |
| `REQUIRES` | BOFiP node → linked node per source metadata | BOFiP source relation | official metadata |

`[DECISION]` A mention and accepted relation are different records. Keep verbatim span, parse tree, candidate list, resolver version, date basis, and review state. An inferred relation is never rendered as an official DILA edge.

## Reference resolution

### Current Python baseline (parity oracle)

`[INFERRED: `crossreference/extractor.py`, `resolver.py`, `fuzzy_resolver.py`, `semantic_resolver.py`, `confidence.py`, `_version.py`]` Current extraction is regex/token-based, anchored on `article|articles|art\.`, with enumerations split on `,|et|ou` and a trailing code-name clause parsed only after an immediate preposition. It uses a roughly 200-character context window and does not parse ranges, ordinals/paragraph-relative references or discourse-relative anchors. Resolution is a hard-coded cascade, stamped `PIPELINE_VERSION="2026.06.30-2"`:

| Step | Current Python behavior |
|---|---|
| A — exact scoped | Normalized article number + source date + detected `parent_text_ids`, detected `code_family`, or `TAX_CORE_FAMILIES={CGI,LPF,CIBS}` scope. Never performs unscoped full-corpus exact matching; resolves ambiguity only when a family/tier preference leaves exactly one row. |
| B — loose exact | Repeats A using `normalized_number_loose`. |
| C — family prior | Only when no code family was detected; searches tax-core families (`CGI`, `LPF`, `CIBS`), preference order `CGI`, `LPF`, `CIBS`, `OTHER_CODE`; rejects generic numbers matching `\d{1,2}(?:\s+BIS/TER)?`. |
| D — fuzzy scoped | `rapidfuzz` over the same scoped candidate set; minimum score 96, require top-2 delta ≥2 or single match score ≥99, reject structural number/letter changes. |
| E — semantic scoped | Embeds the context window and searches scoped LEGI vectors; threshold cosine similarity ≥0.75 with an explicit alias and ≥0.85 without. |
| Confidence | Hand-set base scores (`exact_number_and_explicit_code` 0.99, `exact_number_and_temporal_unique` 0.96, `exact_loose_and_explicit_code` 0.92, `exact_loose` 0.85, `exact_number_core_family_only` 0.84, `fuzzy_scoped` 0.78, `semantic_scoped` 0.65, `unresolved` 0). Adjustments: JADE VU section +0.05, repeated across chunks +0.05, semantic similarity boosts 0.15–0.35, no detected alias −0.05, generic article −0.10; accepted edge threshold 0.55. These are heuristics, not calibrated probabilities. |

The target grammar below deliberately adds ranges, relative anchors, spans, calibration and explicit abstention; Python outputs are the differential baseline for which fields exist today.

### Deterministic-first grammar

Parse French legal references into typed components: optional corpus/code alias, article prefix and number, suffix/letter, ordinal paragraph, range, version/date qualifiers, and discourse relation. Normalize whitespace, Unicode, punctuation and abbreviations (`art.`, `article`, `al.`, `alinéa`) without deleting the original surface. Examples: `art. L. 80 A`, `150 U à 150 UC`, `au premier alinéa`, `le même article`.

1. Resolve exact explicit identifiers and aliases in the candidate catalog.
2. Resolve a range only when endpoints share a known ordered series; cap expansion and store the range mention separately.
3. Resolve relative references from the nearest valid discourse anchor in the same paragraph/document. If the anchor is missing or scope crosses a section boundary, abstain.
4. Apply source-date validity and code scope.
5. Keep references to EU law, treaties, directives and external codes as typed external references if no local target resolves. Do not fabricate LEGI IDs.
6. For residue, use fuzzy or semantic candidates, then optional local Jev-compatible choice/abstain; unresolved references enter review when useful.

Evaluate exact resolution and candidate generation separately: mention-level precision/recall, exact-target accuracy, top-k candidate recall, abstention coverage, and calibration. Label hard negatives (same article number in different code/version), ranges, relative refs, abbreviations, and citations to non-LEGI sources.

## BOFiP authority and legal limits

`[VERIFIED, 2026-12-21; official BOFiP doctrine page]` BOFiP opposability is conditional under LPF L.80 A and related doctrine; do not claim all BOFiP content binds the administration in all contexts. See the [official BOFiP doctrine on opposability](https://bofip.impots.gouv.fr/bofip/616-PGP.html/identifiant=BOI-SJ-RES-10-10-20-20200304). Represent publication/formal status, applicable period, topic, taxpayer type and conditions. Separate “published doctrine may be invoked under conditions” from “this paragraph applies to these facts,” which requires qualified review.

## Ranked questions for the owner

Defaults below are operative until answered.

| Rank | Question | Default |
|---:|---|---|
| 1 | Is the first release advisory/research only, or may it prepare tax filings or decisions? | Research support only; no automated external action |
| 2 | Must all data and model weights remain on a machine/network you control? | Yes; hosted calls disabled except explicit public-text ingest experiment |
| 3 | Is LPF in the first production scope? | Yes |
| 4 | Include CIBS in searchable default scope? | Yes, with domain filters |
| 5 | What historical horizon is required for law, BOFiP and JADE? | Preserve every source-provided version; do not discard older versions |
| 6 | Is GPU hardware available, and what is minimum supported RAM/VRAM? | CPU supported, GPU optional; establish budgets before model selection |
| 7 | Must the application be single-user/local, or shared by an office? | Local single-user first; isolate tenant/user history before shared deployment |
| 8 | Are user questions/facts retained for evaluation? | Off by default; opt-in with redaction and retention policy |
| 9 | What additional corpora beyond the default scope are needed? | Keep them as external references until approved |
| 10 | What release cadence and downtime are acceptable during full reindex? | Blue/green index build with atomic switch; no unbounded downtime |

No answer blocks the first implementation milestone; defaults are explicit and versioned.
