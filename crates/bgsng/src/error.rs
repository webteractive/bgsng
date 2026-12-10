use std::fmt;

use serde_json::{Value, json};

/// Every way a command can end badly. Messages are written for the person reading
/// them and never contain a secret value.
#[derive(Debug)]
pub enum Error {
    /// Bugsnag answered with an error status.
    Api {
        status: u16,
        message: String,
        operation: Option<String>,
    },
    Usage(String),
    /// No token, or the token was rejected.
    Auth(String),
    RateLimited(String),
    NotConfirmed(String),
    Network(String),
    /// self-update refused a download or could not install it.
    Update(String),
    /// stdout was closed by the reader (`| head`); ends quietly with exit 0.
    BrokenPipe,
}

impl Error {
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Api { status: 401, .. } => 3,
            Error::Api { .. } => 1,
            Error::Usage(_) => 2,
            Error::Auth(_) => 3,
            Error::RateLimited(_) => 4,
            Error::NotConfirmed(_) => 5,
            Error::Network(_) => 6,
            Error::Update(_) => 1,
            Error::BrokenPipe => 0,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Error::Api { message, .. } => message,
            Error::Usage(m)
            | Error::Auth(m)
            | Error::RateLimited(m)
            | Error::NotConfirmed(m)
            | Error::Network(m)
            | Error::Update(m) => m,
            Error::BrokenPipe => "output closed",
        }
    }

    pub fn to_json(&self) -> Value {
        let (status, operation) = match self {
            Error::Api {
                status, operation, ..
            } => (Some(*status), operation.clone()),
            _ => (None, None),
        };
        json!({"error": {"status": status, "message": self.message(), "operation": operation}})
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    fn api(status: u16) -> Error {
        Error::Api {
            status,
            message: "m".into(),
            operation: None,
        }
    }

    #[test]
    fn exit_codes_follow_the_design() {
        assert_eq!(api(404).exit_code(), 1);
        assert_eq!(api(403).exit_code(), 1);
        assert_eq!(api(401).exit_code(), 3);
        assert_eq!(Error::Usage("x".into()).exit_code(), 2);
        assert_eq!(Error::Auth("x".into()).exit_code(), 3);
        assert_eq!(Error::RateLimited("x".into()).exit_code(), 4);
        assert_eq!(Error::NotConfirmed("x".into()).exit_code(), 5);
        assert_eq!(Error::Network("x".into()).exit_code(), 6);
        assert_eq!(Error::BrokenPipe.exit_code(), 0);
    }

    #[test]
    fn error_json_shape() {
        let e = Error::Api {
            status: 404,
            message: "Error not found".into(),
            operation: Some("viewErrorOnProject".into()),
        };
        assert_eq!(
            e.to_json(),
            json!({"error": {"status": 404, "message": "Error not found", "operation": "viewErrorOnProject"}})
        );
        assert_eq!(
            Error::Usage("bad flag".into()).to_json(),
            json!({"error": {"status": null, "message": "bad flag", "operation": null}})
        );
    }
}
