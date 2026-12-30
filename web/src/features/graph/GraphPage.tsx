import { useMemo, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { useQuery } from '@tanstack/react-query';
import { GitFork, LayoutGrid, Table2 } from 'lucide-react';
import { api } from '../../api/client';
import type { GraphEdge } from '../../api/types';
import { useWorkspace } from '../../app/WorkspaceContext';
import {
  Button,
  Card,
  CopyIdButton,
  CorpusBadge,
  EmptyState,
  ErrorBanner,
  SearchSkeleton,
  StatusPill,
} from '../../components/ui';

function guessCorpus(id: string): string {
  if (id.startsWith('BOI-')) return 'bofip';
  if (id.startsWith('CETAT') || id.startsWith('CETA')) return 'jade';
  return 'legi';
}

function nodeColor(corpus: string): string {
  if (corpus === 'bofip') return 'var(--bofip)';
  if (corpus === 'jade') return 'var(--jade)';
  return 'var(--legi)';
}

export function GraphPage() {
  const [sp, setSp] = useSearchParams();
  const navigate = useNavigate();
  const { factsDate } = useWorkspace();
  const [seedInput, setSeedInput] = useState(sp.get('seeds') ?? 'LEGIARTI000006304057');
  const [depth, setDepth] = useState(Number(sp.get('depth') ?? 1) || 1);
  const [evidenceFilter, setEvidenceFilter] = useState('');
  const [viewMode, setViewMode] = useState<'graph' | 'table'>('graph');
  const [selectedEdge, setSelectedEdge] = useState<GraphEdge | null>(null);

  const activeSeeds = (sp.get('seeds') ?? '').trim();

  const { data, isLoading, error, refetch } = useQuery({
    queryKey: ['graph', activeSeeds, depth, evidenceFilter, factsDate],
    queryFn: ({ signal }) =>
      api.graphNeighborhood(
        {
          entity_ids: activeSeeds,
          max_depth: depth,
          max_rows: 200,
          evidence_kind: evidenceFilter || undefined,
          facts_date: factsDate || null,
        },
        signal,
      ),
    enabled: activeSeeds.length > 0,
  });

  const edges = useMemo(() => data?.edges ?? [], [data]);
  const layout = useMemo(() => {
    const seedSet = new Set(activeSeeds.split(',').map((s) => s.trim()).filter(Boolean));
    const nodeIds = new Set<string>(seedSet);
    for (const e of edges) {
      nodeIds.add(e.source_entity_id);
      nodeIds.add(e.target_entity_id);
    }
    const list = Array.from(nodeIds).slice(0, 60);
    const seedList = list.filter((id) => seedSet.has(id));
    const ringList = list.filter((id) => !seedSet.has(id));
    const cx = 460;
    const cy = 280;
    const positions = new Map<string, { x: number; y: number; isSeed: boolean; corpus: string }>();
    seedList.forEach((id, i) => {
      const angle = (i / Math.max(1, seedList.length)) * Math.PI * 2;
      const r = seedList.length === 1 ? 0 : 65;
      positions.set(id, {
        x: cx + Math.cos(angle) * r,
        y: cy + Math.sin(angle) * r,
        isSeed: true,
        corpus: guessCorpus(id),
      });
    });
    ringList.forEach((id, i) => {
      const angle = (i / Math.max(1, ringList.length)) * Math.PI * 2 - Math.PI / 2;
      const r = i % 2 === 0 ? 185 : 235;
      positions.set(id, {
        x: cx + Math.cos(angle) * r * 1.35,
        y: cy + Math.sin(angle) * r,
        isSeed: false,
        corpus: guessCorpus(id),
      });
    });
    return { positions, visibleCount: list.length, totalNodes: nodeIds.size };
  }, [edges, activeSeeds]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const s = seedInput.trim();
    if (!s) return;
    setSelectedEdge(null);
    setSp({ seeds: s, depth: String(depth) });
  };

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      <div className="border-b px-4 py-3" style={{ backgroundColor: 'var(--surface)', borderColor: 'var(--line)' }}>
        <form onSubmit={submit} className="flex flex-wrap items-center gap-2">
          <input
            value={seedInput}
            onChange={(e) => setSeedInput(e.target.value)}
            placeholder="Identifiants pivots séparés par des virgules (ex. LEGIARTI…, BOI-…)"
            className="min-w-[260px] flex-1 rounded-[var(--radius-sm)] border px-2.5 py-1.5 font-mono-id text-[12.5px] outline-none"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--bg)' }}
          />
          <select
            value={depth}
            onChange={(e) => setDepth(Number(e.target.value))}
            aria-label="Profondeur de parcours"
            className="rounded-[var(--radius-sm)] border px-2 py-1.5 text-[12.5px]"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
          >
            <option value={1}>1 saut</option>
            <option value={2}>2 sauts</option>
            <option value={3}>3 sauts</option>
            <option value={4}>4 sauts</option>
          </select>
          <select
            value={evidenceFilter}
            onChange={(e) => setEvidenceFilter(e.target.value)}
            aria-label="Type de preuve"
            className="rounded-[var(--radius-sm)] border px-2 py-1.5 text-[12.5px]"
            style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
          >
            <option value="">Tous les liens</option>
            <option value="source_metadata">Métadonnées officielles</option>
            <option value="extracted_mention">Mentions extraites</option>
          </select>
          <Button type="submit" variant="primary">
            <GitFork className="h-3.5 w-3.5" />
            Explorer
          </Button>
          <div className="ml-auto flex rounded-[var(--radius-sm)] border p-0.5" style={{ borderColor: 'var(--line)' }}>
            <button
              type="button"
              onClick={() => setViewMode('graph')}
              className="inline-flex items-center gap-1 rounded px-2 py-1 text-[12px] cursor-pointer"
              style={{
                backgroundColor: viewMode === 'graph' ? 'var(--accent-soft)' : 'transparent',
                color: viewMode === 'graph' ? 'var(--accent)' : 'var(--ink-muted)',
              }}
            >
              <LayoutGrid className="h-3.5 w-3.5" />
              Graphe
            </button>
            <button
              type="button"
              onClick={() => setViewMode('table')}
              className="inline-flex items-center gap-1 rounded px-2 py-1 text-[12px] cursor-pointer"
              style={{
                backgroundColor: viewMode === 'table' ? 'var(--accent-soft)' : 'transparent',
                color: viewMode === 'table' ? 'var(--accent)' : 'var(--ink-muted)',
              }}
            >
              <Table2 className="h-3.5 w-3.5" />
              Tableau
            </button>
          </div>
        </form>
        <div className="mt-2 flex flex-wrap items-center gap-4 text-[11.5px]" style={{ color: 'var(--ink-muted)' }}>
          <span className="inline-flex items-center gap-1.5">
            <span className="inline-block h-0.5 w-5" style={{ backgroundColor: 'var(--accent)' }} />
            Source officielle (métadonnées)
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="inline-block h-0 w-5 border-t border-dashed" style={{ borderColor: 'var(--ink-muted)' }} />
            Mention extraite (prose)
          </span>
          {data?.truncated && <StatusPill label="Résultat plafonné (max 120 arêtes)" tone="warn" />}
          {activeSeeds && <span className="font-mono-id">{edges.length} arêtes · {layout.totalNodes} nœuds</span>}
        </div>
      </div>

      <div className="grid min-h-0 flex-1 grid-cols-1 overflow-hidden lg:grid-cols-[1fr_320px]">
        <div className="scroll-pane min-h-0 overflow-auto p-4" style={{ backgroundColor: 'var(--bg)' }}>
          {!activeSeeds ? (
            <EmptyState
              icon={GitFork}
              title="Explorez les liens entre textes"
              description="Saisissez un identifiant LEGIARTI ou BOI- pour visualiser ses renvois officiels et mentions jurisprudentielles."
            />
          ) : isLoading ? (
            <SearchSkeleton rows={5} />
          ) : error ? (
            <ErrorBanner message={(error as Error).message} onRetry={() => refetch()} />
          ) : edges.length === 0 ? (
            <EmptyState
              icon={GitFork}
              title="Aucune relation trouvée"
              description="Vérifiez l'identifiant exact ou élargissez la profondeur / la date des faits."
            />
          ) : viewMode === 'graph' ? (
            <Card className="overflow-hidden p-2">
              <svg viewBox="0 0 920 560" className="h-[540px] w-full" role="img" aria-label="Graphe des autorités fiscales">
                <defs>
                  <marker id="arrow-solid" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                    <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--accent)" />
                  </marker>
                  <marker id="arrow-dash" viewBox="0 0 10 10" refX="10" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse">
                    <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--ink-muted)" />
                  </marker>
                </defs>
                {edges.map((e, i) => {
                  const a = layout.positions.get(e.source_entity_id);
                  const b = layout.positions.get(e.target_entity_id);
                  if (!a || !b) return null;
                  const official = e.evidence_kind === 'source_metadata';
                  const isSel = selectedEdge === e;
                  return (
                    <line
                      key={e.edge_id ?? i}
                      x1={a.x}
                      y1={a.y}
                      x2={b.x}
                      y2={b.y}
                      stroke={isSel ? 'var(--danger)' : official ? 'var(--accent)' : 'var(--ink-muted)'}
                      strokeWidth={isSel ? 2.4 : official ? 1.5 : 1}
                      strokeOpacity={isSel ? 1 : 0.55}
                      strokeDasharray={official ? undefined : '4 3'}
                      markerEnd={official ? 'url(#arrow-solid)' : 'url(#arrow-dash)'}
                      className="cursor-pointer focus:outline-none"
                      tabIndex={0}
                      role="button"
                      aria-label={`Lien ${e.source_entity_id} vers ${e.target_entity_id} (${e.relation_kind})`}
                      onClick={() => setSelectedEdge(e)}
                      onKeyDown={(ev) => {
                        if (ev.key === 'Enter' || ev.key === ' ') {
                          ev.preventDefault();
                          setSelectedEdge(e);
                        }
                      }}
                    />
                  );
                })}
                {Array.from(layout.positions.entries()).map(([id, p]) => (
                  <g
                    key={id}
                    className="cursor-pointer focus:outline-none"
                    tabIndex={0}
                    role="button"
                    aria-label={`Ouvrir ${id} dans le lecteur`}
                    onClick={() => navigate(`/doc/${p.corpus}/${encodeURIComponent(id)}`)}
                    onKeyDown={(ev) => {
                      if (ev.key === 'Enter' || ev.key === ' ') {
                        ev.preventDefault();
                        navigate(`/doc/${p.corpus}/${encodeURIComponent(id)}`);
                      }
                    }}
                  >
                    <circle
                      cx={p.x}
                      cy={p.y}
                      r={p.isSeed ? 16 : 9}
                      fill={p.isSeed ? 'var(--accent)' : 'var(--surface)'}
                      stroke={nodeColor(p.corpus)}
                      strokeWidth={p.isSeed ? 3 : 2}
                    />
                    <text
                      x={p.x}
                      y={p.y + (p.isSeed ? 30 : 20)}
                      textAnchor="middle"
                      fontSize={p.isSeed ? 11 : 9.5}
                      fontFamily="var(--font-mono)"
                      fill="var(--ink)"
                    >
                      {id.length > 18 ? `${id.slice(0, 16)}…` : id}
                    </text>
                  </g>
                ))}
              </svg>
              {layout.totalNodes > layout.visibleCount && (
                <div className="px-3 py-1.5 text-[11.5px]" style={{ color: 'var(--warn)' }}>
                  Affichage limité aux {layout.visibleCount} premiers nœuds sur {layout.totalNodes}. Passez en vue Tableau pour tout parcourir.
                </div>
              )}
            </Card>
          ) : (
            <div className="overflow-x-auto rounded-[var(--radius-md)] border" style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}>
              <table className="w-full text-left text-[12.5px]">
                <thead style={{ backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-muted)' }}>
                  <tr>
                    <th className="px-3 py-2 font-medium">Source</th>
                    <th className="px-3 py-2 font-medium">Relation</th>
                    <th className="px-3 py-2 font-medium">Cible</th>
                    <th className="px-3 py-2 font-medium">Preuve</th>
                  </tr>
                </thead>
                <tbody>
                  {edges.map((e, i) => (
                    <tr
                      key={e.edge_id ?? i}
                      tabIndex={0}
                      role="button"
                      aria-label={`Sélectionner le lien ${e.source_entity_id} vers ${e.target_entity_id}`}
                      onClick={() => setSelectedEdge(e)}
                      onKeyDown={(ev) => {
                        if (ev.key === 'Enter' || ev.key === ' ') {
                          ev.preventDefault();
                          setSelectedEdge(e);
                        }
                      }}
                      className="cursor-pointer border-t focus-visible:outline-2"
                      style={{ borderColor: 'var(--line-subtle)' }}
                    >
                      <td className="px-3 py-2 font-mono-id">{e.source_entity_id}</td>
                      <td className="px-3 py-2">{e.relation_kind}</td>
                      <td className="px-3 py-2 font-mono-id">{e.target_entity_id}</td>
                      <td className="px-3 py-2">
                        <StatusPill
                          label={e.evidence_kind === 'source_metadata' ? 'Officielle' : 'Mention'}
                          tone={e.evidence_kind === 'source_metadata' ? 'ok' : 'neutral'}
                        />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>

        {/* Right Provenance Drawer (stacked below on smaller viewports) */}
        <aside
          className="scroll-pane overflow-y-auto border-t p-4 lg:border-t-0 lg:border-l"
          style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
        >
          <h2 className="text-[12px] font-semibold uppercase tracking-wider" style={{ color: 'var(--ink-muted)' }}>
            Détail du lien
          </h2>
          {selectedEdge ? (
            <div className="mt-3 space-y-3 text-[13px]">
              <div>
                <div className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Source</div>
                <div className="mt-1 flex items-center gap-2">
                  <CorpusBadge corpus={guessCorpus(selectedEdge.source_entity_id)} compact />
                  <CopyIdButton value={selectedEdge.source_entity_id} />
                </div>
                <Button
                  size="sm"
                  variant="ghost"
                  className="mt-1 px-0"
                  onClick={() =>
                    navigate(`/doc/${guessCorpus(selectedEdge.source_entity_id)}/${encodeURIComponent(selectedEdge.source_entity_id)}`)
                  }
                >
                  Ouvrir dans le lecteur →
                </Button>
              </div>
              <div>
                <div className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Relation</div>
                <div className="mt-0.5 font-medium">{selectedEdge.relation_kind}</div>
              </div>
              <div>
                <div className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Cible</div>
                <div className="mt-1 flex items-center gap-2">
                  <CorpusBadge corpus={guessCorpus(selectedEdge.target_entity_id)} compact />
                  <CopyIdButton value={selectedEdge.target_entity_id} />
                </div>
                <Button
                  size="sm"
                  variant="ghost"
                  className="mt-1 px-0"
                  onClick={() =>
                    navigate(`/doc/${guessCorpus(selectedEdge.target_entity_id)}/${encodeURIComponent(selectedEdge.target_entity_id)}`)
                  }
                >
                  Ouvrir la cible →
                </Button>
              </div>
              <div>
                <div className="text-[11px]" style={{ color: 'var(--ink-muted)' }}>Type de preuve</div>
                <div className="mt-1">
                  <StatusPill
                    label={selectedEdge.evidence_kind}
                    tone={selectedEdge.evidence_kind === 'source_metadata' ? 'ok' : 'neutral'}
                  />
                </div>
              </div>
            </div>
          ) : (
            <p className="mt-3 text-[12.5px]" style={{ color: 'var(--ink-muted)' }}>
              Cliquez sur un lien du graphe ou du tableau pour inspecter sa provenance. Cliquez sur un nœud pour l’ouvrir dans le lecteur.
            </p>
          )}
        </aside>
      </div>
    </div>
  );
}
