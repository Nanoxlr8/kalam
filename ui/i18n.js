'use strict';
/* Every word on screen. An entry with {one, two, few, many, other} picks its form by the number {n}. */
window.KalamStrings = {
  en: {
    app_name: 'Kalam',
    pages: 'Pages',
    home: 'Home', history: 'History', snippets: 'Snippets', dictionary: 'Dictionary', apps: 'Apps', usage: 'Usage', settings: 'Settings',
    theme_to_dark: 'Switch to dark', theme_to_light: 'Switch to light',

    // general
    start: 'Start', stop: 'Stop', cancel: 'Cancel', retry: 'Try again', try_again: 'Try again', undo: 'Undo', saved: 'Saved', deleted: 'Deleted',
    copy: 'Copy', copied: 'Copied', copy_literal: 'Copy exact words', copied_literal: 'Exact words copied', delete: 'Delete', remove: 'Remove',
    open: 'Open', show: 'Show', next: 'Next', back: 'Back', dismiss: 'Dismiss', today: 'Today', yesterday: 'Yesterday',
    no_answer: 'No answer. Check your connection and try again.',
    failed_generic: 'That did not work', not_saved: 'Not saved yet', load_failed: 'Could not load this page',
    open_from_app: 'This page only works inside Kalam. Open Kalam from the Start menu.',

    // numbers
    n_secs: '{v} s', secs: 'seconds', span_s: '{n} sec', span_m: '{n} min', span_h: '{n} h', span_hm: '{h} h {m} min',
    n_words: { one: '{n} word', other: '{n} words' }, words: { one: 'word', other: 'words' },
    n_dictations: { one: '{n} dictation', other: '{n} dictations' }, dictations: { one: 'dictation', other: 'dictations' },
    n_minutes: { one: '{n} minute', other: '{n} minutes' }, n_days: { one: '{n} day', other: '{n} days' },

    // home
    phase_idle: 'Ready', phase_no_key: 'One step left', phase_arming: 'Opening the microphone', phase_listening: 'Listening', phase_working: 'Writing',
    phase_done: 'Done', phase_held: 'Your text is waiting', phase_notice: 'Ready', phase_error: 'Something went wrong',
    hero_idle: 'Hold {key} and talk', hero_no_key: 'Add your free Google key',
    hero_arming: 'One moment…', hero_listening: 'Go ahead, I’m listening', hero_working: 'Writing it down…',
    hero_held: 'Not typed. Your text is below.', hero_error: 'That didn’t work',
    hero_sub: 'Works in any app. Tap once instead to talk hands-free. {esc} cancels.',
    hero_no_key_sub: 'It takes a minute and costs nothing. After that, hold the key in any app and talk.',
    add_key: 'Add a key',
    mode: 'Style', mode_note: 'You can also switch it from the pill.',
    mode_smart: 'Smart', mode_smart_note: 'Drops “umm” and false starts, adds punctuation and lists. Keeps your words.',
    mode_exact: 'Exact', mode_exact_note: 'What you said, word for word, with punctuation.',
    mode_rewrite: 'Rewrite', mode_rewrite_note: 'Turns it into clear, polished writing with the same facts.',
    last: 'Last dictation', last_empty: 'The last thing you say will show here, ready to copy.',
    speed: 'Speed', speed_note: 'from key up to text', speed_empty: 'Dictate something to see how fast it is.', speed_chart: 'Your latest dictations, oldest to newest',
    usually: 'Usually', slowest: 'Slowest 10%',
    time_saved: 'saved over typing', streak: { one: 'day in a row', other: 'days in a row' },
    total_so_far: '{words} so far, {time} saved',
    days_chart: 'Words per day, last {n} days',
    engines: 'Engines', engine_settings: 'Engine settings', engine_ready: 'Ready', engine_no_key: 'No key', engine_not_installed: 'Not installed', engine_soon: 'Back in a moment', engine_resting: 'Back at {time}',
    pending_note: {
      one: '1 recording is waiting for the internet. It will be written by itself.',
      other: '{n} recordings are waiting for the internet. They will be written by themselves.',
    },

    // history
    history_lead: 'Everything you dictated. It stays on this PC.',
    search: 'Search', clear_search: 'Clear search', filter: 'Show', filter_all: 'All', filter_failed: 'Didn’t work',
    clear_all: 'Clear history', clear_all_sure: 'Delete everything for good?', clear_all_note: 'Deletes all texts and recordings. The usage numbers stay.', history_cleared: 'History deleted',
    delete_sure: 'Delete?',
    play: 'Play recording', pause: 'Pause', play_failed: 'This recording could not be played',
    correct: 'Fix the text', correct_done: 'Done', correct_hint: 'Kalam learns from what you fix. Ctrl + Enter when done.',
    suggest_title: 'Always write it this way?', suggest_added: 'Added to the dictionary',
    spoken: '{time} spoken', tag_edit: 'Voice edit',
    row_working: 'Being written…', row_waiting: 'Saved. It will be written when the internet is back.', row_cancelled: 'You cancelled this one. The recording is still here.',
    retry_slow: 'No answer yet. Try again in a moment.', load_more: 'Load more', show_all: 'Show all of it',
    none_found: 'Nothing found', none_found_text: 'No dictation contains “{search}”.',
    none_failed: 'Nothing failed', none_failed_text: 'Every dictation became text.',
    history_empty: 'Nothing here yet', history_empty_text: 'Hold {key} in any app and say something.',

    // where the text went
    typed: 'Typed', typed_in: 'Typed in {app}', delivered: 'Delivered', delivered_to: 'Delivered to {app}', sent: 'Sent', sent_to: 'Sent to {app}',
    held_target_gone: 'Not typed: the window was closed', held_no_text_field: 'Not typed: no text box was selected', held_password: 'Not typed: that is a password box',
    held_read_only: 'Not typed: that text can’t be edited', held_elevated: 'Not typed: that app runs as administrator', held_modifiers_held: 'Not typed: Ctrl, Alt, Shift or Windows stayed down',
    held_target_busy: 'Not typed: that app was frozen', held_user_moved_on: 'Not typed: you had moved on to something else',
    held_copy_only: 'Copied, not typed', held_error: 'Not typed',

    // why it failed
    fail_no_speech: 'No speech heard', fail_no_api_key: 'No key yet. Add one and try this again.', fail_bad_api_key: 'The key was refused. Check it and try this again.',
    fail_rate_limited: { one: 'Free limit reached. Try again in {n} second.', other: 'Free limit reached. Try again in {n} seconds.' }, fail_rate_limited_soon: 'Free limit reached. Try again in a little while.',
    fail_offline: 'No internet. The recording is safe.', fail_timeout: 'No engine answered in time. The recording is safe.', fail_server: 'The speech service had a problem. The recording is safe.',
    fail_rejected: 'The result did not look like your words, so it was not typed.',
    fail_mic_unavailable: 'Could not open {mic}', fail_mic_unavailable_unnamed: 'Could not open the microphone',
    fail_mic_silent: '{mic} gave no sound', fail_mic_silent_unnamed: 'The microphone gave no sound', fail_internal: 'Something went wrong. The recording is safe.',
    open_keys: 'Open keys', check_mic: 'Check microphone',

    // snippets
    snip_lead: 'Say a short phrase and Kalam types the whole text. Works alone or in the middle of a sentence.',
    snip_add: 'New snippet', snip_say: 'When I say', snip_type: 'Kalam types', snip_say_ph: 'my email', snip_type_ph: 'The full text, as many lines as you like',
    snip_empty: 'No snippets yet', snip_empty_text: 'Good for your email, address, bank details or a reply you send all the time.', snip_example: 'Start with “my email”', snip_example_trigger: 'my email',
    need_trigger: 'Add the phrase you will say, and it saves.', need_text: 'Add the text to type, and it saves.', taken_trigger: 'Another snippet already uses this phrase.',

    // dictionary
    dict_lead: 'Teach Kalam your names and terms, and fix what it keeps getting wrong.',
    vocab: 'Words to know', vocab_lead: 'Names, brands and terms, spelled the way you want them.', vocab_ph: 'Add a word, then Enter', remove_word: 'Remove {word}', word_removed: '{word} removed',
    words_added: { one: 'Word added', other: '{n} words added' },
    repl: 'Always replace', repl_lead: 'When Kalam writes one thing and you want another.', repl_add: 'Add', repl_from: 'When it writes', repl_to: 'Write this', repl_empty: 'Nothing to replace yet. When you fix a text in History, Kalam suggests entries for here.',
    need_from: 'Add the word Kalam gets wrong, and it saves.', need_to: 'Add the right word, and it saves.', taken_from: 'This word is already in the list.',

    // apps
    apps_lead: 'Kalam adapts to each app by itself. Add an app here only when you want something different in it.',
    apps_empty: 'No app has its own rules', apps_empty_text: 'For example: Exact in WhatsApp, or a formal Rewrite in Outlook.',
    app: 'App', app_add: 'Add app', app_add_ph: 'App name, like Word or whatsapp.exe', app_style: 'Tone', tone_needs_rewrite: 'The tone is used by Rewrite only. Choose Rewrite as the style here.', app_style_ph: 'e.g. short and friendly', app_private: 'Private', app_private_note: 'Never read the text around the cursor in this app',
    same_as_usual: 'As usual', need_exe: 'Add the app name.', taken_exe: 'This app is already in the list.',

    // usage
    usage_lead: 'What you dictated, and how much of the free limits is left.',
    period: 'Period', period_7d: '7 days', period_30d: '30 days', of_speech: 'of speech', if_paid: 'on a paid plan', words_per_day: 'Words per day',
    col_engine: 'Engine', col_done: 'Done', col_failed: 'Failed', col_words: 'Words', col_audio: 'Speech', col_typical: 'Usual', col_slow: 'Slowest 10%', col_cost: 'If paid',
    cost_note: 'With a free key you pay nothing. The amounts show what the same use would cost on a paid plan.',
    usage_empty: 'Nothing in this period', usage_empty_text: 'Your numbers show up after the first dictation.',
    limits: 'Free limits', limits_lead: 'When an engine reaches its limit, Kalam uses the next one. You don’t have to do anything.',
    limit_rpd: 'Today', limit_rpm: 'This minute', limit_tpm: 'Audio units this minute', limit_none: 'No published limit', limit_resets: 'Today’s count starts again in {time}.',
    of_limit: '{used} of {limit}', no_limit: '{used}, no limit',

    // settings
    settings_lead: 'Changes save by themselves.',
    tab_dictation: 'Dictation', tab_engines: 'Engines', tab_typing: 'Typing', tab_privacy: 'Privacy', tab_look: 'Look', tab_data: 'Data',

    hotkeys: 'Keys', hotkey_main: 'Dictate', hotkey_main_note: 'Hold to talk, or tap to start and stop.', hotkey_paste: 'Type the last text again', hotkey_paste_note: 'Works anywhere, any time.',
    hotkey_edit: 'Edit selected text by voice', hotkey_edit_note: 'Select some text, hold the key and say what to change.',
    hotkey_change: 'Press to change', hotkey_press: 'Press a key or side mouse button', hotkey_off: 'Turn off', hotkey_none: 'Off', hotkey_failed: 'The key was not changed.',
    hotkey_in_use: 'Another app already uses {key}.', hotkey_anyway: 'Use it anyway', hotkey_reserved: 'Windows needs {key} for itself. Pick another one.', hotkey_types_text: '{key} types a letter, so it can’t start dictation. Pick a key like F8, or add Ctrl.', hotkey_duplicate: '{key} already does something else in Kalam.',

    mic: 'Microphone', mic_which: 'Microphone in use', mic_note: 'Kalam remembers it, even after you unplug it.', mic_default: 'Windows default', mic_default_named: 'Windows default: {mic}', mic_test: 'Test', mic_stop: 'Stop',
    mic_say: 'Say something…', mic_heard: 'I can hear you', mic_silent: 'No sound yet. Is it muted?', mic_privacy: 'Windows microphone settings', mic_unknown: 'Saved microphone',
    mic_missing_option: '{mic} (not connected)', mic_missing: '{mic} is not connected. Kalam uses the Windows default until it is back.',
    mic_bluetooth: 'Bluetooth microphones take a moment to wake up and sound worse. The laptop’s own microphone usually gives better text.',
    mic_none: 'No microphone found. Plug one in, or allow microphones in Windows.',
    mic_warm: 'Never miss the first word', mic_warm_note: 'Keeps the microphone open between dictations. Windows shows its microphone icon all the time. Nothing is recorded or sent until you press the key.',

    speech: 'Speech', dialect: 'Your Arabic', dialect_note: 'English words inside Arabic stay English.',
    dialect_egyptian: 'Egyptian', dialect_gulf: 'Gulf and Saudi', dialect_levantine: 'Levantine', dialect_msa: 'Formal Arabic', dialect_auto: 'Detect by itself',
    max_minutes: 'Longest recording', max_minutes_note: 'Kalam warns you one minute before the end.',

    keys: 'Accounts', provider_gemini: 'Google Gemini', provider_gemini_note: 'The main engine. A free key is enough for everyday use.',
    provider_elevenlabs: 'ElevenLabs', provider_elevenlabs_note: 'Recommended backup for when Google is slow or full. Very good with Egyptian and English together. Its free plan is for personal use; work needs a paid one.',
    provider_groq: 'Groq', provider_groq_note: 'One more free backup, used when the others can’t answer.',
    provider_local: 'Offline engine', provider_local_note: 'Runs on this PC. Works without internet, and nothing leaves the PC.',
    key_label: '{name} key', key_ph: 'Paste the key here', key_save: 'Save', key_get: 'Get a free key', key_test: 'Test', key_replace: 'Replace', key_remove_sure: 'Remove the key?', key_removed: 'Key removed.',
    key_testing: 'Checking the key…', key_works: 'It works. Answered in {time}.', key_failed: 'The key did not pass.', key_save_anyway: 'Save it anyway', key_other_provider: 'This key is from {name}. Paste it in its own box.',
    free_tier_note: 'With a free key, Google may use your recordings to improve its products, and people may review them. For client work or anything private, use a paid key or the offline engine.',
    local_download: 'Download ({size} MB)', local_downloading: 'Downloading the offline engine', local_ready: 'Installed', local_remove_sure: 'Delete it from this PC?', local_failed: 'The download failed.',

    order: 'Order', order_lead: 'Kalam starts from the top and moves down when an engine is slow, full or has no key.', order_saved: 'Order saved', drag: 'Drag to reorder', move_up: 'Move up', move_down: 'Move down',
    race_backup: 'Ask a second engine when the first is late', race_backup_note: 'You get whichever answer comes first. Uses a little more of the free limits.',
    'engine_gemini-live': 'Gemini Live', 'engine_gemini-live_note': 'Writes while you talk, so the text is ready when you let go.',
    'engine_gemini-clip': 'Gemini Transcribe', 'engine_gemini-clip_note': 'Gets the whole recording after you let go.',
    'engine_gemini-flash': 'Gemini Flash', 'engine_gemini-flash_note': 'Follows your style best, a little slower.',
    engine_elevenlabs: 'ElevenLabs', engine_elevenlabs_note: 'Strong with Arabic and English in one sentence.',
    engine_groq: 'Groq', engine_groq_note: 'A very fast last resort online.',
    engine_local: 'Offline', engine_local_note: 'On this PC, no internet needed.',

    method: 'How text goes in', method_short: 'Goes in by', method_note: 'Automatic picks the safest way for each app. Your clipboard is put back after.',
    method_auto: 'Automatic', method_paste: 'Paste', method_type: 'Type letter by letter', method_copy_only: 'Copy only, don’t type',
    smart_spacing: 'Fit into the sentence', smart_spacing_note: 'Adds the space, capital letter or full stop that belongs where the cursor is.',
    latinize: 'English words in English letters', latinize_note: 'Writes “meeting”, not “ميتنج”.',
    apps_differ: 'Different in some apps?', apps_differ_note: 'Give any app its own style and way of typing.', open_apps: 'Open Apps',

    what_is_sent: 'What the engine sees', app_context: 'Tell it which app I’m in', app_context_note: 'Sends the app’s name only, so an email reads like an email.',
    read_context: 'Look at the text around the cursor', read_context_note: 'For spacing and capitals. It stays on this PC. Password boxes are never read.',
    what_is_kept: 'What this PC keeps', keep_history: 'Keep my texts', keep_history_note: 'Off: a dictation is typed and then forgotten.',
    keep_audio: 'Keep recordings for', keep_audio_note: 'So you can play them or try again. A recording that has not become text yet is always kept.', keep_audio_never: 'Don’t keep',
    never_screenshots: 'Kalam never takes screenshots and never reads other windows.',

    language: 'Language', theme: 'Theme', theme_system: 'Windows', theme_light: 'Light', theme_dark: 'Dark',
    pill: 'The pill on screen', pill_when: 'Show it', pill_when_note: 'The small floating bar that shows Kalam is listening.', pill_always: 'Always', pill_while: 'While dictating',
    pill_place: 'Place', pill_place_note: 'Drag the pill anywhere. It never steals focus from your work.', pill_reset: 'Back to its first place',
    sounds: 'Sounds', sounds_note: 'A soft tone when listening starts and ends.',
    startup: 'Startup', autostart: 'Start with Windows', autostart_note: 'Starts quietly, with only the pill.', autostart_blocked: 'Windows is blocking this. Turn Kalam on in Task Manager, under Startup apps.',

    export: 'Save a copy of my settings', export_note: 'Snippets, dictionary, app rules and settings in one file. Keys are not included.', export_button: 'Export', exported: 'File saved',
    import: 'Bring settings from a file', import_note: 'Replaces the ones you have now.', import_button: 'Import', imported: 'Settings imported',
    data_dir: 'Where your data is', logs: 'Log files', logs_note: 'Useful when you ask for help.',
    welcome_again: 'First-time setup', welcome_again_note: 'Key, microphone and a first try, step by step.', welcome_show: 'Show again', version: 'Kalam {version}',

    // first run
    w_progress: 'Setup steps', w_skip: 'Skip for now', w_finish: 'Start using Kalam',
    w_key_title: 'Talk instead of typing', w_key_lead: 'Kalam turns your voice into text in any app. It needs a free key from Google, once.',
    w_key_1: 'Press “Get a free key” and sign in with your Google account.', w_key_2: 'Press “Create API key”, then copy it.', w_key_3: 'Paste it here. Kalam checks it and saves it.',
    w_other: 'Other ways, without Google',
    w_mic_title: 'Can Kalam hear you?', w_mic_lead: 'Say anything and watch the bar move. If it stays still, pick another microphone.',
    w_try_title: 'Try it now', w_try_lead: 'Hold the key, talk, then let go. The text lands where the cursor is, here and in every other app.',
    w_try_key: 'Your key', w_try_say: 'You can say:', w_try_phrase: 'بكرة عندنا meeting مع الـ client الساعة تلاتة', w_try_ph: 'Your words will land here',
    w_try_done: 'Done in {time}. That’s all there is to it.', w_try_done_plain: 'Done. That’s all there is to it.',
  },

  ar: {
    app_name: 'كلام',
    pages: 'الصفحات',
    home: 'الرئيسية', history: 'السجل', snippets: 'الاختصارات', dictionary: 'القاموس', apps: 'البرامج', usage: 'الاستخدام', settings: 'الإعدادات',
    theme_to_dark: 'خليه غامق', theme_to_light: 'خليه فاتح',

    // general
    start: 'ابدأ', stop: 'خلصت', cancel: 'إلغاء', retry: 'جرّب تاني', try_again: 'جرّب تاني', undo: 'تراجع', saved: 'اتحفظ', deleted: 'اتمسح',
    copy: 'انسخ', copied: 'اتنسخ', copy_literal: 'انسخ الكلام الحرفي', copied_literal: 'الكلام الحرفي اتنسخ', delete: 'امسح', remove: 'شيل',
    open: 'افتح', show: 'وريني', next: 'التالي', back: 'رجوع', dismiss: 'إخفاء', today: 'النهارده', yesterday: 'امبارح',
    no_answer: 'مفيش رد. اتأكد من النت وجرّب تاني.',
    failed_generic: 'ما نفعتش', not_saved: 'لسه ما اتحفظش', load_failed: 'الصفحة ما فتحتش',
    open_from_app: 'الصفحة دي بتشتغل من جوه كلام بس. افتح كلام من قايمة ابدأ.',

    // numbers
    n_secs: '{v} ثانية', secs: 'ثانية', span_s: { one: 'ثانية', two: 'ثانيتين', few: '{n} ثواني', other: '{n} ثانية' },
    span_m: { one: 'دقيقة', two: 'دقيقتين', few: '{n} دقايق', other: '{n} دقيقة' }, span_h: { one: 'ساعة', two: 'ساعتين', few: '{n} ساعات', other: '{n} ساعة' }, span_hm: '{h} س {m} د',
    n_words: { zero: '{n} كلمة', one: 'كلمة واحدة', two: 'كلمتين', few: '{n} كلمات', other: '{n} كلمة' }, words: { few: 'كلمات', other: 'كلمة' },
    n_dictations: { zero: '{n} مرة', one: 'مرة واحدة', two: 'مرتين', few: '{n} مرات', other: '{n} مرة' }, dictations: { few: 'مرات إملاء', other: 'مرة إملاء' },
    n_minutes: { one: 'دقيقة واحدة', two: 'دقيقتين', few: '{n} دقايق', other: '{n} دقيقة' }, n_days: { one: 'يوم واحد', two: 'يومين', few: '{n} أيام', other: '{n} يوم' },

    // home
    phase_idle: 'جاهز', phase_no_key: 'فاضل خطوة واحدة', phase_arming: 'بفتح المايك', phase_listening: 'سامعك', phase_working: 'بكتب',
    phase_done: 'تمام', phase_held: 'النص مستنيك', phase_notice: 'جاهز', phase_error: 'حصلت مشكلة',
    hero_idle: 'خليك دايس على {key} واتكلم', hero_no_key: 'حط مفتاح جوجل المجاني',
    hero_arming: 'ثانية واحدة…', hero_listening: 'اتكلم، أنا سامعك', hero_working: 'بكتب كلامك…',
    hero_held: 'النص ما اتكتبش، هتلاقيه تحت', hero_error: 'ما نفعتش المرة دي',
    hero_sub: 'شغال في أي برنامج. أو دوس مرة واحدة واتكلم من غير ما تفضل دايس. {esc} للإلغاء.',
    hero_no_key_sub: 'دقيقة واحدة وببلاش. بعدها خليك دايس على الزرار في أي برنامج واتكلم.',
    add_key: 'حط المفتاح',
    mode: 'الأسلوب', mode_note: 'تقدر تغيّره كمان من الشريط الصغير.',
    mode_smart: 'ذكي', mode_smart_note: 'بيشيل الـ «امم» والتكرار، ويحط علامات الترقيم والقوايم. كلامك زي ما هو.',
    mode_exact: 'حرفي', mode_exact_note: 'اللي قلته بالظبط كلمة كلمة، مع علامات الترقيم.',
    mode_rewrite: 'صياغة', mode_rewrite_note: 'بيحوّل كلامك لنص مرتب ومظبوط، بنفس المعلومات.',
    last: 'آخر إملاء', last_empty: 'آخر حاجة تقولها هتظهر هنا، جاهزة للنسخ.',
    speed: 'السرعة', speed_note: 'من ما تسيب الزرار لحد النص', speed_empty: 'قول أي حاجة وهتشوف السرعة هنا.', speed_chart: 'آخر مرات الإملاء، من القديم للجديد',
    usually: 'في العادي', slowest: 'أبطأ 10%',
    time_saved: 'وفّرتها عن الكتابة', streak: { few: 'أيام ورا بعض', other: 'يوم ورا بعض' },
    total_so_far: '{words} لحد دلوقتي، ووفّرت {time}',
    days_chart: 'الكلمات في اليوم، آخر {n} يوم',
    engines: 'المحركات', engine_settings: 'إعدادات المحركات', engine_ready: 'جاهز', engine_no_key: 'محتاج مفتاح', engine_not_installed: 'مش متثبت', engine_soon: 'راجع حالًا', engine_resting: 'راجع {time}',
    pending_note: {
      one: 'في تسجيل واحد مستني النت، وهيتكتب لوحده.', two: 'في تسجيلين مستنيين النت، وهيتكتبوا لوحدهم.',
      few: 'في {n} تسجيلات مستنية النت، وهتتكتب لوحدها.', other: 'في {n} تسجيل مستني النت، وهيتكتبوا لوحدهم.',
    },

    // history
    history_lead: 'كل اللي أمليته، ومحفوظ على جهازك بس.',
    search: 'دوّر', clear_search: 'امسح البحث', filter: 'اعرض', filter_all: 'الكل', filter_failed: 'اللي ما نفعش',
    clear_all: 'امسح السجل', clear_all_sure: 'تمسح كله نهائي؟', clear_all_note: 'بيمسح كل النصوص والتسجيلات. أرقام الاستخدام بتفضل.', history_cleared: 'السجل اتمسح',
    delete_sure: 'تمسحه؟',
    play: 'شغّل التسجيل', pause: 'وقّف', play_failed: 'التسجيل ده ما اشتغلش',
    correct: 'صلّح النص', correct_done: 'تمام', correct_hint: 'كلام بيتعلم من تصليحك. Ctrl + Enter لما تخلص.',
    suggest_title: 'يكتبها كده على طول؟', suggest_added: 'اتضافت للقاموس',
    spoken: 'اتكلمت {time}', tag_edit: 'تعديل بالصوت',
    row_working: 'بيتكتب…', row_waiting: 'محفوظ، وهيتكتب أول ما النت يرجع.', row_cancelled: 'إنت لغيت ده. التسجيل لسه موجود.',
    retry_slow: 'لسه مفيش رد. جرّب تاني كمان شوية.', load_more: 'هات كمان', show_all: 'وريني الباقي',
    none_found: 'مفيش نتيجة', none_found_text: 'مفيش كلام فيه «{search}».',
    none_failed: 'كله تمام', none_failed_text: 'كل اللي قلته اتكتب.',
    history_empty: 'لسه مفيش حاجة', history_empty_text: 'خليك دايس على {key} في أي برنامج وقول أي حاجة.',

    // where the text went
    typed: 'اتكتب', typed_in: 'اتكتب في {app}', delivered: 'وصل', delivered_to: 'وصل لـ {app}', sent: 'اتبعت', sent_to: 'اتبعت لـ {app}',
    held_target_gone: 'ما اتكتبش: الشباك اتقفل', held_no_text_field: 'ما اتكتبش: ما كنتش واقف في مكان كتابة', held_password: 'ما اتكتبش: دي خانة باسورد',
    held_read_only: 'ما اتكتبش: النص ده ما بيتعدلش', held_elevated: 'ما اتكتبش: البرنامج شغال كمسؤول (Administrator)', held_modifiers_held: 'ما اتكتبش: زرار Ctrl أو Alt أو Shift أو Windows فضل مضغوط',
    held_target_busy: 'ما اتكتبش: البرنامج كان مهنّج', held_user_moved_on: 'ما اتكتبش: كنت بدأت تكتب في مكان تاني',
    held_copy_only: 'اتنسخ من غير كتابة', held_error: 'ما اتكتبش',

    // why it failed
    fail_no_speech: 'ما سمعتش كلام', fail_no_api_key: 'لسه مفيش مفتاح. حط واحد وجرّب ده تاني.', fail_bad_api_key: 'المفتاح مرفوض. راجعه وجرّب ده تاني.',
    fail_rate_limited: { one: 'وصلت للحد المجاني. جرّب بعد ثانية.', two: 'وصلت للحد المجاني. جرّب بعد ثانيتين.', few: 'وصلت للحد المجاني. جرّب بعد {n} ثواني.', other: 'وصلت للحد المجاني. جرّب بعد {n} ثانية.' }, fail_rate_limited_soon: 'وصلت للحد المجاني. جرّب كمان شوية.',
    fail_offline: 'مفيش نت. التسجيل محفوظ.', fail_timeout: 'مفيش محرك رد في الوقت. التسجيل محفوظ.', fail_server: 'خدمة الكلام فيها مشكلة. التسجيل محفوظ.',
    fail_rejected: 'اللي رجع مش شبه كلامك، فما اتكتبش.',
    fail_mic_unavailable: 'ما عرفتش أفتح {mic}', fail_mic_unavailable_unnamed: 'ما عرفتش أفتح المايك',
    fail_mic_silent: 'مفيش صوت جاي من {mic}', fail_mic_silent_unnamed: 'مفيش صوت جاي من المايك', fail_internal: 'حصلت مشكلة. التسجيل محفوظ.',
    open_keys: 'افتح المفاتيح', check_mic: 'راجع المايك',

    // snippets
    snip_lead: 'قول كلمة قصيرة وكلام يكتب بدالها النص كله. بتشتغل لوحدها أو في نص الجملة.',
    snip_add: 'اختصار جديد', snip_say: 'لما أقول', snip_type: 'كلام يكتب', snip_say_ph: 'ايميلي', snip_type_ph: 'النص كامل، على قد ما تحب من سطور',
    snip_empty: 'لسه مفيش اختصارات', snip_empty_text: 'تنفع لإيميلك أو عنوانك أو رقم الحساب أو رد بتبعته كل شوية.', snip_example: 'ابدأ بـ «ايميلي»', snip_example_trigger: 'ايميلي',
    need_trigger: 'اكتب الكلمة اللي هتقولها وهيتحفظ لوحده.', need_text: 'اكتب النص المطلوب وهيتحفظ لوحده.', taken_trigger: 'في اختصار تاني بنفس الكلمة.',

    // dictionary
    dict_lead: 'علّم كلام الأسماء والمصطلحات بتاعتك، وصلّح اللي بيغلط فيه.',
    vocab: 'كلمات يعرفها', vocab_lead: 'أسماء وماركات ومصطلحات، مكتوبة زي ما تحبها.', vocab_ph: 'اكتب كلمة ودوس Enter', remove_word: 'شيل {word}', word_removed: '{word} اتشالت',
    words_added: { one: 'الكلمة اتضافت', two: 'كلمتين اتضافوا', few: '{n} كلمات اتضافوا', other: '{n} كلمة اتضافوا' },
    repl: 'استبدال على طول', repl_lead: 'لما كلام يكتب حاجة وإنت عايز غيرها.', repl_add: 'ضيف', repl_from: 'لما يكتب', repl_to: 'خليها', repl_empty: 'لسه مفيش استبدال. لما تصلّح نص في السجل، كلام هيقترح عليك تضيف هنا.',
    need_from: 'اكتب الكلمة اللي بيغلط فيها وهتتحفظ.', need_to: 'اكتب الكلمة الصح وهتتحفظ.', taken_from: 'الكلمة دي موجودة في القايمة.',

    // apps
    apps_lead: 'كلام بيتأقلم مع كل برنامج لوحده. ضيف برنامج هنا بس لو عايز فيه حاجة مختلفة.',
    apps_empty: 'مفيش برنامج ليه قواعد خاصة', apps_empty_text: 'مثلًا: حرفي في WhatsApp، أو صياغة رسمية في Outlook.',
    app: 'البرنامج', app_add: 'ضيف برنامج', app_add_ph: 'اسم البرنامج، زي Word أو whatsapp.exe', app_style: 'النبرة', tone_needs_rewrite: 'النبرة بتشتغل مع «صياغة» بس. اختارها كأسلوب هنا.', app_style_ph: 'مثلًا: قصير وودود', app_private: 'خاص', app_private_note: 'ما يقراش النص اللي حوالين المؤشر في البرنامج ده',
    same_as_usual: 'زي العادي', need_exe: 'اكتب اسم البرنامج.', taken_exe: 'البرنامج ده موجود في القايمة.',

    // usage
    usage_lead: 'أمليت قد إيه، وفاضل قد إيه من الحد المجاني.',
    period: 'المدة', period_7d: '7 أيام', period_30d: '30 يوم', of_speech: 'كلام', if_paid: 'لو الباقة مدفوعة', words_per_day: 'الكلمات في اليوم',
    col_engine: 'المحرك', col_done: 'نجح', col_failed: 'فشل', col_words: 'كلمات', col_audio: 'كلام', col_typical: 'في العادي', col_slow: 'أبطأ 10%', col_cost: 'لو مدفوع',
    cost_note: 'بالمفتاح المجاني مش بتدفع حاجة. المبالغ دي بتوريك نفس الاستخدام كان هيكلف كام على باقة مدفوعة.',
    usage_empty: 'مفيش حاجة في المدة دي', usage_empty_text: 'الأرقام هتظهر بعد أول إملاء.',
    limits: 'الحد المجاني', limits_lead: 'لما محرك يوصل لحده، كلام بيكمّل باللي بعده لوحده. مش محتاج تعمل حاجة.',
    limit_rpd: 'النهارده', limit_rpm: 'الدقيقة دي', limit_tpm: 'وحدات الصوت في الدقيقة دي', limit_none: 'مفيش حد معلن', limit_resets: 'عدّاد النهارده بيبدأ من جديد بعد {time}.',
    of_limit: '{used} من {limit}', no_limit: '{used}، من غير حد',

    // settings
    settings_lead: 'أي تغيير بيتحفظ لوحده.',
    tab_dictation: 'الإملاء', tab_engines: 'المحركات', tab_typing: 'الكتابة', tab_privacy: 'الخصوصية', tab_look: 'الشكل', tab_data: 'البيانات',

    hotkeys: 'الزراير', hotkey_main: 'الإملاء', hotkey_main_note: 'خليك دايس واتكلم، أو دوسة تبدأ ودوسة تخلص.', hotkey_paste: 'اكتب آخر نص تاني', hotkey_paste_note: 'شغال في أي مكان وأي وقت.',
    hotkey_edit: 'عدّل النص المتحدد بصوتك', hotkey_edit_note: 'حدد نص، خليك دايس على الزرار، وقول عايز تغيّر إيه.',
    hotkey_change: 'دوس عشان تغيّره', hotkey_press: 'دوس أي زرار أو زرار الماوس الجانبي', hotkey_off: 'اقفله', hotkey_none: 'مقفول', hotkey_failed: 'الزرار ما اتغيرش.',
    hotkey_in_use: 'في برنامج تاني بيستخدم {key}.', hotkey_anyway: 'استخدمه برضه', hotkey_reserved: 'ويندوز محتاج {key} لنفسه. اختار غيره.', hotkey_types_text: '{key} بيكتب حرف، فمش هينفع يبدأ الإملاء. اختار زرار زي F8 أو زوّد معاه Ctrl.', hotkey_duplicate: '{key} بيعمل حاجة تانية في كلام.',

    mic: 'المايك', mic_which: 'المايك المستخدم', mic_note: 'كلام بيفتكره حتى لو فصلته ورجّعته.', mic_default: 'اختيار ويندوز', mic_default_named: 'اختيار ويندوز: {mic}', mic_test: 'جرّبه', mic_stop: 'وقّف',
    mic_say: 'قول أي حاجة…', mic_heard: 'سامعك', mic_silent: 'لسه مفيش صوت. المايك مقفول؟', mic_privacy: 'إعدادات المايك في ويندوز', mic_unknown: 'المايك المحفوظ',
    mic_missing_option: '{mic} (مش متوصل)', mic_missing: '{mic} مش متوصل. كلام شغال باختيار ويندوز لحد ما يرجع.',
    mic_bluetooth: 'مايك البلوتوث بياخد لحظة عشان يصحى وصوته أضعف. مايك اللابتوب نفسه بيطلع نص أحسن في الغالب.',
    mic_none: 'مفيش مايك. وصّل واحد، أو اسمح بالمايك من إعدادات ويندوز.',
    mic_warm: 'ما تضيعش أول كلمة', mic_warm_note: 'بيسيب المايك مفتوح بين كل إملاء والتاني. علامة المايك في ويندوز هتفضل ظاهرة. ولا حاجة بتتسجل أو بتتبعت غير لما تدوس الزرار.',

    speech: 'الكلام', dialect: 'لهجتك', dialect_note: 'الكلمات الإنجليزي وسط العربي بتفضل إنجليزي.',
    dialect_egyptian: 'مصري', dialect_gulf: 'خليجي وسعودي', dialect_levantine: 'شامي', dialect_msa: 'فصحى', dialect_auto: 'يعرفها لوحده',
    max_minutes: 'أطول تسجيل', max_minutes_note: 'كلام بينبهك قبل النهاية بدقيقة.',

    keys: 'الحسابات', provider_gemini: 'Google Gemini', provider_gemini_note: 'المحرك الأساسي. المفتاح المجاني يكفي الاستخدام اليومي.',
    provider_elevenlabs: 'ElevenLabs', provider_elevenlabs_note: 'احتياطي ننصحك بيه لما جوجل يبطّأ أو يوصل للحد. شاطر جدًا في المصري مع الإنجليزي. الباقة المجانية للاستخدام الشخصي بس، والشغل محتاج باقة مدفوعة.',
    provider_groq: 'Groq', provider_groq_note: 'احتياطي مجاني كمان، بيدخل لما الباقي ما يردش.',
    provider_local: 'محرك من غير نت', provider_local_note: 'شغال على الجهاز نفسه. مش محتاج نت، ومفيش حاجة بتخرج من الجهاز.',
    key_label: 'مفتاح {name}', key_ph: 'الزق المفتاح هنا', key_save: 'احفظ', key_get: 'هات مفتاح مجاني', key_test: 'جرّبه', key_replace: 'غيّره', key_remove_sure: 'تشيل المفتاح؟', key_removed: 'المفتاح اتشال.',
    key_testing: 'بتأكد من المفتاح…', key_works: 'شغال. رد في {time}.', key_failed: 'المفتاح ما نفعش.', key_save_anyway: 'احفظه برضه', key_other_provider: 'المفتاح ده بتاع {name}. الزقه في خانته.',
    free_tier_note: 'بالمفتاح المجاني، جوجل ممكن يستخدم تسجيلاتك في تحسين منتجاته، وممكن ناس تراجعها. لشغل العملا أو أي حاجة خاصة، استخدم مفتاح مدفوع أو المحرك اللي من غير نت.',
    local_download: 'نزّله ({size} ميجا)', local_downloading: 'بينزّل المحرك', local_ready: 'متثبت', local_remove_sure: 'تمسحه من الجهاز؟', local_failed: 'التنزيل ما كملش.',

    order: 'الترتيب', order_lead: 'كلام بيبدأ من فوق، وينزل للي بعده لو المحرك بطيء أو وصل لحده أو من غير مفتاح.', order_saved: 'الترتيب اتحفظ', drag: 'اسحب عشان ترتب', move_up: 'طلّعه فوق', move_down: 'نزّله تحت',
    race_backup: 'اسأل محرك تاني لو الأول اتأخر', race_backup_note: 'بتاخد اللي يرد الأول. بيستهلك شوية زيادة من الحد المجاني.',
    'engine_gemini-live': 'Gemini Live', 'engine_gemini-live_note': 'بيكتب وإنت بتتكلم، فالنص بيبقى جاهز أول ما تسيب الزرار.',
    'engine_gemini-clip': 'Gemini Transcribe', 'engine_gemini-clip_note': 'بياخد التسجيل كله بعد ما تسيب الزرار.',
    'engine_gemini-flash': 'Gemini Flash', 'engine_gemini-flash_note': 'أحسن واحد في الأسلوب، بس أبطأ شوية.',
    engine_elevenlabs: 'ElevenLabs', engine_elevenlabs_note: 'شاطر في العربي مع الإنجليزي في نفس الجملة.',
    engine_groq: 'Groq', engine_groq_note: 'آخر احتياطي على النت، وسريع جدًا.',
    engine_local: 'من غير نت', engine_local_note: 'على الجهاز نفسه، ومش محتاج نت.',

    method: 'النص بيتكتب إزاي', method_short: 'بيتكتب إزاي', method_note: 'التلقائي بيختار أضمن طريقة لكل برنامج. واللي كنت ناسخه بيرجع مكانه.',
    method_auto: 'تلقائي', method_paste: 'لزق', method_type: 'حرف حرف', method_copy_only: 'نسخ بس من غير كتابة',
    smart_spacing: 'يظبط نفسه مع الجملة', smart_spacing_note: 'بيحط المسافة والحرف الكبير والنقطة على حسب مكان المؤشر.',
    latinize: 'الكلمات الإنجليزي بحروف إنجليزي', latinize_note: 'يكتب «meeting» مش «ميتنج».',
    apps_differ: 'عايز حاجة مختلفة في برنامج معين؟', apps_differ_note: 'كل برنامج ممكن يبقى ليه أسلوبه وطريقة كتابته.', open_apps: 'افتح البرامج',

    what_is_sent: 'المحرك بيشوف إيه', app_context: 'قوله أنا في أنهي برنامج', app_context_note: 'بيبعت اسم البرنامج بس، عشان الإيميل يطلع إيميل.',
    read_context: 'بص على النص اللي حوالين المؤشر', read_context_note: 'عشان المسافات والحروف الكبيرة. ما بيخرجش من الجهاز، وخانات الباسورد ما بتتقريش أبدًا.',
    what_is_kept: 'إيه اللي بيتحفظ على الجهاز', keep_history: 'احفظ نصوصي', keep_history_note: 'لو مقفول، الكلام بيتكتب وبعدها يتنسي.',
    keep_audio: 'احفظ التسجيلات لمدة', keep_audio_note: 'عشان تسمعها أو تجرّب تاني. التسجيل اللي لسه ما بقاش نص بيفضل محفوظ دايمًا.', keep_audio_never: 'ما تحفظهاش',
    never_screenshots: 'كلام عمره ما بياخد صورة للشاشة ولا بيقرا الشبابيك التانية.',

    language: 'اللغة', theme: 'الألوان', theme_system: 'زي ويندوز', theme_light: 'فاتح', theme_dark: 'غامق',
    pill: 'الشريط الصغير على الشاشة', pill_when: 'يظهر', pill_when_note: 'الشريط الصغير اللي بيوريك إن كلام سامعك.', pill_always: 'دايمًا', pill_while: 'وقت الإملاء بس',
    pill_place: 'مكانه', pill_place_note: 'اسحبه في أي مكان. عمره ما بيقطع عليك شغلك.', pill_reset: 'رجّعه مكانه الأول',
    sounds: 'الأصوات', sounds_note: 'نغمة خفيفة مع بداية التسجيل ونهايته.',
    startup: 'بداية التشغيل', autostart: 'يفتح مع ويندوز', autostart_note: 'بيفتح في هدوء، الشريط الصغير بس.', autostart_blocked: 'ويندوز مانع ده. شغّل كلام من Task Manager، من صفحة Startup apps.',

    export: 'احفظ نسخة من إعداداتي', export_note: 'الاختصارات والقاموس وقواعد البرامج والإعدادات في ملف واحد. المفاتيح مش معاهم.', export_button: 'تصدير', exported: 'الملف اتحفظ',
    import: 'هات الإعدادات من ملف', import_note: 'بتيجي مكان اللي عندك دلوقتي.', import_button: 'استيراد', imported: 'الإعدادات وصلت',
    data_dir: 'بياناتك محفوظة فين', logs: 'ملفات المتابعة', logs_note: 'بتنفع لما تطلب مساعدة.',
    welcome_again: 'خطوات البداية', welcome_again_note: 'المفتاح والمايك وأول تجربة، خطوة خطوة.', welcome_show: 'وريهالي تاني', version: 'كلام {version}',

    // first run
    w_progress: 'خطوات البداية', w_skip: 'بعدين', w_finish: 'يلا نبدأ',
    w_key_title: 'اتكلم بدل ما تكتب', w_key_lead: 'كلام بيحوّل صوتك لنص في أي برنامج. محتاج منك مفتاح مجاني من جوجل، مرة واحدة بس.',
    w_key_1: 'دوس «هات مفتاح مجاني» وادخل بحساب جوجل بتاعك.', w_key_2: 'دوس «Create API key» وانسخ المفتاح.', w_key_3: 'الزقه هنا، وكلام هيتأكد منه ويحفظه.',
    w_other: 'طرق تانية من غير جوجل',
    w_mic_title: 'كلام سامعك؟', w_mic_lead: 'قول أي حاجة وشوف الشريط بيتحرك. لو ثابت، اختار مايك تاني.',
    w_try_title: 'جرّبه دلوقتي', w_try_lead: 'خليك دايس على الزرار، اتكلم، وسيبه. النص بينزل مكان المؤشر، هنا وفي أي برنامج تاني.',
    w_try_key: 'الزرار بتاعك', w_try_say: 'ممكن تقول:', w_try_phrase: 'بكرة عندنا meeting مع الـ client الساعة تلاتة', w_try_ph: 'كلامك هينزل هنا',
    w_try_done: 'خلص في {time}. هو ده كل الموضوع.', w_try_done_plain: 'تمام. هو ده كل الموضوع.',
  },
};
