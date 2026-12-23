// Apple's web app only asks for the extended (30-day, renewable) login when the
// password form reports "Keep me signed in". Other sign-in paths can leave it
// off, which gives a short session. Always ask for it on this one request.
(() => {
  if (location.protocol !== 'https:' || !/(^|\.)icloud\.com(\.cn)?$/.test(location.hostname)) return;
  const send = window.fetch;

  async function extend(input, init) {
    const request = new Request(input, init);
    try {
      const login = JSON.parse(await request.clone().text());
      if (!login.dsWebAuthToken || login.extended_login === true) return request;
      login.extended_login = true;
      return new Request(request, { body: JSON.stringify(login) });
    } catch (_) {
      return request;
    }
  }

  window.fetch = function (input, init) {
    let url;
    try {
      url = new URL(input instanceof Request ? input.url : input, location.href);
    } catch (_) {
      return send.call(window, input, init);
    }
    if (!/^(p\d+-)?setup\.icloud\.com(\.cn)?$/.test(url.hostname) || url.pathname !== '/setup/ws/1/accountLogin') {
      return send.call(window, input, init);
    }
    return extend(input, init).then(request => send.call(window, request));
  };
})();
