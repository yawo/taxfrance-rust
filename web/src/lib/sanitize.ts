/** Safe URL validator allowing only official French/EU legal HTTPS hosts. */
const ALLOWED_EXTERNAL_HOSTS = [
  'legifrance.gouv.fr',
  'www.legifrance.gouv.fr',
  'bofip.impots.gouv.fr',
  'www.impots.gouv.fr',
  'impots.gouv.fr',
  'www.conseil-etat.fr',
  'conseil-etat.fr',
  'www.assemblee-nationale.fr',
  'assemblee-nationale.fr',
  'www.senat.fr',
  'senat.fr',
  'www.courdecassation.fr',
  'courdecassation.fr',
  'eur-lex.europa.eu',
  'www.economie.gouv.fr',
  'www.service-public.fr',
  'www.service-public.gouv.fr',
];

export function safeOfficialUrl(raw?: string | null): string | null {
  if (!raw) return null;
  try {
    const u = new URL(raw);
    if (u.protocol !== 'https:' && u.protocol !== 'http:') return null;
    const host = u.hostname.toLowerCase();
    const ok = ALLOWED_EXTERNAL_HOSTS.some((h) => host === h || host.endsWith(`.${h}`));
    return ok ? u.toString() : null;
  } catch {
    return null;
  }
}

export function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}
