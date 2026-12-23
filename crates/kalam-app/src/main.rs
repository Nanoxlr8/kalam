#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use kalam_app::os::{autostart, instance, keepalive, log, Folders};

    let option = std::env::args().nth(1).unwrap_or_default();
    if option == "--local-engine" {
        std::process::exit(kalam_engine::local_helper_main());
    }
    let folders = Folders::find();
    if option == "--quit" {
        // First, so that the keep-alive task cannot bring Kalam back while the installer replaces it.
        keepalive::user_quit(&folders.local);
        instance::tell(true);
        return;
    }
    if let Err(error) = folders.create() {
        return kalam_app::os::alert(&format!("Kalam cannot write to its folder.\n\n{}\n{error}", folders.data.display()));
    }
    log::start(&folders.logs());
    if option == keepalive::CHECK {
        return keepalive::check(&folders.local);
    }
    let hidden = option == autostart::HIDDEN;
    let Some(_only) = instance::claim() else {
        if !hidden {
            instance::tell(false);
        }
        return;
    };
    keepalive::started(&folders.local);
    if let Err(error) = kalam_app::shell::run(folders, hidden) {
        kalam_app::log!("stopped: {error}");
        kalam_app::os::alert(&format!("Kalam could not start.\n\n{error}"));
    }
}

#[cfg(not(windows))]
fn main() {
    println!("Kalam runs on Windows only.");
}
