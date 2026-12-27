//! Pilotage de mpv par son IPC JSON : codec et table d'attente (ipc.rs), tube nommé ou socket
//! Unix (transport.rs), recherche et lancement du processus (process.rs).

pub mod install;
pub mod ipc;
pub mod process;
pub mod transport;
