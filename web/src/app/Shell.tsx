import React, { useState } from 'react';
import { NavLink, useNavigate } from 'react-router-dom';
import {
  Activity,
  Bell,
  Bug,
  Calculator,
  CalendarDays,
  CheckSquare,
  ChevronLeft,
  ChevronRight,
  Cpu,
  FileCheck2,
  FileText,
  FolderOpen,
  GitFork,
  Menu,
  Moon,
  Scale,
  Search,
  ShieldCheck,
  StickyNote,
  Sun,
  X,
} from 'lucide-react';
import { useAuth } from './AuthContext';
import { useTheme } from './ThemeContext';
import { useWorkspace } from './WorkspaceContext';
import { LegiTaxeMark, StatusPill } from '../components/ui';
import { CommandPalette } from './CommandPalette';
import { formatDateFr } from '../lib/format';

interface NavGroup {
  label: string;
  items: Array<{
    to: string;
    label: string;
    icon: React.ComponentType<{ className?: string }>;
    minRole?: 'reviewer' | 'admin';
  }>;
}

const NAV_GROUPS: NavGroup[] = [
  {
    label: 'Recherche',
    items: [
      { to: '/search', label: 'Recherche & Lecteur', icon: Search },
      { to: '/evidence', label: 'Synthèse de preuves', icon: Scale },
      { to: '/graph', label: "Graphe d'autorités", icon: GitFork },
    ],
  },
  {
    label: 'Dossiers & Veille',
    items: [
      { to: '/dossiers', label: 'Dossiers clients', icon: FolderOpen, minRole: 'reviewer' },
      { to: '/veille', label: 'Veille & Échéancier', icon: Bell },
      { to: '/notes', label: 'Notes privées', icon: StickyNote, minRole: 'reviewer' },
    ],
  },
  {
    label: 'Outils fiscaux',
    items: [
      { to: '/tools/audit', label: 'Audit de citations', icon: FileCheck2 },
      { to: '/tools/opposability', label: 'Opposabilité L. 80 A/B', icon: ShieldCheck },
      { to: '/tools/calculators', label: 'Calculateurs CGI', icon: Calculator },
      { to: '/tools/templates', label: 'Modèles & ICS', icon: FileText },
    ],
  },
  {
    label: 'Administration',
    items: [
      { to: '/admin/reviews', label: 'Revue humaine', icon: CheckSquare, minRole: 'reviewer' },
      { to: '/admin/decisions', label: 'Décisions & Policy', icon: Cpu, minRole: 'admin' },
      { to: '/admin/debug', label: 'Search Debug', icon: Bug, minRole: 'admin' },
      { to: '/admin/corpus', label: 'Corpus & Santé', icon: Activity, minRole: 'admin' },
    ],
  },
];

export function Shell({ children }: { children: React.ReactNode }) {
  const { user, isReviewer, isAdmin, roleLabel } = useAuth();
  const { theme, toggle } = useTheme();
  const { factsDate, setFactsDate, activeDossier, setActiveDossier, setCommandOpen, toast } =
    useWorkspace();
  const navigate = useNavigate();
  const [collapsed, setCollapsed] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false);

  const visibleGroups = NAV_GROUPS.map((g) => ({
    ...g,
    items: g.items.filter((it) => {
      if (it.minRole === 'admin') return isAdmin;
      if (it.minRole === 'reviewer') return isReviewer;
      return true;
    }),
  })).filter((g) => g.items.length > 0);

  const renderNav = (compact: boolean, onNavigate?: () => void) => (
    <nav aria-label="Navigation principale" className="scroll-pane flex-1 overflow-y-auto px-2 py-3 space-y-5">
      {visibleGroups.map((group) => (
        <div key={group.label}>
          {!compact && (
            <div
              className="mb-1.5 px-2.5 text-[10.5px] font-semibold uppercase tracking-[0.08em]"
              style={{ color: 'var(--ink-muted)' }}
            >
              {group.label}
            </div>
          )}
          <div className="space-y-0.5">
            {group.items.map((item) => {
              const Icon = item.icon;
              return (
                <NavLink
                  key={item.to}
                  to={item.to}
                  onClick={onNavigate}
                  title={compact ? item.label : undefined}
                  className={({ isActive }) =>
                    `flex items-center gap-2.5 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-[13px] transition-colors ${
                      compact ? 'justify-center' : ''
                    } ${isActive ? 'font-semibold' : 'font-medium'}`
                  }
                  style={({ isActive }) => ({
                    backgroundColor: isActive ? 'var(--accent-soft)' : 'transparent',
                    color: isActive ? 'var(--accent)' : 'var(--ink-secondary)',
                  })}
                >
                  <Icon className="h-4 w-4 shrink-0" />
                  {!compact && <span className="truncate">{item.label}</span>}
                </NavLink>
              );
            })}
          </div>
        </div>
      ))}
    </nav>
  );

  return (
    <div className="flex h-full overflow-hidden" style={{ backgroundColor: 'var(--bg)' }}>
      {/* Desktop Sidebar */}
      <aside
        className={`hidden md:flex shrink-0 flex-col border-r transition-[width] duration-150 ${
          collapsed ? 'w-[58px]' : 'w-[232px]'
        }`}
        style={{ backgroundColor: 'var(--surface-subtle)', borderColor: 'var(--line)' }}
      >
        <div
          className={`flex h-[52px] shrink-0 items-center border-b px-3 ${
            collapsed ? 'justify-center' : 'justify-between'
          }`}
          style={{ borderColor: 'var(--line)' }}
        >
          <button
            type="button"
            onClick={() => navigate('/')}
            className="flex items-center gap-2 cursor-pointer"
            title="Accueil LégiTaxe"
          >
            <LegiTaxeMark size={26} />
            {!collapsed && (
              <div className="leading-tight text-left">
                <div className="font-serif-legal text-[17px] font-semibold tracking-tight" style={{ color: 'var(--ink)' }}>
                  LégiTaxe
                </div>
                <div className="text-[10px] font-medium tracking-wide uppercase" style={{ color: 'var(--ink-muted)' }}>
                  Droit fiscal
                </div>
              </div>
            )}
          </button>
          {!collapsed && (
            <button
              type="button"
              onClick={() => setCollapsed(true)}
              className="rounded p-1 hover:opacity-80 cursor-pointer"
              aria-label="Réduire la barre latérale"
              style={{ color: 'var(--ink-muted)' }}
            >
              <ChevronLeft className="h-4 w-4" />
            </button>
          )}
        </div>

        {renderNav(collapsed)}

        <div className="border-t p-2" style={{ borderColor: 'var(--line)' }}>
          {collapsed ? (
            <button
              type="button"
              onClick={() => setCollapsed(false)}
              className="flex w-full items-center justify-center rounded-[var(--radius-sm)] py-1.5 cursor-pointer"
              aria-label="Déployer la barre latérale"
              style={{ color: 'var(--ink-muted)' }}
            >
              <ChevronRight className="h-4 w-4" />
            </button>
          ) : (
            <div className="flex items-center justify-between px-1.5 py-1 text-[11px]" style={{ color: 'var(--ink-muted)' }}>
              <span>LégiTaxe · schéma v6</span>
              <a
                href="/legacy"
                className="underline decoration-dotted hover:opacity-100 opacity-75"
                title="Ouvrir l'ancienne interface"
              >
                Legacy
              </a>
            </div>
          )}
        </div>
      </aside>

      {/* Mobile Drawer */}
      {mobileOpen && (
        <div className="fixed inset-0 z-40 flex md:hidden">
          <div
            className="fixed inset-0"
            style={{ backgroundColor: 'rgba(15, 19, 17, 0.5)' }}
            onClick={() => setMobileOpen(false)}
          />
          <aside
            className="relative z-50 flex w-[260px] flex-col border-r"
            style={{ backgroundColor: 'var(--surface-subtle)', borderColor: 'var(--line)' }}
          >
            <div className="flex h-[52px] items-center justify-between border-b px-3" style={{ borderColor: 'var(--line)' }}>
              <div className="flex items-center gap-2">
                <LegiTaxeMark size={24} />
                <span className="font-serif-legal text-[17px] font-semibold">LégiTaxe</span>
              </div>
              <button
                type="button"
                onClick={() => setMobileOpen(false)}
                className="rounded p-1 cursor-pointer"
                aria-label="Fermer le menu"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            {renderNav(false, () => setMobileOpen(false))}
          </aside>
        </div>
      )}

      {/* Main Column */}
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        {/* Persistent Scope & Command Bar */}
        <header
          className="flex h-[52px] shrink-0 items-center justify-between gap-2 border-b px-3 md:px-4"
          style={{ backgroundColor: 'var(--surface)', borderColor: 'var(--line)' }}
        >
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <button
              type="button"
              onClick={() => setMobileOpen(true)}
              className="rounded p-1.5 md:hidden cursor-pointer"
              aria-label="Ouvrir le menu"
            >
              <Menu className="h-4 w-4" />
            </button>

            <button
              type="button"
              onClick={() => setCommandOpen(true)}
              className="flex w-full max-w-[360px] items-center justify-between gap-2 rounded-[var(--radius-sm)] border px-2.5 py-1.5 text-[12.5px] transition-colors cursor-pointer hover:opacity-90"
              style={{
                borderColor: 'var(--line)',
                backgroundColor: 'var(--bg)',
                color: 'var(--ink-muted)',
              }}
            >
              <span className="flex items-center gap-2 truncate">
                <Search className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">Saut direct (CGI 197, L. 80 A, BOI…)</span>
              </span>
              <kbd
                className="hidden sm:inline rounded border px-1 py-0.5 text-[10px] font-mono-id"
                style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface)' }}
              >
                Ctrl K
              </kbd>
            </button>

            {/* Global Date des faits scope */}
            <label
              className="hidden lg:flex items-center gap-1.5 rounded-[var(--radius-sm)] border px-2 py-1 text-[12px]"
              style={{
                borderColor: factsDate ? 'var(--accent)' : 'var(--line)',
                backgroundColor: factsDate ? 'var(--accent-soft)' : 'var(--bg)',
                color: factsDate ? 'var(--accent)' : 'var(--ink-muted)',
              }}
              title="Date des faits globale appliquée à la recherche, au lecteur et au graphe"
            >
              <CalendarDays className="h-3.5 w-3.5 shrink-0" />
              <span className="whitespace-nowrap font-medium">Date des faits</span>
              <input
                type="date"
                value={factsDate}
                onChange={(e) => setFactsDate(e.target.value)}
                className="bg-transparent font-mono-id text-[12px] outline-none"
                style={{ color: 'var(--ink)' }}
                aria-label="Date des faits"
              />
              {factsDate ? (
                <button
                  type="button"
                  onClick={(e) => {
                    e.preventDefault();
                    setFactsDate('');
                  }}
                  className="rounded p-0.5 hover:opacity-70 cursor-pointer"
                  aria-label="Toutes dates"
                  title="Effacer la date des faits (toutes dates)"
                >
                  <X className="h-3 w-3" />
                </button>
              ) : (
                <span className="hidden xl:inline-flex items-center gap-1 border-l pl-1.5 text-[10.5px]" style={{ borderColor: 'var(--line)' }}>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.preventDefault();
                      setFactsDate(new Date().toISOString().slice(0, 10));
                    }}
                    className="rounded px-1 py-0.5 hover:underline cursor-pointer"
                  >
                    Aujourd’hui
                  </button>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.preventDefault();
                      setFactsDate('2025-06-01');
                    }}
                    className="rounded px-1 py-0.5 hover:underline cursor-pointer"
                  >
                    2025-06-01
                  </button>
                </span>
              )}
            </label>

            {activeDossier && (
              <div
                className="hidden xl:flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11.5px] font-medium"
                style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
              >
                <FolderOpen className="h-3 w-3 shrink-0" />
                <button
                  type="button"
                  onClick={() => navigate(`/dossiers/${activeDossier.dossier_id}`)}
                  className="max-w-[140px] truncate hover:underline cursor-pointer"
                >
                  {activeDossier.title}
                </button>
                {activeDossier.facts_date && (
                  <span className="font-mono-id opacity-75">· Faits du {formatDateFr(activeDossier.facts_date)}</span>
                )}
                <button
                  type="button"
                  onClick={() => setActiveDossier(null)}
                  className="hover:opacity-70 cursor-pointer"
                  aria-label="Fermer le dossier actif"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={toggle}
              className="flex h-8 w-8 items-center justify-center rounded-[var(--radius-sm)] border cursor-pointer"
              style={{ borderColor: 'var(--line)', color: 'var(--ink-secondary)' }}
              title={theme === 'dark' ? 'Passer en mode clair (Vélin)' : 'Passer en mode sombre (Ardoise)'}
              aria-label="Basculer le thème"
            >
              {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
            </button>

            <div className="hidden sm:flex items-center gap-2 pl-1">
              {user?.email && (
                <span className="max-w-[170px] truncate text-[12px]" style={{ color: 'var(--ink-secondary)' }}>
                  {user.email}
                </span>
              )}
              <StatusPill label={roleLabel} tone={isAdmin ? 'accent' : isReviewer ? 'ok' : 'neutral'} />
            </div>
          </div>
        </header>

        {/* Active View */}
        <main className="min-h-0 flex-1 overflow-hidden">{children}</main>
      </div>

      <CommandPalette />

      {toast && (
        <div
          role="status"
          aria-live="polite"
          className="fixed bottom-4 right-4 z-50 rounded-[var(--radius-md)] border px-3.5 py-2 text-[13px] font-medium fade-up"
          style={{
            backgroundColor:
              toast.tone === 'danger'
                ? 'var(--danger-soft)'
                : toast.tone === 'warn'
                  ? 'var(--warn-soft)'
                  : 'var(--surface)',
            borderColor:
              toast.tone === 'danger'
                ? 'var(--danger)'
                : toast.tone === 'warn'
                  ? 'var(--warn)'
                  : 'var(--accent)',
            color:
              toast.tone === 'danger'
                ? 'var(--danger)'
                : toast.tone === 'warn'
                  ? 'var(--warn)'
                  : 'var(--ink)',
            boxShadow: 'var(--shadow-lg)',
          }}
        >
          {toast.message}
        </div>
      )}
    </div>
  );
}
