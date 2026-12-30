import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query';
import {
  ArrowLeft,
  BookOpen,
  ExternalLink,
  FolderPlus,
  GitFork,
  History,
  Link2,
  Quote,
  ShieldCheck,
  StickyNote,
  Trash2,
} from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  Button,
  CopyIdButton,
  CorpusBadge,
  DateLabel,
  EmptyState,
  ErrorBanner,
  SearchSkeleton,
  StatusPill,
} from '../../components/ui';
import { formatBytes, formatDateFr, formatLegalCitation, shortDigest } from '../../lib/format';
import { safeOfficialUrl } from '../../lib/sanitize';

type ReaderTab = 'text' | 'diff' | 'backlinks' | 'notes' | 'provenance';

export function DocumentReaderPanel({
  corpus,
  sourceId,
  compact = false,
  onClose,
}: {
  corpus: string;
  sourceId: string;
  compact?: boolean;
  onClose?: () => void;
}) {
  const isExt = corpus === 'rep_min' || corpus === 'convention_fiscale' || corpus === 'judilibre_cass';
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { isReviewer, user } = useAuth();
  const { factsDate, activeDossier, pushRecentDoc, notify } = useWorkspace();
  const [tab, setTab] = useState<ReaderTab>('text');
  const [noteBody, setNoteBody] = useState('');

  const coreQuery = useQuery({
    queryKey: ['doc', corpus, sourceId, factsDate],
    queryFn: ({ signal }) => api.document(corpus, sourceId, factsDate || null, signal),
    enabled: !isExt,
    staleTime: 5 * 60_000,
  });

  const extQuery = useQuery({
    queryKey: ['ext-doc', corpus, sourceId],
    queryFn: ({ signal }) => api.extDocument(corpus, sourceId, signal),
    enabled: isExt,
    staleTime: 5 * 60_000,
  });

  const diffQuery = useQuery({
    queryKey: ['doc-diff', corpus, sourceId],
    queryFn: ({ signal }) => api.documentDiff(corpus, sourceId, undefined, undefined, signal),
    enabled: !isExt && tab === 'diff',
  });

  const backlinksQuery = useQuery({
    queryKey: ['doc-backlinks', corpus, sourceId, factsDate],
    queryFn: ({ signal }) => api.documentBacklinks(corpus, sourceId, factsDate || null, signal),
    enabled: !isExt && tab === 'backlinks',
  });

  const entityKey = `${corpus}:${sourceId}`;
  const notesQuery = useQuery({
    queryKey: ['notes-entity', entityKey],
    queryFn: ({ signal }) => api.notesForEntity(entityKey, signal),
    enabled: isReviewer && tab === 'notes',
  });

  const addNote = useMutation({
    mutationFn: () =>
      api.createNote({
        entity_id: entityKey,
        author: user?.email ?? 'cabinet',
        body: noteBody.trim(),
        tags: [],
      }),
    onSuccess: () => {
      setNoteBody('');
      qc.invalidateQueries({ queryKey: ['notes-entity', entityKey] });
      notify('Note privée enregistrée');
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const delNote = useMutation({
    mutationFn: (id: string) => api.deleteNote(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['notes-entity', entityKey] });
      notify('Note supprimée');
    },
  });

  const pinToDossier = useMutation({
    mutationFn: () =>
      api.addDossierItem(activeDossier!.dossier_id, {
        item_kind: isExt ? 'ext_document' : 'document',
        corpus,
        source_id: sourceId,
        payload_json: {
          title: isExt ? extQuery.data?.title : coreQuery.data?.document.title,
        },
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['dossier', activeDossier!.dossier_id] });
      notify(`Épinglé au dossier « ${activeDossier!.title} »`);
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const title = isExt ? extQuery.data?.title : coreQuery.data?.document.title;
  useEffect(() => {
    if (title) {
      pushRecentDoc({ corpus, source_id: sourceId, title });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [corpus, sourceId, title]);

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
      if (key === 'c' && !window.getSelection()?.toString()) {
        navigator.clipboard
          ?.writeText(formatLegalCitation({ corpus, sourceId, title, factsDate }))
          .then(() => notify('Citation formatée copiée'))
          .catch(() => notify('Copie refusée par le navigateur', 'warn'));
      } else if (key === 'd' && !isExt) {
        setTab((prev) => (prev === 'diff' ? 'text' : 'diff'));
      } else if (key === 'p' && isReviewer && activeDossier && !pinToDossier.isPending) {
        pinToDossier.mutate();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [corpus, sourceId, title, factsDate, isExt, isReviewer, activeDossier, pinToDossier.isPending]);

  const loading = isExt ? extQuery.isLoading : coreQuery.isLoading;
  const error = isExt ? extQuery.error : coreQuery.error;

  if (loading) return <SearchSkeleton rows={5} />;
  if (error) {
    return (
      <div className="p-5">
        <ErrorBanner message={(error as Error).message} />
      </div>
    );
  }

  const core = coreQuery.data;
  const ext = extQuery.data;
  const officialHref = safeOfficialUrl(isExt ? ext?.canonical_uri : core?.document.canonical_uri);
  const latestVer = core?.versions[core.versions.length - 1];

  const copyCitation = async () => {
    try {
      await navigator.clipboard.writeText(
        formatLegalCitation({ corpus, sourceId, title, factsDate }),
      );
      notify('Citation formatée copiée');
    } catch {
      notify('Copie refusée par le navigateur', 'warn');
    }
  };

  const tabs: Array<{ id: ReaderTab; label: string; icon: React.ComponentType<{ className?: string }> }> = [
    { id: 'text', label: 'Texte', icon: BookOpen },
    ...(!isExt
      ? [
          { id: 'diff' as const, label: `Versions (${core?.versions.length ?? 0})`, icon: History },
          { id: 'backlinks' as const, label: 'Qui cite ?', icon: Link2 },
        ]
      : []),
    ...(isReviewer ? [{ id: 'notes' as const, label: 'Notes privées', icon: StickyNote }] : []),
    { id: 'provenance', label: 'Provenance', icon: ShieldCheck },
  ];

  const backlinks =
    (backlinksQuery.data?.backlinks ?? backlinksQuery.data?.items ?? []) as Array<Record<string, unknown>>;

  return (
    <div className="flex h-full min-h-0 flex-col" style={{ backgroundColor: 'var(--surface)' }}>
      {/* Document Header */}
      <div className="border-b px-5 py-4" style={{ borderColor: 'var(--line)' }}>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            {onClose && (
              <Button size="sm" variant="ghost" onClick={onClose} aria-label="Fermer le lecteur">
                <ArrowLeft className="h-3.5 w-3.5" />
                Retour
              </Button>
            )}
            <CorpusBadge corpus={corpus} ftsOnly={corpus === 'jade'} />
            <CopyIdButton value={sourceId} />
            {isExt && ext?.opposable_l80a && <StatusPill label="Opposable L. 80 A (JO)" tone="ok" />}
            {!isExt && latestVer?.status && (
              <StatusPill
                label={latestVer.status}
                tone={latestVer.status.toUpperCase().includes('VIGUEUR') ? 'ok' : 'warn'}
              />
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button size="sm" variant="secondary" onClick={copyCitation}>
              <Quote className="h-3.5 w-3.5" />
              Citer
            </Button>
            {!isExt && (
              <Button
                size="sm"
                variant="secondary"
                onClick={() => navigate(`/graph?seeds=${encodeURIComponent(sourceId)}&depth=1`)}
              >
                <GitFork className="h-3.5 w-3.5" />
                Graphe
              </Button>
            )}
            {isReviewer && activeDossier && (
              <Button
                size="sm"
                variant="primary"
                disabled={pinToDossier.isPending}
                onClick={() => pinToDossier.mutate()}
              >
                <FolderPlus className="h-3.5 w-3.5" />
                Épingler
              </Button>
            )}
            {officialHref && (
              <a
                href={officialHref}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 rounded-[var(--radius-sm)] border px-2.5 py-1 text-[12px] font-medium"
                style={{ borderColor: 'var(--line)', color: 'var(--ink-secondary)' }}
              >
                Officiel
                <ExternalLink className="h-3 w-3" />
              </a>
            )}
          </div>
        </div>

        <h1
          className={`mt-3 font-serif-legal font-semibold leading-snug ${
            compact ? 'text-[20px]' : 'text-[26px]'
          }`}
          style={{ color: 'var(--ink)' }}
        >
          {title || sourceId}
        </h1>

        <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1">
          {isExt ? (
            <>
              <DateLabel label="Publié le" date={ext?.publication_date} />
              <DateLabel label="En vigueur du" date={ext?.valid_from} />
              <DateLabel label="Jusqu’au" date={ext?.valid_to} />
            </>
          ) : (
            <>
              <DateLabel label="En vigueur du" date={latestVer?.valid_from} />
              <DateLabel label="Jusqu’au" date={latestVer?.valid_to} />
              <DateLabel label="Publié le" date={latestVer?.publication_date} />
              {core?.document.parent_source_id && (
                <span className="text-[12px]" style={{ color: 'var(--ink-muted)' }}>
                  Code / parent :{' '}
                  <span className="font-mono-id" style={{ color: 'var(--ink-secondary)' }}>
                    {core.document.parent_source_id}
                  </span>
                </span>
              )}
            </>
          )}
        </div>

        {/* Sub-tabs */}
        <div
          role="tablist"
          className="-mb-4 mt-4 flex gap-1 overflow-x-auto"
          aria-label="Vues du document"
        >
          {tabs.map((t) => {
            const Icon = t.icon;
            const active = tab === t.id;
            return (
              <button
                key={t.id}
                role="tab"
                type="button"
                aria-selected={active}
                onClick={() => setTab(t.id)}
                className="inline-flex items-center gap-1.5 border-b-2 px-3 py-2 text-[12.5px] font-medium whitespace-nowrap transition-colors cursor-pointer"
                style={{
                  borderBottomColor: active ? 'var(--accent)' : 'transparent',
                  color: active ? 'var(--accent)' : 'var(--ink-muted)',
                }}
              >
                <Icon className="h-3.5 w-3.5" />
                {t.label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Body */}
      <div className="scroll-pane min-h-0 flex-1 overflow-y-auto px-5 py-6">
        {tab === 'text' && (
          <article className="mx-auto max-w-[70ch] space-y-6">
            {isExt ? (
              <div
                className="font-serif-legal whitespace-pre-wrap text-[17px] leading-[1.72]"
                style={{ color: 'var(--ink)' }}
              >
                {ext?.body_text}
              </div>
            ) : core?.units.length ? (
              core.units.map((u) => (
                <section key={u.unit_id} className="space-y-2">
                  {u.title_context && (
                    <h2
                      className="text-[12px] font-semibold uppercase tracking-wide"
                      style={{ color: 'var(--ink-muted)' }}
                    >
                      {u.title_context}
                    </h2>
                  )}
                  <div
                    className="font-serif-legal whitespace-pre-wrap text-[17px] leading-[1.74]"
                    style={{ color: 'var(--ink)' }}
                  >
                    {u.display_text}
                  </div>
                </section>
              ))
            ) : (
              <EmptyState
                icon={BookOpen}
                title="Aucune unité textuelle"
                description="Ce document ne contient pas de texte normalisé exploitable."
              />
            )}
          </article>
        )}

        {tab === 'diff' && (
          <div className="mx-auto max-w-4xl space-y-5">
            {diffQuery.isLoading ? (
              <SearchSkeleton rows={3} />
            ) : diffQuery.error ? (
              <ErrorBanner message={(diffQuery.error as Error).message} />
            ) : (
              <>
                <div className="space-y-2">
                  <h3 className="text-[13px] font-semibold">Chronologie des versions</h3>
                  <div className="overflow-x-auto rounded-[var(--radius-md)] border" style={{ borderColor: 'var(--line)' }}>
                    <table className="w-full text-left text-[12.5px]">
                      <thead style={{ backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-muted)' }}>
                        <tr>
                          <th className="px-3 py-2 font-medium">Version</th>
                          <th className="px-3 py-2 font-medium">Statut</th>
                          <th className="px-3 py-2 font-medium">En vigueur du</th>
                          <th className="px-3 py-2 font-medium">Au</th>
                          <th className="px-3 py-2 font-medium">Empreinte</th>
                        </tr>
                      </thead>
                      <tbody>
                        {core?.versions.map((v) => (
                          <tr key={v.version_id} className="border-t" style={{ borderColor: 'var(--line-subtle)' }}>
                            <td className="px-3 py-2 font-mono-id">{v.version_key}</td>
                            <td className="px-3 py-2">{v.status}</td>
                            <td className="px-3 py-2 font-mono-id">{formatDateFr(v.valid_from)}</td>
                            <td className="px-3 py-2 font-mono-id">{formatDateFr(v.valid_to)}</td>
                            <td className="px-3 py-2 font-mono-id">{shortDigest(v.content_digest, 12)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </div>

                {Array.isArray(diffQuery.data?.diff?.lines) && diffQuery.data.diff.lines.length > 0 ? (
                  <div className="overflow-hidden rounded-[var(--radius-md)] border" style={{ borderColor: 'var(--line)' }}>
                    <div
                      className="flex items-center justify-between border-b px-3 py-2 text-[12px]"
                      style={{ backgroundColor: 'var(--surface-subtle)', borderColor: 'var(--line)' }}
                    >
                      <span className="font-medium">Comparaison déterministe LCS</span>
                      <span className="font-mono-id" style={{ color: 'var(--ink-muted)' }}>
                        +{diffQuery.data.diff.stats?.inserted_lines ?? 0} / −{diffQuery.data.diff.stats?.deleted_lines ?? 0}
                      </span>
                    </div>
                    <pre className="scroll-pane max-h-[55vh] overflow-auto p-3 font-mono-id text-[12px] leading-relaxed">
                      {diffQuery.data.diff.lines.map((ln, idx) => (
                        <div
                          key={idx}
                          className="rounded px-2 py-0.5 whitespace-pre-wrap"
                          style={{
                            backgroundColor:
                              ln.tag === 'insert'
                                ? 'var(--ok-soft)'
                                : ln.tag === 'delete'
                                  ? 'var(--danger-soft)'
                                  : 'transparent',
                            color:
                              ln.tag === 'insert'
                                ? 'var(--ok)'
                                : ln.tag === 'delete'
                                  ? 'var(--danger)'
                                  : 'var(--ink-secondary)',
                          }}
                        >
                          {ln.tag === 'insert' ? '+ ' : ln.tag === 'delete' ? '− ' : '  '}
                          {ln.text}
                        </div>
                      ))}
                    </pre>
                  </div>
                ) : (
                  <p className="text-[13px]" style={{ color: 'var(--ink-muted)' }}>
                    Une seule version disponible ou aucune différence textuelle entre les deux dernières versions.
                  </p>
                )}
              </>
            )}
          </div>
        )}

        {tab === 'backlinks' && (
          <div className="mx-auto max-w-4xl space-y-3">
            {backlinksQuery.isLoading ? (
              <SearchSkeleton rows={4} />
            ) : backlinksQuery.error ? (
              <ErrorBanner message={(backlinksQuery.error as Error).message} />
            ) : backlinks.length === 0 ? (
              <EmptyState
                icon={Link2}
                title="Aucune citation entrante indexée"
                description="Aucun texte officiel de la base ne référence directement cet identifiant à la date sélectionnée."
              />
            ) : (
              <div className="divide-y rounded-[var(--radius-md)] border" style={{ borderColor: 'var(--line)' }}>
                {backlinks.map((b, i) => {
                  const sid = String(b.source_source_id ?? b.source_entity_id ?? '');
                  const corp = String(b.source_corpus ?? (sid.startsWith('BOI-') ? 'bofip' : sid.startsWith('CETAT') ? 'jade' : 'legi'));
                  return (
                    <button
                      key={`${sid}-${i}`}
                      type="button"
                      onClick={() => navigate(`/doc/${corp}/${encodeURIComponent(sid)}`)}
                      className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left transition-colors cursor-pointer"
                      style={{ borderColor: 'var(--line-subtle)' }}
                      onMouseEnter={(e) => (e.currentTarget.style.backgroundColor = 'var(--surface-subtle)')}
                      onMouseLeave={(e) => (e.currentTarget.style.backgroundColor = 'transparent')}
                    >
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <CorpusBadge corpus={corp} compact />
                          <span className="truncate text-[13px] font-medium">
                            {String(b.source_title || sid)}
                          </span>
                        </div>
                        <div className="mt-1 flex gap-3 text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                          <span className="font-mono-id">{sid}</span>
                          {Boolean(b.relation_kind) && <span>{String(b.relation_kind)}</span>}
                          {Boolean(b.evidence_kind) && <span>{String(b.evidence_kind)}</span>}
                        </div>
                      </div>
                      <DateLabel label="En vigueur du" date={(b.valid_from as string) ?? null} />
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {tab === 'notes' && isReviewer && (
          <div className="mx-auto max-w-2xl space-y-4">
            <div
              className="rounded-[var(--radius-md)] border px-3.5 py-2 text-[12px]"
              style={{ borderColor: 'var(--warn)', backgroundColor: 'var(--warn-soft)', color: 'var(--warn)' }}
            >
              Notes privées du cabinet : strictement isolées en base locale, jamais indexées dans le corpus public ni envoyées à un service externe.
            </div>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (noteBody.trim()) addNote.mutate();
              }}
              className="space-y-2"
            >
              <textarea
                value={noteBody}
                onChange={(e) => setNoteBody(e.target.value)}
                rows={4}
                placeholder="Ajouter une annotation interne liée à cet article…"
                className="w-full rounded-[var(--radius-md)] border p-3 text-[13px] outline-none"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              />
              <Button type="submit" variant="primary" disabled={!noteBody.trim() || addNote.isPending}>
                Enregistrer la note
              </Button>
            </form>
            <div className="space-y-2">
              {(notesQuery.data?.notes ?? []).map((n) => (
                <div
                  key={n.note_id}
                  className="rounded-[var(--radius-md)] border p-3"
                  style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                >
                  <div className="flex items-center justify-between text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                    <span>
                      {n.author} · {formatDateFr(n.created_at)}
                    </span>
                    <button
                      type="button"
                      onClick={() => delNote.mutate(n.note_id)}
                      className="rounded p-1 hover:opacity-75 cursor-pointer"
                      aria-label="Supprimer la note"
                      style={{ color: 'var(--danger)' }}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                  <p className="mt-1.5 whitespace-pre-wrap text-[13px]">{n.body}</p>
                </div>
              ))}
            </div>
          </div>
        )}

        {tab === 'provenance' && (
          <div className="mx-auto max-w-3xl space-y-3">
            <dl
              className="grid grid-cols-1 gap-x-6 gap-y-3 rounded-[var(--radius-md)] border p-4 text-[13px] sm:grid-cols-2"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            >
              <div>
                <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                  Identifiant source
                </dt>
                <dd className="mt-0.5 font-mono-id">{sourceId}</dd>
              </div>
              <div>
                <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                  Corpus
                </dt>
                <dd className="mt-0.5">{corpus}</dd>
              </div>
              {isExt ? (
                <>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      Licence
                    </dt>
                    <dd className="mt-0.5">{ext?.license_id}</dd>
                  </div>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      SHA-256 contenu
                    </dt>
                    <dd className="mt-0.5 break-all font-mono-id text-[12px]">{ext?.content_digest}</dd>
                  </div>
                </>
              ) : (
                <>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      Artefact source
                    </dt>
                    <dd className="mt-0.5 break-all font-mono-id text-[12px]">{core?.source?.artifact_id ?? '—'}</dd>
                  </div>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      Licence
                    </dt>
                    <dd className="mt-0.5">{core?.source?.license_id ?? 'Open Licence 2.0'}</dd>
                  </div>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      Taille & collecte
                    </dt>
                    <dd className="mt-0.5 font-mono-id text-[12px]">
                      {formatBytes(core?.source?.byte_length)} · {formatDateFr(core?.source?.retrieved_at)}
                    </dd>
                  </div>
                  <div>
                    <dt className="text-[11.5px] uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
                      SHA-256 artefact
                    </dt>
                    <dd className="mt-0.5 break-all font-mono-id text-[12px]">{core?.source?.sha256 ?? '—'}</dd>
                  </div>
                </>
              )}
            </dl>
          </div>
        )}
      </div>
    </div>
  );
}
