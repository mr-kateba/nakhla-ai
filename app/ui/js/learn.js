// "يتعلّم عنك تلقائياً" (the Electron app's lib/learn.js): after a reply, the model reads the last
// exchange and picks out lasting facts about the user (name, work, projects, tools, how they like
// answers). New facts go to the memory marked auto, and the reply shows what was learned with a
// "forget" button.
import { invoke, h, toast } from './api.js';
import { t } from './i18n.js';
import { onReplyDone, addMessageExtra, repaintChat, saveChat } from './chat.js';
import './prefs-i18n.js';

const SYSTEM = `You maintain a memory of facts about the USER of a chat assistant.
Read the exchange and list facts about the user that will still be true in months and will help future conversations: their name, work or studies, city or country, projects, tools and programming languages they use, family details they share, goals, and how they like answers (language, length, style).
Do NOT include: what they asked about this time, temporary states, facts about the assistant, guesses, passwords, card numbers or other secrets, health or religion unless the user asked to remember it.
Do not repeat facts already in the memory below, even in other words.
Write each fact as one short sentence in the language the user writes in, about the user in the third person (Arabic: "اسمه أحمد", "يعمل مبرمجاً"; English: "Name is Ahmed").
Reply with JSON only: {"facts": ["..."]}. Usually there is nothing new: then reply {"facts": []}.`;

const MAX = 200;
const norm = (s) => String(s).replace(/[\s.،,:؛]+/g, ' ').trim().toLowerCase();
let busy = false;

/// The first {...} in a reply (models sometimes wrap JSON in a code block or add words).
export function readJson(text) {
  const s = String(text || '');
  const a = s.indexOf('{');
  const b = s.lastIndexOf('}');
  if (a < 0 || b <= a) return null;
  try {
    return JSON.parse(s.slice(a, b + 1));
  } catch {
    return null;
  }
}

/// New facts (strings, at most 3) from one exchange; [] when nothing new or on any failure.
export async function learnFrom(user, answer, memory) {
  const text = String(user || '').trim();
  if (busy || text.length < 12) return [];
  busy = true;
  try {
    const known = memory.length ? memory.map((m) => `- ${m.text}`).join('\n') : '(empty)';
    const out = await invoke('llm_complete', {
      messages: [
        { role: 'system', content: `${SYSTEM}\n\nMemory now:\n${known}` },
        { role: 'user', content: `USER: ${text.slice(0, 3000)}\n\nASSISTANT: ${String(answer || '').slice(0, 1500)}` },
      ],
      maxTokens: 250,
    });
    const j = readJson(out);
    const facts = j && Array.isArray(j.facts) ? j.facts : [];
    const seen = new Set(memory.map((m) => norm(m.text)));
    return facts
      .filter((f) => typeof f === 'string')
      .map((f) => f.trim().replace(/^[-•]\s*/, ''))
      .filter((f) => f.length >= 4 && f.length <= 300 && !seen.has(norm(f)) && !/password|كلمة السر|كلمة المرور|\b\d{12,}\b/i.test(f))
      .slice(0, 3);
  } catch {
    return [];
  } finally {
    busy = false;
  }
}

onReplyDone(async (reply, chat) => {
  if (reply.error || reply.stopped || !reply.content || reply.role !== 'assistant') return;
  const s = await invoke('get_settings');
  if (!s.memory_enabled || !s.memory_auto) return;
  const i = chat.messages.indexOf(reply);
  const user = i > 0 ? chat.messages[i - 1] : null;
  if (!user || user.role !== 'user' || !user.content) return;
  const facts = await learnFrom(user.content, reply.content, s.memory || []);
  if (!facts.length) return;
  const now = await invoke('get_settings');
  const items = facts.map((text, k) => ({ id: `m${Date.now().toString(36)}${k}`, text, auto: true }));
  await invoke('set_settings', { patch: { memory: [...(now.memory || []), ...items].slice(-MAX) } });
  reply.learned = items.map(({ id, text }) => ({ id, text }));
  repaintChat();
  await saveChat();
});

async function forget(m, line) {
  const ids = new Set((m.learned || []).map((x) => x.id));
  const s = await invoke('get_settings');
  await invoke('set_settings', { patch: { memory: (s.memory || []).filter((x) => !ids.has(x.id)) } });
  delete m.learned;
  line.remove();
  toast(t('mem.forgotten'));
  await saveChat();
}

addMessageExtra((m) => {
  if (!Array.isArray(m.learned) || !m.learned.length) return null;
  const line = h('div', { class: 'learned' }, h('span', { class: 'lt', text: t('mem.learned') }), h('span', { class: 'grow', dir: 'auto', text: m.learned.map((x) => x.text).join(' · ') }));
  line.append(h('button', { class: 'btn btn-g btn-sm learned-x', text: t('mem.forget'), onclick: () => forget(m, line) }));
  return line;
});
