//! JSON-RPC 2.0 messages, one JSON object per line.

use rowdeo_core::Error;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Request {
    /// Absent for notifications, which get no answer.
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct RpcError {
    code: i32,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

impl RpcError {
    fn standard(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn parse() -> Self {
        Self::standard(-32700, "the message is not valid JSON")
    }

    pub fn invalid_request() -> Self {
        Self::standard(-32600, "the message is not a valid request")
    }

    pub fn unknown_method(method: &str) -> Self {
        Self::standard(-32601, format!("unknown method {method}"))
    }

    pub fn internal() -> Self {
        Self::standard(-32603, "internal error, see the sidecar log")
    }

    /// An error of Rowdeo itself; the extension tells them apart by `kind`.
    pub fn app(kind: &str, message: impl Into<String>) -> Self {
        Self {
            data: Some(json!({ "kind": kind })),
            ..Self::standard(-32000, message)
        }
    }
}

impl From<Error> for RpcError {
    fn from(error: Error) -> Self {
        let message = error.to_string();
        match error {
            Error::Connection(_) => Self::app("connection", message),
            Error::Server { code, line, .. } => {
                let mut data = json!({ "kind": "server", "code": code });
                // Of the SQL that was sent, from 1. Few errors have one.
                if let Some(line) = line {
                    data["line"] = json!(line);
                }
                Self {
                    data: Some(data),
                    ..Self::standard(-32000, message)
                }
            }
            Error::Unsupported(_) => Self::app("unsupported", message),
            Error::Cancelled => Self::app("cancelled", message),
        }
    }
}

/// The cause is left out: serde quotes the offending value, which may be a password.
pub fn params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|_| RpcError::standard(-32602, "invalid parameters"))
}

pub fn response(id: &Value, result: Result<Value, RpcError>) -> String {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    }
    .to_string()
}
