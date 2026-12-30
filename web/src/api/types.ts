export type Role = 'reader' | 'reviewer' | 'admin';
export type CoreCorpus = 'legi' | 'bofip' | 'jade';
export type ExtCorpus = 'rep_min' | 'convention_fiscale' | 'judilibre_cass';
export type AnyCorpus = CoreCorpus | ExtCorpus;
export type Applicability = 'not_filtered' | 'applicable' | 'not_applicable' | 'unknown';

export interface AuthMeResponse {
  authenticated: boolean;
  role: Role;
  email: string | null;
  method: string;
  backend: string;
  google_decider_enabled: boolean;
}

export interface IngestRun {
  run_id: string;
  corpus: CoreCorpus;
  started_at: string;
  finished_at: string | null;
  state: string;
  fingerprint: string | null;
  documents: number;
  versions: number;
  units: number;
  chunks: number;
}

export interface CorpusStatus {
  corpus: CoreCorpus;
  documents: number;
  versions: number;
  units: number;
  chunks: number;
  artifacts: number;
  latest_ingest: IngestRun | null;
}

export interface DocumentSummary {
  document_id: string;
  corpus: CoreCorpus;
  source_id: string;
  document_kind: string;
  parent_source_id: string | null;
  title: string | null;
  canonical_uri: string | null;
}

export interface VersionDto {
  version_id: string;
  version_key: string;
  valid_from: string | null;
  valid_to: string | null;
  validity_state: string;
  publication_date: string | null;
  status: string;
  source_artifact_id: string;
  content_digest: string;
}

export interface ChunkDto {
  chunk_id: string;
  chunker_version: string;
  ordinal: number;
  byte_start: number;
  byte_end: number;
  chunk_digest: string;
  text: string;
}

export interface UnitSummary {
  unit_id: string;
  unit_kind: string;
  ordinal: number;
  title_context: string | null;
  display_text: string;
  source_path: string;
  source_element_path: string;
}

export interface UnitDto extends UnitSummary {
  content_digest: string;
  chunks: ChunkDto[];
}

export interface CitationDto {
  start_byte: number;
  end_byte: number;
  before: string;
  quote: string;
  after: string;
  truncated_before: boolean;
  truncated_after: boolean;
}

export interface SearchHitDto {
  score: number;
  applicability: Applicability;
  highlight_html: string | null;
  document: DocumentSummary;
  version: VersionDto;
  unit: UnitSummary;
  chunk: ChunkDto;
  citation: CitationDto;
}

export interface ExtSearchHit {
  corpus: ExtCorpus;
  source_id: string;
  title: string;
  snippet: string;
  publication_date: string | null;
  valid_from: string | null;
  valid_to: string | null;
  canonical_uri: string | null;
  opposable_l80a: boolean;
  score: number;
}

export interface FacetCounts {
  by_corpus?: Record<string, number>;
  by_jurisdiction?: Record<string, number>;
  by_formation?: Record<string, number>;
  by_publication?: Record<string, number>;
  by_outcome?: Record<string, number>;
}

export interface SearchFacets {
  corpora?: string[];
  jurisdiction?: string[];
  formation?: string[];
  publication_selection?: string[];
  outcome?: string[];
}

export interface ExpandedQuery {
  original?: string;
  expanded?: string;
  matched_terms?: Array<{ term?: string; expansions?: string[] }>;
}

export interface SearchResponse {
  query: string;
  expanded_query: ExpandedQuery | null;
  facts_date: string | null;
  temporal_policy: string;
  retrieval_mode: string;
  embedding_space_id: string | null;
  total_available: number;
  offset: number;
  has_more: boolean;
  facet_counts: FacetCounts;
  hits: SearchHitDto[];
  supplementary_hits: ExtSearchHit[];
  warnings?: string[];
}

export interface SearchDebugHit {
  rank: number;
  lexical_rank: number | null;
  lexical_score: number | null;
  dense_rank: number | null;
  dense_score: number | null;
  sparse_rank: number | null;
  sparse_score: number | null;
  graph_bonus: number | null;
  fused_rrf: number | null;
  final_score: number | null;
  authority: Record<string, unknown>;
  hit: SearchHitDto;
}

export interface SearchDebugResponse {
  query_retained: boolean;
  normalized_query: string;
  expanded_query: ExpandedQuery | null;
  retrieval_mode: string;
  embedding_space_id: string | null;
  warnings: string[];
  facts_date: string | null;
  temporal_policy: string;
  hit_count: number;
  hits: SearchDebugHit[];
}

export interface SourceDto {
  artifact_id: string;
  source_url: string;
  sha256: string;
  byte_length: number;
  retrieved_at: string;
  source_published_at: string | null;
  license_id: string;
}

export interface DocumentResponse {
  document: DocumentSummary;
  versions: VersionDto[];
  units: UnitDto[];
  source: SourceDto | null;
  temporal: Record<string, unknown> | null;
}

export interface DiffLine {
  tag: 'equal' | 'insert' | 'delete';
  text: string;
  old_line?: number | null;
  new_line?: number | null;
}

export interface DiffStats {
  equal_lines: number;
  deleted_lines: number;
  inserted_lines: number;
  unchanged: boolean;
  truncated: boolean;
}

export interface DocumentDiffResponse {
  corpus?: string;
  source_id?: string;
  version_count?: number;
  from_version?: VersionDto;
  to_version?: VersionDto;
  diff?: {
    stats?: DiffStats;
    lines?: DiffLine[];
    unified?: string;
  };
  [k: string]: unknown;
}

export interface BacklinkItem {
  source_entity_id?: string;
  source_corpus?: string;
  source_source_id?: string;
  source_title?: string | null;
  relation_kind?: string;
  evidence_kind?: string;
  valid_from?: string | null;
  valid_to?: string | null;
  [k: string]: unknown;
}

export interface GraphEdge {
  edge_id?: string;
  source_entity_id: string;
  target_entity_id: string;
  relation_kind: string;
  evidence_kind: string;
  depth?: number;
  valid_from?: string | null;
  valid_to?: string | null;
  resolver_version?: string;
}

export interface GraphNeighborhoodResponse {
  seeds?: string[];
  max_depth?: number;
  truncated?: boolean;
  edges: GraphEdge[];
  nodes?: Array<{ entity_id: string; corpus?: string; title?: string | null }>;
}

export interface LookupMatch {
  corpus: string;
  source_id: string;
  title: string | null;
  kind?: string;
  score?: number;
}

export interface ChatResponse {
  answer: {
    mode?: string;
    facts_date?: string | null;
    refusal_code?: string | null;
    missing_facts?: string[];
    uncertainties?: string[];
    corpus_fingerprint?: string | null;
  };
  sufficiency: {
    sufficient: boolean;
    refusal_code: string | null;
    missing_facts: string[];
    checks?: Record<string, boolean>;
  };
  evidence: SearchHitDto[];
}

export interface ReviewItem {
  item_id: string;
  item_kind: string;
  mention_id: string;
  state: 'pending' | 'claimed' | 'resolved' | 'deferred';
  priority: number;
  input_digest: string;
  created_at: string;
  raw_surface?: string;
  normalized_surface?: string;
  context?: string;
  source_corpus?: string;
  source_id?: string;
  candidates?: Array<{ id?: string; source_id?: string; title?: string; score?: number; route?: string }>;
  [k: string]: unknown;
}

export interface DecisionRecord {
  decision_id: string;
  task: string;
  backend_id: string;
  backend_version: string;
  protocol_version: string;
  input_digest: string;
  candidate_digest: string;
  result_json: Record<string, unknown>;
  outcome: string;
  abstain_reason: string | null;
  threshold: number | null;
  calibration_id: string | null;
  policy_version: string;
  created_at: string;
  duration_ms: number;
  cache_scope: string;
}

export interface DossierSummary {
  dossier_id: string;
  title: string;
  client_ref: string;
  facts_date: string | null;
  summary: string;
  created_by: string;
  created_at: string;
  updated_at: string;
  item_count?: number;
}

export interface DossierItem {
  item_id: string;
  dossier_id: string;
  item_kind: 'document' | 'ext_document' | 'note' | 'calculation';
  corpus: string | null;
  source_id: string | null;
  pinned_version_id: string | null;
  pinned_content_digest: string | null;
  payload_json: Record<string, unknown>;
  created_at: string;
}

export interface DossierDetail {
  dossier: DossierSummary;
  items: DossierItem[];
}

export interface CabinetNote {
  note_id: string;
  entity_id: string;
  author: string;
  body: string;
  tags: string[];
  created_at: string;
  updated_at: string;
}

export interface WatchlistEntry {
  watch_id: string;
  kind: 'entity' | 'bofip_series' | 'keyword';
  pattern: string;
  label: string;
  created_at: string;
}

export interface CalculatorMeta {
  id: string;
  title: string;
  cgi_ref: string;
}

export interface TemplateMeta {
  id: string;
  title: string;
  category?: string;
  description?: string;
  cgi_ref?: string;
}

export interface CitationAuditItem {
  start: number;
  end: number;
  raw_surface: string;
  normalized_surface: string;
  status: 'active' | 'abrogated' | 'superseded' | 'future' | 'ambiguous' | 'unresolved' | 'external' | string;
  corpus: string | null;
  source_id: string | null;
  title: string | null;
  version_status: string | null;
  valid_from: string | null;
  valid_to: string | null;
  publication_date: string | null;
  official_url: string | null;
  warnings: string[];
  candidates: Array<{ corpus: string; source_id: string; title: string | null }>;
}

export interface CitationAuditReport {
  facts_date?: string | null;
  summary?: Record<string, number>;
  items: CitationAuditItem[];
}

export interface ExtCorpusInfo {
  corpus: ExtCorpus;
  label: string;
  license_id: string;
  documents: number;
}

export interface ExtDocument {
  corpus: ExtCorpus;
  source_id: string;
  title: string;
  body_text: string;
  publication_date: string | null;
  valid_from: string | null;
  valid_to: string | null;
  canonical_uri: string | null;
  opposable_l80a: boolean;
  license_id: string;
  content_digest: string;
  metadata_json: Record<string, unknown>;
}
