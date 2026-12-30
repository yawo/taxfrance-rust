import { useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { Bug, Lock } from 'lucide-react';
import { api } from '../../api/client';
import type { SearchDebugResponse } from '../../api/types';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, CorpusBadge, EmptyState, ErrorBanner, StatusPill } from '../../components/ui';

export function SearchDebugPage() {
  const { isAdmin } = useAuth();
  const { factsDate } = useWorkspace();
  const [query, setQuery] = useState('taxe foncière exonération');
  const [data, setData] = useState<SearchDebugResponse | null>(null);

  const run = useMutation({
    mutationFn: () => api.searchDebug({ query: query.trim(), facts_date: factsDate || null, limit: 15 }),
    onSuccess: (d) => setData(d),
  });

  if (!isAdmin) {
    return (
      <EmptyState
        icon={Lock}
        title="Accès réservé aux Admins"
        description="Les diagnostics de ranking et de fusion RRF sont réservés aux administrateurs."
      />
    );
  }

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-6xl space-y-5">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Search Debug</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Cascade de scores : FTS lexical, dense HNSW, fusion RRF, bonus graphe et autorité juridique.
          </p>
        </div>

        <Card className="p-4">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (query.trim()) run.mutate();
            }}
            className="flex gap-2"
          >
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              className="flex-1 rounded border px-3 py-1.5 text-[13.5px]"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <Button type="submit" variant="primary" disabled={run.isPending}>
              <Bug className="h-3.5 w-3.5" />
              Diagnostiquer
            </Button>
          </form>
        </Card>

        {run.error && <ErrorBanner message={(run.error as Error).message} />}

        {data && (
          <div className="space-y-4">
            <div className="flex flex-wrap items-center gap-2 text-[12px]">
              <StatusPill label={data.retrieval_mode} tone="accent" />
              {data.embedding_space_id && <StatusPill label={data.embedding_space_id} tone="neutral" />}
              <span className="font-mono-id" style={{ color: 'var(--ink-muted)' }}>
                normalisé : « {data.normalized_query} »
              </span>
            </div>

            <div className="overflow-x-auto rounded-[var(--radius-md)] border" style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}>
              <table className="w-full text-left text-[12px]">
                <thead style={{ backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-muted)' }}>
                  <tr>
                    <th className="px-3 py-2">#</th>
                    <th className="px-3 py-2">Document</th>
                    <th className="px-3 py-2 font-mono-id">Lex</th>
                    <th className="px-3 py-2 font-mono-id">Dense</th>
                    <th className="px-3 py-2 font-mono-id">RRF</th>
                    <th className="px-3 py-2 font-mono-id">Graphe</th>
                    <th className="px-3 py-2 font-mono-id">Final</th>
                  </tr>
                </thead>
                <tbody>
                  {data.hits.map((h) => (
                    <tr key={h.hit.chunk.chunk_id} className="border-t" style={{ borderColor: 'var(--line-subtle)' }}>
                      <td className="px-3 py-2 font-mono-id">{h.rank}</td>
                      <td className="px-3 py-2">
                        <div className="flex items-center gap-2">
                          <CorpusBadge corpus={h.hit.document.corpus} compact ftsOnly={h.hit.document.corpus === 'jade'} />
                          <span className="max-w-[320px] truncate font-medium">
                            {h.hit.document.title || h.hit.document.source_id}
                          </span>
                        </div>
                      </td>
                      <td className="px-3 py-2 font-mono-id">{h.lexical_rank ?? '—'}</td>
                      <td className="px-3 py-2 font-mono-id">{h.dense_rank ?? '—'}</td>
                      <td className="px-3 py-2 font-mono-id">{h.fused_rrf?.toFixed(4) ?? '—'}</td>
                      <td className="px-3 py-2 font-mono-id">{h.graph_bonus?.toFixed(4) ?? '—'}</td>
                      <td className="px-3 py-2 font-mono-id font-semibold">{h.final_score?.toFixed(4) ?? '—'}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
