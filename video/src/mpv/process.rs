//! Processus mpv : où le trouver, avec quels arguments, comment le lancer.
//!
//! L'URL de flux (qui contient un jeton) n'est JAMAIS un argument : la ligne de commande d'un
//! processus est lisible par les autres. mpv démarre au repos (`--idle=yes`) et reçoit l'URL
//! par l'IPC (`loadfile`). Aucun journal non plus (`--log-file` interdit).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::{Child, Command};

/// Où mpv affiche l'image. Aujourd'hui : sa propre fenêtre. Une fenêtre intégrée à Larsen
/// (`--wid=<handle>`) ne demandera qu'une variante ici et ses arguments dans [`args`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// Fenêtre de mpv, avec ses commandes à l'écran (OSC).
    #[default]
    Window,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Dossier de configuration de l'application : mpv reçoit `<dossier>/mpv`.
    pub config_dir: PathBuf,
    /// Tube nommé ou socket de l'IPC (voir transport.rs).
    pub ipc_path: String,
    pub surface: Surface,
    /// Passthrough audio : le son compressé part tel quel vers l'ampli.
    pub passthrough: bool,
    /// Langues audio préférées (« fr,en ») ; vide : choix de mpv.
    pub alang: String,
    /// Langues de sous-titres préférées.
    pub slang: String,
}

/// Formats envoyés tels quels quand le passthrough est actif.
const SPDIF: &str = "ac3,eac3,dts,dts-hd,truehd";

/// Langues saisies → liste propre pour mpv (lettres, chiffres et tirets seulement).
fn langs(s: &str) -> String {
    s.split([',', ' ', ';'])
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty() && l.len() <= 12 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .collect::<Vec<_>>()
        .join(",")
}

/// Arguments de lancement. Aucune URL, aucun fichier à lire, aucun journal.
pub fn args(o: &Options) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--no-config".into(),
        format!("--config-dir={}", o.config_dir.join("mpv").display()),
        "--idle=yes".into(),
        "--force-window=immediate".into(),
        "--osc=yes".into(),
        "--ytdl=no".into(),
        "--resume-playback=no".into(),
        "--save-position-on-quit=no".into(),
        "--vo=gpu-next".into(),
        "--hwdec=auto-safe".into(),
        "--target-colorspace-hint=yes".into(),
        "--sub-auto=no".into(),
        "--really-quiet".into(),
    ];
    match o.surface {
        Surface::Window => {}
    }
    if o.passthrough {
        a.push(format!("--audio-spdif={SPDIF}"));
    }
    let (al, sl) = (langs(&o.alang), langs(&o.slang));
    if !al.is_empty() {
        a.push(format!("--alang={al}"));
    }
    if !sl.is_empty() {
        a.push(format!("--slang={sl}"));
    }
    a.push(format!("--input-ipc-server={}", o.ipc_path));
    a
}

const EXE: &str = if cfg!(windows) { "mpv.exe" } else { "mpv" };

/// Dossiers où chercher mpv après le PATH : emplacements des installateurs courants sous
/// Windows (un PATH modifié par `winget install mpv` n'est vu qu'après un redémarrage de Larsen).
fn extra_dirs(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if let Some(l) = env("LOCALAPPDATA") {
            v.push(Path::new(&l).join("Microsoft").join("WinGet").join("Links"));
            v.push(Path::new(&l).join("Programs").join("mpv"));
        }
        if let Some(p) = env("ProgramFiles") {
            v.push(Path::new(&p).join("mpv"));
            v.push(Path::new(&p).join("MPV Player"));
        }
        if let Some(h) = env("USERPROFILE") {
            v.push(Path::new(&h).join("scoop").join("shims"));
        }
    }
    v
}

/// Cherche mpv : le chemin des Réglages s'il désigne un fichier, puis `mpv` dans le PATH,
/// puis les emplacements d'installation courants.
pub fn find_with(custom: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let custom = custom.trim().trim_matches('"');
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
        // Un dossier a été donné : mpv dedans.
        if p.join(EXE).is_file() {
            return Some(p.join(EXE));
        }
    }
    let path = env("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(extra_dirs(env)).map(|d| d.join(EXE)).find(|p| p.is_file())
}

pub fn find(custom: &str) -> Option<PathBuf> {
    find_with(custom, &|k| std::env::var(k).ok())
}

fn base(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).kill_on_drop(true);
    // Pas de console qui clignote sous Windows (CREATE_NO_WINDOW).
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

/// Lance mpv. Le processus est tué si son `Child` est abandonné (`kill_on_drop`).
pub fn spawn(exe: &Path, o: &Options) -> std::io::Result<Child> {
    let _ = std::fs::create_dir_all(o.config_dir.join("mpv"));
    base(exe).args(args(o)).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Version annoncée par `mpv --version` (« mpv v0.40.0 … » → « 0.40.0 »).
pub fn parse_version(out: &str) -> Option<String> {
    let mut words = out.lines().next()?.split_whitespace();
    if words.next()? != "mpv" {
        return None;
    }
    let v = words.next()?;
    Some(v.strip_prefix('v').unwrap_or(v).to_string())
}

/// Version de l'exécutable ; `None` s'il ne répond pas (ou n'écrit rien, selon la plateforme).
pub async fn version(exe: &Path) -> Option<String> {
    let run = base(exe).args(["--no-config", "--version"]).stderr(Stdio::null()).output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(4), run).await.ok()?.ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Options {
        Options { config_dir: PathBuf::from("/cfg/larsen"), ipc_path: r"\\.\pipe\larsen-mpv-1-abc".into(), ..Default::default() }
    }

    #[test]
    fn launch_arguments() {
        let a = args(&opts());
        for want in [
            "--no-config", "--idle=yes", "--force-window=immediate", "--osc=yes", "--ytdl=no", "--resume-playback=no",
            "--save-position-on-quit=no", "--vo=gpu-next", "--hwdec=auto-safe", "--target-colorspace-hint=yes", "--sub-auto=no",
            "--really-quiet", r"--input-ipc-server=\\.\pipe\larsen-mpv-1-abc",
        ] {
            assert!(a.iter().any(|x| x == want), "argument manquant : {want}");
        }
        assert!(a.iter().any(|x| x.starts_with("--config-dir=") && x.ends_with("mpv")));
        // Sans réglage : ni passthrough ni langues.
        assert!(!a.iter().any(|x| x.starts_with("--audio-spdif") || x.starts_with("--alang") || x.starts_with("--slang")));

        let a = args(&Options { passthrough: true, alang: " FR, en ;".into(), slang: "fr --log-file=x".into(), ..opts() });
        assert!(a.contains(&"--audio-spdif=ac3,eac3,dts,dts-hd,truehd".to_string()));
        assert!(a.contains(&"--alang=fr,en".to_string()));
        // Une langue saisie ne peut pas glisser une option.
        assert!(a.contains(&"--slang=fr".to_string()));
    }

    #[test]
    fn no_url_and_no_log_in_arguments() {
        for o in [opts(), Options { passthrough: true, alang: "fr".into(), slang: "en".into(), ..opts() }] {
            let a = args(&o);
            for x in &a {
                assert!(x.starts_with("--"), "argument positionnel (fichier ou URL) : {x}");
                assert!(!x.contains("://"), "URL dans les arguments : {x}");
                assert!(!x.to_ascii_lowercase().contains("http"), "URL dans les arguments : {x}");
                assert!(!x.contains("/api/player/"), "URL de flux dans les arguments : {x}");
                assert!(!x.starts_with("--log-file") && !x.starts_with("--dump-stats") && !x.starts_with("--msg-level"), "journal : {x}");
            }
        }
    }

    #[test]
    fn version_line() {
        assert_eq!(parse_version("mpv v0.40.0 Copyright © 2000-2025 mpv/MPlayer/mplayer2 projects\n built on …"), Some("0.40.0".into()));
        assert_eq!(parse_version("mpv 0.35.1 Copyright"), Some("0.35.1".into()));
        assert_eq!(parse_version("mpv v0.39.0-1024-gabcdef Copyright"), Some("0.39.0-1024-gabcdef".into()));
        assert_eq!(parse_version("autre chose"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn finds_settings_path_then_path() {
        let root = std::env::temp_dir().join(format!("larsen-video-find-{:x}", super::super::transport::nonce()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join(EXE), b"").unwrap();
        std::fs::write(b.join(EXE), b"").unwrap();
        let path = std::env::join_paths([root.join("vide"), b.clone()]).unwrap().to_string_lossy().into_owned();
        let env = move |k: &str| (k == "PATH").then(|| path.clone());
        // Chemin des Réglages d'abord (fichier, ou dossier qui le contient).
        assert_eq!(find_with(&a.join(EXE).to_string_lossy(), &env), Some(a.join(EXE)));
        assert_eq!(find_with(&a.to_string_lossy(), &env), Some(a.join(EXE)));
        // Chemin vide ou qui ne désigne rien : le PATH.
        assert_eq!(find_with("", &env), Some(b.join(EXE)));
        assert_eq!(find_with(&root.join("absent").join(EXE).to_string_lossy(), &env), Some(b.join(EXE)));
        // Nulle part.
        assert_eq!(find_with("", &|_| None), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
