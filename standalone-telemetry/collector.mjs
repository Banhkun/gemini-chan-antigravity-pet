// Standalone Zero-Observer-Effect Telemetry Collector for Gemini-chan.
// - Strictly read-only on ~/.gemini/antigravity/conversations/*.db (PRAGMA query_only=ON)
// - Stat-gated polling (>= 2000ms) on mtimeMs:size of .db + .db-wal
// - Strict Write-Boundary: ONLY writes inside %USERPROFILE%\.antigravity-gemini-chan\
// - Zero hooks, zero CDP, zero network calls, supports Benchmark Freeze flag.

import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { readDatabase } from './database.mjs';
import { contextSnapshot, shortModelName } from './context.mjs';
import { requestEvents, resolveUsageDataDirs } from './analytics.mjs';
import { annotateCacheAnomalies, robustPeakTps } from './dashboard.mjs';
import { estimateCost, offlineRates } from './pricing.mjs';
import { estimateQuotaCapacity, pollAgyQuota } from './quota-client.mjs';

const POLL_INTERVAL_MS = 2000;
const SESSION_WINDOW_MS = 2 * 60 * 60_000;
const ACTIVE_BUSY_MS = 14_000;
const WAITING_SILENCE_MS = 8_000;
const RETENTION_90D_MS = 90 * 24 * 60 * 60_000;
const IS_ONCE_MODE = process.argv.includes('--once');
// Startup blank: only spawn pets for chats that have live activity AFTER collector boot.
const BOOT_AT_MS = IS_ONCE_MODE ? 0 : Date.now();

const home = homedir();
const dataDir = process.env.GEMINI_CHAN_DATA_DIR && process.env.GEMINI_CHAN_DATA_DIR.length > 2
  ? process.env.GEMINI_CHAN_DATA_DIR
  : join(home, '.antigravity-gemini-chan');
const appDataDir = join(home, '.gemini', 'antigravity');
const conversationsDir = join(appDataDir, 'conversations');

const freezeFlagPath = join(dataDir, 'benchmark-freeze.flag');
const stateOutPath = join(dataDir, 'state.json');
const contextOutPath = join(dataDir, 'context-snapshot.json');
const analyticsOutPath = join(dataDir, 'analytics-snapshot.json');
const quotaOutPath = join(dataDir, 'quota-snapshot.json');
const quotaRefreshPath = join(dataDir, 'quota-refresh.json');
const historyCachePath = join(dataDir, 'usage-history-cache.json');
const quotaSamplesPath = join(dataDir, 'quota-samples.json');

mkdirSync(dataDir, { recursive: true });

function readJsonSafe(path) {
  try { return JSON.parse(readFileSync(path, 'utf8')); } catch { return null; }
}

let writeSeq = 0;
function writeJsonAtomic(path, value) {
  mkdirSync(dataDir, { recursive: true });
  const tmp = `${path}.${process.pid}.${writeSeq++}.tmp`;
  try {
    writeFileSync(tmp, JSON.stringify(value));
    renameSync(tmp, path);
  } catch {
    try { unlinkSync(tmp); } catch {}
    try { writeFileSync(path, JSON.stringify(value)); } catch {}
  }
}

function statSignature(dbPath) {
  let sig = '';
  for (const suffix of ['', '-wal']) {
    const p = dbPath + suffix;
    try {
      const st = statSync(p);
      sig += `${suffix}:${Math.trunc(st.mtimeMs)}:${st.size};`;
    } catch {}
  }
  return sig;
}

const dbSigCache = new Map();     // dbPath -> signature
const dbParsedCache = new Map();  // dbPath -> { db, events, costUsd, mtimeMs }
let lastQuotaRefreshId = null;
let lastQuotaSnapshot = readJsonSafe(quotaOutPath);

function inspectConversationDb(baseDir, id, dbPath) {
  const sig = statSignature(dbPath);
  if (!sig) return null;
  if (dbSigCache.get(dbPath) === sig && dbParsedCache.has(dbPath)) {
    return dbParsedCache.get(dbPath);
  }
  let mtimeMs = 0;
  try {
    mtimeMs = statSync(dbPath).mtimeMs;
    try { mtimeMs = Math.max(mtimeMs, statSync(dbPath + '-wal').mtimeMs); } catch {}
  } catch { return null; }

  const db = readDatabase(baseDir, id);
  if (!db) return null;
  const events = requestEvents(db, id);
  let costUsd = 0;
  for (const ev of events) {
    const c = estimateCost(ev, offlineRates);
    if (Number.isFinite(c)) {
      ev.costUsd = c;
      costUsd += c;
    }
  }
  const entry = { id, db, events, costUsd, mtimeMs };
  dbSigCache.set(dbPath, sig);
  dbParsedCache.set(dbPath, entry);
  return entry;
}

function buildFourBuckets(ctx) {
  const groups = Array.isArray(ctx?.categories) ? ctx.categories : [];
  let system = 0;
  let tools = 0;
  let messages = 0;
  let replies = 0;
  for (const g of groups) {
    if (g.tone === 'free') continue;
    const label = String(g.label || '').toLowerCase();
    const tok = Math.max(0, Number(g.tokens || 0));
    if (label.includes('system') || label.includes('skill') || label.includes('rule') || label.includes('prompt')) {
      system += tok;
    } else if (label.includes('tool') || label.includes('mcp') || label.includes('function')) {
      tools += tok;
    } else if (label.includes('assistant') || label.includes('reply') || label.includes('output')) {
      replies += tok;
    } else {
      messages += tok;
    }
  }
  return [
    { key: 'system', label: 'System', tokens: system },
    { key: 'tools', label: 'Tools', tokens: tools },
    { key: 'messages', label: 'Messages', tokens: messages },
    { key: 'replies', label: 'Replies', tokens: replies }
  ].filter(b => b.tokens > 0);
}

function summarizeSession(entry) {
  const events = entry.events || [];
  let inputTokens = 0;
  let cacheReadTokens = 0;
  let outputTokens = 0;
  let thinkingTokens = 0;
  let responseTokens = 0;
  let retries = 0;
  let errorCount = 0;
  let cacheDropCount = 0;
  let prevHit = null;

  for (const ev of events) {
    inputTokens += ev.inputTokens || 0;
    cacheReadTokens += ev.cacheReadTokens || 0;
    outputTokens += ev.outputTokens || 0;
    thinkingTokens += ev.thinkingTokens || 0;
    responseTokens += ev.responseTokens || 0;
    retries += ev.retries || 0;
    if (ev.status === 'error') errorCount++;
    if (ev.cacheHitPercent != null) {
      if (prevHit != null && prevHit >= 60 && prevHit - ev.cacheHitPercent >= 25) {
        cacheDropCount++;
      }
      prevHit = ev.cacheHitPercent;
    }
  }

  const annotated = annotateCacheAnomalies(events);
  const annotatedList = Array.isArray(annotated) ? annotated : (annotated?.requests || []);
  const anomalyDrops = annotatedList.filter(ev => ev.cacheAnomaly || ev.cacheDrop).length;
  cacheDropCount = Math.max(cacheDropCount, anomalyDrops);
  const ttfts = events.map(ev => ev.ttftMs).filter(v => Number.isFinite(v) && v > 0);
  const avgTtftMs = ttfts.length ? Math.round(ttfts.reduce((a, b) => a + b, 0) / ttfts.length) : null;
  const tpsList = events.map(ev => ev.tps).filter(v => Number.isFinite(v) && v > 0);
  const avgTps = tpsList.length ? Number((tpsList.reduce((a, b) => a + b, 0) / tpsList.length).toFixed(1)) : null;
  const peak = robustPeakTps(events);
  const peakTps = Number.isFinite(peak?.peakTps ?? peak) ? Number((peak?.peakTps ?? peak).toFixed(1)) : null;

  const totalIn = inputTokens + cacheReadTokens;
  const cacheHitPercent = totalIn > 0 ? Number((cacheReadTokens / totalIn * 100).toFixed(1)) : null;
  const lastGen = entry.db?.generations?.at(-1) || null;
  const ctx = contextSnapshot(lastGen, 0, entry.db?.latestCheckpoint || null);
  const model = lastGen?.modelName || events.at(-1)?.model || '';

  const limitTokens = ctx.maxTokens || ctx.reportedMaxTokens || 512_000;
  const usedPct = ctx.usedPercent != null
    ? ctx.usedPercent
    : (limitTokens > 0 ? Number((ctx.usedTokens / limitTokens * 100).toFixed(1)) : 0);
  const fourBuckets = buildFourBuckets(ctx);
  const buckets = {
    messages: { tokens: 0, pct: 0 },
    replies: { tokens: 0, pct: 0 },
    tools: { tokens: 0, pct: 0 },
    system: { tokens: 0, pct: 0 }
  };
  for (const b of fourBuckets) {
    if (buckets[b.key]) {
      buckets[b.key] = {
        tokens: b.tokens,
        pct: ctx.usedTokens > 0 ? Number((b.tokens / ctx.usedTokens * 100).toFixed(1)) : 0
      };
    }
  }
  const tone = ctx.usedTokens > 300_000 || usedPct > 70 ? 'high'
    : ctx.usedTokens >= 150_000 || usedPct >= 40 ? 'warm' : 'cool';

  return {
    conversationId: entry.id,
    model,
    shortModel: shortModelName(model),
    updatedAt: Math.trunc(entry.mtimeMs),
    requestCount: events.length,
    inputTokens,
    cacheReadTokens,
    outputTokens,
    thinkingTokens,
    responseTokens,
    cacheHitPercent,
    costUsd: Number(entry.costUsd.toFixed(6)),
    avgTtftMs,
    avgTps,
    robustPeakTps: peakTps,
    retries,
    errorCount,
    cacheDropCount,
    context: {
      available: ctx.usedTokens > 0,
      usedTokens: ctx.usedTokens,
      contextLimit: limitTokens,
      limitTokens,
      freeTokens: Math.max(0, limitTokens - ctx.usedTokens),
      usedPct,
      usedPercent: usedPct,
      tone,
      cacheHitRate: cacheHitPercent ?? 0,
      source: ctx.source,
      model: shortModelName(model),
      modelLabel: model || shortModelName(model),
      buckets,
      categories: fourBuckets,
      rawCategories: ctx.categories
    }
  };
}

function scanAllRecentConversations(now) {
  const dirs = resolveUsageDataDirs(appDataDir);
  const recentEntries = [];
  let rolling90dCostUsd = 0;
  let rolling90dTokens = 0;
  let rolling90dRequests = 0;
  let cycle5hCostUsd = 0;
  let cycle5hTokens = 0;

  for (const baseDir of dirs) {
    const convDir = join(baseDir, 'conversations');
    if (!existsSync(convDir)) continue;
    let files;
    try { files = readdirSync(convDir).filter(f => f.endsWith('.db')); } catch { continue; }
    for (const file of files) {
      const dbPath = join(convDir, file);
      let mtimeMs = 0;
      try {
        mtimeMs = statSync(dbPath).mtimeMs;
        try { mtimeMs = Math.max(mtimeMs, statSync(dbPath + '-wal').mtimeMs); } catch {}
      } catch { continue; }
      if (now - mtimeMs > RETENTION_90D_MS) continue;
      const id = file.slice(0, -3);
      // Only parse sessions modified within 90d; keep stat cache warm so idle scans are 0 SQLite queries.
      const entry = inspectConversationDb(baseDir, id, dbPath);
      if (!entry) continue;
      rolling90dCostUsd += entry.costUsd;
      rolling90dRequests += entry.events.length;
      for (const ev of entry.events) {
        const toks = (ev.inputTokens || 0) + (ev.cacheReadTokens || 0) + (ev.outputTokens || 0);
        rolling90dTokens += toks;
        if (ev.timestampMs && now - ev.timestampMs <= 5 * 60 * 60_000) {
          cycle5hCostUsd += ev.costUsd || 0;
          cycle5hTokens += toks;
        }
      }
      if (baseDir === appDataDir && mtimeMs >= BOOT_AT_MS && now - mtimeMs < SESSION_WINDOW_MS) {
        recentEntries.push(entry);
      }
    }
  }

  recentEntries.sort((a, b) => b.mtimeMs - a.mtimeMs);
  return {
    recentEntries: recentEntries.slice(0, 3),
    rolling90d: {
      costUsd: Number(rolling90dCostUsd.toFixed(4)),
      totalTokens: rolling90dTokens,
      requests: rolling90dRequests
    },
    cycle5h: {
      costUsd: Number(cycle5hCostUsd.toFixed(4)),
      totalTokens: cycle5hTokens
    }
  };
}

function deriveStateFromDb(entry, summary, now) {
  const age = now - entry.mtimeMs;
  const db = entry.db;
  const lastEv = entry.events.at(-1);
  const lastStep = db?.lastStep || null;
  const lastStepUnfinished = Boolean(lastStep && !Number.isFinite(lastStep.completedMs) && !Number.isFinite(lastStep.finishedMs));
  const isWaiting = Boolean(
    db?.hasWaitingStep === true ||
    ((db?.hasRunningStep || db?.hasPendingStep) && lastStepUnfinished && age >= WAITING_SILENCE_MS && age < 30 * 60_000)
  );
  const isError = !isWaiting && ((lastEv?.status === 'error' || lastStep?.status === 4) && age < 15_000);
  const isBusy = !isWaiting && !isError && (db?.hasRunningStep || db?.hasPendingStep || age < ACTIVE_BUSY_MS);
  return {
    conversationId: entry.id,
    event: isWaiting ? 'WaitingForInput' : isBusy ? 'PreInvocation' : 'Stop',
    state: isWaiting ? 'waiting' : isError ? 'error' : isBusy ? 'coding' : 'done',
    isWaiting,
    tool: null,
    updatedAt: Math.trunc(entry.mtimeMs),
    eventId: `db:${entry.id}:${Math.trunc(entry.mtimeMs)}`,
    turnId: isBusy ? `turn:${Math.trunc(entry.mtimeMs)}` : null,
    until: !isWaiting && !isBusy && !isError && age < 20_000 ? Math.trunc(entry.mtimeMs) + 6000 : null,
    errorUntil: isError ? Math.trunc(entry.mtimeMs) + 6000 : null,
    recoveryUntil: null,
    welcome: false
  };
}

async function runCycle({ forceQuota = false, skipQuota = false } = {}) {
  if (existsSync(freezeFlagPath)) return;
  const now = Date.now();
  const { recentEntries, rolling90d, cycle5h } = scanAllRecentConversations(now);
  const summaries = recentEntries.map(summarizeSession);
  const primary = summaries[0] || null;

  // 1. Write standalone state.json (zero Antigravity hooks needed!)
  const sessionsObj = {};
  for (let i = 0; i < recentEntries.length; i++) {
    const e = recentEntries[i];
    sessionsObj[e.id] = deriveStateFromDb(e, summaries[i], now);
  }
  writeJsonAtomic(stateOutPath, {
    latestConversationId: primary?.conversationId ?? null,
    source: 'standalone-sqlite',
    updatedAt: now,
    sessions: sessionsObj
  });

  // 2. Write ground-truth context-snapshot.json (clear on blank startup so no stale ring appears)
  if (primary) {
    writeJsonAtomic(contextOutPath, {
      updatedAt: now,
      appDataDir,
      activity: primary.updatedAt,
      context: {
        ...primary.context,
        conversationId: primary.conversationId,
        etag: `db:${primary.conversationId}:${primary.updatedAt}`
      }
    });
  } else {
    writeJsonAtomic(contextOutPath, {
      updatedAt: now,
      appDataDir,
      activity: 0,
      context: null
    });
  }

  // 3. Poll Quota CLI (only `agy usage --json`, min 90s interval or manual refresh)
  const refreshReq = readJsonSafe(quotaRefreshPath);
  const manualRefresh = Boolean(
    refreshReq?.id && refreshReq.id !== lastQuotaRefreshId && now - (refreshReq.requestedAt || 0) < 30_000
  );
  if (manualRefresh) lastQuotaRefreshId = refreshReq.id;

  const freshQuota = skipQuota ? null : await pollAgyQuota({ force: forceQuota || manualRefresh, minIntervalMs: 90_000 });
  if (freshQuota?.available) {
    const capacity = estimateQuotaCapacity(freshQuota, cycle5h.costUsd, cycle5h.totalTokens);
    lastQuotaSnapshot = {
      updatedAt: now,
      quotaUpdatedAt: now,
      quota: freshQuota,
      capacity
    };
    writeJsonAtomic(quotaOutPath, lastQuotaSnapshot);
    const samples = readJsonSafe(quotaSamplesPath) || [];
    samples.push({ at: now, windows: freshQuota.windows, cycle5hCostUsd: cycle5h.costUsd });
    writeJsonAtomic(quotaSamplesPath, samples.slice(-200));
  }

  // 4. Write deep analytics-snapshot.json + 90-day usage-history-cache.json
  writeJsonAtomic(analyticsOutPath, {
    updatedAt: now,
    primary,
    sessions: summaries,
    rolling90d,
    cycle5h,
    quotaCapacity: lastQuotaSnapshot?.capacity ?? null
  });
  writeJsonAtomic(historyCachePath, { updatedAt: now, rolling90d, sessionCount: summaries.length });
}

const once = process.argv.includes('--once');
const hostPid = Number(process.env.GEMINI_CHAN_HOST_PID || 0);

function hostAlive() {
  if (!hostPid) return true;
  try { process.kill(hostPid, 0); return true; } catch { return false; }
}

if (once) {
  await runCycle({ forceQuota: false, skipQuota: !process.argv.includes('--quota') });
  process.exit(0);
} else {
  await runCycle({ forceQuota: true });
  setInterval(async () => {
    if (!hostAlive()) process.exit(0);
    try { await runCycle(); } catch {}
  }, POLL_INTERVAL_MS);
}
