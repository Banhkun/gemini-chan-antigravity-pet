// Offline-only pricing table ported from agy-powertools (zero network calls).
const verifiedAt = '2026-11-19';

// Official Standard API prices, USD per million tokens. Output includes thinking.
export const baseline = [
  { model: 'gemini-4-carbon', input: 2, cache: 0.1, output: 10, until: '2026-12-01', next: { input: 4, cache: 0.2, output: 20 } },
  { model: 'gemini-4-argon', input: 2, cache: 0.1, output: 10, until: '2026-12-01', next: { input: 4, cache: 0.2, output: 20 } },
  { model: 'gemini-4-neon', input: 3, cache: 0.15, output: 15 },
  { model: 'gemini-4-hydrogen', input: 1.5, cache: 0.075, output: 7.5 },
  { model: 'gemini-3.8-flash', input: 0.3, cache: 0.03, output: 2.5 },
  { model: 'gemini-3.7-flash', input: 0.3, cache: 0.03, output: 2.5 },
  { model: 'gemini-3.6-flash', input: 0.3, cache: 0.03, output: 2.5 },
  { model: 'gemini-3.5-flash', input: 0.3, cache: 0.03, output: 2.5 },
  { model: 'gemini-3.1-pro', input: 2, cache: 0.2, output: 12 }
].map(r => ({ ...r, verifiedAt }));

export const partnerBaseline = [
  { model: 'claude-opus-5-5', input: 4, output: 20, cache: 0.2, cacheWrite: 5, cacheWriteTtl: '5m' },
  { model: 'claude-sonnet-5-5', input: 2, output: 10, cache: 0.1, cacheWrite: 2.5, cacheWriteTtl: '5m' },
  { model: 'claude-opus-4-6', input: 15, output: 75, cache: 1.5 },
  { model: 'claude-sonnet-4-6', input: 3, output: 15, cache: 0.3 }
].map(r => ({ ...r, verifiedAt }));

export const offlineRates = [...baseline, ...partnerBaseline];

export function modelKey(label) {
  return String(label || '')
    .toLowerCase()
    .replace(/\([^)]*\)/g, '')
    .trim()
    .replace(/\s+/g, '-')
    .replace(/(claude-(?:opus|sonnet|haiku)-\d+)\.(\d+)/, '$1-$2');
}

function pricingKey(request) {
  const raw = String(request?.model || '').trim();
  if (/orchestrator/i.test(raw)) {
    if (request?.role === 'execution' && /^orchestrator\b/i.test(raw)) return 'gemini-4-hydrogen';
    const claude = raw.match(/claude[\s-]*(opus|sonnet|haiku)[\s-]*(\d+)[.-](\d+)/i);
    if (claude) return `claude-${claude[1].toLowerCase()}-${claude[2]}-${claude[3]}`;
    const gFlash = raw.match(/gemini[\s-]*(\d+(?:\.\d+)?)[\s-]*flash/i);
    if (gFlash) return `gemini-${gFlash[1]}-flash`;
    if (/hydrogen/i.test(raw)) return 'gemini-4-hydrogen';
    if (/neon/i.test(raw)) return 'gemini-4-neon';
    if (/argon/i.test(raw)) return 'gemini-4-argon';
    if (/carbon/i.test(raw)) return 'gemini-4-carbon';
    if (request?.role === 'execution') return 'gemini-4-hydrogen';
    return 'gemini-4-carbon';
  }
  return modelKey(raw);
}

export function resolveRate(rate, { pricingMode = 'promo', date } = {}) {
  if (!rate) return null;
  const day = date || new Date().toISOString().slice(0, 10);
  const hasScheduled = Boolean(rate.until && rate.next);
  const standard = hasScheduled ? rate.next : rate;
  const promoActive = Boolean(hasScheduled && day < rate.until);
  const active = pricingMode === 'standard' ? standard : (hasScheduled && day >= rate.until ? rate.next : rate);
  return { active, standard, promo: hasScheduled ? rate : null, hasScheduled, promoActive, until: rate.until || null };
}

export function estimateCost(request, rates = offlineRates, options = {}) {
  const key = pricingKey(request);
  const rate = rates.find(r => key === r.model || key.startsWith(r.model + '-'));
  if (!rate) return null;
  const date = request.timestampMs
    ? new Date(request.timestampMs).toISOString().slice(0, 10)
    : new Date().toISOString().slice(0, 10);
  const pricingMode = options?.pricingMode === 'standard' ? 'standard' : 'promo';
  const resolved = resolveRate(rate, { pricingMode, date });
  const active = resolved?.active;
  if (!active) return null;
  const input = Number(request.inputTokens || 0);
  const cache = Number(request.cacheReadTokens || 0);
  const output = Number(request.outputTokens || 0);
  return (input * active.input + cache * active.cache + output * active.output) / 1e6;
}
