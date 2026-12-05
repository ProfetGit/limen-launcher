use std::fmt;

#[derive(Debug)]
pub enum Error {
    Unsupported(String),
    NoJava { major: u32 },
    Http(String),
    Io(std::io::Error),
    Corrupt(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported(m) => write!(f, "Not supported: {m}"),
            Error::NoJava { major } => write!(
                f,
                "No Java {major} (or newer) was found on this computer, so the game cannot start."
            ),
            Error::Http(m) => write!(f, "Could not download game files: {m}"),
            Error::Io(e) => write!(f, "Disk problem while preparing the game: {e}"),
            Error::Corrupt(m) => write!(f, "A game file was damaged or unexpected: {m}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Http(e.without_url().to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Corrupt(format!("unreadable JSON ({e})"))
    }
}
