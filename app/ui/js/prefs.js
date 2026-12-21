// Smaller settings wired here: "my device in the chat" (a hardware summary added to the
// instructions, Electron's shareDeviceInfo). Updates: update.js.
import { invoke, h } from './api.js';
import { t } from './i18n.js';
import { addContextProvider } from './chat.js';
import { addSettingsSection, setting } from './pages.js';
import './prefs-i18n.js';

addSettingsSection((s) => setting(t('dev.share'), t('dev.share.note'), h('div', { class: 'seg', id: 'dev-share' }, ...[[false, t('settings.off')], [true, t('settings.on')]].map(([v, label]) => h('button', { class: v === s.share_device_info ? 'on' : '', text: label, onclick: async (e) => {
  await invoke('set_settings', { patch: { share_device_info: v } });
  e.target.parentNode.querySelectorAll('button').forEach((x) => x.classList.toggle('on', x === e.target));
} })))));

addContextProvider(async (question, settings) => {
  if (!settings.share_device_info) return null;
  const summary = await invoke('device_summary').catch(() => '');
  if (!summary) return null;
  return { system: `This is the user's computer (live readings, for questions about it):\n${summary}` };
});
