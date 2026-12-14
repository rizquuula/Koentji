// Apply saved preferences before the stylesheet paints, including on full navigations.
(() => {
  const root = document.documentElement;
  function preference(key, fallback) {
    try { return localStorage.getItem('koentji.' + key) || fallback; }
    catch { return fallback; }
  }
  function save(key, value) {
    try { localStorage.setItem('koentji.' + key, value); }
    catch { /* Private browsing may only allow a per-page preference. */ }
  }

  root.dataset.theme = preference('theme', matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');
  root.dataset.rail = preference('rail', 'expanded');
  document.addEventListener('click', event => {
    if (event.target.closest('[data-theme-switch]')) {
      root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
      save('theme', root.dataset.theme);
      document.dispatchEvent(new Event('koentji-theme'));
    }
    if (event.target.closest('[data-rail-switch]')) {
      root.dataset.rail = root.dataset.rail === 'compact' ? 'expanded' : 'compact';
      save('rail', root.dataset.rail);
    }
  });
})();

// The same navigation is a desktop rail and a modal drawer on narrow screens.
(() => {
  const mobile = matchMedia('(max-width: 900px)');
  let opener;
  function closeMenu() {
    if (!opener) return;
    const frame = opener.closest('.app-frame, .docs-frame');
    frame.classList.remove('menu-open');
    frame.querySelector('.page').inert = false;
    opener.setAttribute('aria-expanded', 'false');
    opener.focus();
    opener = null;
  }
  mobile.addEventListener('change', closeMenu);
  document.addEventListener('click', event => {
    const button = event.target.closest('[data-open-nav]');
    if (button) {
      opener = button;
      const frame = button.closest('.app-frame, .docs-frame');
      button.setAttribute('aria-expanded', 'true');
      frame.classList.add('menu-open');
      frame.querySelector('.page').inert = true;
      frame.querySelector('nav [data-close-nav]').focus();
    } else if (event.target.closest('[data-close-nav], .navigation a')) {
      closeMenu();
    }
  });
  document.addEventListener('keydown', event => {
    if (!opener) return;
    if (event.key === 'Escape') {
      closeMenu();
    } else if (event.key === 'Tab') {
      const links = document.querySelectorAll('.navigation :is(a[href],button:not(:disabled))');
      const first = links[0], last = links[links.length - 1];
      if (document.activeElement === (event.shiftKey ? first : last)) {
        event.preventDefault();
        (event.shiftKey ? last : first).focus();
      }
    }
  });
})();
