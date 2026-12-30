import { useEffect, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { useQuery } from '@tanstack/react-query';
import { Search, SlidersHorizontal } from 'lucide-react';
import { api } from '../../api/client';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  ApplicabilityBadge,
  Button,
  CorpusBadge,
  DateLabel,
  EmptyState,
  ErrorBanner,
  HighlightedText,
  SearchSkeleton,
  StatusPill,
} from '../../components/ui';
import { DocumentReaderPanel } from '../reader/DocumentReaderPanel';
import { formatInt } from '../../lib/format';

const CORPUS_CHIPS = [
  { id: 'legi', label: 'LEGI' },
  { id: 'bofip', label: 'BOFiP' },
  { id: 'jade', label: 'JADE · FTS' },
];

export function SearchPage() {
  const [sp, setSp] = useSearchParams();
  const { factsDate, setFactsDate } = useWorkspace();
  const initialQ = sp.get('q') ?? '';
  const urlDate = sp.get('date');

  const [input, setInput] = useState(initialQ);
  const [selectedCorpora, setSelectedCorpora] = useState<string[]>(() =>
    sp.get('corpus') ? sp.get('corpus')!.split(',').filter(Boolean) : [],
  );
  const [sort, setSort] = useState(sp.get('sort') ?? 'relevance');
  const [limit, setLimit] = useState(20);
  const [expandSynonyms, setExpandSynonyms] = useState(true);
  const [selectedDoc, setSelectedDoc] = useState<{ corpus: string; source_id: string } | null>(null);
  const [elapsedMs, setElapsedMs] = useState<number | null>(null);

  useEffect(() => {
    if (urlDate && urlDate !== factsDate) {
      setFactsDate(urlDate);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [urlDate]);

  useEffect(() => {
    setInput(initialQ);
  }, [initialQ]);

  const activeQuery = (sp.get('q') ?? '').trim();

  const { data, isLoading, isFetching, error, refetch } = useQuery({
    queryKey: ['search', activeQuery, factsDate, selectedCorpora.join(','), sort, limit, expandSynonyms],
    queryFn: async ({ signal }) => {
      const t0 = performance.now();
      const res = await api.search(
        {
          query: activeQuery,
          facts_date: factsDate || null,
          limit,
          sort,
          facets: selectedCorpora.length ? { corpora: selectedCorpora } : undefined,
          expand_synonyms: expandSynonyms,
          include_supplementary: true,
        },
        signal,
      );
      setElapsedMs(Math.round(performance.now() - t0));
      return res;
    },
    enabled: activeQuery.length > 0,
    placeholderData: (prev) => prev,
  });

  useEffect(() => {
    if (!selectedDoc && data?.hits?.length) {
      setSelectedDoc({
        corpus: data.hits[0].document.corpus,
        source_id: data.hits[0].document.source_id,
      });
    }
  }, [data, selectedDoc]);

  useEffect(() => {
    const hits = data?.hits ?? [];
    if (!hits.length) return;
    const onKey = (e: KeyboardEvent) => {
      if (
        e.metaKey ||
        e.ctrlKey ||
        e.altKey ||
        e.target instanceof HTMLInputElement ||
        e.target instanceof HTMLTextAreaElement ||
        e.target instanceof HTMLSelectElement
      ) {
        return;
      }
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
      e.preventDefault();
      const idx = hits.findIndex(
        (h) => h.document.corpus === selectedDoc?.corpus && h.document.source_id === selectedDoc?.source_id,
      );
      const nextIdx =
        e.key === 'ArrowDown'
          ? Math.min(hits.length - 1, idx < 0 ? 0 : idx + 1)
          : Math.max(0, idx <= 0 ? 0 : idx - 1);
      const next = hits[nextIdx];
      if (next) {
        setSelectedDoc({ corpus: next.document.corpus, source_id: next.document.source_id });
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [data?.hits, selectedDoc]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = input.trim();
    if (!trimmed) return;
    setSelectedDoc(null);
    setLimit(20);
    const next = new URLSearchParams({ q: trimmed });
    if (factsDate) next.set('date', factsDate);
    if (selectedCorpora.length) next.set('corpus', selectedCorpora.join(','));
    if (sort !== 'relevance') next.set('sort', sort);
    setSp(next);
  };

  const toggleCorpus = (id: string) => {
    setSelectedCorpora((prev) =>
      prev.includes(id) ? prev.filter((c) => c !== id) : [...prev, id],
    );
  };

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {/* Compact Search Bar & Facets */}
      <div
        className="shrink-0 border-b px-4 py-2.5"
        style={{ backgroundColor: 'var(--surface)', borderColor: 'var(--line)' }}
      >
        <form onSubmit={submit} className="flex flex-wrap items-center gap-2">
          <div
            className="flex min-w-[240px] flex-1 items-center gap-2 rounded-[var(--radius-sm)] border px-2.5 py-1.5"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
          >
            <Search className="h-4 w-4 shrink-0" style={{ color: 'var(--accent)' }} />
            <input
              value={input}
              onChange={(e) => setInput(e.target.value)}
              placeholder="Rechercher un article, une doctrine BOFiP, un arrêt…"
              className="w-full bg-transparent text-[13.5px] outline-none"
            />
          </div>
          <Button type="submit" variant="primary" disabled={!input.trim()}>
            Rechercher
          </Button>
          <select
            value={sort}
            onChange={(e) => setSort(e.target.value)}
            aria-label="Trier les résultats"
            className="rounded-[var(--radius-sm)] border px-2 py-1.5 text-[12.5px] outline-none"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
          >
            <option value="relevance">Pertinence</option>
            <option value="date_desc">Plus récents</option>
            <option value="authority">Autorité</option>
          </select>
        </form>

        <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-[12px]">
          <div className="flex flex-wrap items-center gap-1.5">
            <SlidersHorizontal className="h-3.5 w-3.5 opacity-60" />
            {CORPUS_CHIPS.map((chip) => {
              const active = selectedCorpora.includes(chip.id);
              const count = data?.facet_counts?.by_corpus?.[chip.id];
              return (
                <button
                  key={chip.id}
                  type="button"
                  onClick={() => toggleCorpus(chip.id)}
                  className="inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 font-medium transition-colors cursor-pointer"
                  style={{
                    borderColor: active ? 'var(--accent)' : 'var(--line)',
                    backgroundColor: active ? 'var(--accent-soft)' : 'transparent',
                    color: active ? 'var(--accent)' : 'var(--ink-secondary)',
                  }}
                >
                  {chip.label}
                  {count != null && <span className="font-mono-id opacity-75">{count}</span>}
                </button>
              );
            })}
            <label className="ml-2 inline-flex items-center gap-1.5 text-[12px]" style={{ color: 'var(--ink-muted)' }}>
              <input
                type="checkbox"
                checked={expandSynonyms}
                onChange={(e) => setExpandSynonyms(e.target.checked)}
              />
              Synonymes fiscaux
            </label>
          </div>
          {data && (
            <div className="flex items-center gap-2" aria-live="polite" style={{ color: 'var(--ink-muted)' }}>
              <span className="font-mono-id">
                {formatInt(data.total_available)} résultat{data.total_available > 1 ? 's' : ''}
              </span>
              <StatusPill label={data.retrieval_mode} tone="neutral" />
              {elapsedMs != null && <span className="font-mono-id text-[11px]">{elapsedMs} ms</span>}
            </div>
          )}
        </div>
      </div>

      {isFetching && <div className="loading-bar shrink-0" />}

      {/* Split-Pane Body */}
      <div className="grid min-h-0 flex-1 grid-cols-1 overflow-hidden lg:grid-cols-[420px_1fr]">
        {/* Left Results List */}
        <div
          className="scroll-pane min-h-0 overflow-y-auto border-r p-3 space-y-2.5"
          style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
        >
          {!activeQuery ? (
            <EmptyState
              icon={Search}
              title="Lancez une recherche fiscale"
              description="Saisissez un mot-clé, une notion (ex. L. 80 A, CVAE, PFU) ou appuyez sur Ctrl+K pour un saut direct."
            />
          ) : isLoading ? (
            <SearchSkeleton rows={5} />
          ) : error ? (
            <ErrorBanner message={(error as Error).message} onRetry={() => refetch()} />
          ) : data && data.hits.length === 0 && data.supplementary_hits.length === 0 ? (
            <EmptyState
              icon={Search}
              title="Aucun résultat"
              description="Essayez d’élargir la date des faits, de retirer un filtre de corpus ou d’activer les synonymes fiscaux."
            />
          ) : (
            <>
              <div className={isFetching ? 'opacity-65 transition-opacity space-y-2.5' : 'space-y-2.5'}>
                {data?.hits.map((hit) => {
                  const isSel =
                    selectedDoc?.corpus === hit.document.corpus &&
                    selectedDoc?.source_id === hit.document.source_id;
                  return (
                    <button
                      key={`${hit.chunk.chunk_id}`}
                      type="button"
                      onClick={() =>
                        setSelectedDoc({
                          corpus: hit.document.corpus,
                          source_id: hit.document.source_id,
                        })
                      }
                      className="w-full rounded-[var(--radius-md)] border p-3.5 text-left transition-all cursor-pointer"
                      style={{
                        backgroundColor: 'var(--surface)',
                        borderColor: isSel ? 'var(--accent)' : 'var(--line)',
                        boxShadow: isSel ? '0 0 0 1px var(--accent)' : 'var(--shadow-sm)',
                      }}
                    >
                      <div className="flex flex-wrap items-center justify-between gap-1.5">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <CorpusBadge
                            corpus={hit.document.corpus}
                            compact
                            ftsOnly={hit.document.corpus === 'jade'}
                          />
                          <ApplicabilityBadge
                            applicability={hit.applicability}
                            factsDate={data.facts_date}
                          />
                        </div>
                        <span className="font-mono-id text-[10.5px]" style={{ color: 'var(--ink-muted)' }}>
                          {hit.score.toFixed(3)}
                        </span>
                      </div>
                      <h3 className="mt-2 line-clamp-2 text-[13.5px] font-semibold leading-snug">
                        <HighlightedText
                          text={hit.document.title || hit.document.source_id}
                          query={activeQuery}
                        />
                      </h3>
                      <p
                        className="mt-1.5 line-clamp-3 font-serif-legal text-[13px] leading-relaxed"
                        style={{ color: 'var(--ink-secondary)' }}
                      >
                        <HighlightedText text={hit.citation.quote} query={activeQuery} />
                      </p>
                      <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                        <span className="font-mono-id">{hit.document.source_id}</span>
                        <DateLabel label="En vigueur du" date={hit.version.valid_from} />
                      </div>
                    </button>
                  );
                })}

                {data?.supplementary_hits && data.supplementary_hits.length > 0 && (
                  <div className="pt-2">
                    <div
                      className="mb-2 px-1 text-[10.5px] font-semibold uppercase tracking-wider"
                      style={{ color: 'var(--ink-muted)' }}
                    >
                      Sources complémentaires ({data.supplementary_hits.length})
                    </div>
                    <div className="space-y-2">
                      {data.supplementary_hits.map((sh) => {
                        const isSel =
                          selectedDoc?.corpus === sh.corpus &&
                          selectedDoc?.source_id === sh.source_id;
                        return (
                          <button
                            key={`${sh.corpus}:${sh.source_id}`}
                            type="button"
                            onClick={() =>
                              setSelectedDoc({ corpus: sh.corpus, source_id: sh.source_id })
                            }
                            className="w-full rounded-[var(--radius-md)] border p-3 text-left cursor-pointer"
                            style={{
                              backgroundColor: 'var(--surface)',
                              borderColor: isSel ? 'var(--accent)' : 'var(--line)',
                            }}
                          >
                            <div className="flex flex-wrap items-center gap-1.5">
                              <CorpusBadge corpus={sh.corpus} compact />
                              {sh.opposable_l80a && <StatusPill label="Opposable L. 80 A" tone="ok" />}
                            </div>
                            <div className="mt-1.5 text-[13px] font-medium line-clamp-2">
                              {sh.title}
                            </div>
                            <p
                              className="mt-1 line-clamp-2 text-[12px]"
                              style={{ color: 'var(--ink-muted)' }}
                            >
                              {sh.snippet}
                            </p>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>

              {data?.has_more && (
                <Button
                  variant="secondary"
                  className="w-full"
                  onClick={() => setLimit((l) => Math.min(50, l + 20))}
                >
                  Charger plus de résultats
                </Button>
              )}
            </>
          )}
        </div>

        {/* Right 360° Reader Pane */}
        <div className="hidden min-h-0 overflow-hidden lg:block">
          {selectedDoc ? (
            <DocumentReaderPanel
              corpus={selectedDoc.corpus}
              sourceId={selectedDoc.source_id}
              compact
            />
          ) : (
            <div className="flex h-full items-center justify-center" style={{ backgroundColor: 'var(--surface)' }}>
              <EmptyState
                icon={Search}
                title="Sélectionnez un texte"
                description="Cliquez sur un résultat à gauche pour ouvrir sa lecture intégrale, ses versions, ses citations entrantes et ses notes privées."
              />
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
