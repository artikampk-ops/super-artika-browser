const test = require('node:test');
const assert = require('node:assert/strict');
const { createQueue } = require('./queue.js');

// A fake Following list: `pages` are revealed one at a time by loadMore().
function fixture(pages, overrides = {}) {
  const calls = [];
  const visible = [...(pages[0] || [])];
  let page = 0;
  const adapter = {
    account: () => 'owner', blocked: () => false, delay: async () => {},
    next: handled => visible.find(handle => !handled.has(handle.toLowerCase())) || null,
    unfollow: async handle => { calls.push(handle); return true; },
    loadMore: async () => { if (++page >= pages.length) return false; visible.push(...pages[page]); return true; },
    ...overrides,
  };
  return { calls, queue: createQueue(adapter) };
}

test('keeps unfollowing past the first account and loads more rows until the list ends', async () => {
  const { queue, calls } = fixture([['one', 'two'], ['three'], ['four', 'five']]), progress = [];
  assert.deepEqual(await queue.run('owner', p => progress.push(p.completed)), { completed: 5, failed: 0, reason: 'finished' });
  assert.deepEqual(calls, ['one', 'two', 'three', 'four', 'five']);
  assert.deepEqual(progress, [1, 2, 3, 4, 5]);
});
test('a row that fails is skipped once and the run continues', async () => {
  const { queue, calls } = fixture([['one', 'two', 'three']], { unfollow: async handle => { calls.push(handle); return handle !== 'two'; } });
  assert.deepEqual(await queue.run('owner'), { completed: 2, failed: 1, reason: 'finished' });
  assert.deepEqual(calls, ['one', 'two', 'three']);
});
test('a thrown error on one row does not end the run', async () => {
  const { queue, calls } = fixture([['one', 'two']], { unfollow: async handle => { calls.push(handle); if (handle === 'one') throw new Error('dom'); return true; } });
  assert.deepEqual(await queue.run('owner'), { completed: 1, failed: 1, reason: 'finished' });
  assert.deepEqual(calls, ['one', 'two']);
});
test('five failures in a row stop the run', async () => {
  const { queue, calls } = fixture([['a', 'b', 'c', 'd', 'e', 'f', 'g']], { unfollow: async handle => { calls.push(handle); return false; } });
  assert.deepEqual(await queue.run('owner'), { completed: 0, failed: 5, reason: 'errors' });
  assert.equal(calls.length, 5);
});
test('stop prevents further unfollows', async () => {
  const { queue, calls } = fixture([['one', 'two', 'three']]);
  const result = await queue.run('owner', () => queue.stop());
  assert.deepEqual(result, { completed: 1, failed: 0, reason: 'stopped' });
  assert.deepEqual(calls, ['one']);
});
test('stop during an unfollow is not counted as a failure', async () => {
  let queue;
  ({ queue } = fixture([['one', 'two']], { unfollow: async () => { queue.stop(); return false; } }));
  assert.deepEqual(await queue.run('owner'), { completed: 0, failed: 0, reason: 'stopped' });
});
test('leaving the page or switching account stops before any action', async () => {
  const { queue, calls } = fixture([['one']], { account: () => 'other' });
  assert.deepEqual(await queue.run('owner'), { completed: 0, failed: 0, reason: 'page' });
  assert.deepEqual(calls, []);
});
test('an X rate limit stops the run without retrying', async () => {
  let limited = false;
  const { queue, calls } = fixture([['one', 'two', 'three']], { blocked: () => limited, unfollow: async handle => { calls.push(handle); limited = true; return true; } });
  assert.deepEqual(await queue.run('owner'), { completed: 1, failed: 0, reason: 'limited' });
  assert.deepEqual(calls, ['one']);
});
test('an empty list finishes instead of looping forever', async () => {
  let loads = 0;
  const { queue } = fixture([[]], { loadMore: async () => { loads++; return false; } });
  assert.deepEqual(await queue.run('owner'), { completed: 0, failed: 0, reason: 'finished' });
  assert.equal(loads, 4);
});
test('only one run at a time', async () => {
  let release;
  const { queue } = fixture([['one']], { unfollow: () => new Promise(resolve => { release = () => resolve(true); }) });
  const first = queue.run('owner');
  await new Promise(resolve => setImmediate(resolve));
  await assert.rejects(queue.run('owner'), /already running/);
  release(); await first;
});
