import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Check, CheckSquare, Clock, Lock, X } from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  Button,
  Card,
  CopyIdButton,
  EmptyState,
  ErrorBanner,
  SearchSkeleton,
  StatusPill,
} from '../../components/ui';
import { shortDigest } from '../../lib/format';

export function ReviewQueuePage() {
  const { isReviewer, user } = useAuth();
  const { notify } = useWorkspace();
  const qc = useQueryClient();
  const [stateFilter, setStateFilter] = useState<'pending' | 'resolved' | 'deferred'>('pending');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const [reason, setReason] = useState('');

  const { data, isLoading, error } = useQuery({
    queryKey: ['reviews', stateFilter],
    queryFn: ({ signal }) => api.reviews(stateFilter, 50, signal),
    enabled: isReviewer,
  });

  const items = data?.items ?? [];
  const active = items[selectedIdx] ?? null;

  const submit = useMutation({
    mutationFn: (action: 'accept' | 'reject' | 'defer') =>
      api.submitReview(active!.item_id, {
        reviewer_id: user?.email ?? 'reviewer',
        action,
        reason: reason.trim() || `Action rapide : ${action}`,
        input_digest: active!.input_digest,
      }),
    onSuccess: (_, action) => {
      setReason('');
      qc.invalidateQueries({ queryKey: ['reviews'] });
      notify(`Revue enregistrée (${action})`);
      setSelectedIdx((i) => Math.max(0, Math.min(i, items.length - 2)));
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  useEffect(() => {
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
      const key = e.key.toLowerCase();
      if (key === 'j') setSelectedIdx((i) => Math.min(items.length - 1, i + 1));
      if (key === 'k') setSelectedIdx((i) => Math.max(0, i - 1));
      if (active?.state === 'pending' && !submit.isPending) {
        if (key === 'a') submit.mutate('accept');
        if (key === 'r') submit.mutate('reject');
        if (key === 'd') submit.mutate('defer');
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [items.length, active, submit]);

  if (!isReviewer) {
    return (
      <EmptyState
        icon={Lock}
        title="Accès réservé aux Réviseurs et Admins"
        description="La file de revue humaine écrit des événements d’audit immuables."
      />
    );
  }

  return (
    <div className="grid h-full min-h-0 grid-cols-1 overflow-hidden md:grid-cols-[340px_1fr]">
      <aside className="scroll-pane overflow-y-auto border-r p-3 space-y-2" style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}>
        <div className="flex items-center justify-between px-1">
          <h1 className="text-[14px] font-semibold">Revue humaine</h1>
          <select
            value={stateFilter}
            onChange={(e) => {
              setStateFilter(e.target.value as 'pending' | 'resolved' | 'deferred');
              setSelectedIdx(0);
            }}
            className="rounded border px-2 py-0.5 text-[12px]"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
          >
            <option value="pending">En attente</option>
            <option value="resolved">Résolus</option>
            <option value="deferred">Reportés</option>
          </select>
        </div>
        <div className="px-1 text-[11px]" style={{ color: 'var(--ink-muted)' }}>
          Raccourcis : <kbd className="font-mono-id">J</kbd>/<kbd className="font-mono-id">K</kbd> naviguer ·{' '}
          <kbd className="font-mono-id">A</kbd> accepter · <kbd className="font-mono-id">R</kbd> rejeter ·{' '}
          <kbd className="font-mono-id">D</kbd> reporter
        </div>

        {isLoading ? (
          <SearchSkeleton rows={5} />
        ) : error ? (
          <ErrorBanner message={(error as Error).message} />
        ) : items.length === 0 ? (
          <EmptyState
            icon={CheckSquare}
            title="File vide"
            description="Aucun élément dans cet état."
          />
        ) : (
          items.map((it, idx) => (
            <button
              key={it.item_id}
              type="button"
              onClick={() => setSelectedIdx(idx)}
              className="w-full rounded-[var(--radius-sm)] border p-2.5 text-left cursor-pointer"
              style={{
                backgroundColor: 'var(--surface)',
                borderColor: idx === selectedIdx ? 'var(--accent)' : 'var(--line)',
              }}
            >
              <div className="flex items-center justify-between gap-2">
                <StatusPill label={it.item_kind} tone="neutral" />
                <span className="font-mono-id text-[10.5px]" style={{ color: 'var(--ink-muted)' }}>
                  p={it.priority.toFixed(2)}
                </span>
              </div>
              <div className="mt-1 truncate font-mono-id text-[11.5px] font-medium">
                {it.raw_surface || it.item_id}
              </div>
            </button>
          ))
        )}
      </aside>

      <div className="scroll-pane overflow-y-auto p-6" style={{ backgroundColor: 'var(--surface)' }}>
        {active ? (
          <div className="mx-auto max-w-3xl space-y-4">
            <div className="flex flex-wrap items-center gap-2">
              <StatusPill label={active.state} tone={active.state === 'resolved' ? 'ok' : 'warn'} />
              <CopyIdButton value={active.item_id} />
              <span className="font-mono-id text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                digest:{shortDigest(active.input_digest, 12)}
              </span>
            </div>
            <Card className="p-4 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h2 className="text-[13px] font-semibold">Mention à arbitrer</h2>
                <StatusPill label={active.item_kind} tone="neutral" />
              </div>
              <dl className="grid grid-cols-1 gap-2 text-[12.5px] sm:grid-cols-2">
                <div>
                  <dt className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Mention brute</dt>
                  <dd className="font-mono-id font-medium">{active.raw_surface || '—'}</dd>
                </div>
                <div>
                  <dt className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Forme normalisée</dt>
                  <dd className="font-mono-id">{active.normalized_surface || '—'}</dd>
                </div>
                <div>
                  <dt className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Source</dt>
                  <dd className="font-mono-id">
                    {active.source_corpus ? `${active.source_corpus}:${active.source_id ?? ''}` : active.mention_id}
                  </dd>
                </div>
                <div>
                  <dt className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Priorité</dt>
                  <dd className="font-mono-id">{active.priority.toFixed(2)}</dd>
                </div>
              </dl>
              {active.context && (
                <blockquote
                  className="rounded-[var(--radius-sm)] border px-3.5 py-2.5 font-serif-legal text-[14.5px] leading-relaxed"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                >
                  «&nbsp;{active.context}&nbsp;»
                </blockquote>
              )}
              {Array.isArray(active.candidates) && active.candidates.length > 0 && (
                <div className="overflow-x-auto rounded border" style={{ borderColor: 'var(--line)' }}>
                  <table className="w-full text-left text-[12px]">
                    <thead style={{ backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-muted)' }}>
                      <tr>
                        <th className="px-2.5 py-1.5 font-medium">Candidat</th>
                        <th className="px-2.5 py-1.5 font-medium">Route</th>
                        <th className="px-2.5 py-1.5 font-medium">Score</th>
                      </tr>
                    </thead>
                    <tbody>
                      {active.candidates.map((c, idx) => (
                        <tr key={idx} className="border-t" style={{ borderColor: 'var(--line-subtle)' }}>
                          <td className="px-2.5 py-1.5 font-mono-id">{c.title || c.source_id || c.id || '—'}</td>
                          <td className="px-2.5 py-1.5">{c.route ?? '—'}</td>
                          <td className="px-2.5 py-1.5 font-mono-id">{typeof c.score === 'number' ? c.score.toFixed(3) : '—'}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
              <details className="text-[12px]">
                <summary className="cursor-pointer" style={{ color: 'var(--ink-muted)' }}>
                  Voir le JSON complet d’audit
                </summary>
                <pre
                  className="mt-2 overflow-auto whitespace-pre-wrap rounded p-3 font-mono-id text-[11.5px]"
                  style={{ backgroundColor: 'var(--bg)', color: 'var(--ink-secondary)' }}
                >
                  {JSON.stringify(active, null, 2)}
                </pre>
              </details>
            </Card>
            {active.state === 'pending' && (
              <Card className="p-4 space-y-3">
                <textarea
                  value={reason}
                  onChange={(e) => setReason(e.target.value)}
                  rows={2}
                  placeholder="Motif de la décision (journal d’audit immuable)…"
                  className="w-full rounded border p-2.5 text-[13px]"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                />
                <div className="flex flex-wrap gap-2">
                  <Button variant="primary" disabled={submit.isPending} onClick={() => submit.mutate('accept')}>
                    <Check className="h-3.5 w-3.5" />
                    Accepter
                  </Button>
                  <Button variant="danger" disabled={submit.isPending} onClick={() => submit.mutate('reject')}>
                    <X className="h-3.5 w-3.5" />
                    Rejeter
                  </Button>
                  <Button variant="secondary" disabled={submit.isPending} onClick={() => submit.mutate('defer')}>
                    <Clock className="h-3.5 w-3.5" />
                    Reporter
                  </Button>
                </div>
              </Card>
            )}
          </div>
        ) : (
          <EmptyState
            icon={CheckSquare}
            title="Sélectionnez un élément à arbitrer"
            description="Chaque décision ajoute un événement immuable dans review_event sans écraser la sortie initiale."
          />
        )}
      </div>
    </div>
  );
}
