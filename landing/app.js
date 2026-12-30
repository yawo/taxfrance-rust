(() => {
  'use strict';

  const STORAGE_KEY = 'legitaxe_landing_theme';
  const root = document.documentElement;
  const themeBtn = document.getElementById('theme-toggle');
  const themeLabel = document.getElementById('theme-label');

  function applyTheme(next) {
    const isDark = next === 'dark';
    root.dataset.theme = isDark ? 'dark' : 'light';
    if (themeBtn) {
      themeBtn.setAttribute('aria-pressed', String(isDark));
    }
    if (themeLabel) {
      themeLabel.textContent = isDark ? 'Vélin' : 'Ardoise';
    }
  }

  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved === 'dark' || saved === 'light') {
      applyTheme(saved);
    } else if (window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches) {
      applyTheme('dark');
    } else {
      applyTheme('light');
    }
  } catch {
    applyTheme('light');
  }

  if (themeBtn) {
    themeBtn.addEventListener('click', () => {
      const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
      applyTheme(next);
      try {
        localStorage.setItem(STORAGE_KEY, next);
      } catch {
        // Ignore storage errors in private browsing.
      }
    });
  }

  // Interactive hero folio preview (tabs + facts_date toggle)
  const tabButtons = Array.from(document.querySelectorAll('[data-folio-tab]'));
  const panels = Array.from(document.querySelectorAll('[data-folio-panel]'));
  const dateButtons = Array.from(document.querySelectorAll('[data-date-choice]'));
  const statusNodes = Array.from(document.querySelectorAll('[data-date-status]'));

  function selectTab(id) {
    for (const btn of tabButtons) {
      const active = btn.dataset.folioTab === id;
      btn.setAttribute('aria-selected', String(active));
      btn.classList.toggle('is-active', active);
    }
    for (const panel of panels) {
      const match = panel.dataset.folioPanel === id;
      panel.hidden = !match;
    }
  }

  function selectDate(choice) {
    for (const btn of dateButtons) {
      const active = btn.dataset.dateChoice === choice;
      btn.setAttribute('aria-pressed', String(active));
      btn.classList.toggle('is-active', active);
    }
    for (const node of statusNodes) {
      const value = node.dataset[`status${choice.charAt(0).toUpperCase()}${choice.slice(1)}`];
      if (value) {
        node.textContent = value;
      }
      const tone = node.dataset[`tone${choice.charAt(0).toUpperCase()}${choice.slice(1)}`];
      node.classList.remove('tone-ok', 'tone-warn', 'tone-neutral');
      if (tone) {
        node.classList.add(`tone-${tone}`);
      }
    }
  }

  for (const btn of tabButtons) {
    btn.addEventListener('click', () => selectTab(btn.dataset.folioTab));
    btn.addEventListener('keydown', (e) => {
      if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
      e.preventDefault();
      const idx = tabButtons.indexOf(btn);
      const nextIdx =
        e.key === 'ArrowRight'
          ? (idx + 1) % tabButtons.length
          : (idx - 1 + tabButtons.length) % tabButtons.length;
      const nextBtn = tabButtons[nextIdx];
      nextBtn.focus();
      selectTab(nextBtn.dataset.folioTab);
    });
  }

  for (const btn of dateButtons) {
    btn.addEventListener('click', () => selectDate(btn.dataset.dateChoice));
  }

  selectTab('legi');
  selectDate('d2025');
})();
