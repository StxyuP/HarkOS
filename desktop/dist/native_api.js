/* Shared native Tauri webview POST helper (injects per-launch X-Hark-Native-Token). */
(() => {
  let tokenPromise = null;
  function getToken() {
    if (!tokenPromise) {
      const inv = window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke;
      tokenPromise = inv ? inv('get_native_token').catch(() => '') : Promise.resolve('');
    }
    return tokenPromise;
  }
  window.harkNativePost = async function harkNativePost(url, payload) {
    const tok = await getToken();
    const headers = { 'Content-Type': 'application/json' };
    if (tok) headers['X-Hark-Native-Token'] = tok;
    return fetch(url, {
      method: 'POST',
      headers,
      body: JSON.stringify(payload === undefined ? {} : payload),
    });
  };
})();
