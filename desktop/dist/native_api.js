/* Shared native Tauri webview POST helper (injects per-launch X-Hark-Native-Token). */
(() => {
  let cachedToken = '';
  let inflightToken = null;

  async function getToken() {
    if (cachedToken) return cachedToken;
    const inv = window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke;
    if (!inv) return '';
    if (!inflightToken) {
      inflightToken = Promise.resolve(inv('get_native_token'))
        .then(tok => {
          const val = typeof tok === 'string' ? tok.trim() : '';
          if (val) cachedToken = val;
          return val;
        })
        .catch(() => '')
        .finally(() => { inflightToken = null; });
    }
    return inflightToken;
  }

  window.harkNativePost = async function harkNativePost(url, payload, opts) {
    const tok = await getToken();
    const headers = { 'Content-Type': 'application/json' };
    if (tok) headers['X-Hark-Native-Token'] = tok;
    const timeoutMs = (opts && Number(opts.timeoutMs)) || 45000;
    const ctrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = ctrl ? setTimeout(() => ctrl.abort(), timeoutMs) : null;
    try {
      return await fetch(url, {
        method: 'POST',
        headers,
        body: JSON.stringify(payload === undefined ? {} : payload),
        signal: ctrl ? ctrl.signal : undefined,
      });
    } finally {
      if (timer) clearTimeout(timer);
    }
  };
})();
