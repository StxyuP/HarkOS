/* Shared bridge from the Tauri webviews to the in-process Rust core.
   There is no socket, no port and no token: every call is an invoke into hark-core. */
(() => {
  const bridge = (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke)
    || (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke)
    || null;

  function asResponse(ok, payload) {
    return { ok, status: ok ? 200 : 500, body: payload, json: async () => payload };
  }

  // window.harkCore('core.ping', {}) -> Response-like { ok, status, json() }
  window.harkCore = async function harkCore(method, params) {
    if (!bridge) return asResponse(false, { ok: false, error: 'native shell unavailable' });
    try {
      const result = await bridge('core_call', { method, params: params === undefined ? {} : params });
      return asResponse(true, result);
    } catch (err) {
      const text = String((err && err.message) || err || 'core call failed');
      return asResponse(false, { ok: false, error: text });
    }
  };

  // window.harkStream() replaces EventSource: the shell dispatches 'hark:core-event'.
  window.harkStream = function harkStream() {
    let onmessage = null;
    const handler = ev => {
      if (onmessage) onmessage({ data: JSON.stringify((ev && ev.detail) || {}) });
    };
    window.addEventListener('hark:core-event', handler);
    return {
      set onmessage(fn) { onmessage = fn; },
      get onmessage() { return onmessage; },
      close() { window.removeEventListener('hark:core-event', handler); },
    };
  };
})();
