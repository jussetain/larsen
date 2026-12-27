//! Installation de mpv par Larsen (Windows) : le bouton « Installer le lecteur vidéo ».
//!
//! Larsen ne livre pas mpv. À la demande, il télécharge l'archive officielle d'une version
//! précise depuis les publications du projet mpv, vérifie sa taille et son empreinte SHA-256
//! (inscrites ici, voir [`OFFICIAL`]), puis en extrait `mpv.exe` et sa licence dans son propre
//! dossier de données : aucun droit administrateur, rien d'autre n'est modifié sur la machine.
//!
//! Rien ne reste à moitié installé : l'archive est écrite dans un fichier `.part`, l'extraction
//! se fait dans un dossier temporaire, et le dossier final n'apparaît que par un renommage, une
//! fois tout vérifié. Un échec, une annulation ou un arrêt brutal ne laissent que des restes
//! que [`clean`] supprime (appelé à la fin de chaque tentative et à l'ouverture de Larsen).
//! Une installation déjà en place n'est remplacée qu'à la toute fin d'une mise à jour réussie.

use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::future::Future;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Une archive de mpv : d'où elle vient et ce qu'elle doit être, à l'octet près.
#[derive(Debug, Clone, Copy)]
pub struct Package<'a> {
    pub version: &'a str,
    pub url: &'a str,
    pub size: u64,
    /// SHA-256 en hexadécimal minuscule.
    pub sha256: &'a str,
}

/// L'archive officielle : construite et publiée par le projet mpv lui-même. L'empreinte est
/// celle que GitHub publie pour ce fichier ; elle a été recalculée sur le fichier téléchargé.
pub const OFFICIAL: Package<'static> = Package {
    version: "0.42.0",
    url: "https://github.com/mpv-player/mpv/releases/download/v0.42.0/mpv-v0.42.0-x86_64-w64-mingw32-full.zip",
    size: 65_699_428,
    sha256: "c7d4ff6a67dd33659f71d81efa56335fea2213c7522fd67235f3abf0d9ea1dbd",
};

/// Page du projet, montrée à l'utilisateur avant le téléchargement.
pub const SOURCE: &str = "github.com/mpv-player/mpv";
/// Licence de mpv, montrée à l'utilisateur (le texte complet est extrait à côté de `mpv.exe`).
pub const LICENSE: &str = "GPL";

/// Place libre demandée avant de commencer : l'archive, `mpv.exe` extrait (160 Mo) et une marge.
pub const NEEDED: u64 = 250 * 1024 * 1024;

/// Seuls fichiers extraits de l'archive, par leur nom exact (aucun chemin de l'archive n'est suivi).
const FILES: [&str; 2] = ["mpv.exe", "LICENSE.GPL"];
const EXE: &str = "mpv.exe";

const DIR: &str = "lecteur-video";
const TMP: &str = "lecteur-video.tmp";
const OLD: &str = "lecteur-video.old";
const PART: &str = "lecteur-video.zip.part";
/// Écrit en dernier dans le dossier temporaire : version et empreinte de l'archive installée.
const MARK: &str = "larsen-install.json";

/// Sans un octet reçu pendant ce temps, le téléchargement est abandonné.
const STALL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    /// Réseau : la raison, sans adresse.
    Network(String),
    /// Taille ou empreinte différente de celle attendue.
    Mismatch,
    DiskFull,
    /// `mpv.exe` est en cours d'utilisation.
    Busy,
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => write!(f, "Installation annulée."),
            Error::Network(m) => write!(f, "Téléchargement impossible : {m}. Rien n’a été installé."),
            Error::Mismatch => write!(f, "Le fichier reçu n’est pas celui attendu (empreinte différente). Il a été supprimé, rien n’a été installé."),
            Error::DiskFull => write!(f, "Espace disque insuffisant : il faut environ {} Mo libres. Rien n’a été installé.", NEEDED / (1024 * 1024)),
            Error::Busy => write!(f, "Le lecteur vidéo est en cours d’utilisation : fermez la vidéo, puis réessayez."),
            Error::Io(m) => write!(f, "Installation impossible : {m}. Rien n’a été installé."),
        }
    }
}

impl From<Error> for String {
    fn from(e: Error) -> String {
        e.to_string()
    }
}

/// Erreur d'écriture → disque plein (Windows : 112 et 39 ; Unix : 28) ou autre.
fn io_err(e: io::Error) -> Error {
    match e.raw_os_error() {
        Some(112) | Some(39) if cfg!(windows) => Error::DiskFull,
        Some(28) if cfg!(unix) => Error::DiskFull,
        _ => Error::Io(e.kind().to_string()),
    }
}

fn net_err(e: reqwest::Error) -> Error {
    Error::Network(if e.is_connect() { "pas de connexion au serveur".into() } else if e.is_timeout() { "le serveur ne répond pas".into() } else { "connexion interrompue".into() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Download,
    Verify,
    Extract,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Download => "download",
            Phase::Verify => "verify",
            Phase::Extract => "extract",
        }
    }
}

/// Avancement : étape, octets faits, octets au total.
pub type Progress = Arc<dyn Fn(Phase, u64, u64) + Send + Sync>;

/// mpv installé par Larsen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub exe: PathBuf,
    pub version: String,
}

/// L'installation de Larsen sous `root`, si elle est complète (exécutable et marque de fin).
pub fn installed(root: &Path) -> Option<Installed> {
    let dir = root.join(DIR);
    let exe = dir.join(EXE);
    let mark: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(MARK)).ok()?).ok()?;
    let version = mark["version"].as_str()?.to_string();
    exe.is_file().then_some(Installed { exe, version })
}

/// Dossier où chercher le `mpv.exe` de Larsen (voir `process::find_in`).
pub fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

/// `mpv.exe` de ce dossier est-il en cours d'exécution (ou ouvert par un autre programme) ?
/// Windows refuse alors de l'ouvrir en écriture ; le dossier, lui, se laisserait renommer.
fn in_use(dir: &Path) -> bool {
    let exe = dir.join(EXE);
    exe.is_file() && fs::OpenOptions::new().write(true).open(&exe).is_err()
}

fn remove(p: &Path) {
    let _ = if p.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
}

/// Supprime les restes d'une tentative (archive partielle, dossier d'extraction). L'installation
/// en place n'est pas touchée ; une ancienne version mise de côté est remise si la nouvelle manque.
pub fn clean(root: &Path) {
    remove(&root.join(PART));
    remove(&root.join(TMP));
    let (old, dir) = (root.join(OLD), root.join(DIR));
    if old.exists() {
        if dir.exists() {
            remove(&old);
        } else {
            let _ = fs::rename(&old, &dir);
        }
    }
}

/// Désinstalle le mpv de Larsen. [`Error::Busy`] s'il est en cours d'utilisation.
pub fn uninstall(root: &Path) -> Result<(), Error> {
    let dir = root.join(DIR);
    if !dir.exists() {
        return Ok(());
    }
    if in_use(&dir) {
        return Err(Error::Busy);
    }
    let old = root.join(OLD);
    remove(&old);
    fs::rename(&dir, &old).map_err(|_| Error::Busy)?;
    remove(&old);
    // Suppression incomplète (fichier pris entre-temps) : l'installation est remise en place.
    if old.exists() {
        let _ = fs::rename(&old, &dir);
        return Err(Error::Busy);
    }
    Ok(())
}

/// Client HTTP du téléchargement : suit les redirections (GitHub renvoie vers son stockage),
/// en HTTPS seulement.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(5))
        .https_only(true)
        .user_agent("Larsen")
        .build()
        .unwrap_or_default()
}

/// Place libre sur le volume de `dir` ; `None` si elle n'est pas connue.
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}
#[cfg(not(windows))]
pub fn free_space(_: &Path) -> Option<u64> {
    None
}

fn check_space(free: Option<u64>) -> Result<(), Error> {
    match free {
        Some(f) if f < NEEDED => Err(Error::DiskFull),
        _ => Ok(()),
    }
}

/// Attend `f`, sauf annulation entre-temps.
async fn or_cancel<T>(f: impl Future<Output = T>, cancel: &AtomicBool) -> Result<T, Error> {
    let stop = async {
        while !cancel.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    futures::pin_mut!(f, stop);
    match futures::future::select(f, stop).await {
        futures::future::Either::Left((v, _)) => Ok(v),
        futures::future::Either::Right(_) => Err(Error::Cancelled),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Télécharge l'archive dans `part` et contrôle sa taille et son empreinte.
async fn download(http: &reqwest::Client, pkg: &Package<'_>, part: &Path, cancel: &AtomicBool, progress: &Progress) -> Result<(), Error> {
    progress(Phase::Download, 0, pkg.size);
    let mut resp = or_cancel(http.get(pkg.url).send(), cancel).await?.map_err(net_err)?;
    if !resp.status().is_success() {
        return Err(Error::Network(format!("réponse {} du serveur", resp.status().as_u16())));
    }
    if resp.content_length().is_some_and(|l| l != pkg.size) {
        return Err(Error::Mismatch);
    }
    let mut file = fs::File::create(part).map_err(io_err)?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    loop {
        let chunk = match or_cancel(tokio::time::timeout(STALL, resp.chunk()), cancel).await? {
            Err(_) => return Err(Error::Network("le serveur ne répond plus".into())),
            Ok(c) => c.map_err(net_err)?,
        };
        let Some(chunk) = chunk else { break };
        done += chunk.len() as u64;
        if done > pkg.size {
            return Err(Error::Mismatch);
        }
        file.write_all(&chunk).map_err(io_err)?;
        hash.update(&chunk);
        progress(Phase::Download, done, pkg.size);
    }
    file.flush().map_err(io_err)?;
    drop(file);
    if done < pkg.size {
        return Err(Error::Network("connexion interrompue".into()));
    }
    progress(Phase::Verify, done, pkg.size);
    if hex(&hash.finalize()) != pkg.sha256.to_ascii_lowercase() {
        return Err(Error::Mismatch);
    }
    Ok(())
}

/// Extrait [`FILES`] de l'archive vérifiée dans `tmp`, puis écrit la marque de fin.
fn extract(part: &Path, tmp: &Path, pkg_version: &str, pkg_sha: &str, cancel: &AtomicBool, progress: &Progress) -> Result<(), Error> {
    let bad = |_| Error::Io("archive illisible".to_string());
    remove(tmp);
    fs::create_dir_all(tmp).map_err(io_err)?;
    let mut zip = zip::ZipArchive::new(fs::File::open(part).map_err(io_err)?).map_err(bad)?;
    let mut total = 0u64;
    for name in FILES {
        total += zip.by_name(name).map_err(bad)?.size();
    }
    let (mut done, mut buf) = (0u64, vec![0u8; 1 << 20]);
    progress(Phase::Extract, 0, total);
    for name in FILES {
        let mut src = zip.by_name(name).map_err(bad)?;
        let mut dst = fs::File::create(tmp.join(name)).map_err(io_err)?;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            // Une erreur de lecture ici : archive abîmée (la somme de contrôle du zip ne tombe pas juste).
            let n = src.read(&mut buf).map_err(|_| Error::Io("archive illisible".into()))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > total {
                return Err(Error::Io("archive illisible".into()));
            }
            dst.write_all(&buf[..n]).map_err(io_err)?;
            progress(Phase::Extract, done, total);
        }
        dst.flush().map_err(io_err)?;
    }
    if done != total {
        return Err(Error::Io("archive illisible".into()));
    }
    let mark = serde_json::json!({ "version": pkg_version, "sha256": pkg_sha });
    fs::write(tmp.join(MARK), mark.to_string()).map_err(io_err)
}

/// Met `tmp` à la place de l'installation. Une ancienne version n'est supprimée qu'après ;
/// si elle est en cours d'utilisation, rien ne change ([`Error::Busy`]).
fn swap(root: &Path) -> Result<(), Error> {
    let (tmp, dir, old) = (root.join(TMP), root.join(DIR), root.join(OLD));
    remove(&old);
    let had = dir.exists();
    if had && in_use(&dir) {
        return Err(Error::Busy);
    }
    if had {
        fs::rename(&dir, &old).map_err(|_| Error::Busy)?;
    }
    if let Err(e) = fs::rename(&tmp, &dir) {
        if had {
            let _ = fs::rename(&old, &dir);
        }
        return Err(io_err(e));
    }
    remove(&old);
    Ok(())
}

async fn run(http: &reqwest::Client, pkg: &Package<'_>, root: &Path, free: Option<u64>, cancel: &Arc<AtomicBool>, progress: &Progress) -> Result<(), Error> {
    fs::create_dir_all(root).map_err(io_err)?;
    clean(root);
    check_space(free)?;
    let (part, tmp) = (root.join(PART), root.join(TMP));
    download(http, pkg, &part, cancel, progress).await?;
    let (c, p, version, sha) = (cancel.clone(), progress.clone(), pkg.version.to_string(), pkg.sha256.to_string());
    let (part2, tmp2) = (part.clone(), tmp.clone());
    tokio::task::spawn_blocking(move || extract(&part2, &tmp2, &version, &sha, &c, &p)).await.map_err(|_| Error::Io("extraction interrompue".into()))??;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    swap(root)
}

/// Télécharge, vérifie et installe `pkg` sous `root`. En cas d'échec ou d'annulation, il ne
/// reste rien de la tentative, et une installation précédente est intacte.
pub async fn install(http: &reqwest::Client, pkg: &Package<'_>, root: &Path, cancel: &Arc<AtomicBool>, progress: Progress) -> Result<Installed, Error> {
    let res = run(http, pkg, root, free_space(root.parent().filter(|_| !root.exists()).unwrap_or(root)), cancel, &progress).await;
    clean(root);
    res?;
    installed(root).ok_or_else(|| Error::Io("installation incomplète".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Ce que répond le faux serveur.
    #[derive(Clone)]
    enum Reply {
        Full(Vec<u8>),
        /// Annonce tout, envoie le début, puis coupe.
        Cut(Vec<u8>),
        /// Annonce tout, envoie le début, puis ne dit plus rien.
        Hang(Vec<u8>),
        Status(u16),
    }

    async fn serve(reply: Reply) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mpv.zip", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { break };
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = s.read(&mut buf).await;
                    match reply {
                        Reply::Status(c) => {
                            let _ = s.write_all(format!("HTTP/1.1 {c} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes()).await;
                        }
                        Reply::Full(b) => {
                            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", b.len()).as_bytes()).await;
                            let _ = s.write_all(&b).await;
                        }
                        Reply::Cut(b) => {
                            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", b.len()).as_bytes()).await;
                            let _ = s.write_all(&b[..b.len() / 2]).await;
                        }
                        Reply::Hang(b) => {
                            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", b.len()).as_bytes()).await;
                            let _ = s.write_all(&b[..b.len() / 2]).await;
                            let _ = s.flush().await;
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    }
                    let _ = s.shutdown().await;
                });
            }
        });
        url
    }

    /// Une archive comme celle de mpv, en petit : l'exécutable, la licence et des fichiers à ne pas extraire.
    fn archive(exe: &[u8]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default();
        for (name, data) in [("mpv-register.bat", &b"rem"[..]), ("LICENSE.GPL", &b"GPL"[..]), ("mpv.exe", exe), ("../dehors.txt", &b"x"[..])] {
            w.start_file(name, opt).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn root(tag: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("larsen-install-{tag}-{:x}", super::super::transport::nonce()));
        let _ = fs::remove_dir_all(&r);
        r.join("données")
    }

    fn entries(root: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(root).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    fn quiet() -> Progress {
        Arc::new(|_, _, _| {})
    }

    async fn go(url: &str, bytes: &[u8], sum: &str, root: &Path) -> Result<Installed, Error> {
        let pkg = Package { version: "9.9", url, size: bytes.len() as u64, sha256: sum };
        install(&reqwest::Client::new(), &pkg, root, &Arc::new(AtomicBool::new(false)), quiet()).await
    }

    #[tokio::test]
    async fn installs_only_the_player_and_its_licence() {
        let (zip, root) = (archive(b"MZ faux mpv"), root("ok"));
        let url = serve(Reply::Full(zip.clone())).await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let pkg = Package { version: "9.9", url: &url, size: zip.len() as u64, sha256: &sha(&zip).to_uppercase() };
        let got = install(&reqwest::Client::new(), &pkg, &root, &Arc::new(AtomicBool::new(false)), Arc::new(move |p, d, t| s.lock().unwrap().push((p, d, t)))).await.unwrap();
        assert_eq!(got, Installed { exe: root.join(DIR).join(EXE), version: "9.9".into() });
        assert_eq!(fs::read(&got.exe).unwrap(), b"MZ faux mpv");
        // Rien d'autre que le dossier final ; dedans, les deux fichiers voulus et la marque.
        assert_eq!(entries(&root), [DIR]);
        assert_eq!(entries(&root.join(DIR)), ["LICENSE.GPL", MARK, "mpv.exe"]);
        assert!(!root.parent().unwrap().join("dehors.txt").exists());
        assert_eq!(installed(&root), Some(got));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.first(), Some(&(Phase::Download, 0, zip.len() as u64)));
        assert!(seen.contains(&(Phase::Verify, zip.len() as u64, zip.len() as u64)));
        assert_eq!(seen.last(), Some(&(Phase::Extract, 14, 14)));
        // Désinstallation : plus rien.
        uninstall(&root).unwrap();
        assert!(entries(&root).is_empty() && installed(&root).is_none());
    }

    #[tokio::test]
    async fn wrong_fingerprint_installs_nothing() {
        let (zip, root) = (archive(b"MZ"), root("empreinte"));
        let url = serve(Reply::Full(zip.clone())).await;
        // Même taille, contenu différent : seule l'empreinte le voit.
        assert_eq!(go(&url, &zip, &sha(b"autre"), &root).await, Err(Error::Mismatch));
        assert!(entries(&root).is_empty());
        // Taille annoncée différente : refusé avant d'écrire.
        let pkg = Package { version: "9.9", url: &url, size: zip.len() as u64 + 1, sha256: &sha(&zip) };
        assert_eq!(install(&reqwest::Client::new(), &pkg, &root, &Arc::new(AtomicBool::new(false)), quiet()).await, Err(Error::Mismatch));
        assert!(entries(&root).is_empty());
    }

    #[tokio::test]
    async fn network_failures_leave_nothing_and_a_retry_works() {
        let (zip, root) = (archive(&vec![7u8; 200_000]), root("reseau"));
        // Connexion coupée en cours de route.
        let cut = serve(Reply::Cut(zip.clone())).await;
        assert!(matches!(go(&cut, &zip, &sha(&zip), &root).await, Err(Error::Network(_))));
        assert!(entries(&root).is_empty());
        // Erreur du serveur.
        let gone = serve(Reply::Status(404)).await;
        assert_eq!(go(&gone, &zip, &sha(&zip), &root).await, Err(Error::Network("réponse 404 du serveur".into())));
        // Pas de réseau : personne n'écoute à cette adresse.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = format!("http://{}/mpv.zip", l.local_addr().unwrap());
        drop(l);
        let e = go(&dead, &zip, &sha(&zip), &root).await.unwrap_err();
        assert_eq!(e, Error::Network("pas de connexion au serveur".into()));
        assert!(!e.to_string().contains("127.0.0.1"));
        assert!(entries(&root).is_empty());
        // Nouvelle tentative, réseau revenu.
        let ok = serve(Reply::Full(zip.clone())).await;
        assert!(go(&ok, &zip, &sha(&zip), &root).await.is_ok());
        assert_eq!(entries(&root), [DIR]);
    }

    #[tokio::test]
    async fn cancelling_stops_the_download_and_the_extraction() {
        let (zip, root) = (archive(&vec![7u8; 200_000]), root("annule"));
        // Pendant le téléchargement (le serveur ne dit plus rien) : l'annulation n'attend pas.
        let url = serve(Reply::Hang(zip.clone())).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            c.store(true, Ordering::SeqCst);
        });
        let pkg = Package { version: "9.9", url: &url, size: zip.len() as u64, sha256: &sha(&zip) };
        let t = std::time::Instant::now();
        assert_eq!(install(&reqwest::Client::new(), &pkg, &root, &cancel, quiet()).await, Err(Error::Cancelled));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(entries(&root).is_empty());
        // Pendant l'extraction.
        let url = serve(Reply::Full(zip.clone())).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let pkg = Package { version: "9.9", url: &url, size: zip.len() as u64, sha256: &sha(&zip) };
        let stop: Progress = Arc::new(move |p, _, _| {
            if p == Phase::Extract {
                c.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(install(&reqwest::Client::new(), &pkg, &root, &cancel, stop).await, Err(Error::Cancelled));
        assert!(entries(&root).is_empty());
    }

    #[tokio::test]
    async fn broken_archive_installs_nothing() {
        // Empreinte juste, mais ce n'est pas une archive ; puis une archive sans mpv.exe.
        let root = root("archive");
        let junk = vec![1u8; 5000];
        let url = serve(Reply::Full(junk.clone())).await;
        assert_eq!(go(&url, &junk, &sha(&junk), &root).await, Err(Error::Io("archive illisible".into())));
        assert!(entries(&root).is_empty());
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        w.start_file("LICENSE.GPL", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"GPL").unwrap();
        let partial = w.finish().unwrap().into_inner();
        let url = serve(Reply::Full(partial.clone())).await;
        assert_eq!(go(&url, &partial, &sha(&partial), &root).await, Err(Error::Io("archive illisible".into())));
        assert!(entries(&root).is_empty());
    }

    #[tokio::test]
    async fn an_update_replaces_the_player_only_when_it_succeeds() {
        let (v1, v2, root) = (archive(b"un"), archive(b"deux"), root("maj"));
        let url1 = serve(Reply::Full(v1.clone())).await;
        go(&url1, &v1, &sha(&v1), &root).await.unwrap();
        // Mise à jour ratée : l'ancienne version est intacte.
        let url2 = serve(Reply::Full(v2.clone())).await;
        assert_eq!(go(&url2, &v2, &sha(b"faux"), &root).await, Err(Error::Mismatch));
        assert_eq!(fs::read(root.join(DIR).join(EXE)).unwrap(), b"un");
        assert_eq!(entries(&root), [DIR]);
        // Mise à jour réussie.
        let pkg = Package { version: "10.0", url: &url2, size: v2.len() as u64, sha256: &sha(&v2) };
        let got = install(&reqwest::Client::new(), &pkg, &root, &Arc::new(AtomicBool::new(false)), quiet()).await.unwrap();
        assert_eq!(got.version, "10.0");
        assert_eq!(fs::read(&got.exe).unwrap(), b"deux");
        assert_eq!(entries(&root), [DIR]);
    }

    /// Un mpv en cours d'exécution n'est ni désinstallé ni remplacé, et rien n'est déplacé.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_running_player_is_left_alone() {
        use std::os::windows::fs::OpenOptionsExt;
        let (v1, v2, root) = (archive(b"un"), archive(b"deux"), root("occupe"));
        let url = serve(Reply::Full(v1.clone())).await;
        let got = go(&url, &v1, &sha(&v1), &root).await.unwrap();
        // Comme un programme lancé : le fichier est tenu ouvert sans partage en écriture.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(&got.exe).unwrap();
        assert_eq!(uninstall(&root), Err(Error::Busy));
        let url2 = serve(Reply::Full(v2.clone())).await;
        assert_eq!(go(&url2, &v2, &sha(&v2), &root).await, Err(Error::Busy));
        assert_eq!(entries(&root), [DIR]);
        assert_eq!(installed(&root), Some(got));
        drop(held);
        uninstall(&root).unwrap();
        assert!(entries(&root).is_empty());
    }

    #[test]
    fn leftovers_of_a_killed_attempt_are_removed() {
        let root = root("restes");
        fs::create_dir_all(root.join(TMP)).unwrap();
        fs::write(root.join(TMP).join(EXE), b"moitie").unwrap();
        fs::write(root.join(PART), b"moitie").unwrap();
        // Un dossier sans marque de fin n'est pas une installation.
        fs::create_dir_all(root.join(DIR)).unwrap();
        fs::write(root.join(DIR).join(EXE), b"x").unwrap();
        assert_eq!(installed(&root), None);
        clean(&root);
        assert_eq!(entries(&root), [DIR]);
        // Arrêt entre les deux renommages d'une mise à jour : l'ancienne version revient.
        fs::rename(root.join(DIR), root.join(OLD)).unwrap();
        clean(&root);
        assert_eq!(entries(&root), [DIR]);
    }

    #[test]
    fn disk_full_is_told_plainly() {
        assert_eq!(check_space(Some(NEEDED - 1)), Err(Error::DiskFull));
        assert_eq!(check_space(Some(NEEDED)), Ok(()));
        assert_eq!(check_space(None), Ok(()));
        let code = if cfg!(windows) { 112 } else { 28 };
        assert_eq!(io_err(io::Error::from_raw_os_error(code)), Error::DiskFull);
        assert!(Error::DiskFull.to_string().contains("250 Mo"));
        assert!(matches!(io_err(io::Error::from_raw_os_error(5)), Error::Io(_)));
    }

    /// Essai réel, à refaire à chaque changement de version : télécharge l'archive officielle
    /// (63 Mo), l'installe dans un dossier temporaire et interroge le mpv obtenu.
    /// `cargo test -p larsen-video real_official -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn real_official_install() {
        let root = root("officiel");
        let got = install(&client(), &OFFICIAL, &root, &Arc::new(AtomicBool::new(false)), quiet()).await.expect("installation");
        assert_eq!(entries(&root), [DIR]);
        assert_eq!(got.version, OFFICIAL.version);
        let version = super::super::process::version(&got.exe).await.expect("mpv répond");
        println!("mpv installé : {} ({version})", got.exe.display());
        assert!(version.contains(OFFICIAL.version), "{version}");
        if std::env::var_os("LARSEN_KEEP").is_none() {
            uninstall(&root).unwrap();
            assert!(entries(&root).is_empty());
        }
    }

    #[test]
    fn the_official_package_is_pinned() {
        assert!(OFFICIAL.url.starts_with("https://github.com/mpv-player/mpv/releases/download/v0.42.0/"));
        assert!(OFFICIAL.url.contains(OFFICIAL.version));
        assert_eq!(OFFICIAL.sha256.len(), 64);
        assert!(OFFICIAL.sha256.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }
}
