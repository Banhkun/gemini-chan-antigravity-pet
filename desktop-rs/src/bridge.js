(() => {
  if (window.pet) return;

  const listeners = Object.create(null);
  const pendingInvokes = new Map();
  let nextInvokeId = 1;
  let lastSessionCount = 0;
  let extraHitRegions = [];
  let baseHitRegions = [];
  let latestState = null;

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

  function flushHitRegions() {
    const combined = [...baseHitRegions, ...extraHitRegions].slice(0, 24);
    post('pet:hit-regions', combined);
  }

  window.__petDispatch = (channel, data) => {
    if (channel === 'pet:ghost') {
      document.body?.classList.toggle('is-ghost', Boolean(data));
      return;
    }
    if (channel === 'pet:update') {
      latestState = data;
      renderMultiPetAndRings(data);
    }
    const cbs = listeners[channel];
    if (!cbs) return;
    for (const cb of cbs) {
      try { cb(data); } catch (err) { console.error('[pet bridge]', channel, err); }
    }
  };

  window.__petResolve = (id, result) => {
    if (result && typeof result === 'object' && 'kind' in result) {
      latestState = result;
      setTimeout(() => renderMultiPetAndRings(result), 0);
    }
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
    setHitRegions: rects => {
      baseHitRegions = Array.isArray(rects) ? rects : [];
      flushHitRegions();
    },
    toyNear: manual => post('pet:toy-near', manual === true),
    putToyAway: () => post('pet:toy-away'),
    openReport: () => post('pet:report-open'),
    reportQuota: () => post('pet:report-quota'),
    oneShotEnded: token => post('pet:one-shot-ended', token),
    headpat: () => post('pet:headpat'),
    jumpSession: conversationId => post('pet:jump-session', conversationId),
    dismissSession: conversationId => post('pet:dismiss-session', conversationId),
    startDrag: point => post('pet:drag-start', point),
    moveDrag: point => post('pet:drag-move', point),
    finishDrag: point => invoke('pet:drag-end', point),
    cancelDrag: () => post('pet:drag-cancel'),
    menu: conversationId => post('pet:menu', conversationId)
  };

  // --- Compact Mini Rings + Multi-Session Companion Strip ---
  const companionSlots = new Map(); // conversationId -> { el, v0, v1, frontIdx, currentVideo }
  let rosterEl = null;
  let injected = false;

  function ensureEnhancements() {
    if (injected || !document.head || !document.body) return;
    injected = true;

    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = 'http://petapp.localhost/desktop/multi-pet.css';
    document.head.appendChild(link);

    rosterEl = document.createElement('div');
    rosterEl.id = 'session-roster';
    document.body.appendChild(rosterEl);

    // Reliable double-click on main pet jumps to its bound session (unless playing with a toy)
    const mainChar = document.getElementById('character');
    if (mainChar) {
      let lastMainTap = 0;
      mainChar.addEventListener('pointerup', ev => {
        if (ev.button !== 0 || latestState?.toy || !latestState?.conversationId) return;
        const now = performance.now();
        if (now - lastMainTap < 380) {
          lastMainTap = 0;
          window.pet.jumpSession(latestState.conversationId);
        } else {
          lastMainTap = now;
        }
      });
    }
  }

  function updateCompanionMedia(slot, action) {
    const videoUrl = action?.video;
    const frameUrl = !videoUrl && Array.isArray(action?.frames) ? action.frames[0] : null;
    const targetKey = videoUrl || frameUrl || '';
    if (!targetKey || slot.currentMedia === targetKey) return;
    slot.currentMedia = targetKey;

    if (videoUrl) {
      slot.img.classList.remove('current');
      const nextIdx = slot.frontIdx === 0 ? 1 : 0;
      const nextVid = nextIdx === 0 ? slot.v0 : slot.v1;
      const prevVid = nextIdx === 0 ? slot.v1 : slot.v0;
      nextVid.loop = true;
      nextVid.muted = true;
      nextVid.playsInline = true;
      nextVid.onloadeddata = () => {
        nextVid.classList.add('current');
        prevVid.classList.remove('current');
        slot.frontIdx = nextIdx;
        void nextVid.play().catch(() => {});
      };
      nextVid.src = videoUrl;
    } else if (frameUrl) {
      slot.v0.classList.remove('current');
      slot.v1.classList.remove('current');
      slot.v0.pause();
      slot.v1.pause();
      slot.img.onload = () => slot.img.classList.add('current');
      slot.img.src = frameUrl;
      slot.img.classList.add('current');
    }
  }

  function measureExtraRegions() {
    const rects = [];
    for (const slot of companionSlots.values()) {
      const r = slot.el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) {
        rects.push({ x: r.left, y: r.top, width: r.width, height: r.height, cornerRadius: 14 });
      }
    }
    extraHitRegions = rects;
    flushHitRegions();
  }

  function renderMultiPetAndRings(state) {
    if (!state || state.kind === 'quota' || state.kind === 'context') return;
    ensureEnhancements();
    if (!rosterEl) return;

    const mainChar = document.getElementById('character');
    if (mainChar && state.conversationId) {
      const title = state.conversationTitle || state.conversationId.slice(0, 8);
      mainChar.title = `${title} (Gemini-chan) · Double-click to jump · Right-click for menu`;
    }

    // Enrich CTX ring tooltip with offline Cost ($), Speed (tok/s), TTFT, Cache Hit/Drops, and 90d spend
    const ctxRing = document.getElementById('context-ring');
    const a = state.analytics?.primary;
    const r90 = state.analytics?.rolling90d;
    if (ctxRing && a) {
      const parts = [];
      if (a.shortModel) parts.push(a.shortModel);
      if (Number.isFinite(a.costUsd)) parts.push(`$${a.costUsd.toFixed(2)}`);
      if (Number.isFinite(a.avgTps)) parts.push(`${a.avgTps} tok/s` + (a.robustPeakTps ? ` (peak ${a.robustPeakTps})` : ''));
      if (Number.isFinite(a.avgTtftMs)) parts.push(`TTFT ${(a.avgTtftMs / 1000).toFixed(1)}s`);
      if (Number.isFinite(a.cacheHitPercent)) parts.push(`Cache ${a.cacheHitPercent}%` + (a.cacheDropCount ? ` (⚠ ${a.cacheDropCount} drops)` : ''));
      if (Number.isFinite(r90?.costUsd)) parts.push(`90d $${r90.costUsd.toFixed(2)}`);
      ctxRing.title = parts.join(' · ');
    }

    // `state.sessions` is already deduplicated in Rust to exclude `state.conversationId`
    const companions = Array.isArray(state.sessions) ? state.sessions.slice(0, 4) : [];

    // Dynamically shrink pets so all N pets fit inside the original pet space
    const totalPets = Math.min(5, 1 + companions.length);
    document.body.dataset.petCount = String(totalPets);

    const activeIds = new Set(companions.map(c => c.conversationId));
    for (const [id, slot] of companionSlots) {
      if (!activeIds.has(id)) {
        slot.v0.pause();
        slot.v1.pause();
        slot.el.remove();
        companionSlots.delete(id);
      }
    }

    for (const s of companions) {
      let slot = companionSlots.get(s.conversationId);
      if (!slot) {
        const el = document.createElement('button');
        el.type = 'button';
        el.className = 'companion-pet';
        el.title = `Session ${s.label} · Double-click to jump to session`;
        const stage = document.createElement('span');
        stage.className = 'companion-stage';
        const v0 = document.createElement('video');
        const v1 = document.createElement('video');
        const img = document.createElement('img');
        img.alt = '';
        v0.muted = v1.muted = true;
        v0.playsInline = v1.playsInline = true;
        v0.loop = v1.loop = true;
        stage.append(v0, v1, img);

        const pill = document.createElement('span');
        pill.className = 'companion-pill';

        el.append(stage, pill);
        el.addEventListener('click', () => {
          el.classList.add('is-bounce');
          setTimeout(() => el.classList.remove('is-bounce'), 220);
        });
        el.addEventListener('auxclick', ev => {
          if (ev.button === 1) {
            ev.stopPropagation();
            window.pet.dismissSession(s.conversationId);
          }
        });
        el.addEventListener('dblclick', ev => {
          ev.stopPropagation();
          window.pet.jumpSession(s.conversationId);
        });
        el.addEventListener('contextmenu', ev => {
          ev.preventDefault();
          ev.stopPropagation();
          window.pet.menu(s.conversationId);
        });

        rosterEl.appendChild(el);
        slot = { el, stage, v0, v1, img, pill, frontIdx: 0, currentMedia: null };
        companionSlots.set(s.conversationId, slot);
      }
      const scale = Number.isFinite(s.visualScale) ? s.visualScale : 1;
      slot.stage.style.transform = scale !== 1 ? `scale(${scale})` : '';
      slot.stage.style.transformOrigin = 'center bottom';
      const statusText = s.taskDone ? 'Done' : s.isError ? 'Error' : s.state;
      slot.el.title = `${s.label} (${s.petName || 'Pet'} · ${statusText}) · Double-click to jump`;
      slot.el.dataset.busy = String(Boolean(s.isBusy));
      slot.el.dataset.done = String(Boolean(s.taskDone));
      slot.el.dataset.error = String(Boolean(s.isError));
      slot.el.dataset.focused = String(Boolean(s.isFocused));
      slot.pill.textContent = s.taskDone ? '✓' : s.isError ? '!' : '';
      updateCompanionMedia(slot, s.action);
    }

    if (companions.length !== lastSessionCount) {
      lastSessionCount = companions.length;
      requestAnimationFrame(measureExtraRegions);
    } else if (companions.length > 0) {
      measureExtraRegions();
    }
  }

  window.addEventListener('DOMContentLoaded', ensureEnhancements);
})();
