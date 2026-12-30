import { describe, expect, it } from 'vitest';
import { formatDateFr, formatEur, formatLegalCitation, shortDigest } from './format';
import { safeOfficialUrl } from './sanitize';

describe('format utilities', () => {
  it('formats French dates and EUR amounts', () => {
    expect(formatDateFr('2025-06-01')).toBe('01/06/2025');
    expect(formatDateFr(null)).toBe('—');
    expect(formatEur(42500)).toContain('42');
    expect(shortDigest('abcdef0123456789', 6)).toBe('abcdef…');
  });

  it('builds formatted legal citation strings', () => {
    expect(
      formatLegalCitation({
        corpus: 'legi',
        sourceId: 'LEGIARTI000006304057',
        title: 'CGI, art. 197',
        factsDate: '2025-06-01',
      }),
    ).toBe('CGI, art. 197 (LEGIARTI000006304057, en vigueur au 01/06/2025)');
  });
});

describe('safeOfficialUrl', () => {
  it('allows official French and EU legal domains', () => {
    expect(safeOfficialUrl('https://www.legifrance.gouv.fr/codes/article_lc/LEGIARTI000006304057')).toBeTruthy();
    expect(safeOfficialUrl('https://bofip.impots.gouv.fr/bofip/1-PGP.html')).toBeTruthy();
    expect(safeOfficialUrl('https://www.conseil-etat.fr/decisions')).toBeTruthy();
    expect(safeOfficialUrl('https://eur-lex.europa.eu/legal-content/FR/TXT/')).toBeTruthy();
  });

  it('blocks http, javascript, data, and untrusted hosts', () => {
    expect(safeOfficialUrl('http://www.legifrance.gouv.fr/codes/article_lc/LEGIARTI000006304057')).toBeNull();
    expect(safeOfficialUrl('javascript:alert(1)')).toBeNull();
    expect(safeOfficialUrl('data:text/html,<script>alert(1)</script>')).toBeNull();
    expect(safeOfficialUrl('https://evil.example.com/phish')).toBeNull();
    expect(safeOfficialUrl('https://legifrance.gouv.fr.evil.com/')).toBeNull();
  });
});
