// Optional LLM tiers for the Muse (FSD FR-AST-2/3/5/7, ASSISTANT.md §8).
//
// The whole design is that a tier is only a *source of actions*. It never sees
// the document, never emits a command, and cannot invent an operation: its
// reply is a Scene Intent DSL array, schema-validated in Rust on the way in,
// and from there it is compiled by exactly the same deterministic code as the
// offline parser. So the worst a bad model can do is be unhelpful.
//
// Everything here is off by default and the app is fully usable with it off
// (FR-AST-5). What leaves the device is the user's sentence and a two-line
// scene summary, and nothing else (FR-AST-7) — see `burysu_muse_context`.

import { burysu_muse_context, burysu_muse_actions } from '../pkg/burysu.js';

const KEY = 'burysu.muse.tier';

/** Tier 0 is the offline keyword engine and is always available. */
export const TIERS = [
  { id: 'off', label: 'Offline only (Tier 0)' },
  { id: 'openai', label: 'Local / OpenAI-compatible (Tier 2)' },
  { id: 'anthropic', label: 'Anthropic API (Tier 3)' },
];

const DEFAULTS = {
  tier: 'off',
  endpoint: 'http://localhost:11434/v1/chat/completions',
  model: 'llama3.1',
  // Kept in localStorage on the user's own machine and sent to the endpoint
  // they nominated, nowhere else.
  apiKey: '',
};

export function loadSettings() {
  try {
    return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) ?? '{}') };
  } catch {
    return { ...DEFAULTS };
  }
}

export function saveSettings(s) {
  localStorage.setItem(KEY, JSON.stringify({ ...DEFAULTS, ...s }));
}

export function tierEnabled() {
  return loadSettings().tier !== 'off';
}

function anthropicDefaults(s) {
  return {
    endpoint: s.endpoint.includes('anthropic')
      ? s.endpoint
      : 'https://api.anthropic.com/v1/messages',
    model: s.model.startsWith('claude') ? s.model : 'claude-haiku-4-5',
  };
}

/** Strip a code fence, if the model insisted on one. */
function unfence(text) {
  const m = text.match(/```(?:json)?\s*([\s\S]*?)```/);
  return (m ? m[1] : text).trim();
}

async function callTier(settings, text, repairNote) {
  const ctx = JSON.parse(burysu_muse_context());
  const system = `${ctx.vocabulary}\n\nCurrent scene:\n${ctx.scene}`;
  const user = repairNote ? `${text}\n\n(Your last reply was rejected: ${repairNote})` : text;

  if (settings.tier === 'anthropic') {
    const { endpoint, model } = anthropicDefaults(settings);
    const res = await fetch(endpoint, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        'x-api-key': settings.apiKey,
        'anthropic-version': '2023-06-01',
        'anthropic-dangerous-direct-browser-access': 'true',
      },
      body: JSON.stringify({
        model,
        max_tokens: 800,
        system,
        messages: [{ role: 'user', content: user }],
      }),
    });
    if (!res.ok) throw new Error(`${res.status} ${await res.text()}`);
    const body = await res.json();
    return unfence(body.content?.map((c) => c.text ?? '').join('') ?? '');
  }

  const res = await fetch(settings.endpoint, {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      ...(settings.apiKey ? { authorization: `Bearer ${settings.apiKey}` } : {}),
    },
    body: JSON.stringify({
      model: settings.model,
      temperature: 0,
      messages: [
        { role: 'system', content: system },
        { role: 'user', content: user },
      ],
    }),
  });
  if (!res.ok) throw new Error(`${res.status} ${await res.text()}`);
  const body = await res.json();
  return unfence(body.choices?.[0]?.message?.content ?? '');
}

/**
 * Ask the configured tier and apply what it says.
 *
 * One repair retry, then give up — the caller falls back to Tier 0 (FR-AST-3).
 * Returns a plan card, or null when no tier is configured or every attempt
 * failed; either way the offline engine is still there and still correct.
 */
export async function askTier(text) {
  const settings = loadSettings();
  if (settings.tier === 'off') return null;

  let note = null;
  for (let attempt = 0; attempt < 2; attempt++) {
    let reply;
    try {
      reply = await callTier(settings, text, note);
    } catch (e) {
      // A network or auth failure is not something a retry fixes.
      return { error: String(e.message ?? e) };
    }
    const card = JSON.parse(burysu_muse_actions(reply));
    if (card.understood) return card;
    note = card.error ?? 'not valid Scene Intent DSL';
  }
  return { error: note };
}
