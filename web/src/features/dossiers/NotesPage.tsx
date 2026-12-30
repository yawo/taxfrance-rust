import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Lock, StickyNote, Trash2 } from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { Button, Card, CopyIdButton, EmptyState, ErrorBanner, SearchSkeleton } from '../../components/ui';
import { formatDateFr } from '../../lib/format';

export function NotesPage() {
  const { isReviewer } = useAuth();
  const qc = useQueryClient();

  const { data, isLoading, error } = useQuery({
    queryKey: ['notes-all'],
    queryFn: ({ signal }) => api.notes(signal),
    enabled: isReviewer,
  });

  const del = useMutation({
    mutationFn: (id: string) => api.deleteNote(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ['notes-all'] }),
  });

  if (!isReviewer) {
    return (
      <EmptyState
        icon={Lock}
        title="Accès réservé aux Réviseurs et Admins"
        description="Les notes privées du cabinet ne sont pas accessibles en lecture seule."
      />
    );
  }

  return (
    <div className="scroll-pane h-full overflow-y-auto p-6">
      <div className="mx-auto max-w-4xl space-y-4">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Notes privées du cabinet</h1>
          <p className="text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Annotations internes attachées à vos articles, strictement isolées du corpus public.
          </p>
        </div>
        {isLoading ? (
          <SearchSkeleton rows={4} />
        ) : error ? (
          <ErrorBanner message={(error as Error).message} />
        ) : (data?.notes ?? []).length === 0 ? (
          <EmptyState
            icon={StickyNote}
            title="Aucune note enregistrée"
            description="Ouvrez un article dans le lecteur, puis utilisez l’onglet « Notes privées »."
          />
        ) : (
          <div className="space-y-2.5">
            {data!.notes.map((n) => (
              <Card key={n.note_id} className="p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <CopyIdButton value={n.entity_id} />
                    <span className="text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                      {n.author} · Modifié le {formatDateFr(n.updated_at)}
                    </span>
                  </div>
                  <Button size="sm" variant="ghost" onClick={() => del.mutate(n.note_id)}>
                    <Trash2 className="h-3.5 w-3.5" style={{ color: 'var(--danger)' }} />
                  </Button>
                </div>
                <p className="mt-2 whitespace-pre-wrap text-[13.5px]">{n.body}</p>
              </Card>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
