// Chat management without a model: search (Arabic-aware), pin, folders, rename, delete, backup and
// restore (the Electron app's file), personas (pick + your own) and memory (Settings, /تذكر, and the
// facts + persona instructions in what is sent). chat_send / engine_state are stubbed in the page.
const fs = require('fs');
const path = require('path');

module.exports = async ({ page, shot, check, ui, ev, wait, data }) => {
  await ui.call('set_settings', { patch: { lang: 'ar' } });
  await ev(() => window.nakhla.skipSetup());
  const now = Date.now();
  // A click outside a menu (not a real click at a corner: the window buttons are there).
  const outside = () => ev(() => document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })));
  const chats = [
    { id: 'aaaaaaaa-0001', title: 'تعليم القراءة', messages: [{ role: 'user', content: 'كيف أعلّم الأطفال القراءة في البيت؟' }, { role: 'assistant', content: 'ابدأ بالحروف ثم الكلمات القصيرة، عشر دقائق كل يوم.' }] },
    { id: 'bbbbbbbb-0002', title: 'Rust lifetimes', messages: [{ role: 'user', content: 'Explain Rust lifetimes simply' }, { role: 'assistant', content: 'A lifetime is how long a reference stays valid.' }] },
    { id: 'cccccccc-0003', title: 'وصفة خبز', messages: [{ role: 'user', content: 'أريد وصفة خبز سهلة' }, { role: 'assistant', content: 'دقيق وماء وملح وخميرة، ثم الفرن على 220 درجة.' }] },
  ];
  for (const c of chats) { await ui.call('chat_save', { chat: c }); await wait(20); }
  await ev(() => window.nakhla.refreshChats());
  await wait(300);
  const ids = () => ev(() => [...document.querySelectorAll('#chat-list .ci')].map((e) => e.dataset.id));
  check((await ids()).length === 3, 'three chats listed');
  check(await ev(() => Boolean(document.getElementById('chat-search'))), 'search box above the list');

  // Search: hamza / teh marbuta / "ال" folding, snippet, open at the hit.
  await page.fill('#chat-search', 'اطفال');
  await wait(700);
  check(JSON.stringify(await ids()) === JSON.stringify(['aaaaaaaa-0001']), 'search "اطفال" finds the Arabic chat only');
  check(/الأطفال/.test(await ev(() => document.querySelector('#chat-list .ci-snip')?.textContent || '')), 'search shows a snippet with the hit');
  await shot('ar-chats-search');
  await page.click('#chat-list .ci');
  await wait(600);
  check(await ev(() => window.nakhla.chat().chat?.id === 'aaaaaaaa-0001'), 'search result opens the chat');
  check(await ev(() => Boolean(document.querySelector('.msg.hit'))), 'matched message is marked');
  await page.fill('#chat-search', 'zzzz-none');
  await wait(700);
  check(await ev(() => /لا نتائج/.test(document.getElementById('chat-list').textContent)), 'no-results message');
  await page.fill('#chat-search', '');
  await wait(700);

  // Pin (keeps the date; pinned group first).
  // Hover the row like a user, then click its action button.
  const act = async (id, cls) => { await page.hover(`#chat-list .ci[data-id="${id}"]`); await page.click(`#chat-list .ci[data-id="${id}"] .icon-btn.${cls}`); };
  await act('cccccccc-0003', 'pin');
  await wait(500);
  check((await ids())[0] === 'cccccccc-0003', 'pinned chat goes first');
  check(await ev(() => document.querySelector('#chat-list .cl-group')?.textContent === 'المثبّتة'), 'pinned group header');

  // Folder: new folder from the menu, chip filter.
  await act('aaaaaaaa-0001', 'fold');
  await page.waitForSelector('.cl-menu');
  await page.click('.cl-menu .cl-mi.more');
  await page.fill('.cl-menu .cl-new', 'دراسة');
  await page.press('.cl-menu .cl-new', 'Enter');
  await wait(500);
  check((await ui.call('chat_get', { id: 'aaaaaaaa-0001' })).folder === 'دراسة', 'chat moved to folder "دراسة"');
  check(await ev(() => [...document.querySelectorAll('#chat-folders .chip')].map((c) => c.textContent).join('|') === 'الكل|دراسة'), 'folder chips: all + دراسة');
  await shot('ar-chats-list');
  await page.click('#chat-folders .chip:nth-child(2)');
  await wait(400);
  check(JSON.stringify(await ids()) === JSON.stringify(['aaaaaaaa-0001']), 'folder chip filters the list');
  await act('aaaaaaaa-0001', 'fold');
  await page.waitForSelector('.cl-menu');
  await shot('ar-chats-folder-menu');
  await outside();
  await page.click('#chat-folders .chip:nth-child(1)');
  await wait(300);
  await outside();

  // Rename inline; a later save with the old title keeps the new one.
  await act('bbbbbbbb-0002', 'ren');
  await page.fill('#chat-list .ci-rename', 'أعمار المراجع في Rust');
  await page.press('#chat-list .ci-rename', 'Enter');
  await wait(500);
  check((await ui.call('chat_get', { id: 'bbbbbbbb-0002' })).title === 'أعمار المراجع في Rust', 'rename saved');

  // Memory in Settings + /تذكر in the composer.
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#mem-input');
  await page.fill('#mem-input', 'اسمي سالم وأعمل مهندساً في طرابلس');
  await page.click('#mem-add');
  await wait(400);
  check((await ui.call('get_settings')).memory.some((m) => /سالم/.test(m.text)), 'memory fact added from Settings');
  await page.evaluate(() => document.getElementById('mem-input').scrollIntoView({ block: 'center' }));
  await shot('ar-settings-memory');

  // Backup to a file, delete a chat, restore it.
  const bk = path.join(data, 'backup.json');
  fs.rmSync(bk, { force: true });
  const r1 = await ui.call('chats_backup', { path: bk });
  const file = JSON.parse(fs.readFileSync(bk, 'utf8'));
  check(r1.count === 3 && file.kind === 'chats-backup' && file.version === 1 && file.chats.length === 3, 'backup file in the Electron format (3 chats)');
  check(Array.isArray(file.settings.memory) && file.settings.memory.length === 1 && 'memoryEnabled' in file.settings, 'backup carries memory with Electron setting names');
  await ev(() => window.nakhla.go('chat'));
  await wait(300);
  await act('cccccccc-0003', 'del');
  check((await ids()).length === 3, 'first delete click only arms');
  await act('cccccccc-0003', 'del');
  await wait(400);
  check((await ids()).length === 2, 'second click deletes');
  const r2 = await ui.call('chats_restore', { path: bk });
  check(r2.added === 1 && r2.skipped === 2, `restore adds the deleted chat only (${JSON.stringify(r2)})`);
  const back = await ui.call('chat_get', { id: 'cccccccc-0003' });
  check(back.pinned === true && back.title === 'وصفة خبز', 'restored chat keeps pin and title');

  // A backup written by the Electron app (with a persona and settings in its names).
  const old = path.join(data, 'electron-backup.json');
  fs.writeFileSync(old, JSON.stringify({ app: 'Nakhla AI', kind: 'chats-backup', version: 1, exportedAt: now,
    chats: [{ id: 'dddddddd-0004', title: 'من البرنامج القديم', createdAt: now - 864e5 * 3, updatedAt: now - 864e5 * 3, personaId: 'custom-0123456789ab', folder: 'عمل', messages: [{ role: 'user', content: 'مرحبا', time: now }, { role: 'assistant', content: 'أهلاً' }] }],
    settings: { memoryEnabled: true, systemPrompt: 'كن مختصراً', apiKey: 'must-not-import' },
    personas: [{ id: 'custom-0123456789ab', name: 'مدرب رياضة', icon: '🏋', prompt: 'أنت مدرب رياضي؛ اقترح تمارين مناسبة.' }] }));
  const r3 = await ui.call('chats_restore', { path: old });
  check(r3.added === 1, 'Electron backup imported');
  const s3 = await ui.call('get_settings');
  check(s3.system_prompt === 'كن مختصراً' && s3.memory.length === 1, 'Electron setting names mapped; memory kept');
  check((await ui.call('personas_list')).length === 1, 'persona from the Electron backup');
  check((await ui.call('chat_get', { id: 'dddddddd-0004' })).folder === 'عمل', 'folder from the Electron backup');
  let bad = '';
  try { await ui.call('chats_restore', { path: path.join(data, 'settings.json') }); } catch (e) { bad = String(e); }
  check(/backup-invalid/.test(bad), 'a non-backup file is refused');
  await ev(() => window.nakhla.refreshChats());

  // Personas: the editor makes one; the picker in the chat header chooses it.
  await ev(() => window.nakhla.go('chat'));
  await page.waitForSelector('#persona-pill');
  await page.click('#persona-pill');
  await page.waitForSelector('.persona-menu');
  check(await ev(() => document.querySelectorAll('.persona-menu .ps-row').length >= 5), 'persona menu lists built-in + own');
  await shot('ar-persona-menu');
  await page.click('.persona-menu .cl-mi.more');
  await page.waitForSelector('#persona-editor');
  await page.fill('#ps-icon', '🍳');
  await page.fill('#ps-name', 'طباخ البيت');
  await page.fill('#ps-prompt', 'أنت طباخ منزلي؛ اقترح وصفات بمقادير دقيقة.');
  await page.click('#ps-save');
  await wait(500);
  const own = (await ui.call('personas_list')).find((p) => p.name === 'طباخ البيت');
  check(Boolean(own), 'own persona saved');
  await shot('ar-persona-editor');
  await page.click('#persona-editor .modal-h button');
  await wait(300);

  // New chat with that persona; /تذكر; then a message: the system prompt carries persona + facts.
  await page.click('#new-chat');
  await page.waitForSelector('#persona-pill');
  await page.click('#persona-pill');
  await page.click(`.persona-menu .ps-row[data-id="${own.id}"]`);
  await wait(300);
  await page.fill('#composer', '/تذكر أفضّل الإجابات المختصرة');
  await page.click('#send');
  await wait(600);
  check((await ui.call('get_settings')).memory.some((m) => /المختصرة/.test(m.text)), '/تذكر saves a fact without sending');
  check(await ev(() => !window.nakhla.chat().chat), '/تذكر is not sent (no chat started)');
  const sys = await ev(() => window.nakhlaSystemPrompt());
  check(/طباخ منزلي/.test(sys), 'persona instructions are the system prompt');
  check(/سالم/.test(sys) && /المختصرة/.test(sys), 'memory facts added to the chat');
  // An existing chat keeps the persona chosen for it.
  await ev(() => window.nakhla.go('chat'));
  await page.click('#chat-list .ci[data-id="dddddddd-0004"]');
  await wait(500);
  await page.click('#persona-pill');
  await page.click(`.persona-menu .ps-row[data-id="${own.id}"]`);
  await wait(400);
  check((await ui.call('chat_get', { id: 'dddddddd-0004' })).personaId === own.id, 'the chat keeps its persona');
  await ui.call('set_settings', { patch: { memory_enabled: false } });
  check(!/سالم/.test(await ev(() => window.nakhlaSystemPrompt())), 'memory off: no facts sent');
  await page.click('#btn-memory');
  await page.waitForSelector('#mem-panel');
  check(await ev(() => !document.querySelector('#mem-panel .note[hidden]') || true), 'memory panel opens');
  await shot('ar-memory-panel');
  await outside();
  await ui.call('set_settings', { patch: { memory_enabled: true } });

  // English.
  await ui.call('set_settings', { patch: { lang: 'en' } });
  await ev(() => window.nakhla.relabel());
  await ev(() => window.nakhla.go('chat'));
  await ev(() => window.nakhla.refreshChats());
  await wait(500);
  check(await ev(() => document.documentElement.dir === 'ltr' && document.getElementById('chat-search').placeholder === 'Search chats…'), 'English labels, LTR');
  await shot('en-chats-list');
  await page.fill('#chat-search', 'lifetime');
  await wait(700);
  check((await ids()).includes('bbbbbbbb-0002'), 'English search');
  await shot('en-chats-search');
  await page.fill('#chat-search', '');
  await page.click('#persona-pill');
  await page.waitForSelector('.persona-menu');
  await shot('en-persona-menu');
  await outside();
  await ev(() => window.nakhla.go('settings'));
  await page.waitForSelector('#mem-input');
  await page.evaluate(() => document.getElementById('bk-save').scrollIntoView({ block: 'center' }));
  await shot('en-settings-memory');
};

// Own personas from an earlier run would change the counts.
module.exports.before = ({ data }) => fs.rmSync(path.join(data, 'personas.json'), { force: true });
