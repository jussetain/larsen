//! Processus mpv : où le trouver, avec quels arguments, comment le lancer.
//!
//! L'URL de flux (qui contient un jeton) n'est JAMAIS un argument : la ligne de commande d'un
//! processus est lisible par les autres. mpv démarre au repos (`--idle=yes`) et reçoit l'URL
//! par l'IPC (`loadfile`). Aucun journal non plus (`--log-file` interdit).
//!
//! Configuration : mpv ne lit que `<dossier de Larsen>/mpv` (`--config-dir`). La configuration
//! personnelle de l'utilisateur (`~/.config/mpv`, `%APPDATA%\mpv`) reste donc ignorée, et un
//! `mpv.conf` propre à Larsen peut être posé dans ce dossier.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, BufReader};
use tokio::process::{Child, Command};

/// Où mpv affiche l'image. Aujourd'hui : sa propre fenêtre. Une fenêtre intégrée à Larsen
/// (`--wid=<handle>`) ne demandera qu'une variante ici et ses arguments dans [`args`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// Fenêtre de mpv, avec ses commandes à l'écran (OSC).
    #[default]
    Window,
    /// Ni fenêtre, ni image, ni son : pour les essais contre un vrai mpv sur une machine sans écran.
    Hidden,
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
    /// Fenêtre hôte (HWND) dans laquelle mpv dessine, sans ses commandes ni ses raccourcis :
    /// la vidéo dans la fenêtre de Larsen (Windows). Absente : mpv ouvre sa propre fenêtre.
    pub wid: Option<isize>,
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
        // Dossier isolé (voir l'en-tête). Pas de `--no-config` : il annulerait `--config-dir`.
        format!("--config-dir={}", o.config_dir.join("mpv").display()),
        "--idle=yes".into(),
        "--ytdl=no".into(),
        "--resume-playback=no".into(),
        "--save-position-on-quit=no".into(),
        "--hwdec=auto-safe".into(),
        "--target-colorspace-hint=yes".into(),
        "--sub-auto=no".into(),
        // Les touches multimédia sont gérées par Larsen (SMTC), pas par mpv.
        "--input-media-keys=no".into(),
        // Seules les erreurs fatales sont écrites sur la sortie : c'est ce qui explique un arrêt
        // au lancement (option inconnue d'une vieille version). `--really-quiet` les masquerait.
        // À ce niveau, mpv n'écrit rien sur la lecture elle-même (ni URL ni nom de fichier).
        "--msg-level=all=fatal".into(),
    ];
    match o.wid {
        Some(w) => a.extend([format!("--wid={w}"), "--osc=no".into(), "--osd-level=0".into(), "--input-default-bindings=no".into(), "--input-vo-keyboard=no".into(), "--input-cursor=no".into(), "--cursor-autohide=no".into()]),
        None => a.push("--osc=yes".into()),
    }
    match o.surface {
        Surface::Window => a.extend(["--force-window=immediate".to_string(), "--vo=gpu-next".to_string()]),
        Surface::Hidden => a.extend(["--force-window=no".to_string(), "--vo=null".to_string(), "--ao=null".to_string()]),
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
/// Windows (un PATH modifié par une installation n'est vu qu'après un redémarrage de Larsen).
fn extra_dirs(env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if let Some(h) = env("USERPROFILE") {
            // Le vrai exécutable de scoop avant son relais (`shims`).
            v.push(scoop_real(&Path::new(&h).join("scoop")));
        }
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

/// Dossier du vrai mpv d'une installation scoop (`<scoop>\apps\mpv\current`).
fn scoop_real(scoop: &Path) -> PathBuf {
    scoop.join("apps").join("mpv").join("current")
}

/// Le nom du fichier est-il celui de mpv (`mpv` ou `mpv.exe`, sans tenir compte de la casse) ?
pub fn is_mpv_name(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("mpv") || n.eq_ignore_ascii_case("mpv.exe"))
}

/// Évite les relais : tuer un relais ne tue pas le mpv qu'il a lancé, et ses sorties ne sont pas
/// celles de mpv.
/// - `mpv.com` (relais console de mpv sous Windows) → `mpv.exe` voisin, s'il existe ;
/// - `…\scoop\shims\mpv.exe` → `…\scoop\apps\mpv\current\mpv.exe`, s'il existe.
pub fn direct(p: PathBuf) -> PathBuf {
    if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("com")) {
        let exe = p.with_extension("exe");
        if exe.is_file() {
            return exe;
        }
    }
    if let Some(dir) = p.parent() {
        let shims = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("shims"));
        if let (true, Some(scoop), Some(name)) = (shims, dir.parent(), p.file_name()) {
            let real = scoop_real(scoop).join(name);
            if real.is_file() {
                return real;
            }
        }
    }
    p
}

/// Chemin de mpv saisi dans les Réglages → fichier à garder. Seul un fichier existant nommé
/// `mpv` ou `mpv.exe` est accepté : rien d'autre ne peut être exécuté par ce réglage. Un dossier
/// qui contient mpv, ou `mpv.com`, sont ramenés à l'exécutable lui-même. Vide : recherche automatique.
pub fn custom_path(input: &str) -> Result<String, String> {
    let input = input.trim().trim_matches('"').trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    let mut p = PathBuf::from(input);
    if p.is_dir() {
        p = p.join(EXE);
    }
    let p = direct(p);
    if !is_mpv_name(&p) {
        return Err(format!("Le chemin doit désigner {EXE}."));
    }
    if !p.is_file() {
        return Err(format!("{EXE} introuvable à cet emplacement."));
    }
    Ok(p.to_string_lossy().into_owned())
}

/// Cherche mpv : le chemin des Réglages s'il désigne mpv, puis `mpv` dans le PATH, puis les
/// emplacements d'installation courants. Seul un fichier nommé `mpv` ou `mpv.exe` est rendu.
pub fn find_with(custom: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    find_in(custom, None, env)
}

/// Comme [`find_with`], avec le dossier du mpv installé par Larsen (`install::dir`) : il passe
/// après le chemin des Réglages (choix explicite) et avant le PATH (version connue de Larsen).
pub fn find_in(custom: &str, own: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Ok(p) = custom_path(custom) {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let path = env("PATH").unwrap_or_default();
    own.map(Path::to_path_buf).into_iter().chain(std::env::split_paths(&path)).chain(extra_dirs(env)).map(|d| d.join(EXE)).find(|p| p.is_file()).map(direct)
}

pub fn find(custom: &str, own: Option<&Path>) -> Option<PathBuf> {
    find_in(custom, own, &|k| std::env::var(k).ok())
}

fn base(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).kill_on_drop(true);
    // Pas de console qui clignote sous Windows (CREATE_NO_WINDOW).
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

/// Dernière ligne écrite par mpv pendant son lancement. Ses sorties sont lues jusqu'au bout
/// (un tube plein bloquerait mpv), mais plus rien n'est gardé une fois le lancement réussi
/// ([`Output::discard`]) : aucune ligne de la lecture ne reste en mémoire.
#[derive(Clone, Default)]
pub struct Output {
    last: Arc<Mutex<String>>,
    off: Arc<AtomicBool>,
}

/// Taille gardée d'une ligne de mpv.
const LINE_MAX: usize = 300;

impl Output {
    fn follow<R: AsyncRead + Unpin + Send + 'static>(&self, pipe: Option<R>) {
        let Some(pipe) = pipe else { return };
        let me = self.clone();
        tokio::spawn(async move {
            let mut rd = BufReader::new(pipe);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match super::ipc::read_line(&mut rd, &mut buf, 16 * 1024).await {
                    Ok(true) => {}
                    _ => break,
                }
                if me.off.load(Ordering::SeqCst) {
                    continue;
                }
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim();
                if !line.is_empty() {
                    *me.last.lock().unwrap() = line.chars().take(LINE_MAX).collect();
                }
            }
        });
    }
    /// Dernière ligne non vide écrite par mpv (vide s'il n'a rien écrit).
    pub fn last_line(&self) -> String {
        self.last.lock().unwrap().clone()
    }
    /// Lancement réussi : les lignes suivantes sont lues et jetées.
    pub fn discard(&self) {
        self.off.store(true, Ordering::SeqCst);
        self.last.lock().unwrap().clear();
    }
}

/// Lance mpv. Le processus est tué si son `Child` est abandonné (`kill_on_drop`). Ses sorties
/// sont suivies par [`Output`] : elles disent pourquoi il s'arrête au lancement.
pub fn spawn(exe: &Path, o: &Options) -> std::io::Result<(Child, Output)> {
    let _ = std::fs::create_dir_all(o.config_dir.join("mpv"));
    let mut child = base(exe).args(args(o)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    #[cfg(windows)]
    job::adopt(&child);
    let out = Output::default();
    out.follow(child.stdout.take());
    out.follow(child.stderr.take());
    Ok((child, out))
}

/// Objet Job Windows commun à tous les mpv lancés, avec `KILL_ON_JOB_CLOSE`. Le système le
/// ferme quand Larsen meurt, même tué par le gestionnaire des tâches : mpv meurt avec lui, ainsi
/// que les processus qu'il a lancés (le mpv réel derrière un relais). Un échec ne bloque pas la
/// lecture : seul ce filet manque.
#[cfg(windows)]
mod job {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// Handle du Job (0 : création impossible). Jamais fermé : c'est la mort de Larsen qui le ferme.
    static JOB: OnceLock<usize> = OnceLock::new();

    fn handle() -> Option<usize> {
        let h = *JOB.get_or_init(|| unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return 0;
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            if SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const core::ffi::c_void, size) == 0 {
                CloseHandle(job);
                return 0;
            }
            job as usize
        });
        (h != 0).then_some(h)
    }

    /// Place mpv dans le Job, juste après son lancement.
    pub fn adopt(child: &tokio::process::Child) {
        let (Some(job), Some(process)) = (handle(), child.raw_handle()) else { return };
        unsafe {
            AssignProcessToJobObject(job as _, process as _);
        }
    }
}

/// mpv est-il déjà sorti ? Rend alors le message d'erreur : « mpv s'est arrêté au lancement : … ».
pub async fn exited(child: &mut Child, out: &Output) -> Option<String> {
    let status = child.try_wait().ok()??;
    // Les dernières lignes écrites arrivent juste après la fin du processus.
    for _ in 0..10 {
        if !out.last_line().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let line = crate::api::mask_tokens(&out.last_line());
    Some(if line.is_empty() {
        match status.code() {
            Some(c) => format!("mpv s'est arrêté au lancement (code {c})"),
            None => "mpv s'est arrêté au lancement".to_string(),
        }
    } else {
        format!("mpv s'est arrêté au lancement : {line}")
    })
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
/// Appel sans aucune configuration (`--no-config`) : il ne dépend pas du dossier de Larsen.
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
            "--idle=yes", "--osc=yes", "--force-window=immediate", "--ytdl=no", "--resume-playback=no",
            "--save-position-on-quit=no", "--vo=gpu-next", "--hwdec=auto-safe", "--target-colorspace-hint=yes", "--sub-auto=no",
            "--input-media-keys=no", "--msg-level=all=fatal", r"--input-ipc-server=\\.\pipe\larsen-mpv-1-abc",
        ] {
            assert!(a.iter().any(|x| x == want), "argument manquant : {want}");
        }
        assert!(a.iter().any(|x| x.starts_with("--config-dir=") && x.ends_with("mpv")));
        // `--no-config` annulerait `--config-dir` ; `--really-quiet` masquerait la cause d'un arrêt.
        assert!(!a.iter().any(|x| x == "--no-config" || x == "--really-quiet"));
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
                assert!(!x.starts_with("--log-file") && !x.starts_with("--dump-stats"), "journal : {x}");
                // Niveau de messages : seulement « fatal » (rien sur la lecture).
                assert!(!x.starts_with("--msg-level") || x == "--msg-level=all=fatal", "messages : {x}");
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
        // Le mpv installé par Larsen : après le chemin des Réglages, avant le PATH.
        let own = root.join("larsen");
        assert_eq!(find_in("", Some(&own), &env), Some(b.join(EXE)));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join(EXE), b"").unwrap();
        assert_eq!(find_in("", Some(&own), &env), Some(own.join(EXE)));
        assert_eq!(find_in(&a.to_string_lossy(), Some(&own), &env), Some(a.join(EXE)));
        // Un autre programme donné dans les Réglages n'est jamais rendu : le PATH prend le relais.
        std::fs::write(a.join("autre.exe"), b"").unwrap();
        assert_eq!(find_with(&a.join("autre.exe").to_string_lossy(), &env), Some(b.join(EXE)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_path_must_be_mpv() {
        let root = std::env::temp_dir().join(format!("larsen-video-custom-{:x}", super::super::transport::nonce()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(EXE), b"").unwrap();
        std::fs::write(root.join("calc.exe"), b"").unwrap();
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        assert_eq!(custom_path(""), Ok(String::new()));
        assert_eq!(custom_path("  \"\"  "), Ok(String::new()));
        assert_eq!(custom_path(&s(root.join(EXE))), Ok(s(root.join(EXE))));
        assert_eq!(custom_path(&format!("\"{}\"", s(root.join(EXE)))), Ok(s(root.join(EXE))));
        // Un dossier qui contient mpv : ramené au fichier.
        assert_eq!(custom_path(&s(root.clone())), Ok(s(root.join(EXE))));
        // Autre programme, fichier absent : refusés.
        assert!(custom_path(&s(root.join("calc.exe"))).is_err());
        assert!(custom_path(&s(root.join("absent").join(EXE))).is_err());
        assert!(is_mpv_name(Path::new("C:/x/MPV.EXE")) && is_mpv_name(Path::new("/usr/bin/mpv")));
        assert!(!is_mpv_name(Path::new("/usr/bin/mpv.sh")) && !is_mpv_name(Path::new("/usr/bin/mpv2")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn relays_are_bypassed() {
        let root = std::env::temp_dir().join(format!("larsen-video-relay-{:x}", super::super::transport::nonce()));
        let (shims, real, plain) = (root.join("scoop").join("shims"), root.join("scoop").join("apps").join("mpv").join("current"), root.join("plain"));
        for d in [&shims, &real, &plain] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Relais scoop sans installation derrière : gardé tel quel.
        std::fs::write(shims.join("mpv.exe"), b"").unwrap();
        assert_eq!(direct(shims.join("mpv.exe")), shims.join("mpv.exe"));
        // Avec le vrai exécutable : c'est lui qui est rendu.
        std::fs::write(real.join("mpv.exe"), b"").unwrap();
        assert_eq!(direct(shims.join("mpv.exe")), real.join("mpv.exe"));
        // mpv.com → mpv.exe voisin, s'il existe.
        std::fs::write(plain.join("mpv.com"), b"").unwrap();
        assert_eq!(direct(plain.join("mpv.com")), plain.join("mpv.com"));
        std::fs::write(plain.join("mpv.exe"), b"").unwrap();
        assert_eq!(direct(plain.join("mpv.com")), plain.join("mpv.exe"));
        assert_eq!(custom_path(&plain.join("mpv.com").to_string_lossy()), Ok(plain.join("mpv.exe").to_string_lossy().into_owned()));
        // Un mpv ordinaire ne bouge pas.
        assert_eq!(direct(plain.join("mpv.exe")), plain.join("mpv.exe"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
