(() => {
  'use strict';

  // 1. Live guide filter (search box + topic pills)
  const searchInput = document.getElementById('guide-search');
  const clearBtn = document.getElementById('guide-search-clear');
  const filterBtns = Array.from(document.querySelectorAll('[data-guide-filter]'));
  const sections = Array.from(document.querySelectorAll('[data-section-cat]'));
  const emptyState = document.getElementById('guide-empty');
  let activeCat = 'all';

  function applyFilter() {
    const q = (searchInput ? searchInput.value : '').trim().toLowerCase();
    if (clearBtn) {
      clearBtn.hidden = q.length === 0;
    }
    let visible = 0;
    for (const sec of sections) {
      const cat = sec.dataset.sectionCat || '';
      const catOk = activeCat === 'all' || cat === activeCat;
      const textOk = !q || sec.textContent.toLowerCase().includes(q);
      const show = catOk && textOk;
      sec.hidden = !show;
      if (show) visible += 1;
    }
    if (emptyState) {
      emptyState.hidden = visible > 0;
    }
  }

  for (const btn of filterBtns) {
    btn.addEventListener('click', () => {
      activeCat = btn.dataset.guideFilter || 'all';
      for (const b of filterBtns) {
        const isAct = b === btn;
        b.classList.toggle('is-active', isAct);
        b.setAttribute('aria-pressed', String(isAct));
      }
      applyFilter();
    });
  }

  if (searchInput) {
    searchInput.addEventListener('input', applyFilter);
  }
  if (clearBtn) {
    clearBtn.addEventListener('click', () => {
      searchInput.value = '';
      applyFilter();
      searchInput.focus();
    });
  }

  // 2. Interactive query recipe switcher + copy button
  const recipeBtns = Array.from(document.querySelectorAll('[data-recipe-tab]'));
  const recipePanels = Array.from(document.querySelectorAll('[data-recipe-panel]'));

  for (const btn of recipeBtns) {
    btn.addEventListener('click', () => {
      const id = btn.dataset.recipeTab;
      for (const b of recipeBtns) {
        const act = b.dataset.recipeTab === id;
        b.classList.toggle('is-active', act);
        b.setAttribute('aria-selected', String(act));
      }
      for (const p of recipePanels) {
        p.hidden = p.dataset.recipePanel !== id;
      }
    });
  }

  for (const btn of document.querySelectorAll('[data-copy-text]')) {
    btn.addEventListener('click', () => {
      const text = btn.dataset.copyText || '';
      const original = btn.textContent;
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard
          .writeText(text)
          .then(() => {
            btn.textContent = 'Copié';
            setTimeout(() => {
              btn.textContent = original;
            }, 1400);
          })
          .catch(() => {
            btn.textContent = 'Copie impossible';
            setTimeout(() => {
              btn.textContent = original;
            }, 1400);
          });
      }
    });
  }

  // 3. Interactive Lecteur 360° hotspots
  const hotspotBtns = Array.from(document.querySelectorAll('[data-hotspot]'));
  const hotspotDesc = Array.from(document.querySelectorAll('[data-hotspot-info]'));

  function selectHotspot(id) {
    for (const b of hotspotBtns) {
      const act = b.dataset.hotspot === id;
      b.classList.toggle('is-active', act);
      b.setAttribute('aria-pressed', String(act));
    }
    for (const d of hotspotDesc) {
      d.hidden = d.dataset.hotspotInfo !== id;
    }
  }

  for (const b of hotspotBtns) {
    b.addEventListener('click', () => selectHotspot(b.dataset.hotspot));
  }
  if (hotspotBtns.length) {
    selectHotspot(hotspotBtns[0].dataset.hotspot);
  }

  // 4. Interactive Authority Graph node inspector
  const graphNodes = Array.from(document.querySelectorAll('[data-gnode]'));
  const graphInfos = Array.from(document.querySelectorAll('[data-ginfo]'));

  function selectGraphNode(id) {
    for (const n of graphNodes) {
      const act = n.dataset.gnode === id;
      n.classList.toggle('is-selected', act);
      n.setAttribute('aria-pressed', String(act));
    }
    for (const info of graphInfos) {
      info.hidden = info.dataset.ginfo !== id;
    }
  }

  for (const n of graphNodes) {
    n.addEventListener('click', () => selectGraphNode(n.dataset.gnode));
    n.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        selectGraphNode(n.dataset.gnode);
      }
    });
  }
  if (graphNodes.length) {
    selectGraphNode('cgi');
  }

  // 5. Shortcut filter chips
  const scBtns = Array.from(document.querySelectorAll('[data-sc-filter]'));
  const scRows = Array.from(document.querySelectorAll('[data-sc-scope]'));

  for (const btn of scBtns) {
    btn.addEventListener('click', () => {
      const scope = btn.dataset.scFilter;
      for (const b of scBtns) {
        const act = b === btn;
        b.classList.toggle('is-active', act);
        b.setAttribute('aria-pressed', String(act));
      }
      for (const r of scRows) {
        r.hidden = scope !== 'all' && r.dataset.scScope !== scope;
      }
    });
  }

  // 6. Scroll-spy on sticky TOC
  const tocLinks = Array.from(document.querySelectorAll('.guide-toc a[href^="#"]'));
  if ('IntersectionObserver' in window && tocLinks.length) {
    const map = new Map();
    for (const link of tocLinks) {
      const target = document.querySelector(link.getAttribute('href'));
      if (target) map.set(target, link);
    }
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            for (const l of tocLinks) l.classList.remove('is-current');
            const active = map.get(entry.target);
            if (active) active.classList.add('is-current');
          }
        }
      },
      { rootMargin: '-20% 0px -65% 0px', threshold: 0 },
    );
    for (const el of map.keys()) io.observe(el);
  }
})();
