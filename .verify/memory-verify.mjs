import assert from 'node:assert/strict';
import { evaluate, close, reload } from './tier1-cdp.mjs';

const results = [];
const check = async (name, expression) => {
  const value = typeof expression === 'function' ? await expression() : await evaluate(`(async()=>(${expression}))()`);
  assert.equal(value, true, `${name}: ${JSON.stringify(value)}`);
  results.push(name);
  console.log(`PASS ${name}`);
};
const metrics = () => evaluate(`(() => ({
  heap: performance.memory?.usedJSHeapSize ?? 0,
  nodes: document.querySelectorAll('*').length,
  view: document.querySelector('#res-tabs .tab.is-active')?.dataset.tab,
}))()`);

try {
  await reload();
  await evaluate(`(() => {
    window.__runtimeErrors = [];
    window.addEventListener('error', event => __runtimeErrors.push(event.message));
    const v = __verify;
    v.state.collections = [];
    v.state.environments = [];
    v.state.tabs = [];
    v.state.activeTabId = null;
    v.state.history = [];
    v.state.settings = v.normalizeSettings();
    v.state.settings.response.defaultView = 'pretty';
    const request = v.newRequest({ name: 'Memory fixture', url: 'http://127.0.0.1:8100/api/large', method: 'GET' });
    const collection = v.newCollection('Memory suite', { items: [request] });
    v.state.collections.push(collection);
    v.addTab(request);
    v.persist();
    v.render();
    return true;
  })()`);

  await check('verification uses isolated app data', `(await __TAURI__.path.appDataDir()).includes('app.postlite.memverify20261126')`);
  await check('runner snapshot caps retained text and drops binary bodies', `(() => {
    const snapshot = __verify.runnerResponseSnapshot({
      status: 200,
      status_text: 'OK',
      elapsed_ms: 1,
      error: null,
      truncated: false,
      body: 'x'.repeat(20000),
      body_b64: 'eHg=',
    });
    const preview = snapshot.body.split('\\n')[0];
    return new TextEncoder().encode(preview).length === 16 * 1024
      && snapshot.body.includes('body preview limited to 16 KiB')
      && !Object.hasOwn(snapshot, 'body_b64');
  })()`);

  await evaluate(`(() => {
    const v = __verify;
    const items = Array.from({ length: 5000 }, (_, index) =>
      Object.fromEntries(Array.from({ length: 100 }, (_, key) => ['k' + key, index + ':' + key])));
    v.state.tabs[0].response = {
      status: 200,
      status_text: 'OK',
      headers: [{ key: 'Content-Type', value: 'application/json' }],
      body: JSON.stringify(items),
      body_b64: null,
      elapsed_ms: 1,
      size_bytes: 1,
      truncated: false,
      error: null,
      results: [],
    };
    v.renderResponse();
    return true;
  })()`);
  const baseline = await metrics();
  await check('initial JSON tree honors the global node budget', `(() => {
    const root = document.querySelector('#pretty > .jt-node');
    const marker = document.querySelector('#pretty > .jt-node > .jt-kids > .jt-more');
    return root?._jt.builtCount === 10
      && document.querySelectorAll('#pretty .jt-line').length <= 1100
      && marker?.textContent.includes('4990 more items');
  })()`);
  const initial = await metrics();
  await evaluate(`document.querySelector('#pretty > .jt-node > .jt-kids > .jt-more').click()`);
  await check('load more adds one globally bounded batch', `(() => {
    const root = document.querySelector('#pretty > .jt-node');
    return root._jt.builtCount === 15
      && document.querySelectorAll('#pretty .jt-line').length <= 1600
      && document.querySelector('#pretty > .jt-node > .jt-kids > .jt-more')?.textContent.includes('4985 more items');
  })()`);
  await evaluate(`document.querySelector('#json-expand-all').click()`);
  await check('expand all stops at the existing global budget', `(() => {
    const root = document.querySelector('#pretty > .jt-node');
    const lines = document.querySelectorAll('#pretty .jt-line').length;
    return root._jt.builtCount >= 210 && root._jt.builtCount <= 215
      && lines > 20000 && lines <= 22500;
  })()`);
  const expanded = await metrics();

  await evaluate(`document.querySelector('#res-tabs [data-tab="raw"]').click()`);
  await check('raw view owns the body DOM and releases the pretty tree', `(() => {
    const response = __verify.state.tabs[0].response;
    return document.querySelector('#raw').textContent === response.body
      && document.querySelector('#pretty').textContent === ''
      && !document.querySelector('#pretty').classList.contains('jt-host');
  })()`);
  const raw = await metrics();
  await evaluate(`document.querySelector('#res-tabs [data-tab="pretty"]').click()`);
  await check('pretty view rebuilds without retaining raw text', `document.querySelector('#raw').textContent === ''
    && document.querySelector('#pretty').classList.contains('jt-host')`);

  await evaluate(`(() => {
    const v = __verify;
    v.state.tabs[0].response = {
      status: 200,
      status_text: 'OK',
      headers: [{ key: 'Content-Type', value: 'text/html' }],
      body: '<b>safe HTML</b>',
      body_b64: null,
      elapsed_ms: 1,
      size_bytes: 16,
      truncated: false,
      error: null,
      results: [],
    };
    v.state.settings.response.defaultView = 'preview';
    v.renderResponse();
    return true;
  })()`);
  await check('HTML preview is loaded only while active', `!document.querySelector('#html-preview').hidden
    && document.querySelector('#html-preview').srcdoc.includes('safe HTML')
    && document.querySelector('#raw').textContent === ''
    && document.querySelector('#pretty').textContent === ''`);
  await evaluate(`document.querySelector('#res-tabs [data-tab="raw"]').click()`);
  await check('leaving preview unloads its iframe', `document.querySelector('#html-preview').hidden
    && document.querySelector('#html-preview').srcdoc === ''
    && document.querySelector('#raw').textContent.includes('safe HTML')`);

  await evaluate(`(async () => {
    const v = __verify;
    v.state.settings.response.defaultView = 'raw';
    v.openRunnerDialog(v.state.collections[0].id);
    await v.startRunner();
    return true;
  })()`);
  await check('runner retains metadata and a bounded preview only', `(() => {
    const entry = __verify.runnerState.entries[0];
    return entry.status === 'passed' && entry.response.status === 200
      && entry.response.body.length === 4096 && !Object.hasOwn(entry.response, 'body_b64');
  })()`);
  await check('collapsed runner rows do not build detail DOM', `[...document.querySelectorAll('#runner-results .runner-detail')]
    .every(detail => detail.hidden && detail.innerHTML === '')`);
  await evaluate(`document.querySelector('#runner-results .runner-row-head').click()`);
  await check('expanded runner row builds its preview on demand', `(() => {
    const detail = document.querySelector('#runner-results .runner-detail');
    return !detail.hidden && detail.querySelector('.runner-body-preview').textContent.length === 4096;
  })()`);
  await evaluate(`document.querySelector('#runner-results .runner-row-head').click()`);
  await check('collapsing runner row releases detail DOM', `document.querySelector('#runner-results .runner-detail').textContent === ''`);
  await evaluate(`(() => {
    __verify.runnerState.dataRows = [{ retained: 'until close' }];
    document.querySelector('#runner-close').click();
    return true;
  })()`);
  await check('closing runner releases entries, data and result DOM', `(async () => {
    const deadline = Date.now() + 2000;
    while (Date.now() < deadline) {
      if (__verify.runnerState.entries.length === 0
        && __verify.runnerState.dataRows === null
        && document.querySelector('#runner-results').innerHTML === '') return true;
      await new Promise(resolve => setTimeout(resolve, 10));
    }
    return false;
  })()`);
  await check('no runtime exceptions during memory verification', `__runtimeErrors.length === 0`);

  console.log('\nMemory metrics:', JSON.stringify({ baseline, initial, expanded, raw }));
  console.log(`\n${results.length} checks passed`);
} catch (error) {
  console.error(`FAIL ${error.message}`);
  process.exitCode = 1;
} finally {
  await close();
}
