use std::fmt;

#[derive(Debug)]
pub enum Error {
    NotApproved,
    NoMinecraft,
    Xbox(String),
    Denied,
    Expired,
    Http(String),
    Storage(String),
    Decode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotApproved => f.write_str(
                "Signing in is not available yet: this launcher has not been approved by Mojang to use the Minecraft login service.",
            ),
            Error::NoMinecraft => f.write_str(
                "This Microsoft account does not own Minecraft: Java Edition.",
            ),
            Error::Xbox(reason) => f.write_str(reason),
            Error::Denied => f.write_str("Sign-in was cancelled on the Microsoft page."),
            Error::Expired => f.write_str("The sign-in code ran out of time. Please start again."),
            Error::Http(detail) => write!(f, "Could not reach the sign-in service: {detail}"),
            Error::Storage(detail) => write!(f, "Could not use the system password store: {detail}"),
            Error::Decode(detail) => write!(f, "The sign-in service sent an answer we could not understand: {detail}"),
        }
    }
}

impl std::error::Error for Error {}
