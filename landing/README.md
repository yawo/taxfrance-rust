# LégiTaxe — Landing Page (`https://legitaxe.com`)

Page vitrine statique sans CDN externe, sans traceur, sans cookie publicitaire et avec une CSP stricte (`script-src 'self'`, `style-src 'self'`, aucun code inline).

## Contenu

- `index.html` — Page éditoriale française (*Vélin & Vert Empire*, aperçu interactif *Lecteur 360°*, chiffres vérifiés du corpus, architecture, limites documentées).
- `styles.css` — Thèmes clair (*Vélin*) / sombre (*Ardoise*), grille responsive, animations respectant `prefers-reduced-motion`.
- `app.js` — Script vanilla minimal (basculer le thème, onglets et sélecteur de date de l'aperçu *Lecteur 360°*).
- `_headers` — En-têtes de sécurité Cloudflare Pages (CSP stricte, `nosniff`, `no-referrer`, `DENY`).

## Déploiement sur Cloudflare Pages (`legitaxe.com`)

```bash
# 1. Avec Wrangler CLI (ou via le tableau de bord Cloudflare Pages)
npx wrangler pages deploy landing --project-name=legitaxe-landing

# 2. Dans Cloudflare Pages → Custom domains :
#    Attacher legitaxe.com (et éventuellement www.legitaxe.com → redirection vers legitaxe.com)
#    Conserver app.legitaxe.com en CNAME DNS-only vers ghs.googlehosted.com (Cloud Run + IAP).
```

## Prévisualisation locale

```bash
python3 -m http.server 8787 --directory landing
# Ouvrir http://127.0.0.1:8787
```
