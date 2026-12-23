//! Which app is this? Names for the user, the kind of writing it is for, and how far it may be questioned.
//! Pure data and matching, no Windows calls.
use kalam_core::AppKind;

/// How much UI Automation an app gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Everything: type of control, password, text around the caret.
    All,
    /// Electron and WebView2 chat apps: only the text pattern. Asking for more switches their full accessibility mode on.
    TextOnly,
    /// Firefox builds its tree slowly on busy pages, so it is asked once, at key-up.
    Late,
    /// Never. In the VS Code family one careless question turns on "Screen Reader Optimized" mode and breaks the editor;
    /// terminals and remote screens have nothing to tell.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct App {
    pub label: &'static str,
    pub kind: AppKind,
    pub ask: Ask,
}

use AppKind::*;
use Ask::*;

/// `(file name, name for the user, kind, questions)`. Sorted by kind for people, not for the program.
const APPS: &[(&str, &str, AppKind, Ask)] = &[
    ("chrome.exe", "Chrome", Browser, All),
    ("msedge.exe", "Edge", Browser, All),
    ("brave.exe", "Brave", Browser, All),
    ("opera.exe", "Opera", Browser, All),
    ("vivaldi.exe", "Vivaldi", Browser, All),
    ("arc.exe", "Arc", Browser, All),
    ("comet.exe", "Comet", Browser, All),
    ("chromium.exe", "Chromium", Browser, All),
    ("browser.exe", "Yandex Browser", Browser, All),
    ("firefox.exe", "Firefox", Browser, Late),
    ("zen.exe", "Zen", Browser, Late),
    ("librewolf.exe", "LibreWolf", Browser, Late),
    ("waterfox.exe", "Waterfox", Browser, Late),
    ("outlook.exe", "Outlook", Email, All),
    ("olk.exe", "Outlook", Email, All),
    ("hxoutlook.exe", "Mail", Email, All),
    ("thunderbird.exe", "Thunderbird", Email, Late),
    ("mailclient.exe", "eM Client", Email, All),
    ("whatsapp.exe", "WhatsApp", Chat, TextOnly),
    ("whatsapp.root.exe", "WhatsApp", Chat, TextOnly),
    ("telegram.exe", "Telegram", Chat, All),
    ("slack.exe", "Slack", Chat, TextOnly),
    ("discord.exe", "Discord", Chat, TextOnly),
    ("discordptb.exe", "Discord", Chat, TextOnly),
    ("discordcanary.exe", "Discord", Chat, TextOnly),
    ("ms-teams.exe", "Teams", Chat, TextOnly),
    ("teams.exe", "Teams", Chat, TextOnly),
    ("signal.exe", "Signal", Chat, TextOnly),
    ("messenger.exe", "Messenger", Chat, TextOnly),
    ("skype.exe", "Skype", Chat, TextOnly),
    ("lync.exe", "Skype for Business", Chat, All),
    ("zoom.exe", "Zoom", Chat, All),
    ("viber.exe", "Viber", Chat, All),
    ("wechat.exe", "WeChat", Chat, All),
    ("weixin.exe", "WeChat", Chat, All),
    ("claude.exe", "Claude", Chat, TextOnly),
    ("chatgpt.exe", "ChatGPT", Chat, TextOnly),
    ("winword.exe", "Word", Document, All),
    ("powerpnt.exe", "PowerPoint", Document, All),
    ("onenote.exe", "OneNote", Document, All),
    ("notepad.exe", "Notepad", Document, All),
    ("wordpad.exe", "WordPad", Document, All),
    ("acrobat.exe", "Acrobat", Document, All),
    ("acrord32.exe", "Acrobat Reader", Document, All),
    ("soffice.bin", "LibreOffice", Document, All),
    ("wps.exe", "WPS Writer", Document, All),
    ("wpp.exe", "WPS Presentation", Document, All),
    ("notion.exe", "Notion", Document, TextOnly),
    ("obsidian.exe", "Obsidian", Document, TextOnly),
    ("evernote.exe", "Evernote", Document, TextOnly),
    ("excel.exe", "Excel", Spreadsheet, Nothing),
    ("et.exe", "WPS Spreadsheets", Spreadsheet, Nothing),
    ("code.exe", "VS Code", CodeEditor, Nothing),
    ("code - insiders.exe", "VS Code", CodeEditor, Nothing),
    ("vscodium.exe", "VSCodium", CodeEditor, Nothing),
    ("cursor.exe", "Cursor", CodeEditor, Nothing),
    ("windsurf.exe", "Windsurf", CodeEditor, Nothing),
    ("antigravity.exe", "Antigravity", CodeEditor, Nothing),
    ("trae.exe", "Trae", CodeEditor, Nothing),
    ("kiro.exe", "Kiro", CodeEditor, Nothing),
    ("positron.exe", "Positron", CodeEditor, Nothing),
    ("void.exe", "Void", CodeEditor, Nothing),
    ("devenv.exe", "Visual Studio", CodeEditor, All),
    ("notepad++.exe", "Notepad++", CodeEditor, All),
    ("sublime_text.exe", "Sublime Text", CodeEditor, All),
    ("zed.exe", "Zed", CodeEditor, All),
    ("idea64.exe", "IntelliJ IDEA", CodeEditor, Nothing),
    ("pycharm64.exe", "PyCharm", CodeEditor, Nothing),
    ("webstorm64.exe", "WebStorm", CodeEditor, Nothing),
    ("phpstorm64.exe", "PhpStorm", CodeEditor, Nothing),
    ("goland64.exe", "GoLand", CodeEditor, Nothing),
    ("clion64.exe", "CLion", CodeEditor, Nothing),
    ("rider64.exe", "Rider", CodeEditor, Nothing),
    ("datagrip64.exe", "DataGrip", CodeEditor, Nothing),
    ("studio64.exe", "Android Studio", CodeEditor, Nothing),
    ("windowsterminal.exe", "Terminal", Terminal, Nothing),
    ("windowsterminalpreview.exe", "Terminal", Terminal, Nothing),
    ("openconsole.exe", "Console", Terminal, Nothing),
    ("conhost.exe", "Console", Terminal, Nothing),
    ("cmd.exe", "Command Prompt", Terminal, Nothing),
    ("powershell.exe", "PowerShell", Terminal, Nothing),
    ("pwsh.exe", "PowerShell", Terminal, Nothing),
    ("mintty.exe", "Git Bash", Terminal, Nothing),
    ("putty.exe", "PuTTY", Terminal, Nothing),
    ("kitty.exe", "KiTTY", Terminal, Nothing),
    ("alacritty.exe", "Alacritty", Terminal, Nothing),
    ("wezterm-gui.exe", "WezTerm", Terminal, Nothing),
    ("ghostty.exe", "Ghostty", Terminal, Nothing),
    ("tabby.exe", "Tabby", Terminal, Nothing),
    ("hyper.exe", "Hyper", Terminal, Nothing),
    ("warp.exe", "Warp", Terminal, Nothing),
    ("conemu64.exe", "ConEmu", Terminal, Nothing),
    ("mobaxterm.exe", "MobaXterm", Terminal, Nothing),
    ("mstsc.exe", "Remote Desktop", RemoteDesktop, Nothing),
    ("msrdc.exe", "Remote Desktop", RemoteDesktop, Nothing),
    ("wfica32.exe", "Citrix", RemoteDesktop, Nothing),
    ("cdviewer.exe", "Citrix", RemoteDesktop, Nothing),
    ("vmware-view.exe", "VMware Horizon", RemoteDesktop, Nothing),
    ("horizon-client.exe", "Horizon", RemoteDesktop, Nothing),
    ("vmware-remotemks.exe", "VMware", RemoteDesktop, Nothing),
    ("vmware.exe", "VMware", RemoteDesktop, Nothing),
    ("vmconnect.exe", "Hyper-V", RemoteDesktop, Nothing),
    ("virtualboxvm.exe", "VirtualBox", RemoteDesktop, Nothing),
    ("anydesk.exe", "AnyDesk", RemoteDesktop, Nothing),
    ("teamviewer.exe", "TeamViewer", RemoteDesktop, Nothing),
    ("rustdesk.exe", "RustDesk", RemoteDesktop, Nothing),
    ("parsecd.exe", "Parsec", RemoteDesktop, Nothing),
    ("vncviewer.exe", "VNC", RemoteDesktop, Nothing),
    ("explorer.exe", "File Explorer", Generic, All),
    ("searchhost.exe", "Search", Generic, All),
    ("searchapp.exe", "Search", Generic, All),
];

pub fn known(exe: &str) -> Option<App> {
    APPS.iter().find(|app| app.0 == exe).map(|&(_, label, kind, ask)| App { label, kind, ask })
}

/// The table first, then what the window class gives away, so an app nobody listed still gets the right treatment.
pub fn kind_of(exe: &str, root_class: &str) -> (AppKind, Ask) {
    if let Some(app) = known(exe) {
        return (app.kind, app.ask);
    }
    match root_class {
        "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty" | "PuTTY" => (Terminal, Nothing),
        "TscShellContainerClass" => (RemoteDesktop, Nothing),
        "MozillaWindowClass" => (Generic, Late),
        // Java draws its own controls and answers UI Automation only through a bridge that is off by default.
        class if class.starts_with("SunAwt") => (Generic, Nothing),
        _ => (Generic, All),
    }
}

/// The desktop, the taskbar and the Start menu backdrop hold the focus when no app does.
pub fn is_shell_surface(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow")
}

/// Web pages people write in: `(name in the page title, name for the user, kind)`.
const SITES: &[(&str, &str, AppKind)] = &[
    ("gmail", "Gmail", Email),
    ("outlook", "Outlook", Email),
    ("yahoo mail", "Yahoo Mail", Email),
    ("proton mail", "Proton Mail", Email),
    ("zoho mail", "Zoho Mail", Email),
    ("whatsapp", "WhatsApp", Chat),
    ("whatsapp web", "WhatsApp", Chat),
    ("whatsapp business", "WhatsApp", Chat),
    ("واتساب", "WhatsApp", Chat),
    ("telegram", "Telegram", Chat),
    ("telegram web", "Telegram", Chat),
    ("messenger", "Messenger", Chat),
    ("slack", "Slack", Chat),
    ("discord", "Discord", Chat),
    ("microsoft teams", "Teams", Chat),
    ("chatgpt", "ChatGPT", Chat),
    ("claude", "Claude", Chat),
    ("gemini", "Gemini", Chat),
    ("google gemini", "Gemini", Chat),
    ("google docs", "Google Docs", Document),
    ("مستندات google", "Google Docs", Document),
    ("google slides", "Google Slides", Document),
    ("العروض التقديمية من google", "Google Slides", Document),
    ("notion", "Notion", Document),
    ("word", "Word", Document),
    ("google sheets", "Google Sheets", Spreadsheet),
    ("جداول بيانات google", "Google Sheets", Spreadsheet),
    ("excel", "Excel", Spreadsheet),
    ("google calendar", "Google Calendar", Browser),
    ("google keep", "Google Keep", Browser),
    ("google search", "Google", Browser),
    ("google translate", "Google Translate", Browser),
    ("linkedin", "LinkedIn", Browser),
    ("facebook", "Facebook", Browser),
    ("instagram", "Instagram", Browser),
    ("x", "X", Browser),
    ("twitter", "X", Browser),
    ("youtube", "YouTube", Browser),
    ("reddit", "Reddit", Browser),
    ("github", "GitHub", Browser),
    ("trello", "Trello", Browser),
    ("jira", "Jira", Browser),
    ("qoyod", "Qoyod", Browser),
    ("قيود", "Qoyod", Browser),
];

/// Only names from the table are returned: a page title is private and can be anything.
pub fn site(title: &str) -> Option<(&'static str, AppKind)> {
    // "(3) WhatsApp - Personal - Microsoft\u{200b} Edge"
    let clean = title.replace(['\u{200b}', '\u{200e}', '\u{200f}'], "").to_lowercase();
    let mut parts: Vec<&str> = vec![&clean];
    for separator in [" - ", " – ", " — ", " | ", " • ", " · ", " / "] {
        parts = parts.iter().flat_map(|part| part.split(separator)).collect();
    }
    // The name of the site comes last, so the subject of a mail cannot win against it.
    parts.iter().rev().find_map(|part| {
        let name = without_counter(part.trim());
        SITES.iter().find(|site| site.0 == name).map(|site| (site.1, site.2))
    })
}

/// "(12) whatsapp" -> "whatsapp"
fn without_counter(name: &str) -> &str {
    let Some(rest) = name.strip_prefix('(') else { return name };
    match rest.split_once(')') {
        Some((count, after)) if count.chars().all(|c| c.is_ascii_digit() || c == '+') => after.trim_start(),
        _ => name,
    }
}

/// Last resort for an app without a description: "my-tool.exe" -> "My-tool".
pub fn name_from_file(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let mut chars = stem.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Vendors write the legal name of a product into its file. People say less.
pub fn tidy_description(description: &str) -> String {
    let mut name = description.replace(['®', '™', '\0'], "");
    for noise in ["Microsoft ", "Adobe ", "Mozilla ", "(TM)", "(R)", " Application", " (32 bit)", " (64-bit)", " (32-bit)"] {
        name = name.replace(noise, "");
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    // A description can be a whole sentence.
    if name.chars().count() > 40 { String::new() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_name_is_lower_case_and_listed_once() {
        for (i, app) in APPS.iter().enumerate() {
            assert_eq!(app.0, app.0.to_lowercase());
            assert!(APPS[..i].iter().all(|other| other.0 != app.0), "{} twice", app.0);
        }
        for (i, site) in SITES.iter().enumerate() {
            assert_eq!(site.0, site.0.to_lowercase());
            assert!(SITES[..i].iter().all(|other| other.0 != site.0), "{} twice", site.0);
        }
    }

    #[test]
    fn the_vs_code_family_is_never_questioned() {
        for exe in ["code.exe", "code - insiders.exe", "cursor.exe", "windsurf.exe", "vscodium.exe", "antigravity.exe"] {
            assert_eq!(known(exe).map(|app| (app.kind, app.ask)), Some((CodeEditor, Nothing)), "{exe}");
        }
    }

    #[test]
    fn unknown_apps_are_told_apart_by_window_class() {
        assert_eq!(kind_of("foo.exe", "ConsoleWindowClass"), (Terminal, Nothing));
        assert_eq!(kind_of("foo.exe", "TscShellContainerClass"), (RemoteDesktop, Nothing));
        assert_eq!(kind_of("foo.exe", "SunAwtFrame"), (Generic, Nothing));
        assert_eq!(kind_of("foo.exe", "Whatever"), (Generic, All));
        // The table wins: Claude Code runs in a console window of an app we know.
        assert_eq!(kind_of("powershell.exe", "ConsoleWindowClass"), (Terminal, Nothing));
    }

    #[test]
    fn sites_are_recognised_from_the_title() {
        let cases = [
            ("Inbox (3) - someone@example.com - Gmail - Google Chrome", Some(("Gmail", Email))),
            ("(12) WhatsApp - Personal - Microsoft\u{200b} Edge", Some(("WhatsApp", Chat))),
            ("WhatsApp", Some(("WhatsApp", Chat))),
            ("Budget - Google Sheets — Mozilla Firefox", Some(("Google Sheets", Spreadsheet))),
            ("ميزانية - جداول بيانات Google - Google Chrome", Some(("Google Sheets", Spreadsheet))),
            ("Notes about Gmail and Slack - Brave", None),
            ("Home / X - Google Chrome", Some(("X", Browser))),
            ("General (Channel) - Acme - Slack - Google Chrome", Some(("Slack", Chat))),
            ("Mail - Someone - Outlook - Personal - Microsoft Edge", Some(("Outlook", Email))),
            ("Weekly | Microsoft Teams - Google Chrome", Some(("Teams", Chat))),
            ("My private diary - Google Chrome", None),
            ("", None),
        ];
        for (title, expected) in cases {
            assert_eq!(site(title), expected, "{title}");
        }
    }

    #[test]
    fn names_are_fit_to_show() {
        assert_eq!(name_from_file("my-tool.exe"), "My-tool");
        assert_eq!(name_from_file(""), "");
        assert_eq!(tidy_description("Microsoft® Paint\0"), "Paint");
        assert_eq!(tidy_description("Firefox"), "Firefox");
        assert_eq!(tidy_description("A tool that does a great many things for a great many people"), "");
    }
}
