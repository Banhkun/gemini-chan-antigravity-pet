// Standalone Quota CLI runner: ONLY calls `agy usage --json` (zero fallback, zero junk sessions).
import { execFile } from 'node:child_process';
import { accessSync, constants, statSync } from 'node:fs';
import { homedir } from 'node:os';
import { posix, win32 } from 'node:path';
import { emptyQuota, parseQuota } from '../sidecars/gemini_chan/quota.mjs';

const childEnvKeys = new Set([
  'HOME', 'USER', 'LOGNAME', 'USERPROFILE', 'USERNAME', 'HOMEDRIVE', 'HOMEPATH',
  'APPDATA', 'LOCALAPPDATA', 'SYSTEMROOT', 'WINDIR', 'PROGRAMDATA',
  'TMPDIR', 'TMP', 'TEMP', 'LANG', 'LANGUAGE', 'LC_ALL', 'TZ',
  'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY',
  'http_proxy', 'https_proxy', 'all_proxy', 'no_proxy', 'SSL_CERT_FILE', 'SSL_CERT_DIR'
]);

function execFileWithDeadline(command, args, { timeout, ...options }) {
  return new Promise((resolve, reject) => {
    let expired = false;
    let forceTimer;
    const timeoutError = Object.assign(new Error('Quota command timed out'), { killed: true, code: 'ETIMEDOUT' });
    const child = execFile(command, args, options, (error, stdout, stderr) => {
      clearTimeout(timer);
      clearTimeout(forceTimer);
      if (expired) reject(timeoutError);
      else if (error) {
        if (stderr && !error.stderr) error.stderr = stderr;
        reject(error);
      } else {
        resolve({ stdout });
      }
    });
    const timer = setTimeout(() => {
      expired = true;
      try { child.kill('SIGTERM'); } catch {}
      forceTimer = setTimeout(() => {
        try { child.kill('SIGKILL'); } catch {}
        child.stdout?.destroy();
        child.stderr?.destroy();
        reject(timeoutError);
      }, 250);
    }, timeout);
  });
}

function isAbsolutePath(path, platform) {
  if (typeof path !== 'string') return false;
  if (platform !== 'win32') return posix.isAbsolute(path);
  return win32.isAbsolute(path) && win32.parse(path).root.length > 1;
}

function absolutePathEntries(path, separator, platform) {
  return (path ?? '').split(separator)
    .map(dir => dir.trim().replace(/^"+|"+$/g, ''))
    .filter(p => isAbsolutePath(p, platform));
}

export function resolveAgyExecutable({
  env = process.env, home = homedir(), platform = process.platform
} = {}) {
  const windows = platform === 'win32';
  const { join } = windows ? win32 : posix;
  const name = windows ? 'agy.exe' : 'agy';
  const pathDirs = absolutePathEntries(env.PATH ?? (windows ? env.Path : undefined), windows ? ';' : ':', platform);
  const defaults = windows
    ? [
      isAbsolutePath(env.LOCALAPPDATA, platform) && join(env.LOCALAPPDATA, 'agy', 'bin'),
      isAbsolutePath(home, platform) && join(home, 'AppData', 'Local', 'agy', 'bin')
    ].filter(Boolean)
    : isAbsolutePath(home, platform) ? [join(home, '.local', 'bin')] : [];
  const fallbacks = windows && isAbsolutePath(home, platform) ? [join(home, '.gemini', 'bin')] : [];
  for (const directory of new Set([...defaults, ...pathDirs, ...fallbacks])) {
    const candidate = join(directory, name);
    try {
      if (statSync(candidate).isFile()) {
        accessSync(candidate, windows ? constants.F_OK : constants.X_OK);
        return candidate;
      }
    } catch {}
  }
  return null;
}

let inFlight = null;
let lastRunAt = 0;
let consecutiveFailures = 0;
let nextAllowedAt = 0;
let versionCheckedExe = null;
let versionSupported = null;

function parseSemver(text) {
  const m = String(text || '').match(/(\d+)\.(\d+)\.(\d+)/);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

function isAtLeast(ver, min) {
  if (!ver) return false;
  for (let i = 0; i < 3; i++) {
    if (ver[i] !== min[i]) return ver[i] > min[i];
  }
  return true;
}

async function checkCliVersion(command, childEnv) {
  if (versionCheckedExe === command && versionSupported !== null) return versionSupported;
  versionCheckedExe = command;
  try {
    const { stdout } = await execFileWithDeadline(command, ['--version'], {
      env: childEnv,
      timeout: 5_000,
      maxBuffer: 64 * 1024,
      windowsHide: true
    });
    const ver = parseSemver(stdout);
    // Native `agy usage --json` requires agy CLI >= 1.5.22.
    versionSupported = isAtLeast(ver, [1, 5, 22]);
  } catch {
    versionSupported = false;
  }
  return versionSupported;
}

export async function pollAgyQuota({
  force = false,
  minIntervalMs = 90_000,
  timeoutMs = 12_000,
  env = process.env,
  home = homedir(),
  platform = process.platform
} = {}) {
  const now = Date.now();
  if (inFlight) return inFlight;
  if (!force && (now - lastRunAt < minIntervalMs || now < nextAllowedAt)) return null;

  const command = resolveAgyExecutable({ env, home, platform });
  if (!command || !isAbsolutePath(command, platform)) return emptyQuota;

  const windows = platform === 'win32';
  const { dirname } = windows ? win32 : posix;
  const separator = windows ? ';' : ':';
  const childEnv = Object.fromEntries(
    Object.entries(env).filter(([key]) => childEnvKeys.has(windows ? key.toUpperCase() : key))
  );
  const pathDirs = absolutePathEntries(env.PATH ?? (windows ? env.Path : undefined), separator, platform);
  const commandDir = dirname(command);
  if (isAbsolutePath(commandDir, platform) && !pathDirs.includes(commandDir)) pathDirs.push(commandDir);
  childEnv.PATH = pathDirs.join(separator);
  childEnv.AGY_CLI_DISABLE_AUTO_UPDATE = 'true';

  // Fail-closed version gate: never spawn hanging `agy usage --json` on CLI < 1.5.22.
  const supported = await checkCliVersion(command, childEnv);
  if (!supported) {
    lastRunAt = now;
    nextAllowedAt = now + 60 * 60_000;
    return emptyQuota;
  }

  lastRunAt = now;
  inFlight = (async () => {
    try {
      const { stdout } = await execFileWithDeadline(command, ['usage', '--json'], {
        env: childEnv,
        timeout: timeoutMs,
        maxBuffer: 256 * 1024,
        windowsHide: true
      });
      const parsed = parseQuota(JSON.parse(stdout));
      if (parsed?.available) {
        consecutiveFailures = 0;
        nextAllowedAt = Date.now() + minIntervalMs;
      } else {
        consecutiveFailures++;
        const backoff = Math.min(60 * 60_000, minIntervalMs * (2 ** Math.min(consecutiveFailures, 6)));
        nextAllowedAt = Date.now() + backoff;
      }
      return parsed;
    } catch {
      consecutiveFailures++;
      const backoff = Math.min(60 * 60_000, minIntervalMs * (2 ** Math.min(consecutiveFailures, 6)));
      nextAllowedAt = Date.now() + backoff;
      return emptyQuota;
    } finally {
      inFlight = null;
    }
  })();

  return inFlight;
}

/**
 * Estimates 100% cycle capacity ($ and tokens) from current quota remaining fraction
 * and local SQLite spend within the active window.
 */
export function estimateQuotaCapacity(quota, cycleCostUsd, cycleTokens) {
  if (!quota?.available || !quota.windows) return null;
  const out = {};
  for (const [key, win] of Object.entries(quota.windows)) {
    const remaining = Number(win?.fraction);
    if (!Number.isFinite(remaining) || remaining < 0 || remaining >= 0.99) continue;
    const usedFraction = 1 - remaining;
    out[key] = {
      usedFraction: Number(usedFraction.toFixed(4)),
      estimatedFullCostUsd: cycleCostUsd > 0 ? Number((cycleCostUsd / usedFraction).toFixed(2)) : null,
      estimatedFullTokens: cycleTokens > 0 ? Math.round(cycleTokens / usedFraction) : null
    };
  }
  return Object.keys(out).length ? out : null;
}
