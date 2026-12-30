import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Bell, Calendar, Download, Plus, Rss, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import type { WatchlistEntry } from '../../api/types';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, EmptyState, ErrorBanner, SearchSkeleton, StatusPill } from '../../components/ui';

export function VeillePage() {
  const { isReviewer } = useAuth();
  const { notify } = useWorkspace();
  const qc = useQueryClient();
  const [kind, setKind] = useState<WatchlistEntry['kind']>('bofip_series');
  const [pattern, setPattern] = useState('');
  const [label, setLabel] = useState('');
  const [regime, setRegime] = useState('');

  const watchQuery = useQuery({
    queryKey: ['watchlists'],
    queryFn: ({ signal }) => api.watchlists(signal),
  });

  const calQuery = useQuery({
    queryKey: ['calendar', regime],
    queryFn: ({ signal }) => api.calendar(regime || undefined, signal),
  });

  const addWatch = useMutation({
    mutationFn: () => api.createWatchlist({ kind, pattern: pattern.trim(), label: label.trim() || pattern.trim() }),
    onSuccess: () => {
      setPattern('');
      setLabel('');
      qc.invalidateQueries({ queryKey: ['watchlists'] });
      notify('Alerte de veille ajoutée');
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const delWatch = useMutation({
    mutationFn: (id: string) => api.deleteWatchlist(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['watchlists'] });
      notify('Alerte supprimée');
    },
  });

  const entries =
    watchQuery.data?.items ?? watchQuery.data?.entries ?? watchQuery.data?.watchlists ?? [];

  const copyAtom = async () => {
    try {
      await navigator.clipboard.writeText(`${window.location.origin}/api/v1/watchlists/feed.xml`);
      notify('URL du flux Atom copiée');
    } catch {
      notify('Copie refusée', 'warn');
    }
  };

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-5xl space-y-6">
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div>
            <h1 className="font-serif-legal text-[28px] font-semibold">Veille fiscale & Échéancier</h1>
            <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
              Surveillez vos séries BOFiP, articles clés et mots-clés, et téléchargez le calendrier fiscal 2026.
            </p>
          </div>
          <div className="flex gap-2">
            <Button size="sm" variant="secondary" onClick={copyAtom}>
              <Rss className="h-3.5 w-3.5" />
              Flux Atom
            </Button>
            <a
              href={`/api/v1/calendar.ics${regime ? `?regime=${encodeURIComponent(regime)}` : ''}`}
              className="inline-flex items-center gap-1.5 rounded-[var(--radius-sm)] border px-2.5 py-1 text-[12px] font-medium"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)', color: 'var(--ink)' }}
            >
              <Download className="h-3.5 w-3.5" />
              Échéancier .ics
            </a>
          </div>
        </div>

        <div className="grid gap-6 lg:grid-cols-2">
          {/* Watchlists */}
          <Card className="p-4 space-y-4">
            <div className="flex items-center gap-2">
              <Bell className="h-4 w-4" style={{ color: 'var(--accent)' }} />
              <h2 className="text-[14px] font-semibold">Alertes actives ({entries.length})</h2>
            </div>

            {isReviewer && (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  if (pattern.trim()) addWatch.mutate();
                }}
                className="grid gap-2 sm:grid-cols-[140px_1fr]"
              >
                <select
                  value={kind}
                  onChange={(e) => setKind(e.target.value as WatchlistEntry['kind'])}
                  className="rounded border px-2 py-1.5 text-[12.5px]"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                >
                  <option value="bofip_series">Série BOFiP</option>
                  <option value="entity">ID article</option>
                  <option value="keyword">Mot-clé</option>
                </select>
                <input
                  value={pattern}
                  onChange={(e) => setPattern(e.target.value)}
                  placeholder="Ex. BOI-IS-LIQ, LEGIARTI…"
                  className="rounded border px-2.5 py-1.5 font-mono-id text-[12.5px]"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                />
                <input
                  value={label}
                  onChange={(e) => setLabel(e.target.value)}
                  placeholder="Libellé (optionnel)"
                  className="rounded border px-2.5 py-1.5 text-[12.5px] sm:col-span-2"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                />
                <Button type="submit" variant="primary" size="sm" disabled={!pattern.trim()} className="sm:col-span-2">
                  <Plus className="h-3.5 w-3.5" />
                  Ajouter l’alerte
                </Button>
              </form>
            )}

            {watchQuery.isLoading ? (
              <SearchSkeleton rows={3} />
            ) : watchQuery.error ? (
              <ErrorBanner message={(watchQuery.error as Error).message} />
            ) : entries.length === 0 ? (
              <EmptyState
                icon={Bell}
                title="Aucune alerte configurée"
                description="Ajoutez une série BOFiP ou un mot-clé pour détecter les changements à chaque synchronisation quotidienne."
              />
            ) : (
              <div className="divide-y" style={{ borderColor: 'var(--line-subtle)' }}>
                {entries.map((w) => (
                  <div key={w.watch_id} className="flex items-center justify-between gap-2 py-2.5">
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <StatusPill label={w.kind} tone="neutral" />
                        <span className="truncate text-[13px] font-medium">{w.label}</span>
                      </div>
                      <div className="font-mono-id text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                        {w.pattern}
                      </div>
                    </div>
                    {isReviewer && (
                      <Button size="sm" variant="ghost" onClick={() => delWatch.mutate(w.watch_id)}>
                        <Trash2 className="h-3.5 w-3.5" style={{ color: 'var(--danger)' }} />
                      </Button>
                    )}
                  </div>
                ))}
              </div>
            )}
          </Card>

          {/* Calendar */}
          <Card className="p-4 space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Calendar className="h-4 w-4" style={{ color: 'var(--accent)' }} />
                <h2 className="text-[14px] font-semibold">Échéancier fiscal</h2>
              </div>
              <select
                value={regime}
                onChange={(e) => setRegime(e.target.value)}
                aria-label="Filtrer par régime"
                className="rounded border px-2 py-1 text-[12px]"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              >
                <option value="">Tous régimes</option>
                <option value="IS">IS</option>
                <option value="TVA">TVA</option>
                <option value="IR">IR</option>
                <option value="CFE">CFE / CVAE</option>
              </select>
            </div>

            {calQuery.isLoading ? (
              <SearchSkeleton rows={4} />
            ) : (
              <div className="scroll-pane max-h-[420px] space-y-2 overflow-y-auto pr-1">
                {(calQuery.data?.deadlines ?? []).map((dl, idx) => (
                  <div
                    key={idx}
                    className="rounded-[var(--radius-sm)] border p-3 text-[12.5px]"
                    style={{ borderColor: 'var(--line-subtle)', backgroundColor: 'var(--bg)' }}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-semibold">{dl.obligation}</span>
                      <StatusPill label={dl.regime || 'Fiscal'} tone="accent" />
                    </div>
                    <div className="mt-1" style={{ color: 'var(--ink-secondary)' }}>
                      {dl.deadline_rule}
                    </div>
                    <div className="mt-1 font-mono-id text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                      {dl.form} · {dl.cgi_ref}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </Card>
        </div>
      </div>
    </div>
  );
}
