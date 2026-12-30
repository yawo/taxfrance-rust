import type {
  AuthMeResponse,
  CabinetNote,
  CalculatorMeta,
  ChatResponse,
  CitationAuditReport,
  CorpusStatus,
  DecisionRecord,
  DocumentDiffResponse,
  DocumentResponse,
  DossierDetail,
  DossierSummary,
  ExtCorpusInfo,
  ExtDocument,
  ExtSearchHit,
  GraphNeighborhoodResponse,
  LookupMatch,
  ReviewItem,
  SearchDebugResponse,
  SearchFacets,
  SearchResponse,
  TemplateMeta,
  WatchlistEntry,
} from './types';

export class ApiError extends Error {
  status: number;
  code: string;
  request_id?: string;
  retryable?: boolean;
  details?: unknown;
  constructor(
    status: number,
    code: string,
    message: string,
    meta?: { request_id?: string; retryable?: boolean; details?: unknown },
  ) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.request_id = meta?.request_id;
    this.retryable = meta?.retryable;
    this.details = meta?.details;
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  const res = await fetch(path, {
    ...init,
    headers,
    credentials: 'same-origin',
  });
  if (!res.ok) {
    let code = `HTTP_${res.status}`;
    let message = res.statusText || 'Erreur réseau';
    let meta: { request_id?: string; retryable?: boolean; details?: unknown } | undefined;
    try {
      const data = await res.json();
      if (data?.code) code = String(data.code);
      if (data?.message) message = String(data.message);
      else if (data?.error) message = String(data.error);
      meta = {
        request_id: data?.request_id ? String(data.request_id) : undefined,
        retryable: typeof data?.retryable === 'boolean' ? data.retryable : undefined,
        details: data?.details,
      };
    } catch {
      // Keep status text
    }
    throw new ApiError(res.status, code, message, meta);
  }
  const ct = res.headers.get('content-type') || '';
  if (ct.includes('application/json')) {
    return (await res.json()) as T;
  }
  return (await res.text()) as unknown as T;
}

export const api = {
  authMe: (signal?: AbortSignal) => request<AuthMeResponse>('/api/v1/auth/me', { signal }),
  readyz: (signal?: AbortSignal) => request<Record<string, unknown>>('/readyz', { signal }),
  corpora: (signal?: AbortSignal) => request<CorpusStatus[]>('/api/v1/corpora', { signal }),
  corpusHealth: (signal?: AbortSignal) =>
    request<Record<string, unknown>>('/api/v1/health/corpus', { signal }),
  metricsText: (signal?: AbortSignal) => request<string>('/metrics', { signal }),

  search: (
    params: {
      query: string;
      facts_date?: string | null;
      limit?: number;
      offset?: number;
      sort?: string;
      facets?: SearchFacets;
      expand_synonyms?: boolean;
      include_supplementary?: boolean;
    },
    signal?: AbortSignal,
  ) =>
    request<SearchResponse>('/api/v1/search', {
      method: 'POST',
      body: JSON.stringify(params),
      signal,
    }),

  searchDebug: (
    params: {
      query: string;
      facts_date?: string | null;
      limit?: number;
      facets?: SearchFacets;
      expand_synonyms?: boolean;
    },
    signal?: AbortSignal,
  ) =>
    request<SearchDebugResponse>('/api/v1/search/debug', {
      method: 'POST',
      body: JSON.stringify(params),
      signal,
    }),

  chat: (params: { query: string; facts_date?: string | null; limit?: number }, signal?: AbortSignal) =>
    request<ChatResponse>('/api/v1/chat', {
      method: 'POST',
      body: JSON.stringify(params),
      signal,
    }),

  exportEvidence: (body: Record<string, unknown>) =>
    request<string>('/api/v1/export', {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  lookup: (q: string, limit = 10, signal?: AbortSignal) =>
    request<{ count: number; matches: LookupMatch[] }>(
      `/api/v1/lookup?q=${encodeURIComponent(q)}&limit=${limit}`,
      { signal },
    ),

  document: (corpus: string, sourceId: string, factsDate?: string | null, signal?: AbortSignal) => {
    const qs = factsDate ? `?facts_date=${encodeURIComponent(factsDate)}` : '';
    return request<DocumentResponse>(
      `/api/v1/documents/${encodeURIComponent(corpus)}/${encodeURIComponent(sourceId)}${qs}`,
      { signal },
    );
  },

  documentDiff: (corpus: string, sourceId: string, from?: string, to?: string, signal?: AbortSignal) => {
    const sp = new URLSearchParams();
    if (from) sp.set('from', from);
    if (to) sp.set('to', to);
    const qs = sp.toString() ? `?${sp.toString()}` : '';
    return request<DocumentDiffResponse>(
      `/api/v1/documents/${encodeURIComponent(corpus)}/${encodeURIComponent(sourceId)}/diff${qs}`,
      { signal },
    );
  },

  documentBacklinks: (corpus: string, sourceId: string, factsDate?: string | null, signal?: AbortSignal) => {
    const qs = factsDate ? `?facts_date=${encodeURIComponent(factsDate)}` : '';
    return request<{ count?: number; backlinks?: Record<string, unknown>[]; items?: Record<string, unknown>[] }>(
      `/api/v1/documents/${encodeURIComponent(corpus)}/${encodeURIComponent(sourceId)}/backlinks${qs}`,
      { signal },
    );
  },

  documentCitations: (corpus: string, sourceId: string, signal?: AbortSignal) =>
    request<{ citations?: Record<string, unknown>[]; count?: number }>(
      `/api/v1/documents/${encodeURIComponent(corpus)}/${encodeURIComponent(sourceId)}/citations`,
      { signal },
    ),

  graphNeighborhood: (
    params: {
      entity_ids: string;
      max_depth?: number;
      max_rows?: number;
      relation_types?: string;
      evidence_kind?: string;
      facts_date?: string | null;
    },
    signal?: AbortSignal,
  ) => {
    const sp = new URLSearchParams({ entity_ids: params.entity_ids });
    if (params.max_depth) sp.set('max_depth', String(params.max_depth));
    if (params.max_rows) sp.set('max_rows', String(params.max_rows));
    if (params.relation_types) sp.set('relation_types', params.relation_types);
    if (params.evidence_kind) sp.set('evidence_kind', params.evidence_kind);
    if (params.facts_date) sp.set('facts_date', params.facts_date);
    return request<GraphNeighborhoodResponse>(`/api/v1/graph/neighborhood?${sp.toString()}`, {
      signal,
    });
  },

  extCorpora: (signal?: AbortSignal) =>
    request<{ corpora: ExtCorpusInfo[] }>('/api/v1/ext-corpora', { signal }),
  extSearch: (q: string, corpus?: string, limit = 20, signal?: AbortSignal) => {
    const sp = new URLSearchParams({ q, limit: String(limit) });
    if (corpus) sp.set('corpus', corpus);
    return request<{ count: number; hits: ExtSearchHit[] }>(`/api/v1/ext-corpora/search?${sp.toString()}`, {
      signal,
    });
  },
  extDocument: (corpus: string, sourceId: string, signal?: AbortSignal) =>
    request<ExtDocument>(
      `/api/v1/ext-corpora/${encodeURIComponent(corpus)}/${encodeURIComponent(sourceId)}`,
      { signal },
    ),

  dossiers: (signal?: AbortSignal) =>
    request<{ privacy_scope: string; count: number; dossiers: DossierSummary[] }>('/api/v1/dossiers', {
      signal,
    }),
  dossier: (id: string, signal?: AbortSignal) =>
    request<DossierDetail>(`/api/v1/dossiers/${encodeURIComponent(id)}`, { signal }),
  createDossier: (body: {
    title: string;
    client_ref?: string;
    facts_date?: string | null;
    summary?: string;
  }) => request<DossierSummary>('/api/v1/dossiers', { method: 'POST', body: JSON.stringify(body) }),
  deleteDossier: (id: string) =>
    request<{ deleted: boolean }>(`/api/v1/dossiers/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  addDossierItem: (
    dossierId: string,
    body: {
      item_kind: 'document' | 'ext_document' | 'note' | 'calculation';
      corpus?: string;
      source_id?: string;
      payload_json?: Record<string, unknown>;
    },
  ) =>
    request(`/api/v1/dossiers/${encodeURIComponent(dossierId)}/items`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteDossierItem: (dossierId: string, itemId: string) =>
    request<{ deleted: boolean }>(
      `/api/v1/dossiers/${encodeURIComponent(dossierId)}/items/${encodeURIComponent(itemId)}`,
      { method: 'DELETE' },
    ),
  dossierDrift: (dossierId: string, signal?: AbortSignal) =>
    request<{ dossier_id?: string; count?: number; drifts?: Record<string, unknown>[]; drifted_count?: number }>(
      `/api/v1/dossiers/${encodeURIComponent(dossierId)}/drift`,
      { signal },
    ),
  exportDossier: (dossierId: string, format: 'markdown' | 'html' = 'html') =>
    request<string>(`/api/v1/dossiers/${encodeURIComponent(dossierId)}/export`, {
      method: 'POST',
      body: JSON.stringify({ format }),
    }),

  notes: (signal?: AbortSignal) => request<{ notes: CabinetNote[] }>('/api/v1/notes', { signal }),
  notesForEntity: (entityId: string, signal?: AbortSignal) =>
    request<{ notes: CabinetNote[] }>(`/api/v1/notes/${encodeURIComponent(entityId)}`, { signal }),
  createNote: (body: { entity_id: string; author?: string; body: string; tags?: string[] }) =>
    request<CabinetNote>('/api/v1/notes', { method: 'POST', body: JSON.stringify(body) }),
  deleteNote: (noteId: string) =>
    request<{ deleted: boolean }>(`/api/v1/notes/${encodeURIComponent(noteId)}`, { method: 'DELETE' }),

  watchlists: (signal?: AbortSignal) =>
    request<{ count?: number; items?: WatchlistEntry[]; entries?: WatchlistEntry[]; watchlists?: WatchlistEntry[] }>(
      '/api/v1/watchlists',
      { signal },
    ),
  createWatchlist: (body: { kind: WatchlistEntry['kind']; pattern: string; label: string }) =>
    request<WatchlistEntry>('/api/v1/watchlists', { method: 'POST', body: JSON.stringify(body) }),
  deleteWatchlist: (watchId: string) =>
    request<{ deleted: boolean }>(`/api/v1/watchlists/${encodeURIComponent(watchId)}`, {
      method: 'DELETE',
    }),
  watchDiff: (signal?: AbortSignal) =>
    request<Record<string, unknown>>('/api/v1/watchlists/diff', { signal }),

  calendar: (regime?: string, signal?: AbortSignal) => {
    const qs = regime ? `?regime=${encodeURIComponent(regime)}` : '';
    return request<{ count: number; deadlines: Array<Record<string, string>> }>(
      `/api/v1/calendar${qs}`,
      { signal },
    );
  },

  calculators: (signal?: AbortSignal) =>
    request<{ calculators: CalculatorMeta[] }>('/api/v1/calculators', { signal }),
  runCalculator: (kind: string, payload: Record<string, unknown>) =>
    request<Record<string, unknown>>(`/api/v1/calculators/${encodeURIComponent(kind)}`, {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  templates: (signal?: AbortSignal) =>
    request<{ templates: TemplateMeta[] }>('/api/v1/templates', { signal }),
  renderTemplate: (templateId: string, payload: Record<string, unknown>) =>
    request<string | Record<string, unknown>>(
      `/api/v1/templates/${encodeURIComponent(templateId)}/render`,
      { method: 'POST', body: JSON.stringify(payload) },
    ),

  auditCitations: (body: { text: string; facts_date?: string | null; format?: string }) =>
    request<CitationAuditReport>('/api/v1/audit-citations', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  auditOpposability: (body: {
    refs: Array<{ corpus: string; source_id: string }>;
    facts_date?: string | null;
    format?: string;
  }) =>
    request<Record<string, unknown>>('/api/v1/audit-opposability', {
      method: 'POST',
      body: JSON.stringify(body),
    }),

  reviews: (state = 'pending', limit = 50, signal?: AbortSignal) =>
    request<{ items: ReviewItem[] }>(
      `/api/v1/reviews?state=${encodeURIComponent(state)}&limit=${limit}`,
      { signal },
    ),
  submitReview: (
    itemId: string,
    body: {
      reviewer_id: string;
      action: 'accept' | 'reject' | 'correct' | 'defer';
      corrected_target_id?: string;
      corrected_relation_kind?: string;
      reason: string;
      input_digest: string;
    },
  ) =>
    request<Record<string, unknown>>(`/api/v1/reviews/${encodeURIComponent(itemId)}`, {
      method: 'POST',
      headers: { 'Idempotency-Key': crypto.randomUUID() },
      body: JSON.stringify(body),
    }),

  decision: (id: string, signal?: AbortSignal) =>
    request<DecisionRecord>(`/api/v1/decisions/${encodeURIComponent(id)}`, { signal }),
};
