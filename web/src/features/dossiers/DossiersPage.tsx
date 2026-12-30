import { useState } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  Download,
  FolderOpen,
  Lock,
  Pin,
  Plus,
  Trash2,
} from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  Button,
  Card,
  CopyIdButton,
  CorpusBadge,
  DateLabel,
  EmptyState,
  ErrorBanner,
  SearchSkeleton,
  StatusPill,
} from '../../components/ui';
import { formatDateFr, shortDigest } from '../../lib/format';

export function DossiersPage() {
  const { dossierId } = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { isReviewer } = useAuth();
  const { activeDossier, setActiveDossier, notify } = useWorkspace();
  const [title, setTitle] = useState('');
  const [clientRef, setClientRef] = useState('');
  const [factsDate, setFactsDate] = useState('');
  const [showCreate, setShowCreate] = useState(false);

  const listQuery = useQuery({
    queryKey: ['dossiers'],
    queryFn: ({ signal }) => api.dossiers(signal),
    enabled: isReviewer,
  });

  const detailQuery = useQuery({
    queryKey: ['dossier', dossierId],
    queryFn: ({ signal }) => api.dossier(dossierId!, signal),
    enabled: isReviewer && Boolean(dossierId),
  });

  const driftQuery = useQuery({
    queryKey: ['dossier-drift', dossierId],
    queryFn: ({ signal }) => api.dossierDrift(dossierId!, signal),
    enabled: isReviewer && Boolean(dossierId),
  });

  const create = useMutation({
    mutationFn: () =>
      api.createDossier({
        title: title.trim(),
        client_ref: clientRef.trim(),
        facts_date: factsDate || null,
      }),
    onSuccess: (created) => {
      setTitle('');
      setClientRef('');
      setFactsDate('');
      setShowCreate(false);
      qc.invalidateQueries({ queryKey: ['dossiers'] });
      setActiveDossier({
        dossier_id: created.dossier_id,
        title: created.title,
        facts_date: created.facts_date,
      });
      notify(`Dossier « ${created.title} » créé et activé`);
      navigate(`/dossiers/${created.dossier_id}`);
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const delDossier = useMutation({
    mutationFn: (id: string) => api.deleteDossier(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['dossiers'] });
      if (activeDossier?.dossier_id === dossierId) setActiveDossier(null);
      notify('Dossier supprimé');
      navigate('/dossiers');
    },
  });

  const delItem = useMutation({
    mutationFn: (itemId: string) => api.deleteDossierItem(dossierId!, itemId),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['dossier', dossierId] });
      notify('Élément retiré');
    },
  });

  if (!isReviewer) {
    return (
      <div className="p-8">
        <EmptyState
          icon={Lock}
          title="Accès réservé aux Réviseurs et Admins"
          description="Les dossiers clients contiennent des informations privées isolées du corpus public."
        />
      </div>
    );
  }

  const exportDossier = async (format: 'html' | 'markdown') => {
    if (!dossierId) return;
    try {
      const out = await api.exportDossier(dossierId, format);
      const blob = new Blob([typeof out === 'string' ? out : JSON.stringify(out, null, 2)], {
        type: format === 'html' ? 'text/html;charset=utf-8' : 'text/markdown;charset=utf-8',
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `dossier-${dossierId}.${format === 'html' ? 'html' : 'md'}`;
      a.click();
      URL.revokeObjectURL(url);
      notify(`Dossier exporté (${format.toUpperCase()})`);
    } catch (e) {
      notify((e as Error).message, 'danger');
    }
  };

  const driftCount = Number(
    driftQuery.data?.count ?? driftQuery.data?.drifts?.length ?? driftQuery.data?.drifted_count ?? 0,
  );

  return (
    <div className="grid h-full min-h-0 grid-cols-1 overflow-hidden md:grid-cols-[310px_1fr]">
      {/* Left List */}
      <aside className="scroll-pane flex flex-col overflow-y-auto border-r p-3 space-y-3" style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}>
        <div className="flex items-center justify-between px-1">
          <h1 className="text-[14px] font-semibold">Dossiers clients</h1>
          <Button size="sm" variant="primary" onClick={() => setShowCreate((v) => !v)}>
            <Plus className="h-3.5 w-3.5" />
            Nouveau
          </Button>
        </div>

        <div
          className="flex items-center gap-1.5 rounded-[var(--radius-sm)] border px-2.5 py-1.5 text-[11px]"
          style={{ borderColor: 'var(--warn)', backgroundColor: 'var(--warn-soft)', color: 'var(--warn)' }}
        >
          <Lock className="h-3 w-3 shrink-0" />
          Strictement local au cabinet (jamais envoyé à un LLM)
        </div>

        {showCreate && (
          <Card className="p-3 space-y-2">
            <input
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              placeholder="Titre du dossier *"
              className="w-full rounded border px-2 py-1 text-[13px]"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <input
              value={clientRef}
              onChange={(e) => setClientRef(e.target.value)}
              placeholder="Référence client (ex. SAS-2026-04)"
              className="w-full rounded border px-2 py-1 text-[12.5px]"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <input
              type="date"
              value={factsDate}
              onChange={(e) => setFactsDate(e.target.value)}
              className="w-full rounded border px-2 py-1 font-mono-id text-[12.5px]"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <div className="flex justify-end gap-1.5">
              <Button size="sm" variant="ghost" onClick={() => setShowCreate(false)}>
                Annuler
              </Button>
              <Button size="sm" variant="primary" disabled={!title.trim() || create.isPending} onClick={() => create.mutate()}>
                Créer
              </Button>
            </div>
          </Card>
        )}

        {listQuery.isLoading ? (
          <SearchSkeleton rows={3} />
        ) : listQuery.error ? (
          <ErrorBanner message={(listQuery.error as Error).message} />
        ) : (listQuery.data?.dossiers ?? []).length === 0 ? (
          <EmptyState
            icon={FolderOpen}
            title="Aucun dossier"
            description="Créez un dossier client pour épingler des articles, BOFiP, notes et calculs."
          />
        ) : (
          <div className="space-y-1.5">
            {listQuery.data!.dossiers.map((d) => {
              const selected = d.dossier_id === dossierId;
              const isAct = activeDossier?.dossier_id === d.dossier_id;
              return (
                <button
                  key={d.dossier_id}
                  type="button"
                  onClick={() => navigate(`/dossiers/${d.dossier_id}`)}
                  className="w-full rounded-[var(--radius-md)] border p-3 text-left transition-colors cursor-pointer"
                  style={{
                    backgroundColor: 'var(--surface)',
                    borderColor: selected ? 'var(--accent)' : 'var(--line)',
                  }}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate text-[13px] font-semibold">{d.title}</span>
                    {isAct && <StatusPill label="Actif" tone="accent" />}
                  </div>
                  <div className="mt-1 flex items-center gap-2 text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                    {d.client_ref && <span className="font-mono-id">{d.client_ref}</span>}
                    {d.facts_date && <span>· Faits du {formatDateFr(d.facts_date)}</span>}
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </aside>

      {/* Right Detail */}
      <div className="scroll-pane min-h-0 overflow-y-auto p-6" style={{ backgroundColor: 'var(--surface)' }}>
        {!dossierId ? (
          <EmptyState
            icon={FolderOpen}
            title="Sélectionnez un dossier client"
            description="Activez un dossier pour épingler des articles depuis la recherche ou le lecteur, et surveiller toute dérive normative."
          />
        ) : detailQuery.isLoading ? (
          <SearchSkeleton rows={4} />
        ) : detailQuery.error ? (
          <ErrorBanner message={(detailQuery.error as Error).message} />
        ) : detailQuery.data ? (
          <div className="mx-auto max-w-4xl space-y-5">
            <div className="flex flex-wrap items-start justify-between gap-3 border-b pb-4" style={{ borderColor: 'var(--line)' }}>
              <div>
                <h2 className="font-serif-legal text-[26px] font-semibold">
                  {detailQuery.data.dossier.title}
                </h2>
                <div className="mt-1 flex flex-wrap items-center gap-3 text-[12.5px]" style={{ color: 'var(--ink-muted)' }}>
                  {detailQuery.data.dossier.client_ref && (
                    <span className="font-mono-id">{detailQuery.data.dossier.client_ref}</span>
                  )}
                  <DateLabel label="Date des faits" date={detailQuery.data.dossier.facts_date} />
                </div>
              </div>
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant={activeDossier?.dossier_id === dossierId ? 'primary' : 'secondary'}
                  onClick={() =>
                    setActiveDossier({
                      dossier_id: detailQuery.data!.dossier.dossier_id,
                      title: detailQuery.data!.dossier.title,
                      facts_date: detailQuery.data!.dossier.facts_date,
                    })
                  }
                >
                  <Pin className="h-3.5 w-3.5" />
                  {activeDossier?.dossier_id === dossierId ? 'Dossier actif' : 'Activer pour épingler'}
                </Button>
                <Button size="sm" variant="secondary" onClick={() => exportDossier('html')}>
                  <Download className="h-3.5 w-3.5" />
                  Export HTML
                </Button>
                <Button size="sm" variant="danger" onClick={() => delDossier.mutate(dossierId)}>
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            </div>

            {driftCount > 0 && (
              <div
                className="flex items-center gap-2 rounded-[var(--radius-md)] border px-3.5 py-2.5 text-[13px]"
                style={{ borderColor: 'var(--danger)', backgroundColor: 'var(--danger-soft)', color: 'var(--danger)' }}
              >
                <AlertTriangle className="h-4 w-4 shrink-0" />
                <span>
                  <strong>Dérive détectée :</strong> {driftCount} texte(s) épinglé(s) ont changé depuis l’épinglage.
                </span>
              </div>
            )}

            <div className="space-y-2.5">
              <h3 className="text-[12.5px] font-semibold uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                Pièces épinglées ({detailQuery.data.items.length})
              </h3>
              {detailQuery.data.items.length === 0 ? (
                <p className="text-[13px]" style={{ color: 'var(--ink-muted)' }}>
                  Aucune pièce encore. Activez ce dossier puis cliquez « Épingler » depuis le lecteur.
                </p>
              ) : (
                detailQuery.data.items.map((it) => (
                  <Card key={it.item_id} className="flex flex-wrap items-center justify-between gap-3 p-3.5">
                    <div className="min-w-0 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        {it.corpus ? (
                          <CorpusBadge corpus={it.corpus} compact />
                        ) : (
                          <StatusPill label={it.item_kind} tone="neutral" />
                        )}
                        {it.source_id && <CopyIdButton value={it.source_id} />}
                        {it.pinned_content_digest && (
                          <span className="font-mono-id text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                            sha256:{shortDigest(it.pinned_content_digest, 10)}
                          </span>
                        )}
                      </div>
                      <div className="truncate text-[13.5px] font-medium">
                        {String(it.payload_json?.title ?? it.source_id ?? it.item_kind)}
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                      {it.corpus && it.source_id && (
                        <Button
                          size="sm"
                          variant="secondary"
                          onClick={() => navigate(`/doc/${it.corpus}/${encodeURIComponent(it.source_id!)}`)}
                        >
                          Ouvrir
                        </Button>
                      )}
                      <Button size="sm" variant="ghost" onClick={() => delItem.mutate(it.item_id)}>
                        <Trash2 className="h-3.5 w-3.5" style={{ color: 'var(--danger)' }} />
                      </Button>
                    </div>
                  </Card>
                ))
              )}
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}
