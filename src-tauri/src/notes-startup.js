// Apple's error page can sit behind the loading screen after sign-in.
// Retry once per window, only while the Notes editor hasn't opened.
(() => {
  if (window !== window.top || location.origin !== 'https://www.icloud.com') return;
  const key = 'icloud-notes:retried-startup';
  if (sessionStorage.getItem(key)) return;

  let checks = 0;
  const timer = setInterval(() => {
    if (++checks >= 180 || document.querySelector('[contenteditable="true"], [role="tree"], [role="searchbox"]')) {
      clearInterval(timer);
      return;
    }
    if (!/^\/notes\/?$/.test(location.pathname) || !document.querySelector('a[href*="systemstatus"]')) return;
    const retry = Array.from(document.querySelectorAll('button, [role="button"]'))
      .find(button => /^(Try Again|Reintentar|Volver a intentar)$/i.test(button.textContent.trim()));
    if (!retry) return;
    const error = /There was a problem opening iCloud Notes|problema al abrir (?:Notas de iCloud|iCloud Notes)/i;
    if (!error.test(document.body.textContent)) return;

    clearInterval(timer);
    sessionStorage.setItem(key, '1');
    location.reload();
  }, 1000);
})();
