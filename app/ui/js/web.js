// Web search in the chat (globe button): the question is searched (DuckDuckGo, no key), the top
// pages are read (public hosts only, checked in Rust) and given to the model with numbered sources.
import { invoke, h, svg, ICON, toast } from './api.js';
import { t } from './i18n.js';
import { onChatShown, addContextProvider } from './chat.js';

onChatShown(async (tools) => {
  const s = await invoke('get_settings');
  const b = h('button', { class: `icon-btn${s.web_search ? ' on' : ''}`, id: 'btn-web', title: t('web.toggle'), 'aria-label': t('web.toggle'), 'aria-pressed': String(s.web_search) }, svg(ICON.globe));
  b.onclick = async () => {
    const now = await invoke('set_settings', { patch: { web_search: !b.classList.contains('on') } });
    b.classList.toggle('on', now.web_search);
    b.setAttribute('aria-pressed', String(now.web_search));
    toast(now.web_search ? t('web.on') : t('web.off'));
  };
  tools.append(b);
});

addContextProvider(async (question, settings) => {
  if (!settings.web_search || !question) return null;
  const r = await invoke('web_search', { query: question });
  const top = (r.results || []).slice(0, 4);
  if (!top.length) return null;
  const pages = await Promise.all(top.slice(0, 2).map((x) => invoke('web_open', { url: x.url }).catch(() => null)));
  const blocks = top.map((x, i) => {
    const p = pages[i];
    const body = p && p.text ? p.text.slice(0, 2500) : x.snippet;
    return `[${i + 1}] ${x.title} — ${x.url}\n${body}`;
  });
  return { system: `${t('web.context')}\n\n${blocks.join('\n\n')}`, sources: top.map((x) => ({ title: x.title, url: x.url })) };
});
