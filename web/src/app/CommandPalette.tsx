import { useEffect, useState } from 'react';
import * as Dialog from '@radix-ui/react-dialog';
import { useNavigate } from 'react-router-dom';
import {
  ArrowRight,
  Calculator,
  FileCheck2,
  FolderOpen,
  GitFork,
  Search,
  ShieldCheck,
  Sparkles,
  X,
} from 'lucide-react';
import { api } from '../api/client';
import type { LookupMatch } from '../api/types';
import { useWorkspace } from './WorkspaceContext';
import { useAuth } from './AuthContext';
import { CorpusBadge } from '../components/ui';

export function CommandPalette() {
  const { commandOpen, setCommandOpen, recentDocs, factsDate } = useWorkspace();
  const { isReviewer } = useAuth();
  const navigate = useNavigate();
  const [query, setQuery] = useState('');
  const [matches, setMatches] = useState<LookupMatch[]>([]);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCommandOpen(!commandOpen);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [commandOpen, setCommandOpen]);

  useEffect(() => {
    if (!commandOpen) {
      setQuery('');
      setMatches([]);
      return;
    }
    const q = query.trim();
    if (q.length < 2) {
      setMatches([]);
      return;
    }
    const ctrl = new AbortController();
    const timer = window.setTimeout(async () => {
      setLoading(true);
      try {
        const res = await api.lookup(q, 8, ctrl.signal);
        setMatches(res.matches ?? []);
      } catch {
        if (!ctrl.signal.aborted) setMatches([]);
      } finally {
        if (!ctrl.signal.aborted) setLoading(false);
      }
    }, 220);
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [query, commandOpen]);

  const go = (path: string) => {
    setCommandOpen(false);
    navigate(path);
  };

  const quickActions = [
    { label: 'Recherche & Lecteur 360°', icon: Search, path: '/search' },
    { label: 'Synthèse de preuves (sans LLM)', icon: Sparkles, path: '/evidence' },
    { label: "Graphe d'autorités", icon: GitFork, path: '/graph' },
    ...(isReviewer ? [{ label: 'Dossiers clients & dérives', icon: FolderOpen, path: '/dossiers' }] : []),
    { label: 'Audit de citations (brouillon)', icon: FileCheck2, path: '/tools/audit' },
    { label: "Audit d'opposabilité L. 80 A / B", icon: ShieldCheck, path: '/tools/opposability' },
    { label: 'Calculateurs CGI 2025 / 2026', icon: Calculator, path: '/tools/calculators' },
  ];

  return (
    <Dialog.Root open={commandOpen} onOpenChange={setCommandOpen}>
      <Dialog.Portal>
        <Dialog.Overlay
          className="fixed inset-0 z-50 backdrop-blur-[2px]"
          style={{ backgroundColor: 'rgba(15, 19, 17, 0.45)' }}
        />
        <Dialog.Content
          aria-describedby={undefined}
          className="fixed top-[12vh] left-1/2 z-50 w-[min(620px,calc(100vw-24px))] -translate-x-1/2 overflow-hidden rounded-[var(--radius-lg)] border fade-up"
          style={{
            backgroundColor: 'var(--surface)',
            borderColor: 'var(--line)',
            boxShadow: 'var(--shadow-lg)',
          }}
        >
          <Dialog.Title className="sr-only">Accès rapide LégiTaxe</Dialog.Title>
          <div className="flex items-center gap-2.5 border-b px-4 py-3" style={{ borderColor: 'var(--line)' }}>
            <Search className="h-4 w-4 shrink-0" style={{ color: 'var(--ink-muted)' }} />
            <input
              autoFocus
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && query.trim()) {
                  if (matches[0]) {
                    const m = matches[0];
                    const ds = factsDate ? `?date=${encodeURIComponent(factsDate)}` : '';
                    go(`/doc/${m.corpus}/${encodeURIComponent(m.source_id)}${ds}`);
                  } else {
                    const ds = factsDate ? `&date=${encodeURIComponent(factsDate)}` : '';
                    go(`/search?q=${encodeURIComponent(query.trim())}${ds}`);
                  }
                }
              }}
              placeholder="Saut direct : CGI 197, L. 80 A, BOI-TVA-..., ou question fiscale…"
              className="w-full bg-transparent text-[14px] outline-none placeholder:opacity-60"
            />
            {query && (
              <button
                type="button"
                onClick={() => setQuery('')}
                className="rounded p-1 hover:opacity-80 cursor-pointer"
                aria-label="Effacer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
            <kbd
              className="rounded border px-1.5 py-0.5 text-[10px] font-mono-id"
              style={{ borderColor: 'var(--line)', color: 'var(--ink-muted)' }}
            >
              ESC
            </kbd>
          </div>

          <div className="scroll-pane max-h-[58vh] overflow-y-auto p-2">
            {query.trim().length >= 2 && (
              <div className="mb-2">
                <div className="px-2.5 py-1 text-[11px] font-medium uppercase tracking-wider" style={{ color: 'var(--ink-muted)' }}>
                  {loading ? 'Recherche de références…' : `Références directes (${matches.length})`}
                </div>
                {matches.map((m) => (
                  <button
                    key={`${m.corpus}:${m.source_id}`}
                    type="button"
                    onClick={() => {
                      const ds = factsDate ? `?date=${encodeURIComponent(factsDate)}` : '';
                      go(`/doc/${m.corpus}/${encodeURIComponent(m.source_id)}${ds}`);
                    }}
                    className="flex w-full items-center justify-between gap-3 rounded-[var(--radius-sm)] px-2.5 py-2 text-left text-[13px] transition-colors cursor-pointer hover:opacity-95"
                    style={{ backgroundColor: 'transparent' }}
                    onMouseEnter={(e) => (e.currentTarget.style.backgroundColor = 'var(--surface-subtle)')}
                    onMouseLeave={(e) => (e.currentTarget.style.backgroundColor = 'transparent')}
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <CorpusBadge corpus={m.corpus} compact />
                      <span className="truncate font-medium">{m.title || m.source_id}</span>
                    </div>
                    <span className="shrink-0 font-mono-id text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                      {m.source_id}
                    </span>
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => {
                    const ds = factsDate ? `&date=${encodeURIComponent(factsDate)}` : '';
                    go(`/search?q=${encodeURIComponent(query.trim())}${ds}`);
                  }}
                  className="mt-1 flex w-full items-center justify-between rounded-[var(--radius-sm)] px-2.5 py-2 text-left text-[13px] cursor-pointer"
                  style={{ color: 'var(--accent)', backgroundColor: 'var(--accent-soft)' }}
                >
                  <span className="flex items-center gap-2 font-medium">
                    <Search className="h-3.5 w-3.5" />
                    Rechercher « {query.trim()} » dans tout le corpus
                  </span>
                  <ArrowRight className="h-3.5 w-3.5" />
                </button>
              </div>
            )}

            {recentDocs.length > 0 && !query.trim() && (
              <div className="mb-2">
                <div className="px-2.5 py-1 text-[11px] font-medium uppercase tracking-wider" style={{ color: 'var(--ink-muted)' }}>
                  Consultés récemment
                </div>
                {recentDocs.map((d) => (
                  <button
                    key={`${d.corpus}:${d.source_id}`}
                    type="button"
                    onClick={() => go(`/doc/${d.corpus}/${encodeURIComponent(d.source_id)}`)}
                    className="flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] cursor-pointer"
                    onMouseEnter={(e) => (e.currentTarget.style.backgroundColor = 'var(--surface-subtle)')}
                    onMouseLeave={(e) => (e.currentTarget.style.backgroundColor = 'transparent')}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <CorpusBadge corpus={d.corpus} compact />
                      <span className="truncate">{d.title}</span>
                    </span>
                    <span className="shrink-0 font-mono-id text-[11px]" style={{ color: 'var(--ink-muted)' }}>
                      {d.source_id}
                    </span>
                  </button>
                ))}
              </div>
            )}

            <div>
              <div className="px-2.5 py-1 text-[11px] font-medium uppercase tracking-wider" style={{ color: 'var(--ink-muted)' }}>
                Navigation rapide
              </div>
              {quickActions.map((a) => {
                const Icon = a.icon;
                return (
                  <button
                    key={a.path}
                    type="button"
                    onClick={() => go(a.path)}
                    className="flex w-full items-center gap-2.5 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] cursor-pointer"
                    onMouseEnter={(e) => (e.currentTarget.style.backgroundColor = 'var(--surface-subtle)')}
                    onMouseLeave={(e) => (e.currentTarget.style.backgroundColor = 'transparent')}
                  >
                    <Icon className="h-4 w-4 opacity-70" />
                    <span>{a.label}</span>
                  </button>
                );
              })}
            </div>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
