// Words for chat management, personas and memory, merged into the main dictionary.
import { DICT } from './i18n.js';

Object.assign(DICT.ar, {
  'cl.search': 'ابحث في المحادثات…', 'cl.noResults': 'لا نتائج.', 'cl.all': 'الكل', 'cl.folders': 'المجلدات',
  'cl.pin': 'تثبيت في الأعلى', 'cl.unpin': 'إلغاء التثبيت', 'cl.move': 'نقل إلى مجلد', 'cl.noFolder': 'بدون مجلد',
  'cl.newFolder': 'مجلد جديد…', 'cl.newFolderPh': 'اسم المجلد، مثل: دراسة', 'cl.confirmDelete': 'اضغط مرة أخرى للحذف',
  'cl.g.pinned': 'المثبّتة', 'cl.g.today': 'اليوم', 'cl.g.yesterday': 'أمس', 'cl.g.week': 'آخر 7 أيام', 'cl.g.month': 'آخر 30 يوماً', 'cl.g.older': 'أقدم',
  'bk.title': 'نسخة احتياطية للمحادثات', 'bk.desc': 'كل محادثاتك في ملف واحد، مع الذاكرة والتعليمات والشخصيات، لحفظها أو نقلها لجهاز آخر. الاسترجاع يضيف المحادثات ولا يحذف شيئاً.',
  'bk.save': 'احفظ نسخة…', 'bk.restore': 'استرجع من ملف…', 'bk.saved': 'حُفظت {n} محادثة.',
  'bk.restored': 'أُضيفت {a} محادثة وحُدّثت {u}، وبقيت {s} كما هي.', 'err.backup-invalid': 'هذا الملف ليس نسخة احتياطية لمحادثات نخلة.',
  'ps.choose': 'اختر شخصية للمحادثة', 'ps.manage': 'إدارة الشخصيات…', 'ps.custom': 'شخصية من صنعك', 'ps.title': 'الشخصيات',
  'ps.intro': 'الشخصية تحدد طريقة رد الموديل في المحادثة. اكتب تعليماتها كما تريد، مثل «أنت مدرب رياضي؛ اقترح تمارين تناسب عمري ووزني».',
  'ps.name': 'اسم الشخصية', 'ps.prompt': 'تعليمات الشخصية، مثل: أنت طباخ منزلي؛ اقترح وصفات بمقادير دقيقة وخطوات مرقمة.',
  'ps.add': 'إضافة', 'ps.update': 'حفظ التعديل', 'ps.new': 'جديدة', 'ps.edit': 'تعديل', 'ps.remove': 'حذف', 'ps.close': 'إغلاق',
  'ps.none': 'لا توجد شخصيات من صنعك بعد.', 'ps.saved': 'حُفظت «{n}».', 'err.persona-invalid': 'اكتب الاسم والتعليمات.',
  'ps.desc': 'شخصيات جاهزة وشخصيات من صنعك تُختار لكل محادثة من رأس المحادثة.',
  'mem.title': 'الذاكرة', 'mem.desc': 'معلومات عنك تُضاف إلى كل محادثة، فلا تحتاج لتكرارها. تبقى على جهازك.',
  'mem.enable': 'استخدم الذاكرة في المحادثات', 'mem.ph': 'مثال: اسمي سالم وأعمل مهندساً', 'mem.add': 'أضف', 'mem.remove': 'احذف',
  'mem.none': 'لا توجد معلومات محفوظة بعد. اكتب /تذكر ثم المعلومة في المحادثة، أو أضفها هنا.', 'mem.auto': 'تعلّمها',
  'mem.saved': 'حُفظت في الذاكرة.', 'mem.empty': 'اكتب المعلومة بعد /تذكر، مثل: /تذكر أفضّل الإجابات المختصرة', 'mem.btn': 'الذاكرة ({n})',
  'mem.off': 'الذاكرة متوقفة، فلن تُضاف هذه المعلومات للمحادثة.',
});

Object.assign(DICT.en, {
  'cl.search': 'Search chats…', 'cl.noResults': 'No results.', 'cl.all': 'All', 'cl.folders': 'Folders',
  'cl.pin': 'Pin to top', 'cl.unpin': 'Unpin', 'cl.move': 'Move to folder', 'cl.noFolder': 'No folder',
  'cl.newFolder': 'New folder…', 'cl.newFolderPh': 'Folder name, e.g. Study', 'cl.confirmDelete': 'Click again to delete',
  'cl.g.pinned': 'Pinned', 'cl.g.today': 'Today', 'cl.g.yesterday': 'Yesterday', 'cl.g.week': 'Last 7 days', 'cl.g.month': 'Last 30 days', 'cl.g.older': 'Older',
  'bk.title': 'Chat backup', 'bk.desc': 'All your chats in one file, with the memory, instructions and personas, to keep or move to another computer. Restoring adds chats and deletes nothing.',
  'bk.save': 'Save a backup…', 'bk.restore': 'Restore from file…', 'bk.saved': '{n} chats saved.',
  'bk.restored': '{a} chats added, {u} updated, {s} left as they are.', 'err.backup-invalid': 'This file is not a Nakhla AI chats backup.',
  'ps.choose': 'Choose a persona for the chat', 'ps.manage': 'Manage personas…', 'ps.custom': 'A persona you made', 'ps.title': 'Personas',
  'ps.intro': 'A persona sets how the model replies in the chat. Write its instructions as you like, e.g. "You are a fitness coach; suggest exercises that suit my age and weight".',
  'ps.name': 'Persona name', 'ps.prompt': 'Persona instructions, e.g. You are a home cook; suggest recipes with exact amounts and numbered steps.',
  'ps.add': 'Add', 'ps.update': 'Save changes', 'ps.new': 'New', 'ps.edit': 'Edit', 'ps.remove': 'Delete', 'ps.close': 'Close',
  'ps.none': 'No personas of your own yet.', 'ps.saved': '"{n}" saved.', 'err.persona-invalid': 'Write the name and the instructions.',
  'ps.desc': 'Ready-made personas and your own, chosen for each chat from the chat header.',
  'mem.title': 'Memory', 'mem.desc': 'Facts about you added to every chat, so you do not have to repeat them. They stay on this computer.',
  'mem.enable': 'Use the memory in chats', 'mem.ph': 'e.g. My name is Salem and I am an engineer', 'mem.add': 'Add', 'mem.remove': 'Delete',
  'mem.none': 'Nothing saved yet. Type /remember and the fact in a chat, or add it here.', 'mem.auto': 'learned',
  'mem.saved': 'Saved to the memory.', 'mem.empty': 'Write the fact after /remember, e.g. /remember I prefer short answers', 'mem.btn': 'Memory ({n})',
  'mem.off': 'The memory is off, so these facts are not added to the chat.',
});
