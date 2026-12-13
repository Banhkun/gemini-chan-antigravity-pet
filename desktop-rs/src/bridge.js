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
    menu: () => post('pet:menu')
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

    // Double-click on main pet jumps to its bound session (unless playing with a toy)
    const mainChar = document.getElementById('character');
    if (mainChar) {
      mainChar.addEventListener('dblclick', () => {
        if (!latestState?.toy && latestState?.conversationId) {
          window.pet.jumpSession(latestState.conversationId);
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

    const sessions = Array.isArray(state.sessions) ? state.sessions : [];
    const primaryId = state.conversationId;
    // Companion pets represent all OTHER concurrent sessions beyond the main pet
    const companions = sessions.length > 1
      ? sessions.filter(s => s.conversationId !== primaryId).slice(0, 4)
      : [];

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
        const dot = document.createElement('span');
        dot.className = 'companion-dot';
        const txt = document.createElement('span');
        pill.append(dot, txt);

        const closeBtn = document.createElement('span');
        closeBtn.className = 'companion-close';
        closeBtn.textContent = '×';
        closeBtn.title = 'Dismiss pet from roster';
        closeBtn.addEventListener('click', ev => {
          ev.stopPropagation();
          window.pet.dismissSession(s.conversationId);
        });

        el.append(stage, pill, closeBtn);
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

        rosterEl.appendChild(el);
        slot = { el, v0, v1, img, txt, frontIdx: 0, currentMedia: null };
        companionSlots.set(s.conversationId, slot);
      }
      const statusText = s.taskDone ? '✓ Done' : s.isError ? '! Error' : s.state;
      slot.el.title = `${s.petName || 'Pet'} · ${statusText} (${s.label}) · Double-click to jump · Middle-click to dismiss`;
      slot.el.dataset.busy = String(Boolean(s.isBusy));
      slot.el.dataset.done = String(Boolean(s.taskDone));
      slot.el.dataset.error = String(Boolean(s.isError));
      slot.el.dataset.focused = String(Boolean(s.isFocused));
      slot.txt.textContent = s.taskDone ? `✓ Done · ${s.label}` : `${statusText} · ${s.label}`;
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
