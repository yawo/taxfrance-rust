import { useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { ShieldCheck } from 'lucide-react';
import { api } from '../../api/client';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, ErrorBanner } from '../../components/ui';

function parseRefs(raw: string): Array<{ corpus: string; source_id: string }> {
  return raw
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)
    .map((line) => {
      if (line.includes(':')) {
        const [c, ...rest] = line.split(':');
        return { corpus: c.trim().toLowerCase(), source_id: rest.join(':').trim() };
      }
      const up = line.toUpperCase();
      if (up.startsWith('BOI-')) return { corpus: 'bofip', source_id: line };
      if (up.startsWith('CETAT') || up.startsWith('CETA')) return { corpus: 'jade', source_id: line };
      return { corpus: 'legi', source_id: line };
    });
}

export function OpposabilityPage() {
  const { factsDate, setFactsDate } = useWorkspace();
  const [rawRefs, setRawRefs] = useState('legi:LEGIARTI000006304057\nbofip:BOI-IR-LIQ-20-10');
  const [result, setResult] = useState<Record<string, unknown> | null>(null);

  const run = useMutation({
    mutationFn: () =>
      api.auditOpposability({ refs: parseRefs(rawRefs), facts_date: factsDate || null }),
    onSuccess: (d) => setResult(d),
  });

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-4xl space-y-5">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Opposabilité L. 80 A / L. 80 B</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Vérifiez si vos références doctrinales (BOFiP, réponses ministérielles publiées au JO) bénéficient de la garantie contre les changements de doctrine.
          </p>
        </div>

        <Card className="p-4 space-y-3">
          <label className="block text-[12px] font-semibold uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
            Références (une par ligne : corpus:source_id)
          </label>
          <textarea
            value={rawRefs}
            onChange={(e) => setRawRefs(e.target.value)}
            rows={6}
            className="w-full rounded-[var(--radius-sm)] border p-3 font-mono-id text-[13px] outline-none"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label className="inline-flex items-center gap-2 text-[12.5px]">
              <span style={{ color: 'var(--ink-muted)' }}>Date des faits :</span>
              <input
                type="date"
                value={factsDate}
                onChange={(e) => setFactsDate(e.target.value)}
                className="rounded border bg-transparent px-2 py-1 font-mono-id text-[12px]"
                style={{ borderColor: 'var(--line)' }}
              />
            </label>
            <Button variant="primary" disabled={!rawRefs.trim() || run.isPending} onClick={() => run.mutate()}>
              <ShieldCheck className="h-3.5 w-3.5" />
              {run.isPending ? 'Analyse…' : 'Vérifier l’opposabilité'}
            </Button>
          </div>
        </Card>

        {run.error && <ErrorBanner message={(run.error as Error).message} />}

        {result && (
          <Card className="p-4">
            <h2 className="mb-2 text-[13px] font-semibold">Rapport d’opposabilité</h2>
            <pre
              className="scroll-pane max-h-[55vh] overflow-auto rounded-[var(--radius-sm)] p-3 font-mono-id text-[12px]"
              style={{ backgroundColor: 'var(--bg)', color: 'var(--ink-secondary)' }}
            >
              {JSON.stringify(result, null, 2)}
            </pre>
          </Card>
        )}
      </div>
    </div>
  );
}
