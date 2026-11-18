// Continuous unfollow loop. The page adapter supplies the DOM work; this file only
// decides what happens next, so it can be tested without a browser.
(function (root) {
  const MAX_FAILURES_IN_A_ROW = 5; // one stubborn row must never end the whole run
  const MAX_EMPTY_LOADS = 4;       // scroll attempts at the end of the list before finishing
  function createQueue(adapter) {
    let running = false, cancelled = false;
    return {
      stop() { cancelled = true; },
      isRunning() { return running; },
      // Resolves with { completed, failed, reason } where reason is one of
      // finished | stopped | page | limited | errors.
      async run(account, progress = () => {}) {
        if (running) throw new Error('Mass unfollow is already running.');
        running = true; cancelled = false;
        const handled = new Set();
        let completed = 0, failed = 0, streak = 0, empty = 0, reason = 'finished';
        try {
          for (;;) {
            if (cancelled) { reason = 'stopped'; break; }
            if (adapter.account() !== account) { reason = 'page'; break; }
            if (adapter.blocked()) { reason = 'limited'; break; }
            const handle = adapter.next(handled);
            if (!handle) {
              // Nothing left on screen: scroll for more. Only a list that stops growing ends the run.
              if (await adapter.loadMore()) empty = 0;
              else if (++empty >= MAX_EMPTY_LOADS) break;
              continue;
            }
            empty = 0;
            handled.add(handle.toLowerCase());
            let ok = false;
            try { ok = Boolean(await adapter.unfollow(handle, () => cancelled)); } catch { ok = false; }
            if (ok) { completed++; streak = 0; }
            else {
              if (cancelled) { reason = 'stopped'; break; }
              if (adapter.blocked()) { reason = 'limited'; break; }
              failed++;
              if (++streak >= MAX_FAILURES_IN_A_ROW) { reason = 'errors'; break; }
            }
            progress({ completed, failed, handle, ok });
            await adapter.delay();
          }
          return { completed, failed, reason };
        } finally { running = false; }
      }
    };
  }
  if (typeof module === 'object' && module.exports) module.exports = { createQueue };
  else root.ArtikaUnfollowQueue = { createQueue };
})(globalThis);
