/*!
 * OarChat Pulse Collection SDK (f.js)
 * Adapted from pvuv.ai (MIT License, Copyright (c) 2026 pvuv.ai; see THIRD_PARTY_NOTICES).
 *
 * Security & privacy invariants:
 * - Zero third-party cookies: _pv_v state token is sent in POST /v JSON body `state`.
 * - data-consent-free="true": disables Canvas fingerprint, persistent cookies/localStorage,
 *   first-touch attribution (ft), identify(), honeypot anchor, and persistent _pv_v storage.
 * - Uses text/plain POST with fetch credentials:'omit' (zero CORS preflight, zero cookies).
 * - AdGuard /v check is strictly fail-open within data-adguard-timeout (default 350ms).
 */
(function () {
  'use strict';
  const win = window;
  const doc = document;
  const nav = navigator;
  const loc = location;

  const script = doc.currentScript;
  if (!script) return;
  const siteId = (script.getAttribute('data-site') || '').trim();
  if (!siteId) return;

  // Duplicate-load guard per siteId (Item #48)
  const loadGuardKey = '__oarchat_pulse_loaded_' + siteId;
  if (win[loadGuardKey]) return;
  win[loadGuardKey] = true;

  const api = (script.getAttribute('data-api') || (loc.origin + '/_pulse')).replace(/\/+$/, '');
  const spa = script.getAttribute('data-spa') === 'true';
  const consentFree = script.getAttribute('data-consent-free') === 'true';
  const sensorsOff = consentFree || script.getAttribute('data-sensors') === 'off';
  const honeypotAttr = (script.getAttribute('data-honeypot') || '').toLowerCase();
  const honeypotOff = consentFree || honeypotAttr === 'off' || honeypotAttr === 'false';
  const adguard = consentFree ? 'off' : (script.getAttribute('data-adguard') || 'off');
  const adclient = script.getAttribute('data-adclient') || '';
  const adguardTimeout = Math.max(
    100,
    Math.min(2000, parseInt(script.getAttribute('data-adguard-timeout') || '350', 10) || 350)
  );
  const excludeGlobs = (script.getAttribute('data-exclude') || '')
    .split(',')
    .map(function (g) { return g.trim(); })
    .filter(Boolean)
    .map(function (g) {
      try {
        return new RegExp('^' + g.replace(/[.+?^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*') + '$');
      } catch (_) {
        return null;
      }
    })
    .filter(Boolean);

  function isExcluded(pathname) {
    for (let i = 0; i < excludeGlobs.length; i++) {
      if (excludeGlobs[i].test(pathname)) return true;
    }
    return false;
  }

  function uuid() {
    if (win.crypto && crypto.randomUUID) return crypto.randomUUID();
    const b = new Uint8Array(16);
    if (win.crypto && crypto.getRandomValues) crypto.getRandomValues(b);
    else {
      for (let i = 0; i < 16; i++) b[i] = Math.floor(Math.random() * 256);
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = '';
    for (let j = 0; j < 16; j++) h += b[j].toString(16).padStart(2, '0');
    return h.slice(0, 8) + '-' + h.slice(8, 12) + '-' + h.slice(12, 16) + '-' + h.slice(16, 20) + '-' + h.slice(20);
  }

  function fnv1a(str) {
    let h = 0x811c9dc5;
    for (let i = 0; i < str.length; i++) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 0x01000193);
    }
    return (h >>> 0).toString(16).padStart(8, '0');
  }

  function readStore(key) {
    if (consentFree) return null;
    try {
      const m = doc.cookie.match(new RegExp('(?:^|;\\s*)' + key + '=([^;]*)'));
      if (m) return decodeURIComponent(m[1]);
    } catch (_) {}
    try { return localStorage.getItem(key); } catch (_) { return null; }
  }

  function writeStore(key, val, maxAgeSec) {
    if (consentFree) return;
    try {
      doc.cookie = key + '=' + encodeURIComponent(val) + '; Path=/; Max-Age=' + maxAgeSec + '; SameSite=Lax' + (loc.protocol === 'https:' ? '; Secure' : '');
    } catch (_) {}
    try { localStorage.setItem(key, val); } catch (_) {}
  }

  const ephemeralVid = 'eph_' + uuid().replace(/-/g, '').slice(0, 16);
  const ephemeralSid = 'ses_' + uuid().replace(/-/g, '').slice(0, 16);

  const vid = (function () {
    if (consentFree) return ephemeralVid;
    let v = readStore('_pv_id');
    if (!v) v = uuid().replace(/-/g, '').slice(0, 16);
    writeStore('_pv_id', v, 365 * 86400);
    return v;
  })();

  function getSessionId() {
    if (consentFree) return ephemeralSid;
    const now = Date.now();
    const day = new Date().toISOString().slice(0, 10);
    const raw = readStore('_pv_sid');
    if (raw) {
      const parts = raw.split('.');
      const last = parseInt(parts[1], 10) || 0;
      if (parts[0] && parts[2] === day && now - last <= 30 * 60 * 1000) {
        writeStore('_pv_sid', parts[0] + '.' + now + '.' + day, 86400);
        return parts[0];
      }
    }
    const sid = uuid().replace(/-/g, '').slice(0, 16);
    writeStore('_pv_sid', sid + '.' + now + '.' + day, 86400);
    return sid;
  }

  const firstTouch = (function () {
    if (consentFree) return null;
    const raw = readStore('_pv_ft');
    if (raw) {
      try { return JSON.parse(raw); } catch (_) {}
    }
    const q = new URLSearchParams(loc.search);
    const snap = {
      s: q.get('utm_source') || undefined,
      m: q.get('utm_medium') || undefined,
      c: q.get('utm_campaign') || undefined,
      r: doc.referrer || undefined
    };
    writeStore('_pv_ft', JSON.stringify(snap), 365 * 86400);
    return snap;
  })();

  const ua = nav.userAgent || '';
  const mobileUA = /Mobi|Android|iPhone|iPad|iPod/i.test(ua);
  const androidUA = mobileUA && /Android/i.test(ua);
  const chromeUA = /Chrome\//.test(ua);

  function computeCanvasFpAndTells() {
    if (consentFree) return { fp: null, tells: 0, swWebgl: 0 };
    let tells = 0;
    let fp = null;
    let swWebgl = 0;
    try {
      const c = doc.createElement('canvas');
      const g = c.getContext('2d', { willReadFrequently: true });
      if (g) {
        c.width = 160;
        c.height = 28;
        g.textBaseline = 'top';
        g.font = '16px sans-serif';
        g.fillStyle = '#2B5B84';
        g.fillText('OarChat Pulse 😀', 2, 2);
        fp = 'fp_' + fnv1a(c.toDataURL());
        const px = g.getImageData(120, 0, 24, 24).data;
        const colors = {};
        let ink = false;
        for (let i = 0; i < px.length; i += 4) {
          if (px[i + 3] < 16) continue;
          ink = true;
          colors[(px[i] >> 5) + '|' + (px[i + 1] >> 5) + '|' + (px[i + 2] >> 5)] = 1;
        }
        if (ink && Object.keys(colors).length <= 2) tells++;
      }
      const wc = doc.createElement('canvas');
      const gl = wc.getContext('webgl') || wc.getContext('experimental-webgl');
      if (gl) {
        try {
          const dbg = gl.getExtension('WEBGL_debug_renderer_info');
          if (dbg) {
            const ren = String(gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) || '');
            if (/SwiftShader|llvmpipe|Software/i.test(ren)) swWebgl = 1;
          }
        } finally {
          const lose = gl.getExtension('WEBGL_lose_context');
          if (lose && typeof lose.loseContext === 'function') lose.loseContext();
        }
      }
    } catch (_) {}
    return { fp: fp, tells: tells, swWebgl: swWebgl };
  }

  const fpInfo = computeCanvasFpAndTells();
  const signals = (function () {
    const out = {};
    try {
      if (nav.webdriver) out.x1 = 1;
      if (win._phantom || win.__nightmare || win.callPhantom || win.__selenium_unwrapped || win.__webdriver_evaluate) out.x2 = 1;
      if (!out.x2) {
        for (const k in doc) {
          if (k.indexOf('$cdc_') === 0) { out.x2 = 1; break; }
        }
      }
      let env = 0;
      if (chromeUA && !('chrome' in win)) env = 1;
      if (!nav.languages || nav.languages.length === 0) env = 1;
      if (chromeUA && !mobileUA && nav.plugins && nav.plugins.length === 0) env = 1;
      if (env) out.x3 = 1;

      let sd = 0;
      if (!mobileUA && screen.width === win.innerWidth && screen.height === win.innerHeight) sd++;
      if (screen.width === 800 && screen.height === 600) sd++;
      if (screen.colorDepth === 0) sd++;
      if (mobileUA && nav.maxTouchPoints === 0) sd++;
      if (nav.hardwareConcurrency === 0) sd++;
      if (sd > 0) out.x4 = sd;

      out.x5 = Intl.DateTimeFormat().resolvedOptions().timeZone || '';
      if (fpInfo.swWebgl) out.x7 = 1;
      if (new URLSearchParams(loc.search).get('__pvhp') === '1') out.x8 = 1;
      if (!mobileUA && win.innerWidth > 0 && (win.outerWidth === 0 || win.outerHeight === 0)) out.x11 = 1;
      if (fpInfo.tells > 0) out.x13 = fpInfo.tells;
    } catch (_) {}
    return out;
  })();

  if (!sensorsOff && androidUA) {
    try {
      const samples = [];
      let gotMotion = false;
      const evaluateMotion = function () {
        signals.x9 = gotMotion ? 1 : 0;
        if (samples.length >= 3) {
          const f = samples[0];
          signals.x10 = samples.every(function (s) { return s[0] === f[0] && s[1] === f[1] && s[2] === f[2]; }) ? 1 : 0;
        }
      };
      const onMotion = function (e) {
        gotMotion = true;
        const g = e.accelerationIncludingGravity;
        if (g && samples.length < 8) {
          samples.push([g.x || 0, g.y || 0, g.z || 0]);
          evaluateMotion();
        }
      };
      win.addEventListener('devicemotion', onMotion, { passive: true });
      setTimeout(function () {
        win.removeEventListener('devicemotion', onMotion);
        evaluateMotion();
      }, 1200);
    } catch (_) {}
  }

  // Interaction & friction tracking
  let hasHumanInteraction = false;
  let pointerMoves = 0;
  let visibleStart = doc.visibilityState === 'visible' ? Date.now() : 0;
  let engagedMs = 0;
  let maxScrollPct = 0;
  let rageClicks = 0;
  let deadClicks = 0;
  let jsErrors = 0;
  let recentClicks = [];
  let leaveSentForView = false;
  let vitalsSent = false;
  const initialPath = loc.pathname || '/';
  const vitals = {};

  function updateScroll() {
    const h = Math.max(doc.documentElement.scrollHeight - win.innerHeight, 1);
    const p = Math.min(100, Math.round((win.scrollY / h) * 100));
    if (p > maxScrollPct) maxScrollPct = p;
  }

  win.addEventListener('pointermove', function () {
    pointerMoves++;
    if (pointerMoves >= 3) hasHumanInteraction = true;
  }, { passive: true });

  win.addEventListener('scroll', function () {
    hasHumanInteraction = true;
    updateScroll();
  }, { passive: true });

  const INTERACTIVE_TAG_RE = /^(A|BUTTON|INPUT|SELECT|TEXTAREA|LABEL|SUMMARY)$/i;
  const INTERACTIVE_CLOSEST =
    'a,button,input,select,textarea,label,summary,[role="button"],[role="tab"],[role="menuitem"],[role="switch"],[role="checkbox"],[role="option"],[contenteditable="true"]';

  win.addEventListener('click', function (ev) {
    hasHumanInteraction = true;
    const now = Date.now();
    recentClicks = recentClicks.filter(function (c) { return now - c.t < 800; });
    const near = recentClicks.filter(function (c) { return Math.abs(c.x - ev.clientX) < 28 && Math.abs(c.y - ev.clientY) < 28; });
    recentClicks.push({ t: now, x: ev.clientX, y: ev.clientY });
    if (near.length >= 2) rageClicks++;
    const tgt = ev.target;
    if (tgt && tgt.tagName && !INTERACTIVE_TAG_RE.test(tgt.tagName)) {
      if (!tgt.closest || !tgt.closest(INTERACTIVE_CLOSEST)) {
        deadClicks++;
      }
    }
  }, { passive: true });

  win.addEventListener('error', function () { jsErrors++; });

  doc.addEventListener('visibilitychange', function () {
    const now = Date.now();
    if (doc.visibilityState === 'hidden') {
      sendLeave();
    } else {
      visibleStart = now;
      leaveSentForView = false;
    }
  });

  // Core Web Vitals observers — each wrapped in independent try/catch, including INP (Item #48)
  if (typeof PerformanceObserver !== 'undefined') {
    try {
      new PerformanceObserver(function (list) {
        const entries = list.getEntries();
        if (entries.length) vitals.lcp = Math.round(entries[entries.length - 1].startTime);
      }).observe({ type: 'largest-contentful-paint', buffered: true });
    } catch (_) {}
    try {
      new PerformanceObserver(function (list) {
        let cls = vitals.cls || 0;
        list.getEntries().forEach(function (e) { if (!e.hadRecentInput) cls += e.value; });
        vitals.cls = Number(cls.toFixed(4));
      }).observe({ type: 'layout-shift', buffered: true });
    } catch (_) {}
    try {
      new PerformanceObserver(function (list) {
        list.getEntries().forEach(function (e) {
          if (e.name === 'first-contentful-paint') vitals.fcp = Math.round(e.startTime);
        });
      }).observe({ type: 'paint', buffered: true });
    } catch (_) {}
    try {
      new PerformanceObserver(function (list) {
        list.getEntries().forEach(function (e) {
          if (e.interactionId && typeof e.duration === 'number' && e.duration > 0) {
            const d = Math.round(e.duration);
            if (vitals.inp === undefined || d > vitals.inp) vitals.inp = d;
          }
        });
      }).observe({ type: 'event', buffered: true, durationThreshold: 40 });
    } catch (_) {}
  }
  try {
    const navEntry = performance && performance.getEntriesByType && performance.getEntriesByType('navigation')[0];
    if (navEntry && navEntry.responseStart > 0) vitals.ttfb = Math.round(navEntry.responseStart);
  } catch (_) {}

  const queue = [];
  let flushTimer = null;

  function postBatch(url, body, isUnload) {
    if (typeof fetch === 'function') {
      try {
        fetch(url, {
          method: 'POST',
          headers: { 'Content-Type': 'text/plain' },
          body: body,
          keepalive: Boolean(isUnload) && body.length <= 60000,
          credentials: 'omit'
        }).catch(function () {});
        return;
      } catch (_) {
        if (isUnload) {
          try {
            fetch(url, {
              method: 'POST',
              headers: { 'Content-Type': 'text/plain' },
              body: body,
              keepalive: false,
              credentials: 'omit'
            }).catch(function () {});
            return;
          } catch (_2) {}
        }
      }
    }
    if (isUnload && !consentFree && nav.sendBeacon) {
      try {
        nav.sendBeacon(url, new Blob([body], { type: 'text/plain' }));
      } catch (_) {}
    }
  }

  function flush(isUnload) {
    if (!queue.length) return;
    if (flushTimer) {
      clearTimeout(flushTimer);
      flushTimer = null;
    }
    const url = api + '/in';
    let guard = 0;
    while (queue.length && guard < 16) {
      const batch = queue.splice(0, 10);
      const body = JSON.stringify({ site_id: siteId, events: batch });
      postBatch(url, body, isUnload);
      guard++;
      if (!isUnload && queue.length < 10) {
        if (queue.length) {
          flushTimer = setTimeout(function () { flushTimer = null; flush(false); }, 3000);
        }
        break;
      }
    }
  }

  function enqueue(ev) {
    if (queue.length >= 160) queue.shift();
    queue.push(ev);
    if (queue.length >= 10) {
      flush(false);
    } else if (!flushTimer) {
      flushTimer = setTimeout(function () { flushTimer = null; flush(false); }, 3000);
    }
  }

  let currentPath = initialPath;
  let currentSearch = loc.search || '';
  let currentRef = doc.referrer || '';

  function basePayload(kind) {
    const q = new URLSearchParams(currentSearch);
    return {
      kind: kind,
      vid: vid,
      sid: getSessionId(),
      path: currentPath || '/',
      ref: currentRef,
      sw: screen.width || 0,
      sh: screen.height || 0,
      utm_s: q.get('utm_source') || '',
      utm_c: q.get('utm_campaign') || '',
      utm_m: q.get('utm_medium') || '',
      ft: consentFree ? null : firstTouch,
      cid: q.get('gclid') || q.get('fbclid') || q.get('msclkid') || q.get('ref') || '',
      fp: consentFree ? null : fpInfo.fp,
      x: signals,
      hi: hasHumanInteraction ? 1 : 0,
      cf: consentFree ? 1 : 0
    };
  }

  function sendPageview(spaPrevPath) {
    if (spa && typeof spaPrevPath === 'string') {
      const normalizedPrev = spaPrevPath.charAt(0) === '/' ? spaPrevPath : '/' + spaPrevPath;
      currentRef = (loc.origin || '') + normalizedPrev;
    }
    currentPath = loc.pathname || '/';
    currentSearch = loc.search || '';
    if (isExcluded(currentPath)) return;
    engagedMs = 0;
    maxScrollPct = 0;
    rageClicks = 0;
    deadClicks = 0;
    jsErrors = 0;
    leaveSentForView = false;
    visibleStart = doc.visibilityState === 'visible' ? Date.now() : 0;
    enqueue(basePayload('pageview'));
  }

  function sendLeave() {
    if (isExcluded(currentPath)) return;
    // Settle currently active visible window before sending leave (High #25)
    if (visibleStart) {
      engagedMs += Math.max(0, Date.now() - visibleStart);
      visibleStart = 0;
    }
    // Deduplicate immediate visibilitychange(hidden) + pagehide double-firing (High #25)
    if (leaveSentForView && engagedMs === 0 && rageClicks === 0 && deadClicks === 0 && jsErrors === 0) {
      return;
    }
    leaveSentForView = true;

    const p = basePayload('leave');
    p.path = currentPath;
    p.eng = engagedMs;
    p.scr = maxScrollPct;
    p.rc = rageClicks;
    p.dc = deadClicks;
    p.je = jsErrors;

    // Reset per-view counters immediately after capturing so resumed tabs never double-count
    engagedMs = 0;
    rageClicks = 0;
    deadClicks = 0;
    jsErrors = 0;

    // Emit initial document Web Vitals ONCE on initial path to prevent SPA cross-page pollution (High #25)
    if (!vitalsSent && currentPath === initialPath) {
      vitalsSent = true;
      if (vitals.lcp !== undefined && vitals.lcp !== null) p.lcp = vitals.lcp;
      if (vitals.inp !== undefined && vitals.inp !== null) p.inp = vitals.inp;
      if (vitals.cls !== undefined && vitals.cls !== null) p.cls = vitals.cls;
      if (vitals.fcp !== undefined && vitals.fcp !== null) p.fcp = vitals.fcp;
      if (vitals.ttfb !== undefined && vitals.ttfb !== null) p.ttfb = vitals.ttfb;
    }
    enqueue(p);
    flush(true);
  }

  win.addEventListener('pagehide', sendLeave);

  if (spa) {
    const handleSpaRouteTransition = function (prevPath) {
      const nextPath = loc.pathname || '/';
      if (nextPath !== prevPath) {
        // `currentPath` and `currentSearch` still hold the departing route's snapshot here!
        sendLeave();
        sendPageview(prevPath);
      } else {
        currentSearch = loc.search || '';
      }
    };
    const origPush = history.pushState;
    history.pushState = function () {
      const prevPath = currentPath;
      const res = origPush.apply(this, arguments);
      handleSpaRouteTransition(prevPath);
      return res;
    };
    const origReplace = history.replaceState;
    history.replaceState = function () {
      const prevPath = currentPath;
      const res = origReplace.apply(this, arguments);
      handleSpaRouteTransition(prevPath);
      return res;
    };
    win.addEventListener('popstate', function () {
      handleSpaRouteTransition(currentPath);
    });
  }

  // Harmless honeypot anchor: robots Disallow + rel=nofollow + aria-hidden + tabindex=-1
  if (!honeypotOff) {
    const mountHoneypot = function () {
      try {
        if (!doc.body) return;
        const hp = doc.createElement('a');
        hp.href = '/__trap/pulse?__pvhp=1';
        hp.rel = 'nofollow noopener';
        hp.setAttribute('aria-hidden', 'true');
        hp.tabIndex = -1;
        hp.style.cssText = 'position:absolute;left:-9999px;top:-9999px;width:1px;height:1px;overflow:hidden;';
        hp.textContent = 'pulse-trap';
        doc.body.appendChild(hp);
      } catch (_) {}
    };
    if (doc.body) mountHoneypot();
    else doc.addEventListener('DOMContentLoaded', mountHoneypot, { once: true });
  }

  // Progressive AdGuard loader (/v with body `state` anti-replay token, fail-open within timeout)
  if (adguard !== 'off' && adclient && !consentFree) {
    let loadedAd = false;
    const loadAds = function () {
      if (loadedAd) return;
      loadedAd = true;
      const s = doc.createElement('script');
      s.async = true;
      s.src = 'https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js?client=' + encodeURIComponent(adclient);
      s.crossOrigin = 'anonymous';
      const target = doc.head || doc.documentElement;
      if (target) target.appendChild(s);
    };
    const timer = setTimeout(loadAds, adguardTimeout);
    const runVerify = function () {
      if (loadedAd) return;
      const savedState = readStore('_pv_v') || '';
      fetch(api + '/v', {
        method: 'POST',
        headers: { 'Content-Type': 'text/plain' },
        body: JSON.stringify({
          site_id: siteId,
          vid: vid,
          fp: fpInfo.fp,
          state: savedState,
          x: signals,
          hi: hasHumanInteraction ? 1 : 0
        }),
        credentials: 'omit'
      }).then(function (res) {
        return res.ok ? res.json() : { ok: true };
      }).then(function (data) {
        clearTimeout(timer);
        if (data && data.state) writeStore('_pv_v', String(data.state), 1800);
        if (!data || data.ok !== false) loadAds();
      }).catch(function () {
        clearTimeout(timer);
        loadAds(); // fail-open
      });
    };
    // Give Android sensors a brief window (<= 80ms) to collect initial accelerometer samples
    // before posting `/v`, while keeping the strict `adguardTimeout` fail-open ceiling anchored at t=0.
    if (!sensorsOff && androidUA && adguardTimeout >= 240 && !(readStore('_pv_v') || '')) {
      setTimeout(runVerify, Math.min(80, Math.floor(adguardTimeout / 4)));
    } else {
      runVerify();
    }
  }

  const publicApi = {
    track: function (name, opts) {
      if (!name || isExcluded(currentPath)) return;
      const p = basePayload('event');
      p.ev = String(name).slice(0, 64);
      if (opts && typeof opts.revenue === 'number' && isFinite(opts.revenue)) {
        p.rev = Math.round(opts.revenue * 100);
      }
      enqueue(p);
    },
    identify: function (uid) {
      if (consentFree || !uid || isExcluded(currentPath)) return;
      const p = basePayload('event');
      p.ev = 'identify';
      p.uid = fnv1a(String(uid));
      enqueue(p);
    }
  };
  win.oarchatPulse = publicApi;
  win.pvuv = publicApi;

  sendPageview();
})();
