(() => {
  if (window.pet) return;

  const listeners = Object.create(null);
  const pendingInvokes = new Map();
  let nextInvokeId = 1;

  function addListener(channel, callback) {
    if (!listeners[channel]) listeners[channel] = [];
    listeners[channel].push(callback);
  }

  function post(type, payload, invokeId) {
    const msg = { type };
    if (payload !== undefined) msg.payload = payload;
    if (invokeId !== undefined) msg.id = invokeId;
    window.ipc.postMessage(JSON.stringify(msg));
  }

  function invoke(type, payload) {
    return new Promise(resolve => {
      const id = nextInvokeId++;
      pendingInvokes.set(id, resolve);
      post(type, payload, id);
    });
  }

  window.__petDispatch = (channel, data) => {
    const cbs = listeners[channel];
    if (!cbs) return;
    for (const cb of cbs) {
      try { cb(data); } catch (err) { console.error('[pet bridge]', channel, err); }
    }
  };

  window.__petResolve = (id, result) => {
    const resolve = pendingInvokes.get(id);
    if (!resolve) return;
    pendingInvokes.delete(id);
    resolve(result);
  };

  window.pet = {
    init: () => invoke('pet:init'),
    ready: () => post('pet:ready'),
    onUpdate: cb => addListener('pet:update', cb),
    onQuote: cb => addListener('pet:quote', cb),
    onChime: cb => addListener('pet:chime', cb),
    onCursor: cb => addListener('pet:cursor', cb),
    onRingLayout: cb => addListener('pet:ring-layout', cb),
    onDismissReport: cb => addListener('pet:dismiss-report', cb),
    onMeasure: cb => addListener('pet:measure', cb),
    setHitRegions: rects => post('pet:hit-regions', rects),
    toyNear: manual => post('pet:toy-near', manual === true),
    putToyAway: () => post('pet:toy-away'),
    openReport: () => post('pet:report-open'),
    reportQuota: () => post('pet:report-quota'),
    oneShotEnded: token => post('pet:one-shot-ended', token),
    headpat: () => post('pet:headpat'),
    startDrag: point => post('pet:drag-start', point),
    moveDrag: point => post('pet:drag-move', point),
    finishDrag: point => invoke('pet:drag-end', point),
    cancelDrag: () => post('pet:drag-cancel'),
    menu: () => post('pet:menu')
  };
})();
