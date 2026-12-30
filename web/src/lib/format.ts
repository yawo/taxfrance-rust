const DATE_FMT = new Intl.DateTimeFormat('fr-FR', {
  day: '2-digit',
  month: '2-digit',
  year: 'numeric',
});

const EUR_FMT = new Intl.NumberFormat('fr-FR', {
  style: 'currency',
  currency: 'EUR',
  maximumFractionDigits: 2,
});

const NUM_FMT = new Intl.NumberFormat('fr-FR');

export function formatDateFr(iso?: string | null): string {
  if (!iso) return '—';
  const d = iso.length === 10 ? new Date(`${iso}T12:00:00Z`) : new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return DATE_FMT.format(d);
}

export function formatEur(amount?: number | null): string {
  if (amount == null || !Number.isFinite(amount)) return '—';
  return EUR_FMT.format(amount);
}

export function formatInt(n?: number | null): string {
  if (n == null || !Number.isFinite(n)) return '—';
  return NUM_FMT.format(Math.round(n));
}

export function formatPct(ratio?: number | null, digits = 1): string {
  if (ratio == null || !Number.isFinite(ratio)) return '—';
  return `${(ratio * 100).toFixed(digits).replace('.', ',')} %`;
}

export function formatBytes(bytes?: number | null): string {
  if (bytes == null || !Number.isFinite(bytes)) return '—';
  if (bytes < 1024) return `${bytes} o`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} Ko`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} Mo`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} Go`;
}

export function shortDigest(hex?: string | null, chars = 10): string {
  if (!hex) return '—';
  return hex.length > chars ? `${hex.slice(0, chars)}…` : hex;
}

export function formatLegalCitation(args: {
  corpus: string;
  sourceId: string;
  title?: string | null;
  factsDate?: string | null;
}): string {
  const label = args.title?.trim() || `${args.corpus.toUpperCase()} ${args.sourceId}`;
  const datePart = args.factsDate ? `, en vigueur au ${formatDateFr(args.factsDate)}` : '';
  return `${label} (${args.sourceId}${datePart})`;
}
