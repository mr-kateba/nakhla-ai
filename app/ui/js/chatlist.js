// The chat list in the sidebar: search (Arabic-aware, in Rust), folder chips, pinned first, date
// groups, and per chat: pin, move to folder, rename, delete. Ported from the Electron chat page.
import { invoke, h, svg, ICON, toast } from './api.js';
import { t, errText } from './i18n.js';
import './chats-i18n.js';

const $ = (id) => document.getElementById(id);
const KEY = 'nakhla.chatFolder';
let folderFilter = localStorage.getItem(KEY) || '';
let searchTimer = null;

// The search box and the folder chips go above the list (added once).
export function ensureListTools(onChange) {
  if ($('chat-search')) {
    $('chat-search').placeholder = t('cl.search');
    return;
  }
  const list = $('chat-list');
  if (!list) return;
  const input = h('input', { type: 'text', id: 'chat-search', class: 'chat-search', placeholder: t('cl.search'), 'aria-label': t('cl.search') });
  input.addEventListener('input', () => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(onChange, 200);
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      input.value = '';
      onChange();
    }
  });
  const box = h('div', { class: 'chat-search-box' }, svg(ICON.search), input);
  const chips = h('div', { class: 'folder-chips', id: 'chat-folders', role: 'group', hidden: true });
  list.before(box, chips);
}

export const listQuery = () => ($('chat-search') ? $('chat-search').value.trim() : '');

function closeMenus() {
  document.querySelectorAll('.cl-menu').forEach((m) => m.remove());
}

function popup(anchor, kids) {
  closeMenus();
  const menu = h('div', { class: 'cl-menu', role: 'menu' }, kids);
  document.body.append(menu);
  // A hidden action button (keyboard use) has no box: place the menu by its chat row instead.
  let r = anchor.getBoundingClientRect();
  if (!r.width && anchor.closest('.ci')) r = anchor.closest('.ci').getBoundingClientRect();
  const maxX = window.innerWidth - menu.offsetWidth - 8;
  menu.style.top = `${Math.max(8, Math.min(r.bottom + 4, window.innerHeight - menu.offsetHeight - 8))}px`;
  if (document.documentElement.dir === 'rtl') menu.style.right = `${Math.min(maxX, Math.max(8, window.innerWidth - r.right))}px`;
  else menu.style.left = `${Math.min(maxX, Math.max(8, r.left))}px`;
  const off = (e) => {
    if (!menu.contains(e.target)) {
      menu.remove();
      document.removeEventListener('mousedown', off);
    }
  };
  setTimeout(() => document.addEventListener('mousedown', off), 0);
  return menu;
}

function folderMenu(anchor, chat, folders, refresh) {
  const move = async (folder) => {
    closeMenus();
    await invoke('chat_set_meta', { id: chat.id, folder }).catch((e) => toast(errText(e), true));
    refresh();
  };
  const row = (label, folder, cur) => h('button', { class: `cl-mi${cur ? ' on' : ''}`, role: 'menuitem', onclick: () => move(folder) }, label);
  const input = h('input', { type: 'text', class: 'cl-new', maxlength: '40', placeholder: t('cl.newFolderPh'), dir: 'auto' });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && input.value.trim()) move(input.value.trim());
    if (e.key === 'Escape') closeMenus();
  });
  const add = h('button', { class: 'cl-mi more', role: 'menuitem', onclick: () => {
    add.replaceWith(input);
    input.focus();
  } }, t('cl.newFolder'));
  popup(anchor, [h('div', { class: 'cl-mh', text: t('cl.move') }), row(t('cl.noFolder'), '', !chat.folder), ...folders.map((f) => row(f, f, chat.folder === f)), add]);
}

function startRename(item, chat, refresh, renamed) {
  const input = h('input', { type: 'text', class: 'ci-rename', maxlength: '80', value: chat.title || '', dir: 'auto' });
  let done = false;
  const finish = async (ok) => {
    if (done) return;
    done = true;
    const title = input.value.trim();
    if (ok && title && title !== chat.title) {
      await invoke('chat_rename', { id: chat.id, title }).catch((e) => toast(errText(e), true));
      renamed(chat.id, title);
    }
    refresh();
  };
  input.addEventListener('keydown', (e) => {
    e.stopPropagation();
    if (e.key === 'Enter') finish(true);
    if (e.key === 'Escape') finish(false);
  });
  input.addEventListener('blur', () => finish(true));
  input.addEventListener('click', (e) => e.stopPropagation());
  item.replaceChildren(input);
  input.focus();
  input.select();
}

const DAY = 864e5;
function groupOf(ts) {
  const start = new Date().setHours(0, 0, 0, 0);
  return ts >= start ? 'today' : ts >= start - DAY ? 'yesterday' : ts >= start - 7 * DAY ? 'week' : ts >= start - 30 * DAY ? 'month' : 'older';
}

// items: from chats_list or chats_search. cb: { current, open(id, messageIndex), deleted(id), renamed(id, title), refresh() }
export function renderChatList(items, query, cb) {
  const box = $('chat-list');
  if (!box) return;
  const folders = [...new Set(items.map((c) => c.folder).filter(Boolean))].sort((a, b) => a.localeCompare(b));
  if (folderFilter && !folders.includes(folderFilter)) folderFilter = '';
  const chips = $('chat-folders');
  if (chips) {
    chips.hidden = !folders.length || Boolean(query);
    chips.setAttribute('aria-label', t('cl.folders'));
    const chip = (label, v) => h('button', { class: `chip${folderFilter === v ? ' on' : ''}`, 'aria-pressed': String(folderFilter === v), onclick: () => {
      folderFilter = v;
      localStorage.setItem(KEY, v);
      cb.refresh();
    } }, v ? [svg(ICON.folder), h('span', { text: label })] : label);
    chips.replaceChildren(chip(t('cl.all'), ''), ...folders.map((f) => chip(f, f)));
  }
  const shown = !query && folderFilter ? items.filter((c) => c.folder === folderFilter) : items;
  box.replaceChildren();
  if (!shown.length) {
    box.append(h('div', { class: 'side-empty', text: query ? t('cl.noResults') : t('nav.nochats') }));
    return;
  }
  let last = null;
  for (const c of shown) {
    const group = query ? null : c.pinned ? 'pinned' : c.updatedAt ? groupOf(c.updatedAt) : null;
    if (group && group !== last) box.append(h('div', { class: 'cl-group', text: t(`cl.g.${group}`) }));
    last = group || last;
    const act = (icon, title, fn, extra = '') => h('span', { class: `icon-btn${extra}`, role: 'button', tabindex: '-1', title, 'aria-label': title, onclick: (e) => {
      e.stopPropagation();
      fn(e.currentTarget);
    } }, svg(icon));
    const item = h('div', { class: `ci${cb.current === c.id ? ' on' : ''}${c.pinned ? ' pinned' : ''}`, role: 'button', tabindex: '0', 'data-id': c.id });
    const label = h('div', { class: 'ci-t' }, h('span', { class: 'ci-title', dir: 'auto', title: c.title || null, text: c.title || t('chat.untitled') }),
      c.snippet ? h('span', { class: 'ci-snip', dir: 'auto', text: c.snippet }) : null,
      c.folder && !folderFilter && !query ? h('span', { class: 'ci-folder', text: c.folder }) : null);
    let armed = false;
    const del = act(ICON.trash, t('chat.delete'), async (btn) => {
      if (!armed) {
        armed = true;
        btn.classList.add('armed');
        btn.title = t('cl.confirmDelete');
        setTimeout(() => {
          armed = false;
          btn.classList.remove('armed');
          btn.title = t('chat.delete');
        }, 3000);
        return;
      }
      await invoke('chat_delete', { id: c.id });
      cb.deleted(c.id);
      cb.refresh();
    }, ' del');
    const actions = h('span', { class: 'ci-acts' },
      act(ICON.pin, c.pinned ? t('cl.unpin') : t('cl.pin'), async () => {
        await invoke('chat_set_meta', { id: c.id, pinned: !c.pinned });
        cb.refresh();
      }, c.pinned ? ' pin on' : ' pin'),
      act(ICON.folder, t('cl.move'), (btn) => folderMenu(btn, c, folders, cb.refresh), ' fold'),
      act(ICON.pen, t('chat.rename'), () => startRename(item, c, cb.refresh, cb.renamed), ' ren'),
      del);
    item.append(label, actions);
    const open = () => cb.open(c.id, query ? c.messageIndex : -1);
    item.addEventListener('click', open);
    item.addEventListener('keydown', (e) => e.target === item && e.key === 'Enter' && open());
    box.append(item);
  }
}
