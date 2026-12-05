use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// A mod's file could not be found inside the pack's mods folder.
    FileNotFound(String),
    /// The downloaded bytes did not match the hash Modrinth gave for them.
    HashMismatch(String),
    /// Modrinth (or the network) could not be reached.
    Modrinth(String),
    /// Starting the game for the test drive failed.
    Launch(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::FileNotFound(m) => write!(f, "could not find {m}'s file"),
            Error::HashMismatch(m) => write!(f, "the file downloaded for {m} did not match"),
            Error::Modrinth(m) => write!(f, "could not reach Modrinth: {m}"),
            Error::Launch(m) => write!(f, "could not start the test copy: {m}"),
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
