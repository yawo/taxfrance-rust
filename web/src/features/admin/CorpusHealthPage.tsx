import { useQuery } from '@tanstack/react-query';
import { Activity, Lock, ShieldAlert } from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { Card, CorpusBadge, EmptyState, ErrorBanner, SearchSkeleton, StatusPill } from '../../components/ui';
import { formatDateFr, formatInt } from '../../lib/format';

export function CorpusHealthPage() {
  const { isAdmin } = useAuth();

  const corporaQuery = useQuery({
    queryKey: ['corpora'],
    queryFn: ({ signal }) => api.corpora(signal),
    enabled: isAdmin,
  });

  const extQuery = useQuery({
    queryKey: ['ext-corpora'],
    queryFn: ({ signal }) => api.extCorpora(signal),
    enabled: isAdmin,
  });

  const healthQuery = useQuery({
    queryKey: ['corpus-health'],
    queryFn: ({ signal }) => api.corpusHealth(signal),
    enabled: isAdmin,
  });

  if (!isAdmin) {
    return (
      <EmptyState
        icon={Lock}
        title="Accès réservé aux Admins"
        description="Les métriques d’ingestion et d’intégrité de la base sont réservées aux administrateurs."
      />
    );
  }

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-5xl space-y-6">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Corpus & Santé</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Volumétrie en direct, fraîcheur des synchronisations quotidiennes et posture de confidentialité.
          </p>
        </div>

        <div
          className="flex items-start gap-2.5 rounded-[var(--radius-md)] border px-3.5 py-2.5 text-[12.5px]"
          style={{ borderColor: 'var(--warn)', backgroundColor: 'var(--warn-soft)', color: 'var(--warn)' }}
        >
          <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            En production GCP (<span className="font-mono-id">us-west1</span>), les requêtes de recherche sont vectorisées par <strong>Vertex AI <span className="font-mono-id">gemini-embedding-001</span></strong> (1024 dims). Le corpus JADE fonctionne en <strong>FTS lexical uniquement</strong> pour rester dans le budget <span className="font-mono-id">db-g1-small</span>.
          </span>
        </div>

        {corporaQuery.isLoading ? (
          <SearchSkeleton rows={3} />
        ) : corporaQuery.error ? (
          <ErrorBanner message={(corporaQuery.error as Error).message} />
        ) : (
          <div className="grid gap-3 sm:grid-cols-3">
            {corporaQuery.data?.map((c) => (
              <Card key={c.corpus} className="p-4 space-y-2">
                <div className="flex items-center justify-between">
                  <CorpusBadge corpus={c.corpus} ftsOnly={c.corpus === 'jade'} />
                  <StatusPill
                    label={c.documents > 0 ? 'Ingéré' : 'Non ingéré'}
                    tone={c.documents > 0 ? 'ok' : 'warn'}
                  />
                </div>
                <div className="font-mono-id text-[26px] font-semibold">{formatInt(c.documents)}</div>
                <div className="text-[12px]" style={{ color: 'var(--ink-muted)' }}>
                  {formatInt(c.versions)} versions · {formatInt(c.units)} unités · {formatInt(c.chunks)} extraits
                </div>
                {c.latest_ingest && (
                  <div className="border-t pt-2 text-[11px]" style={{ borderColor: 'var(--line-subtle)', color: 'var(--ink-muted)' }}>
                    Dernier sync : <span className="font-mono-id">{formatDateFr(c.latest_ingest.finished_at ?? c.latest_ingest.started_at)}</span> ({c.latest_ingest.state})
                  </div>
                )}
              </Card>
            ))}
          </div>
        )}

        {extQuery.data && (
          <div className="grid gap-3 sm:grid-cols-3">
            {extQuery.data.corpora.map((e) => (
              <Card key={e.corpus} className="p-4 space-y-1.5">
                <div className="flex items-center justify-between">
                  <CorpusBadge corpus={e.corpus} compact />
                  <StatusPill
                    label={e.documents > 0 ? 'Actif' : 'Non ingéré'}
                    tone={e.documents > 0 ? 'ok' : 'neutral'}
                  />
                </div>
                <div className="font-mono-id text-[22px] font-semibold">{formatInt(e.documents)}</div>
                <div className="text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                  {e.label} · {e.license_id}
                </div>
              </Card>
            ))}
          </div>
        )}

        {healthQuery.data && (
          <Card className="p-4">
            <div className="mb-2 flex items-center gap-2">
              <Activity className="h-4 w-4" style={{ color: 'var(--accent)' }} />
              <h2 className="text-[13.5px] font-semibold">Diagnostic détaillé (/api/v1/health/corpus)</h2>
            </div>
            <pre
              className="scroll-pane max-h-[360px] overflow-auto rounded p-3 font-mono-id text-[11.5px]"
              style={{ backgroundColor: 'var(--bg)', color: 'var(--ink-secondary)' }}
            >
              {JSON.stringify(healthQuery.data, null, 2)}
            </pre>
          </Card>
        )}
      </div>
    </div>
  );
}
