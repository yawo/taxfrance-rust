# Corpus parsing and chunking

## Purpose and interface

Stream DILA and BOFiP members into canonical records while preserving raw IDs, hierarchical context, source spans and parser diagnostics. Chunk on the exact embedding tokenizer and record the transform versions.

```rust
pub trait Chunker {
    fn chunk(&self, unit: &TextUnit, spec: &ChunkSpec) -> Result<Vec<Chunk>, ChunkError>;
}
```

`Extractor::parse_member` from [Phase 2](../02-architecture.md) is the single public parsing contract. `Chunker` is its internal pipeline helper, not a second application port. `ParseReport` contains records, warnings, rejected members and source locators; malformed members must not disappear as an empty list without a reason.

## Current Python baseline (parity oracle)

[INFERRED: `download_and_processing/files_processing.py`, `utils/chunking_and_embedding.py`] Current code is a per-document parse → chunk → embed → insert loop over `data/selected/<source>`, not the streaming target `Extractor`. Capture these exact behaviors in differential fixtures before changing them:

| Area | Current Python behavior |
|---|---|
| Selection and dispatch | `smart_process_tax.sh` builds `data/selected/{legi,jade,bofip}` once per process (LEGI `LEGI*.xml` matching seven hard-coded `LEGITEXT` IDs; JADE `CETA*.xml` matching `SCT [^>]*?>19-`; BOFiP whole work dir moved) and deletes source archives. Parser dispatches only filenames `LEGIARTI*.xml` vs `CETATEXT*.xml`; other selected XML is ignored. DILA files are sorted and processed with an integer checkpoint index; each processed XML file is removed in `finally` (even on error). BOFiP selected documents are found by sorting directories containing `document.xml` and `data.html`; `ET.ParseError` is logged and skipped, other errors abort. |
| LEGI mapping | Reads `CONTEXTE//TEXTE` attributes `cid` and `ministere`; `ETAT`, `<ID>`, `NATURE`; `TITRE_TM` subtitles; `TITRE_TXT` with `c_titre_court` fallback; `NUM`; `START_DATE`/`END_DATE` (inclusive source predicate later); `NOTA` paragraphs; `.//LIENS` attributes; `BLOC_TEXTUEL/CONTENU` body. Chunk context: full title + `" - Article "` + number; `format_subtitles` is appended only when `len(text) > 200` and `len(context) < len(text)`, then `"\n"` + text. |
| JADE mapping | Reads XML `<ID>`, nature, solution, title, number, decision date, jurisdiction, formation, `ANA` and `BLOC_TEXTUEL`. If any `ANA` exists, concatenates `ANA` text and ignores `BLOC_TEXTUEL`; warns only when no `ANA`. Chunk text is title + `"\n"` + `text`. |
| BOFiP mapping | Reads `document.xml` + `data.html`, Dublin Core/BOFiP metadata, and sets `doc_id` in order: `document_number`; URL `/bofip/...` or `identifiant=`; `contenu_id`; path. Subjects are deduplicated in first-seen order then sorted. `dc:relation` uses `el.text.strip().split(":")[1]` and retains only `references`/`isReferencedBy`. Chunk text joins title, `Type:`, `Domaine:` (subjects joined by `_`), `Chemin:`, `Date de publication:` and body; despite a single-chunk docstring, the code calls `make_chunks`. |
| Chunking | Defaults 7500 tokens / overlap 500 / min fill 0.70. Uses `RecursiveCharacterTextSplitter` with the exact ordered separator list `"\nI. "`, `"\nII. "`, `"\nIII. "`, `"\nIV. "`, `"\nV. "`, `"\n1° "`, `"\n2° "`, `"\n3° "`, `"\n4° "`, `"\n5° "`, `"\na) "`, `"\nb) "`, `"\nc) "`, `"\nd) "`, `"\ne) "`, `"\nA) "`, `"\nB) "`, `"\nC) "`, `"\nD) "`, `"\nE) "`, `"\na. "`, `"\nb. "`, `"\nc. "`, `"\nd. "`, `"\ne. "`, `"\nA. "`, `"\nB. "`, `"\nC. "`, `"\nD. "`, `"\nE. "`, `"\n- "`, `"\n\n"`, `". "`, `" "`; `keep_separator="end"`; tokenizer-based `length_function`; then `_merge_underfilled_chunks` with `CHUNK_MIN_FILL_RATIO`. |
| Token limits | BGE-M3 configured token limit 8192; `EMBEDDING_MAX_INPUT_TOKENS=7800`; 48-token headroom; minimum chunk 128. Recommended chunk size is `max(128, min(CHUNK_SIZE, min(7800, model_limit) - 48))`; recommended overlap is `min(500, chunk_size // 5, chunk_size - 1)`. Text is truncated to the effective model cap before embedding. |
| IDs and hash | Every content hash is xxh64 with seed 2025. `chunk_id` is `{doc_id}_{one-based chunk ordinal}`; there is no version or content-addressed ID. |

## Storage

Use the `legal_document`, `document_version`, `text_unit`, and `chunk` schema in [corpus-storage](corpus-storage.md) for both profiles. FTS and vector rows are written separately and reference `chunk_pk`. Store source member path, element path and raw member digest on every text unit. Parsing does not mutate prior source versions.

## Parsing rules

### LEGI XML

- Identify article members from DILA type/ID, not filename regex alone; retain source filename and namespace.
- Preserve article ID, code/text parent, `NUM`, validity dates, status, title/subtitle hierarchy and all raw links.
- Extract text block-by-block. Preserve paragraph and list boundaries for source citations; normalize display whitespace separately.
- Keep article body source span from raw member if parser can map streaming offsets; otherwise retain element path and text-block ordinal.

### JADE XML

- `[INFERRED: `files_processing.py`] `CETATEXT` is the current repository’s local filename filter; validate official sample/artifact IDs before making it the only ingestion predicate.
- Store ID, court/jurisdiction, formation, date, solution, number, abstract (`ANA`) and body (`BLOC_TEXTUEL`) independently.
- Always keep body when present, even when abstract exists. Emit warning `JADE_BODY_OMITTED` only for source member lacking body, never because `ANA` exists.

### BOFiP XML + HTML

- Parse `document.xml` namespaces with explicit local-name and namespace mapping. Parse `data.html` with `scraper` 0.29.0, using allowlisted selectors and text extraction; do not execute or retain active HTML, scripts or embedded resources. Preserve link targets as metadata only after URL validation.
- Build `source_element_path` deterministically: namespace-qualified XML element names (or HTML tag names) plus one-based same-name sibling ordinals from the member root. The path is scoped by artifact/member digest and parser revision; it is a locator, not a legal identifier.
- Preserve `contenu_id`, `document_number`, URL, publication date, path, sorted unique subjects, and every Dublin Core/BOFiP relation, including relation direction.
- Reject unsafe relative paths, malformed link target and inconsistent pair names into quarantine; do not `split(':')[1]` on unknown URI.
- Parse publication/version date as source data and never substitute filesystem timestamp.

## XML parser and security

`[VERIFIED, 2026-12-21; docs.rs crate index]` `quick-xml` is at 0.42.0 in the checked index; crate source is MIT/Apache-2.0 and upstream `tafia/quick-xml` shows current maintenance. See [docs.rs](https://docs.rs/crate/quick-xml/latest) and [upstream](https://github.com/tafia/quick-xml). `[DECISION]` Use streaming `quick-xml`; no DTD expansion, external entity retrieval, network access, or unbounded text buffer. Maintain explicit versioned mapping for each DILA namespace/DTD.

`[VERIFIED, 2026-12-21; docs.rs release metadata and crate metadata]` `scraper` 0.29.0 is a current HTML5 parser/selector wrapper over Servo `html5ever`, released Oct 21, 2026; the crate metadata lists ISC and docs.rs reports complete API docs. See [crate docs/version history](https://docs.rs/crate/scraper/latest), [crate metadata/license](https://crates.io/crates/scraper/0.29.0) and [upstream releases](https://github.com/rust-scraper/scraper/releases). `[DECISION]` Use only for BOFiP HTML text extraction, with CSS selectors versioned in the parser map. The DOM does not guarantee raw-byte offsets, so stable citations use normalized text offsets plus an element-path locator; raw offsets remain optional when proven by a source mapping.

Limits: maximum member bytes, nesting depth, attribute length, text node size, total decoded text, document count and parser wall time. Check XML encoding declaration; use strict UTF-8 or an explicit source encoding allowlist. Do not silently replace invalid bytes. Record parse errors with element path, byte offset and member digest.

## Normalization and chunking

- Normalizer produces `raw_text`, `display_text`, a canonical digest and a stable source locator `(artifact digest, member path, element path, unit id)`. Citation offsets are non-empty half-open UTF-8 byte ranges `[start, end)` in immutable `display_text`; retain an optional versioned map to raw-member byte offsets where the parser can prove one.
- Preserve legal punctuation, accents, `L. 80 A`, paragraph markers, superscripts and Unicode letters. Normalize Unicode only under one versioned rule and keep the original string.
- BGE-M3 uses its pinned tokenizer and configured input prefix. Do not approximate token count with whitespace.
- Parity starts from Python: 7500 max tokens, 500 token overlap, 0.70 minimum fill, the ordered legal separators plus `keep_separator="end"`, tokenizer-based length, underfilled-chunk merging, and recommended-size/overlap clamping (`max(128, min(CHUNK_SIZE, min(7800, model_limit)-48))`; `min(500, chunk_size//5, chunk_size-1)`). Verify actual model/tokenizer input capacity; BGE-M3 card says 8192 but existing configured max input is 7800.
- Chunk boundaries prefer paragraph and sentence boundaries. If one paragraph exceeds limit, split on tokenizer token boundary while keeping byte offsets. Context fields (hierarchy + article number) are part of exact embedding text and content digest. Current corpus context templates are LEGI title + `" - Article "` + number + conditional subtitles + newline + body, JADE title + newline + text, and BOFiP metadata fields + body; target templates are versioned rule-pack data, not implicit code.
- Store tokenizer revision, chunker version, max tokens, overlap, context-prefix format and hash seed. New text/prefix behavior creates a new generation; the Python xxh64 seed-2025 digest and `{doc_id}_{ordinal}` chunk ID are legacy parity metadata only, not target identity.

## DDL and index mapping

Both profiles use base DDL from corpus-storage. Add FTS rows:

```sql
-- PostgreSQL
CREATE TABLE chunk_search_text (
  chunk_pk uuid PRIMARY KEY REFERENCES chunk(chunk_pk),
  title text NOT NULL DEFAULT '', body text NOT NULL,
  search_vector tsvector GENERATED ALWAYS AS
    (setweight(to_tsvector('french', coalesce(title,'')), 'A') ||
     setweight(to_tsvector('french', coalesce(body,'')), 'B')) STORED
);
CREATE INDEX chunk_search_vector_gin ON chunk_search_text USING GIN(search_vector);
```

```sql
-- SQLite: content indexed with profile's explicit tokenizer choice.
CREATE VIRTUAL TABLE chunk_fts USING fts5(chunk_pk UNINDEXED, title, body,
  tokenize='unicode61 remove_diacritics 2');
```

FTS5 tokenizer is not linguistically equivalent to PostgreSQL French stemming. Treat exact article identifiers as a separate normalized keyword field that is not stemmed.

## Config, failures and budgets

Config keys: corpus schema profile, member limits, namespace map digest, encoding policy, normalization revision, tokenizer/model revision, max tokens, overlap, min fill, per-corpus context template. Fail on unknown DTD/schema fingerprint in strict production mode; in development parse to quarantine and require fixture addition. Emit per format docs/sec, bytes/sec, parse duration, warnings by code, missing-field rate, chunks/doc distribution and max token count.

Performance budgets are measured on fixed fixture/hardware: parser should stream within configured RSS bound; chunker must not tokenize same immutable text repeatedly. Ingest gate reports p50/p95 per member and peak RSS rather than asserting unmeasured universal throughput.

## Test plan

Unit: field mapping, namespace lookup, date parsing, HTML cleanup and text offset mapping. Property/fuzz: arbitrary XML nesting, attributes, entity-like content, UTF encodings, HTML close-tag issues, illegal paths and token-boundary splits. Goldens: one member per source format, JADE with both `ANA` and body, BOFiP relation types including malformed/non-colon values, LEGI block hierarchy, version dates, exact LEGI conditional subtitle context, and separator-boundary chunks. Differential: compare Python fields, IDs, title/context and exact chunks; explicitly classify the JADE body-loss fix, BOFiP relation parsing fix, xxh64-to-content-ID change, and destructiveness removal as expected changes with versioned fixture entries.
