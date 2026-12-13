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

    const style = document.createElement('style');
    style.textContent = `
      /* Compact mini rings tucked neatly beside the main pet */
      body[data-role="character"] .rings {
        position: fixed;
        right: 12px;
        bottom: 10px;
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 6px;
        z-index: 25;
        pointer-events: none;
      }
      body[data-role="character"] .rings .meter {
        position: static !important;
        left: auto !important;
        top: auto !important;
        transform: none !important;
        width: 36px !important;
        height: 36px !important;
        min-width: 36px !important;
        min-height: 36px !important;
        pointer-events: auto;
        opacity: 0.92;
        transition: transform 0.16s ease, opacity 0.16s ease;
      }
      body[data-role="character"] .rings .meter:hover {
        transform: scale(1.12) !important;
        opacity: 1;
      }
      body[data-role="character"] .rings .meter .meter-center {
        font-size: 9px !important;
        line-height: 1 !important;
      }
      body[data-role="character"] .rings .meter .meter-center small {
        font-size: 6.5px !important;
        margin-top: 1px !important;
      }
      body[data-role="character"] .rings .quota-label {
        display: none !important;
      }

      /* Multi-session companion pet strip */
      #session-roster {
        position: fixed;
        left: 8px;
        bottom: 6px;
        display: flex;
        flex-direction: row-reverse;
        align-items: flex-end;
        gap: 4px;
        z-index: 15;
        pointer-events: none;
      }
      .companion-pet {
        position: relative;
        width: 138px;
        height: 162px;
        border: none;
        background: transparent;
        padding: 0;
        cursor: pointer;
        pointer-events: auto;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: flex-end;
        transition: transform 0.16s ease;
      }
      .companion-pet:hover {
        transform: translateY(-4px) scale(1.04);
      }
      .companion-pet.is-bounce {
        transform: translateY(-10px) scale(1.06);
      }
      .companion-stage {
        position: relative;
        width: 136px;
        height: 136px;
        overflow: hidden;
        pointer-events: none;
      }
      .companion-stage video,
      .companion-stage img {
        position: absolute;
        inset: 0;
        width: 100%;
        height: 100%;
        object-fit: contain;
        opacity: 0;
        transition: opacity 0.14s ease;
      }
      .companion-stage video.current,
      .companion-stage img.current {
        opacity: 1;
      }
      .companion-pill {
        margin-top: -6px;
        padding: 2px 7px;
        border-radius: 999px;
        background: rgba(18, 22, 34, 0.84);
        border: 1px solid rgba(168, 130, 235, 0.48);
        color: #eef1ff;
        font: 600 10px/1.3 system-ui, -apple-system, sans-serif;
        display: inline-flex;
        align-items: center;
        gap: 4px;
        max-width: 126px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        box-shadow: 0 2px 8px rgba(0, 0, 0, 0.28);
      }
      .companion-dot {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        flex-shrink: 0;
        background: #94a3b8;
      }
      .companion-pet[data-busy="true"] .companion-dot {
        background: #38bdf8;
        box-shadow: 0 0 6px #38bdf8;
      }
      .companion-pet[data-error="true"] .companion-dot {
        background: #f43f5e;
        box-shadow: 0 0 6px #f43f5e;
      }
      .companion-pet[data-focused="true"] .companion-pill {
        border-color: #c084fc;
        background: rgba(36, 26, 58, 0.92);
      }
    `;
    document.head.appendChild(style);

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

        el.append(stage, pill);
        el.addEventListener('click', () => {
          el.classList.add('is-bounce');
          setTimeout(() => el.classList.remove('is-bounce'), 220);
        });
        el.addEventListener('dblclick', ev => {
          ev.stopPropagation();
          window.pet.jumpSession(s.conversationId);
        });

        rosterEl.appendChild(el);
        slot = { el, v0, v1, img, txt, frontIdx: 0, currentMedia: null };
        companionSlots.set(s.conversationId, slot);
      }
      slot.el.title = `${s.petName || 'Pet'} · ${s.state} (${s.label}) · Double-click to jump to session`;
      slot.el.dataset.busy = String(Boolean(s.isBusy));
      slot.el.dataset.error = String(Boolean(s.isError));
      slot.el.dataset.focused = String(Boolean(s.isFocused));
      slot.txt.textContent = `${s.state} · ${s.label}`;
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
