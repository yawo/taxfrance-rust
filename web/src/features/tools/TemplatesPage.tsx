import { useState } from 'react';
import { useMutation, useQuery } from '@tanstack/react-query';
import { Download, FileText } from 'lucide-react';
import { api } from '../../api/client';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, ErrorBanner } from '../../components/ui';

export function TemplatesPage() {
  const { factsDate, notify } = useWorkspace();
  const [selected, setSelected] = useState('');
  const [clientName, setClientName] = useState('');
  const [dossierRef, setDossierRef] = useState('');
  const [summary, setSummary] = useState('');
  const [preview, setPreview] = useState<string | null>(null);

  const listQuery = useQuery({
    queryKey: ['templates'],
    queryFn: ({ signal }) => api.templates(signal),
    staleTime: 10 * 60_000,
  });

  const activeId = selected || listQuery.data?.templates[0]?.id || '';

  const render = useMutation({
    mutationFn: (format: 'markdown' | 'html') =>
      api.renderTemplate(activeId, {
        client_name: clientName || undefined,
        dossier_ref: dossierRef || undefined,
        facts_date: factsDate || undefined,
        summary: summary || undefined,
        refs: [],
        format,
      }),
    onSuccess: (out, format) => {
      const text = typeof out === 'string' ? out : JSON.stringify(out, null, 2);
      setPreview(text);
      if (format === 'html') {
        const blob = new Blob([text], { type: 'text/html;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `${activeId}.html`;
        a.click();
        URL.revokeObjectURL(url);
        notify('Modèle HTML téléchargé');
      }
    },
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-4xl space-y-5">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Modèles procéduraux</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Génération déterministe de courriers et notes fiscales (zéro génération LLM).
          </p>
        </div>

        <Card className="p-4 space-y-3">
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="flex flex-col gap-1 text-[12.5px] sm:col-span-2">
              <span style={{ color: 'var(--ink-muted)' }}>Modèle</span>
              <select
                value={activeId}
                onChange={(e) => setSelected(e.target.value)}
                className="rounded border px-2.5 py-1.5 text-[13px]"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              >
                {(listQuery.data?.templates ?? []).map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.title}
                  </option>
                ))}
              </select>
            </label>
            <label className="flex flex-col gap-1 text-[12.5px]">
              <span style={{ color: 'var(--ink-muted)' }}>Client</span>
              <input
                value={clientName}
                onChange={(e) => setClientName(e.target.value)}
                placeholder="Société / contribuable"
                className="rounded border px-2.5 py-1.5 text-[13px]"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              />
            </label>
            <label className="flex flex-col gap-1 text-[12.5px]">
              <span style={{ color: 'var(--ink-muted)' }}>Référence dossier</span>
              <input
                value={dossierRef}
                onChange={(e) => setDossierRef(e.target.value)}
                placeholder="EX-2026-01"
                className="rounded border px-2.5 py-1.5 font-mono-id text-[13px]"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              />
            </label>
            <label className="flex flex-col gap-1 text-[12.5px] sm:col-span-2">
              <span style={{ color: 'var(--ink-muted)' }}>Exposé succinct des faits</span>
              <textarea
                value={summary}
                onChange={(e) => setSummary(e.target.value)}
                rows={4}
                className="rounded border p-2.5 text-[13px]"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              />
            </label>
          </div>
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="secondary" disabled={!activeId || render.isPending} onClick={() => render.mutate('markdown')}>
              <FileText className="h-3.5 w-3.5" />
              Aperçu Markdown
            </Button>
            <Button variant="primary" disabled={!activeId || render.isPending} onClick={() => render.mutate('html')}>
              <Download className="h-3.5 w-3.5" />
              Télécharger HTML A4
            </Button>
          </div>
        </Card>

        {render.error && <ErrorBanner message={(render.error as Error).message} />}

        {preview && (
          <Card className="p-4">
            <pre
              className="scroll-pane max-h-[55vh] overflow-auto whitespace-pre-wrap rounded p-3 font-mono-id text-[12px]"
              style={{ backgroundColor: 'var(--bg)', color: 'var(--ink-secondary)' }}
            >
              {preview}
            </pre>
          </Card>
        )}
      </div>
    </div>
  );
}
