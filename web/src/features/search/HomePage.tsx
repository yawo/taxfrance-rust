import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useQuery } from '@tanstack/react-query';
import {
  ArrowRight,
  Calculator,
  CalendarDays,
  FileCheck2,
  FolderOpen,
  GitFork,
  Search,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import { api } from '../../api/client';
import { useWorkspace } from '../../app/WorkspaceContext';
import { useAuth } from '../../app/AuthContext';
import { Button, Card, CorpusBadge } from '../../components/ui';
import { formatInt } from '../../lib/format';

const SAMPLE_QUERIES = [
  'impôt sur les sociétés taux réduit PME',
  'opposabilité doctrine administrative BOFiP L. 80 A',
  'plus-values immobilières abattement durée détention',
  'droit de reprise administration fiscale prescription',
  'TVA déduction immobilisations',
  'contribution économique territoriale CVAE',
];

export function HomePage() {
  const navigate = useNavigate();
  const { factsDate, setFactsDate } = useWorkspace();
  const { isReviewer } = useAuth();
  const [q, setQ] = useState('');

  const { data: corpora } = useQuery({
    queryKey: ['corpora'],
    queryFn: ({ signal }) => api.corpora(signal),
    staleTime: 5 * 60_000,
  });

  const { data: extCorpora } = useQuery({
    queryKey: ['ext-corpora'],
    queryFn: ({ signal }) => api.extCorpora(signal),
    staleTime: 5 * 60_000,
  });

  const submit = (queryText?: string) => {
    const val = (queryText ?? q).trim();
    if (!val) return;
    const sp = new URLSearchParams({ q: val });
    if (factsDate) sp.set('date', factsDate);
    navigate(`/search?${sp.toString()}`);
  };

  const totalCore = corpora?.reduce((sum, c) => sum + c.documents, 0) ?? 110399;
  const totalChunks = corpora?.reduce((sum, c) => sum + c.chunks, 0) ?? 397258;
  const totalExt = extCorpora?.corpora.reduce((sum, c) => sum + c.documents, 0) ?? 1550;

  return (
    <div className="scroll-pane h-full overflow-y-auto">
      <div className="mx-auto max-w-5xl px-5 py-7 md:py-10">
        {/* Editorial Hero */}
        <div className="mx-auto max-w-3xl text-center">
          <div
            className="mb-4 inline-flex items-center gap-2 rounded-full border px-3 py-1 text-[11.5px] font-medium"
            style={{
              borderColor: 'var(--line)',
              backgroundColor: 'var(--surface)',
              color: 'var(--ink-secondary)',
            }}
          >
            <span className="h-1.5 w-1.5 rounded-full" style={{ backgroundColor: 'var(--ok)' }} />
            Sources officielles françaises · Open Licence 2.0 · Zéro génération LLM distante
          </div>
          <h1
            className="font-serif-legal text-[36px] leading-[1.12] font-semibold tracking-tight md:text-[46px]"
            style={{ color: 'var(--ink)' }}
          >
            Précision de la doctrine, clarté d’une édition juridique.
          </h1>
          <p className="mx-auto mt-3 max-w-2xl text-[15px]" style={{ color: 'var(--ink-muted)' }}>
            Recherche hybride, lecteur 360°, graphe d’autorités et audit d’opposabilité sur{' '}
            <span className="font-medium tabular-nums" style={{ color: 'var(--ink)' }}>
              {formatInt(totalCore + totalExt)}
            </span>{' '}
            textes fiscaux officiels — horodatés à la date de vos faits.
          </p>

          {/* Search Composer */}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              submit();
            }}
            className="mt-8 rounded-[var(--radius-lg)] border p-2 text-left"
            style={{
              backgroundColor: 'var(--surface)',
              borderColor: 'var(--line)',
              boxShadow: 'var(--shadow-md)',
            }}
          >
            <div className="flex items-center gap-2.5 px-2 py-1">
              <Search className="h-5 w-5 shrink-0" style={{ color: 'var(--accent)' }} />
              <input
                value={q}
                onChange={(e) => setQ(e.target.value)}
                placeholder="Ex. : taux réduit IS PME, art. 197 CGI, L. 80 A, exonération taxe foncière…"
                className="w-full bg-transparent text-[15px] outline-none placeholder:opacity-55"
                autoFocus
              />
              <Button type="submit" variant="primary" disabled={!q.trim()}>
                Rechercher
                <ArrowRight className="h-3.5 w-3.5" />
              </Button>
            </div>
            <div
              className="mt-1.5 flex flex-wrap items-center justify-between gap-2 border-t px-2 pt-2 text-[12px]"
              style={{ borderColor: 'var(--line-subtle)', color: 'var(--ink-muted)' }}
            >
              <label className="inline-flex items-center gap-1.5">
                <CalendarDays className="h-3.5 w-3.5" />
                <span>Date des faits :</span>
                <input
                  type="date"
                  value={factsDate}
                  onChange={(e) => setFactsDate(e.target.value)}
                  className="rounded border bg-transparent px-1.5 py-0.5 font-mono-id text-[12px] outline-none"
                  style={{ borderColor: 'var(--line)', color: 'var(--ink)' }}
                />
              </label>
              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  onClick={() => setFactsDate('2025-06-01')}
                  className="rounded px-1.5 py-0.5 hover:underline cursor-pointer"
                >
                  2025
                </button>
                <button
                  type="button"
                  onClick={() => setFactsDate('2026-06-01')}
                  className="rounded px-1.5 py-0.5 hover:underline cursor-pointer"
                >
                  2026
                </button>
                {factsDate && (
                  <button
                    type="button"
                    onClick={() => setFactsDate('')}
                    className="rounded px-1.5 py-0.5 underline cursor-pointer"
                  >
                    Toutes dates
                  </button>
                )}
              </div>
            </div>
          </form>

          {/* Sample Queries */}
          <div className="mt-4 flex flex-wrap justify-center gap-1.5">
            {SAMPLE_QUERIES.map((sq) => (
              <button
                key={sq}
                type="button"
                onClick={() => submit(sq)}
                className="rounded-full border px-2.5 py-1 text-[12px] transition-colors cursor-pointer"
                style={{
                  borderColor: 'var(--line)',
                  backgroundColor: 'var(--surface)',
                  color: 'var(--ink-secondary)',
                }}
                onMouseEnter={(e) => {
                  e.currentTarget.style.borderColor = 'var(--accent)';
                  e.currentTarget.style.color = 'var(--accent)';
                }}
                onMouseLeave={(e) => {
                  e.currentTarget.style.borderColor = 'var(--line)';
                  e.currentTarget.style.color = 'var(--ink-secondary)';
                }}
              >
                {sq}
              </button>
            ))}
          </div>
        </div>

        {/* Corpus Transparency Strip */}
        <div className="mt-8 grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
          {(corpora ?? [
            { corpus: 'legi', documents: 43011, chunks: 64629 },
            { corpus: 'bofip', documents: 6377, chunks: 30494 },
            { corpus: 'jade', documents: 61011, chunks: 302135 },
          ]).map((c) => (
            <Card key={c.corpus} className="p-3.5">
              <CorpusBadge corpus={c.corpus} compact ftsOnly={c.corpus === 'jade'} />
              <div className="mt-2 font-mono-id text-[20px] font-semibold" style={{ color: 'var(--ink)' }}>
                {formatInt(c.documents)}
              </div>
              <div className="text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                {formatInt(c.chunks)} extraits indexés
              </div>
            </Card>
          ))}
          {(extCorpora?.corpora ?? [
            { corpus: 'rep_min', documents: 1321, label: 'Réponses ministérielles' },
            { corpus: 'convention_fiscale', documents: 229, label: 'Conventions fiscales' },
          ])
            .filter((e) => e.documents > 0)
            .slice(0, 2)
            .map((e) => (
              <Card key={e.corpus} className="p-3.5">
                <CorpusBadge corpus={e.corpus} compact />
                <div className="mt-2 font-mono-id text-[20px] font-semibold" style={{ color: 'var(--ink)' }}>
                  {formatInt(e.documents)}
                </div>
                <div className="truncate text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                  {e.corpus === 'rep_min' ? 'JO · opposable L. 80 A' : 'Traités bilatéraux DGFiP'}
                </div>
              </Card>
            ))}
        </div>

        {/* Practitioner Shortcuts */}
        <div className="mt-6 grid gap-3 md:grid-cols-2 lg:grid-cols-3">
          {[
            {
              title: 'Synthèse de preuves',
              desc: 'Constitue un dossier de sources hiérarchisées avec contrôle de complétude et export A4.',
              icon: Sparkles,
              to: '/evidence',
            },
            {
              title: 'Graphe d’autorités',
              desc: 'Explore les renvois officiels et citations jurisprudentielles autour d’un article ou BOI.',
              icon: GitFork,
              to: '/graph',
            },
            {
              title: 'Audit de citations',
              desc: 'Collez un brouillon de note : détection automatique des textes abrogés, ambigus ou absents.',
              icon: FileCheck2,
              to: '/tools/audit',
            },
            {
              title: 'Opposabilité L. 80 A / B',
              desc: 'Vérifiez la portée opposable de vos références BOFiP et réponses ministérielles à date.',
              icon: ShieldCheck,
              to: '/tools/opposability',
            },
            {
              title: 'Calculateurs CGI 2025/2026',
              desc: 'IR, IS PME, franchise TVA, PFU vs barème, comparateur Micro/EURL/SASU et délais LPF.',
              icon: Calculator,
              to: '/tools/calculators',
            },
            ...(isReviewer
              ? [
                  {
                    title: 'Dossiers clients',
                    desc: 'Épinglez vos textes, notes et calculs avec empreinte SHA-256 et alerte de dérive.',
                    icon: FolderOpen,
                    to: '/dossiers',
                  },
                ]
              : []),
          ].map((tile) => {
            const Icon = tile.icon;
            return (
              <button
                key={tile.to}
                type="button"
                onClick={() => navigate(tile.to)}
                className="group rounded-[var(--radius-md)] border p-4 text-left transition-all cursor-pointer"
                style={{
                  backgroundColor: 'var(--surface)',
                  borderColor: 'var(--line)',
                  boxShadow: 'var(--shadow-sm)',
                }}
                onMouseEnter={(e) => (e.currentTarget.style.borderColor = 'var(--accent)')}
                onMouseLeave={(e) => (e.currentTarget.style.borderColor = 'var(--line)')}
              >
                <div className="flex items-center justify-between">
                  <div
                    className="flex h-8 w-8 items-center justify-center rounded-[var(--radius-sm)]"
                    style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
                  >
                    <Icon className="h-4 w-4" />
                  </div>
                  <ArrowRight
                    className="h-4 w-4 opacity-0 transition-opacity group-hover:opacity-100"
                    style={{ color: 'var(--accent)' }}
                  />
                </div>
                <div className="mt-3 text-[14px] font-semibold" style={{ color: 'var(--ink)' }}>
                  {tile.title}
                </div>
                <p className="mt-1 text-[12.5px] leading-relaxed" style={{ color: 'var(--ink-muted)' }}>
                  {tile.desc}
                </p>
              </button>
            );
          })}
        </div>

        <p className="mt-10 text-center text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
          {formatInt(totalChunks)} segments indexés · {formatInt(1239202)} liens de graphe · Runtime Rust local-first ·{' '}
          <span className="font-mono-id">schema v6</span>
        </p>
      </div>
    </div>
  );
}
