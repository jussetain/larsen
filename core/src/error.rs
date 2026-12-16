//! Erreur unique exposée à Swift : un message en français, prêt à afficher.

/// Erreur renvoyée par le cœur. Côté Swift : `CoreError.Failure(message:)`, dont la description
/// (`localizedDescription`, `"\(error)"`) est directement le message.
#[derive(Debug, Clone, PartialEq, thiserror::Error, uniffi::Error)]
#[uniffi::export(Display)]
pub enum CoreError {
    #[error("{message}")]
    Failure { message: String },
}

impl CoreError {
    pub fn msg(m: impl Into<String>) -> Self {
        CoreError::Failure { message: m.into() }
    }
}

impl From<String> for CoreError {
    fn from(m: String) -> Self {
        CoreError::msg(m)
    }
}

impl From<&str> for CoreError {
    fn from(m: &str) -> Self {
        CoreError::msg(m)
    }
}

pub type Result<T, E = CoreError> = std::result::Result<T, E>;
