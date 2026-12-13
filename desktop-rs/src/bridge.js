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
    if (channel === 'pet:stop-voice') {
      window.__petVoiceBus?.stopAll();
      return;
    }
    if (channel === 'pet:ghost') {
      document.body?.classList.toggle('is-ghost', Boolean(data));
      return;
    }
    if (channel === 'pet:update') {
      latestState = data;
      if (!data?.sfxEnabled) {
        window.__petVoiceBus?.stopAll();
      } else {
        window.__petVoiceBus?.refreshVolumes();
      }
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
      mainChar.addEventListener('auxclick', ev => {
        if (ev.button === 1 && latestState?.conversationId) {
          ev.stopPropagation();
          window.pet.dismissSession(latestState.conversationId);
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

  // Layered multi-pet voice bus: all pets can talk simultaneously with per-pet shuffle-bag
  // cycling and layered volume (main = 100%, companion 1 = 50%, companion 2 = 25% of sfxVolume).
  const voicePools = new Map();
  const petLastVoiceAt = new Map();
  const activePetAudio = new Map();

  function nextFromPool(poolKey, urls) {
    if (!Array.isArray(urls) || urls.length === 0) return null;
    if (urls.length === 1) return urls[0];
    let bag = voicePools.get(poolKey);
    if (!bag || bag.queue.length === 0) {
      const shuffled = urls.slice();
      for (let i = shuffled.length - 1; i > 0; i--) {
        const j = Math.floor(Math.random() * (i + 1));
        [shuffled[i], shuffled[j]] = [shuffled[j], shuffled[i]];
      }
      if (bag && bag.last && shuffled[0] === bag.last && shuffled.length > 1) {
        [shuffled[0], shuffled[shuffled.length - 1]] = [shuffled[shuffled.length - 1], shuffled[0]];
      }
      bag = { queue: shuffled, last: bag?.last ?? null };
      voicePools.set(poolKey, bag);
    }
    const next = bag.queue.shift();
    bag.last = next;
    return next;
  }

  function masterVolume() {
    const v = Number(latestState?.sfxVolume);
    return Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0.7;
  }

  window.__petVoiceBus = {
    play({ petKey, actionId, voices, force = false, urgent = false, volume = 1.0 }) {
      if (!latestState?.sfxEnabled || !Array.isArray(voices) || voices.length === 0) return;
      const now = performance.now();
      if (!force) {
        const petPrev = petLastVoiceAt.get(petKey) || 0;
        if (!urgent && now - petPrev < 4500) return;
        if (urgent && now - petPrev < 1200) return;
      }
      const prev = activePetAudio.get(petKey);
      if (prev) {
        try { prev.audio.pause(); } catch {}
        activePetAudio.delete(petKey);
      }
      const url = nextFromPool(`${petKey}:${actionId}`, voices);
      if (!url) return;
      petLastVoiceAt.set(petKey, now);
      try {
        const audio = new Audio(url);
        audio.volume = Math.min(1, Math.max(0, masterVolume() * volume));
        activePetAudio.set(petKey, { audio, relVolume: volume });
        const cleanup = () => {
          const entry = activePetAudio.get(petKey);
          if (entry && entry.audio === audio) activePetAudio.delete(petKey);
        };
        audio.addEventListener('ended', cleanup, { once: true });
        audio.addEventListener('error', cleanup, { once: true });
        audio.play().catch(cleanup);
      } catch {}
    },
    setLayerVolume(petKey, volume) {
      const entry = activePetAudio.get(petKey);
      if (entry) {
        entry.relVolume = volume;
        entry.audio.volume = Math.min(1, Math.max(0, masterVolume() * volume));
      }
    },
    refreshVolumes() {
      const mv = masterVolume();
      for (const entry of activePetAudio.values()) {
        entry.audio.volume = Math.min(1, Math.max(0, mv * entry.relVolume));
      }
    },
    stopPet(petKey) {
      const entry = activePetAudio.get(petKey);
      if (entry) {
        try { entry.audio.pause(); } catch {}
        activePetAudio.delete(petKey);
      }
    },
    stopAll() {
      for (const entry of activePetAudio.values()) {
        try { entry.audio.pause(); } catch {}
      }
      activePetAudio.clear();
    }
  };

  function playCompanionVoice(slot, conversationId, actionId, voices, force = false, urgent = false, layerIndex = 0) {
    const layerScale = layerIndex === 0 ? 0.5 : 0.25;
    window.__petVoiceBus.play({
      petKey: `companion:${conversationId}`,
      actionId: actionId || 'idle',
      voices,
      force,
      urgent,
      volume: layerScale
    });
  }

  function renderMultiPetAndRings(state) {
    if (!state || state.kind === 'quota' || state.kind === 'context') return;
    ensureEnhancements();
    if (!rosterEl) return;

    const mainChar = document.getElementById('character');
    if (mainChar) {
      if (state.conversationId) {
        const title = state.conversationTitle || state.conversationId.slice(0, 8);
        const waitHint = state.isWaiting ? ' | Waiting for input' : '';
        mainChar.title = `${title} (Gemini-chan${waitHint}) | Double-click to jump | Right-click for menu`;
      }
      let mainPill = document.getElementById('main-waiting-pill');
      if (!mainPill) {
        mainPill = document.createElement('span');
        mainPill.id = 'main-waiting-pill';
        mainPill.className = 'main-waiting-pill';
        mainPill.textContent = '?';
        mainChar.appendChild(mainPill);
      }
      mainPill.hidden = !state.isWaiting;
    }

    // Enrich CTX ring tooltip + click report card with offline Cost ($), Speed (tok/s), TTFT, Cache Hit/Drops, and 90d spend
    const ctxRing = document.getElementById('context-ring');
    const allAnalytics = Array.isArray(state.analytics?.sessions) ? state.analytics.sessions : [];
    const a = (state.conversationId && allAnalytics.find(x => x.conversationId === state.conversationId)) || state.analytics?.primary;
    const r90 = state.analytics?.rolling90d;
    const fmtTok = n => !Number.isFinite(n) ? '0' : n >= 1e6 ? (n / 1e6).toFixed(2) + 'M' : n >= 1e3 ? (n / 1e3).toFixed(1) + 'k' : String(Math.round(n));
    if (ctxRing && a) {
      const parts = [];
      if (a.shortModel) parts.push(a.shortModel);
      if (Number.isFinite(a.costUsd)) parts.push(`$${a.costUsd.toFixed(2)}`);
      if (Number.isFinite(a.avgTps)) parts.push(`${a.avgTps} tok/s` + (a.robustPeakTps ? ` (peak ${a.robustPeakTps})` : ''));
      if (Number.isFinite(a.avgTtftMs)) parts.push(`TTFT ${(a.avgTtftMs / 1000).toFixed(1)}s`);
      if (Number.isFinite(a.cacheHitPercent)) parts.push(`Cache ${a.cacheHitPercent}%` + (a.cacheDropCount ? ` (⚠ ${a.cacheDropCount} drops)` : ''));
      if (Number.isFinite(r90?.costUsd)) parts.push(`90d $${r90.costUsd.toFixed(2)}`);
      ctxRing.title = parts.join(' | ');

      const hud = document.getElementById('context-hud');
      if (hud) {
        let tel = document.getElementById('context-report-telemetry');
        if (!tel) {
          tel = document.createElement('div');
          tel.id = 'context-report-telemetry';
          tel.style.cssText = 'margin-top:6px;padding-top:6px;border-top:1px solid rgba(148,163,184,0.22);font-size:10.5px;line-height:1.45;color:#cbd5e1;display:grid;gap:2px;';
          hud.appendChild(tel);
        }
        const line1 = `In ${fmtTok(a.inputTokens)} | Cache ${fmtTok(a.cacheReadTokens)} | Out ${fmtTok(a.outputTokens)}` +
          (a.thinkingTokens > 0 ? ` (Think ${fmtTok(a.thinkingTokens)})` : '');
        const speedBits = [];
        if (Number.isFinite(a.avgTps)) speedBits.push(`${a.avgTps} tok/s` + (a.robustPeakTps ? ` (peak ${a.robustPeakTps})` : ''));
        if (Number.isFinite(a.avgTtftMs)) speedBits.push(`TTFT ${(a.avgTtftMs / 1000).toFixed(1)}s`);
        if (a.cacheDropCount) speedBits.push(`⚠ ${a.cacheDropCount} cache drops`);
        const costBits = [];
        if (Number.isFinite(a.costUsd)) costBits.push(`Session $${a.costUsd.toFixed(2)}`);
        if (Number.isFinite(r90?.costUsd)) costBits.push(`90d $${r90.costUsd.toFixed(2)} (${r90.requests || 0} req)`);
        tel.textContent = '';
        for (const text of [line1, speedBits.join(' | '), costBits.join(' | ')].filter(Boolean)) {
          const row = document.createElement('div');
          row.textContent = text;
          tel.appendChild(row);
        }
      }
    }

    // `state.sessions` is already deduplicated in Rust to exclude `state.conversationId` (max 2 companions => 3 total chats)
    const companions = Array.isArray(state.sessions) ? state.sessions.slice(0, 2) : [];
    const analyticsById = new Map(
      (Array.isArray(state.analytics?.sessions) ? state.analytics.sessions : [])
        .map(item => [item.conversationId, item])
    );

    // Dynamically shrink pets so all N pets fit inside the original pet space
    const totalPets = Math.min(3, 1 + companions.length);
    document.body.dataset.petCount = String(totalPets);

    const activeIds = new Set(companions.map(c => c.conversationId));
    for (const [id, slot] of companionSlots) {
      if (!activeIds.has(id)) {
        slot.v0.pause();
        slot.v1.pause();
        window.__petVoiceBus.stopPet(`companion:${id}`);
        slot.el.remove();
        companionSlots.delete(id);
      }
    }

    for (let layerIdx = 0; layerIdx < companions.length; layerIdx++) {
      const s = companions[layerIdx];
      let slot = companionSlots.get(s.conversationId);
      if (!slot) {
        const el = document.createElement('button');
        el.type = 'button';
        el.className = 'companion-pet';
        el.title = `Session ${s.label} | Double-click to jump to session`;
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

        const ctxBadge = document.createElement('span');
        ctxBadge.className = 'companion-ctx-ring';
        ctxBadge.hidden = true;
        const svgNS = 'http://www.w3.org/2000/svg';
        const svg = document.createElementNS(svgNS, 'svg');
        svg.setAttribute('viewBox', '0 0 36 36');
        const cTrack = document.createElementNS(svgNS, 'circle');
        cTrack.setAttribute('class', 'c-track');
        cTrack.setAttribute('cx', '18');
        cTrack.setAttribute('cy', '18');
        cTrack.setAttribute('r', '14');
        const cProg = document.createElementNS(svgNS, 'circle');
        cProg.setAttribute('class', 'c-prog');
        cProg.setAttribute('cx', '18');
        cProg.setAttribute('cy', '18');
        cProg.setAttribute('r', '14');
        cProg.setAttribute('pathLength', '100');
        cProg.setAttribute('stroke-dasharray', '0 100');
        svg.append(cTrack, cProg);
        const cVal = document.createElement('span');
        cVal.className = 'c-val';
        ctxBadge.append(svg, cVal);

        el.append(stage, pill, ctxBadge);
        el.addEventListener('click', () => {
          el.classList.add('is-bounce');
          setTimeout(() => el.classList.remove('is-bounce'), 220);
          playCompanionVoice(slot, s.conversationId, slot.lastActionId, slot.lastVoices, true, true, slot.layerIdx ?? 0);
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
        slot = { el, stage, v0, v1, img, pill, ctxBadge, cProg, cVal, frontIdx: 0, currentMedia: null, lastActionId: undefined, lastVoices: null };
        companionSlots.set(s.conversationId, slot);
      }
      slot.layerIdx = layerIdx;
      window.__petVoiceBus.setLayerVolume(`companion:${s.conversationId}`, layerIdx === 0 ? 0.5 : 0.25);
      slot.lastVoices = s.action?.voices || null;
      if (slot.lastActionId !== undefined && slot.lastActionId !== s.action?.id) {
        const urgent = s.action?.id === 'done' || s.action?.id === 'error' || s.action?.id === 'low_quota';
        playCompanionVoice(slot, s.conversationId, s.action?.id, slot.lastVoices, false, urgent, layerIdx);
      }
      slot.lastActionId = s.action?.id;
      const scale = Number.isFinite(s.visualScale) ? s.visualScale : 1;
      slot.stage.style.transform = scale !== 1 ? `scale(${scale})` : '';
      slot.stage.style.transformOrigin = 'center bottom';
      const statusText = s.isWaiting ? 'Waiting for input' : s.taskDone ? 'Done' : s.isError ? 'Error' : s.state;
      slot.el.title = `${s.label} (${s.petName || 'Pet'} | ${statusText}) | Double-click to jump`;
      slot.el.dataset.busy = String(Boolean(s.isBusy));
      slot.el.dataset.waiting = String(Boolean(s.isWaiting));
      slot.el.dataset.done = String(Boolean(s.taskDone));
      slot.el.dataset.error = String(Boolean(s.isError));
      slot.el.dataset.focused = String(Boolean(s.isFocused));
      slot.pill.textContent = s.isWaiting ? '?' : s.taskDone ? '✓' : s.isError ? '!' : '';

      const sa = analyticsById.get(s.conversationId);
      const sctx = sa?.context;
      if (state.showContext && sctx && sctx.usedTokens > 0) {
        const pct = Number.isFinite(sctx.usedPct) ? sctx.usedPct : (sctx.usedPercent ?? 0);
        const arc = Math.min(100, Math.max(3, pct));
        slot.ctxBadge.hidden = false;
        slot.ctxBadge.dataset.tone = sctx.tone || (pct > 70 ? 'high' : pct >= 40 ? 'warm' : 'cool');
        slot.cProg.setAttribute('stroke-dasharray', `${arc.toFixed(1)} 100`);
        slot.cVal.textContent = '';
        const pctSpan = document.createElement('span');
        pctSpan.textContent = `${Math.round(pct)}%`;
        const sub = document.createElement('small');
        sub.textContent = 'CTX';
        slot.cVal.append(pctSpan, sub);
        const tip = [
          sa.shortModel || sctx.model,
          `${fmtTok(sctx.usedTokens)} / ${fmtTok(sctx.contextLimit || sctx.limitTokens)} (${pct.toFixed(1)}%)`,
          Number.isFinite(sa.costUsd) ? `$${sa.costUsd.toFixed(2)}` : '',
          Number.isFinite(sa.avgTps) ? `${sa.avgTps} tok/s` : '',
          Number.isFinite(sa.cacheHitPercent) ? `Cache ${sa.cacheHitPercent}%` : ''
        ].filter(Boolean).join(' | ');
        slot.ctxBadge.title = tip;
      } else {
        slot.ctxBadge.hidden = true;
      }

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
