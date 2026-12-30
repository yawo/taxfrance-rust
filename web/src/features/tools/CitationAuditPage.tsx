import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useMutation } from '@tanstack/react-query';
import { ExternalLink, FileCheck2 } from 'lucide-react';
import { api } from '../../api/client';
import type { CitationAuditReport } from '../../api/types';
import { useWorkspace } from '../../app/WorkspaceContext';
import { Button, Card, CopyIdButton, CorpusBadge, DateLabel, ErrorBanner, StatusPill } from '../../components/ui';
import { safeOfficialUrl } from '../../lib/sanitize';

const SAMPLE =
  "En vertu de l'article 197 du CGI et de l'article 219 I-b du CGI, la doctrine administrative (BOI-IR-LIQ-20-10) s'applique sous réserve de la garantie de l'article L. 80 A du LPF.";

function toneForStatus(status: string): 'ok' | 'danger' | 'warn' | 'neutral' {
  if (status === 'active') return 'ok';
  if (status === 'abrogated' || status === 'superseded' || status === 'unresolved') return 'danger';
  if (status === 'ambiguous' || status === 'future') return 'warn';
  return 'neutral';
}

export function CitationAuditPage() {
  const { factsDate, setFactsDate } = useWorkspace();
  const navigate = useNavigate();
  const [text, setText] = useState(SAMPLE);
  const [report, setReport] = useState<CitationAuditReport | null>(null);

  const run = useMutation({
    mutationFn: () => api.auditCitations({ text, facts_date: factsDate || null }),
    onSuccess: (d) => setReport(d),
  });

  return (
    <div className="scroll-pane h-full overflow-y-auto p-5 md:p-8">
      <div className="mx-auto max-w-6xl space-y-5">
        <div>
          <h1 className="font-serif-legal text-[28px] font-semibold">Audit de citations</h1>
          <p className="mt-1 text-[13.5px]" style={{ color: 'var(--ink-muted)' }}>
            Collez un projet de note, mémoire ou courrier fiscal : chaque référence CGI / LPF / BOFiP / CE est vérifiée à la date des faits.
          </p>
        </div>

        <div className="grid gap-5 lg:grid-cols-2">
          <Card className="p-4 space-y-3">
            <label className="block text-[12px] font-semibold uppercase tracking-wide" style={{ color: 'var(--ink-muted)' }}>
              Texte à auditer
            </label>
            <textarea
              value={text}
              onChange={(e) => setText(e.target.value)}
              rows={12}
              className="w-full rounded-[var(--radius-sm)] border p-3 font-serif-legal text-[15px] leading-relaxed outline-none"
              style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
              placeholder="Collez votre brouillon ici…"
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
              <Button variant="primary" disabled={!text.trim() || run.isPending} onClick={() => run.mutate()}>
                <FileCheck2 className="h-3.5 w-3.5" />
                {run.isPending ? 'Audit en cours…' : 'Auditer les citations'}
              </Button>
            </div>
          </Card>

          <div className="space-y-3">
            {run.error && <ErrorBanner message={(run.error as Error).message} />}
            {!report ? (
              <Card className="p-8 text-center text-[13px]">
                <p style={{ color: 'var(--ink-muted)' }}>
                  Lancez l’audit pour obtenir la liste des citations détectées, leur statut de vigueur et les liens directs vers les sources officielles.
                </p>
              </Card>
            ) : (
              <>
                <Card className="flex flex-wrap items-center gap-2 p-3 text-[12px]">
                  <span className="font-semibold">{report.items.length} citation(s) détectée(s)</span>
                  {Object.entries(report.summary ?? {}).map(([k, v]) => (
                    <StatusPill key={k} label={`${k}: ${v}`} tone={toneForStatus(k)} />
                  ))}
                </Card>
                <div className="scroll-pane max-h-[540px] space-y-2.5 overflow-y-auto pr-1">
                  {report.items.map((it, idx) => {
                    const extUrl = safeOfficialUrl(it.official_url);
                    return (
                      <Card key={idx} className="p-3.5 space-y-1.5">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <StatusPill label={it.status} tone={toneForStatus(it.status)} />
                            <span className="font-medium text-[13px]">{it.raw_surface}</span>
                          </div>
                          {it.corpus && it.source_id && (
                            <Button
                              size="sm"
                              variant="ghost"
                              onClick={() => navigate(`/doc/${it.corpus}/${encodeURIComponent(it.source_id!)}`)}
                            >
                              Ouvrir
                            </Button>
                          )}
                        </div>
                        <div className="flex flex-wrap items-center gap-2 text-[12px]">
                          {it.corpus && <CorpusBadge corpus={it.corpus} compact />}
                          {it.source_id && <CopyIdButton value={it.source_id} />}
                          <DateLabel label="En vigueur du" date={it.valid_from} />
                          <DateLabel label="Jusqu’au" date={it.valid_to} />
                          {extUrl && (
                            <a href={extUrl} target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-1 underline" style={{ color: 'var(--accent)' }}>
                              Source <ExternalLink className="h-3 w-3" />
                            </a>
                          )}
                        </div>
                        {it.warnings?.map((w, wi) => (
                          <p key={wi} className="text-[12px]" style={{ color: 'var(--warn)' }}>
                            • {w}
                          </p>
                        ))}
                      </Card>
                    );
                  })}
                </div>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
