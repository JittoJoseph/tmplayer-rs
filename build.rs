//! Bakes the Telegram API pair in, from the environment or the git-ignored `local.properties`.
//! Without one the app still builds, and says at start what is missing.

fn main() {
    // A file that is not there counts as changed, and everything would be built again every time. On
    // GitHub it never is, and while developing it may still come.
    if std::path::Path::new("local.properties").exists() || std::env::var_os("CI").is_none() {
        println!("cargo:rerun-if-changed=local.properties");
    }
    let file = std::fs::read_to_string("local.properties").unwrap_or_default();
    for name in ["TG_API_ID", "TG_API_HASH", "TMDB_API_KEY", "OPENSUBTITLES_API_KEY"] {
        println!("cargo:rerun-if-env-changed={name}");
        let value = std::env::var(name).ok().or_else(|| {
            file.lines().find_map(|l| l.trim().strip_prefix(name)?.trim().strip_prefix('=').map(|v| v.trim().to_string()))
        });
        println!("cargo:rustc-env={name}={}", value.unwrap_or_default());
    }
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() && std::path::Path::new("assets/tmplayer.ico").exists() {
        println!("cargo:rerun-if-changed=assets/tmplayer.ico");
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/tmplayer.ico").set("ProductName", "TMPlayer").set("FileDescription", "TMPlayer");
        r.set("CompanyName", "TMPlayer").set("LegalCopyright", "TMPlayer contributors, GPL 3").set("OriginalFilename", "TMPlayer.exe");
        if let Err(e) = r.compile() {
            println!("cargo:warning=the icon was left out: {e}");
        }
    }
}
