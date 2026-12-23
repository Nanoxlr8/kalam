//! The page, served out of the exe. Nothing is ever fetched from the network.

/// `.example` names never exist on the internet, so nothing can leak even if a request slipped through.
pub const ORIGIN: &str = "https://kalam.example/";

const FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/ui_files.rs"));

pub struct Served {
    pub status: i32,
    pub mime: &'static str,
    pub body: &'static [u8],
}

pub fn serve(uri: &str) -> Served {
    let path = uri.strip_prefix(ORIGIN).map(|path| path.split(['?', '#']).next().unwrap_or_default());
    let name = match path {
        Some("") => "index.html",
        Some(name) => name,
        None => "",
    };
    match FILES.iter().find(|(file, _)| *file == name) {
        Some((_, body)) => Served { status: 200, mime: mime(name), body },
        None => Served { status: 404, mime: "text/plain", body: b"" },
    }
}

fn mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_its_own_files_and_nothing_else() {
        assert_eq!(serve("https://kalam.example/nope.js").status, 404);
        assert_eq!(serve("https://kalam.example/../Cargo.toml").status, 404);
        assert_eq!(serve("https://evil.example/index.html").status, 404);
        assert!(FILES.iter().all(|(name, _)| *name != "mock.js"));
        if !FILES.is_empty() {
            let page = serve("https://kalam.example/index.html?lang=ar#home");
            assert_eq!((page.status, page.mime), (200, "text/html; charset=utf-8"));
        }
    }
}
