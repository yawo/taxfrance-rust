# LEGI fixture attribution

The XML files in this directory are unmodified members of the official DILA
LEGI open-data archive:

- Source: <https://echanges.dila.gouv.fr/OPENDATA/LEGI/LEGI_20261201-220211.tar.gz>
- Publisher: Direction de l'information légale et administrative (DILA)
- License: Open Licence 2.0 (Etalab), <https://www.etalab.gouv.fr/licence-ouverte-open-licence/>
- Retrieved: 2026-12-22

Files:

- `LEGIARTI000020194702.xml` — Code général des impôts, article 238 quater C
  (`DATE_DEBUT=2009-02-01`, `DATE_FIN=2999-01-01`, `ETAT=VIGUEUR`).
- `LEGIARTI000006304057.xml` — Code général des impôts, article 238 bis LA
  (`DATE_DEBUT=2006-12-31`, `DATE_FIN=2999-01-01`, `ETAT=VIGUEUR`).

These fixtures exist for parser and M0 walking-skeleton tests. The raw bytes are
preserved as downloaded; normalized dates and extracted text live only in the
application database.
