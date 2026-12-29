//! Transport de l'IPC de mpv : tube nommé sous Windows, socket Unix ailleurs.
//!
//! Les deux rendent la même interface (`AsyncRead + AsyncWrite`). Sous Windows, le client est
//! celui de tokio (`tokio::net::windows::named_pipe`, E/S recouvrantes) : un handle synchrone
//! ouvert comme un fichier gèlerait les écritures pendant qu'une lecture attend, donc les
//! commandes pendant la lecture.
//!
//! mpv crée son tube (ou son socket) un peu après son lancement : [`connect`] réessaie.

use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::Instant;

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
pub type BoxStream = Box<dyn Stream>;

/// Durée pendant laquelle la connexion est retentée après le lancement de mpv.
pub const CONNECT_WAIT: Duration = Duration::from_secs(5);
const RETRY_EVERY: Duration = Duration::from_millis(100);

/// Longueur maximale gardée pour un chemin de socket Unix : 104 octets sous macOS (108 sous
/// Linux), zéro final compris.
const SOCKET_MAX: usize = 100;

/// Adresse IPC d'une instance : `\\.\pipe\larsen-mpv-<pid>-<aléa>` sous Windows, un socket
/// dans `dir` (dossier de l'application) ailleurs. L'aléa rend le nom imprévisible. Si le
/// chemin dépasse la limite des sockets (nom d'utilisateur long sous macOS), le socket va dans
/// le dossier temporaire, propre à l'utilisateur sous macOS.
pub fn ipc_path(dir: &Path, pid: u32, nonce: u64) -> String {
    if cfg!(windows) {
        return format!(r"\\.\pipe\larsen-mpv-{pid}-{nonce:016x}");
    }
    let name = format!("mpv-{pid}-{nonce:016x}.sock");
    let p = dir.join(&name);
    let p = if p.as_os_str().len() <= SOCKET_MAX { p } else { std::env::temp_dir().join(format!("larsen-{name}")) };
    p.to_string_lossy().into_owned()
}

/// Efface de `dir` les sockets laissés par une instance de Larsen tuée brutalement
/// (`mpv-<pid>-<aléa>.sock` d'un autre processus que `pid`).
pub fn sweep(dir: &Path, pid: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mine = format!("mpv-{pid}-");
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let stale = name.starts_with("mpv-") && name.ends_with(".sock") && !name.starts_with(&mine);
        if stale && e.file_type().map(|t| !t.is_dir()).unwrap_or(false) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Aléa sans dépendance : graine aléatoire du hachage de la bibliothèque standard.
pub fn nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

/// Message rendu quand mpv tourne mais n'ouvre pas son IPC dans le délai.
pub const NO_IPC: &str = "mpv ne répond pas (IPC non ouverte)";

/// Se connecte à l'IPC de mpv, en réessayant pendant `wait` (≈ 5 s après un lancement).
pub async fn connect(path: &str, wait: Duration) -> Result<BoxStream, String> {
    let deadline = Instant::now() + wait;
    loop {
        match open(path).await {
            Ok(s) => return Ok(s),
            // L'erreur du système (« fichier introuvable ») ne dit rien d'utile : le tube n'existe pas.
            Err(_) if Instant::now() >= deadline => return Err(NO_IPC.to_string()),
            // Tube pas encore créé (introuvable) ou occupé : on réessaie.
            Err(_) => tokio::time::sleep(RETRY_EVERY).await,
        }
    }
}

/// Une tentative de connexion, sans réessai (la boucle de lancement surveille aussi le processus).
pub async fn try_connect(path: &str) -> Option<BoxStream> {
    open(path).await.ok()
}

/// Intervalle entre deux tentatives de connexion.
pub const fn retry_every() -> Duration {
    RETRY_EVERY
}

#[cfg(windows)]
async fn open(path: &str) -> std::io::Result<BoxStream> {
    let client = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    Ok(Box::new(client))
}

#[cfg(unix)]
async fn open(path: &str) -> std::io::Result<BoxStream> {
    Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let p = ipc_path(Path::new("/tmp/larsen"), 4242, 0xabc);
        if cfg!(windows) {
            assert_eq!(p, r"\\.\pipe\larsen-mpv-4242-0000000000000abc");
        } else {
            assert_eq!(p, "/tmp/larsen/mpv-4242-0000000000000abc.sock");
        }
        assert_ne!(nonce(), nonce());
    }

    #[cfg(unix)]
    #[test]
    fn long_socket_path_falls_back_to_temp() {
        let long = Path::new("/Users").join("u".repeat(60)).join("Library/Application Support/larsen");
        let p = ipc_path(&long, 4242, 0xabc);
        assert!(p.len() <= SOCKET_MAX && p.ends_with("larsen-mpv-4242-0000000000000abc.sock"), "{p}");
        assert!(p.starts_with(&*std::env::temp_dir().to_string_lossy()));
    }

    #[cfg(unix)]
    #[test]
    fn sweep_removes_only_stale_sockets() {
        let dir = std::env::temp_dir().join(format!("larsen-video-sweep-{:x}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["mpv-1-00ab.sock", "mpv-7-00cd.sock", "mpv.conf", "autre.sock"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        sweep(&dir, 7);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["autre.sock", "mpv-7-00cd.sock", "mpv.conf"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retries_until_the_socket_exists() {
        let dir = std::env::temp_dir().join(format!("larsen-video-test-{:x}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = ipc_path(&dir, std::process::id(), nonce());
        // Rien n'écoute : l'échec arrive après le délai, pas avant.
        let t0 = Instant::now();
        let err = connect(&path, Duration::from_millis(350)).await.err().unwrap();
        assert_eq!(err, NO_IPC);
        assert!(t0.elapsed() >= Duration::from_millis(350));
        // Le socket apparaît en retard (mpv démarre) : la connexion finit par passer.
        let p2 = path.clone();
        let server = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let l = tokio::net::UnixListener::bind(&p2).unwrap();
            l.accept().await.map(|_| ()).unwrap();
        });
        let t0 = Instant::now();
        assert!(connect(&path, CONNECT_WAIT).await.is_ok());
        assert!(t0.elapsed() >= Duration::from_millis(300));
        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
