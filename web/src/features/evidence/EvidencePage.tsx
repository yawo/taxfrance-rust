import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useMutation } from '@tanstack/react-query';
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  ExternalLink,
  Printer,
  Scale,
  ShieldCheck,
} from 'lucide-react';
import { api } from '../../api/client';
import type { ChatResponse } from '../../api/types';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  ApplicabilityBadge,
  Button,
  Card,
  CopyIdButton,
  CorpusBadge,
  DateLabel,
  ErrorBanner,
  StatusPill,
} from '../../components/ui';
import { shortDigest } from '../../lib/format';

export function EvidencePage() {
  const { factsDate, setFactsDate, notify } = useWorkspace();
  const navigate = useNavigate();
  const [question, setQuestion] = useState('');
  const [result, setResult] = useState<ChatResponse | null>(null);

  const run = useMutation({
    mutationFn: () =>
      api.chat({ query: question.trim(), facts_date: factsDate || null, limit: 10 }),
    onSuccess: (data) => setResult(data),
    onError: (e: Error) => notify(e.message, 'danger'),
  });

  const exportPack = async (format: 'markdown' | 'html') => {
    if (!result) return;
    try {
      const payload = await api.exportEvidence({
        title: question.trim(),
        query: question.trim(),
        facts_date: factsDate || null,
        format,
        evidence: result.evidence.map((e) => ({
          corpus: e.document.corpus,
          source_id: e.document.source_id,
          title: e.document.title || e.document.source_id,
          quote: e.citation.quote,
          valid_from: e.version.valid_from,
          valid_to: e.version.valid_to,
          publication_date: e.version.publication_date,
          start_byte: e.citation.start_byte,
          end_byte: e.citation.end_byte,
          official_url: e.document.canonical_uri,
        })),
      });
      const blob = new Blob([typeof payload === 'string' ? payload : JSON.stringify(payload, null, 2)], {
        type: format === 'html' ? 'text/html;charset=utf-8' : 'text/markdown;charset=utf-8',
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = format === 'html' ? 'note-recherche-fiscale.html' : 'note-recherche-fiscale.md';
      a.click();
      URL.revokeObjectURL(url);
      notify(`Export ${format.toUpperCase()} généré`);
    } catch (e) {
      notify((e as Error).message, 'danger');
    }
  };

  return (
    <div className="scroll-pane h-full overflow-y-auto">
      <div className="mx-auto max-w-5xl space-y-5 p-5 md:p-8">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Synthèse de preuves</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Constitue un faisceau de sources officielles vérifiées et contrôle la complétude juridique avant toute conclusion.
          </p>
        </div>

        <div
          className="flex items-start gap-2.5 rounded-[var(--radius-md)] border px-3.5 py-2.5 text-[12.5px]"
          style={{ borderColor: 'var(--accent)', backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
        >
          <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0" />
          <span>
            Mode local déterministe : <strong>aucun LLM distant</strong> ne rédige de réponse. L’historique des questions n’est pas conservé par défaut.
          </span>
        </div>

        <Card className="p-4">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (!factsDate) {
                notify('Sélectionnez une date des faits avant de constituer le dossier.', 'warn');
                return;
              }
              if (question.trim()) run.mutate();
            }}
            className="space-y-3"
          >
            <textarea
              value={question}
              onChange={(e) => setQuestion(e.target.value)}
              rows={3}
              placeholder="Formulez votre question fiscale (ex. : conditions du taux réduit IS de 15 % pour une PME holding et doctrine BOFiP applicable)…"
              className="w-full rounded-[var(--radius-sm)] border p-3 text-[14px] outline-none"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
            />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <label className="inline-flex items-center gap-2 text-[12.5px]" style={{ color: 'var(--ink-secondary)' }}>
                <span>Date des faits :</span>
                <input
                  type="date"
                  value={factsDate}
                  onChange={(e) => setFactsDate(e.target.value)}
                  className="rounded border bg-transparent px-2 py-1 font-mono-id text-[12.5px]"
                  style={{ borderColor: factsDate ? 'var(--accent)' : 'var(--warn)' }}
                />
                {!factsDate && (
                  <button
                    type="button"
                    onClick={() => setFactsDate(new Date().toISOString().slice(0, 10))}
                    className="rounded px-1.5 py-0.5 text-[11.5px] font-medium underline cursor-pointer"
                    style={{ color: 'var(--warn)' }}
                  >
                    Obligatoire — définir aujourd’hui
                  </button>
                )}
              </label>
              <Button type="submit" variant="primary" disabled={!question.trim() || !factsDate || run.isPending}>
                <Scale className="h-3.5 w-3.5" />
                {run.isPending ? 'Collecte des preuves…' : 'Constituer le dossier'}
              </Button>
            </div>
          </form>
        </Card>

        {run.error && <ErrorBanner message={(run.error as Error).message} />}

        {result && (
          <div className="space-y-4 fade-up">
            {/* Sufficiency Checklist */}
            <Card className="p-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  {result.sufficiency.sufficient ? (
                    <CheckCircle2 className="h-5 w-5" style={{ color: 'var(--ok)' }} />
                  ) : (
                    <AlertTriangle className="h-5 w-5" style={{ color: 'var(--warn)' }} />
                  )}
                  <div>
                    <div className="text-[14px] font-semibold">
                      {result.sufficiency.sufficient
                        ? 'Preuves suffisantes pour revue juridique'
                        : 'Complétude partielle — prudence requise'}
                    </div>
                    <div className="text-[12px]" style={{ color: 'var(--ink-muted)' }}>
                      {result.evidence.length} extrait(s) officiel(s) · Empreinte corpus{' '}
                      <span className="font-mono-id">
                        {shortDigest(result.answer.corpus_fingerprint, 12)}
                      </span>
                    </div>
                  </div>
                </div>
                <div className="flex flex-wrap gap-2">
                  <Button size="sm" variant="secondary" onClick={() => exportPack('markdown')}>
                    <Download className="h-3.5 w-3.5" />
                    Markdown
                  </Button>
                  <Button size="sm" variant="secondary" onClick={() => exportPack('html')}>
                    <Printer className="h-3.5 w-3.5" />
                    Note HTML A4
                  </Button>
                </div>
              </div>

              {(result.answer.uncertainties?.length ?? 0) > 0 && (
                <ul className="mt-3 space-y-1 border-t pt-3 text-[12.5px]" style={{ borderColor: 'var(--line-subtle)', color: 'var(--warn)' }}>
                  {result.answer.uncertainties!.map((u, i) => (
                    <li key={i}>• {u}</li>
                  ))}
                </ul>
              )}
              {result.sufficiency.missing_facts.length > 0 && (
                <div className="mt-2 flex flex-wrap gap-1.5">
                  {result.sufficiency.missing_facts.map((m) => (
                    <StatusPill key={m} label={`Manquant : ${m}`} tone="warn" />
                  ))}
                </div>
              )}
            </Card>

            {/* Evidence Cards */}
            <div className="space-y-3">
              {result.evidence.map((hit, idx) => (
                <Card key={hit.chunk.chunk_id} className="p-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className="inline-flex h-5 w-5 items-center justify-center rounded-full font-mono-id text-[11px] font-semibold"
                        style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
                      >
                        {idx + 1}
                      </span>
                      <CorpusBadge corpus={hit.document.corpus} compact />
                      <ApplicabilityBadge applicability={hit.applicability} factsDate={factsDate} />
                      <CopyIdButton value={hit.document.source_id} />
                    </div>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() =>
                        navigate(`/doc/${hit.document.corpus}/${encodeURIComponent(hit.document.source_id)}`)
                      }
                    >
                      Ouvrir
                      <ExternalLink className="h-3 w-3" />
                    </Button>
                  </div>
                  <h3 className="mt-2 text-[14px] font-semibold">{hit.document.title || hit.document.source_id}</h3>
                  <blockquote
                    className="mt-2 rounded-[var(--radius-sm)] border px-3.5 py-2.5 font-serif-legal text-[15px] leading-relaxed"
                    style={{
                      borderColor: 'var(--line-subtle)',
                      backgroundColor: 'var(--surface-subtle)',
                      color: 'var(--ink-secondary)',
                    }}
                  >
                    «&nbsp;{hit.citation.quote}&nbsp;»
                  </blockquote>
                  <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
                    <DateLabel label="En vigueur du" date={hit.version.valid_from} />
                    <DateLabel label="Publié le" date={hit.version.publication_date} />
                    <span className="font-mono-id">
                      octets [{hit.citation.start_byte}, {hit.citation.end_byte})
                    </span>
                  </div>
                </Card>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
