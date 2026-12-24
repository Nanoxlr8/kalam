<div dir="rtl" align="right">

# كلام

اتكلم بدل ما تكتب، في أي برنامج على ويندوز. دوس **F8** واتكلم عربي أو إنجليزي أو الاتنين في جملة واحدة، وسيب الزرار: الكلام بيتكتب مكان المؤشر.

- **التثبيت:** افتح آخر تشغيل ناجح في [صفحة CI](../../actions/workflows/ci.yml?query=is%3Asuccess) وانت داخل بحسابك على GitHub، ونزّل **Kalam-Setup** من تحت، وفك الضغط وشغّل `Kalam-Setup.exe`. الملف مش موقّع، فلو ويندوز قال إن البرنامج مش معروف: **More info** وبعدها **Run anyway**.
- **المفتاح:** كلام بيطلب منك أول مرة مفتاح مجاني من جوجل، وبيوريك تجيبه إزاي.
- **الخصوصية:** مع المفتاح المجاني جوجل ممكن تستخدم التسجيلات لتحسين منتجاتها، وممكن ناس تراجعها. لشغل العملاء استخدم مفتاح مدفوع أو المحرك اللي بيشتغل على جهازك من غير نت.
- **لو كنت بتستخدم كلام 1:** ثبّت فوقه، وسجلك وقاموسك وإعداداتك هيفضلوا زي ما هم.

</div>

<img src="docs/images/home-ar.png" alt="الصفحة الرئيسية بالعربي">

# Kalam

Talk instead of typing, in any Windows app. Hold **F8**, speak Arabic, English or both in one sentence, let go, and the text is where your cursor is.

<img src="docs/images/home.png" alt="The home page">

## What it does

- **Writes while you talk**, so there is little left to wait for when you let go.
- **Keeps mixed speech mixed:** «بكرة عندنا meeting مع الـ client» comes out with the English words in English letters. It knows Egyptian, Gulf, Levantine and formal Arabic.
- **Three styles:** *Smart* drops “umm” and false starts, *Exact* keeps every word, *Rewrite* makes polished text of it. You can choose one per app.
- **Loses nothing:** every recording is on your disk before it is sent. If the internet is gone, it is written later.
- **Learns your words:** a dictionary for names and terms, and snippets for text you use often.
- **Stays small:** one program without Python or Electron, and nothing to do for your processor while you are not talking.

| | |
|---|---|
| <img src="docs/images/history.png" alt="History"> | <img src="docs/images/dictionary.png" alt="Dictionary, in Arabic"> |
| <img src="docs/images/engines.png" alt="Speech engines"> | <img src="docs/images/usage.png" alt="Usage and limits"> |

## Install

You need 64-bit Windows 10 (version 1809) or newer.

1. Signed in to GitHub, open the newest green run on the [CI page](../../actions/workflows/ci.yml?query=is%3Asuccess) and download **Kalam-Setup** under *Artifacts*. Unzip it and run `Kalam-Setup.exe`. It needs no administrator password.
2. The installer is not signed, so Windows SmartScreen may say it does not know it. Choose **More info**, then **Run anyway**. The `.sha256` file in the same zip lets you check the download.
3. Kalam asks for a free Gemini key and shows you how to get one at [Google AI Studio](https://aistudio.google.com/apikey).

Coming from Kalam 1? Install over it. History, dictionary, snippets, settings and key are taken over, and the old one is stopped so that two do not type at once.

## Keys

| | |
|---|---|
| Hold **F8** | Talk, let go to finish |
| Tap **F8** | Start, tap again to finish |
| **Esc** | Cancel; the recording stays in the history |
| **Shift+F8** | Type the last text again |
| **Ctrl+F8** | Change the selected text by voice: “make this shorter” |

All of them can be changed in Settings, also to a side button of the mouse.

## Your voice and your privacy

- With a **free** Gemini key, Google may use your recordings to improve its products, and people may review them. For client work or anything private, use a paid key or the offline engine.
- The **offline engine** is an optional download in Settings → Engines. It runs on your PC: no internet, and nothing leaves it. It needs a reasonably fast PC and can be slower.
- ElevenLabs and Groq can be added as backups, with their own keys and terms.
- History, recordings and settings stay in `%APPDATA%\Kalam`, and keys are encrypted for your Windows account. Recordings are deleted after 7 days; you can change that. Kalam takes no screenshots, and the text around the cursor is only read to get spaces and capitals right, which you can switch off.

## Build

With [Rust](https://rustup.rs) on Windows, and [NSIS](https://nsis.sourceforge.io) for the installer:

```
cargo build --release
makensis -DVERSION=2.0.0 -DEXE=..\target\release\Kalam.exe installer\kalam.nsi
```

`cargo test` runs everything that needs no desktop, on any system. `ui/index.html?mock` opens the main window in a browser without the program. How it works inside: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/BRIDGE.md](docs/BRIDGE.md).
