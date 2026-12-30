import React, { useState } from 'react';
import {
  AlertTriangle,
  BookOpen,
  Calendar,
  Check,
  CheckCircle2,
  Copy,
  Globe,
  HelpCircle,
  Landmark,
  MessageSquareText,
  Scale,
  XCircle,
} from 'lucide-react';
import type { Applicability } from '../api/types';
import { formatDateFr } from '../lib/format';

export const CORPUS_META: Record<
  string,
  { label: string; short: string; color: string; bg: string; icon: React.ComponentType<{ className?: string }> }
> = {
  legi: {
    label: 'LEGI · Code',
    short: 'LEGI',
    color: 'var(--legi)',
    bg: 'var(--legi-soft)',
    icon: Scale,
  },
  bofip: {
    label: 'BOFiP · Doctrine',
    short: 'BOFiP',
    color: 'var(--bofip)',
    bg: 'var(--bofip-soft)',
    icon: BookOpen,
  },
  jade: {
    label: 'JADE · CE/CAA/TA',
    short: 'JADE',
    color: 'var(--jade)',
    bg: 'var(--jade-soft)',
    icon: Landmark,
  },
  rep_min: {
    label: 'RM · L. 80 A',
    short: 'RM',
    color: 'var(--rm)',
    bg: 'var(--rm-soft)',
    icon: MessageSquareText,
  },
  convention_fiscale: {
    label: 'CVB · Traité',
    short: 'CVB',
    color: 'var(--cvb)',
    bg: 'var(--cvb-soft)',
    icon: Globe,
  },
  judilibre_cass: {
    label: 'Cass. · Judilibre',
    short: 'CASS',
    color: 'var(--jade)',
    bg: 'var(--jade-soft)',
    icon: Landmark,
  },
};

export function CorpusBadge({
  corpus,
  compact = false,
  ftsOnly = false,
}: {
  corpus: string;
  compact?: boolean;
  ftsOnly?: boolean;
}) {
  const m = CORPUS_META[corpus] ?? {
    label: corpus.toUpperCase(),
    short: corpus.toUpperCase(),
    color: 'var(--ink-secondary)',
    bg: 'var(--surface-subtle)',
    icon: BookOpen,
  };
  const Icon = m.icon;
  return (
    <span
      className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium tracking-wide whitespace-nowrap"
      style={{ color: m.color, backgroundColor: m.bg }}
      title={m.label}
    >
      <Icon className="h-3 w-3 shrink-0" />
      <span>{compact ? m.short : m.label}</span>
      {ftsOnly && <span className="opacity-75">· FTS</span>}
    </span>
  );
}

export function ApplicabilityBadge({
  applicability,
  factsDate,
}: {
  applicability: Applicability;
  factsDate?: string | null;
}) {
  if (applicability === 'not_filtered') return null;
  if (applicability === 'applicable') {
    return (
      <span
        className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium whitespace-nowrap"
        style={{ color: 'var(--ok)', backgroundColor: 'var(--ok-soft)' }}
      >
        <CheckCircle2 className="h-3 w-3" />
        En vigueur{factsDate ? ` au ${formatDateFr(factsDate)}` : ''}
      </span>
    );
  }
  if (applicability === 'not_applicable') {
    return (
      <span
        className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium whitespace-nowrap"
        style={{ color: 'var(--danger)', backgroundColor: 'var(--danger-soft)' }}
      >
        <XCircle className="h-3 w-3" />
        Hors période
      </span>
    );
  }
  return (
    <span
      className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium whitespace-nowrap"
      style={{ color: 'var(--warn)', backgroundColor: 'var(--warn-soft)' }}
    >
      <HelpCircle className="h-3 w-3" />
      Validité inconnue
    </span>
  );
}

export function StatusPill({
  label,
  tone = 'neutral',
}: {
  label: string;
  tone?: 'neutral' | 'ok' | 'warn' | 'danger' | 'accent';
}) {
  const styles: Record<string, React.CSSProperties> = {
    neutral: { color: 'var(--ink-secondary)', backgroundColor: 'var(--surface-subtle)' },
    ok: { color: 'var(--ok)', backgroundColor: 'var(--ok-soft)' },
    warn: { color: 'var(--warn)', backgroundColor: 'var(--warn-soft)' },
    danger: { color: 'var(--danger)', backgroundColor: 'var(--danger-soft)' },
    accent: { color: 'var(--accent)', backgroundColor: 'var(--accent-soft)' },
  };
  return (
    <span
      className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium whitespace-nowrap"
      style={styles[tone]}
    >
      {label}
    </span>
  );
}

export function DateLabel({
  label,
  date,
}: {
  label: string;
  date?: string | null;
}) {
  if (!date) return null;
  return (
    <span className="inline-flex items-center gap-1 text-[12px] whitespace-nowrap" style={{ color: 'var(--ink-muted)' }}>
      <Calendar className="h-3 w-3 opacity-70" />
      <span>{label} :</span>
      <span className="font-mono-id" style={{ color: 'var(--ink-secondary)' }}>
        {formatDateFr(date)}
      </span>
    </span>
  );
}

export function CopyIdButton({
  value,
  label,
  className = '',
}: {
  value: string;
  label?: string;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  const handle = async (e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      // ignore clipboard denial
    }
  };
  return (
    <button
      type="button"
      onClick={handle}
      className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[11px] font-mono-id transition-colors hover:opacity-90 cursor-pointer ${className}`}
      style={{ borderColor: 'var(--line)', backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-secondary)' }}
      title={`Copier ${value}`}
    >
      <span>{label ?? value}</span>
      {copied ? (
        <Check className="h-3 w-3 shrink-0" style={{ color: 'var(--ok)' }} />
      ) : (
        <Copy className="h-3 w-3 shrink-0 opacity-65" />
      )}
    </button>
  );
}

export function Card({
  children,
  className = '',
}: {
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={`rounded-[var(--radius-md)] border ${className}`}
      style={{
        backgroundColor: 'var(--surface)',
        borderColor: 'var(--line)',
        boxShadow: 'var(--shadow-sm)',
      }}
    >
      {children}
    </div>
  );
}

export function Button({
  children,
  variant = 'secondary',
  size = 'md',
  className = '',
  ...rest
}: React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: 'primary' | 'secondary' | 'ghost' | 'danger';
  size?: 'sm' | 'md';
}) {
  const base =
    'inline-flex items-center justify-center gap-1.5 rounded-[var(--radius-sm)] font-medium transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed whitespace-nowrap';
  const sz = size === 'sm' ? 'px-2.5 py-1 text-[12px]' : 'px-3.5 py-1.5 text-[13px]';
  const st: Record<string, React.CSSProperties> = {
    primary: {
      backgroundColor: 'var(--accent)',
      color: 'var(--accent-ink)',
      border: '1px solid transparent',
    },
    secondary: {
      backgroundColor: 'var(--surface)',
      color: 'var(--ink)',
      border: '1px solid var(--line)',
    },
    ghost: {
      backgroundColor: 'transparent',
      color: 'var(--ink-secondary)',
      border: '1px solid transparent',
    },
    danger: {
      backgroundColor: 'var(--danger-soft)',
      color: 'var(--danger)',
      border: '1px solid transparent',
    },
  };
  return (
    <button type={rest.type ?? 'button'} className={`${base} ${sz} ${className}`} style={st[variant]} {...rest}>
      {children}
    </button>
  );
}

export function EmptyState({
  icon: Icon,
  title,
  description,
  action,
}: {
  icon: React.ComponentType<{ className?: string }>;
  title: string;
  description: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center px-6 py-12 text-center">
      <div
        className="mb-3 flex h-10 w-10 items-center justify-center rounded-full"
        style={{ backgroundColor: 'var(--surface-subtle)', color: 'var(--ink-muted)' }}
      >
        <Icon className="h-5 w-5" />
      </div>
      <h3 className="text-[15px] font-semibold" style={{ color: 'var(--ink)' }}>
        {title}
      </h3>
      <p className="mt-1 max-w-md text-[13px]" style={{ color: 'var(--ink-muted)' }}>
        {description}
      </p>
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

export function ErrorBanner({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <div
      role="alert"
      className="flex items-start justify-between gap-3 rounded-[var(--radius-md)] border px-3.5 py-2.5 text-[13px]"
      style={{
        backgroundColor: 'var(--danger-soft)',
        borderColor: 'var(--danger)',
        color: 'var(--danger)',
      }}
    >
      <div className="flex items-start gap-2">
        <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
        <span>{message}</span>
      </div>
      {onRetry && (
        <Button size="sm" variant="secondary" onClick={onRetry}>
          Réessayer
        </Button>
      )}
    </div>
  );
}

export function SearchSkeleton({ rows = 4 }: { rows?: number }) {
  return (
    <div className="space-y-3 p-3" aria-busy="true" aria-label="Chargement des résultats">
      {Array.from({ length: rows }).map((_, i) => (
        <div
          key={i}
          className="rounded-[var(--radius-md)] border p-3.5 space-y-2.5"
          style={{ borderColor: 'var(--line-subtle)', backgroundColor: 'var(--surface)' }}
        >
          <div className="flex items-center gap-2">
            <div className="skeleton h-4 w-16" />
            <div className="skeleton h-4 w-28" />
          </div>
          <div className="skeleton h-4 w-4/5" />
          <div className="skeleton h-3 w-full" />
          <div className="skeleton h-3 w-3/4" />
        </div>
      ))}
    </div>
  );
}

export function HighlightedText({ text, query }: { text: string; query: string }) {
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((t) => t.length >= 3)
    .slice(0, 6);
  if (!terms.length) return <>{text}</>;
  const escaped = terms.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|');
  const re = new RegExp(`(${escaped})`, 'gi');
  const parts = text.split(re);
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? <mark key={i}>{part}</mark> : <React.Fragment key={i}>{part}</React.Fragment>,
      )}
    </>
  );
}

export function LegiTaxeMark({ size = 24 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 32 32"
      aria-hidden="true"
      className="shrink-0 rounded-[7px]"
    >
      <rect width="32" height="32" rx="8" fill="var(--accent)" />
      <path d="M8.5 23V9h3.2v11.1H19V23H8.5zm10.8-14h4.2v3.1h-4.2V9zm0 5.2h4.2V23h-4.2v-8.8z" fill="var(--accent-ink)" />
    </svg>
  );
}
