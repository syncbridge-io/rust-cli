use serde_json::{Value, json};

/// What a command ends with, as its exit code
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Exit {
    Done = 0,
    /// Refused, or failed
    Failed = 1,
    /// Wrong use of the command
    Usage = 2,
    /// Console, or the host, not reached: nothing was done
    NotReached = 3,
    /// No token, or one not taken
    NoToken = 4,
    /// The token has not the permission
    NoPermission = 5,
    /// Whether a change was made is not known
    Unknown = 6,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub exit: Exit,
    pub message: String,
    /// The API's own code
    pub code: Option<String>,
    pub status: Option<u16>,
    /// What the API told with it, for who acts on the code
    pub details: Option<Box<Value>>,
}

pub type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub fn new(exit: Exit, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
            code: None,
            status: None,
            details: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(Exit::Failed, message)
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::Usage, message)
    }

    pub fn to_json(&self) -> Value {
        let mut error = json!({ "message": self.message });
        if let Some(code) = &self.code {
            error["code"] = json!(code);
        }
        if let Some(status) = self.status {
            error["status"] = json!(status);
        }
        json!({ "error": error })
    }

    /// Whether asking again later may do: the way there failed, not the request
    pub fn is_passing(&self) -> bool {
        self.exit == Exit::NotReached
            || self.exit == Exit::Unknown
            || self.status.is_some_and(|s| s == 429 || s >= 500)
    }
}
