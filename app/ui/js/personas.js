// Personas: built-in (from the Electron app) and the user's own, chosen per chat from the chat header.
// The chosen one's instructions replace the user's own; "general" keeps the instructions from Settings.
import { invoke, h, toast } from './api.js';
import { t, getLang, errText } from './i18n.js';
import { BUILTIN } from './personas-data.js';
import { onChatShown, setSystemBase, chatState } from './chat.js';
import { addSettingsSection, setting } from './pages.js';
import './chats-i18n.js';

let custom = [];
let picked = 'general'; // for new chats (settings.persona)

export async function loadPersonas() {
  custom = await invoke('personas_list').catch(() => []);
  return all();
}

const all = () => [...BUILTIN[getLang()].map((p) => ({ ...p, builtin: true })), ...custom.map((p) => ({ ...p, builtin: false }))];
const byId = (id) => all().find((p) => p.id === id) || all()[0];
const currentId = () => {
  const c = chatState().chat;
  return (c && c.personaId) || picked;
};

setSystemBase((s) => {
  const c = chatState().chat;
  if (c && !c.personaId && picked !== 'general') c.personaId = picked;
  const p = byId((c && c.personaId) || picked);
  return p.prompt || s.system_prompt;
});

async function pick(id) {
  picked = id;
  await invoke('set_settings', { patch: { persona: id } });
  const c = chatState().chat;
  if (c && !chatState().streaming) {
    c.personaId = id;
    await invoke('chat_save', { chat: c }).catch(() => {});
  }
  paintPill();
}

function paintPill() {
  const b = document.getElementById('persona-pill');
  if (!b) return;
  const p = byId(currentId());
  b.replaceChildren(h('span', { class: 'pi', text: p.icon }), h('span', { text: p.name }));
  b.title = t('ps.choose');
}

onChatShown(async (tools, head) => {
  const s = await invoke('get_settings');
  picked = s.persona || 'general';
  await loadPersonas();
  const b = h('button', { class: 'persona-pill', id: 'persona-pill', 'aria-haspopup': 'menu', onclick: () => openMenu(b) });
  head.prepend(b);
  paintPill();
});

function closeMenu() {
  document.querySelectorAll('.cl-menu').forEach((m) => m.remove());
}

function openMenu(anchor) {
  if (document.querySelector('.persona-menu')) return closeMenu();
  closeMenu();
  const cur = currentId();
  const rows = all().map((p) => h('button', { class: `cl-mi ps-row${p.id === cur ? ' on' : ''}`, role: 'menuitem', 'data-id': p.id, onclick: () => {
    closeMenu();
    pick(p.id);
  } }, h('span', { class: 'pi', text: p.icon }), h('span', { class: 'ps-tx' }, h('b', { text: p.name }), h('span', { text: p.desc || t('ps.custom') }))));
  const manage = h('button', { class: 'cl-mi more', onclick: () => {
    closeMenu();
    openEditor(paintPill);
  } }, t('ps.manage'));
  const menu = h('div', { class: 'cl-menu persona-menu', role: 'menu' }, h('div', { class: 'cl-mh', text: t('ps.choose') }), rows, manage);
  document.body.append(menu);
  const r = anchor.getBoundingClientRect();
  menu.style.top = `${r.bottom + 6}px`;
  if (document.documentElement.dir === 'rtl') menu.style.right = `${window.innerWidth - r.right}px`;
  else menu.style.left = `${r.left}px`;
  const off = (e) => {
    if (!menu.contains(e.target) && !anchor.contains(e.target)) {
      menu.remove();
      document.removeEventListener('mousedown', off);
    }
  };
  setTimeout(() => document.addEventListener('mousedown', off), 0);
}

// Create, edit and delete the user's own personas.
export function openEditor(onChange = () => {}) {
  let editing = null;
  const name = h('input', { type: 'text', id: 'ps-name', maxlength: '40', placeholder: t('ps.name'), dir: 'auto' });
  const icon = h('input', { type: 'text', id: 'ps-icon', class: 'ps-icon', maxlength: '4', placeholder: '🙂' });
  const prompt = h('textarea', { id: 'ps-prompt', rows: '6', placeholder: t('ps.prompt'), dir: 'auto' });
  const saveBtn = h('button', { class: 'btn btn-p', id: 'ps-save', text: t('ps.add') });
  const list = h('div', { class: 'ps-list' });
  const fill = (p) => {
    editing = p ? p.id : null;
    name.value = p ? p.name : '';
    icon.value = p ? p.icon : '';
    prompt.value = p ? p.prompt : '';
    saveBtn.textContent = p ? t('ps.update') : t('ps.add');
    name.focus();
  };
  const draw = () => {
    list.replaceChildren(...(custom.length ? custom.map((p) => h('div', { class: 'ps-item' }, h('span', { class: 'pi', text: p.icon }), h('span', { class: 'grow', dir: 'auto', text: p.name }),
      h('button', { class: 'btn btn-g btn-sm', text: t('ps.edit'), onclick: () => fill(p) }),
      h('button', { class: 'btn btn-g btn-sm', text: t('ps.remove'), onclick: async () => {
        await invoke('persona_delete', { id: p.id });
        if (editing === p.id) fill(null);
        await loadPersonas();
        draw();
      } }))) : [h('div', { class: 'note', text: t('ps.none') })]));
  };
  saveBtn.onclick = async () => {
    try {
      const saved = await invoke('persona_save', { persona: { id: editing, name: name.value, icon: icon.value, prompt: prompt.value } });
      toast(t('ps.saved', { n: saved.name }));
      await loadPersonas();
      fill(null);
      draw();
    } catch (e) {
      toast(errText(e), true);
    }
  };
  const overlay = h('div', { class: 'modal-ov', id: 'persona-editor' });
  const close = () => {
    overlay.remove();
    onChange();
  };
  overlay.addEventListener('mousedown', (e) => e.target === overlay && close());
  overlay.addEventListener('keydown', (e) => e.key === 'Escape' && close());
  overlay.append(h('div', { class: 'modal', role: 'dialog', 'aria-label': t('ps.title') },
    h('div', { class: 'modal-h' }, h('h2', { text: t('ps.title') }), h('button', { class: 'btn btn-g btn-sm', text: t('ps.close'), onclick: close })),
    h('p', { class: 'note', text: t('ps.intro') }),
    list,
    h('div', { class: 'ps-form' }, h('div', { class: 'ps-row1' }, icon, name), prompt, h('div', { class: 'ps-btns' }, h('button', { class: 'btn btn-g', text: t('ps.new'), onclick: () => fill(null) }), saveBtn))));
  document.body.append(overlay);
  draw();
  name.focus();
}

addSettingsSection(async () => {
  await loadPersonas();
  return setting(t('ps.title'), t('ps.desc'), h('button', { class: 'btn btn-g', id: 'ps-manage', text: t('ps.manage'), onclick: () => openEditor() }));
});

window.nakhlaPersonas = { open: openEditor, pick, current: currentId };
