import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Calculator, FolderPlus } from 'lucide-react';
import { api } from '../../api/client';
import { useAuth } from '../../app/AuthContext';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, ErrorBanner, StatusPill } from '../../components/ui';
import { formatEur } from '../../lib/format';

interface FieldSpec {
  key: string;
  label: string;
  type: 'number' | 'text' | 'date' | 'checkbox' | 'select';
  defaultValue: string | number | boolean;
  options?: Array<{ value: string; label: string }>;
}

const CALC_SCHEMAS: Record<string, FieldSpec[]> = {
  ir: [
    { key: 'net_taxable_income_eur', label: 'Revenu net imposable (€)', type: 'number', defaultValue: 55000 },
    { key: 'parts', label: 'Nombre de parts', type: 'number', defaultValue: 1 },
    { key: 'tax_year', label: 'Année d’imposition', type: 'number', defaultValue: 2026 },
  ],
  ir_complete: [
    { key: 'net_taxable_income_eur', label: 'Revenu net imposable (€)', type: 'number', defaultValue: 65000 },
    { key: 'parts', label: 'Parts', type: 'number', defaultValue: 2 },
    { key: 'couple', label: 'Déclaration commune (marié/PACS)', type: 'checkbox', defaultValue: true },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  is: [
    { key: 'fiscal_profit_eur', label: 'Bénéfice fiscal (€)', type: 'number', defaultValue: 80000 },
    { key: 'turnover_ht_eur', label: 'Chiffre d’affaires HT (€)', type: 'number', defaultValue: 450000 },
    { key: 'owned_75pct_by_individuals', label: 'Capital ≥ 75 % personnes physiques', type: 'checkbox', defaultValue: true },
    { key: 'capital_fully_paid', label: 'Capital entièrement libéré', type: 'checkbox', defaultValue: true },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  tva: [
    {
      key: 'activity',
      label: 'Activité',
      type: 'select',
      defaultValue: 'services_bic',
      options: [
        { value: 'vente_marchandises', label: 'Ventes / hébergement' },
        { value: 'services_bic', label: 'Prestations BIC' },
        { value: 'liberale_bnc', label: 'Profession libérale BNC' },
      ],
    },
    { key: 'turnover_n_minus_1_eur', label: 'CA N−1 (€)', type: 'number', defaultValue: 34000 },
    { key: 'turnover_n_eur', label: 'CA N (€)', type: 'number', defaultValue: 39000 },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  tva_acomptes: [
    { key: 'tva_due_n_minus_1_eur', label: 'TVA due N−1 (€)', type: 'number', defaultValue: 12000 },
  ],
  micro: [
    {
      key: 'activity',
      label: 'Activité',
      type: 'select',
      defaultValue: 'liberale_bnc',
      options: [
        { value: 'vente_marchandises', label: 'Ventes (71 %)' },
        { value: 'services_bic', label: 'Services BIC (50 %)' },
        { value: 'liberale_bnc', label: 'BNC (34 %)' },
      ],
    },
    { key: 'annual_turnover_eur', label: 'Recettes annuelles (€)', type: 'number', defaultValue: 65000 },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  pfu: [
    { key: 'gross_dividend_eur', label: 'Dividendes bruts (€)', type: 'number', defaultValue: 30000 },
    {
      key: 'marginal_ir_rate',
      label: 'TMI foyer',
      type: 'select',
      defaultValue: '0.30',
      options: [
        { value: '0.0', label: '0 %' },
        { value: '0.11', label: '11 %' },
        { value: '0.30', label: '30 %' },
        { value: '0.41', label: '41 %' },
        { value: '0.45', label: '45 %' },
      ],
    },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  structure: [
    { key: 'turnover_ht_eur', label: 'CA HT annuel (€)', type: 'number', defaultValue: 100000 },
    { key: 'deductible_expenses_eur', label: 'Charges déductibles (€)', type: 'number', defaultValue: 12000 },
    {
      key: 'activity',
      label: 'Activité',
      type: 'select',
      defaultValue: 'liberale_bnc',
      options: [
        { value: 'vente_marchandises', label: 'Ventes' },
        { value: 'services_bic', label: 'Services BIC' },
        { value: 'liberale_bnc', label: 'BNC' },
      ],
    },
    { key: 'taux_micro_social', label: 'Taux micro-social', type: 'number', defaultValue: 0.246 },
    { key: 'taux_cotisations_tns', label: 'Taux cotisations TNS', type: 'number', defaultValue: 0.45 },
    { key: 'taux_charges_patronales_sasu', label: 'Taux charges patronales SASU', type: 'number', defaultValue: 0.42 },
    { key: 'tax_year', label: 'Année', type: 'number', defaultValue: 2026 },
  ],
  reprise: [
    {
      key: 'tax_type',
      label: 'Impôt',
      type: 'select',
      defaultValue: 'is',
      options: [
        { value: 'ir', label: 'IR' },
        { value: 'is', label: 'IS' },
        { value: 'tva', label: 'TVA' },
        { value: 'cfe', label: 'CFE' },
        { value: 'ifi', label: 'IFI' },
      ],
    },
    { key: 'tax_year', label: 'Année d’imposition', type: 'number', defaultValue: 2024 },
    { key: 'activite_occulte', label: 'Activité occulte / avoirs étrangers (10 ans)', type: 'checkbox', defaultValue: false },
  ],
  reclamation: [
    { key: 'event_date', label: 'Date de mise en recouvrement / paiement', type: 'date', defaultValue: '2025-06-01' },
    { key: 'local_tax', label: 'Impôt local (CFE / TF — R.* 196-2)', type: 'checkbox', defaultValue: false },
    { key: 'request_sursis', label: 'Demande de sursis de paiement (L. 277)', type: 'checkbox', defaultValue: false },
  ],
  rectification: [
    { key: 'received_date', label: 'Date de réception de la proposition', type: 'date', defaultValue: '2026-01-15' },
    {
      key: 'procedure',
      label: 'Procédure',
      type: 'select',
      defaultValue: 'contradictoire',
      options: [
        { value: 'contradictoire', label: 'Contradictoire (L. 57)' },
        { value: 'office', label: 'Taxation d’office' },
      ],
    },
    { key: 'request_prorogation', label: 'Prorogation +30 jours', type: 'checkbox', defaultValue: true },
  ],
  penalties: [
    { key: 'principal_eur', label: 'Rappel en principal (€)', type: 'number', defaultValue: 15000 },
    { key: 'months_late', label: 'Mois de retard', type: 'number', defaultValue: 12 },
    { key: 'spontaneous_regularization', label: 'Régularisation spontanée (-50 % intérêts)', type: 'checkbox', defaultValue: false },
    {
      key: 'majoration',
      label: 'Majoration',
      type: 'select',
      defaultValue: 'manquement_delibere_40',
      options: [
        { value: 'none', label: 'Aucune' },
        { value: 'retard_10', label: 'Retard 10 % (1728)' },
        { value: 'non_depot_40', label: 'Non-dépôt 40 % (1728)' },
        { value: 'manquement_delibere_40', label: 'Manquement délibéré 40 % (1729)' },
        { value: 'manoeuvres_80', label: 'Manœuvres frauduleuses 80 % (1729)' },
      ],
    },
  ],
};

function initValues(kind: string): Record<string, string | number | boolean> {
  const out: Record<string, string | number | boolean> = {};
  for (const f of CALC_SCHEMAS[kind] ?? []) out[f.key] = f.defaultValue;
  return out;
}

export function CalculatorsPage() {
  const { isReviewer } = useAuth();
  const { activeDossier, notify } = useWorkspace();
  const qc = useQueryClient();
  const [active, setActive] = useState('ir');
  const [values, setValues] = useState<Record<string, string | number | boolean>>(() => initValues('ir'));
  const [result, setResult] = useState<Record<string, unknown> | null>(null);

  const listQuery = useQuery({
    queryKey: ['calculators'],
    queryFn: ({ signal }) => api.calculators(signal),
    staleTime: 10 * 60_000,
  });

  const run = useMutation({
    mutationFn: () => {
      const payload: Record<string, unknown> = {};
      for (const f of CALC_SCHEMAS[active] ?? []) {
        const v = values[f.key];
        if (f.type === 'number') payload[f.key] = Number(v);
        else if (f.key === 'marginal_ir_rate') payload[f.key] = Number(v);
        else payload[f.key] = v;
      }
      return api.runCalculator(active, payload);
    },
    onSuccess: (d) => setResult(d),
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const pinCalc = useMutation({
    mutationFn: () =>
      api.addDossierItem(activeDossier!.dossier_id, {
        item_kind: 'calculation',
        payload_json: { title: `Calcul ${active.toUpperCase()}`, inputs: values, result },
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ['dossier', activeDossier!.dossier_id] });
      notify(`Calcul épinglé à « ${activeDossier!.title} »`);
    },
  });

  const selectCalc = (id: string) => {
    setActive(id);
    setValues(initValues(id));
    setResult(null);
  };

  const fields = CALC_SCHEMAS[active] ?? [];
  const meta = listQuery.data?.calculators.find((c) => c.id === active);

  return (
    <div className="grid h-full min-h-0 grid-cols-1 overflow-hidden md:grid-cols-[270px_1fr]">
      <aside className="scroll-pane overflow-y-auto border-r p-3 space-y-1" style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}>
        <div className="mb-2 px-2 text-[11px] font-semibold uppercase tracking-wider" style={{ color: 'var(--ink-muted)' }}>
          Calculateurs CGI / LPF
        </div>
        {(listQuery.data?.calculators ?? []).map((c) => {
          const sel = c.id === active;
          return (
            <button
              key={c.id}
              type="button"
              onClick={() => selectCalc(c.id)}
              className="w-full rounded-[var(--radius-sm)] px-2.5 py-2 text-left transition-colors cursor-pointer"
              style={{
                backgroundColor: sel ? 'var(--accent-soft)' : 'transparent',
                color: sel ? 'var(--accent)' : 'var(--ink-secondary)',
              }}
            >
              <div className="text-[13px] font-medium leading-snug">{c.title}</div>
              <div className="font-mono-id text-[10.5px] opacity-75">{c.cgi_ref}</div>
            </button>
          );
        })}
      </aside>

      <div className="scroll-pane overflow-y-auto p-6" style={{ backgroundColor: 'var(--surface)' }}>
        <div className="mx-auto max-w-3xl space-y-5">
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <h1 className="font-serif-legal text-[26px] font-semibold">{meta?.title ?? active}</h1>
              {meta?.cgi_ref && <StatusPill label={meta.cgi_ref} tone="accent" />}
            </div>
            <p className="mt-1 text-[12.5px]" style={{ color: 'var(--ink-muted)' }}>
              Calcul déterministe versionné (barèmes 2025 / 2026) — vérifiez toujours l’application à votre cas d’espèce.
            </p>
          </div>

          <Card className="p-4">
            <form
              onSubmit={(e) => {
                e.preventDefault();
                run.mutate();
              }}
              className="grid gap-3 sm:grid-cols-2"
            >
              {fields.map((f) => (
                <label key={f.key} className={`flex flex-col gap-1 text-[12.5px] ${f.type === 'checkbox' ? 'flex-row items-center gap-2 sm:col-span-2' : ''}`}>
                  {f.type === 'checkbox' ? (
                    <>
                      <input
                        type="checkbox"
                        checked={Boolean(values[f.key])}
                        onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.checked }))}
                      />
                      <span>{f.label}</span>
                    </>
                  ) : f.type === 'select' ? (
                    <>
                      <span style={{ color: 'var(--ink-muted)' }}>{f.label}</span>
                      <select
                        value={String(values[f.key])}
                        onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.value }))}
                        className="rounded border px-2.5 py-1.5 text-[13px]"
                        style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                      >
                        {f.options?.map((o) => (
                          <option key={o.value} value={o.value}>{o.label}</option>
                        ))}
                      </select>
                    </>
                  ) : (
                    <>
                      <span style={{ color: 'var(--ink-muted)' }}>{f.label}</span>
                      <input
                        type={f.type}
                        step={f.type === 'number' ? 'any' : undefined}
                        value={String(values[f.key] ?? '')}
                        onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.value }))}
                        className="rounded border px-2.5 py-1.5 font-mono-id text-[13px]"
                        style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
                      />
                    </>
                  )}
                </label>
              ))}
              <div className="sm:col-span-2 flex justify-end pt-1">
                <Button type="submit" variant="primary" disabled={run.isPending}>
                  <Calculator className="h-3.5 w-3.5" />
                  Calculer
                </Button>
              </div>
            </form>
          </Card>

          {run.error && <ErrorBanner message={(run.error as Error).message} />}

          {result && (
            <Card className="p-4 space-y-3 fade-up">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h2 className="text-[14px] font-semibold">Résultat détaillé</h2>
                {isReviewer && activeDossier && (
                  <Button size="sm" variant="secondary" onClick={() => pinCalc.mutate()}>
                    <FolderPlus className="h-3.5 w-3.5" />
                    Épingler au dossier
                  </Button>
                )}
              </div>
              <div className="grid gap-2 sm:grid-cols-2">
                {Object.entries(result)
                  .filter(([, v]) => typeof v === 'number' || typeof v === 'boolean' || typeof v === 'string')
                  .map(([k, v]) => (
                    <div
                      key={k}
                      className="rounded-[var(--radius-sm)] border px-3 py-2"
                      style={{ borderColor: 'var(--line-subtle)', backgroundColor: 'var(--bg)' }}
                    >
                      <div className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>{k}</div>
                      <div className="mt-0.5 font-mono-id text-[14px] font-semibold">
                        {typeof v === 'number' && k.includes('_eur')
                          ? formatEur(v)
                          : typeof v === 'boolean'
                            ? v ? 'Oui' : 'Non'
                            : String(v)}
                      </div>
                    </div>
                  ))}
              </div>
              <details className="text-[12px]">
                <summary className="cursor-pointer font-medium" style={{ color: 'var(--ink-muted)' }}>
                  Voir le détail JSON complet (tranches & référence légale)
                </summary>
                <pre
                  className="mt-2 overflow-auto rounded p-3 font-mono-id text-[11.5px]"
                  style={{ backgroundColor: 'var(--bg)' }}
                >
                  {JSON.stringify(result, null, 2)}
                </pre>
              </details>
            </Card>
          )}
        </div>
      </div>
    </div>
  );
}
