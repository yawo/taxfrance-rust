import { useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { Cpu, Lock, Search } from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { Button, Card, CopyIdButton, EmptyState, ErrorBanner, StatusPill } from '../../components/ui';

export function DecisionsPage() {
  const { isAdmin } = useAuth();
  const [inputId, setInputId] = useState('');
  const [lookupId, setLookupId] = useState('');

  const { data, isLoading, error } = useQuery({
    queryKey: ['decision', lookupId],
    queryFn: ({ signal }) => api.decision(lookupId, signal),
    enabled: isAdmin && lookupId.length > 0,
  });

  if (!isAdmin) {
    return (
      <EmptyState
        icon={Lock}
        title="Accès réservé aux Admins"
        description="L’inspecteur de décisions est réservé aux administrateurs."
      />
    );
  }

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-4xl space-y-5">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Décisions & Policy Engine</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Inspectez un enregistrement content-addressed (<span className="font-mono-id">dec-&lt;sha256&gt;</span>), ses seuils, sa calibration et son motif d’abstention.
          </p>
        </div>

        <div
          className="rounded-[var(--radius-md)] border px-3.5 py-2.5 text-[12.5px]"
          style={{ borderColor: 'var(--warn)', backgroundColor: 'var(--warn-soft)', color: 'var(--warn)' }}
        >
          L’évaluation silver (<span className="font-mono-id">n=99</span>, <span className="font-mono-id">agent_silver_eval</span>) n’est pas un référentiel signé par un avocat : l’auto-acceptation reste désactivée tant que <span className="font-mono-id">calibration_approved=false</span>.
        </div>

        <Card className="p-4">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (inputId.trim()) setLookupId(inputId.trim());
            }}
            className="flex gap-2"
          >
            <input
              value={inputId}
              onChange={(e) => setInputId(e.target.value)}
              placeholder="Identifiant decision_id (dec-...)"
              className="flex-1 rounded border px-3 py-1.5 font-mono-id text-[13px]"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <Button type="submit" variant="primary" disabled={!inputId.trim() || isLoading}>
              <Search className="h-3.5 w-3.5" />
              Inspecter
            </Button>
          </form>
        </Card>

        {error && <ErrorBanner message={(error as Error).message} />}

        {data ? (
          <Card className="p-4 space-y-3">
            <div className="flex flex-wrap items-center gap-2">
              <CopyIdButton value={data.decision_id} />
              <StatusPill label={data.outcome} tone={data.outcome === 'accepted' ? 'ok' : 'warn'} />
              {data.abstain_reason && <StatusPill label={data.abstain_reason} tone="neutral" />}
              <span className="font-mono-id text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                {data.backend_id} · {data.duration_ms} ms
              </span>
            </div>
            <pre
              className="overflow-auto rounded p-3 font-mono-id text-[12px]"
              style={{ backgroundColor: 'var(--bg)', color: 'var(--ink-secondary)' }}
            >
              {JSON.stringify(data, null, 2)}
            </pre>
          </Card>
        ) : (
          !lookupId && (
            <EmptyState
              icon={Cpu}
              title="Saisissez un identifiant de décision"
              description="Seules les entrées publiques scellées par PublicIngestDecisionRequest sont envoyées à gemini-decision-2."
            />
          )
        )}
      </div>
    </div>
  );
}
