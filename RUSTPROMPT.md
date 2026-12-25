<role>
You are a principal engineer and legal-data architect. You have deep experience with Rust, retrieval systems (hybrid search, GraphRAG), and French legal/tax corpora. You write specs that a team can implement without asking questions. You are blunt: if one of my assumptions is wrong, say so and propose better. Do not pad, do not hedge, do not write generic architecture prose.
</role>

<context>
I have a working Python GraphRAG application for French tax law. Current pipeline:
1. Download several GB of corpora (using `rg` and `unzip` in bash for speed), unzip, parse XML in Python.
2. Fill PostgreSQL, pgvector and FalkorDB (all in Docker).
3. A long embedding step with a local BGE model.
4. An entity-relation extractor on the law text whose main goal is detecting when a legal text cross-references another.

Corpora in scope (verify each; flag anything I got wrong):
- Légifrance consolidated codes: Code général des impôts (CGI) and its annexes (I–IV). Tell me whether the Livre des procédures fiscales (LPF) should be in scope too.
- BOFiP-Impôts (administrative doctrine).
- Administrative jurisprudence. I call it "CETA"; I believe it is the DILA JADE dataset (IDs prefixed CETATEXT). Confirm or correct.

Target: rewrite in Rust, with a frontend (see Phase 6). Rune, or any other embedded scripting layer, is NOT a requirement. You decide whether one is justified; "no scripting layer" is a valid outcome.
</context>

<inputs>
My code follows below (or is in the working directory: read it yourself). If a file you need is missing, list what is missing and why you need it. Never guess at code you have not seen.
<code>
[PASTE: repo tree, docker-compose, schema/DDL, parsers, embedding script, extractor, config, sample of parsed XML, ~20 sample extracted relations, timings per stage, DB sizes]
</code>
</inputs>

<rules>
- Mark every claim about external facts (DILA formats, library maintenance status, licences, versions) as VERIFIED (with how) or UNVERIFIED. Your knowledge may be stale: check library health (last release, maintainers, licence) for every dependency you recommend.
- Mark every inference from my code as [INFERRED] and every design choice as [DECISION] with the rejected alternatives and why.
- No generic advice. Every recommendation must be tied to a specific property of this corpus, this code, or these constraints.
- Where my premise is weak, say so up front. I expect at least a "rewrite verdict": where Rust pays off, where it does not (e.g. embeddings are likely the bottleneck, not parsing), and whether a staged strangler approach (port hot paths first, keep Python for the rest) beats a full rewrite. Then spec the full rewrite anyway.
- If a deliverable does not fit in one response, stop at a clean section boundary and say what comes next. Never compress to fit.
</rules>

<decision_models>
I want JEV-compatible models used for decisions wherever they are relevant. My understanding of JEV (UNVERIFIED, check it against primary sources and correct me if wrong): TypeSafe's "Jev" decision API, where a caller sends a `state` and a set of `questions` and receives typed `choice`, `score` and `noul` answers with probabilities, and the application applies thresholds and actions. Open or local implementations reportedly speak the same protocol (e.g. Laya, Von, CLM, JevEmbed, Open-Jev); some are small heads over an embedding encoder.

Your job:
1. Verify what Jev is and what the protocol guarantees. Define `noul` from primary documentation, not from my description. Report the maintenance status, licence, hardware needs and maturity of each candidate implementation.
2. Enumerate every decision point in this system and give a per-point verdict in a table: deterministic rule / classical ML / Jev-compatible local model / general LLM / hosted Jev. Candidate decision points: choosing the target article for an ambiguous cross-reference (choice among candidates), classifying relation type, abstaining when no candidate fits, relevance scoring of a chunk against a question (as an alternative or complement to a reranker), routing a query to a corpus or tax domain (IR / TVA / IS…), deciding whether the evidence is sufficient to answer or must be refused. Add the ones I missed. "Not relevant here" is an acceptable verdict: do not force it where a deterministic grammar or a reranker is better.
3. Hard constraints on model choice:
   - The corpus and the queries are **French**. Any model that is English-only (Von is documented as such) is out unless you show it is irrelevant to the decision. Test claims about French legal text on my labelled data, not on benchmark hearsay.
   - **Hosted Jev sends the full state to a third party.** Allowed only at ingest time on public law text, never on a user query, client facts or anything derived from them. Where used, it must be optional, behind a trait, and replaceable by a local model. State this boundary in the privacy spec.
   - Some variants sit on top of an embedding encoder (e.g. a head over a configured Qwen3 embedding endpoint). If you pick one, reuse the same Rust embedding runtime and the same `Embedder` trait as my BGE pipeline rather than adding a second inference stack, and account for the model-versioning and re-embed implications.
4. Design a `Decider` abstraction (Choice / Score / Abstain) behind a trait, with a protocol-compatible adapter so different Jev-compatible backends can be swapped, an application-owned threshold and abstention policy, calibration on my labelled set, caching, and a fallback chain (deterministic → local decision model → LLM → human review queue).
5. Every decision model must be evaluated on a labelled set (precision/recall at the chosen threshold, calibration of the probabilities) before it is allowed into the default pipeline. Specify that evaluation.
</decision_models>

<deliverables>
Produce these as separate markdown documents (with file paths), in order. Use tables, Mermaid diagrams, Rust trait signatures, SQL DDL and config examples. Skip boilerplate.

**Phase 0: Code audit** (`00-audit.md`)
What the code does end to end; data flow; schemas; the stage-by-stage bottleneck analysis; implicit behaviours that the rewrite must preserve (normalisation quirks, ID handling, dedup, chunking rules); bugs and fragilities; missing tests; the rewrite verdict.

**Phase 1: Corpus and domain model** (`01-domain.md`)
Identifiers and hierarchies for each corpus (LEGI, BOFiP, JADE); structure of the XML; volumes; versioning and temporal validity (versions in force at a given date, abrogation, renumbering, codification); and the **relationship taxonomy** (renvoie à, modifie, abroge, codifie, commente [BOFiP→CGI], applique/interprète [jurisprudence→CGI], annule…). For cross-references specifically, cover: explicit citations, ranges ("articles 150 U à 150 UC"), relative refs ("le même article", "au premier alinéa", "ci-dessus"), refs to other codes, EU law and tax treaties; a deterministic grammar-based resolver as the first pass, a decision model (see `<decision_models>`) or LLM only for the residue, with a precision/recall evaluation method.
End this phase with at most 10 questions for me, ranked by impact on the design, each with the default you will assume if I do not answer.

**Phase 2: Architecture** (`02-architecture.md`)
- Ports-and-adapters design: Rust traits for DocumentStore, VectorIndex, LexicalIndex, GraphStore, Embedder, Extractor, Decider, Corpus adapters.
- Two profiles with identical behaviour behind the traits:
  - **dev**: no Docker, single binary, SQLite + FTS5 + sqlite-vec, in-memory or on-disk graph.
  - **prod**: PostgreSQL + pgvector (+ pgvectorscale if justified), with a graph store chosen by you.
  Decide whether Postgres can host the graph (edge table + recursive CTE, Apache AGE, other) versus a dedicated graph DB (FalkorDB, Memgraph, other). Base the decision on my actual graph size and query patterns (multi-hop expansion, temporal filters), with a decision matrix. Verify the maintenance status of every candidate.
- A conformance test suite that runs against both profiles, and an explicit list of unavoidable behavioural differences (FTS5 vs French tsvector config, brute-force vs ANN vector search) with tolerances.
- Embedding runtime in Rust (candle, ort/ONNX, fastembed-rs, llama.cpp bindings, others): identify exactly which BGE variant my code uses; evaluate whether BGE-M3 sparse output can replace or complement BM25; batching, quantisation, CPU/GPU; embedding-model versioning and re-embed policy stored in the DB.
- Pipeline as an idempotent, resumable, content-hash-addressed DAG: download, extract, parse, chunk, embed, extract relations, decide, index. Incremental updates from DILA deltas. Reproducible index snapshots with a fingerprint.
- **Extensibility**: decide how rules (cross-reference patterns, corpus field mappings, retrieval strategies, prompt templates) are made configurable. Options include declarative config only, an embedded scripting language (Rune, Rhai, Lua, others), or WASM plugins. Pick one with a justification covering sandboxing, performance, debuggability, typing, hot reload and testability. If you pick scripting, define the host API. If you pick none, say how rule packs are shipped and tested.
- Crate/workspace layout, concurrency model, error model, config schema (with validation), logging/tracing.

**Phase 3: Subset strategy** (`03-subset.md`)
Design dev/test on subsets without breaking graph integrity. Three tiers: tiny (CI, seconds), medium (dev, minutes), full. Propose a seed-manifest approach: select seed articles (e.g. a coherent slice of IR, TVA or IS), take the transitive closure of cross-references to depth k, plus the BOFiP paragraphs that comment those articles and the decisions that cite them, plus the relevant historical versions. Must be deterministic, versioned, and reproducible from the manifest. Cover how to keep realistic distractors, edge cases (abrogated, renumbered, ranges, relative refs) and a committed golden fixture set. Specify the tooling (CLI) to build and verify a subset.

**Phase 4: Detailed specs** (`04-specs/*.md`, one per module)
For each module: purpose, public interface (Rust signatures), data schema (DDL for both profiles), algorithm, config, error cases, performance budget, observability, and test plan (unit, property/fuzz for the reference parser, golden snapshots, conformance, differential tests against the Python implementation). Include the **parity harness**: a shadow run of Python vs Rust on the same subset, with a diff report on chunks, IDs, relations and retrieval results. Include a dedicated spec for the `Decider` module and each decision point from `<decision_models>`.

**Phase 5: Retrieval and chat** (`05-retrieval.md`)
Hybrid retrieval (lexical + dense [+ sparse]) with fusion, reranking, graph expansion, **temporal filtering by fiscal year / date of facts**, authority-aware ranking (code > doctrine > jurisprudence, CE vs CAA vs TA, BOFiP opposability), and answer generation with sentence-level citations traced to source spans and article versions. Define refusal and uncertainty behaviour (including where a decision model's abstain/score output feeds it), and the prompts. State what the system will not claim (it is research support, not legal advice).

**Phase 6: Frontend** (`06-frontend.md`)
First justify the technology choice (Rust-native web UI such as Dioxus or Leptos, Tauri, or a thin web app served by the binary, or anything better). Then spec these screens: config editor (schema-validated); corpus manager (download/ingest status, subset selection); chat with hover citations and in-force version date; graph explorer (neighbourhood expansion, relation-type filters, date slider); document reader with version diffs; search-debug view (contribution of lexical vs vector vs graph, "why this result"); relation-review UI for human validation, feeding the golden set; decision inspector (per decision: candidates, probabilities, threshold, outcome, which model); eval dashboard; job monitor. Include the HTTP/API contract and a CLI and MCP surface so other agents can use the system.

**Phase 7: Quality, ops, delivery** (`07-ops.md`)
Evaluation harness (golden question set; recall@k, MRR, citation precision and faithfulness; relation extractor and decision-model precision/recall and calibration against hand-labelled data); observability (tracing, metrics, OpenTelemetry); CI; packaging (single binary, reproducible builds); backup/restore and corpus snapshots; security and privacy (on-prem guarantees, no client data leaving the machine, the hosted-service boundary from `<decision_models>`, auth, multi-tenancy if relevant); licensing and attribution of the open data; cost and performance budgets.

**Phase 8: Roadmap** (`08-roadmap.md`)
A walking skeleton first, then milestones with acceptance criteria, a risk register, and an explicit list of what to cut if time is short.
</deliverables>

<things_i_probably_forgot>
Beyond what I listed, cover at minimum: temporal law semantics; incremental DILA updates; idempotency and resume; provenance; evaluation; French legal tokenisation and abbreviations ("art. L. 80 A", "al."); the opposability of BOFiP doctrine; embedding-model migration; guardrails; licensing; MCP/API exposure; backup/snapshots. Then add your own list of what a senior reviewer would flag as missing from my brief: things I did not think to ask for. Put it in a section called "What you did not ask for but need".
</things_i_probably_forgot>

<output_style>
Direct and dense. Decisions over options. Where there is a real trade-off, give a table and pick a side. Start with a one-page executive summary: the rewrite verdict, the 5 highest-impact decisions, and the 5 biggest risks.
</output_style>
